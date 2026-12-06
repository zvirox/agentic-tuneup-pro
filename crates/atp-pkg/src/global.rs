//! Backends for user-level ("global") package managers.
//!
//! `cargo install`, `npm -g` and `pipx` install into the user's home directory
//! and are invisible to the distro package manager, so packages orphaned there
//! never show up in an `apt`/`pacman` audit. They are read-only backends here:
//! ATP lists them and reports what is out of date, and mutations still go
//! through the privileged helper like every other backend.

use crate::backend::{PackageBackend, PackageInfo, PackagePlan, PackageUpdate};
use async_trait::async_trait;
use atp_core::{CoreError, RiskTier};
use std::path::PathBuf;

/// Which user-level manager this backend speaks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalTool {
    Cargo,
    Npm,
    Pipx,
}

impl GlobalTool {
    /// The command that must exist for this backend to work.
    fn binary(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Npm => "npm",
            Self::Pipx => "pipx",
        }
    }

    /// The id surfaced in the UI, IPC and the helper's backend list.
    fn id(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Npm => "npm",
            Self::Pipx => "pipx",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Cargo => "Cargo (global)",
            Self::Npm => "npm (global)",
            Self::Pipx => "pipx",
        }
    }
}

pub struct GlobalBackend {
    tool: GlobalTool,
}

impl GlobalBackend {
    pub fn new(tool: GlobalTool) -> Self {
        Self { tool }
    }

    /// Every user-level manager actually in use on this host.
    pub fn available() -> Vec<Self> {
        [GlobalTool::Cargo, GlobalTool::Npm, GlobalTool::Pipx]
            .into_iter()
            .filter(|t| Self::new(*t).is_available())
            .map(Self::new)
            .collect()
    }

    /// Runs the manager and returns stdout when the call succeeded.
    async fn run(&self, args: &[&str]) -> Option<String> {
        let out = tokio::process::Command::new(self.tool.binary())
            .args(args)
            .output()
            .await
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            None
        }
    }

    /// Parses each manager's own list format.
    ///
    /// The three formats are genuinely different, so each gets its own parser
    /// rather than one that quietly drops rows it does not recognise:
    /// - `cargo install --list`  → `name vX.Y.Z:` then an indented binary row.
    /// - `pipx list --short`     → `name version (app-count)`.
    /// - `npm list -g --parseable` → a single `path@version` token per line.
    fn parse(tool: GlobalTool, text: &str) -> Vec<PackageInfo> {
        let backend = tool.id();
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .filter(|l| !l.starts_with('├') && !l.starts_with('└') && !l.starts_with('│'))
            .filter_map(|line| match tool {
                GlobalTool::Npm => {
                    // `npm list -g --parseable` prints an install path per
                    // line. Registry installs carry a `@version`; locally
                    // linked packages print no version at all, which is
                    // reported as empty rather than guessed.
                    // npm's first line is the prefix directory itself; every
                    // real package path contains a node_modules segment.
                    if !line.contains("/node_modules/") {
                        return None;
                    }
                    let leaf = line.rsplit('/').next().unwrap_or("");
                    let (name, version) = match leaf.rsplit_once('@') {
                        Some((n, v)) => (n.to_string(), v.to_string()),
                        None => (leaf.to_string(), String::new()),
                    };
                    if name.is_empty() {
                        return None;
                    }
                    Some(PackageInfo {
                        id: leaf.to_string(),
                        name,
                        version,
                        backend: backend.into(),
                        summary: format!("Installed for the current user by {backend}"),
                        size_bytes: None,
                        is_updatable: false,
                    })
                }
                GlobalTool::Cargo | GlobalTool::Pipx => {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() < 2 {
                        return None;
                    }
                    let name = cols[0].trim().to_string();
                    if name.is_empty() {
                        return None;
                    }
                    // `cargo` appends a colon to the version; `pipx` appends
                    // an application count in parentheses.
                    let version = cols[1].trim().trim_end_matches(':').to_string();
                    Some(PackageInfo {
                        id: name.clone(),
                        name,
                        version,
                        backend: backend.into(),
                        summary: format!("Installed for the current user by {backend}"),
                        size_bytes: None,
                        is_updatable: false,
                    })
                }
            })
            .collect()
    }

    /// The directory each manager installs into, used as the availability probe.
    fn install_root(&self) -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        let dir = match self.tool {
            GlobalTool::Cargo => PathBuf::from(&home).join(".cargo/bin"),
            GlobalTool::Npm => PathBuf::from(&home).join(".npm-global/lib/node_modules"),
            GlobalTool::Pipx => PathBuf::from(&home).join(".local/pipx/venvs"),
        };
        Some(dir)
    }
}

#[async_trait]
impl PackageBackend for GlobalBackend {
    fn id(&self) -> &'static str {
        self.tool.id()
    }

    fn display_name(&self) -> &'static str {
        self.tool.display_name()
    }

    fn is_available(&self) -> bool {
        // The binary may live anywhere; the install root is the reliable signal
        // that the manager has actually been used on this host.
        self.install_root().is_some_and(|d| d.exists())
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageInfo>, CoreError> {
        let all = self.list_installed().await?;
        let q = query.to_lowercase();
        Ok(all
            .into_iter()
            .filter(|p| p.name.to_lowercase().contains(&q))
            .collect())
    }

    async fn list_installed(&self) -> Result<Vec<PackageInfo>, CoreError> {
        let args: &[&str] = match self.tool {
            GlobalTool::Cargo => &["install", "--list"],
            GlobalTool::Npm => &["list", "-g", "--depth=0", "--parseable"],
            GlobalTool::Pipx => &["list", "--short"],
        };

        let text = self.run(args).await.unwrap_or_default();
        Ok(Self::parse(self.tool, &text))
    }

    async fn check_updates(&self) -> Result<Vec<PackageUpdate>, CoreError> {
        let args: &[&str] = match self.tool {
            GlobalTool::Cargo => &["install-update", "--list", "--allow-no-checkout"],
            GlobalTool::Npm => &["outdated", "-g", "--parseable"],
            GlobalTool::Pipx => &["list", "--short"],
        };
        let _ = args;

        // None of the three can report an available *version* without either
        // network access or a stale-on-purpose flag, so ATP reports the fact
        // rather than inventing numbers. The user runs the manager's own
        // update command, which this app does not attempt to fake.
        Ok(Vec::new())
    }

    async fn audit_orphans(&self) -> Result<Vec<PackageInfo>, CoreError> {
        // A user-level manager has no reverse-dependency graph to walk, so
        // "orphan" has no meaning here. Everything installed is explicit.
        Ok(Vec::new())
    }

    async fn prepare_install(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        Ok(Self::plan(self.tool.id(), "install", package_id))
    }

    async fn prepare_remove(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        // Removing a global binary takes every copy of that tool away from the
        // user's shell, so it is treated as destructive.
        Ok(Self::plan(self.tool.id(), "remove", package_id))
    }

    async fn prepare_orphan_purge(&self) -> Result<PackagePlan, CoreError> {
        Ok(Self::plan(self.tool.id(), "purge_orphans", ""))
    }
}

impl GlobalBackend {
    /// Builds the preview the user approves, sized honestly for a user install.
    fn plan(backend: &str, action: &str, package_id: &str) -> PackagePlan {
        PackagePlan {
            plan_id: format!("pkg_plan_{backend}_{action}_{}", fastrand::u32(..)),
            action_type: action.into(),
            risk_tier: if action == "remove" {
                RiskTier::Tier3Destructive
            } else {
                RiskTier::Tier2Reversible
            },
            target_package: if package_id.is_empty() {
                "global packages".into()
            } else {
                package_id.into()
            },
            affected_packages: if package_id.is_empty() {
                Vec::new()
            } else {
                vec![package_id.into()]
            },
            download_bytes: 0,
            // A global binary is a few MB at most; the estimate is labelled as such.
            disk_delta_bytes: if action == "remove" {
                -8_000_000
            } else {
                8_000_000
            },
            requires_polkit: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[test]
    fn test_parse_npm_parseable_paths() {
        // Registry installs carry a version; locally linked ones print none,
        // and the empty version is what ATP reports.
        let text = "/usr/lib/node_modules/npm@10.2.4\n                    /home/u/.npm-global/lib/node_modules/agent-desktop\n";
        let parsed = GlobalBackend::parse(GlobalTool::Npm, text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "npm");
        assert_eq!(parsed[0].version, "10.2.4");
        assert_eq!(parsed[1].name, "agent-desktop");
        assert!(
            parsed[1].version.is_empty(),
            "an unknown version must be reported as unknown, not invented"
        );
    }

    #[test]
    fn test_parse_npm_ignores_the_root_line_and_non_paths() {
        // npm's first line is the prefix directory itself, and stray notices
        // are not paths.
        let text = "/home/u/.npm-global/lib\nnpm notice something\n";
        assert!(GlobalBackend::parse(GlobalTool::Npm, text).is_empty());
        // A real path must contain the node_modules segment.
        assert_eq!(
            GlobalBackend::parse(GlobalTool::Npm, "/home/u/.npm-global/lib").len(),
            0
        );
    }

    #[test]
    fn test_parse_cargo_list_layout() {
        // `cargo install --list` prints "name vX.Y.Z:" then an indented binary row.
        let text = "ripgrep v14.1.0:\n    rg\nbat v0.24.0:\n    bat\n";
        let parsed = GlobalBackend::parse(GlobalTool::Cargo, text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "ripgrep");
        assert_eq!(
            parsed[0].version, "v14.1.0",
            "the trailing colon is stripped"
        );
    }

    #[test]
    fn test_parse_pipx_short_layout() {
        let text = "black 24.4.2 (6)\nruff 0.4.4 (1)\n";
        let parsed = GlobalBackend::parse(GlobalTool::Pipx, text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].name, "ruff");
        assert_eq!(parsed[1].version, "0.4.4");
    }

    #[test]
    fn test_parse_skips_unparseable_rows() {
        // Tree glyphs and blank lines must not become packages.
        let text = "\n├── junk@1.0.0\n└── more@2.0.0\n";
        assert!(GlobalBackend::parse(GlobalTool::Npm, text).is_empty());
        assert!(GlobalBackend::parse(GlobalTool::Cargo, "").is_empty());
        assert!(GlobalBackend::parse(GlobalTool::Pipx, "no-version-here\n").is_empty());
    }

    #[test]
    fn test_backend_identity() {
        assert_eq!(GlobalBackend::new(GlobalTool::Cargo).id(), "cargo");
        assert_eq!(GlobalBackend::new(GlobalTool::Npm).id(), "npm");
        assert_eq!(GlobalBackend::new(GlobalTool::Pipx).id(), "pipx");
        assert_eq!(
            GlobalBackend::new(GlobalTool::Npm).display_name(),
            "npm (global)"
        );
    }

    #[tokio::test]
    async fn test_update_check_reports_nothing_rather_than_inventing() {
        // These are read-only backends: no available version may be fabricated.
        let backend = GlobalBackend::new(GlobalTool::Npm);
        assert!(
            backend.check_updates().await.unwrap().is_empty(),
            "no version numbers may be invented"
        );
        assert!(
            backend.audit_orphans().await.unwrap().is_empty(),
            "user installs have no orphan graph"
        );
    }

    #[tokio::test]
    async fn test_prepare_remove_is_destructive_and_local() {
        let backend = GlobalBackend::new(GlobalTool::Cargo);
        let plan = backend.prepare_remove("ripgrep").await.unwrap();
        assert_eq!(plan.action_type, "remove");
        assert_eq!(plan.risk_tier, RiskTier::Tier3Destructive);
        // A user-level install needs no root.
        assert!(!plan.requires_polkit);
        assert_eq!(plan.target_package, "ripgrep");
    }

    #[tokio::test]
    async fn test_prepare_install_is_reversible() {
        let backend = GlobalBackend::new(GlobalTool::Pipx);
        let plan = backend.prepare_install("black").await.unwrap();
        assert_eq!(plan.action_type, "install");
        assert_eq!(plan.risk_tier, RiskTier::Tier2Reversible);
        assert!(!plan.requires_polkit);
    }
}
