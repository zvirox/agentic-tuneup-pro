# Atp Mcp — Crate Notes

**The Starship Control surface: JSON-RPC over stdio and a `SO_PEERCRED` Unix socket.**

Source: `crates/atp-mcp/src/`

## Purpose
Exposes ATP as an MCP sub-application and as a headless `--mcp` binary, with the same safety boundaries the GUI enforces.

## Module map
- **`dispatcher.rs`** — `McpDispatcher`: routes `tools/call` to the twelve registered tools and returns the standard error envelope.
- **`protocol.rs`** — JSON-RPC types and `default_mcp_tools`, the advertised schema list.
- **`security.rs`** — `verify_peer_cred`: rejects a Unix socket caller whose UID is not the host user's.
- **`server.rs`** — `UnixSocketServer` and manifest registration, bound to the enforcement point for peer credentials.
- **`stdio.rs`** — The headless stdio loop used by `--mcp`.

## Invariants
- Tier 1 tools are read-only; Tier 2 is reversible; Tier 3 refuses to execute without a token-bound approval.
- A prepared plan carries a token bound to its action, backend and target, so a token minted for one plan cannot be replayed for another.
- The socket listener drops a peer whose UID does not match before any JSON-RPC request is read.

## Verify
```bash
cargo test -p atp-mcp
cargo clippy -p atp-mcp --all-targets
```
