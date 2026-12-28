use crate::appimage::AppImageBackend;
use crate::backend::{PackageBackend, PackageInfo, PackagePlan, PackageUpdate};
use crate::detector::{DistroFamily, HostSystemProfile};
use crate::flatpak::FlatpakBackend;
use crate::global::GlobalBackend;
use crate::native::NativeBackend;
use crate::privileged::{PackageOpOutcome, PrivilegedHelper};
use crate::snap::SnapBackend;
use atp_core::{CoreError, ErrorKind};

pub struct PackageManagerManager {
    backends: Vec<Box<dyn PackageBackend>>,
}

impl Default for PackageManagerManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PackageManagerManager {
    pub fn new() -> Self {
        let mut backends: Vec<Box<dyn PackageBackend>> = Vec::new();

        let flatpak = FlatpakBackend::new();
        if flatpak.is_available() {
            backends.push(Box::new(flatpak));
        }

        let native = NativeBackend::new();
        if native.is_available() {
            backends.push(Box::new(native));
        }

        let appimage = AppImageBackend::new();
        if appimage.is_available() {
            backends.push(Box::new(appimage));
        }

        let snap = SnapBackend::new();
        if snap.is_available() {
            backends.push(Box::new(snap));
        }

        // User-level managers (cargo/npm/pipx) are invisible to the distro, so
        // their packages are listed alongside the system ones.
        for global in GlobalBackend::available() {
            backends.push(Box::new(global));
        }

        Self { backends }
    }

    pub fn with_backends(backends: Vec<Box<dyn PackageBackend>>) -> Self {
        Self { backends }
    }

    pub fn backends(&self) -> &[Box<dyn PackageBackend>] {
        &self.backends
    }

    pub async fn list_all_installed(
        &self,
        backend_filter: Option<&str>,
    ) -> Result<Vec<PackageInfo>, CoreError> {
        let mut all_packages = Vec::new();
        let mut attempted = 0usize;
        let mut first_error: Option<CoreError> = None;

        for backend in &self.backends {
            if let Some(filter) = backend_filter {
                if backend.id() != filter && !Self::is_native_alias(filter, backend.id()) {
                    continue;
                }
            }
            attempted += 1;
            match backend.list_installed().await {
                Ok(packages) => all_packages.extend(packages),
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
            }
        }

        // Partial success stays usable, but when every backend failed the
        // caller must hear about it instead of seeing an empty system.
        if attempted > 0
            && all_packages.is_empty()
            && let Some(e) = first_error
        {
            return Err(e);
        }
        Ok(all_packages)
    }

    pub async fn check_all_updates(&self) -> Result<Vec<PackageUpdate>, CoreError> {
        let mut all_updates = Vec::new();
        let mut first_error: Option<CoreError> = None;
        let mut succeeded = 0usize;

        for backend in &self.backends {
            match backend.check_updates().await {
                Ok(updates) => {
                    succeeded += 1;
                    all_updates.extend(updates);
                }
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
            }
        }

        if succeeded == 0
            && !self.backends.is_empty()
            && let Some(e) = first_error
        {
            return Err(e);
        }
        Ok(all_updates)
    }

    pub async fn audit_all_orphans(&self) -> Result<Vec<PackageInfo>, CoreError> {
        let mut all_orphans = Vec::new();
        let mut first_error: Option<CoreError> = None;
        let mut succeeded = 0usize;

        for backend in &self.backends {
            match backend.audit_orphans().await {
                Ok(orphans) => {
                    succeeded += 1;
                    all_orphans.extend(orphans);
                }
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
            }
        }

        if succeeded == 0
            && !self.backends.is_empty()
            && let Some(e) = first_error
        {
            return Err(e);
        }
        Ok(all_orphans)
    }

    /// Whether `filter` names this backend through the distro-tool alias
    /// (`apt`/`pacman`/`dnf`/`zypper` all resolve to the `native` backend).
    fn is_native_alias(filter: &str, backend_id: &str) -> bool {
        backend_id == "native" && matches!(filter, "apt" | "pacman" | "dnf" | "zypper")
    }

    /// Finds a backend by exact id, or through the distro-tool alias
    /// (`apt`/`pacman`/`dnf`/`zypper` → the `native` backend, whose
    /// listings carry those ids in `PackageInfo.backend`).
    fn find_backend(&self, backend_id: &str) -> Option<&Box<dyn PackageBackend>> {
        self.backends
            .iter()
            .find(|b| b.id() == backend_id)
            .or_else(|| {
                self.backends
                    .iter()
                    .find(|b| Self::is_native_alias(backend_id, b.id()))
            })
    }

    /// The helper-side backend name for a UI/MCP backend id. The native
    /// backend's id is `native`, which the helper has never accepted; it
    /// understands the distro tool names (`apt`, `pacman`, `dnf`, `zypper`).
    fn helper_backend(backend_id: &str) -> Result<String, CoreError> {
        match backend_id {
            "apt" | "pacman" | "dnf" | "zypper" | "flatpak" | "snap" => Ok(backend_id.to_string()),
            "native" => match HostSystemProfile::detect().distro {
                DistroFamily::Arch => Ok("pacman".into()),
                DistroFamily::Debian => Ok("apt".into()),
                DistroFamily::Fedora => Ok("dnf".into()),
                DistroFamily::Suse => Ok("zypper".into()),
                DistroFamily::Unknown => Err(CoreError::new(
                    ErrorKind::Pkg,
                    "pkg.backend_not_found",
                    false,
                    "Could not determine the host package manager for the 'native' backend.",
                    None,
                )),
            },
            other => Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.backend_not_found",
                false,
                format!(
                    "Package backend '{other}' cannot be executed through the privileged helper."
                ),
                Some(serde_json::json!({ "backend": other })),
            )),
        }
    }

    pub async fn prepare_action(
        &self,
        action_type: &str,
        backend_id: &str,
        package_id: &str,
    ) -> Result<PackagePlan, CoreError> {
        let backend = self.find_backend(backend_id).ok_or_else(|| {
            CoreError::new(
                ErrorKind::Pkg,
                "pkg.backend_not_found",
                false,
                format!("Package backend '{backend_id}' is not available on this host."),
                Some(serde_json::json!({ "backend": backend_id })),
            )
        })?;

        let mut plan = match action_type {
            "install" => backend.prepare_install(package_id).await?,
            "remove" => backend.prepare_remove(package_id).await?,
            "purge_orphans" => backend.prepare_orphan_purge().await?,
            "update" => {
                // No backend models an update preview; reuse the install
                // preview's shape and relabel, sizes stay unknown (0).
                let mut p = backend.prepare_install(package_id).await?;
                p.action_type = "update".into();
                p
            }
            _ => {
                return Err(CoreError::new(
                    ErrorKind::Pkg,
                    "pkg.invalid_action",
                    false,
                    format!("Invalid package action type '{action_type}'"),
                    None,
                ));
            }
        };

        // The plan id doubles as the execution token presented back to
        // `pkg_execute_plan`, so it must be unguessable, not a 32-bit
        // counter a client can brute-force.
        plan.plan_id = format!("pkg_plan_{:032x}", fastrand::u128(..));
        Ok(plan)
    }

    /// Executes a prepared package action through the privileged D-Bus helper.
    ///
    /// The action is re-validated here, so a caller that fabricated a plan the
    /// helper would reject never reaches the Polkit prompt in the first place.
    /// Returns the helper's output for the caller's audit trail.
    pub async fn execute_action(
        &self,
        action_type: &str,
        backend_id: &str,
        package_id: &str,
    ) -> Result<PackageOpOutcome, CoreError> {
        // The same action surface the helper accepts. `purge_orphans` is
        // executable: it maps to the helper's `autoremove` below (the old
        // guard rejected it before that mapping could run).
        const EXECUTABLE: [&str; 6] = [
            "install",
            "remove",
            "update",
            "clean",
            "autoremove",
            "purge_orphans",
        ];
        if !EXECUTABLE.contains(&action_type) {
            return Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.invalid_action",
                false,
                format!("Action '{action_type}' cannot be executed"),
                Some(serde_json::json!({ "action": action_type })),
            ));
        }

        // User-level managers own their installs: running `cargo install` or
        // `npm -g` as root would write into root's home, not the user's. They
        // are listed and previewed, and the user runs the manager's own
        // command. Nothing about that is a bug to work around.
        const USER_LEVEL: [&str; 3] = ["cargo", "npm", "pipx"];
        if USER_LEVEL.contains(&backend_id) {
            return Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.user_level_backend",
                false,
                format!(
                    "'{backend_id}' installs into your home directory and cannot be run as root. \
                     ATP lists and previews these packages; run the manager's own command to change them."
                ),
                Some(serde_json::json!({ "backend": backend_id })),
            ));
        }

        let helper_action = match action_type {
            "purge_orphans" | "autoremove" => "autoremove",
            other => other,
        };

        // The helper targets one package, except for whole-backend actions.
        // `update` keeps its package (a single-package refresh) and only
        // means "all" when no package was given.
        let target = match action_type {
            "clean" | "autoremove" | "purge_orphans" => "",
            _ => package_id,
        };

        if backend_id == "all" {
            // Whole-system purge/update across the container backend and
            // the host distro backend.
            let native = Self::helper_backend("native")?;
            let mut targets = vec!["flatpak".to_string()];
            if native != "flatpak" {
                targets.push(native);
            }
            let mut outputs = Vec::new();
            let mut failures = Vec::new();
            for backend in &targets {
                match PrivilegedHelper::manage_package(helper_action, backend, target).await {
                    Ok(outcome) => outputs.push(format!("[{backend}] {}", outcome.output.trim())),
                    Err(e) => failures.push(format!("{backend}: {}", e.user_message)),
                }
            }
            if !failures.is_empty() {
                return Err(CoreError::new(
                    ErrorKind::Pkg,
                    "pkg.helper_call_failed",
                    false,
                    format!(
                        "Whole-backend '{action_type}' failed for: {}",
                        failures.join("; ")
                    ),
                    None,
                ));
            }
            return Ok(PackageOpOutcome {
                backend: "all".into(),
                action: helper_action.to_string(),
                package_name: target.to_string(),
                output: outputs.join("\n"),
            });
        }

        let helper_backend = Self::helper_backend(backend_id)?;
        PrivilegedHelper::manage_package(helper_action, &helper_backend, target).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_manager_instantiation() {
        let manager = PackageManagerManager::new();
        let _ = manager.list_all_installed(None).await;
    }

    #[tokio::test]
    async fn test_user_level_backends_refuse_execution() {
        // cargo/npm/pipx installs belong to the user; running them as root
        // would write into root's home, so execution is refused with a reason.
        let manager = PackageManagerManager::new();
        for backend in ["cargo", "npm", "pipx"] {
            let err = manager
                .execute_action("remove", backend, "ripgrep")
                .await
                .unwrap_err();
            assert_eq!(err.code, "pkg.user_level_backend", "{backend}");
            assert!(
                err.user_message.contains("home directory"),
                "the reason must say why: {}",
                err.user_message
            );
        }
    }

    #[tokio::test]
    async fn test_prepare_still_works_for_user_level_backends() {
        // Refusing execution must not hide the packages: previews stay real.
        let manager = PackageManagerManager::new();
        let plan = manager
            .prepare_action("remove", "cargo", "ripgrep")
            .await
            .unwrap();
        assert_eq!(plan.action_type, "remove");
        assert!(!plan.requires_polkit, "a user install needs no root");
    }
}
