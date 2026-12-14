use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use sysinfo::{ProcessesToUpdate, System};

use crate::rule::CleanerRule;
use atp_safety::policy::Candidate;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleScanResult {
    pub rule_id: String,
    pub name: String,
    pub category: String,
    pub risk_tier: u8,
    pub reclaimable_bytes: u64,
    pub file_count: usize,
    pub sample_paths: Vec<PathBuf>,
    pub matched_paths: Vec<PathBuf>,
    #[serde(skip)]
    pub(crate) candidates: Vec<Candidate>,
    #[serde(skip)]
    pub(crate) reviewed_rule: Option<CleanerRule>,
    pub skipped: BTreeMap<String, usize>,
    pub running_apps_blocking: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryScanResult {
    pub category_id: String,
    pub display_name: String,
    pub reclaimable_bytes: u64,
    pub file_count: usize,
    pub rules: Vec<RuleScanResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSummary {
    pub preview_id: String,
    pub total_reclaimable_bytes: u64,
    pub total_file_count: usize,
    pub categories: Vec<CategoryScanResult>,
    pub blocked_by_running_apps: bool,
}

pub struct ParallelScanner;

impl ParallelScanner {
    /// Detects all running processes currently executing on the machine.
    pub fn get_running_process_names() -> HashSet<String> {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        let mut names = HashSet::new();
        for process in sys.processes().values() {
            let name = process.name().to_string_lossy().to_lowercase();
            names.insert(name);
        }
        names
    }

    /// Scans a collection of rules in parallel using Rayon.
    pub fn scan_rules(rules: &[CleanerRule]) -> ScanSummary {
        let running_processes = Self::get_running_process_names();

        // Scan rules concurrently
        let rule_results: Vec<RuleScanResult> = rules
            .par_iter()
            .map(|rule| Self::scan_single_rule(rule, &running_processes))
            .collect();

        // Group into categories
        let mut category_map: std::collections::BTreeMap<String, Vec<RuleScanResult>> =
            std::collections::BTreeMap::new();

        let mut total_reclaimable_bytes = 0u64;
        let mut total_file_count = 0usize;
        let mut any_blocked = false;

        let mut seen = HashSet::new();
        for mut r in rule_results {
            r.candidates.retain(|c| seen.insert(c.path()));
            r.reclaimable_bytes = r.candidates.iter().map(Candidate::size).sum();
            r.matched_paths = r.candidates.iter().map(Candidate::path).collect();
            r.sample_paths = r.matched_paths.iter().take(5).cloned().collect();
            r.file_count = r.candidates.len();
            total_reclaimable_bytes += r.reclaimable_bytes;
            total_file_count += r.file_count;
            if !r.running_apps_blocking.is_empty() {
                any_blocked = true;
            }
            category_map.entry(r.category.clone()).or_default().push(r);
        }

        let mut categories = Vec::new();
        for (cat_id, cat_rules) in category_map {
            let cat_bytes: u64 = cat_rules.iter().map(|r| r.reclaimable_bytes).sum();
            let cat_files: usize = cat_rules.iter().map(|r| r.file_count).sum();
            let display_name = Self::format_category_title(&cat_id);

            categories.push(CategoryScanResult {
                category_id: cat_id,
                display_name,
                reclaimable_bytes: cat_bytes,
                file_count: cat_files,
                rules: cat_rules,
            });
        }

        ScanSummary {
            preview_id: String::new(),
            total_reclaimable_bytes,
            total_file_count,
            categories,
            blocked_by_running_apps: any_blocked,
        }
    }

    fn scan_single_rule(rule: &CleanerRule, running_processes: &HashSet<String>) -> RuleScanResult {
        let running_apps_blocking: Vec<_> = rule
            .requires_closed
            .iter()
            .filter(|app| running_processes.contains(&app.to_lowercase()))
            .cloned()
            .collect();
        let (candidates, skipped) =
            if running_processes.is_empty() && !rule.requires_closed.is_empty() {
                (
                    vec![],
                    BTreeMap::from([("cleaner.process_check_failed".into(), 1)]),
                )
            } else if running_apps_blocking.is_empty() {
                rule.scan()
            } else {
                (vec![], BTreeMap::from([("cleaner.app_running".into(), 1)]))
            };
        RuleScanResult {
            reviewed_rule: Some(rule.clone()),
            rule_id: rule.id.clone(),
            name: rule.name.clone(),
            category: rule.category.clone(),
            risk_tier: rule.risk_tier,
            reclaimable_bytes: 0,
            file_count: 0,
            sample_paths: vec![],
            matched_paths: vec![],
            running_apps_blocking,
            candidates,
            skipped,
        }
    }

    fn format_category_title(cat: &str) -> String {
        match cat {
            "browser" => "Web Browsers".into(),
            "system" => "System Caches & Logs".into(),
            "package_cache" => "Package Manager Archives".into(),
            "dev" => "Development Artifacts".into(),
            "app_cache" => "Desktop Application Caches".into(),
            other => {
                let mut c = other.chars();
                match c.next() {
                    None => String::new(),
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::CleanerRule;
    use std::fs;

    #[test]
    fn test_scan_single_rule_matches_files() {
        if !crate::isolated() {
            return;
        }
        let temp_dir = atp_safety::guard::home().unwrap().join(".cache/thumbnails");
        let _ = fs::create_dir_all(&temp_dir);

        let file1 = temp_dir.join("temp_file_1.cache");
        let file2 = temp_dir.join("temp_file_2.cache");
        fs::write(&file1, b"1234567890").unwrap(); // 10 bytes
        fs::write(&file2, b"abcdefghij12345").unwrap(); // 15 bytes

        let rule = CleanerRule {
            id: "test-temp".into(),
            name: "Test Temp Files".into(),
            category: "system".into(),
            description: "Temporary files".into(),
            paths: vec!["~/.cache/thumbnails/*.cache".into()],
            requires_closed: vec![],
            risk_tier: 2,
            explanation: "Testing".into(),
            keep_domains: vec![],
        };

        let summary = ParallelScanner::scan_rules(&[rule]);

        assert_eq!(summary.total_file_count, 2);
        assert_eq!(summary.total_reclaimable_bytes, 25);
        assert_eq!(summary.categories.len(), 1);
        assert_eq!(summary.categories[0].category_id, "system");
        assert!(!summary.blocked_by_running_apps);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_detects_running_process_lock() {
        let running = ParallelScanner::get_running_process_names();
        assert!(
            !running.is_empty(),
            "Must detect at least one running process on Linux"
        );
        // A randomly selected kernel worker can disappear between the samples.
        let sample_running = std::fs::read_to_string("/proc/self/comm")
            .unwrap()
            .trim()
            .to_lowercase();
        assert!(running.contains(&sample_running));

        let rule = CleanerRule {
            id: "test-lock".into(),
            name: "Test Lock".into(),
            category: "dev".into(),
            description: "Testing app lock".into(),
            paths: vec!["/tmp/non_existent_path_xyz/**".into()],
            requires_closed: vec![sample_running.clone()],
            risk_tier: 2,
            explanation: "Testing".into(),
            keep_domains: vec![],
        };

        let summary = ParallelScanner::scan_rules(&[rule]);
        assert!(
            summary.blocked_by_running_apps,
            "Should detect running process: {}",
            sample_running
        );
    }

    #[test]
    fn test_scan_all_discovered_rules_performance() {
        if !crate::isolated() {
            return;
        }
        use crate::rule::RuleEngine;
        let engine = RuleEngine::discover_and_load().expect("Discover must succeed");
        let start = std::time::Instant::now();
        let summary = ParallelScanner::scan_rules(engine.rules());
        let elapsed = start.elapsed();

        assert!(
            elapsed.as_millis() < 2500,
            "Scanning must finish under 2.5s, took {:?}",
            elapsed
        );
        assert!(!summary.categories.is_empty());
    }

    #[test]
    fn test_file_counts_do_not_double_count_across_rules() {
        if !crate::isolated() {
            return;
        }
        use crate::rule::RuleEngine;
        let engine = RuleEngine::discover_and_load().expect("Discover must succeed");
        let summary = ParallelScanner::scan_rules(engine.rules());

        // The reclaimable figure the health score reasons over must be the
        // union of matched files, never a sum that counts a file twice.
        let unique: HashSet<PathBuf> = summary
            .categories
            .iter()
            .flat_map(|c| c.rules.iter().flat_map(|r| r.matched_paths.iter().cloned()))
            .collect();

        let summed: usize = summary
            .categories
            .iter()
            .flat_map(|c| c.rules.iter().map(|r| r.file_count))
            .sum();

        assert_eq!(
            summed,
            unique.len(),
            "file counts double-count across rules; the health score would overstate junk"
        );
    }
}

/// Only the opaque token crosses IPC. A background scan cannot replace a
/// reviewed set, and a client cannot submit its own paths or file identities.
#[derive(Default)]
pub struct Previews(std::sync::Mutex<BTreeMap<String, (std::time::Instant, ScanSummary)>>);

impl Previews {
    pub fn issue(&self, mut scan: ScanSummary) -> Result<ScanSummary, atp_core::CoreError> {
        use std::io::Read;
        let mut bytes = [0; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|_| {
                atp_core::CoreError::safety("safety.no_random", "Cannot create a preview token")
            })?;
        let id = format!("{:032x}", u128::from_ne_bytes(bytes));
        scan.preview_id.clone_from(&id);
        let mut pending = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.retain(|_, (t, _)| t.elapsed().as_secs() < 600);
        if pending.len() >= 8
            && let Some(key) = pending
                .iter()
                .min_by_key(|(_, v)| v.0)
                .map(|(k, _)| k.clone())
        {
            pending.remove(&key);
        }
        for rule in scan.categories.iter_mut().flat_map(|cat| &mut cat.rules) {
            rule.matched_paths = Vec::new();
        }
        let mut display = scan.clone();
        for r in display.categories.iter_mut().flat_map(|cat| &mut cat.rules) {
            r.matched_paths = Vec::new();
            r.candidates = Vec::new();
        }
        pending.insert(id, (std::time::Instant::now(), scan));
        Ok(display)
    }

    pub fn take(&self, id: &str, ids: &[String]) -> Result<ScanSummary, atp_core::CoreError> {
        for rule in ids {
            atp_safety::policy::check_id(rule)?;
        }
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
            .filter(|(t, _)| t.elapsed().as_secs() < 600)
            .map(|(_, s)| s)
            .ok_or_else(|| {
                atp_core::CoreError::cleaner(
                    "cleaner.preview_required",
                    "Scan again before cleaning. The preview is missing, expired or already used.",
                )
            })
    }
}
