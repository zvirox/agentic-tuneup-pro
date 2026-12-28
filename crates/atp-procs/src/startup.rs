//! Boot-time analysis.
//!
//! Two adjacent questions users ask: *what is slowing my boot down* and
//! *what did an uninstalled app leave behind*. Both are answered from data the
//! system already exposes, and neither mutates anything.

use atp_core::{CoreError, ErrorKind};
use serde::{Deserialize, Serialize};

/// One systemd unit and how long it delayed the boot, in milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupUnitCost {
    pub unit_name: String,
    pub cost_ms: u64,
}

/// Where boot time actually went.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupReport {
    pub firmware_ms: u64,
    pub loader_ms: u64,
    pub kernel_ms: u64,
    pub userspace_ms: u64,
    pub total_ms: u64,
    /// The units that cost the most, worst first.
    pub slowest_units: Vec<StartupUnitCost>,
}

/// A desktop entry with no package that claims it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigLeftover {
    /// Human-readable path, `~` collapsed so it reads the way the user sees it.
    pub path: String,
    pub size_bytes: u64,
    /// Best-effort guess at which app owned it, for the confirmation prompt.
    pub suspected_app: Option<String>,
}

pub struct StartupAnalyzer;

impl StartupAnalyzer {
    /// Reads `systemd-analyze` for boot phases and the costliest units.
    ///
    /// Returns the phases it could read; missing values are zero rather than
    /// guessed, so a caller can tell "fast" from "unavailable".
    pub fn analyze() -> Result<StartupReport, CoreError> {
        let hostname_output = std::process::Command::new("systemd-analyze")
            .output()
            .map_err(|e| {
                CoreError::new(
                    ErrorKind::Monitor,
                    "procs.systemd_analyze_failed",
                    true,
                    format!("systemd-analyze is unavailable: {e}"),
                    None,
                )
            })?;

        let hostname_text = String::from_utf8_lossy(&hostname_output.stdout).to_string();
        let (firmware_ms, loader_ms, kernel_ms, userspace_ms) =
            Self::parse_hostname_phases(&hostname_text);

        let blame_output = std::process::Command::new("systemd-analyze")
            .args(["blame", "--no-pager"])
            .output();

        let mut slowest_units = Vec::new();
        if let Ok(out) = blame_output {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(unit) = Self::parse_blame_line(line) {
                    slowest_units.push(unit);
                }
            }
        }
        slowest_units.truncate(10);

        let total_ms = firmware_ms + loader_ms + kernel_ms + userspace_ms;

        Ok(StartupReport {
            firmware_ms,
            loader_ms,
            kernel_ms,
            userspace_ms,
            total_ms,
            slowest_units,
        })
    }

    /// Parses a `Startup finished in X (firmware) + Y (loader) + ...` line.
    fn parse_hostname_phases(text: &str) -> (u64, u64, u64, u64) {
        let mut firmware = 0;
        let mut loader = 0;
        let mut kernel = 0;
        let mut userspace = 0;

        for line in text.lines() {
            if !line.starts_with("Startup finished in") {
                continue;
            }
            for (label, slot) in [
                ("firmware)", 0),
                ("loader)", 1),
                ("kernel)", 2),
                ("userspace)", 3),
            ] {
                if let Some(idx) = line.find(label) {
                    let head = &line[..idx];
                    if let Some(value) = Self::last_duration_ms(head) {
                        match slot {
                            0 => firmware = value,
                            1 => loader = value,
                            2 => kernel = value,
                            _ => userspace = value,
                        }
                    }
                }
            }
        }

        (firmware, loader, kernel, userspace)
    }

    /// Parses one `systemd-analyze blame` row into a unit cost.
    fn parse_blame_line(line: &str) -> Option<StartupUnitCost> {
        let (duration_part, unit_part) = line.trim().split_once(char::is_whitespace)?;
        let cost_ms = Self::parse_duration_ms(duration_part);
        let unit_name = unit_part.trim().to_string();
        if unit_name.is_empty() {
            return None;
        }
        Some(StartupUnitCost { unit_name, cost_ms })
    }

    /// Parses `1.234s`, `120ms` or `2min 3.456s` into milliseconds.
    ///
    /// Duration text is fractional by nature and the caller wants whole
    /// milliseconds, so the rounded value is cast rather than floored.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn parse_duration_ms(text: &str) -> u64 {
        let mut total_ms: f64 = 0.0;
        let mut number = String::new();
        let mut unit = String::new();

        for ch in text.trim().chars() {
            if ch.is_ascii_digit() || ch == '.' {
                if !unit.is_empty() {
                    total_ms += Self::scale(number.parse().unwrap_or(0.0), &unit);
                    number.clear();
                    unit.clear();
                }
                number.push(ch);
            } else if !ch.is_whitespace() {
                unit.push(ch);
            }
        }
        if !number.is_empty() {
            total_ms += Self::scale(number.parse().unwrap_or(0.0), &unit);
        }

        // A negative sum can only come from malformed input; clamp it.
        total_ms.max(0.0).round() as u64
    }

    /// Returns the trailing duration in a `... + 1.234s (label)` string.
    fn last_duration_ms(text: &str) -> Option<u64> {
        let tail = text.rsplit('+').next()?.trim();
        let parts: Vec<&str> = tail.split_whitespace().collect();
        parts
            .iter()
            .rev()
            .find_map(|p| Self::parse_single_duration_ms(p))
    }

    fn parse_single_duration_ms(text: &str) -> Option<u64> {
        let trimmed = text.trim_start_matches('(').trim_end_matches(')');
        if trimmed.is_empty() || !trimmed.chars().next().unwrap().is_ascii_digit() {
            return None;
        }
        let value = Self::parse_duration_ms(trimmed);
        if value == 0 { None } else { Some(value) }
    }

    fn scale(value: f64, unit: &str) -> f64 {
        match unit.trim_start_matches('(') {
            "h" => value * 3_600_000.0,
            "min" => value * 60_000.0,
            "s" | "sec" => value * 1_000.0,
            "ms" => value,
            _ if unit.is_empty() => 0.0,
            _ => value,
        }
    }
}

/// Looks for application leftovers with no owning package.
pub struct ConfigLeftoverFinder;

impl ConfigLeftoverFinder {
    /// Scans the usual config and cache roots for directories whose package
    /// no longer exists.
    ///
    /// This is deliberately conservative: it reports candidates and lets the
    /// user confirm, because a directory can be hand-crafted data.
    pub fn find() -> Result<Vec<ConfigLeftover>, CoreError> {
        // Without `HOME` there is no user config tree to scan; falling back
        // to `/tmp` would report unrelated temp directories as leftovers.
        let home = std::env::var("HOME").map_err(|_| {
            CoreError::new(
                ErrorKind::Monitor,
                "procs.no_home",
                false,
                "HOME is not set, so application leftovers cannot be located.",
                None,
            )
        })?;
        let home = std::path::PathBuf::from(home);

        let candidates = Self::collect_installed_ids();
        let mut leftovers = Vec::new();

        for root in [
            home.join(".config"),
            home.join(".cache"),
            home.join(".local/share"),
        ] {
            if !root.exists() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };

            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_dir() {
                    continue;
                }

                let dir_name = entry.file_name().to_string_lossy().to_string();
                let suspected = Self::suspected_app(&dir_name);

                if !Self::package_installed(suspected, &candidates) {
                    leftovers.push(ConfigLeftover {
                        path: Self::collapse_home(&path, &home),
                        size_bytes: Self::dir_size(&path),
                        suspected_app: Some(dir_name),
                    });
                }
            }
        }

        leftovers.sort_by_key(|l| std::cmp::Reverse(l.size_bytes));
        leftovers.truncate(50);
        Ok(leftovers)
    }

    /// The token a directory name implies, used to find its owning package.
    ///
    /// Reverse-domain ids match on both the whole id and their last segment,
    /// so `org.mozilla.firefox` is recognised as well as `firefox`.
    fn suspected_app(dir_name: &str) -> &str {
        dir_name
    }

    /// True when an installed package id *equals* the candidate token, or
    /// equals its last reverse-domain segment (and vice versa).
    ///
    /// Substring matching suppressed real leftovers whenever any installed
    /// package merely contained a short token — a `git` config dir was
    /// "explained" by `github-cli`, an `ssh` dir by `openssh-client`, and so
    /// on. Equality on the full id or its final segment keeps the
    /// reverse-domain convenience without the false matches.
    fn package_installed(candidate: &str, installed: &[String]) -> bool {
        let needle = candidate.to_lowercase();
        let last = needle.rsplit('.').next().unwrap_or(&needle);

        installed.iter().any(|pkg| {
            let p = pkg.to_lowercase();
            let p_last = p.rsplit('.').next().unwrap_or(&p);
            p == needle || p_last == needle || (!last.is_empty() && (p == last || p_last == last))
        })
    }

    /// Asks the system's own package toolchains what is installed.
    ///
    /// `atp-procs` cannot depend on `atp-pkg`, so this reads the same databases
    /// through the underlying tools rather than duplicating the backend logic.
    fn collect_installed_ids() -> Vec<String> {
        let mut ids = Vec::new();

        let queries: [(&str, &[&str]); 5] = [
            ("flatpak", &["list", "--app", "--columns=application"]),
            ("flatpak", &["list", "--runtime", "--columns=application"]),
            ("snap", &["list"]),
            ("dpkg-query", &["-f", "${Package}\n", "-W"]),
            ("rpm", &["-qa", "--qf", "%{NAME}\n"]),
        ];

        for (tool, args) in queries {
            if let Ok(out) = std::process::Command::new(tool).args(args).output()
                && out.status.success()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let id = line.split_whitespace().next().unwrap_or("").to_string();
                    if !id.is_empty() {
                        ids.push(id);
                    }
                }
            }
        }

        ids.sort();
        ids.dedup();
        ids
    }

    fn dir_size(path: &std::path::Path) -> u64 {
        // Bounded walk: a leftover dir can hold a huge tree, and this runs
        // synchronously inside a Tauri command. Past the entry budget the
        // partial total is still a useful "large" signal for sorting.
        const MAX_ENTRIES: usize = 200_000;
        let mut total = 0;
        let mut visited = 0usize;
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            if visited >= MAX_ENTRIES {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited >= MAX_ENTRIES {
                    break;
                }
                let child = entry.path();
                if let Ok(meta) = std::fs::symlink_metadata(&child) {
                    if meta.is_dir() {
                        stack.push(child);
                    } else {
                        total += meta.len();
                    }
                }
            }
        }
        total
    }

    fn collapse_home(path: &std::path::Path, home: &std::path::Path) -> String {
        match path.strip_prefix(home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_duration_ms_units() {
        assert_eq!(StartupAnalyzer::parse_duration_ms("1.234s"), 1234);
        assert_eq!(StartupAnalyzer::parse_duration_ms("120ms"), 120);
        assert_eq!(StartupAnalyzer::parse_duration_ms("2min 3s"), 123_000);
        assert_eq!(StartupAnalyzer::parse_duration_ms("500us"), 500);
        assert_eq!(StartupAnalyzer::parse_duration_ms(""), 0);
    }

    #[test]
    fn test_parse_hostname_phases() {
        let text = "Startup finished in 1.2s (firmware) + 34ms (loader) + 2.5s (kernel) + 12.8s (userspace) = 16.5s";
        let (fw, loader, kernel, userspace) = StartupAnalyzer::parse_hostname_phases(text);
        assert_eq!((fw, loader, kernel, userspace), (1200, 34, 2500, 12_800));
    }

    #[test]
    fn test_parse_hostname_phases_ignores_other_lines() {
        let (fw, loader, kernel, userspace) =
            StartupAnalyzer::parse_hostname_phases("some unrelated output\n");
        assert_eq!((fw, loader, kernel, userspace), (0, 0, 0, 0));
    }

    #[test]
    fn test_parse_blame_line() {
        let unit = StartupAnalyzer::parse_blame_line("  4.512s NetworkManager-wait-online.service")
            .unwrap();
        assert_eq!(unit.cost_ms, 4512);
        assert_eq!(unit.unit_name, "NetworkManager-wait-online.service");

        assert!(StartupAnalyzer::parse_blame_line("").is_none());
        assert!(StartupAnalyzer::parse_blame_line("garbage").is_none());
    }

    #[test]
    fn test_package_installed_matches_reverse_domain_and_token() {
        let installed = vec!["org.mozilla.firefox".to_string(), "gnome-shell".to_string()];

        // A reverse-domain id matches both the whole id and the last segment.
        assert!(ConfigLeftoverFinder::package_installed(
            "org.mozilla.firefox",
            &installed
        ));
        assert!(ConfigLeftoverFinder::package_installed(
            "firefox", &installed
        ));

        // Nothing similar installed, so it is a leftover candidate.
        assert!(!ConfigLeftoverFinder::package_installed(
            "org.acme.ghost",
            &installed
        ));

        // Substring lookalikes must not suppress a real leftover: a `fire`
        // directory is not explained by the `firefox` package.
        assert!(!ConfigLeftoverFinder::package_installed("fire", &installed));
        assert!(!ConfigLeftoverFinder::package_installed(
            "mozilla", &installed
        ));
    }

    #[test]
    fn test_collapse_home_shortens_the_path() {
        let home = std::path::PathBuf::from("/home/tester");
        let path = home.join(".config/ghost");
        assert_eq!(
            ConfigLeftoverFinder::collapse_home(&path, &home),
            "~/.config/ghost"
        );
    }
}
