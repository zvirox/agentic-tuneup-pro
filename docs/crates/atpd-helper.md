# Atpd Helper — Crate Notes

**The minimal root daemon: the only place privileged actions run.**

Source: `crates/atpd-helper/src/`

## Purpose
A tiny D-Bus service owning package management, journal vacuuming, process signals and systemd control, gated by Polkit.

## Module map
- **`validator.rs`** — Strict whitelists: package names, backends, actions, signals, units and keep-days. Nothing shell-shaped is accepted.
- **`service.rs`** — The `in.zvirox.AgenticTuneupHelper` interface, which re-validates every argument before exec.

## Invariants
- No `sh -c` and no string interpolation: every operation is a direct binary call with an argument vector.
- PID 1 and negative PIDs are refused; only SIGTERM and SIGKILL are accepted.

## Verify
```bash
cargo test -p atpd-helper
cargo clippy -p atpd-helper --all-targets
```
