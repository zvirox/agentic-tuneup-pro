use crate::cookie_filter;
use crate::rule::CleanerRule;
use crate::scanner::ParallelScanner;
use atp_core::{CoreError, ErrorKind};
use atp_safety::{AuditStore, QuarantineStore};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How long a quarantined file stays recoverable.
const QUARANTINE_RETENTION_SECS: u64 = 7 * 86400;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanExecutionOutput {
    pub session_id: String,
    pub bytes_freed: u64,
    pub files_count: usize,
    pub quarantine_path: PathBuf,
    /// Cookies removed by domain filtering, when a keep-list rule ran.
    #[serde(default)]
    pub cookies_removed: usize,
}

pub struct CleanerExecutor;

impl CleanerExecutor {
    /// Executes cleaner on selected rule IDs by staging files into quarantine
    /// and recording the audit log.
    ///
    /// Rules that declare cookie keep-lists are filtered in place instead of
    /// moved: the untouched database is copied into the same quarantine session
    /// first, so Undo restores it while the kept domains stay signed in.
    pub fn execute_clean(
        selected_rule_ids: &[String],
        rules: &[CleanerRule],
        q_store: &QuarantineStore,
        audit_store: &AuditStore,
    ) -> Result<CleanExecutionOutput, CoreError> {
        let active_rules: Vec<CleanerRule> = rules
            .iter()
            .filter(|r| selected_rule_ids.contains(&r.id))
            .cloned()
            .collect();

        if active_rules.is_empty() {
            return Err(CoreError::new(
                ErrorKind::Cleaner,
                "cleaner.no_rules_selected",
                false,
                "No valid cleaner rules selected for execution.",
                None,
            ));
        }

        let summary = ParallelScanner::scan_rules(&active_rules);

        let mut moved_paths: Vec<PathBuf> = Vec::new();
        let mut cookie_targets: Vec<(PathBuf, Vec<String>)> = Vec::new();
        let mut unblocked_rule_ids: Vec<String> = Vec::new();
        let mut blocking_apps: Vec<String> = Vec::new();

        for cat in &summary.categories {
            for result in &cat.rules {
                if !result.running_apps_blocking.is_empty() {
                    blocking_apps.extend(result.running_apps_blocking.clone());
                    continue;
                }

                let Some(rule) = active_rules.iter().find(|r| r.id == result.rule_id) else {
                    continue;
                };

                if rule.preserves_cookies() {
                    for path in &result.matched_paths {
                        cookie_targets.push((path.clone(), rule.keep_domains.clone()));
                    }
                } else {
                    moved_paths.extend(result.matched_paths.clone());
                }
                unblocked_rule_ids.push(result.rule_id.clone());
            }
        }
        blocking_apps.sort();
        blocking_apps.dedup();

        if moved_paths.is_empty() && cookie_targets.is_empty() {
            return Self::nothing_to_do(q_store, blocking_apps);
        }

        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let session_id = format!("q_{}_{:04x}", now_unix, fastrand::u16(..));

        // Stage the plain moves first; cookie backups are appended after.
        let mut manifest = q_store.stage_files(&session_id, &unblocked_rule_ids, &moved_paths)?;

        let mut cookies_removed = 0usize;
        for (cookie_db, keep_domains) in &cookie_targets {
            let backup = match q_store.back_up_file(&session_id, cookie_db, manifest.files.len()) {
                Ok(entry) => entry,
                Err(e) => {
                    eprintln!(
                        "[ATP] Skipped cookie filtering for {}: {e}",
                        cookie_db.display()
                    );
                    continue;
                }
            };

            let backup_path = q_store
                .session_files_dir(&session_id)
                .join(&backup.relative_path);
            match cookie_filter::filter_cookie_database(cookie_db, keep_domains, &backup_path) {
                Ok(removed) => cookies_removed += removed,
                Err(e) => {
                    eprintln!(
                        "[ATP] Cookie database {} left untouched: {e}",
                        cookie_db.display()
                    );
                    continue;
                }
            }

            manifest.total_bytes += backup.size_bytes;
            manifest.files.push(backup);
        }

        q_store.write_manifest(&session_id, &manifest)?;
        let _ = audit_store
            .record_quarantine_session(&manifest, (now_unix + QUARANTINE_RETENTION_SECS) as i64);
        let _ = audit_store.record(
            "user",
            "cleaner.execute_clean",
            &unblocked_rule_ids.join(", "),
            2,
            "success",
            &serde_json::json!({
                "bytes_freed": manifest.total_bytes,
                "files_count": manifest.files.len(),
                "cookies_removed": cookies_removed,
                "session_id": session_id,
            })
            .to_string(),
        );

        let quarantine_path = q_store.session_path(&session_id);
        let bytes_freed = manifest.total_bytes;
        let files_count = manifest.files.len();

        Ok(CleanExecutionOutput {
            session_id,
            bytes_freed,
            files_count,
            quarantine_path,
            cookies_removed,
        })
    }

    /// Returns the "nothing to do" result, explaining a running-app lock if any.
    fn nothing_to_do(
        q_store: &QuarantineStore,
        blocking_apps: Vec<String>,
    ) -> Result<CleanExecutionOutput, CoreError> {
        if !blocking_apps.is_empty() {
            return Err(CoreError::new(
                ErrorKind::Cleaner,
                "cleaner.browser_running",
                true,
                format!(
                    "Applications must be closed before cleaning: {}",
                    blocking_apps.join(", ")
                ),
                Some(serde_json::json!({ "blocking_apps": blocking_apps })),
            ));
        }

        Ok(CleanExecutionOutput {
            session_id: "none".into(),
            bytes_freed: 0,
            files_count: 0,
            quarantine_path: q_store.base_dir().to_path_buf(),
            cookies_removed: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_execute_clean_to_quarantine_and_audit() {
        let base_tmp = std::env::temp_dir().join(format!("atp_test_exec_{}", std::process::id()));
        let quarantine_dir = base_tmp.join("quarantine");
        let target_dir = base_tmp.join("junk");
        let db_path = base_tmp.join("audit.db");
        let _ = fs::create_dir_all(&quarantine_dir);
        let _ = fs::create_dir_all(&target_dir);

        let junk_file = target_dir.join("cache.dat");
        fs::write(&junk_file, b"junk data bytes 123").unwrap();

        let q_store = QuarantineStore::new(quarantine_dir.clone());
        let audit_store = AuditStore::open(&db_path).unwrap();

        let rule = CleanerRule {
            id: "junk-rule".into(),
            name: "Junk Rule".into(),
            category: "system".into(),
            description: "Test".into(),
            paths: vec![format!("{}/*.dat", target_dir.display())],
            requires_closed: vec![],
            risk_tier: 2,
            explanation: "Testing".into(),
            keep_domains: vec![],
        };

        let output = CleanerExecutor::execute_clean(
            &["junk-rule".to_string()],
            &[rule],
            &q_store,
            &audit_store,
        )
        .expect("Clean execution must succeed");

        assert_eq!(output.files_count, 1);
        assert_eq!(output.bytes_freed, 19);
        assert!(!junk_file.exists(), "original junk file should be moved");
        assert!(q_store.session_path(&output.session_id).exists());

        let sessions = audit_store.list_quarantine_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, output.session_id);
        assert_eq!(sessions[0].status, "active");

        let _ = fs::remove_dir_all(&base_tmp);
    }
}
