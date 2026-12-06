//! Hard-link-aware duplicate finder.
//!
//! Two problems this solves that a naive "hash everything" scan gets wrong:
//!
//! 1. **Hard links.** The same inode can appear under many names. Hashing each
//!    name reports every one as a duplicate, so you "save" N x the file size
//!    when the real saving is (N-1) x. Grouping by `(dev, inode)` first makes
//!    the reported saving honest.
//! 2. **Cheap pre-filter.** Files of unique sizes cannot be duplicates, so
//!    sizes are grouped before anything is hashed, and only groups with more
//!    than one member are read.

use atp_core::CoreError;
use atp_safety::ProtectedValidator;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// One set of identical files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    /// The file whose name is kept; the others are offered as removable.
    pub keep: PathBuf,
    /// Every other path with the same content, hardest-linked counted honestly.
    pub duplicates: Vec<PathBuf>,
    pub size_bytes: u64,
    /// Bytes actually freed if the duplicates were removed.
    ///
    /// This is `size_bytes * (duplicates)`, not `size_bytes * (duplicates + 1)`,
    /// because one copy must stay.
    pub reclaimable_bytes: u64,
}

/// Large files that are not duplicated, for the "what is eating my disk" view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFile {
    pub path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub large_files: Vec<LargeFile>,
    pub files_scanned: usize,
    pub bytes_scanned: u64,
}

impl DuplicateReport {
    /// Total bytes reclaimable across every group.
    #[must_use]
    pub fn reclaimable_bytes(&self) -> u64 {
        self.groups.iter().map(|g| g.reclaimable_bytes).sum()
    }
}

/// Minimum file size considered, so directory noise is not scanned.
const MIN_DUPLICATE_BYTES: u64 = 4 * 1024;
/// Only files at or above this land in the large-file list.
const LARGE_FILE_BYTES: u64 = 200 * 1024 * 1024;
/// Cap on how many large files are reported.
const MAX_LARGE_FILES: usize = 100;

pub struct DuplicateFinder;

impl DuplicateFinder {
    pub fn new() -> Self {
        Self
    }

    /// Scans `roots` for duplicate and large files.
    ///
    /// Everything under a protected path is skipped, so the scan can never be
    /// pointed at credentials or OS directories.
    pub fn scan(&self, roots: &[PathBuf]) -> Result<DuplicateReport, CoreError> {
        // 1. Walk once, grouping candidates by size. Files whose size is unique
        //    are dropped here without being read.
        let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
        let mut large_files = Vec::new();
        let mut files_scanned = 0usize;
        let mut bytes_scanned = 0u64;

        for root in roots {
            self.walk(root, &mut |path, size| {
                if ProtectedValidator::validate(&path).is_err() {
                    return;
                }
                files_scanned += 1;
                bytes_scanned += size;
                by_size.entry(size).or_default().push(path.clone());

                if size >= LARGE_FILE_BYTES {
                    large_files.push(LargeFile {
                        path,
                        size_bytes: size,
                    });
                }
            })?;
        }

        // 2. Only sizes with more than one file can hold duplicates, and only
        //    above the floor, so the hash pass reads as little as possible.
        let candidates: Vec<PathBuf> = by_size
            .into_iter()
            .filter(|(size, paths)| *size >= MIN_DUPLICATE_BYTES && paths.len() > 1)
            .flat_map(|(_, paths)| paths)
            .collect();

        // 3. Hash each candidate, then group by (size, digest).
        let mut by_digest: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
        for path in &candidates {
            let Some(digest) = self.hash_file(path) else {
                continue;
            };
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                continue;
            };
            by_digest
                .entry((meta.len(), digest))
                .or_default()
                .push(path.clone());
        }

        // 4. Build groups, collapsing hard links so the saving is honest.
        let mut groups = Vec::new();
        for ((size, _), paths) in by_digest {
            if paths.len() < 2 {
                continue;
            }

            // Distinct inodes: hard links to one inode are one physical file.
            let mut inode_to_path: HashMap<(u64, u64), Vec<PathBuf>> = HashMap::new();
            for path in &paths {
                if let Ok(meta) = std::fs::symlink_metadata(path) {
                    inode_to_path
                        .entry((meta.dev(), meta.ino()))
                        .or_default()
                        .push(path.clone());
                }
            }

            let distinct: Vec<PathBuf> = inode_to_path
                .into_values()
                .map(|mut names| {
                    names.sort();
                    names.remove(0)
                })
                .collect();

            if distinct.len() < 2 {
                continue;
            }

            let mut distinct = distinct;
            distinct.sort();
            let keep = distinct.remove(0);
            let reclaimable_bytes = size * distinct.len() as u64;

            groups.push(DuplicateGroup {
                keep,
                duplicates: distinct,
                size_bytes: size,
                reclaimable_bytes,
            });
        }

        groups.sort_by_key(|g| std::cmp::Reverse(g.reclaimable_bytes));
        large_files.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));
        large_files.truncate(MAX_LARGE_FILES);

        Ok(DuplicateReport {
            groups,
            large_files,
            files_scanned,
            bytes_scanned,
        })
    }

    /// Walks `root` depth-first, calling `visit` for every regular file.
    fn walk(
        &self,
        root: &std::path::Path,
        visit: &mut dyn FnMut(PathBuf, u64),
    ) -> Result<(), CoreError> {
        let Ok(meta) = std::fs::symlink_metadata(root) else {
            return Ok(());
        };
        if meta.is_file() {
            visit(root.to_path_buf(), meta.len());
            return Ok(());
        }
        if !meta.is_dir() {
            return Ok(());
        }

        let Ok(entries) = std::fs::read_dir(root) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // Never follow symlinks: a loop would scan forever, and a link into
            // a protected path must not be reachable.
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if ProtectedValidator::validate(&path).is_err() {
                continue;
            }
            if meta.is_dir() {
                self.walk(&path, visit)?;
            } else if meta.is_file() {
                visit(path, meta.len());
            }
        }
        Ok(())
    }

    /// Streams a file through SHA-256, reading in chunks.
    fn hash_file(&self, path: &std::path::Path) -> Option<String> {
        use std::io::Read;
        let mut file = std::fs::File::open(path).ok()?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hasher.update(&buf[..n]),
                Err(_) => return None,
            }
        }
        Some(format!("{:x}", hasher.finalize()))
    }
}

impl Default for DuplicateFinder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("atp_dupe_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn test_reports_one_physical_copy_for_hard_links() {
        let dir = tmp("hardlink");
        let a = dir.join("a.bin");
        fs::write(&a, vec![b'x'; 4096]).unwrap();
        let b = dir.join("b.bin");
        fs::hard_link(&a, &b).unwrap();
        // A third name for the same inode.
        let c = dir.join("c.bin");
        fs::hard_link(&a, &c).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();

        // Three names for one inode: there is nothing removable, so no
        // duplicate group is reported at all. A group with one member would be
        // noise that pretends an opportunity exists.
        assert!(
            report.groups.is_empty(),
            "hard links must not read as duplicate savings"
        );
        assert_eq!(report.reclaimable_bytes(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reports_true_saving_for_distinct_copies() {
        let dir = tmp("copies");
        let content = vec![b'y'; 8192];
        fs::write(dir.join("one.bin"), &content).unwrap();
        fs::write(dir.join("two.bin"), &content).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        assert_eq!(report.groups.len(), 1);
        let g = &report.groups[0];
        assert_eq!(g.duplicates.len(), 1);
        // One copy must stay, so the saving is exactly one file's size.
        assert_eq!(g.reclaimable_bytes, 8192);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_same_size_different_content_is_not_a_duplicate() {
        let dir = tmp("same-size");
        fs::write(dir.join("a.bin"), vec![b'a'; 4096]).unwrap();
        fs::write(dir.join("b.bin"), vec![b'b'; 4096]).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        assert!(report.groups.is_empty(), "same size is not same content");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_small_files_are_not_scanned_for_duplicates() {
        let dir = tmp("small");
        fs::write(dir.join("a.txt"), b"same").unwrap();
        fs::write(dir.join("b.txt"), b"same").unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        assert!(report.groups.is_empty(), "below the floor they are noise");
        // They were still counted as scanned, and they are not large files.
        assert_eq!(report.files_scanned, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_large_files_are_reported() {
        let dir = tmp("large");
        let big = vec![0u8; (LARGE_FILE_BYTES as usize) + 1];
        fs::write(dir.join("big.iso"), &big).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        assert_eq!(report.large_files.len(), 1);
        assert_eq!(report.large_files[0].size_bytes, big.len() as u64);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_protected_paths_are_skipped() {
        let dir = tmp("protected");
        let secret = dir.join(".ssh");
        fs::create_dir_all(&secret).unwrap();
        fs::write(secret.join("id_ed25519"), vec![b'k'; 8192]).unwrap();
        fs::write(dir.join("id_ed25519"), vec![b'k'; 8192]).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        // The copy outside .ssh must not be grouped with the key.
        for g in &report.groups {
            assert!(
                !g.keep.starts_with(&secret)
                    && !g.duplicates.iter().any(|d| d.starts_with(&secret)),
                "a protected path must never appear in a duplicate group"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_symlinks_are_not_followed() {
        let dir = tmp("symlink");
        let real = dir.join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("data.bin"), vec![b'z'; 8192]).unwrap();
        let linked = dir.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &linked).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.join("linked")]).unwrap();
        // Following the link would scan the real directory too.
        assert_eq!(report.files_scanned, 0, "a symlinked root is not walked");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_report_totals_sum_groups() {
        let dir = tmp("totals");
        let content = vec![b'q'; 4096];
        fs::write(dir.join("a1"), &content).unwrap();
        fs::write(dir.join("a2"), &content).unwrap();
        fs::write(dir.join("a3"), &content).unwrap();
        let other = vec![b'w'; 6144];
        fs::write(dir.join("b1"), &other).unwrap();
        fs::write(dir.join("b2"), &other).unwrap();

        let report = DuplicateFinder::new().scan(&[dir.clone()]).unwrap();
        // Two groups: three copies of 4096 and two of 6144.
        assert_eq!(report.groups.len(), 2);
        // Savings: 2 x 4096 + 1 x 6144
        assert_eq!(report.reclaimable_bytes(), 4096 * 2 + 6144);
        let _ = fs::remove_dir_all(&dir);
    }
}
