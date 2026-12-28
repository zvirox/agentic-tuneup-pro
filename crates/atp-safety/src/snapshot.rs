//! Pre-Change Filesystem Snapshot Hooks (Timeshift / Snapper / Btrfs).

use atp_core::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Supported Linux filesystem snapshot providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotProvider {
    Timeshift,
    Snapper,
    Btrfs,
}

impl std::fmt::Display for SnapshotProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeshift => write!(f, "Timeshift"),
            Self::Snapper => write!(f, "Snapper"),
            Self::Btrfs => write!(f, "Btrfs Subvolume"),
        }
    }
}

/// Discovered snapshot capabilities on the host system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotCapability {
    pub available_providers: Vec<SnapshotProvider>,
    pub recommended_provider: Option<SnapshotProvider>,
    pub auto_snapshot_enabled: bool,
    pub btrfs_root_detected: bool,
}

/// Metadata record of an initiated pre-change snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub id: String,
    pub provider: SnapshotProvider,
    pub timestamp: i64,
    pub description: String,
    pub success: bool,
    pub output_or_error: String,
}

/// Manager responsible for detecting snapshot tooling and creating pre-change restore points.
pub struct SnapshotManager;

impl SnapshotManager {
    /// Detects installed snapshot providers on the Linux host.
    pub fn detect() -> SnapshotCapability {
        let mut providers = Vec::new();

        // Check Timeshift binary
        if Self::check_binary_exists("timeshift") {
            providers.push(SnapshotProvider::Timeshift);
        }

        // Check Snapper binary
        if Self::check_binary_exists("snapper") {
            providers.push(SnapshotProvider::Snapper);
        }

        // Check if root / is btrfs
        let btrfs_root = Self::check_is_btrfs_root();
        if btrfs_root && Self::check_binary_exists("btrfs") {
            providers.push(SnapshotProvider::Btrfs);
        }

        let recommended = providers.first().copied();

        // A provider binary on disk is not enough: timeshift, snapper and
        // btrfs snapshot creation all require root, and this app runs as the
        // desktop user. Advertising `auto_snapshot_enabled` without that
        // privilege made every pre-change snapshot fail silently.
        let auto_snapshot_enabled = recommended.is_some() && Self::is_privileged();

        SnapshotCapability {
            available_providers: providers,
            recommended_provider: recommended,
            auto_snapshot_enabled,
            btrfs_root_detected: btrfs_root,
        }
    }

    /// True when the process runs as root, which every snapshot provider
    /// needs to create a snapshot.
    fn is_privileged() -> bool {
        rustix::process::geteuid().as_raw() == 0
    }

    /// Verifies if a given executable exists, searching `$PATH` first and
    /// then the standard system directories, and requires the executable bit.
    fn check_binary_exists(bin_name: &str) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        dirs.extend(
            ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/local/bin"]
                .into_iter()
                .map(std::path::PathBuf::from),
        );
        dirs.iter().any(|dir| {
            fs::metadata(dir.join(bin_name))
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
    }

    /// Checks if root filesystem mount is formatted as btrfs.
    fn check_is_btrfs_root() -> bool {
        if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
            for line in mounts.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 3 && parts[1] == "/" && parts[2] == "btrfs" {
                    return true;
                }
            }
        }
        false
    }

    /// Creates a pre-change snapshot using the designated or recommended provider.
    pub fn create_pre_change_snapshot(
        description: &str,
        provider: Option<SnapshotProvider>,
    ) -> Result<SnapshotRecord, CoreError> {
        let chosen_provider = match provider {
            Some(p) => p,
            None => {
                let cap = Self::detect();
                cap.recommended_provider.ok_or_else(|| {
                    CoreError::safety(
                        "snapshot.no_provider",
                        "No supported snapshot provider (Timeshift, Snapper, or Btrfs) detected on this system.",
                    )
                })?
            }
        };

        // Fail closed before spawning anything: without the provider binary
        // or root, no snapshot can be created, and callers must not mistake
        // that for a successful pre-change restore point.
        let bin = match chosen_provider {
            SnapshotProvider::Timeshift => "timeshift",
            SnapshotProvider::Snapper => "snapper",
            SnapshotProvider::Btrfs => "btrfs",
        };
        if !Self::check_binary_exists(bin) {
            return Err(CoreError::safety(
                "snapshot.no_provider",
                format!("Snapshot provider binary '{bin}' was not found on this system."),
            ));
        }
        if !Self::is_privileged() {
            return Err(CoreError::safety(
                "snapshot.requires_root",
                "Creating a filesystem snapshot requires root (Timeshift, Snapper and Btrfs \
                 snapshot creation are privileged). Run the privileged helper or create the \
                 snapshot manually before this change.",
            ));
        }

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let snapshot_id = format!(
            "snap_{}_{timestamp}",
            chosen_provider.to_string().to_lowercase().replace(' ', "_")
        );

        let result = match chosen_provider {
            SnapshotProvider::Timeshift => {
                let cmd = Command::new("timeshift")
                    .args(["--create", "--comments", description, "--tags", "D"])
                    .output();
                Self::parse_cmd_output(cmd, snapshot_id, chosen_provider, timestamp, description)
            }
            SnapshotProvider::Snapper => {
                let cmd = Command::new("snapper")
                    .args(["create", "-t", "pre", "-c", "timeline", "-d", description])
                    .output();
                Self::parse_cmd_output(cmd, snapshot_id, chosen_provider, timestamp, description)
            }
            SnapshotProvider::Btrfs => {
                // `btrfs subvolume snapshot` refuses a destination whose
                // parent does not exist, and `/.snapshots` is absent on a
                // stock install, so create it first.
                let _ = fs::create_dir_all("/.snapshots");
                let dest = format!("/.snapshots/{snapshot_id}");
                let cmd = Command::new("btrfs")
                    .args(["subvolume", "snapshot", "-r", "/", &dest])
                    .output();
                Self::parse_cmd_output(cmd, snapshot_id, chosen_provider, timestamp, description)
            }
        };

        result
    }

    fn parse_cmd_output(
        cmd_result: Result<std::process::Output, std::io::Error>,
        id: String,
        provider: SnapshotProvider,
        timestamp: i64,
        description: &str,
    ) -> Result<SnapshotRecord, CoreError> {
        match cmd_result {
            Ok(out) if out.status.success() => Ok(SnapshotRecord {
                id,
                provider,
                timestamp,
                description: description.to_string(),
                success: true,
                output_or_error: String::from_utf8_lossy(&out.stdout).trim().to_string(),
            }),
            Ok(out) => Err(CoreError::safety(
                "snapshot.create_failed",
                format!(
                    "{provider} snapshot creation failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            )),
            Err(e) => Err(CoreError::safety(
                "snapshot.create_failed",
                format!("Could not run {provider} to create a snapshot: {e}"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snapshot_detection() {
        let cap = SnapshotManager::detect();
        // Auto-snapshots are only enabled when a provider exists *and* the
        // process could actually use it (root). An unprivileged desktop
        // session must never claim the safety net is on.
        if SnapshotManager::is_privileged() {
            assert_eq!(
                cap.auto_snapshot_enabled,
                cap.recommended_provider.is_some()
            );
        } else {
            assert!(!cap.auto_snapshot_enabled);
        }
    }

    #[test]
    fn test_failed_snapshot_command_is_an_error_not_a_record() {
        use std::os::unix::process::ExitStatusExt;
        let failed = std::process::Output {
            status: std::process::ExitStatus::from_raw(256),
            stdout: Vec::new(),
            stderr: b"permission denied".to_vec(),
        };
        let err = SnapshotManager::parse_cmd_output(
            Ok(failed),
            "snap_test_0".into(),
            SnapshotProvider::Timeshift,
            0,
            "test",
        )
        .unwrap_err();
        assert_eq!(err.code, "snapshot.create_failed");
        assert!(err.user_message.contains("permission denied"));
    }

    #[test]
    fn test_snapshot_provider_display() {
        assert_eq!(SnapshotProvider::Timeshift.to_string(), "Timeshift");
        assert_eq!(SnapshotProvider::Snapper.to_string(), "Snapper");
        assert_eq!(SnapshotProvider::Btrfs.to_string(), "Btrfs Subvolume");
    }

    #[test]
    fn test_create_snapshot_fails_safely_when_provider_missing() {
        let record = SnapshotManager::create_pre_change_snapshot(
            "Test pre-change snapshot",
            Some(SnapshotProvider::Timeshift),
        );

        // Missing binary or missing root must surface as an error a caller
        // can act on, never as a record claiming success. (When running as
        // root with timeshift installed the call may legitimately succeed;
        // in that case it must be a real, successful record.)
        match record {
            Ok(rec) => {
                assert!(SnapshotManager::is_privileged());
                assert_eq!(rec.provider, SnapshotProvider::Timeshift);
                assert!(rec.success);
            }
            Err(e) => {
                assert!(
                    e.code == "snapshot.no_provider" || e.code == "snapshot.requires_root",
                    "unexpected error code {}",
                    e.code
                );
            }
        }
    }
}
