# Atp Procs — Crate Notes

**Process explorer grouped by application, plus systemd and autostart control.**

Source: `crates/atp-procs/src/`

## Purpose
Answers 'what is eating my machine' and lets the user act on it, grouped by app rather than raw PID.

## Module map
- **`process.rs`** — `ProcessEntry` and `ProcessManager`: flat and grouped listings with per-tree CPU and memory totals.
- **`systemd.rs`** — `ServiceEntry` and `SystemdManager`: list, start, stop, restart, enable and disable over the systemd buses.
- **`autostart.rs`** — `AutostartEntry` and `AutostartManager`: desktop entries in `~/.config/autostart`.

## Invariants
- Processes flagged critical cannot be killed from the UI; the guard is in the manager, not only in the button.
- Tree kills traverse the process tree so a parent's workers never survive as orphans.

## Verify
```bash
cargo test -p atp-procs
cargo clippy -p atp-procs --all-targets
```
