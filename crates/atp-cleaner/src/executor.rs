use crate::{CleanerRule, ParallelScanner, ScanSummary};
use atp_core::CoreError;
use atp_safety::{AuditStore, QuarantineStore, policy::check_id, quarantine::RETENTION};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanExecutionOutput {
    pub session_id: String,
    pub bytes_staged: u64,
    pub files_count: usize,
    pub quarantine_path: PathBuf,
    pub cookies_removed: usize,
    pub skipped: BTreeMap<String, usize>,
}

pub struct CleanerExecutor;
impl CleanerExecutor {
    pub fn execute_clean(
        ids: &[String],
        rules: &[CleanerRule],
        preview: &ScanSummary,
        q: &QuarantineStore,
        audit: &AuditStore,
        actor: &str,
    ) -> Result<CleanExecutionOutput, CoreError> {
        let running = ParallelScanner::get_running_process_names();
        let mut selected = Vec::new();
        let mut skipped = BTreeMap::new();
        let mut blocking = Vec::new();
        if ids.is_empty() {
            return Err(CoreError::cleaner(
                "cleaner.no_rules_selected",
                "Select a rule first",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            if !seen.insert(id) {
                return Err(CoreError::cleaner(
                    "cleaner.duplicate_rule",
                    "Duplicate selection",
                ));
            }
            check_id(id)?;
            let invalid = || {
                CoreError::cleaner(
                    "cleaner.invalid_preview",
                    "Rule missing from this preview. Scan again.",
                )
            };
            let rule = rules.iter().find(|r| &r.id == id).ok_or_else(invalid)?;
            rule.validate_safety()?;
            let result = preview
                .categories
                .iter()
                .flat_map(|c| &c.rules)
                .find(|r| &r.rule_id == id)
                .ok_or_else(invalid)?;
            if result.reviewed_rule.as_ref() != Some(rule) {
                return Err(invalid());
            }
            for (reason, n) in &result.skipped {
                *skipped.entry(reason.clone()).or_default() += n;
            }
            if running.is_empty() && !rule.requires_closed.is_empty() {
                return Err(CoreError::cleaner(
                    "cleaner.process_check_failed",
                    "Cannot verify running applications",
                ));
            }
            let locks: Vec<_> = rule
                .requires_closed
                .iter()
                .filter(|app| running.contains(&app.to_lowercase()))
                .cloned()
                .collect();
            if !locks.is_empty() || !result.running_apps_blocking.is_empty() {
                blocking.extend(locks);
                blocking.extend(result.running_apps_blocking.clone());
                *skipped.entry("cleaner.blocked".into()).or_default() += result.candidates.len();
                continue;
            }
            for c in &result.candidates {
                if c.rule() != id {
                    return Err(invalid());
                }
                if let Err(err) = c.recheck() {
                    *skipped.entry(err.code).or_default() += 1;
                } else {
                    selected.push(c.clone());
                }
            }
        }
        let mut out = CleanExecutionOutput {
            session_id: "none".into(),
            bytes_staged: 0,
            files_count: 0,
            quarantine_path: q.base_dir().to_owned(),
            cookies_removed: 0,
            skipped,
        };
        let target = ids.join(", ");
        if !selected.is_empty() {
            let id = format!(
                "q_{}_{:032x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                fastrand::u128(..)
            );
            let details =
                serde_json::json!({"session_id":id,"planned":selected.len(),"skipped":out.skipped});
            audit.record(
                actor,
                "cleaner.stage",
                &target,
                2,
                "started",
                &details.to_string(),
            )?;
            let manifest = match q.stage_files(&id, &selected) {
                Ok(m) => m,
                Err(mut e) => {
                    let recovery = q.read_manifest(&id).ok();
                    if let Some(m) = &recovery {
                        audit.record_quarantine_session(m, i64::MAX)?;
                    }
                    let details = serde_json::json!({"session_id":id,"reason":e.code,"skipped":out.skipped,"journal_files":recovery.map(|m|m.files.len())});
                    audit.record(
                        actor,
                        "cleaner.execute_clean",
                        &target,
                        2,
                        "failed",
                        &details.to_string(),
                    )?;
                    e.user_message
                        .push_str(&format!(". Check quarantine session {id} before retrying."));
                    return Err(e);
                }
            };
            audit.record_quarantine_session(&manifest, manifest.created_at + RETENTION)?;
            out.bytes_staged = manifest.total_bytes;
            out.files_count = manifest.files.len();
            out.cookies_removed = manifest.files.iter().map(|f| f.cookies_removed).sum();
            out.quarantine_path = q.session_path(&id);
            out.session_id = id;
        }
        let status = if out.files_count > 0 {
            "success"
        } else {
            "skipped"
        };
        let details = serde_json::json!({
            "session_id":out.session_id,"bytes_staged":out.bytes_staged,
            "files_count":out.files_count,"skipped":out.skipped,"cookies_removed":out.cookies_removed
        });
        audit.record(
            actor,
            "cleaner.execute_clean",
            &target,
            2,
            status,
            &details.to_string(),
        )?;
        if out.files_count == 0 && !blocking.is_empty() {
            return Err(CoreError::cleaner(
                "cleaner.browser_running",
                format!(
                    "Close these applications and scan again: {}",
                    blocking.join(", ")
                ),
            ));
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_execute_clean_to_quarantine_and_audit() {
        if !crate::isolated() {
            return;
        }
        let base_tmp = atp_safety::guard::home().unwrap();
        let quarantine_dir = base_tmp.join("quarantine");
        let target_dir = base_tmp.join(".cache/thumbnails");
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
            paths: vec!["~/.cache/thumbnails/*.dat".into()],
            requires_closed: vec![],
            risk_tier: 2,
            explanation: "Testing".into(),
            keep_domains: vec![],
        };

        let preview = ParallelScanner::scan_rules(std::slice::from_ref(&rule));
        let output = CleanerExecutor::execute_clean(
            &["junk-rule".to_string()],
            &[rule],
            &preview,
            &q_store,
            &audit_store,
            "user",
        )
        .expect("Clean execution must succeed");

        assert_eq!(output.files_count, 1);
        assert_eq!(output.bytes_staged, 19);
        assert!(!junk_file.exists(), "original junk file should be moved");
        assert!(q_store.session_path(&output.session_id).exists());

        let sessions = audit_store.list_quarantine_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, output.session_id);
        assert_eq!(sessions[0].status, "active");
    }
}
