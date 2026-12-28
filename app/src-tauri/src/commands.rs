use crate::agent::{AgentConfig, AgentEngine};
use crate::signals::HealthSignals;

static UI_PREVIEWS: std::sync::LazyLock<atp_cleaner::Previews> =
    std::sync::LazyLock::new(atp_cleaner::Previews::default);

/// In-flight package plans, so one can be cancelled while it awaits Polkit.
static ACTIVE_PKG_PLANS: std::sync::LazyLock<
    tokio::sync::Mutex<std::collections::HashMap<String, tokio_util::sync::CancellationToken>>,
> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(std::collections::HashMap::new()));

/// Plans prepared via `pkg_prepare_action`, keyed by their (unguessable)
/// plan id, which the UI presents back as the execution token. Execution
/// requires a live entry matching the requested action/backend/package
/// exactly, and consumes it: a fabricated or replayed token cannot
/// authorize a package mutation. (Previously the token was optional and,
/// when present, a deterministic hash of public fields.)
struct PreparedPkgPlan {
    action_type: String,
    backend_id: String,
    package_id: String,
    expires: std::time::Instant,
}

static PREPARED_PKG_PLANS: std::sync::LazyLock<
    tokio::sync::Mutex<std::collections::HashMap<String, PreparedPkgPlan>>,
> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(std::collections::HashMap::new()));

/// Short-TTL caches so polling commands don't redo full system scans.
static UPDATES_BRIEF_CACHE: std::sync::LazyLock<
    tokio::sync::Mutex<Option<(std::time::Instant, String, Vec<UpdateBrief>)>>,
> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(None));
static TREEMAP_CACHE: std::sync::LazyLock<
    tokio::sync::Mutex<Option<(std::time::Instant, TreemapNode)>>,
> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(None));

/// Outcome of an executed package plan, for the UI and the audit trail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub plan_id: String,
    pub action_type: String,
    pub backend: String,
    pub package_name: String,
    pub output: String,
}
use atp_cleaner::{
    CleanExecutionOutput, CleanerExecutor, DuplicateFinder, DuplicateReport, ParallelScanner,
    RuleEngine, ScanSummary, TreemapNode,
};
use atp_core::{AuditEntry, ExecutionResult, Plan, QuarantineSessionRecord};
use atp_monitor::{
    DiagnosticEngine, DiagnosticReport, HealthScore, TelemetryMonitor, TelemetrySnapshot,
};
use atp_pkg::{
    ChangelogIntel, PackageInfo, PackageManagerManager, PackagePlan, PackageUpdate, UpdateBrief,
};
use atp_procs::{
    AppProcessGroup, AutostartEntry, AutostartManager, ConfigLeftover, ConfigLeftoverFinder,
    MaintenanceSchedule, ProcessEntry, ProcessManager, SecurityAuditor, SecurityReport,
    ServiceEntry, StartupAnalyzer, StartupReport, SystemdManager,
};
use atp_safety::{
    AuditStore, QuarantineStore, SnapshotCapability, SnapshotManager, SnapshotProvider,
    SnapshotRecord,
};
use atp_voice::{AudioCaptureSession, WhisperEngine, WhisperModelStatus};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::Emitter;
use tauri::{State, command};

fn ui_scan(categories: Option<Vec<String>>) -> Result<ScanSummary, String> {
    let engine = RuleEngine::discover_and_load().map_err(|e| e.to_string())?;
    let rules: Vec<_> = if let Some(cats) = categories {
        engine
            .rules()
            .iter()
            .filter(|r| cats.contains(&r.category))
            .cloned()
            .collect()
    } else {
        engine.rules().to_vec()
    };
    UI_PREVIEWS
        .issue(ParallelScanner::scan_rules(&rules))
        .map_err(|e| e.to_string())
}

fn ui_clean(
    selected_rule_ids: Vec<String>,
    preview_id: Option<String>,
) -> Result<CleanExecutionOutput, String> {
    let engine = RuleEngine::discover_and_load().map_err(|e| e.to_string())?;
    let q_store = QuarantineStore::default_store();
    let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;

    let scan = UI_PREVIEWS
        .take(
            preview_id.as_deref().unwrap_or_default(),
            &selected_rule_ids,
        )
        .map_err(|e| e.to_string())?;
    CleanerExecutor::execute_clean(
        &selected_rule_ids,
        engine.rules(),
        &scan,
        &q_store,
        &audit_store,
        "user",
    )
    .map_err(|e| e.to_string())
}

#[command]
pub async fn cleaner_scan(
    categories: Option<Vec<String>>,
    signals: State<'_, HealthSignals>,
) -> Result<ScanSummary, String> {
    let summary = tokio::task::spawn_blocking(move || ui_scan(categories))
        .await
        .map_err(|e| e.to_string())??;

    // Publish the real measurement so the health score scores this host, not a placeholder.
    signals.record_reclaimable_bytes(summary.total_reclaimable_bytes);
    Ok(summary)
}

#[command]
pub async fn cleaner_execute_clean(
    selected_rule_ids: Vec<String>,
    preview_id: Option<String>,
    signals: State<'_, HealthSignals>,
) -> Result<CleanExecutionOutput, String> {
    let output = tokio::task::spawn_blocking(move || ui_clean(selected_rule_ids, preview_id))
        .await
        .map_err(|e| e.to_string())??;
    // The disk changed, so the cached reclaimable figure is stale.
    signals.invalidate_reclaimable_bytes();
    Ok(output)
}

#[command]
pub async fn cleaner_list_quarantine() -> Result<Vec<QuarantineSessionRecord>, String> {
    tokio::task::spawn_blocking(|| {
        let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;
        audit_store
            .list_quarantine_sessions()
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Purges quarantine sessions that outlived the retention window.
///
/// Exposed so the UI's list view can show the current retention state and so
/// the startup purge can be retried after a failure; the automatic call runs
/// once per launch from `purge_expired_quarantine_on_startup`.
#[command]
pub async fn cleaner_purge_expired() -> Result<usize, String> {
    tokio::task::spawn_blocking(|| {
        let q_store = QuarantineStore::default_store();
        let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;
        audit_store
            .purge_expired(&q_store, "user")
            .map(|(count, _)| count)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Runs the retention purge once per launch in the background.
pub fn purge_expired_quarantine_on_startup() {
    tauri::async_runtime::spawn(async move {
        match tokio::task::spawn_blocking(|| {
            let q_store = QuarantineStore::default_store();
            let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;
            audit_store
                .purge_expired(&q_store, "startup")
                .map(|(count, _)| count)
                .map_err(|e| e.to_string())
        })
        .await
        {
            Ok(Ok(0)) => {}
            Ok(Err(e)) => eprintln!("[ATP] Startup purge skipped: {e}"),
            Ok(Ok(purged)) => {
                eprintln!("[ATP] Purged {purged} expired quarantine sessions on startup");
            }
            Err(e) => eprintln!("[ATP] Startup quarantine purge failed to join: {e}"),
        }
    });
}

#[command]
pub async fn cleaner_restore_quarantine(session_id: String) -> Result<ExecutionResult, String> {
    tokio::task::spawn_blocking(move || {
        let q_store = QuarantineStore::default_store();
        let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;

        audit_store
            .restore(&q_store, "user", &session_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn cleaner_purge_quarantine(session_id: String) -> Result<u64, String> {
    tokio::task::spawn_blocking(move || {
        let q_store = QuarantineStore::default_store();
        let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;

        audit_store
            .purge(&q_store, "user", &session_id, false)
            .map(Option::unwrap_or_default)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn safety_get_audit_log(
    limit: Option<usize>,
    initiator: Option<String>,
) -> Result<Vec<AuditEntry>, String> {
    tokio::task::spawn_blocking(move || {
        let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;
        audit_store
            .list_filtered(limit.unwrap_or(50), 0, initiator.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn telemetry_get_snapshot(
    monitor: State<'_, TelemetryMonitor>,
) -> Result<TelemetrySnapshot, String> {
    Ok(monitor.get_latest().await)
}

#[command]
pub async fn telemetry_get_history(
    limit: Option<usize>,
    monitor: State<'_, TelemetryMonitor>,
) -> Result<Vec<TelemetrySnapshot>, String> {
    Ok(monitor.get_history(limit.unwrap_or(60)).await)
}

#[command]
pub async fn health_get_score(
    monitor: State<'_, TelemetryMonitor>,
    signals: State<'_, HealthSignals>,
) -> Result<HealthScore, String> {
    let snapshot = monitor.get_latest().await;
    let (pending_updates, reclaimable_bytes) = live_health_inputs(&signals).await;
    Ok(HealthScore::calculate(
        disk_used_percent(&snapshot),
        memory_used_percent(&snapshot),
        snapshot.cpu.temperature_celsius,
        pending_updates,
        reclaimable_bytes,
    ))
}

fn disk_used_percent(snapshot: &TelemetrySnapshot) -> f32 {
    if snapshot.disk.total_bytes > 0 {
        (snapshot.disk.used_bytes as f32 / snapshot.disk.total_bytes as f32) * 100.0
    } else {
        0.0
    }
}

fn memory_used_percent(snapshot: &TelemetrySnapshot) -> f32 {
    if snapshot.memory.total_bytes > 0 {
        (snapshot.memory.used_bytes as f32 / snapshot.memory.total_bytes as f32) * 100.0
    } else {
        0.0
    }
}

/// Refreshes any stale measurement and returns the live (updates, reclaimable bytes).
async fn live_health_inputs(signals: &HealthSignals) -> (usize, u64) {
    signals.refresh_stale().await;
    let (reclaimable_bytes, pending_updates) = signals.snapshot();
    (pending_updates, reclaimable_bytes)
}

// ======================== Package Management Commands ========================

#[command]
pub async fn pkg_list_installed(
    backend_filter: Option<String>,
) -> Result<Vec<PackageInfo>, String> {
    let manager = PackageManagerManager::new();
    manager
        .list_all_installed(backend_filter.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn pkg_check_updates(
    signals: State<'_, HealthSignals>,
) -> Result<Vec<PackageUpdate>, String> {
    let manager = PackageManagerManager::new();
    let updates = manager
        .check_all_updates()
        .await
        .map_err(|e| e.to_string())?;
    signals.record_pending_updates(updates.len());
    Ok(updates)
}

#[command]
pub async fn pkg_audit_orphans() -> Result<Vec<PackageInfo>, String> {
    let manager = PackageManagerManager::new();
    manager.audit_all_orphans().await.map_err(|e| e.to_string())
}

#[command]
pub async fn pkg_prepare_action(
    action_type: String,
    backend_id: String,
    package_id: String,
) -> Result<PackagePlan, String> {
    let manager = PackageManagerManager::new();
    let plan = manager
        .prepare_action(&action_type, &backend_id, &package_id)
        .await
        .map_err(|e| e.to_string())?;

    // Register the prepared plan so `pkg_execute_plan` can require the
    // exact reviewed action/backend/package with a live, single-use token.
    {
        let mut prepared = PREPARED_PKG_PLANS.lock().await;
        prepared.retain(|_, p| p.expires > std::time::Instant::now());
        prepared.insert(
            plan.plan_id.clone(),
            PreparedPkgPlan {
                action_type,
                backend_id,
                package_id,
                expires: std::time::Instant::now() + std::time::Duration::from_secs(600),
            },
        );
    }
    Ok(plan)
}

#[command]
pub async fn pkg_execute_plan(
    action_type: String,
    backend_id: String,
    package_id: String,
    plan_token: Option<String>,
    app: tauri::AppHandle,
) -> Result<ExecutionReport, String> {
    // Execution requires the live prepared-plan token: present, unexpired,
    // and bound to exactly this action/backend/package. The entry is
    // consumed on presentation, so tokens are single-use.
    let token = plan_token.ok_or_else(|| {
        "A prepared plan token is required to execute a package action".to_string()
    })?;
    let prepared = {
        let mut guard = PREPARED_PKG_PLANS.lock().await;
        guard.remove(&token)
    }
    .ok_or_else(|| "Plan token is invalid, expired, or already used".to_string())?;
    if prepared.expires <= std::time::Instant::now() {
        return Err("Plan token has expired; review the plan again".to_string());
    }
    if prepared.action_type != action_type
        || prepared.backend_id != backend_id
        || prepared.package_id != package_id
    {
        return Err("Plan does not match the plan you reviewed".to_string());
    }

    let manager = PackageManagerManager::new();
    let plan = manager
        .prepare_action(&action_type, &backend_id, &package_id)
        .await
        .map_err(|e| e.to_string())?;

    // Register this run so it can be cancelled, and tell the UI it started.
    let cancel_token = {
        let mut guard = ACTIVE_PKG_PLANS.lock().await;
        let token = tokio_util::sync::CancellationToken::new();
        guard.insert(plan.plan_id.clone(), token.clone());
        token
    };
    let _ = app.emit("evt://pkg/plan_started", &plan.plan_id);

    let result = async {
        let helper_available = atp_pkg::PrivilegedHelper::is_available().await;
        if !helper_available {
            return Err(
                "The privileged helper (atpd-helper) is not running, so packages cannot be mutated. Start it with: sudo systemctl enable --now atpd-helper.service"
                    .to_string(),
            );
        }

        if plan.risk_tier == atp_core::RiskTier::Tier3Destructive {
            let _ = app.emit("evt://pkg/plan_progress", &format!("{}: snapshot", plan.plan_id));
            // Fail closed: a Tier 3 change without a restore point does not
            // proceed. (Previously a failed/absent snapshot was ignored and
            // the destructive action ran anyway.)
            match SnapshotManager::create_pre_change_snapshot(
                &format!("ATP pre-change snapshot before {} {}", action_type, package_id),
                None,
            ) {
                Ok(record) if record.success => {
                    eprintln!("[ATP] Pre-change snapshot created: {} via {}", record.id, record.provider);
                }
                Ok(record) => {
                    return Err(format!(
                        "Pre-change snapshot did not succeed ({}), so this Tier 3 change was not executed.",
                        record.output_or_error
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "A pre-change snapshot is required before this Tier 3 change but is unavailable: {}",
                        e.user_message
                    ));
                }
            }
        }

        let _ = app.emit("evt://pkg/plan_progress", &format!("{}: executing", plan.plan_id));

        if cancel_token.is_cancelled() {
            return Err("Plan cancelled before execution".to_string());
        }

        let outcome = manager
            .execute_action(&action_type, &backend_id, &package_id)
            .await
            .map_err(|e| e.to_string())?;

        Ok(outcome)
    }
    .await;

    // The run is over either way, so drop its cancel token.
    ACTIVE_PKG_PLANS.lock().await.remove(&plan.plan_id);

    let audit_tier = match plan.risk_tier {
        atp_core::RiskTier::Tier1Safe => 1,
        atp_core::RiskTier::Tier2Reversible => 2,
        atp_core::RiskTier::Tier3Destructive => 3,
    };

    let outcome = match result {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = app.emit("evt://pkg/plan_failed", &format!("{}: {}", plan.plan_id, e));
            // Record the failure too; the original error still returns.
            if let Ok(audit_store) = AuditStore::default_store() {
                if let Err(audit_err) = audit_store.record(
                    "user",
                    &format!("pkg.{action_type}"),
                    &package_id,
                    audit_tier,
                    "failure",
                    &serde_json::json!({ "backend": backend_id, "error": e }).to_string(),
                ) {
                    eprintln!("[ATP] Could not audit failed package plan: {audit_err}");
                }
            }
            return Err(e);
        }
    };

    let _ = app.emit("evt://pkg/plan_completed", &plan.plan_id);

    let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;
    if let Err(audit_err) = audit_store.record(
        "user",
        &format!("pkg.{action_type}"),
        &package_id,
        audit_tier,
        "success",
        &serde_json::json!({ "backend": backend_id, "output": outcome.output }).to_string(),
    ) {
        // The mutation already happened; surface the audit failure loudly
        // rather than discarding it, but do not misreport the outcome.
        eprintln!("[ATP] Package action executed but audit record failed: {audit_err}");
    }

    Ok(ExecutionReport {
        plan_id: plan.plan_id,
        action_type,
        backend: outcome.backend,
        package_name: outcome.package_name,
        output: outcome.output,
    })
}

/// Cancels a package plan that is still waiting on the Polkit prompt.
///
/// The helper decides whether the in-flight call can still be stopped; the
/// token guarantees the app stops waiting on it and auditing nothing as done.
#[command]
pub async fn pkg_cancel_plan(plan_id: String) -> Result<bool, String> {
    let token = ACTIVE_PKG_PLANS.lock().await.remove(&plan_id);
    match token {
        Some(token) => {
            token.cancel();
            Ok(true)
        }
        None => Ok(false),
    }
}
// ======================== Process & Services Commands ========================

#[command]
pub async fn proc_list(sort_by: Option<String>) -> Result<Vec<ProcessEntry>, String> {
    tokio::task::spawn_blocking(move || {
        Ok(ProcessManager::list_processes(
            sort_by.as_deref().unwrap_or("cpu"),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn proc_list_groups(sort_by: Option<String>) -> Result<Vec<AppProcessGroup>, String> {
    tokio::task::spawn_blocking(move || {
        Ok(ProcessManager::list_app_groups(
            sort_by.as_deref().unwrap_or("cpu"),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn proc_kill(
    pid: u32,
    kill_tree: Option<bool>,
    signal: Option<i32>,
) -> Result<Vec<u32>, String> {
    if pid <= 1 || pid > i32::MAX as u32 {
        return Err(format!(
            "Refusing to signal PID {pid}: out of the allowed range."
        ));
    }
    let tree = kill_tree.unwrap_or(true);
    let killed = tokio::task::spawn_blocking(move || {
        let sig = signal.unwrap_or(libc::SIGTERM);
        if tree {
            ProcessManager::kill_process_tree(pid, sig).map_err(|e| e.to_string())
        } else {
            ProcessManager::send_signal(pid, sig).map_err(|e| e.to_string())?;
            Ok(vec![pid])
        }
    })
    .await
    .map_err(|e| e.to_string())??;

    // Audit every signal the UI sends (Tier 3), success or not.
    match AuditStore::default_store() {
        Ok(audit_store) => {
            if let Err(e) = audit_store.record(
                "user",
                "procs.kill_process",
                &pid.to_string(),
                3,
                "success",
                &serde_json::json!({ "killTree": tree, "targets": killed.len() }).to_string(),
            ) {
                eprintln!("[ATP] Signal sent but audit record failed for PID {pid}: {e}");
            }
        }
        Err(e) => eprintln!("[ATP] Signal sent but audit store unavailable for PID {pid}: {e}"),
    }
    Ok(killed)
}

#[command]
pub async fn service_list(user_mode: Option<bool>) -> Result<Vec<ServiceEntry>, String> {
    SystemdManager::list_services(user_mode.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn service_control(
    unit_name: String,
    action: String,
    user_mode: Option<bool>,
) -> Result<(), String> {
    SystemdManager::control_service(&unit_name, &action, user_mode.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub fn autostart_list() -> Result<Vec<AutostartEntry>, String> {
    Ok(AutostartManager::list_entries())
}

#[command]
pub fn autostart_toggle(file_name: String, enabled: bool) -> Result<(), String> {
    AutostartManager::toggle_entry(&file_name, enabled).map_err(|e| e.to_string())
}

/// Boot-time breakdown plus the costliest systemd units.
/// Local security and privacy audit: exposed listeners, unconfined binaries
/// and world-writable paths.
/// Scans the given roots for duplicate content and oversized files.
///
/// Hard links are collapsed per inode, so the reported saving is what removing
/// the duplicates would actually free.
/// Builds the disk treemap for the current scan, so the dashboard can show
/// where the reclaimable space actually lives.
#[command]
pub async fn treemap_build() -> Result<TreemapNode, String> {
    // The treemap rescans every rule; cache briefly so dashboard polling
    // does not rescan the whole filesystem on each call.
    if let Some((at, node)) = TREEMAP_CACHE.lock().await.clone()
        && at.elapsed() < std::time::Duration::from_secs(60)
    {
        return Ok(node);
    }

    let node = tokio::task::spawn_blocking(|| {
        let engine = RuleEngine::discover_and_load().map_err(|e| e.to_string())?;
        let mut summary = ParallelScanner::scan_rules(engine.rules());
        for cat in &mut summary.categories {
            for r in &mut cat.rules {
                r.matched_paths.clear();
            }
        }
        Ok::<TreemapNode, String>(atp_cleaner::build_treemap(&summary))
    })
    .await
    .map_err(|e| e.to_string())??;

    *TREEMAP_CACHE.lock().await = Some((std::time::Instant::now(), node.clone()));
    Ok(node)
}

/// Parses a natural-language maintenance phrase into a systemd schedule.
///
/// Only the schedule is produced; installing the timer is a privileged action
/// routed through the helper.
#[command]
pub fn schedule_parse(phrase: String) -> Result<MaintenanceSchedule, String> {
    atp_procs::parse_schedule(&phrase)
}

/// What is locally known about the pending updates.
///
/// Reads installed changelogs under /usr/share/doc; nothing is fetched,
/// because ATP ships no network calls or telemetry.
#[command]
pub async fn updates_brief(doc_root: Option<String>) -> Result<Vec<UpdateBrief>, String> {
    let root_str = doc_root.unwrap_or_else(|| "/usr/share/doc".into());

    // Cache for a minute (keyed by doc root): this re-queries every package
    // backend on each call, which is far too expensive for polling.
    if let Some((at, key, briefs)) = UPDATES_BRIEF_CACHE.lock().await.clone()
        && key == root_str
        && at.elapsed() < std::time::Duration::from_secs(60)
    {
        return Ok(briefs);
    }

    let root = std::path::PathBuf::from(root_str.clone());

    // The package queries are async, so they run here; only the changelog file
    // reads are pushed off-thread.
    let manager = PackageManagerManager::new();
    let updates = manager
        .check_all_updates()
        .await
        .map_err(|e| e.to_string())?;
    let installed = manager
        .list_all_installed(None)
        .await
        .map_err(|e| e.to_string())?;

    let briefs = tokio::task::spawn_blocking(move || {
        Ok::<Vec<UpdateBrief>, String>(
            updates
                .iter()
                .map(|update| {
                    ChangelogIntel::for_package(
                        update,
                        installed.iter().find(|p| p.id == update.package_id),
                        &root,
                    )
                })
                .collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())??;

    *UPDATES_BRIEF_CACHE.lock().await = Some((std::time::Instant::now(), root_str, briefs.clone()));
    Ok(briefs)
}

#[command]
pub async fn dupe_scan(roots: Vec<String>) -> Result<DuplicateReport, String> {
    tokio::task::spawn_blocking(move || {
        let paths: Vec<std::path::PathBuf> = roots.iter().map(std::path::PathBuf::from).collect();
        DuplicateFinder::new().scan(&paths)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// One second of observed frame pacing, reported by the webview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfSample {
    /// Unix seconds, so an external reader can window the samples.
    pub t: i64,
    /// Frames presented during that second.
    pub fps: f64,
}

/// True when the app runs in frame-measurement mode (`ATP_FRAME_PROBE=1`).
///
/// The frame probe defaults to off: an rAF loop wakes the compositor every
/// frame, so an always-on counter would itself break the <1.0% idle CPU
/// requirement it is there to verify.
#[command]
pub fn frame_probe_enabled() -> bool {
    std::env::var_os("ATP_FRAME_PROBE").is_some_and(|v| v != "0")
}

/// Where frame pacing is persisted for `scripts/perf-verify.sh`.
pub fn perf_state_path() -> std::path::PathBuf {
    let base = std::env::var("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            std::path::PathBuf::from(home).join(".local/state")
        });
    base.join("agentic-tuneup-pro").join("perf.json")
}

/// Stores the frame samples the webview observed.
#[command]
pub async fn perf_report_frame_pacing(samples: Vec<PerfSample>) -> Result<(), String> {
    let path = perf_state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = serde_json::json!({ "source": "raf", "samples": samples });
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(file, &payload).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[command]
pub async fn security_audit() -> Result<SecurityReport, String> {
    // Synchronous /proc walks and subprocess calls belong off the async
    // runtime threads.
    tokio::task::spawn_blocking(|| Ok(SecurityAuditor::new().audit()))
        .await
        .map_err(|e| e.to_string())?
}

#[command]
pub async fn startup_analyze() -> Result<StartupReport, String> {
    tokio::task::spawn_blocking(|| StartupAnalyzer::analyze().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

/// Application leftovers whose owning package no longer exists.
///
/// Candidates only: confirming a removal is the user's decision.
#[command]
pub async fn startup_find_leftovers() -> Result<Vec<ConfigLeftover>, String> {
    tokio::task::spawn_blocking(|| ConfigLeftoverFinder::find().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

// ================= In-App Agent Cockpit Commands =================

#[command]
pub async fn agent_send_prompt(
    prompt: String,
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<Plan, String> {
    engine
        .plan_from_prompt(&prompt)
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn agent_get_active_plan(
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<Option<Plan>, String> {
    Ok(engine.get_active_plan().await)
}

#[command]
pub async fn agent_issue_approval_nonce(
    plan_id: String,
    step_index: usize,
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<String, String> {
    engine
        .issue_approval_nonce(&plan_id, step_index)
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn agent_approve_step(
    plan_id: String,
    step_index: usize,
    approval_nonce: String,
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<serde_json::Value, String> {
    engine
        .approve_step(&plan_id, step_index, &approval_nonce)
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn agent_reject_step(
    plan_id: String,
    step_index: usize,
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<(), String> {
    engine
        .reject_step(&plan_id, step_index)
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn agent_abort(engine: State<'_, Arc<AgentEngine>>) -> Result<(), String> {
    engine.abort_plan().await;
    Ok(())
}

#[command]
pub async fn agent_get_config(engine: State<'_, Arc<AgentEngine>>) -> Result<AgentConfig, String> {
    Ok(engine.get_config().await)
}

#[command]
pub async fn agent_update_config(
    config: AgentConfig,
    engine: State<'_, Arc<AgentEngine>>,
) -> Result<(), String> {
    engine
        .update_config(config)
        .await
        .map_err(|e| e.to_string())
}

/// Reports whether an API key is stored in the Secret Service, without ever
/// returning the key itself.
#[command]
pub fn agent_has_api_key(provider: String) -> Result<bool, String> {
    Ok(crate::secrets::has_api_key(&provider))
}

/// Removes a stored API key from the Secret Service.
#[command]
pub fn agent_clear_api_key(provider: String) -> Result<(), String> {
    crate::secrets::delete_api_key(&provider).map_err(|e| e.to_string())
}

// ==============================================================================
// Phase 7: Diagnostics, Voice Dictation & Snapshot Commands
// ==============================================================================

#[command]
pub async fn diagnostic_run_analysis(
    monitor: State<'_, TelemetryMonitor>,
    signals: State<'_, HealthSignals>,
) -> Result<DiagnosticReport, String> {
    let snapshot = monitor.get_latest().await;
    let (pending_updates, reclaimable_bytes) = live_health_inputs(&signals).await;
    let health = HealthScore::calculate(
        disk_used_percent(&snapshot),
        memory_used_percent(&snapshot),
        snapshot.cpu.temperature_celsius,
        pending_updates,
        reclaimable_bytes,
    );

    // Fetch top processes to correlate potential runaway hogs
    let procs = ProcessManager::list_processes("cpu")
        .into_iter()
        .take(15)
        .map(|p| (p.name, p.pid, p.cpu_percent, p.memory_bytes))
        .collect::<Vec<_>>();

    Ok(DiagnosticEngine::analyze(
        &snapshot,
        health.score.into(),
        &procs,
    ))
}

#[command]
pub async fn diagnostic_apply_fix(
    action_type: String,
    target: Option<String>,
    signals: State<'_, HealthSignals>,
) -> Result<String, String> {
    match action_type.as_str() {
        "kill_process" => {
            if let Some(pid_str) = target {
                let pid: u32 = pid_str
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?;
                ProcessManager::kill_process_tree(pid, 15).map_err(|e| e.to_string())?;
                Ok(format!(
                    "Successfully terminated runaway process tree (PID {pid})"
                ))
            } else {
                Err("Missing target PID for kill_process action".to_string())
            }
        }
        "clean_caches" => {
            let engine = RuleEngine::discover_and_load().map_err(|e| e.to_string())?;
            let q_store = QuarantineStore::default_store();
            let audit_store = AuditStore::default_store().map_err(|e| e.to_string())?;

            // Only regenerable caches, never user data or build artifacts, so a
            // one-click fix from a diagnostic can't surprise the user.
            const CACHE_CATEGORIES: [&str; 3] = ["system", "browser", "package_cache"];
            let cache_rules: Vec<_> = engine
                .rules()
                .iter()
                .filter(|r| {
                    CACHE_CATEGORIES.contains(&r.category.as_str())
                        && (r.id.ends_with("-cache")
                            || matches!(r.id.as_str(), "system-thumbnails" | "apt-archives"))
                        && !r.preserves_cookies()
                })
                .cloned()
                .collect();
            let cache_rule_ids: Vec<String> = cache_rules.iter().map(|r| r.id.clone()).collect();

            if cache_rule_ids.is_empty() {
                return Err("No cache rules are available to clean".to_string());
            }

            let preview = ParallelScanner::scan_rules(&cache_rules);
            let reclaimable = preview.total_reclaimable_bytes;

            let res = CleanerExecutor::execute_clean(
                &cache_rule_ids,
                engine.rules(),
                &preview,
                &q_store,
                &audit_store,
                "diagnostic",
            )
            .map_err(|e| e.to_string())?;
            signals.invalidate_reclaimable_bytes();
            Ok(format!(
                "Staged {} cache files ({:.2} MB of {} MB reclaimable)",
                res.files_count,
                res.bytes_staged as f64 / 1_000_000.0,
                reclaimable as f64 / 1_000_000.0
            ))
        }
        "lower_priority" => {
            if let Some(pid_str) = target {
                let pid: u32 = pid_str
                    .trim()
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?;
                if pid <= 1 {
                    return Err("Refusing to renice PID 1".to_string());
                }
                // Check the exit status: previously the result was ignored
                // and failure (e.g. not permitted) was reported as success.
                let output = std::process::Command::new("renice")
                    .args(["+10", "-p", &pid.to_string()])
                    .output()
                    .map_err(|e| e.to_string())?;
                if !output.status.success() {
                    return Err(format!(
                        "renice failed for process {pid}: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ));
                }
                Ok(format!("Lowered I/O and CPU priority for process {pid}"))
            } else {
                Err("Missing target PID for lower_priority action".to_string())
            }
        }
        other => Err(format!("Unknown remediation action type: {other}")),
    }
}

#[command]
pub fn snapshot_detect() -> SnapshotCapability {
    SnapshotManager::detect()
}

#[command]
pub async fn snapshot_create(
    description: String,
    provider: Option<String>,
) -> Result<SnapshotRecord, String> {
    tokio::task::spawn_blocking(move || {
        let prov = match provider.as_deref() {
            Some("timeshift") => Some(SnapshotProvider::Timeshift),
            Some("snapper") => Some(SnapshotProvider::Snapper),
            Some("btrfs") => Some(SnapshotProvider::Btrfs),
            _ => None,
        };
        SnapshotManager::create_pre_change_snapshot(&description, prov).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[command]
pub async fn voice_start_capture(
    app: tauri::AppHandle,
    session: State<'_, Arc<AudioCaptureSession>>,
) -> Result<(), String> {
    if session.is_active() {
        return Ok(());
    }

    let mut rx = session.subscribe();
    let handle = app.clone();

    // Stream waveform ticks to the UI until the capture finishes. (The
    // broadcast sender stays alive in the session state, so without this
    // break every capture leaked one forwarder task forever.)
    tauri::async_runtime::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            use tauri::Emitter;
            let finished = matches!(evt, atp_voice::CaptureEvent::Finished);
            let _ = handle.emit("evt://voice/event", evt);
            if finished {
                break;
            }
        }
    });

    // Run simulated capture stream for 3.5s
    let capture_session = session.inner().clone();
    tauri::async_runtime::spawn(async move {
        let _ = capture_session.start_simulated_stream(3500).await;
    });

    Ok(())
}

#[command]
pub fn voice_stop_capture(session: State<'_, Arc<AudioCaptureSession>>) -> Result<String, String> {
    session.stop();
    let engine = WhisperEngine::new();

    if engine.check_model_status().is_downloaded {
        return Err(
            "A Whisper model is installed, but this build ships only the labelled preview \
             recognizer; build with whisper-rs enabled for real dictation."
                .to_string(),
        );
    }

    // Preview path: the text is canned by capture length, so it is a preview
    // utterance, not a transcription. The UI labels it as such.
    Ok(WhisperEngine::preview_utterance_for_duration(2.0).to_string())
}

#[command]
pub fn voice_get_status() -> WhisperModelStatus {
    let engine = WhisperEngine::new();
    engine.check_model_status()
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use atp_mcp::{JsonRpcRequest, McpDispatcher};
    use serde_json::json;
    use std::fs;

    #[tokio::test]
    async fn tauri_mcp_and_approved_agent_only_stage_the_reviewed_cache() {
        if !crate::isolated() {
            return;
        }
        let home = atp_safety::guard::home().unwrap();
        let cache = home.join(".cache/thumbnails");
        fs::create_dir_all(cache.join("worktree")).unwrap();
        fs::write(cache.join("worktree/.git"), "gitdir: elsewhere").unwrap();
        let draft = cache.join("worktree/.env");
        let valid = cache.join("preview");
        fs::write(&draft, b"secret").unwrap();
        fs::write(&valid, b"temp").unwrap();
        let ids = vec!["system-thumbnails".to_string()];
        let preview = ui_scan(Some(vec!["system".into()])).unwrap();
        assert_eq!(preview.total_file_count, 1);
        assert!(ui_clean(ids.clone(), None).is_err());
        assert!(
            ui_clean(vec!["stale-node-modules".into()], None)
                .unwrap_err()
                .contains("disabled")
        );
        let result = ui_clean(ids.clone(), Some(preview.preview_id.clone())).unwrap();
        assert_eq!(result.files_count, 1);
        assert!(!valid.exists());
        assert!(draft.exists());
        assert!(ui_clean(ids.clone(), Some(preview.preview_id)).is_err());
        cleaner_restore_quarantine(result.session_id).await.unwrap();
        let mcp = Arc::new(McpDispatcher::new());
        let call = |name: &str, args: serde_json::Value| {
            mcp.dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/call".into(),
                params: json!({"name":name,"arguments":args}),
            })
        };
        assert!(
            call(
                "tuneup.clean_junk",
                json!({"ruleIds":["stale-node-modules"]})
            )
            .await
            .error
            .is_some()
        );
        assert!(
            call("atp.system.clean_package_cache", json!({}))
                .await
                .error
                .is_some()
        );
        let scan = call("tuneup.scan_junk", json!({"categories":["system"]}))
            .await
            .result
            .unwrap();
        let cleaned = call(
            "tuneup.clean_junk",
            json!({"previewId":scan["previewId"],"ruleIds":ids}),
        )
        .await
        .result
        .unwrap();
        assert_eq!(cleaned["filesMoved"], 1);
        assert_eq!(cleaned["bytesStaged"], 4);
        assert_eq!(cleaned["bytesReclaimed"], 0);
        assert!(draft.exists());
        // Purge without the clean-issued signature token is refused.
        assert!(
            call("tuneup.purge_quarantine", json!({}))
                .await
                .error
                .is_some()
        );
        // With the token from `clean_junk`, an expired-only purge runs and
        // (nothing being expired yet) purges zero sessions.
        assert_eq!(
            call(
                "tuneup.purge_quarantine",
                json!({"signatureToken": cleaned["purgeToken"]})
            )
            .await
            .result
            .unwrap()["sessionsPurged"],
            0
        );
        assert_eq!(
            call(
                "tuneup.restore_quarantine",
                json!({"sessionId":cleaned["sessionId"]})
            )
            .await
            .result
            .unwrap()["filesRestored"],
            1
        );
        let agent = AgentEngine::new(mcp.clone());
        let plan = agent
            .plan_from_prompt("Clean my system caches")
            .await
            .unwrap();
        assert_eq!(plan.total_disk_delta_bytes, 0);
        fs::write(cache.join("late"), b"new").unwrap();
        let nonce = agent.issue_approval_nonce(&plan.plan_id, 1).await.unwrap();
        let response = agent.approve_step(&plan.plan_id, 1, &nonce).await.unwrap();
        assert_eq!(response["filesMoved"], 1);
        assert!(cache.join("late").exists());
        assert_eq!(fs::read(&draft).unwrap(), b"secret");
        let id = response["sessionId"].as_str().unwrap();
        assert_eq!(cleaner_purge_quarantine(id.into()).await.unwrap(), 4);
        assert_eq!(cleaner_purge_quarantine(id.into()).await.unwrap(), 0);
        let log = AuditStore::default_store()
            .unwrap()
            .list_recent(100)
            .unwrap();
        assert_eq!(
            log.iter()
                .filter(|r| r.action_type == "cleaner.purge_quarantine")
                .count(),
            1
        );
        assert!(log.iter().all(|r| !r.details_json.contains("secret")));
    }
}
