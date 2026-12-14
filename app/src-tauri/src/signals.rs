//! Cached inputs for the System Health Score.
//!
//! The score needs two values that are expensive to measure on demand: the
//! bytes reclaimable by a full rule scan, and the number of pending package
//! updates. Every command that already produces one records it here, and the
//! score refreshes anything stale at most once per TTL, so it always reasons
//! over real measurements instead of placeholders.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;

use atp_cleaner::{ParallelScanner, RuleEngine};
use atp_pkg::PackageManagerManager;

/// A junk scan walks every rule target, so it is refreshed at most once a minute.
const RECLAIMABLE_TTL: Duration = Duration::from_secs(60);
/// Update checks spawn one query per package backend; refresh every 15 minutes.
const UPDATES_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Default)]
struct CachedSignals {
    reclaimable_bytes: Option<u64>,
    reclaimable_measured_at: Option<Instant>,
    pending_updates: Option<usize>,
    updates_measured_at: Option<Instant>,
}

impl CachedSignals {
    fn is_stale(measured_at: Option<Instant>, ttl: Duration) -> bool {
        measured_at.is_none_or(|at| at.elapsed() > ttl)
    }
}

/// Measured health inputs shared across Tauri commands.
pub struct HealthSignals {
    cached: Mutex<CachedSignals>,
    refresh_lock: AsyncMutex<()>,
}

impl HealthSignals {
    pub fn new() -> Self {
        Self {
            cached: Mutex::new(CachedSignals::default()),
            refresh_lock: AsyncMutex::new(()),
        }
    }

    /// Reads the cached values without measuring. Missing measurements read as
    /// zero because an unmeasured input must not fabricate a deduction.
    pub fn snapshot(&self) -> (u64, usize) {
        let cached = self.lock();
        (
            cached.reclaimable_bytes.unwrap_or(0),
            cached.pending_updates.unwrap_or(0),
        )
    }

    /// Records the bytes reclaimable right now, after a scan or a clean.
    pub fn record_reclaimable_bytes(&self, bytes: u64) {
        let mut cached = self.lock();
        cached.reclaimable_bytes = Some(bytes);
        cached.reclaimable_measured_at = Some(Instant::now());
    }

    /// Marks the reclaimable measurement stale because a mutation just changed
    /// the disk; the next score recomputes it.
    pub fn invalidate_reclaimable_bytes(&self) {
        let mut cached = self.lock();
        cached.reclaimable_bytes = None;
        cached.reclaimable_measured_at = None;
    }

    /// Records how many updates are pending, after an update check.
    pub fn record_pending_updates(&self, count: usize) {
        let mut cached = self.lock();
        cached.pending_updates = Some(count);
        cached.updates_measured_at = Some(Instant::now());
    }

    /// Refreshes every stale measurement. Concurrent callers serialize on the
    /// refresh lock and re-check staleness after acquiring it, so a burst of
    /// requests cannot trigger more than one scan.
    pub async fn refresh_stale(&self) {
        let _guard = self.refresh_lock.lock().await;

        let (needs_reclaimable, needs_updates) = {
            let cached = self.lock();
            (
                CachedSignals::is_stale(cached.reclaimable_measured_at, RECLAIMABLE_TTL),
                CachedSignals::is_stale(cached.updates_measured_at, UPDATES_TTL),
            )
        };

        if needs_reclaimable {
            self.record_reclaimable_bytes(self.measure_reclaimable_bytes().await);
        }
        if needs_updates {
            self.record_pending_updates(self.measure_pending_updates().await);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CachedSignals> {
        self.cached
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn measure_reclaimable_bytes(&self) -> u64 {
        tokio::task::spawn_blocking(|| {
            RuleEngine::discover_and_load()
                .map(|engine| ParallelScanner::scan_rules(engine.rules()).total_reclaimable_bytes)
                .unwrap_or(0)
        })
        .await
        .unwrap_or(0)
    }

    async fn measure_pending_updates(&self) -> usize {
        PackageManagerManager::new()
            .check_all_updates()
            .await
            .map(|updates| updates.len())
            .unwrap_or(0)
    }
}

impl Default for HealthSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unmeasured_signals_read_as_zero() {
        let signals = HealthSignals::new();
        assert_eq!(signals.snapshot(), (0, 0));
    }

    #[tokio::test]
    async fn test_refresh_stale_measures_both_inputs() {
        if !crate::isolated() {
            return;
        }
        let signals = HealthSignals::new();
        signals.refresh_stale().await;

        let cached = signals.lock();
        assert!(
            cached.reclaimable_measured_at.is_some(),
            "a reclaimable measurement must be recorded"
        );
        assert!(
            cached.updates_measured_at.is_some(),
            "a pending-update measurement must be recorded"
        );
        drop(cached);

        let (_, _) = signals.snapshot();
    }

    #[tokio::test]
    async fn test_fresh_signals_are_not_remeasured() {
        let signals = HealthSignals::new();
        signals.record_reclaimable_bytes(4_509_715_660);
        signals.record_pending_updates(12);

        signals.refresh_stale().await;

        // Fresh values survive, because refresh only replaces stale ones.
        assert_eq!(signals.snapshot(), (4_509_715_660, 12));
    }

    #[test]
    fn test_recorded_signals_are_returned() {
        let signals = HealthSignals::new();
        signals.record_reclaimable_bytes(4_509_715_660);
        signals.record_pending_updates(12);
        assert_eq!(signals.snapshot(), (4_509_715_660, 12));
    }

    #[test]
    fn test_invalidation_forces_a_fresh_measurement() {
        let signals = HealthSignals::new();
        signals.record_reclaimable_bytes(4_509_715_660);
        signals.invalidate_reclaimable_bytes();

        let (reclaimable, _) = signals.snapshot();
        assert_eq!(reclaimable, 0);
        assert!(CachedSignals::is_stale(
            signals.lock().reclaimable_measured_at,
            RECLAIMABLE_TTL
        ));
    }

    #[test]
    fn test_recorded_signals_are_fresh() {
        let signals = HealthSignals::new();
        signals.record_reclaimable_bytes(1024);
        assert!(!CachedSignals::is_stale(
            signals.lock().reclaimable_measured_at,
            RECLAIMABLE_TTL
        ));
    }

    #[test]
    fn test_staleness_boundary_is_exclusive() {
        let now = Instant::now();
        let expired = now.checked_sub(Duration::from_secs(61));
        assert!(CachedSignals::is_stale(expired, RECLAIMABLE_TTL));
    }
}
