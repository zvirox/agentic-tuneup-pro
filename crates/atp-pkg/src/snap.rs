use crate::backend::{PackageBackend, PackageInfo, PackagePlan, PackageUpdate};
use async_trait::async_trait;
use atp_core::{CoreError, ErrorKind, RiskTier};

/// Backend for Snap applications.
///
/// Snap is a read-only package database as far as this app is concerned:
/// listing, updates and removal previews are real, while execution is routed
/// through the privileged helper like every other backend.
pub struct SnapBackend;

impl Default for SnapBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapBackend {
    pub fn new() -> Self {
        Self
    }

    /// Runs `snap` and returns stdout. A failed command is an error the
    /// caller can surface, not an indistinguishable empty list.
    async fn snap(args: &[&str]) -> Result<String, CoreError> {
        let out = tokio::process::Command::new("snap")
            .args(args)
            .output()
            .await
            .map_err(|e| {
                CoreError::new(
                    ErrorKind::Pkg,
                    "pkg.snap_failed",
                    true,
                    format!("Failed running snap {}: {e}", args.join(" ")),
                    None,
                )
            })?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.snap_failed",
                true,
                format!(
                    "snap {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
                None,
            ))
        }
    }
}

/// Parses `snap` table output into package records.
fn parse_snap_list(text: &str) -> Vec<PackageInfo> {
    let mut packages = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // "Name Version Rev Tracking Publisher Notes"
        if cols.len() < 5 || cols[0] == "Name" || line.starts_with("---") {
            continue;
        }
        let id = cols[0].to_string();
        let version = cols[1].to_string();
        let notes = if cols.len() > 5 {
            cols[5..].join(" ")
        } else {
            String::new()
        };

        packages.push(PackageInfo {
            id: id.clone(),
            name: id,
            version,
            backend: "snap".into(),
            summary: if notes.is_empty() {
                "Snap application".into()
            } else {
                notes
            },
            size_bytes: None,
            is_updatable: false,
        });
    }
    packages
}

#[async_trait]
impl PackageBackend for SnapBackend {
    fn id(&self) -> &'static str {
        "snap"
    }

    fn display_name(&self) -> &'static str {
        "Snap Store"
    }

    fn is_available(&self) -> bool {
        std::path::Path::new("/snap/bin").is_dir()
            || std::path::Path::new("/var/lib/snapd").is_dir()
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
        if !self.is_available() {
            return Ok(Vec::new());
        }
        let text = Self::snap(&["list"]).await?;
        Ok(parse_snap_list(&text))
    }

    async fn check_updates(&self) -> Result<Vec<PackageUpdate>, CoreError> {
        if !self.is_available() {
            return Ok(Vec::new());
        }
        // `snap refresh --list` prints "Name Version Rev Size Publisher Notes".
        let text = Self::snap(&["refresh", "--list"]).await?;

        let installed = self.list_installed().await.unwrap_or_default();
        let mut updates = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 3 || cols[0] == "Name" || line.starts_with("---") {
                continue;
            }
            let current = installed
                .iter()
                .find(|p| p.name == cols[0])
                .map(|p| p.version.clone())
                .unwrap_or_default();

            updates.push(PackageUpdate {
                package_id: cols[0].to_string(),
                current_version: current,
                new_version: cols[1].to_string(),
                backend: "snap".into(),
                download_size_bytes: None,
            });
        }
        Ok(updates)
    }

    async fn audit_orphans(&self) -> Result<Vec<PackageInfo>, CoreError> {
        if !self.is_available() {
            return Ok(Vec::new());
        }
        // Snap has no user-space orphan database; disabled snaps are the
        // closest equivalent and are reported rather than guessed.
        let text = Self::snap(&["list", "--all"]).await?;

        Ok(parse_snap_list(&text)
            .into_iter()
            .filter(|p| p.summary.to_lowercase().contains("disabled"))
            .map(|mut p| {
                p.summary = "Disabled snap".into();
                p
            })
            .collect())
    }

    async fn prepare_install(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        Ok(PackagePlan {
            plan_id: format!("pkg_plan_snap_install_{}", fastrand::u32(..)),
            action_type: "install".into(),
            risk_tier: RiskTier::Tier2Reversible,
            target_package: package_id.to_string(),
            affected_packages: vec![package_id.to_string()],
            download_bytes: 0,
            disk_delta_bytes: 0,
            requires_polkit: true,
        })
    }

    async fn prepare_remove(&self, package_id: &str) -> Result<PackagePlan, CoreError> {
        Ok(PackagePlan {
            plan_id: format!("pkg_plan_snap_remove_{}", fastrand::u32(..)),
            action_type: "remove".into(),
            risk_tier: RiskTier::Tier3Destructive,
            target_package: package_id.to_string(),
            affected_packages: vec![package_id.to_string()],
            download_bytes: 0,
            // Snap sizes are not reported by `snap list`; unknown, not guessed.
            disk_delta_bytes: 0,
            requires_polkit: true,
        })
    }

    async fn prepare_orphan_purge(&self) -> Result<PackagePlan, CoreError> {
        let orphaned = self.audit_orphans().await?;
        let affected: Vec<String> = orphaned.iter().map(|o| o.id.clone()).collect();

        Ok(PackagePlan {
            plan_id: format!("pkg_plan_snap_purge_{}", fastrand::u32(..)),
            action_type: "purge_orphans".into(),
            risk_tier: RiskTier::Tier3Destructive,
            target_package: "snap_disabled_packages".into(),
            affected_packages: affected,
            download_bytes: 0,
            disk_delta_bytes: 0,
            requires_polkit: true,
        })
    }
}

/// Parses a `snap` table line, exposed for tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_snap_list_skips_table_furniture() {
        let text = "Name  Version  Rev  Tracking  Publisher  Notes\n\
                    ---   -------  ---  --------  ----------  -----\n\
                    firefox  121.0  1234  latest/stable  mozilla**  -\n\
                    core22  2024.01  567  latest/stable  canonical**  base\n";

        let packages = parse_snap_list(text);
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].id, "firefox");
        assert_eq!(packages[0].backend, "snap");
        assert_eq!(packages[1].id, "core22", "bases are packages too");
    }

    #[test]
    fn test_snap_backend_reports_its_identity() {
        let backend = SnapBackend::new();
        assert_eq!(backend.id(), "snap");
        assert_eq!(backend.display_name(), "Snap Store");
    }

    #[tokio::test]
    async fn test_absent_snap_binary_yields_empty_not_error() {
        // On hosts without snap the backend must not produce a CoreError.
        let backend = SnapBackend::new();
        if backend.is_available() {
            return;
        }
        assert!(backend.list_installed().await.unwrap().is_empty());
        assert!(backend.check_updates().await.unwrap().is_empty());
        assert!(backend.audit_orphans().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_prepare_remove_is_tier_three() {
        let backend = SnapBackend::new();
        let plan = backend.prepare_remove("firefox").await.unwrap();
        assert_eq!(plan.risk_tier, RiskTier::Tier3Destructive);
        assert!(plan.requires_polkit);
        assert_eq!(plan.action_type, "remove");
    }
}
