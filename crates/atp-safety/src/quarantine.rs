use crate::{
    guard::{self, denied, io},
    policy::{self, Candidate, Identity},
};
use atp_core::{CoreError, ExecutionResult};
use rustix::{
    fs::{self as sys, AtFlags, FlockOperation, Mode, RenameFlags},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::File,
    io::{Read, Seek, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const RETENTION: i64 = 7 * 86400;
const DIGEST: &str = "manifest.sha256";
const JOURNAL: &str = "pending.json";
const MANIFEST: &str = "manifest.json";
const RESTORING: &str = "restoring.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantinedFile {
    pub original_path: PathBuf,
    pub relative_path: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
    pub unix_mode: Option<u32>,
    #[serde(default)]
    pub rule_id: String,
    pub filtered_hash: Option<String>,
    #[serde(default)]
    pub cookies_removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineManifest {
    pub session_id: String,
    pub created_at: i64,
    pub rule_ids: Vec<String>,
    pub total_bytes: u64,
    pub files: Vec<QuarantinedFile>,
}

pub struct QuarantineStore {
    base_dir: PathBuf,
}

struct Session {
    base: File,
    dir: File,
    files: File,
}

fn now() -> Result<i64, CoreError> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io)?
            .as_secs(),
    )
    .map_err(io)
}

fn checksum(mut file: &File) -> Result<String, CoreError> {
    file.rewind().map_err(io)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(io)?;
    Ok(hex::encode(hash.finalize()))
}

fn rename(src: &File, name: &OsStr, dst: &File, target: &OsStr) -> rustix::io::Result<()> {
    sys::renameat_with(src, name, dst, target, RenameFlags::NOREPLACE)
}

fn private(dir: &File) -> Result<(), CoreError> {
    let m = dir.metadata().map_err(io)?;
    if m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o022 != 0 {
        return Err(denied("unsafe_vault"));
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), CoreError> {
    if id.is_empty()
        || id.len() > 96
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(denied("invalid_session"));
    }
    Ok(())
}

pub(crate) fn sidecars(dir: &File, name: &OsStr) -> Result<(), CoreError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = name.to_owned();
        side.push(suffix);
        if !guard::absent(dir, &side)? {
            return Err(denied("cookie_sidecar"));
        }
    }
    Ok(())
}

impl QuarantineStore {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }
    pub fn default_store() -> Self {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| guard::home().ok().map(|p| p.join(".local/share")))
            .unwrap_or_default();
        Self::new(base.join("agentic-tuneup-pro/quarantine"))
    }
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }
    pub fn session_path(&self, id: &str) -> PathBuf {
        self.base_dir.join(id)
    }
    pub fn session_files_dir(&self, id: &str) -> PathBuf {
        self.session_path(id).join("files")
    }
    pub fn manifest_path(&self, id: &str) -> PathBuf {
        self.session_path(id).join(MANIFEST)
    }

    fn session(&self, id: &str, create: bool) -> Result<Session, CoreError> {
        validate_id(id)?;
        let base = guard::directory(&self.base_dir, create)?;
        private(&base)?;
        sys::flock(&base, FlockOperation::LockExclusive).map_err(io)?;
        if create {
            sys::mkdirat(&base, id, Mode::RWXU).map_err(io)?;
            base.sync_all().map_err(io)?;
        } else if guard::absent(&base, OsStr::new(id))? {
            return Err(denied("missing_session"));
        }
        let dir = guard::child(&base, OsStr::new(id))?;
        private(&dir)?;
        if create {
            sys::mkdirat(&dir, "files", Mode::RWXU).map_err(io)?;
        }
        let files = guard::child(&dir, OsStr::new("files"))?;
        private(&files)?;
        Ok(Session { base, dir, files })
    }

    pub fn read_manifest(&self, id: &str) -> Result<QuarantineManifest, CoreError> {
        self.session(id, false)?.load(id).map(|(m, _)| m)
    }

    /// Preflight the entire batch. Persist and sync every recovery mapping
    /// before the first move. A pending journal is recoverable, never purgeable.
    pub fn stage_files(
        &self,
        id: &str,
        targets: &[Candidate],
    ) -> Result<QuarantineManifest, CoreError> {
        validate_id(id)?;
        let mut manifest = QuarantineManifest {
            session_id: id.into(),
            created_at: now()?,
            rule_ids: vec![],
            total_bytes: 0,
            files: vec![],
        };
        let mut seen = HashSet::new();
        let mut replacements = Vec::new();
        for (idx, c) in targets.iter().enumerate() {
            let path = c.path();
            policy::approved_destination(c.rule(), &path)?;
            if path.starts_with(&self.base_dir) || !seen.insert(path.clone()) {
                return Err(denied("invalid_target"));
            }
            let (dir, mut file) = c.open()?;
            let sha256 = checksum(&file)?;
            let mut cookies_removed = 0;
            let mut filtered_hash = None;
            let mut image = None;
            if let Some(domains) = policy::cookie_domains(c.rule()) {
                sidecars(&dir, path.file_name().ok_or_else(|| denied("bad_name"))?)?;
                use crate::cookies::LIMIT;
                if c.size() > LIMIT {
                    return Err(denied("oversized_cookie_database"));
                }
                let mut bytes = Vec::new();
                file.rewind().map_err(io)?;
                file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(io)?;
                if hex::encode(Sha256::digest(&bytes)) != sha256 {
                    return Err(denied("identity_changed"));
                }
                let (filtered, count) = crate::cookies::filter(&bytes, domains)?;
                filtered_hash = Some(hex::encode(Sha256::digest(&filtered)));
                cookies_removed = count;
                image = Some(filtered);
            }
            replacements.push(image);
            manifest.total_bytes = manifest
                .total_bytes
                .checked_add(c.size())
                .ok_or_else(|| denied("overflow"))?;
            if !manifest.rule_ids.iter().any(|r| r == c.rule()) {
                manifest.rule_ids.push(c.rule().to_owned());
            }
            manifest.files.push(QuarantinedFile {
                original_path: path,
                relative_path: format!("{idx:08}").into(),
                size_bytes: c.size(),
                sha256,
                unix_mode: Some(c.identity.mode),
                rule_id: c.rule().into(),
                filtered_hash,
                cookies_removed,
            });
        }
        let s = self.session(id, true)?;
        let mut journal = guard::create_file(&s.dir, OsStr::new(JOURNAL))?;
        serde_json::to_writer(&mut journal, &manifest).map_err(io)?;
        if journal.metadata().map_err(io)?.len() > 256 * 1024 * 1024 {
            return Err(denied("oversized_manifest"));
        }
        journal.sync_all().map_err(io)?;
        let mut digest = guard::create_file(&s.dir, OsStr::new(DIGEST))?;
        digest
            .write_all(checksum(&journal)?.as_bytes())
            .map_err(io)?;
        digest.sync_all().map_err(io)?;
        s.dir.sync_all().map_err(io)?;
        for ((c, item), image) in targets.iter().zip(&manifest.files).zip(replacements) {
            let (parent, source) = c.open()?;
            let name = item.name()?;
            if image.is_some() {
                sidecars(&parent, name)?;
            }
            if Identity::of(&source.metadata().map_err(io)?) != c.identity {
                return Err(denied("identity_changed"));
            }
            transfer(
                &parent,
                name,
                &s.files,
                item.relative_path.as_os_str(),
                &source,
                item,
            )?;
            // Detect a directory moved out of scope during the rename. On
            // ambiguity retain recovery bytes and never finalize for purge.
            let fresh = guard::directory(item.parent()?, false)?;
            let after = fresh.metadata().map_err(io)?;
            let held = parent.metadata().map_err(io)?;
            if after.dev() != held.dev() || after.ino() != held.ino() {
                return Err(denied("parent_changed"));
            }
            if let Some(data) = image {
                sidecars(&fresh, name)?;
                let mut filtered = guard::create_file(&fresh, name)?;
                filtered.write_all(&data).map_err(io)?;
                filtered.sync_all().map_err(io)?;
                if Some(checksum(&filtered)?) != item.filtered_hash {
                    return Err(denied("filter_integrity"));
                }
                fresh.sync_all().map_err(io)?;
            }
        }
        rename(&s.dir, OsStr::new(JOURNAL), &s.dir, OsStr::new(MANIFEST)).map_err(io)?;
        s.dir.sync_all().map_err(io)?;
        Ok(manifest)
    }

    pub fn restore_session(&self, id: &str) -> Result<ExecutionResult, CoreError> {
        let s = self.session(id, false)?;
        let (m, state) = s.load(id)?;
        if state != RESTORING {
            rename(&s.dir, OsStr::new(state), &s.dir, OsStr::new(RESTORING)).map_err(io)?;
            s.dir.sync_all().map_err(io)?;
        }
        // Validate the full session before moving the first file.
        for item in &m.files {
            item.verified(&s.files)?;
            item.destination()?;
        }
        for item in &m.files {
            let source = item.verified(&s.files)?;
            let parent = item.destination()?;
            let name = item.name()?;
            let saved = format!("filtered-{}", item.relative_path.display());
            if let Some(expected) = &item.filtered_hash
                && !guard::absent(&parent, name)?
            {
                rename(&parent, name, &s.dir, OsStr::new(&saved)).map_err(io)?;
                if checksum(&guard::regular(&s.dir, OsStr::new(&saved))?)? != *expected {
                    rename(&s.dir, OsStr::new(&saved), &parent, name).map_err(io)?;
                    return Err(denied("restore_conflict"));
                }
            }
            transfer(
                &s.files,
                item.relative_path.as_os_str(),
                &parent,
                name,
                &source,
                item,
            )?;
            if let Some(expected) = &item.filtered_hash
                && !guard::absent(&s.dir, OsStr::new(&saved))?
            {
                if checksum(&guard::regular(&s.dir, OsStr::new(&saved))?)? != *expected {
                    return Err(denied("restore_conflict"));
                }
                sys::unlinkat(&s.dir, &saved, AtFlags::empty()).map_err(io)?;
            }
        }
        s.finish(id, RESTORING)?;
        Ok(ExecutionResult {
            success: true,
            bytes_reclaimed: 0,
            files_affected: m.files.len(),
            undo_session_id: Some(id.into()),
            summary: format!("Restored {} verified files", m.files.len()),
        })
    }

    pub fn purge_session(&self, id: &str) -> Result<u64, CoreError> {
        Ok(self.purge(id, false)?.unwrap_or_default())
    }

    pub(crate) fn purge(&self, id: &str, expired_only: bool) -> Result<Option<u64>, CoreError> {
        let s = match self.session(id, false) {
            Err(e)
                if matches!(
                    e.code.as_str(),
                    "safety.missing_session" | "safety.missing_directory"
                ) =>
            {
                return Ok(None);
            }
            r => r?,
        };
        let (m, state) = s.load(id)?;
        if expired_only && (state != MANIFEST || guard::absent(&s.dir, OsStr::new(DIGEST))?) {
            return Ok(None);
        }
        if state != MANIFEST {
            return Err(denied("recovery_pending"));
        }
        if expired_only && !expired(m.created_at, now()?) {
            return Ok(None);
        }
        for item in &m.files {
            item.verified(&s.files)?;
        }
        guard::markers(&s.files)?;
        for item in &m.files {
            sys::unlinkat(&s.files, &item.relative_path, AtFlags::empty()).map_err(io)?;
        }
        s.finish(id, MANIFEST)?;
        Ok(Some(m.total_bytes))
    }
}

fn expired(created: i64, clock: i64) -> bool {
    created > 0 && clock.saturating_sub(created) >= RETENTION
}

impl QuarantinedFile {
    fn name(&self) -> Result<&OsStr, CoreError> {
        self.original_path
            .file_name()
            .ok_or_else(|| denied("bad_name"))
    }
    fn parent(&self) -> Result<&Path, CoreError> {
        self.original_path
            .parent()
            .ok_or_else(|| denied("bad_parent"))
    }
    fn verified(&self, files: &File) -> Result<File, CoreError> {
        let file = guard::regular(files, self.relative_path.as_os_str())?;
        let meta = file.metadata().map_err(io)?;
        if meta.len() != self.size_bytes
            || Some(meta.mode()) != self.unix_mode
            || checksum(&file)? != self.sha256
        {
            return Err(denied("integrity_check_failed"));
        }
        Ok(file)
    }
    fn destination(&self) -> Result<File, CoreError> {
        policy::approved_destination(&self.rule_id, &self.original_path)?;
        let parent = guard::directory(self.parent()?, false)?;
        if self.filtered_hash.is_some() {
            sidecars(&parent, self.name()?)?;
        }
        if !guard::absent(&parent, self.name()?)? {
            let Some(expected) = &self.filtered_hash else {
                return Err(denied("restore_conflict"));
            };
            if checksum(&guard::regular(&parent, self.name()?)?)? != *expected {
                return Err(denied("restore_conflict"));
            }
        }
        Ok(parent)
    }
}

impl Session {
    fn load(&self, id: &str) -> Result<(QuarantineManifest, &'static str), CoreError> {
        let mut state = None;
        for name in [MANIFEST, JOURNAL, RESTORING] {
            if !guard::absent(&self.dir, OsStr::new(name))? && state.replace(name).is_some() {
                return Err(denied("ambiguous_session"));
            }
        }
        let state = state.ok_or_else(|| denied("missing_manifest"))?;
        let file = guard::regular(&self.dir, OsStr::new(state))?;
        let legacy = guard::absent(&self.dir, OsStr::new(DIGEST))?;
        let mut bytes = Vec::new();
        file.take(256 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() > 256 * 1024 * 1024 {
            return Err(denied("oversized_manifest"));
        }
        if !legacy {
            let mut expected = String::new();
            guard::regular(&self.dir, OsStr::new(DIGEST))?
                .take(65)
                .read_to_string(&mut expected)
                .map_err(io)?;
            if hex::encode(Sha256::digest(&bytes)) != expected {
                return Err(denied("manifest_integrity"));
            }
        }
        let mut m: QuarantineManifest = serde_json::from_slice(&bytes).map_err(io)?;
        let mut seen = HashSet::new();
        let mut sum = 0_u64;
        for (index, item) in m.files.iter_mut().enumerate() {
            // Legacy manifests have no per-file rule ID. Recover only original
            // names that a current built-in rule independently authorizes.
            if legacy {
                let name = item.name()?.to_str().ok_or_else(|| denied("bad_name"))?;
                let Some((number, original)) =
                    item.relative_path.to_str().and_then(|s| s.split_once('_'))
                else {
                    return Err(denied("legacy_name"));
                };
                if !item.rule_id.is_empty()
                    || number.len() < 5
                    || !number.bytes().all(|b| b.is_ascii_digit())
                    || original != name
                {
                    return Err(denied("invalid_legacy_manifest"));
                }
                item.rule_id = m
                    .rule_ids
                    .iter()
                    .find(|id| {
                        policy::TRUSTED.iter().any(|r| r.id == **id)
                            && policy::approved_destination(id, &item.original_path).is_ok()
                    })
                    .ok_or_else(|| denied("legacy_recovery_required"))?
                    .clone();
            }
            if !guard::leaf(&item.relative_path)
                || (!legacy && item.relative_path != Path::new(&format!("{index:08}")))
                || !m.rule_ids.contains(&item.rule_id)
                || !seen.insert(item.original_path.clone())
                || item.filtered_hash.is_some() != policy::cookie_domains(&item.rule_id).is_some()
            {
                return Err(denied("invalid_manifest"));
            }
            policy::approved_destination(&item.rule_id, &item.original_path)?;
            sum = sum
                .checked_add(item.size_bytes)
                .ok_or_else(|| denied("overflow"))?;
        }
        if m.session_id != id || m.total_bytes != sum || m.created_at <= 0 {
            return Err(denied("invalid_manifest"));
        }
        if state != MANIFEST {
            let names = guard::entries(&self.files)?
                .into_iter()
                .collect::<HashSet<_>>();
            m.files
                .retain(|f| names.contains(f.relative_path.as_os_str()));
            m.total_bytes = m.files.iter().map(|f| f.size_bytes).sum();
        }
        if guard::entries(&self.files)?.len() != m.files.len() {
            return Err(denied("unexpected_files"));
        }
        Ok((m, state))
    }

    fn finish(&self, id: &str, state: &str) -> Result<(), CoreError> {
        sys::unlinkat(&self.dir, "files", AtFlags::REMOVEDIR).map_err(io)?;
        sys::unlinkat(&self.dir, state, AtFlags::empty()).map_err(io)?;
        if !guard::absent(&self.dir, OsStr::new(DIGEST))? {
            sys::unlinkat(&self.dir, DIGEST, AtFlags::empty()).map_err(io)?;
        }
        sys::unlinkat(&self.base, id, AtFlags::REMOVEDIR).map_err(io)?;
        self.base.sync_all().map_err(io)
    }
}

/// A rename never overwrites. Verify the actual inode after the syscall as
/// Linux has no rename-if-inode primitive. Roll back a raced name without
/// overwriting a newcomer. On failure leave the journal and recovery bytes.
fn transfer(
    src: &File,
    name: &OsStr,
    dst: &File,
    target: &OsStr,
    file: &File,
    item: &QuarantinedFile,
) -> Result<(), CoreError> {
    let before = file.metadata().map_err(io)?;
    match rename(src, name, dst, target) {
        Ok(()) => {
            let verified = guard::regular(dst, target).and_then(|f| {
                let m = f.metadata().map_err(io)?;
                if m.dev() != before.dev()
                    || m.ino() != before.ino()
                    || checksum(&f)? != item.sha256
                {
                    return Err(denied("identity_changed"));
                }
                Ok(())
            });
            if let Err(e) = verified {
                rename(dst, target, src, name).map_err(io)?;
                return Err(e);
            }
        }
        Err(Errno::XDEV) => {
            // Publish the verified copy before detaching the source name.
            // Claim the latter inside a private directory on its own mount.
            let mut copy = guard::create_file(dst, target)?;
            let mut reader = file;
            reader.rewind().map_err(io)?;
            std::io::copy(&mut reader, &mut copy).map_err(io)?;
            sys::fchmod(&copy, Mode::from_bits_truncate(before.mode() & 0o777)).map_err(io)?;
            copy.sync_all().map_err(io)?;
            if checksum(&copy)? != item.sha256 {
                return Err(denied("copy_integrity"));
            }
            let published = guard::regular(dst, target)?.metadata().map_err(io)?;
            let copied = copy.metadata().map_err(io)?;
            if published.dev() != copied.dev() || published.ino() != copied.ino() {
                return Err(denied("copy_replaced"));
            }
            dst.sync_all().map_err(io)?;
            let claim = format!(".atp-claim-{}-{}", std::process::id(), before.ino());
            sys::mkdirat(src, &claim, Mode::RWXU).map_err(io)?;
            let temp = guard::child(src, OsStr::new(&claim))?;
            private(&temp)?;
            rename(src, name, &temp, OsStr::new("original")).map_err(io)?;
            let verified = guard::regular(&temp, OsStr::new("original")).and_then(|f| {
                let m = f.metadata().map_err(io)?;
                if before.ino() != m.ino()
                    || before.dev() != m.dev()
                    || checksum(&f)? != item.sha256
                {
                    return Err(denied("identity_changed"));
                }
                Ok(())
            });
            if let Err(e) = verified {
                rename(&temp, OsStr::new("original"), src, name).map_err(io)?;
                return Err(e);
            }
            sys::unlinkat(&temp, "original", AtFlags::empty()).map_err(io)?;
            sys::unlinkat(src, &claim, AtFlags::REMOVEDIR).map_err(io)?;
        }
        Err(e) => return Err(io(e)),
    }
    dst.sync_all().map_err(io)?;
    src.sync_all().map_err(io)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn candidate(path: &Path) -> Candidate {
        policy::TRUSTED
            .iter()
            .find(|r| r.id == "system-thumbnails")
            .unwrap()
            .observe(path)
            .unwrap()
    }
    fn hash(path: &Path) -> Result<String, CoreError> {
        checksum(&File::open(path).unwrap())
    }

    fn create_test_env(name: &str) -> (PathBuf, PathBuf) {
        let base_tmp = guard::home().unwrap();
        let quarantine_dir = base_tmp.join("quarantine");
        let work_dir = base_tmp.join(".cache/thumbnails").join(name);
        let _ = fs::create_dir_all(&quarantine_dir);
        let _ = fs::create_dir_all(&work_dir);
        (quarantine_dir, work_dir)
    }

    #[test]
    fn test_stage_and_restore_cycle_with_parity() {
        if !crate::isolated() {
            return;
        }
        let (quarantine_dir, work_dir) = create_test_env("stage_restore");
        let store = QuarantineStore::new(quarantine_dir.clone());

        // Create 2 sample files
        let file_a = work_dir.join("test_file_a.txt");
        let file_b = work_dir.join("test_file_b.bin");
        fs::write(&file_a, b"Sample text content for undo engine test").unwrap();
        fs::write(&file_b, vec![0xCA, 0xFE, 0xBA, 0xBE, 0x01, 0x02, 0x03]).unwrap();

        let original_hash_a = hash(&file_a).unwrap();
        let original_hash_b = hash(&file_b).unwrap();

        let session_id = "session_cycle_1";
        let manifest = store
            .stage_files(session_id, &[candidate(&file_a), candidate(&file_b)])
            .expect("Staging must succeed");

        assert_eq!(manifest.files.len(), 2);
        assert!(!file_a.exists(), "Original file A should have been moved");
        assert!(!file_b.exists(), "Original file B should have been moved");

        // Sub-second undo performance verification (< 200ms)
        let start = std::time::Instant::now();
        let restore_res = store
            .restore_session(session_id)
            .expect("Restore must succeed");
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_millis() < 200,
            "Sub-second undo must finish within 200ms, took {:?}",
            elapsed
        );

        assert!(restore_res.success);
        assert_eq!(restore_res.files_affected, 2);

        assert!(file_a.exists(), "File A must be restored");
        assert!(file_b.exists(), "File B must be restored");

        let restored_hash_a = hash(&file_a).unwrap();
        let restored_hash_b = hash(&file_b).unwrap();

        assert_eq!(original_hash_a, restored_hash_a, "Hash parity check file A");
        assert_eq!(original_hash_b, restored_hash_b, "Hash parity check file B");

        // Clean up
        let _ = fs::remove_dir_all(&quarantine_dir);
        let _ = fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn test_stage_refuses_protected_files() {
        if !crate::isolated() {
            return;
        }
        let (quarantine_dir, work_dir) = create_test_env("refuse_protected");
        let store = QuarantineStore::new(quarantine_dir.clone());

        let safe_file = work_dir.join("safe.tmp");
        let protected = work_dir.join("nested");
        fs::create_dir(&protected).unwrap();
        let private = protected.join("draft");
        fs::write(&private, b"draft").unwrap();
        fs::write(&safe_file, b"safe data").unwrap();
        let candidates = [candidate(&safe_file), candidate(&private)];
        fs::write(protected.join(".git"), "gitdir: elsewhere").unwrap();
        let res = store.stage_files("session_fail", &candidates);
        assert_eq!(fs::read(private).unwrap(), b"draft");
        assert!(
            res.is_err(),
            "Must reject entire staging if any protected path is present"
        );
        assert!(
            safe_file.exists(),
            "Safe file should remain untouched due to pre-validation failure"
        );

        let _ = fs::remove_dir_all(&quarantine_dir);
        let _ = fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn test_purge_session() {
        if !crate::isolated() {
            return;
        }
        let (quarantine_dir, work_dir) = create_test_env("purge_test");
        let store = QuarantineStore::new(quarantine_dir.clone());

        let file_a = work_dir.join("purge_me.tmp");
        fs::write(&file_a, b"purge content").unwrap();

        let session_id = "session_purge_1";
        store
            .stage_files(session_id, &[candidate(&file_a)])
            .unwrap();

        assert!(store.manifest_path(session_id).exists());

        let purged_bytes = store.purge_session(session_id).unwrap();
        assert_eq!(purged_bytes, 13);
        assert_eq!(store.purge_session(session_id).unwrap(), 0);
        assert!(
            !store.session_path(session_id).exists(),
            "Session dir must be gone"
        );

        let _ = fs::remove_dir_all(&quarantine_dir);
        let _ = fs::remove_dir_all(&work_dir);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    #[test]
    fn retention_includes_the_exact_boundary_and_never_future_sessions() {
        assert!(!expired(100, 99));
        assert!(!expired(100, 99 + RETENTION));
        assert!(expired(100, 100 + RETENTION));
        assert!(!expired(i64::MIN, i64::MAX));
    }

    #[test]
    fn cross_device_copy_checks_bytes_and_never_overwrites() {
        use std::fs;
        let src = tempfile::tempdir().unwrap();
        let Ok(dst) = tempfile::tempdir_in("/tmp") else {
            return;
        };
        let from = File::open(src.path()).unwrap();
        let to = File::open(dst.path()).unwrap();
        let path = src.path().join("source");
        fs::write(&path, "test").unwrap();
        let file = File::open(&path).unwrap();
        let dest = dst.path().join("copy");
        let item = QuarantinedFile {
            original_path: path.clone(),
            relative_path: "copy".into(),
            size_bytes: 4,
            sha256: checksum(&file).unwrap(),
            unix_mode: Some(file.metadata().unwrap().mode()),
            rule_id: "fixture".into(),
            filtered_hash: None,
            cookies_removed: 0,
        };
        fs::write(&dest, "conflict").unwrap();
        assert!(
            transfer(
                &from,
                OsStr::new("source"),
                &to,
                OsStr::new("copy"),
                &file,
                &item
            )
            .is_err()
        );
        assert_eq!(fs::read(&dest).unwrap(), b"conflict");
        assert_eq!(fs::read(&path).unwrap(), b"test");
        fs::remove_file(&dest).unwrap();
        eprintln!(
            "distinct device IDs: {}",
            from.metadata().unwrap().dev() != to.metadata().unwrap().dev()
        );
        transfer(
            &from,
            OsStr::new("source"),
            &to,
            OsStr::new("copy"),
            &file,
            &item,
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"test");
        assert!(!path.exists());
    }
}
