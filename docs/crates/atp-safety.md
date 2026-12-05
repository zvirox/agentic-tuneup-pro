# Atp Safety — Crate Notes

**The untrusted-to-trusted boundary: protected paths, quarantine, audit log and snapshots.**

Source: `crates/atp-safety/src/`

## Purpose
Everything that moves a user file lives here, and every operation goes through `ProtectedValidator` before the filesystem is touched.

## Module map
- **`protected.rs`** — `ProtectedValidator`: hard-coded blocklist for browser credential stores, SSH/GPG keys, keyrings and whole OS roots. Refuses directory traversal and symlink tricks.
- **`quarantine.rs`** — `QuarantineStore`: stages files into a versioned session with SHA-256 digests, modes and a manifest, plus `restore_session`, `purge_session`, `purge_expired_sessions`, `back_up_file` (copy, keep original) and `write_manifest`.
- **`audit.rs`** — `AuditStore`: SQLite ledger in WAL mode recording every user and agent action with the tier and outcome.
- **`snapshot.rs`** — `SnapshotManager` and detection for Timeshift / Snapper / btrfs, used before Tier 3 package mutations.

## Invariants
- No file is deleted on the first pass; it is moved into quarantine and only purged when the retention window elapses.
- The audit ledger is append-only; restoring a session records a new row rather than editing history.
- `ProtectedValidator` cannot be relaxed by rule text or an agent prompt — it is a compiler-checked boundary, not a config option.

## Verify
```bash
cargo test -p atp-safety
cargo clippy -p atp-safety --all-targets
```
