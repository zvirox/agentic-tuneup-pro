//! Update changelog intelligence.
//!
//! For each pending update, answers "what actually changes" from evidence that
//! is already on the machine. ATP has no network permission and ships no
//! telemetry, so nothing is fetched: a changelog the distro installed under
//! `/usr/share/doc/<package>/` is read, and when there is none the report says
//! so instead of inventing entries or quietly showing nothing.
//!
//! The module also produces the redacted system report, which is the shareable
//! half of this feature: paths collapse to `~/…` and account names are kept
//! out.

use crate::backend::{PackageInfo, PackageUpdate};
use atp_core::{redact_home_paths, redact_ip};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;

/// How many lines of a changelog entry are kept, so one enormous entry cannot
/// flood a report.
const MAX_CHANGELOG_LINES: usize = 12;

/// What is known about one pending update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateBrief {
    pub package_id: String,
    pub backend: String,
    pub current_version: String,
    pub new_version: String,
    /// The installed changelog's most recent entries, redacted.
    ///
    /// Empty when the distro ships no changelog, which is itself the answer.
    pub changelog_lines: Vec<String>,
    /// Where the local changelog came from, or `None` when there is none.
    pub source: Option<String>,
}

/// The changelog knowledge for one package.
pub struct ChangelogIntel;

impl ChangelogIntel {
    /// Reads what is locally known about an installed package's recent changes.
    ///
    /// `doc_root` is usually `/usr/share/doc`. Read failures and missing files
    /// both produce an empty brief rather than an error, because a package
    /// without a changelog is normal.
    pub fn for_package(
        update: &PackageUpdate,
        installed: Option<&PackageInfo>,
        doc_root: &std::path::Path,
    ) -> UpdateBrief {
        let dir = doc_root.join(&update.package_id);
        let (changelog_lines, source) = Self::read_doc_changelog(&dir);

        UpdateBrief {
            package_id: update.package_id.clone(),
            backend: update.backend.clone(),
            current_version: if update.current_version.is_empty() {
                installed
                    .map(|p| p.version.clone())
                    .unwrap_or_else(|| "installed".into())
            } else {
                update.current_version.clone()
            },
            new_version: update.new_version.clone(),
            changelog_lines,
            source,
        }
    }

    /// Reads the tail of a package's changelog, decompressing `.gz`.
    ///
    /// Distro changelogs are sorted newest-first, so the head is what matters.
    pub fn read_doc_changelog(dir: &std::path::Path) -> (Vec<String>, Option<String>) {
        // Debian-family files are gzipped; other distros ship plain text.
        let candidates = [
            (dir.join("changelog.Debian.gz"), true),
            (dir.join("changelog.gz"), true),
            (dir.join("changelog.Debian"), false),
            (dir.join("changelog"), false),
        ];

        for (path, gz) in candidates {
            if !path.is_file() {
                continue;
            }
            if let Some(text) = Self::read_maybe_gzip(&path, gz) {
                let lines = Self::head_lines(&text, MAX_CHANGELOG_LINES);
                return (lines, Some(path.display().to_string()));
            }
        }
        (Vec::new(), None)
    }

    fn read_maybe_gzip(path: &std::path::Path, gz: bool) -> Option<String> {
        let raw = std::fs::read(path).ok()?;
        let bytes = if gz {
            let mut decoder = flate2::read::GzDecoder::new(&raw[..]);
            let mut out = String::new();
            decoder.read_to_string(&mut out).ok()?;
            out
        } else {
            String::from_utf8_lossy(&raw).to_string()
        };
        Some(bytes)
    }

    /// The first entry of a changelog, capped at a readable number of lines.
    ///
    /// Debian changelogs are sorted newest-first, so the head is what changed
    /// in the version the user is about to get.
    fn head_lines(text: &str, limit: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() {
                // A blank line ends the newest entry.
                if !lines.is_empty() {
                    break;
                }
                continue;
            }
            lines.push(redact_home_paths(line));
            if lines.len() >= limit {
                break;
            }
        }
        lines
    }

    /// Where a doc changelog directory lives, if anywhere.
    pub fn doc_root() -> PathBuf {
        PathBuf::from("/usr/share/doc")
    }
}

/// A redacted machine summary, safe to attach to a bug report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemReport {
    pub generated_at: i64,
    pub host: String,
    pub health_score: Option<u8>,
    pub telemetry: Option<String>,
    pub updates: Vec<UpdateBrief>,
    pub top_processes: Vec<String>,
    /// Every value redacted: no home paths, no account name, no full IPs.
    pub notes: Vec<String>,
}

/// Builds a redacted report from what the host already knows.
///
/// The host label is what `/proc/sys/kernel/hostname` says, which is the
/// user's own machine name, and every path collapses to `~`.
pub fn build_report(
    host: String,
    health_score: Option<u8>,
    telemetry_summary: Option<String>,
    updates: Vec<UpdateBrief>,
    top_processes: Vec<String>,
    network_ips: Vec<String>,
) -> SystemReport {
    let mut notes = vec![
        "Generated locally; nothing was sent anywhere.".to_string(),
        "Paths are collapsed to ~ and network addresses are masked.".to_string(),
    ];
    notes.extend(
        network_ips
            .iter()
            .map(|ip| format!("interface {}", redact_ip(ip))),
    );

    SystemReport {
        generated_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
        host: redact_home_paths(&host),
        health_score,
        telemetry: telemetry_summary.map(|t| redact_home_paths(&t)),
        updates,
        // Process command lines are the most likely place a home path or an
        // argument leaks through, so they are redacted individually.
        top_processes: top_processes.iter().map(|p| redact_home_paths(p)).collect(),
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(id: &str) -> PackageUpdate {
        PackageUpdate {
            package_id: id.into(),
            current_version: "1.0".into(),
            new_version: "1.1".into(),
            backend: "pacman".into(),
            download_size_bytes: None,
        }
    }

    use std::sync::atomic::{AtomicU32, Ordering};

    static DIR_SEQ: AtomicU32 = AtomicU32::new(0);

    /// A unique suffix so parallel tests never share a temp directory.
    fn unique_dir() -> String {
        format!(
            "{}_{}",
            std::process::id(),
            DIR_SEQ.fetch_add(1, Ordering::SeqCst)
        )
    }

    fn doc_dir(files: &[(&str, &[u8])]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("atp_doc_{}", unique_dir()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
        }
        dir
    }

    #[test]
    fn test_reads_a_plain_changelog_head() {
        let dir = doc_dir(&[("changelog", b"fixed a crash\nmore detail\n\nolder entry\n")]);

        let (lines, source) = ChangelogIntel::read_doc_changelog(&dir);
        assert_eq!(lines, vec!["fixed a crash", "more detail"]);
        assert!(source.unwrap().ends_with("changelog"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reads_a_gzipped_debian_changelog() {
        // A real gzip stream, so the decompression path is exercised.
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"security fix\n- CVE-2026-1234\n").unwrap();
        let gz = enc.finish().unwrap();

        let dir = doc_dir(&[("changelog.Debian.gz", &gz)]);
        let (lines, source) = ChangelogIntel::read_doc_changelog(&dir);
        assert_eq!(lines, vec!["security fix", "- CVE-2026-1234"]);
        assert!(source.unwrap().ends_with("changelog.Debian.gz"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_missing_changelog_is_reported_as_nothing() {
        let dir = doc_dir(&[]);
        let (lines, source) = ChangelogIntel::read_doc_changelog(&dir);
        assert!(lines.is_empty());
        assert!(source.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_changelog_lines_are_redacted() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/someone".into());
        let text = format!("restored {home}/.config/app/settings\n");
        let dir = doc_dir(&[("changelog", text.as_bytes())]);

        let (lines, _) = ChangelogIntel::read_doc_changelog(&dir);
        eprintln!("HOME env = {:?}", std::env::var("HOME"));
        eprintln!("home var = {home:?}");
        eprintln!("lines = {lines:?}");
        assert!(
            !lines.iter().any(|l| l.contains(&home)),
            "home leaked: {lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains('~')));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_for_package_falls_back_to_the_installed_version() {
        let dir = doc_dir(&[]);
        let installed = PackageInfo {
            id: "ripgrep".into(),
            name: "ripgrep".into(),
            version: "14.1.0".into(),
            backend: "pacman".into(),
            summary: "search tool".into(),
            size_bytes: None,
            is_updatable: true,
        };

        // The backend reported no current version, so the installed one is used.
        let up = PackageUpdate {
            current_version: String::new(),
            ..update("ripgrep")
        };
        let brief = ChangelogIntel::for_package(&up, Some(&installed), &dir);
        assert_eq!(brief.current_version, "14.1.0");
        assert_eq!(brief.new_version, "1.1");
        assert!(brief.changelog_lines.is_empty());
        assert!(brief.source.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_report_redacts_paths_and_masks_ips() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/someone".into());
        let report = build_report(
            "my-laptop".into(),
            Some(82),
            Some(format!("cpu {home}/x")),
            vec![],
            vec![format!("/usr/bin/firefox --config {home}/.mozilla")],
            vec!["192.168.1.42".into()],
        );

        let blob = serde_json::to_string(&report).unwrap();
        assert!(!blob.contains(&home), "home path leaked into the report");
        assert!(blob.contains("x.x.x.42"), "the address must be masked");
        assert!(report.health_score == Some(82));
        assert_eq!(report.host, "my-laptop");
    }

    #[test]
    fn test_report_notes_say_nothing_left_the_machine() {
        let report = build_report("h".into(), None, None, vec![], vec![], vec![]);
        assert!(report.notes.iter().any(|n| n.contains("nothing was sent")));
    }

    #[test]
    fn test_head_cap_keeps_the_first_entry_only() {
        // A very long newest entry must be capped rather than dumping the file.
        let mut text = String::new();
        for i in 0..200 {
            text.push_str(&format!("line {i}\n"));
        }
        let dir = doc_dir(&[("changelog", text.as_bytes())]);
        let (lines, _) = ChangelogIntel::read_doc_changelog(&dir);
        assert_eq!(lines.len(), 12, "the entry must be capped at 12 lines");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
