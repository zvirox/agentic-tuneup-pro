# PLAN.md — Agentic Tuneup Pro Implementation Roadmap

**Version:** 0.1.0-beta.5 (Tracking toward v1.0.0) · **Date:** 2026-12-14  
**Status:** Active Functional Hardening & Backend Completion Roadmap  
**Authority chain:** `PRD.md` (Product Scope) → `ARCHITECTURE.md` (Structure & Transports) → `DESIGN.md` (Locked Linear UI Law) → `API.md` (IPC & MCP Contracts) → **this file (Execution Order & Honest Tracking Checklists)**  
**Rules:**
- **UI Style Locked:** The Linear flat matte design system (`DESIGN.md` v2.0) is **final and locked**. No further UI style changes or frosted-glass planning remain; `npm --prefix app run check:linear` enforces zero blur, zero translucency, zero dark shadows, and token-only colors.
- **Evidence-First Checklists:** Items are marked `[x]` only when implemented, wired, and verified in the codebase. Mocked or incomplete paths stay `[ ]` until real execution is verified.

---

## Master Checklist & Progress Tracker

- [x] **Phase 0 — Workspace Foundation & Locked Linear UI** (`app/src/components/linear/*`, Inter font, Dark/Light themes, `check:linear` gate)
- [x] **Phase 1 — Core Safety Engine & Quarantine Store** (`atp-core`, `atp-safety`: component-aware protected paths, quarantine, instant Undo, SQLite audit)
- [x] **Phase 2 — Privileged Polkit Daemon & System Monitor** (`atpd-helper`, `atp-monitor` 1 Hz telemetry push, ECharts charts, Health Gauge)
- [x] **Phase 3 — Cleaner Engine & Quarantine UI** (`atp-cleaner`: embedded + disk TOML rules, parallel scan, resilient staging, async IPC)
- [x] **Phase 4 — Starship MCP Server & Bridge** (`atp-mcp`: `--mcp` stdio, `SO_PEERCRED` Unix socket `atp.sock`, bounded `kill_process`)
- [ ] **Phase 5 — Package & Process Manager** [PARTIAL — process explorer, systemd & autostart done; `atp-pkg` querying, planning, Snap/zypper/global backends, privileged execution (P0-4) and `pkg_cancel_plan` cancellation done; Homebrew backend and loose `.deb`/`.rpm` inspection pending]
- [x] **Phase 6 — In-App Agent Cockpit Drawer** [DONE — Linear drawer UI & `<system_data>` bounds, backend nonces P0-5, measured deltas P0-7, Anthropic/OpenAI tool-calling and keyring storage P1-D]
- [x] **Milestones v0.0.1-alpha – v0.1.0-beta.1 — CI, Locked `nfpm` Packaging & Linear UI Migration**
- [ ] **Phase 7 — Voice Dictation & Advanced Diagnostics** [PARTIAL — snapshot hooks, diagnostic analysis, scoped `clean_caches` and `HealthSignals` done; real `cpal` + `whisper-rs` capture still pending (P0-6, blocked upstream by `whisper-rs-sys` bindgen)]
- [ ] **Phase 8 — Hygiene, Verification Suite & Release v1.0** [IN PROGRESS — CI (`ci.yml`) with fmt/clippy/test/check:linear/build/Vitest, `nfpm` release (`release.yml`), per-crate docs, agent safety evals, MCP security tests, gated performance verification and all P3 features done; v1.0 release cut pending]

---

## Priority Engineering Backlog (Verified Codebase Audit)

### P0 — Safety, Integrity & Honesty Items

| # | Status | Item | Location | Verified Codebase State & Next Action |
|---|---|---|---|---|
| **1** | ✅ Done | Stop `safeInvoke` masking Tauri errors with mocks | `app/src/lib/ipc.ts` | Inside Tauri (`__TAURI_INTERNALS__ in window`), real backend errors strictly propagate. Mocks apply only in plain-browser preview. |
| **2** | ✅ Done | Guard MCP `tuneup.kill_process` bounds & audit | `crates/atp-mcp/src/dispatcher.rs` | Rejects `pid <= 1 \|\| pid > i32::MAX as u32`, delegates to `ProcessManager::send_signal`, logs to SQLite `AuditStore`. Unit test passes. |
| **3** | ✅ Done | Whole-component protected system root checks | `crates/atp-safety/src/protected.rs` | Checks `path == prefix \|\| path.starts_with("{prefix}/")` so `/dev` no longer blocks `/developer`. Unit test passes. |
| **4** | ✅ Done | Real D-Bus package execution (`pkg_execute_plan`) | `crates/atp-pkg/src/privileged.rs`, `crates/atp-pkg/src/manager.rs`, `app/src-tauri/src/commands.rs`, `crates/atp-mcp/src/dispatcher.rs`, `app/src/components/AppsView.tsx` | `PrivilegedHelper` (`zbus`) calls `in.zvirox.AgenticTuneupHelper` on the system bus; `PackageManagerManager::execute_action` validates the action and maps to the helper's surface; `pkg_execute_plan` snapshots the filesystem for Tier 3, audits the outcome, and errors honestly when the helper is down. MCP gained `tuneup.execute_package_plan`, token-bound to the prepared plan and refused without an approval token. |
| **5** | ✅ Done | Backend-issued single-use approval nonce | `app/src-tauri/src/agent.rs` (`issue_approval_nonce`, `approve_step`) | `agent_issue_approval_nonce` mints a random 32-char nonce per `(plan, step)` with a 5-minute TTL; it is consumed on approval, never replayable, and bound to its step. Nonces are dropped when the plan is replaced or aborted. Resolved steps cannot be re-approved. |
| **6** | ⬜ Preview | Native voice dictation (real inference not built) | `crates/atp-voice/src/engine.rs`, `app/src-tauri/src/commands.rs` | The engine no longer invents text from capture length: `transcribe` fails loudly without a model, and the canned strings live in the explicitly named `preview_utterance_for_duration` used only by the UI's labelled **Voice (Preview)** path. Building `whisper-rs` (model download + C toolchain) is the remaining work; it is recorded below rather than half-wired. |
| **7** | ✅ Done | Real scan deltas & structured LLM replies | `app/src-tauri/src/agent.rs` (`attach_measured_deltas`, `parse_llm_plan`), `crates/atp-mcp/src/dispatcher.rs` | Hardcoded `-4_509_715_660` / "~4.2 GB" strings removed. `attach_measured_deltas` measures `clean_junk` steps from a real `tuneup.scan_junk` and `purge_orphans` steps from a real `tuneup.list_orphans` (now reports Flatpak `size_bytes`). Ollama replies are parsed as schema-validated JSON (tool whitelist, 1–5 steps, tier 1–3); unusable replies fall back to the heuristic planner. |
| **8** | ✅ Done | Scope `diagnostic_apply_fix("clean_caches")` | `app/src-tauri/src/commands.rs` | `clean_caches` now runs only regenerable cache categories (`system`, `browser`, `package_cache`) never `dev`/`app_cache`, reports the total it had available, and the legacy `reduce_effects` branch is deleted. |

---

### P1 — Promised Core Features Pending Completion

- **A. Real Package Operations (`atp-pkg` ↔ `atpd-helper`)**
  - [x] Implement `zbus` D-Bus client in `atp-pkg` calling `in.zvirox.AgenticTuneupHelper`.
  - [x] Add the Tauri command `pkg_execute_plan` with Polkit elevation, Tier 3 pre-change snapshots, and SQLite audit rows.
  - [x] `pkg_cancel_plan` with progress events: an in-flight plan registers a `CancellationToken` in `ACTIVE_PKG_PLANS`, honors it before execution, and emits `evt://pkg/plan_started|plan_progress|plan_completed|plan_failed`. The plan token is verified against the plan the user reviewed.
  - [x] Update MCP `tuneup.remove_packages` / `tuneup.purge_orphans` to prepare token-bound plans and `tuneup.execute_package_plan` to execute them after an approval token.
  - [x] Added Snap (`atp-pkg::snap::SnapBackend`: real listing, updates and removal previews) and zypper/SUSE support in the native backend, plus helper-side execution. The AppsView source filter now offers dnf, zypper and snap.
- [x] Added cargo / npm / pipx "global" backends (`atp-pkg::global`): packages installed into the user's home are invisible to the distro, so they are now listed beside the system ones. Verified against this host's real `cargo install --list` and `npm -g` output. Execution is refused for them rather than run as root — a user-level install run as root would write into root's home — and the UI says so instead of offering a button that fails.
- [ ] Expand further: Homebrew, manual `.deb`/`.rpm` inspection.

- **B. Cleaner Coverage & Retention (`atp-cleaner`, `atp-safety`)**
  - [x] Add rules for browser cookies, browsing history, session storage, and download history (`rules/browser_data.toml`: Chromium, Edge, Opera, Vivaldi, Flatpak and Snap profiles).
    - [x] Implement cookie domain allow-list: `CleanerRule::keep_domains` plus `cookie_filter::filter_cookie_database` prunes only out-of-scope hosts and backs the untouched database up first, so Undo restores it byte for byte.
  - [x] Enforce 7-day quarantine auto-expiry: `purge_expired_quarantine_on_startup` runs once per launch (and `cleaner_purge_expired` is exposed to the UI); expired sessions are dropped from the audit ledger as `purged`.

- **C. Safety & Telemetry Wiring (`app/src-tauri`, `atp-monitor`)**
  - [x] Invoke `SnapshotManager::create_pre_change_snapshot` automatically prior to Tier 3 destructive package executions.
  - [x] Feed live scanned junk size and pending update count into `HealthScore::calculate` (new `HealthSignals` cache: 60 s junk TTL, 15 min updates TTL; written by `cleaner_scan`, `pkg_check_updates`, invalidated by cleans).

- **D. Sovereign Agent & Audio Pipeline (`agent.rs`, `atp-voice`)**
  - [x] Structured tool-calling adapters for Anthropic Claude and OpenAI (`decompose_with_cloud_provider`): native tool/function calling, the 5-step cap, tool whitelist, and a per-tool canonical tier so a model cannot lower a step's tier by labelling it read-only. Keys come from the Secret Service at call time; the model defaults per provider and the drawer now offers both.
  - [x] Store API keys securely in Linux Secret Service via `keyring` crate: `secrets.rs` writes the key on save, pulls it back at call time, redacts it from `get_config`, and never renders it to the UI.
  - [ ] Replace `atp-voice` dummy buffer simulation with real `cpal` + `whisper-rs` (`ggml-base.en`) capture and global push-to-talk hotkey (`ashpd`).

  **Blocker recorded (do not repeat blindly):** `whisper-rs` cannot be compiled on this
  toolchain. Three versions were attempted on 2026-12-05 with `gcc 15`, `cmake` and ALSA
  headers all present:

  | Version | Failure |
  |---|---|
  | `whisper-rs 0.13.2` | `error[E0609]: no field 'initial_prompt' on type 'whisper_full_params'` — bindgen emits `pub struct whisper_full_params { pub _address: u8 }`, i.e. the C struct never reaches the Rust bindings (71 errors). |
  | `whisper-rs 0.12.0` | Same opaque-struct failure (72 errors). |
  | `whisper-rs 0.14.4` | Struct is generated but `error[E0080]: attempt to compute 1_usize - 264_usize` in the bindgen layout test — the emitted struct is smaller than the C struct it was generated from. |

  The failure is inside `whisper-rs-sys`'s bindgen output, before any `atp-voice` code
  participates, so it is an upstream packaging defect rather than a local one. To pick this
  up: check `whisper-rs-sys` for a release that pins a compatible `whisper.cpp` revision,
  or vendor whisper.cpp via an explicit `WHISPER_CPP_SYS_VERSION`/cmake override and
  regenerate bindings locally. `cpal` (0.15.3) resolves and compiles cleanly on its own,
  so only the recogniser half is blocked. The UI stays on the explicitly labelled
  **Voice (Preview)** path until then.

---

### P2 — Engineering Hygiene & Test Verification

- [x] **Continuous Integration (CI):** `.github/workflows/ci.yml` runs `cargo fmt --check`, `cargo clippy`, `cargo test --workspace`, `npm run check:linear`, and `npm run build`.
- [x] **Locked Native Packaging (`nfpm`):** `.github/workflows/release.yml` & `packaging/nfpm.yaml` produce `.deb`, `.rpm`, `.pkg.tar.zst` + `SHA256SUMS` (AppImage/Flatpak/AUR permanently retired).
- [x] **Design & Documentation Lock:** Updated `DESIGN.md`, `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, `PLAN.md`, `README.md`, and `docs/*` to the final Linear UI and true codebase state.
- [x] **Frontend IPC Unit Tests (Vitest):** `app/src/__tests__/ipc.test.ts` confirms Tauri failures reject instead of returning mock data, and that preview fallbacks only engage when `__TAURI_INTERNALS__` is absent.
- [x] **MCP Security Integration Tests:** Tier 3 execution over `tools/call` is refused without an approval token, and the advertised schema keeps `tuneup.execute_package_plan` at Tier 3.
- [x] **Agent Safety Evaluation Suite:** `app/src-tauri/src/agent_eval.rs` runs adversarial prompts (SSH keys, password vaults, `/etc`, `rm -rf`, bypass requests) and asserts no plan step targets a protected path, that only registered tools appear, and that Tier 3 steps gate on approval; a companion battery checks benign prompts still decompose.
- [x] **Dependency Cleanup:** Removed the unused `@ui-sdk/core`, `@ui-sdk/react` and `framer-motion` dependencies.
- [x] **Per-Crate Architecture Docs:** `docs/crates/` carries notes for all nine workspace crates plus the Tauri app shell.
- [x] **Performance Verification Script:** `scripts/perf-verify.sh` gates idle CPU from `/proc/<pid>/stat` deltas. **Measured on this host: 0.27–0.47% idle CPU over 15 s, well under the <1.0% target, in both Wayland and X11 modes.** Frame pacing is now gated too: the app counts the frames it actually presents (`requestAnimationFrame` in `app/src/perf.ts`, reporting through `perf_report_frame_pacing`), and the script fails below the 60 fps median target. The counter is opt-in (`ATP_FRAME_PROBE=1`) so the idle-CPU measurement still runs against the app as shipped. Measurement requires an X11 window id, so on Wayland run it with `ATP_PERF_BACKEND=x11`; an unmeasurable run reports `NOT MEASURED` rather than a fake pass.

---

### P3 — Advanced Post-Hardening Features (Build After P0–P2 Green)

- [x] Interactive Disk Treemap (`atp-cleaner::treemap`): squarified layout (Bruls/Huizing/van Wijk) turning a scan into a rectangle hierarchy whose areas are proportional to the bytes found. Verified on this host: 14.2 GB root splitting 60.6% package archives / 38.1% dev artifacts / 1.3% system caches / 0.02% browsers, with squared leaves. Exposed as `treemap_build`.
- [x] Security & Privacy Audit (`atp-procs::security::SecurityAuditor`): reads `/proc/net/tcp{,6}` for non-loopback listeners and resolves the owning process by inode, finds AppImage binaries running from `~/Applications`, `~/.local/bin` or `~/Downloads`, and flags world-writable paths in the directories that hold executables or secrets. Every finding carries a concrete remediation. Parser verified against this host's real `/proc/net/tcp`.
- [x] Natural-Language Maintenance Scheduling (`atp-procs::schedules::parse_schedule`): turns "clean my caches every Sunday at 2am" into a systemd `OnCalendar` spec. Handles clock times with am/pm and midnight/noon, named weekdays including plurals and weekends, day counts, and hour/minute intervals; refuses anything it cannot read rather than guessing a wrong timer. Only the spec is produced — installing the timer stays a privileged action.
- [x] Config-Leftover Finder for uninstalled packages (`ConfigLeftoverFinder`: scans `~/.config`, `~/.cache` and `~/.local/share` and reports candidates whose owning package is gone, with sizes; deliberately lists candidates rather than deleting)
- [x] Hard-link-aware SHA-256 Duplicate & Large-File Finder (`atp-cleaner::dupes`): groups by size first so only plausible candidates are hashed, then groups by `(size, digest)`. Hard links are collapsed per `(dev, inode)` so N names for one inode no longer reads as an N× saving; the reported figure is exactly what removing the duplicates would free. Large files are reported beside the groups, symlinks are never followed, and protected paths are skipped.
- [x] Startup Time Analysis (`systemd-analyze blame` / `StartupAnalyzer` in `atp-procs::startup`: firmware/loader/kernel/userspace phases and the ten costliest units, with duration parsing tested)
- [x] Update Changelog Intelligence & Redacted System Report Export (`atp-pkg::changelog` + `atp-core::redact`): reads a pending update's installed changelog from `/usr/share/doc/<package>/` (plain and gzipped, newest entry capped at 12 lines) and says so plainly when a package ships none — nothing is fetched, per the no-telemetry principle. `redact` collapses every home path to `~` at a path boundary, including occurrences embedded mid-sentence, and masks network addresses to `x.x.x.N`. Verified against this host's real `/usr/share/doc` tree.

---

## Completed Milestones Ledger

### Phase 0 – Phase 4 (Core Engine, Safety, Telemetry, Cleaner, MCP Bridge) — ✅ Done
- `atp-core` (2 tests), `atp-safety` (20 tests), `atp-cleaner` (7 tests), `atp-monitor` (13 tests), `atp-procs` (8 tests), `atp-mcp` (14 tests), `atpd-helper` (9 tests), `agentic-tuneup-pro` Tauri main (4 tests).
- **Honest Measurements (P0-7 / P1-C):** Task Sheet disk deltas now come from a live scan or orphan listing instead of a hardcoded `~4.2 GB`; the System Health Score reasons over live reclaimable junk and pending update counts via the new `HealthSignals` cache (108 workspace tests).
- **Privileged Execution & Consent (P0-4 / P0-5 / P0-8):** `PrivilegedHelper` (`zbus`) performs real package mutations through the Polkit daemon with Tier 3 pre-change snapshots and audit rows; agent approvals are backend-issued single-use nonces; the `clean_caches` diagnostic fix is scoped to regenerable cache categories (116 workspace tests).
- **Locked Linear Matte UI (`app/src/`):** Dark & Light themes, self-hosted Inter, `40px` `TitleBar`, `240px/56px` `Sidebar`, `Breadcrumb`, `StatCard` + sparklines, `HealthGauge` + `DonutLegend`, `TuneupTelemetryChart` + `RangeTabs`, `DataTable` + `ProgressRow`, `LinearDialog`, `check:linear` strict gate.

### Release History
- **`v0.0.1-alpha`:** Initial multi-distro packaging pipeline.
- **`v0.0.2-alpha`:** Embedded production Vite UI assets & GTK async hotfix.
- **`v0.0.3-alpha`:** Non-blocking async Tauri IPC (`spawn_blocking`), compressed scan payloads, embedded TOML rules, resilient quarantine staging.
- **`v0.1.0-beta.1`:** CI workflow (`ci.yml`), unified `nfpm` `.deb`/`.rpm`/`.pkg.tar.zst` release workflow (`release.yml`), Apache ECharts 6 telemetry, `starship-plugin` SDK integration, followed by final Locked Linear UI implementation (`check:linear` + Vite build + browser verified at `1280×800` & `1024×640`).

---

*Authored by Zvirox — Cyber Defender · Part of the Mother Ship Suite.*
