import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import * as ipc from "../lib/ipc";

// The IPC layer is the honesty boundary of the desktop app: a command that
// failed MUST reject inside the real Tauri runtime, and must never quietly
// hand back fabricated success data.

const INVOKE = "@tauri-apps/api/core";

type WindowLike = { [key: string]: unknown };

function setTauriRuntime(windowLike: WindowLike, enabled: boolean) {
  if (enabled) {
    windowLike.__TAURI_INTERNALS__ = { __tauri: {} };
  } else {
    delete windowLike.__TAURI_INTERNALS__;
  }
}

type MockedInvoke = ReturnType<typeof vi.fn<(...args: unknown[]) => Promise<never>>>;

let mockedInvoke: MockedInvoke;

beforeEach(() => {
  mockedInvoke = vi.fn<(...args: unknown[]) => Promise<never>>();
  vi.doMock(INVOKE, () => ({ invoke: (...args: unknown[]) => mockedInvoke(...args) }));
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.doUnmock(INVOKE);
  delete (globalThis as unknown as WindowLike).window;
});

/** Re-imports the IPC module with the mocked `invoke`, with a clean registry. */
async function freshIpc() {
  vi.resetModules();
  return import("../lib/ipc");
}

describe("safeInvoke error propagation", () => {
  it("propagates a real backend failure inside the Tauri runtime", async () => {
    const originalWindow = (globalThis as unknown as WindowLike).window;
    (globalThis as unknown as WindowLike).window = { __TAURI_INTERNALS__: {} };

    mockedInvoke.mockRejectedValue(new Error("cleaner.exe_no_rules_selected"));
    const { cleanerExecuteClean } = await freshIpc();

    await expect(cleanerExecuteClean(["chrome-cache"])).rejects.toThrow(
      "cleaner.exe_no_rules_selected"
    );

    (globalThis as unknown as WindowLike).window = originalWindow;
  });

  it("does not leak mock data in place of a failure inside the runtime", async () => {
    const originalWindow = (globalThis as unknown as WindowLike).window;
    (globalThis as unknown as WindowLike).window = { __TAURI_INTERNALS__: {} };

    mockedInvoke.mockRejectedValue(new Error("disk full"));
    const { cleanerExecuteClean } = await freshIpc();

    // The mock claims a successful session with bytes freed; it must never
    // reach the caller while running in the real app.
    await expect(cleanerExecuteClean(["system-tmp"])).rejects.toThrow("disk full");

    (globalThis as unknown as WindowLike).window = originalWindow;
  });
});

describe("preview-only fallbacks", () => {
  it("uses mock data only when Tauri internals are absent", async () => {
    const originalWindow = (globalThis as unknown as WindowLike).window;
    (globalThis as unknown as WindowLike).window = {};

    mockedInvoke.mockRejectedValue(new Error("no backend"));
    const { listQuarantineSessions } = await freshIpc();

    const sessions = await listQuarantineSessions();
    expect(Array.isArray(sessions)).toBe(true);

    (globalThis as unknown as WindowLike).window = originalWindow;
  });

  it("keeps window state consistent across the two modes", () => {
    const originalWindow = (globalThis as unknown as WindowLike).window;
    const windowLike: WindowLike = {};
    (globalThis as unknown as WindowLike).window = windowLike;

    setTauriRuntime(windowLike, true);
    expect("__TAURI_INTERNALS__" in windowLike).toBe(true);

    setTauriRuntime(windowLike, false);
    expect("__TAURI_INTERNALS__" in windowLike).toBe(false);

    (globalThis as unknown as WindowLike).window = originalWindow;
  });
});

// Verified against the top-level import so the check does not depend on the
// module registry state left behind by the mocking helpers above.
describe("exported IPC surface", () => {
  it("exposes the commands the app calls", () => {
    const mod = ipc as unknown as Record<string, unknown>;
    for (const name of [
      "cleanerScan",
      "cleanerExecuteClean",
      "getHealthScore",
      "pkgPrepareAction",
      "pkgExecutePlan",
      "pkgCancelPlan",
      "agentIssueApprovalNonce",
      "agentApproveStep",
      "agentHasApiKey",
      "agentClearApiKey",
    ]) {
      expect(typeof mod[name]).toBe("function");
    }
  });
});