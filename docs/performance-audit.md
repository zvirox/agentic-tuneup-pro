# Performance Audit — 2026-12-05 15:54 UTC

Host session: x11 (XWayland) · binary: target/release/agentic-tuneup-pro

## Gate: idle CPU

| Requirement | Threshold | Measured | Result |
|---|---|---|---|
| Idle CPU over 12s | < 1.0% | 0.33% (mean of 12 samples) | PASS |

Sampling method: `/proc/<pid>/stat` utime+stime deltas of the app and its
children, once per second, 100 jiffies per second. This is a direct
measurement of the CPU the app consumes, so it gates.

## Reported, not gated: presentation throughput under resize

| Proxy | Value |
|---|---|
| Distinct geometries presented while resizing | 39.80 fps (proxy, not a render rate) |

Method: measured 199 distinct geometries over 5000 ms (2053 samples); a proxy for presentation rate, since a compositor exposes no frame counter.

This number is **not** the PRD's 60 fps target. A compositor exposes no
frame counter, and the count of distinct ConfigureNotify events reflects
how the compositor batches resize notifications, not how fast the webview
renders. Flooding the window with resizes lowers it; pausing raises it.
To gate the requirement properly the app has to count its own presented
frames and expose that counter, which is tracked separately.

