# App Src Tauri — Crate Notes

**The Tauri application shell: IPC commands, the agent engine, health signals and secrets.**

Source: `app/src-tauri/src/`

## Purpose
Glue that turns the crates into a desktop app while keeping the honesty rules at the boundary.

## Module map
- **`commands.rs`** — The `#[tauri::command]` surface for cleaner, packages, processes, diagnostics, snapshots, voice and health, each running its blocking work on `spawn_blocking`.
- **`signals.rs`** — `HealthSignals`: the cached inputs the health score reasons over, refreshed once per TTL and invalidated on mutation.
- **`agent.rs`** — `AgentEngine`: decomposition, backend-issued approval nonces and measured plan deltas.
- **`agent_eval.rs`** — The adversarial evaluation battery; not wired to the app, it exists as a test.
- **`secrets.rs`** — Secret Service storage for provider API keys.

## Invariants
- Inside Tauri a failed command rejects; mock data only exists for plain-browser preview and is guarded by `__TAURI_INTERNALS__`.
- The frontend never mints an approval nonce and never receives an API key back.
- Tier 3 package mutations snapshot the filesystem before they run.

## Verify
```bash
cargo test -p agentic-tuneup-pro
cargo clippy -p agentic-tuneup-pro --all-targets
```
