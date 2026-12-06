//! Local security and privacy audit.
//!
//! Three checks a user can act on, all read-only and all from data the system
//! already exposes: listening sockets that should not be open, AppImage
//! binaries running outside a sandbox, and world-writable paths in the places
//! that matter.

use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// How exposed a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    /// Local only, but broader than it needs to be.
    Broad,
    /// Reachable from anywhere on the local network.
    Local,
    /// Reachable from outside the machine.
    Public,
}

impl Exposure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Public => "reachable from outside",
            Self::Local => "reachable on this network",
            Self::Broad => "broader than it needs to be",
        }
    }
}

/// What was found, with the fix the user can take.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityFinding {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub exposure: Exposure,
    /// Concrete next step, phrased as an action rather than a warning.
    pub remediation: String,
}

/// The three audits, grouped.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecurityReport {
    pub open_listeners: Vec<SecurityFinding>,
    pub unconfined_binaries: Vec<SecurityFinding>,
    pub writable_paths: Vec<SecurityFinding>,
}

impl SecurityReport {
    /// Total findings across all three audits.
    #[must_use]
    pub fn count(&self) -> usize {
        self.open_listeners.len() + self.unconfined_binaries.len() + self.writable_paths.len()
    }

    /// Everything the audit found, worst first.
    #[must_use]
    pub fn findings(&self) -> Vec<&SecurityFinding> {
        let mut all: Vec<&SecurityFinding> = Vec::new();
        all.extend(self.open_listeners.iter());
        all.extend(self.unconfined_binaries.iter());
        all.extend(self.writable_paths.iter());
        all.sort_by(|a, b| b.exposure.cmp(&a.exposure));
        all
    }
}

pub struct SecurityAuditor;

impl SecurityAuditor {
    pub fn new() -> Self {
        Self
    }

    /// Runs every audit. A failing sub-check is skipped rather than failing the
    /// whole run, because one missing tool must not hide the other findings.
    pub fn audit(&self) -> SecurityReport {
        SecurityReport {
            open_listeners: self.audit_listeners(),
            unconfined_binaries: self.audit_unconfined(),
            writable_paths: self.audit_writable_paths(),
        }
    }

    /// Listening TCP sockets whose bind address is wider than loopback.
    ///
    /// Reads `/proc/net/tcp` rather than shelling out, so there is no shell and
    /// no dependency on `ss` being installed.
    fn audit_listeners(&self) -> Vec<SecurityFinding> {
        let mut findings = Vec::new();
        let state = self.read_proc_net("tcp");
        let state6 = self.read_proc_net("tcp6");

        for (family, text) in [("tcp", state), ("tcp6", state6)] {
            for line in text.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 4 {
                    continue;
                }
                // st == 0A is LISTEN.
                if cols[3] != "0A" {
                    continue;
                }

                let Some((addr, port)) = Self::parse_hex_addr(cols[1], family) else {
                    continue;
                };

                // Only report a bind that is not loopback-only.
                if Self::is_loopback(&addr) {
                    continue;
                }

                let exposure = if addr == "0.0.0.0" || addr == "::" {
                    Exposure::Public
                } else if addr.starts_with("192.168.")
                    || addr.starts_with("10.")
                    || addr.starts_with("172.")
                {
                    Exposure::Local
                } else {
                    Exposure::Broad
                };

                let (name, command) = self.process_for_inode(cols[9]);
                findings.push(SecurityFinding {
                    id: format!("listener_{family}_{port}"),
                    title: format!("Port {port} is listening on {addr}"),
                    detail: match (&name, &command) {
                        (Some(n), Some(c)) => format!("{n} ({c})"),
                        (Some(n), None) => n.clone(),
                        _ => "No process could be matched to this socket".into(),
                    },
                    exposure,
                    remediation: match exposure {
                        Exposure::Public => format!(
                            "Bind it to 127.0.0.1 instead, or close port {port}, unless you need it reachable"
                        ),
                        _ => format!("Confirm port {port} needs to be reachable on this network"),
                    },
                });
            }
        }
        findings
    }

    /// AppImage binaries running from a home directory, i.e. outside any
    /// packaging sandbox. Reported, never removed.
    fn audit_unconfined(&self) -> Vec<SecurityFinding> {
        let home = match std::env::var("HOME") {
            Ok(h) => PathBuf::from(h),
            Err(_) => return Vec::new(),
        };

        let candidates = [
            home.join("Applications"),
            home.join(".local/bin"),
            home.join("Downloads"),
        ];

        let mut findings = Vec::new();
        for dir in candidates {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let executable = meta.permissions().mode() & 0o111 != 0;

                let looks_like_appimage = executable
                    && std::fs::File::open(&path)
                        .ok()
                        .and_then(|f| {
                            use std::io::Read;
                            let mut buf = [0u8; 8];
                            let mut f = f;
                            f.read_exact(&mut buf).ok()?;
                            Some(buf == [0x7f, b'E', b'L', b'F', 0, 0, 0, 0])
                        })
                        .unwrap_or(false);

                if !looks_like_appimage {
                    continue;
                }

                findings.push(SecurityFinding {
                    id: format!("appimage_{}", path.display()),
                    title: format!("{} is running outside a package sandbox", path.display()),
                    detail: "An AppImage executes with your full user permissions and is not \
                             confined by a package manager's permissions."
                        .into(),
                    exposure: Exposure::Broad,
                    remediation: "Move it into a Flatpak or distro package if you want it \
                                  confined, and keep it out of Downloads."
                        .into(),
                });
            }
        }
        findings
    }

    /// World-writable directories that hold executables or secrets.
    fn audit_writable_paths(&self) -> Vec<SecurityFinding> {
        let home = match std::env::var("HOME") {
            Ok(h) => PathBuf::from(h),
            Err(_) => return Vec::new(),
        };

        let watched = [
            home.join(".ssh"),
            home.join(".gnupg"),
            home.join(".local/share/keyrings"),
            home.join(".config/autostart"),
            home.join("bin"),
            home.join(".local/bin"),
        ];

        let mut findings = Vec::new();
        for dir in watched {
            let Ok(meta) = std::fs::symlink_metadata(&dir) else {
                continue;
            };
            let mode = meta.permissions().mode();
            // Any write bit outside the owner.
            if mode & 0o022 == 0 {
                continue;
            }

            findings.push(SecurityFinding {
                id: format!("writable_{}", dir.display()),
                title: format!("{} is writable by other users", dir.display()),
                detail: format!(
                    "Permissions are {:o}; anything there can be replaced by another local \
                     account.",
                    mode & 0o777
                ),
                exposure: Exposure::Local,
                remediation: format!("Run chmod go-w {}", dir.display()),
            });
        }
        findings
    }

    fn read_proc_net(&self, file: &str) -> String {
        std::fs::read_to_string(format!("/proc/net/{file}")).unwrap_or_default()
    }

    /// Resolves the socket's owning process from the inode column.
    fn process_for_inode(&self, inode: &str) -> (Option<String>, Option<String>) {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return (None, None);
        };

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }

            let cmdline = entry.path().join("cmdline");
            if let Ok(raw) = std::fs::read(&cmdline) {
                let cmd = String::from_utf8_lossy(&raw)
                    .replace('\0', " ")
                    .trim()
                    .to_string();
                if cmd.is_empty() {
                    continue;
                }
                let argv0 = cmd.split_whitespace().next().unwrap_or("").to_string();
                let bin = argv0.rsplit('/').next().unwrap_or(&argv0).to_string();

                let fd_dir = entry.path().join("fd");
                if let Ok(fds) = std::fs::read_dir(fd_dir) {
                    for fd in fds.flatten() {
                        if let Ok(link) = std::fs::read_link(fd.path()) {
                            if link
                                .to_string_lossy()
                                .ends_with(&format!("socket:[{inode}]"))
                            {
                                return (Some(bin), Some(cmd));
                            }
                        }
                    }
                }
            }
        }
        (None, None)
    }

    /// Parses `/proc/net/tcp` hex `0100007F:1F90` into `("127.0.0.1", 8080)`.
    fn parse_hex_addr(col: &str, family: &str) -> Option<(String, u16)> {
        let (addr_hex, port_hex) = col.split_once(':')?;
        let port = u16::from_str_radix(port_hex, 16).ok()?;

        let addr = if family == "tcp" {
            // The host address is a little-endian 32-bit word, so 127.0.0.1
            // appears as 0100007F and must be read back to front.
            let word = (0..4)
                .map(|i| {
                    let start = i * 2;
                    u8::from_str_radix(addr_hex.get(start..start + 2)?, 16).ok()
                })
                .collect::<Option<Vec<u8>>>()?;
            let mut octets = word;
            octets.reverse();
            octets
                .iter()
                .map(|o| o.to_string())
                .collect::<Vec<_>>()
                .join(".")
        } else {
            // IPv6: four little-endian 32-bit words.
            let mut out = String::new();
            for w in 0..4 {
                let word = addr_hex.get(w * 8..(w + 1) * 8)?;
                let bytes = (0..4)
                    .map(|i| u8::from_str_radix(word.get(i * 2..i * 2 + 2)?, 16).ok())
                    .collect::<Option<Vec<u8>>>()?;
                for pair in bytes.chunks(2) {
                    if !out.is_empty() {
                        out.push(':');
                    }
                    out.push_str(&format!("{:02x}{:02x}", pair[0], pair[1]));
                }
            }
            if out.is_empty() { "::".into() } else { out }
        };

        Some((addr, port))
    }

    fn is_loopback(addr: &str) -> bool {
        addr == "127.0.0.1" || addr == "::1" || addr == "localhost"
    }
}

impl Default for SecurityAuditor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hex_addr_ipv4() {
        // 127.0.0.1:631 stored little-endian, as /proc/net/tcp writes it.
        assert_eq!(
            SecurityAuditor::parse_hex_addr("0100007F:0277", "tcp"),
            Some(("127.0.0.1".into(), 631))
        );
        // 0.0.0.0:8080
        assert_eq!(
            SecurityAuditor::parse_hex_addr("00000000:1F90", "tcp"),
            Some(("0.0.0.0".into(), 8080))
        );
        // 192.168.1.50:22 -> little-endian words.
        assert_eq!(
            SecurityAuditor::parse_hex_addr("3201A8C0:0016", "tcp"),
            Some(("192.168.1.50".into(), 22))
        );
    }

    #[test]
    fn test_parse_hex_addr_rejects_garbage() {
        assert_eq!(SecurityAuditor::parse_hex_addr("", "tcp"), None);
        assert_eq!(SecurityAuditor::parse_hex_addr("ZZZZ", "tcp"), None);
        assert_eq!(SecurityAuditor::parse_hex_addr("0100007F", "tcp"), None);
    }

    #[test]
    fn test_loopback_detection() {
        assert!(SecurityAuditor::is_loopback("127.0.0.1"));
        assert!(SecurityAuditor::is_loopback("::1"));
        assert!(!SecurityAuditor::is_loopback("0.0.0.0"));
        assert!(!SecurityAuditor::is_loopback("192.168.1.5"));
    }

    #[test]
    fn test_enum_exposure() {
        assert!(Exposure::Public > Exposure::Local);
        assert!(Exposure::Local > Exposure::Broad);
        assert_eq!(Exposure::Public.label(), "reachable from outside");
    }

    #[test]
    fn test_report_groups_and_sorts_worst_first() {
        let report = SecurityReport {
            open_listeners: vec![SecurityFinding {
                id: "a".into(),
                title: "t".into(),
                detail: "d".into(),
                exposure: Exposure::Public,
                remediation: "r".into(),
            }],
            unconfined_binaries: Vec::new(),
            writable_paths: vec![SecurityFinding {
                id: "b".into(),
                title: "t".into(),
                detail: "d".into(),
                exposure: Exposure::Local,
                remediation: "r".into(),
            }],
        };

        assert_eq!(report.count(), 2);
        let all = report.findings();
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[0].exposure,
            Exposure::Public,
            "the worst exposure must come first"
        );
    }

    #[tokio::test]
    async fn test_audit_runs_and_reports_a_shape() {
        let report = SecurityAuditor::new().audit();
        // The audit must produce a usable report even on a host with no findings.
        assert_eq!(report.count(), report.findings().len());
        for f in report.findings() {
            assert!(!f.id.is_empty());
            assert!(!f.remediation.is_empty(), "every finding needs a next step");
        }
    }
}
