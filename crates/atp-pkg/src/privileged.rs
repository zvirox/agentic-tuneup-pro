//! Client for the privileged `atpd-helper` D-Bus daemon.
//!
//! Every mutating package operation runs on the **system** bus through
//! `in.zvirox.AgenticTuneupHelper`, which Polkit authorizes. The unprivileged
//! app never spawns a package manager itself: it validates what it can locally,
//! then hands a bounded request to the helper, which re-validates before it
//! runs anything.

use atp_core::{CoreError, ErrorKind};
use serde::{Deserialize, Serialize};
use zbus::Connection;
use zbus::zvariant::Type;

/// Well-known name of the privileged helper on the system bus.
const HELPER_DESTINATION: &str = "in.zvirox.AgenticTuneupHelper";
const HELPER_PATH: &str = "/in/zvirox/AgenticTuneupHelper";
const HELPER_INTERFACE: &str = "in.zvirox.AgenticTuneupHelper";

/// Package actions the helper will accept, mirroring `atpd-helper::validator`.
/// (There is no `info` action: the helper never implemented one, and
/// advertising it here sent callers to a guaranteed rejection.)
const ACTIONS: [&str; 5] = ["install", "remove", "update", "clean", "autoremove"];

/// Outcome of a privileged package operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageOpOutcome {
    pub backend: String,
    pub action: String,
    pub package_name: String,
    pub output: String,
}

/// Talks to `atpd-helper` on the system bus.
///
/// The connection is created per call: sessions are short, Polkit decides on
/// each method call, and a long-lived connection would keep a bus slot open
/// while the user is mid-approval.
pub struct PrivilegedHelper;

impl PrivilegedHelper {
    pub fn new() -> Self {
        Self
    }

    /// True when the helper is registered on the system bus.
    ///
    /// A missing helper is not an error the caller must handle, so the plan
    /// preview states plainly that execution is unavailable.
    pub async fn is_available() -> bool {
        let Ok(conn) = Connection::system().await else {
            return false;
        };
        let Ok(proxy) = zbus::fdo::DBusProxy::new(&conn).await else {
            return false;
        };
        proxy
            .name_has_owner(HELPER_DESTINATION.try_into().unwrap())
            .await
            .unwrap_or(false)
    }

    /// Runs one package action through the helper.
    pub async fn manage_package(
        action: &str,
        backend: &str,
        package_name: &str,
    ) -> Result<PackageOpOutcome, CoreError> {
        if !ACTIONS.contains(&action) {
            return Err(CoreError::new(
                ErrorKind::Pkg,
                "pkg.invalid_action",
                false,
                format!("Unsupported package action '{action}'"),
                None,
            ));
        }

        let conn = Connection::system().await.map_err(|e| {
            CoreError::new(
                ErrorKind::Pkg,
                "pkg.helper_unavailable",
                false,
                format!("Cannot reach the system D-Bus for the privileged helper: {e}"),
                None,
            )
        })?;

        let reply: String = Self::call(&conn, "manage_package", (action, backend, package_name))
            .await
            .map_err(|e| Self::translate_error(e, package_name))?;

        Ok(PackageOpOutcome {
            backend: backend.to_string(),
            action: action.to_string(),
            package_name: package_name.to_string(),
            output: reply,
        })
    }

    /// Vacuums the systemd journal, a Tier 2-ish cleanup the helper owns.
    pub async fn vacuum_journal(keep_days: u32) -> Result<String, CoreError> {
        let conn = Connection::system().await.map_err(|e| {
            CoreError::new(
                ErrorKind::Pkg,
                "pkg.helper_unavailable",
                false,
                format!("Cannot reach the system D-Bus for the privileged helper: {e}"),
                None,
            )
        })?;
        Self::call(&conn, "vacuum_journal", (keep_days,))
            .await
            .map_err(|e| Self::translate_error(e, "journal"))
    }

    /// Sends a bounded signal to a process tree as root.
    pub async fn kill_process(pid: u32, signal: i32) -> Result<bool, CoreError> {
        let conn = Connection::system().await.map_err(|e| {
            CoreError::new(
                ErrorKind::Pkg,
                "pkg.helper_unavailable",
                false,
                format!("Cannot reach the system D-Bus for the privileged helper: {e}"),
                None,
            )
        })?;
        Self::call(&conn, "kill_process", (pid, signal))
            .await
            .map_err(|e| Self::translate_error(e, &pid.to_string()))
    }

    /// Starts, stops, restarts, enables or disables a systemd unit.
    pub async fn control_service(unit: &str, action: &str) -> Result<bool, CoreError> {
        let conn = Connection::system().await.map_err(|e| {
            CoreError::new(
                ErrorKind::Pkg,
                "pkg.helper_unavailable",
                false,
                format!("Cannot reach the system D-Bus for the privileged helper: {e}"),
                None,
            )
        })?;
        Self::call(&conn, "control_service", (unit, action))
            .await
            .map_err(|e| Self::translate_error(e, unit))
    }

    /// Issues one method call against the helper.
    async fn call<T: Type + Serialize, R: Type + for<'d> Deserialize<'d>>(
        conn: &Connection,
        method: &str,
        body: T,
    ) -> Result<R, zbus::Error> {
        conn.call_method(
            Some(HELPER_DESTINATION),
            HELPER_PATH,
            Some(HELPER_INTERFACE),
            method,
            &body,
        )
        .await?
        .body()
        .deserialize::<R>()
    }

    /// Turns a D-Bus failure into a message the user can act on, keeping the
    /// "cancelled" case distinct from a genuine failure.
    fn translate_error(err: zbus::Error, target: &str) -> CoreError {
        // Polkit surfaces a user-declined prompt either as a cancellation or as
        // an access denial on the system bus.
        let message = err.to_string();
        let cancelled = message.contains("cancelled")
            || message.contains("Canceled")
            || message.contains("AccessDenied")
            || message.contains("access denied")
            || message.contains("polkit");
        let code = if cancelled {
            "pkg.polkit_cancelled"
        } else {
            "pkg.helper_call_failed"
        };
        CoreError::new(
            ErrorKind::Pkg,
            code,
            false,
            if cancelled {
                format!("Privileged action for '{target}' was cancelled in the Polkit prompt.")
            } else {
                format!("Privileged action for '{target}' failed: {err}")
            },
            None,
        )
    }
}

impl Default for PrivilegedHelper {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rejects_unknown_action_before_dbus() {
        // No helper runs in tests, so a rejected action must fail on validation
        // rather than on a bus lookup.
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let err = PrivilegedHelper::manage_package("shred_everything", "apt", "nano")
                .await
                .unwrap_err();
            assert_eq!(err.code, "pkg.invalid_action");
        });
    }

    #[test]
    fn test_cancelled_dbus_errors_are_distinguishable() {
        for declined in [
            "Action was cancelled",
            "org.freedesktop.DBus.Error.AccessDenied",
            "not authorized via polkit",
        ] {
            let err =
                PrivilegedHelper::translate_error(zbus::Error::Failure(declined.into()), "pkg");
            assert_eq!(err.code, "pkg.polkit_cancelled", "{declined}");
        }

        let failed = PrivilegedHelper::translate_error(zbus::Error::Failure("boom".into()), "pkg");
        assert_eq!(failed.code, "pkg.helper_call_failed");
    }
}
