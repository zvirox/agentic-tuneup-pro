import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowUpCircle,
  CheckCircle2,
  Filter,
  Package,
  RotateCw,
  Search,
  ShieldAlert,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  pkgAuditOrphans,
  pkgCheckUpdates,
  pkgExecutePlan,
  pkgListInstalled,
  pkgPrepareAction,
} from "../lib/ipc";
import { PackageInfo, PackagePlan, PackageUpdate } from "../types";
import { LinearButton, LinearCard, LinearDialog } from "./linear";

/** Managers whose installs belong to the user and cannot be run as root. */
const USER_LEVEL_BACKENDS: readonly string[] = ["cargo", "npm", "pipx"];

function formatBytes(bytes?: number | null): string {
  if (!bytes || bytes === 0) return "—";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`;
}

export function AppsView({
  onTriggerToast,
}: {
  onTriggerToast: (msg: string) => void;
}) {
  const [tab, setTab] = useState<"installed" | "updates" | "orphans">("installed");
  const [backendFilter, setBackendFilter] = useState<string>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [loading, setLoading] = useState(false);

  const [packages, setPackages] = useState<PackageInfo[]>([]);
  const [updates, setUpdates] = useState<PackageUpdate[]>([]);
  const [orphans, setOrphans] = useState<PackageInfo[]>([]);

  const [activePlan, setActivePlan] = useState<PackagePlan | null>(null);
  /** Prepared orphan-purge plans, one per backend that has orphans. */
  const [purgePlans, setPurgePlans] = useState<{ backend: string; plan: PackagePlan }[]>([]);
  const [updatingAll, setUpdatingAll] = useState(false);
  const [activeTarget, setActiveTarget] = useState<{
    action: string;
    backend: string;
    packageId: string;
  } | null>(null);
  const [executingPlan, setExecutingPlan] = useState(false);
  const [planProgress, setPlanProgress] = useState<string | null>(null);
  /** cargo/npm/pipx install into the user's home, so ATP never executes them. */
  const isUserLevelBackend =
    activeTarget !== null && USER_LEVEL_BACKENDS.includes(activeTarget.backend);

  const loadData = async () => {
    setLoading(true);
    try {
      const [installedList, updatesList, orphansList] = await Promise.all([
        pkgListInstalled(),
        pkgCheckUpdates(),
        pkgAuditOrphans(),
      ]);
      setPackages(installedList);
      setUpdates(updatesList);
      setOrphans(orphansList);
    } catch (err) {
      console.error("Failed loading package data", err);
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Failed to load package data: ${msg}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    loadData();
  }, []);

  const handleUninstallClick = async (pkg: PackageInfo) => {
    try {
      const plan = await pkgPrepareAction("remove", pkg.backend, pkg.id);
      setActivePlan(plan);
      setActiveTarget({ action: "remove", backend: pkg.backend, packageId: pkg.id });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Failed preparing package removal: ${msg}`);
    }
  };

  const handlePurgeOrphansClick = async () => {
    try {
      // Prepare a real purge plan for every backend that actually has
      // orphans (the old code prepared flatpak but executed a mismatched
      // `autoremove` with an empty package).
      const backends = [...new Set(orphans.map((o) => o.backend))];
      const targets = backends.length > 0 ? backends : ["flatpak"];
      const prepared: { backend: string; plan: PackagePlan }[] = [];
      for (const backend of targets) {
        try {
          const plan = await pkgPrepareAction("purge_orphans", backend, "all_orphans");
          prepared.push({ backend, plan });
        } catch (err: unknown) {
          const msg = err instanceof Error ? err.message : String(err);
          onTriggerToast(`Could not prepare ${backend} orphan purge: ${msg}`);
        }
      }
      if (prepared.length === 0) return;
      setPurgePlans(prepared);
      setActivePlan(prepared[0].plan);
      setActiveTarget({
        action: "purge_orphans",
        backend: prepared[0].backend,
        packageId: "all_orphans",
      });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Failed preparing orphan purge: ${msg}`);
    }
  };

  const handleConfirmPlan = async () => {
    if (!activePlan || !activeTarget) return;
    setExecutingPlan(true);
    setPlanProgress("Requesting Polkit authorization...");
    try {
      if (activeTarget.action === "purge_orphans" && purgePlans.length > 0) {
        // Execute each backend's prepared plan with its own token.
        const failures: string[] = [];
        for (const { backend, plan } of purgePlans) {
          try {
            await pkgExecutePlan("purge_orphans", backend, "all_orphans", plan.plan_id);
          } catch (err: unknown) {
            const msg = err instanceof Error ? err.message : String(err);
            failures.push(`${backend}: ${msg}`);
          }
        }
        if (failures.length === 0) {
          onTriggerToast("Orphan purge executed via the Polkit helper.");
        } else {
          onTriggerToast(`Orphan purge partially failed: ${failures.join("; ")}`);
        }
        setPurgePlans([]);
        setActivePlan(null);
        await loadData();
        return;
      }

      const report = await pkgExecutePlan(
        activeTarget.action,
        activeTarget.backend,
        activeTarget.packageId,
        activePlan?.plan_id
      );
      onTriggerToast(
        `Plan ${report.plan_id} executed: ${report.action_type} ${report.package_name || "orphans"} via the Polkit helper.`
      );
      setActivePlan(null);
      await loadData();
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Execution failed: ${msg}`);
    } finally {
      setExecutingPlan(false);
      setPlanProgress(null);
    }
  };

  /** Updates every listed package through its own backend, preparing and
   * executing a real plan per package (never a hardcoded `apt` guess). */
  const handleUpdateAll = async () => {
    if (updatingAll || updates.length === 0) return;
    setUpdatingAll(true);
    let done = 0;
    const failures: string[] = [];
    try {
      for (const up of updates) {
        try {
          const plan = await pkgPrepareAction("update", up.backend, up.package_id);
          await pkgExecutePlan("update", up.backend, up.package_id, plan.plan_id);
          done += 1;
        } catch (err: unknown) {
          const msg = err instanceof Error ? err.message : String(err);
          failures.push(`${up.package_id} (${up.backend}): ${msg}`);
        }
      }
      if (failures.length === 0) {
        onTriggerToast(`Updated ${done} package(s) via the Polkit helper.`);
      } else {
        onTriggerToast(
          `Updated ${done} package(s); ${failures.length} failed: ${failures.join("; ")}`
        );
      }
      await loadData();
    } finally {
      setUpdatingAll(false);
    }
  };

  const filteredPackages = packages.filter((p) => {
    const matchesFilter =
      backendFilter === "all" || p.backend.toLowerCase() === backendFilter.toLowerCase();
    const matchesSearch =
      p.name.toLowerCase().includes(searchQuery.toLowerCase()) ||
      p.id.toLowerCase().includes(searchQuery.toLowerCase()) ||
      p.summary.toLowerCase().includes(searchQuery.toLowerCase());
    return matchesFilter && matchesSearch;
  });

  const totalOrphanBytes = orphans.reduce((sum, o) => sum + (o.size_bytes || 0), 0);

  const backendTagStyle = (backend: string) => {
    if (backend === "flatpak") {
      return "bg-surface-2 text-purple border-border";
    }
    if (backend === "appimage") {
      return "bg-surface-2 text-amber border-border";
    }
    return "bg-chip-sky text-sky-text border-border";
  };

  return (
    <div className="flex-1 flex flex-col h-full bg-app text-fg overflow-hidden">
      {/* Subheader Navigation */}
      <div className="h-12 shrink-0 border-b border-border flex items-center justify-between px-6 bg-app">
        <div className="flex items-center gap-1 bg-surface-2 p-0.5 rounded-md border border-border text-xs font-medium">
          <button
            type="button"
            onClick={() => setTab("installed")}
            className={`flex items-center gap-2 px-3 py-1 rounded transition-colors duration-150 cursor-pointer border ${
              tab === "installed"
                ? "bg-active text-fg border-border-strong"
                : "text-muted hover:text-fg border-transparent"
            }`}
          >
            <Package className="size-3.5" aria-hidden="true" />
            <span>Installed</span>
            <span className="text-[11px] bg-surface-2 border border-border px-1.5 py-0.5 rounded leading-none tabular-nums">
              {packages.length}
            </span>
          </button>

          <button
            type="button"
            onClick={() => setTab("updates")}
            className={`flex items-center gap-2 px-3 py-1 rounded transition-colors duration-150 cursor-pointer border ${
              tab === "updates"
                ? "bg-active text-fg border-border-strong"
                : "text-muted hover:text-fg border-transparent"
            }`}
          >
            <ArrowUpCircle
              className={`size-3.5 ${updates.length > 0 ? "text-primary-text" : ""}`}
              aria-hidden="true"
            />
            <span>Updates</span>
            {updates.length > 0 && (
              <span className="text-[11px] bg-primary-tint text-primary-text border border-border font-medium px-1.5 py-0.5 rounded leading-none tabular-nums">
                {updates.length}
              </span>
            )}
          </button>

          <button
            type="button"
            onClick={() => setTab("orphans")}
            className={`flex items-center gap-2 px-3 py-1 rounded transition-colors duration-150 cursor-pointer border ${
              tab === "orphans"
                ? "bg-active text-fg border-border-strong"
                : "text-muted hover:text-fg border-transparent"
            }`}
          >
            <Trash2
              className={`size-3.5 ${orphans.length > 0 ? "text-amber" : ""}`}
              aria-hidden="true"
            />
            <span>Orphan Dependencies</span>
            {orphans.length > 0 && (
              <span className="text-[11px] bg-surface-2 text-amber border border-border px-1.5 py-0.5 rounded leading-none tabular-nums">
                {orphans.length}
              </span>
            )}
          </button>
        </div>

        <LinearButton
          variant="secondary"
          size="sm"
          onClick={loadData}
          disabled={loading}
        >
          <RotateCw className={`size-3.5 ${loading ? "animate-spin" : ""}`} aria-hidden="true" />
          <span>Refresh</span>
        </LinearButton>
      </div>

      {/* Main Content Area */}
      <div className="flex-1 overflow-y-auto p-6 space-y-5">
        <div className="flex items-center justify-between">
          <div>
            <h1 className="text-xl font-semibold tracking-tight text-fg">
              Applications &amp; Packages
            </h1>
            <p className="text-xs text-muted mt-0.5">
              Inspect installed Flatpak, native, and AppImage packages, updates, and orphans.
            </p>
          </div>
        </div>

        {tab === "installed" && (
          <>
            {/* Filters & Search */}
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div className="h-8 flex items-center gap-2 bg-surface-2 border border-border rounded-md px-3 w-80 text-xs text-muted focus-within:border-[var(--primary)]">
                <Search className="size-3.5 shrink-0" aria-hidden="true" />
                <input
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="Search packages"
                  aria-label="Filter installed packages"
                  className="bg-transparent border-0 outline-none text-fg placeholder:text-faint w-full text-xs"
                />
              </div>

              {/* Backend Filters */}
              <div className="flex items-center gap-1.5 text-xs">
                <span className="text-muted flex items-center gap-1 mr-1">
                  <Filter className="size-3" aria-hidden="true" /> Source:
                </span>
                {(["all", "flatpak", "pacman", "apt", "dnf", "zypper", "snap", "appimage", "cargo", "npm", "pipx"] as const).map((source) => (
                  <button
                    key={source}
                    type="button"
                    onClick={() => setBackendFilter(source)}
                    className={`px-2.5 py-1 rounded-md text-xs font-medium transition-colors duration-150 cursor-pointer border ${
                      backendFilter === source
                        ? "bg-primary text-primary-fg border-primary"
                        : "bg-surface border-border text-muted hover:text-fg"
                    }`}
                  >
                    {source}
                  </button>
                ))}
              </div>
            </div>

            {/* Packages Grid */}
            <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
              {filteredPackages.map((pkg) => (
                <LinearCard
                  key={`${pkg.backend}-${pkg.id}`}
                  level={1}
                  className="p-5 flex flex-col justify-between group"
                >
                  <div>
                    <div className="flex items-start justify-between gap-2">
                      <div className="flex-1 min-w-0">
                        <div className="font-semibold text-[13px] truncate text-fg group-hover:text-primary-text transition-colors duration-150">
                          {pkg.name}
                        </div>
                        <div className="text-xs font-mono text-[var(--text-faint)] truncate mt-0.5">
                          {pkg.id}
                        </div>
                      </div>
                      <span
                        className={`text-[11px] font-medium px-2 py-0.5 rounded border shrink-0 ${backendTagStyle(
                          pkg.backend
                        )}`}
                      >
                        {pkg.backend}
                      </span>
                    </div>

                    <p className="text-xs text-[var(--text-muted)] mt-2.5 line-clamp-2 leading-relaxed">
                      {pkg.summary}
                    </p>
                  </div>

                  <div className="mt-4 pt-3 border-t border-[var(--border)] flex items-center justify-between text-xs">
                    <div className="flex items-center gap-2 tabular-nums">
                      <span className="font-mono text-[var(--text-muted)]">v{pkg.version}</span>
                      {pkg.size_bytes ? (
                        <>
                          <span className="text-faint">•</span>
                          <span className="font-medium text-primary-text">
                            {formatBytes(pkg.size_bytes)}
                          </span>
                        </>
                      ) : null}
                    </div>

                    <LinearButton
                      variant="danger"
                      size="sm"
                      onClick={() => handleUninstallClick(pkg)}
                      className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                    >
                      <Trash2 className="size-3" aria-hidden="true" />
                      <span>Uninstall</span>
                    </LinearButton>
                  </div>
                </LinearCard>
              ))}
            </div>

            {filteredPackages.length === 0 && !loading && (
              <div className="text-center py-16 text-[var(--text-muted)] text-[13px]">
                No installed packages match the filter or search query.
              </div>
            )}
          </>
        )}

        {tab === "updates" && (
          <div className="space-y-4">
            <LinearCard level={1} className="p-5 flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold text-[var(--text)]">Software Updates</h3>
                <p className="text-xs text-[var(--text-muted)] mt-0.5">
                  Keep system dependencies and containerized apps secure and up to date.
                </p>
              </div>
              {updates.length > 0 && (
                <LinearButton
                  variant="primary"
                  size="sm"
                  onClick={handleUpdateAll}
                  disabled={updatingAll}
                >
                  <Sparkles className="size-3.5" aria-hidden="true" />
                  <span>{updatingAll ? "Updating..." : `Update All (${updates.length})`}</span>
                </LinearButton>
              )}
            </LinearCard>

            <div className="space-y-2.5">
              {updates.map((up) => (
                <LinearCard
                  key={`${up.backend}-${up.package_id}`}
                  level={1}
                  className="p-4 flex items-center justify-between"
                >
                  <div>
                    <div className="font-semibold text-[13px] text-[var(--text)]">
                      {up.package_id}
                    </div>
                    <div className="text-xs text-[var(--text-muted)] mt-1 flex items-center gap-2 font-mono tabular-nums">
                      <span>{up.current_version}</span>
                      <span className="text-primary-text">→</span>
                      <span className="text-primary-text font-medium">{up.new_version}</span>
                      <span className="text-faint">•</span>
                      <span>{up.backend}</span>
                    </div>
                  </div>

                  <LinearButton
                    variant="secondary"
                    size="sm"
                    onClick={async () => {
                      try {
                        const plan = await pkgPrepareAction(
                          "update",
                          up.backend,
                          up.package_id
                        );
                        setActivePlan(plan);
                        setActiveTarget({
                          action: "update",
                          backend: up.backend,
                          packageId: up.package_id,
                        });
                      } catch (err: unknown) {
                        const msg = err instanceof Error ? err.message : String(err);
                        onTriggerToast(`Failed preparing update for ${up.package_id}: ${msg}`);
                      }
                    }}
                  >
                    Update
                  </LinearButton>
                </LinearCard>
              ))}

              {updates.length === 0 && !loading && (
                <div className="text-center py-16 flex flex-col items-center gap-2">
                  <CheckCircle2 className="size-8 text-sky" aria-hidden="true" />
                  <span className="text-sm font-semibold text-fg">
                    Everything is up to date
                  </span>
                  <span className="text-xs text-muted">
                    All Flatpak, host native, and standalone packages are on the latest versions.
                  </span>
                </div>
              )}
            </div>
          </div>
        )}

        {tab === "orphans" && (
          <div className="space-y-4">
            <div className="p-5 rounded-lg bg-surface-2 border border-amber flex items-center justify-between gap-4">
              <div>
                <div className="flex items-center gap-2 text-amber font-semibold text-sm">
                  <AlertTriangle className="size-4 shrink-0" aria-hidden="true" />
                  <span>Orphan Dependencies &amp; Unused Runtimes</span>
                </div>
                <p className="text-xs text-muted mt-1 max-w-xl">
                  Libraries and Flatpak runtimes left behind after removing parent applications.
                  They have zero reverse dependencies and consume disk space safely reclaimable.
                </p>
                {totalOrphanBytes > 0 && (
                  <div className="mt-2.5 text-xs text-primary-text tabular-nums">
                    Total Reclaimable: <strong>{formatBytes(totalOrphanBytes)}</strong>
                  </div>
                )}
              </div>

              {orphans.length > 0 && (
                <LinearButton variant="primary" size="sm" onClick={handlePurgeOrphansClick}>
                  <Trash2 className="size-3.5" aria-hidden="true" />
                  <span>Purge Unused ({orphans.length})</span>
                </LinearButton>
              )}
            </div>

            <div className="space-y-2.5">
              {orphans.map((orph) => (
                <LinearCard
                  key={`${orph.backend}-${orph.id}`}
                  level={1}
                  className="p-4 flex items-center justify-between"
                >
                  <div>
                    <div className="font-semibold text-[13px] flex items-center gap-2 text-fg">
                      <span>{orph.name}</span>
                      <span className="text-[11px] bg-surface-2 border border-border px-1.5 py-0.5 rounded text-muted">
                        {orph.backend}
                      </span>
                    </div>
                    <div className="text-xs text-muted mt-1">{orph.summary}</div>
                  </div>

                  <span className="text-xs font-semibold text-primary-text tabular-nums">
                    {formatBytes(orph.size_bytes)}
                  </span>
                </LinearCard>
              ))}

              {orphans.length === 0 && !loading && (
                <div className="text-center py-16 flex flex-col items-center gap-2">
                  <CheckCircle2 className="size-8 text-sky" aria-hidden="true" />
                  <span className="text-sm font-semibold text-fg">
                    Zero orphan packages detected
                  </span>
                  <span className="text-xs text-muted">
                    No leftover runtime versions or orphaned packages exist on this host.
                  </span>
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Plan Execution Modal */}
      <LinearDialog
        open={Boolean(activePlan)}
        onClose={() => {
          setActivePlan(null);
          setPurgePlans([]);
        }}
        ariaLabel="Package Action Plan"
        maxWidthClass="max-w-lg"
        className="p-5 space-y-4"
      >
        {activePlan && (
          <>
            <div className="flex items-start justify-between">
              <div>
                <span className="text-[11px] font-mono text-primary-text bg-primary-tint px-2 py-0.5 rounded border border-border">
                  Plan #{activePlan.plan_id}
                </span>
                <h3 className="text-base font-semibold text-fg mt-1.5">
                  Confirm Package {activePlan.action_type.toUpperCase()}
                </h3>
              </div>
              <div className="p-2 rounded-md bg-surface-2 text-amber border border-border">
                <ShieldAlert className="size-5" aria-hidden="true" />
              </div>
            </div>

            <div className="space-y-2.5 text-xs bg-surface-2 p-4 rounded-lg border border-border font-mono">
              <div className="flex justify-between gap-2">
                <span className="text-muted">Target:</span>
                <span className="text-fg font-medium truncate">
                  {activePlan.target_package}
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="text-muted">Disk Delta:</span>
                <span className="text-sky-text font-medium tabular-nums">
                  {formatBytes(Math.abs(activePlan.disk_delta_bytes))} (Free)
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="text-muted">Polkit Elevation:</span>
                <span
                  className={
                    activePlan.requires_polkit
                      ? "text-amber font-medium"
                      : "text-muted"
                  }
                >
                  {activePlan.requires_polkit ? "Required (Polkit prompt)" : "User Session Only"}
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="text-muted">Risk Tier:</span>
                <span className="text-red-text font-medium">
                  Tier {activePlan.risk_tier} (Mutating)
                </span>
              </div>
            </div>

            {planProgress && (
              <div
                className="p-3 rounded-md bg-surface-2 border border-primary/40 text-xs text-fg"
                role="status"
                aria-live="polite"
              >
                {planProgress}
              </div>
            )}

            {isUserLevelBackend ? (
              <div className="p-3 rounded-md bg-amber/10 border border-amber/30 text-xs text-fg">
                <code className="font-mono text-amber">{activeTarget.backend}</code> installs
                into your home directory, so ATP lists and previews it but cannot change it as
                root. Run the manager&apos;s own command to install or remove this package.
              </div>
            ) : (
              <div className="p-3 rounded-md bg-surface-2 border border-border text-xs text-muted">
                Confirming hands this plan to the privileged helper
                (`in.zvirox.AgenticTuneupHelper`) over the system D-Bus. Polkit will
                ask you to authorize it before anything changes, and the action is
                written to the audit trail. Tier 3 mutations take a filesystem
                snapshot first.
              </div>
            )}

            <div className="flex justify-end gap-2 pt-1">
              <LinearButton
                variant="secondary"
                size="sm"
                onClick={() => {
                  setActivePlan(null);
                  setPurgePlans([]);
                }}
              >
                Cancel
              </LinearButton>
              <LinearButton
                variant="danger"
                size="sm"
                disabled={executingPlan || !activeTarget || isUserLevelBackend}
                onClick={handleConfirmPlan}
              >
                <Trash2 className="size-3.5" aria-hidden="true" />
                <span>
                  {executingPlan
                    ? "Executing..."
                    : isUserLevelBackend
                    ? "Not executable here"
                    : "Confirm & Execute"}
                </span>
              </LinearButton>
            </div>
          </>
        )}
      </LinearDialog>
    </div>
  );
}
