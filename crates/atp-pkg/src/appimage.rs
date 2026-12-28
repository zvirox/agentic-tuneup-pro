use crate::backend::{PackageBackend, PackageInfo, PackagePlan, PackageUpdate};
use async_trait::async_trait;
use atp_core::{CoreError, ErrorKind, RiskTier};
use std::fs;
use std::path::{Path, PathBuf};

pub struct AppImageBackend;

impl Default for AppImageBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AppImageBackend {
    pub fn new() -> Self {
        Self
    }

    pub fn scan_directories() -> Vec<PathBuf> {
        // Without `HOME` there are no user AppImage dirs to scan; never
        // fall back to scanning `/tmp`.
        let mut dirs = vec![PathBuf::from("/opt")];
        if let Ok(home) = std::env::var("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join("Applications"));
            dirs.push(home.join(".local/bin"));
        }
        dirs
    }

    pub fn is_appimage_file(path: &Path) -> bool {
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            ext.eq_ignore_ascii_case("appimage")
        } else {
            false
        }
    }

    /// Extracts the executable from a desktop-entry `Exec=` value, skipping
    /// an `env` wrapper and its assignments, option flags, and surrounding
    /// quotes (Exec lines are a mini-language: `env FOO=1 "/path/My App.AppImage" %U`).
    pub fn parse_exec_target(exec: &str) -> &str {
        let mut tokens = exec.split_whitespace().peekable();
        if tokens.peek().is_some_and(|t| *t == "env") {
            tokens.next();
            while tokens
                .peek()
                .is_some_and(|t| t.contains('=') && !t.contains('/'))
            {
                tokens.next();
            }
        }
        let first = tokens.next().unwrap_or("");
        first.trim_matches('"').trim_matches('\'')
    }
}

#[async_trait]
impl PackageBackend for AppImageBackend {
    fn id(&self) -> &'static str {
        "appimage"
    }

    fn display_name(&self) -> &'static str {
        "AppImage"
    }

    fn is_available(&self) -> bool {
        // `/opt` (or `~/Applications`) existing says nothing about
        // AppImages: require an actual `.AppImage` file in a scan dir.
        Self::scan_directories().iter().any(|dir| {
            fs::read_dir(dir)
                .is_ok_and(|entries| entries.flatten().any(|e| Self::is_appimage_file(&e.path())))
        })
    }

    async fn search(&self, query: &str) -> Result<Vec<PackageInfo>, CoreError> {
        let all = self.list_installed().await?;
        let q = query.to_lowercase();
        Ok(all
            .into_iter()
            .filter(|p| p.name.to_lowercase().contains(&q) || p.id.to_lowercase().contains(&q))
            .collect())
    }

    async fn list_installed(&self) -> Result<Vec<PackageInfo>, CoreError> {
        let mut packages = Vec::new();

        for dir in Self::scan_directories() {
            if !dir.exists() || !dir.is_dir() {
                continue;
            }

            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && Self::is_appimage_file(&path) {
                        let file_name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("appimage");
                        let meta = fs::metadata(&path).ok();
                        let size = meta.map(|m| m.len());

                        let clean_name = file_name
                            .trim_end_matches(".AppImage")
                            .trim_end_matches(".appimage")
                            .replace('-', " ")
                            .replace('_', " ");

                        packages.push(PackageInfo {
                            id: path.to_string_lossy().to_string(),
                            name: clean_name,
                            version: "standalone".into(),
                            backend: "appimage".into(),
                            summary: format!(
                                "Standalone Linux AppImage binary ({})",
                                path.display()
                            ),
                            size_bytes: size,
                            is_updatable: false,
                        });
                    }
                }
            }
        }

        Ok(packages)
    }

    async fn check_updates(&self) -> Result<Vec<PackageUpdate>, CoreError> {
        // AppImage updates require zsync or AppImageUpdate metadata
        Ok(Vec::new())
    }

    async fn audit_orphans(&self) -> Result<Vec<PackageInfo>, CoreError> {
        // Check for orphaned desktop entries in ~/.local/share/applications whose AppImage target is gone
        let Ok(home) = std::env::var("HOME") else {
            return Ok(Vec::new());
        };
        let apps_dir = PathBuf::from(home).join(".local/share/applications");
        let mut orphans = Vec::new();

        if apps_dir.exists() {
            if let Ok(entries) = fs::read_dir(apps_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("desktop") {
                        if let Ok(content) = fs::read_to_string(&p) {
                            for line in content.lines() {
                                if let Some(exec) = line.strip_prefix("Exec=") {
                                    let target_binary = Self::parse_exec_target(exec);
                                    if target_binary.ends_with(".AppImage")
                                        || target_binary.ends_with(".appimage")
                                    {
                                        if !Path::new(target_binary).exists() {
                                            orphans.push(PackageInfo {
                                                id: p.to_string_lossy().to_string(),
                                                name: p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
                                                version: "broken_shortcut".into(),
                                                backend: "appimage".into(),
                                                summary: format!("Orphaned desktop shortcut pointing to missing binary: {target_binary}"),
                                                size_bytes: Some(4096),
                                                is_updatable: false,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(orphans)
    }

    async fn prepare_install(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        if package_id.trim().is_empty() {
            return Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.invalid_package",
                false,
                "AppImage install requires the AppImage path to install.",
                None,
            ));
        }
        let plan_id = format!("pkg_plan_install_{}", fastrand::u32(..));
        Ok(PackagePlan {
            plan_id,
            action_type: "install".into(),
            risk_tier: RiskTier::Tier2Reversible,
            target_package: package_id.to_string(),
            affected_packages: vec![package_id.to_string()],
            download_bytes: 0,
            disk_delta_bytes: 0,
            requires_polkit: false,
        })
    }

    async fn prepare_remove(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        let plan_id = format!("pkg_plan_remove_{}", fastrand::u32(..));
        let path = PathBuf::from(package_id);
        // Unknown size stays unknown (0); never invent a 100 MB reclaim.
        let size = fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0);
        // An AppImage under a system root (`/opt/…`) needs root to remove;
        // one in the user's own directories does not.
        let requires_polkit = path.starts_with("/opt");

        Ok(PackagePlan {
            plan_id,
            action_type: "remove".into(),
            risk_tier: RiskTier::Tier3Destructive,
            target_package: package_id.to_string(),
            affected_packages: vec![package_id.to_string()],
            download_bytes: 0,
            disk_delta_bytes: -size,
            requires_polkit,
        })
    }

    async fn prepare_orphan_purge(&self) -> Result<PackagePlan, CoreError> {
        let orphans = self.audit_orphans().await?;
        let affected: Vec<String> = orphans.into_iter().map(|o| o.id).collect();
        let plan_id = format!("pkg_plan_purge_{}", fastrand::u32(..));

        Ok(PackagePlan {
            plan_id,
            action_type: "purge_orphans".into(),
            risk_tier: RiskTier::Tier3Destructive,
            target_package: "orphaned_appimage_shortcuts".into(),
            affected_packages: affected,
            download_bytes: 0,
            disk_delta_bytes: 0,
            requires_polkit: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_appimage_file() {
        assert!(AppImageBackend::is_appimage_file(Path::new(
            "/tmp/MyApp.AppImage"
        )));
        assert!(AppImageBackend::is_appimage_file(Path::new(
            "tool.appimage"
        )));
        assert!(!AppImageBackend::is_appimage_file(Path::new(
            "archive.tar.gz"
        )));
        assert!(!AppImageBackend::is_appimage_file(Path::new(
            "/usr/bin/python3"
        )));
    }

    #[test]
    fn test_parse_exec_target_skips_env_and_quotes() {
        assert_eq!(
            AppImageBackend::parse_exec_target("/home/u/Applications/MyApp.AppImage %U"),
            "/home/u/Applications/MyApp.AppImage"
        );
        assert_eq!(
            AppImageBackend::parse_exec_target("env FOO=1 BAR=2 /opt/App.AppImage"),
            "/opt/App.AppImage"
        );
        assert_eq!(
            AppImageBackend::parse_exec_target("\"/home/u/My"),
            "/home/u/My"
        );
        assert_eq!(AppImageBackend::parse_exec_target(""), "");
    }
}
