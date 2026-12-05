# Atp Pkg — Crate Notes

**One package model over Flatpak, native managers and AppImage, plus the privileged execution bridge.**

Source: `crates/atp-pkg/src/`

## Purpose
Presents installed packages, updates and orphans from every backend, and is the only crate that can ask the helper daemon to mutate them.

## Module map
- **`backend.rs`** — `PackageBackend` trait plus `PackageInfo`, `PackageUpdate` and `PackagePlan`: the shape every backend returns and the preview the user approves.
- **`manager.rs`** — `PackageManagerManager`: runs backends in parallel for list/update/orphan queries, `prepare_action` builds the plan, `execute_action` maps a plan onto the helper's action surface after re-validating it.
- **`detector.rs`** — Host detection from `/etc/os-release` to pick the native backend.
- **`flatpak.rs`** — Flatpak backend: installed apps, updates, unused runtimes and their sizes.
- **`appimage.rs`** — AppImage discovery in `~/Applications` and `~/.local/bin` with desktop-entry handling.
- **`privileged.rs`** — `PrivilegedHelper`: the zbus client for `in.zvirox.AgenticTuneupHelper`. Distinguishes a cancelled Polkit prompt from a genuine failure.

## Invariants
- The unprivileged app never spawns a package manager itself; mutating actions go through the helper, Polkit authorises them, and the helper re-validates every argument.
- `execute_action` re-validates the action before the Polkit prompt, so a fabricated plan never reaches the user as a dialog.
- No shell string execution anywhere: every backend builds an argument vector.

## Verify
```bash
cargo test -p atp-pkg
cargo clippy -p atp-pkg --all-targets
```
