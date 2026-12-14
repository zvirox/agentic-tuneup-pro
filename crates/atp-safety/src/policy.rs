//! The allowlist is compiled into the binary. User TOML cannot grant a new
//! directory capability, change a built-in rule, or drop an application lock.
use crate::guard::{self, denied, io};
use atp_core::{CoreError, RiskTier};
use glob::{MatchOptions, Pattern};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerRule {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub requires_closed: Vec<String>,
    pub risk_tier: u8,
    pub explanation: String,
    /// Host suffixes whose cookies survive this rule.
    ///
    /// Filter a private image and quarantine the original before publishing.
    #[serde(default)]
    pub keep_domains: Vec<String>,
}

impl CleanerRule {
    /// True when this rule preserves the cookies of the listed domains.
    #[must_use]
    pub fn preserves_cookies(&self) -> bool {
        !self.keep_domains.is_empty()
    }
}

impl CleanerRule {
    pub fn get_risk_tier(&self) -> RiskTier {
        match self.risk_tier {
            1 => RiskTier::Tier1Safe,
            3 => RiskTier::Tier3Destructive,
            _ => RiskTier::Tier2Reversible,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleFile {
    pub rule: Vec<CleanerRule>,
}

pub const EMBEDDED_RULES: &[&str] = &[
    include_str!("../../../rules/app_caches.toml"),
    include_str!("../../../rules/browser_data.toml"),
    include_str!("../../../rules/browsers.toml"),
    include_str!("../../../rules/dev_artifacts.toml"),
    include_str!("../../../rules/package_caches.toml"),
    include_str!("../../../rules/system.toml"),
];

pub(crate) static TRUSTED: LazyLock<Vec<CleanerRule>> = LazyLock::new(|| {
    EMBEDDED_RULES
        .iter()
        .flat_map(|s| {
            toml::from_str::<RuleFile>(s)
                .expect("built-in rules must parse")
                .rule
        })
        .collect()
});

pub fn check_id(id: &str) -> Result<(), CoreError> {
    if matches!(
        id,
        "stale-node-modules"
            | "rust-target-dirs"
            | "python-pycache"
            | "system-tmp"
            | "flatpak-unused-runtimes"
            | "browsing-history"
            | "session-storage"
    ) {
        return Err(CoreError::cleaner(
            "cleaner.disabled_rule",
            format!(
                "{id} is disabled: project inactivity, disuse or safe removal cannot be established."
            ),
        ));
    }
    if id.is_empty()
        || id.len() > 96
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err(denied("invalid_rule_id"));
    }
    Ok(())
}

pub fn custom_files(dir: &Path) -> Result<Vec<String>, CoreError> {
    use std::io::Read;
    let root = match guard::directory(dir, false) {
        Err(e) if e.code == "safety.missing_directory" => return Ok(Vec::new()),
        result => result?,
    };
    let mut files = Vec::new();
    for name in guard::entries(&root)? {
        if Path::new(&name).extension().is_some_and(|s| s == "toml") {
            let mut text = String::new();
            guard::regular(&root, &name)?
                .take(1024 * 1024 + 1)
                .read_to_string(&mut text)
                .map_err(io)?;
            if text.len() > 1024 * 1024 {
                return Err(denied("oversized_rule"));
            }
            files.push(text);
        }
    }
    Ok(files)
}

#[derive(Clone, Debug)]
pub struct Scope {
    root: PathBuf,
    pattern: Pattern,
    prefix: Vec<Pattern>,
}

impl Scope {
    fn compile(raw: &str) -> Result<Self, CoreError> {
        if !guard::clean(Path::new(raw)) {
            return Err(denied("invalid_pattern"));
        }
        let (base, relative) = if let Some(tail) = raw.strip_prefix("~/") {
            (guard::home()?, tail)
        } else if let Some(tail) = raw.strip_prefix("/var/cache/") {
            (PathBuf::from("/var/cache"), tail)
        } else {
            return Err(denied("unapproved_root"));
        };
        let split = relative
            .split('/')
            .take_while(|part| !part.contains(['*', '?', '[']))
            .count()
            .min(relative.split('/').count() - 1);
        if split == 0 {
            return Err(denied("ambiguous_root"));
        }
        let (prefix, pattern) = relative.split_at(
            relative
                .match_indices('/')
                .nth(split - 1)
                .ok_or_else(|| denied("invalid_pattern"))?
                .0,
        );
        let root = base.join(prefix);
        crate::ProtectedValidator::lexical(&root)?;
        let pattern = &pattern[1..];
        crate::ProtectedValidator::lexical(Path::new(pattern))?;
        let prefix = pattern
            .split('/')
            .take_while(|part| *part != "**")
            .map(Pattern::new)
            .collect::<Result<_, _>>()
            .map_err(|_| denied("invalid_pattern"))?;
        let pattern = Pattern::new(pattern).map_err(|_| denied("invalid_pattern"))?;
        Ok(Self {
            root,
            pattern,
            prefix,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    // Restrict profile enumeration to the literal cache segments in the
    // rule. Do not open unrelated databases or walk every profile subtree.
    fn accepts(&self, path: &Path, directory: bool) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        if !directory {
            return self.matches(relative);
        }
        let count = relative.iter().count();
        if count >= self.prefix.len() && !self.pattern.as_str().contains("**") {
            return false;
        }
        relative
            .iter()
            .zip(&self.prefix)
            .all(|(part, pat)| part.to_str().is_some_and(|s| pat.matches(s)))
    }

    fn matches(&self, relative: &Path) -> bool {
        self.pattern.matches_path_with(
            relative,
            MatchOptions {
                require_literal_separator: true,
                ..MatchOptions::new()
            },
        )
    }
}

impl CleanerRule {
    pub fn validate_safety(&self) -> Result<(), CoreError> {
        check_id(&self.id)?;
        if let Some(trusted) = TRUSTED.iter().find(|r| r.id == self.id) {
            if trusted != self {
                return Err(denied("modified_builtin"));
            }
        } else if self.risk_tier != 2
            || !self.requires_closed.is_empty()
            || self.preserves_cookies()
            || !self.paths.iter().all(|p| {
                p.starts_with("~/.cache/thumbnails/") || p.starts_with("~/.cache/atp-custom/")
            })
        {
            return Err(denied("unapproved_custom_rule"));
        }
        if self.paths.is_empty() {
            return Err(denied("missing_pattern"));
        }
        for raw in &self.paths {
            Scope::compile(raw)?;
        }
        Ok(())
    }

    pub fn scopes(&self) -> Result<Vec<Scope>, CoreError> {
        self.validate_safety()?;
        self.paths.iter().map(|s| Scope::compile(s)).collect()
    }

    /// Candidates cannot be deserialized or fabricated by IPC callers.
    pub fn observe(&self, path: &Path) -> Result<Candidate, CoreError> {
        for scope in self.scopes()? {
            if !scope.accepts(path, false) {
                continue;
            }
            guard::exclude_internal(path)?;
            let file = guard::read_guarded(path)?;
            if let Some(c) = self.candidate(&scope, path, &file)? {
                return Ok(c);
            }
        }
        Err(denied("outside_rule"))
    }

    fn candidate(
        &self,
        scope: &Scope,
        path: &Path,
        file: &File,
    ) -> Result<Option<Candidate>, CoreError> {
        let Ok(relative) = path.strip_prefix(&scope.root) else {
            return Ok(None);
        };
        if !scope.matches(relative) {
            return Ok(None);
        }
        if path.to_str().is_none() {
            return Err(denied("non_utf8"));
        }
        let meta = file.metadata().map_err(io)?;
        let identity = Identity::of(&meta);
        if self.preserves_cookies() {
            let dir = guard::directory(path.parent().ok_or_else(|| denied("bad_parent"))?, false)?;
            crate::quarantine::sidecars(&dir, path.file_name().ok_or_else(|| denied("bad_name"))?)?;
            crate::cookies::check_image(file)?;
        }
        Ok(Some(Candidate {
            rule_id: self.id.clone(),
            root: scope.root.clone(),
            relative: relative.to_owned(),
            identity,
        }))
    }

    pub fn scan(&self) -> (Vec<Candidate>, std::collections::BTreeMap<String, usize>) {
        let mut candidates = Vec::new();
        let mut skipped = std::collections::BTreeMap::new();
        let scopes = match self.scopes() {
            Ok(s) => s,
            Err(e) => {
                skipped.insert(e.code, 1);
                return (candidates, skipped);
            }
        };
        for scope in scopes {
            guard::walk_matching(
                &scope.root,
                &|path, dir| scope.accepts(path, dir),
                &mut |path, file| {
                    if let Some(c) = self.candidate(&scope, path, file)? {
                        candidates.push(c);
                    }
                    Ok(())
                },
                &mut |e| *skipped.entry(e.code).or_default() += 1,
            );
        }
        candidates.sort_by_key(Candidate::path);
        (candidates, skipped)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Identity {
    pub fn of(m: &std::fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    rule_id: String,
    root: PathBuf,
    relative: PathBuf,
    pub(crate) identity: Identity,
}

impl Candidate {
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.relative)
    }
    pub fn rule(&self) -> &str {
        &self.rule_id
    }
    pub fn size(&self) -> u64 {
        self.identity.len
    }
    pub fn recheck(&self) -> Result<(), CoreError> {
        self.open().map(|_| ())
    }

    pub(crate) fn open(&self) -> Result<(File, File), CoreError> {
        let path = self.path();
        guard::check_path(&path)?;
        check_id(&self.rule_id)?;
        if !guard::clean(&self.relative) || self.relative.is_absolute() {
            return Err(denied("outside_rule"));
        }
        let dir = guard::directory(path.parent().ok_or_else(|| denied("bad_parent"))?, false)?;
        let name = path.file_name().ok_or_else(|| denied("bad_name"))?;
        if cookie_domains(&self.rule_id).is_some() {
            crate::quarantine::sidecars(&dir, name)?;
        }
        let file = guard::regular(&dir, name)?;
        if Identity::of(&file.metadata().map_err(io)?) != self.identity {
            return Err(denied("identity_changed"));
        }
        Ok((dir, file))
    }
}

pub(crate) fn approved_destination(id: &str, path: &Path) -> Result<(), CoreError> {
    check_id(id)?;
    guard::check_path(path)?;
    guard::exclude_internal(path)?;
    if let Some(rule) = TRUSTED.iter().find(|r| r.id == id) {
        for scope in rule.scopes()? {
            if path
                .strip_prefix(scope.root())
                .is_ok_and(|p| scope.matches(p))
            {
                return Ok(());
            }
        }
    } else if ["~/.cache/thumbnails/**", "~/.cache/atp-custom/**"]
        .iter()
        .any(|raw| Scope::compile(raw).is_ok_and(|s| path.starts_with(s.root())))
    {
        return Ok(());
    }
    Err(denied("outside_rule"))
}

pub(crate) fn cookie_domains(id: &str) -> Option<&'static [String]> {
    TRUSTED
        .iter()
        .find(|r| r.id == id && r.preserves_cookies())
        .map(|r| r.keep_domains.as_slice())
}
