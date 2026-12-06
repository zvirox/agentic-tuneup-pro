// Frame pacing instrumentation.
//
// `requestAnimationFrame` in the WKWebView fires on the compositor's frame
// callbacks, so counting rAF callbacks over a window counts actually-presented
// frames — which is what "60 fps" means. An external probe cannot see this: it
// only sees window ConfigureNotify events, which is why `scripts/perf-verify.sh`
// measured the compositor's resize batching instead.
//
// Samples are kept in a ring and pushed to Rust once a second; Rust persists
// them so an external tool can reconstruct the rate over any window.

import { invoke } from "@tauri-apps/api/core";

/**
 * True when the app was launched in measurement mode (`ATP_FRAME_PROBE=1`).
 *
 * The probe defaults to off on purpose: an rAF loop wakes the compositor once
 * per frame, so an always-on frame counter would itself violate the <1.0% idle
 * CPU requirement it exists to verify. Measurement turns it on; the shipped app
 * never runs it.
 */
async function probeEnabled(): Promise<boolean> {
  try {
    return await invoke<boolean>("frame_probe_enabled");
  } catch {
    return false;
  }
}

/** One second of observed frame pacing. */
export interface PerfSample {
  /** Unix seconds, so an external reader can window the samples. */
  t: number;
  /** Frames presented during that second. */
  fps: number;
}

const RING_CAPACITY = 30;
const REPORT_INTERVAL_MS = 1000;

let samples: PerfSample[] = [];
let running = false;

/** Reports the current ring to Rust, which persists it for external readers. */
async function report(): Promise<void> {
  if (samples.length === 0) return;
  try {
    await invoke("perf_report_frame_pacing", { samples: [...samples] });
  } catch {
    // A telemetry write must never break the frame loop it measures.
  }
}

/**
 * Starts counting presented frames. Safe to call more than once: the loop is
 * only started once, and it stops when the page goes hidden so background
 * tabs are not counted.
 */
export async function startFramePacingProbe(): Promise<void> {
  if (running || typeof window === "undefined") return;
  if (!(await probeEnabled())) return;
  running = true;

  let frames = 0;
  let windowStart = Date.now();

  const tick = () => {
    frames += 1;
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);

  window.setInterval(() => {
    const now = Date.now();
    const elapsedSec = Math.max((now - windowStart) / 1000, 0.001);
    // A hidden window presents no frames; recording it would report a false 0.
    if (document.visibilityState !== "visible") {
      frames = 0;
      windowStart = now;
      return;
    }
    samples.push({ t: Math.floor(now / 1000), fps: frames / elapsedSec });
    if (samples.length > RING_CAPACITY) {
      samples = samples.slice(-RING_CAPACITY);
    }
    frames = 0;
    windowStart = now;
    void report();
  }, REPORT_INTERVAL_MS);

  // Stop counting while hidden so a background window cannot fabricate a dip.
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      frames = 0;
      windowStart = Date.now();
    }
  });
}

/** The samples so far, for tests and in-app display. */
export function framePacingSamples(): readonly PerfSample[] {
  return samples;
}