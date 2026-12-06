# Performance Audit — 2026-12-06 05:07 UTC

Host session: x11 (XWayland) · binary: target/release/agentic-tuneup-pro

## Idle CPU (gated)

| Requirement | Threshold | Measured | Result |
|---|---|---|---|
| Idle CPU over 15s | < 1.0% | 0.00% (mean of 15 samples) | PASS |

Measured with the app as shipped: the frame probe is off, because an rAF
loop wakes the compositor every frame and an always-on frame counter would
itself breach the limit it verifies. Method: `/proc/<pid>/stat` utime+stime
deltas of the app and its children, once per second, 100 jiffies per
second. This is a direct measurement of CPU consumed, so it gates.

## Frame pacing under resize (gated when measured)

| Requirement | Threshold | Measured | Result |
|---|---|---|---|
| Frame rate under continuous resize | >= 60 fps | 58.94 fps median | FAIL |

Method: from the app's own rAF frame counter, 1796533669s-1796533675s. Measured in measurement mode (`ATP_FRAME_PROBE=1`), so
the app counts the frames it actually presents — `requestAnimationFrame`
fires on the compositor's frame callbacks. This replaced an external proxy
that counted window ConfigureNotify events, which measured the
compositor's resize batching: sending resizes faster made that number go
DOWN, so it was never a render rate.

