# Atp Monitor — Crate Notes

**Telemetry sampling, the health score and the diagnostics engine.**

Source: `crates/atp-monitor/src/`

## Purpose
Turns `/proc`, `/sys` and `sysinfo` into the numbers the dashboard renders and the score the user trusts.

## Module map
- **`sampler.rs`** — Snapshot types for CPU, memory, disk and network.
- **`monitor.rs`** — `TelemetryMonitor`: the 1 Hz sampling loop with a bounded ring buffer and a broadcast channel the webview subscribes to.
- **`health.rs`** — `HealthScore::calculate`: the deterministic scoring algorithm and its itemised deductions.
- **`ring_buffer.rs`** — Fixed-capacity history for sparklines.
- **`diagnostics.rs`** — `DiagnosticEngine`: correlates CPU load, memory pressure, I/O wait, thermals and process hogs into a plain-language report with remediation actions.

## Invariants
- The score is a pure function of its inputs, so the same measurements always produce the same score and the same deductions.
- The ring buffer is fixed-capacity: telemetry can never grow the app's memory over a long session.
- Deductions carry the reason and a target page, so the user can act on them rather than guess.

## Verify
```bash
cargo test -p atp-monitor
cargo clippy -p atp-monitor --all-targets
```
