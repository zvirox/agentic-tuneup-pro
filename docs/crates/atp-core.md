# Atp Core — Crate Notes

**Shared vocabulary for the whole workspace: plans, steps, risk tiers and errors.**

Source: `crates/atp-core/src/`

## Purpose
Defines the domain types every other crate speaks. Nothing here touches the filesystem or the network; it is pure data plus the invariants that keep that data honest.

## Module map
- **`action.rs`** — `Plan`, `Step`, `RiskTier`, `StepStatus`. A plan is what the agent proposes; a step is one tool call inside it. `RiskTier` carries the ordering that decides whether a step needs human consent.
- **`error.rs`** — `CoreError` and `ErrorKind`: the single error envelope the whole app serialises, with `code`, `retryable`, a human `user_message` and optional structured `details`.
- **`result.rs`** — `ExecutionResult` and `AuditEntry`, the outcome shapes commands return and the audit log stores.

## Invariants
- `RiskTier` is ordered (1 < 2 < 3) so callers can gate on `requires_human_approval()` without re-deriving the rule.
- A step created at Tier 3 starts in `StepStatus::WaitingApproval`; nothing can approve it into execution implicitly.
- Errors always carry a machine-readable `code` and a message written for the person reading it.

## Verify
```bash
cargo test -p atp-core
cargo clippy -p atp-core --all-targets
```
