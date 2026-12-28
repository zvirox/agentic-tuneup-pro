use crate::validator::{
    is_valid_backend, is_valid_keep_days, is_valid_package_action, is_valid_package_name,
    is_valid_service_action, is_valid_service_unit, is_valid_signal,
};
use std::collections::HashMap;
use zbus::{
    Connection, fdo, interface,
    message::Header,
    zvariant::{OwnedValue, Value},
};

/// Polkit action ids, matching `packaging/in.zvirox.agentic_tuneup.policy`.
const ACTION_PKG_MANAGE: &str = "in.zvirox.agentic_tuneup.pkg-manage";
const ACTION_JOURNAL_VACUUM: &str = "in.zvirox.agentic_tuneup.journal-vacuum";
const ACTION_PROCESS_KILL: &str = "in.zvirox.agentic_tuneup.process-kill";
const ACTION_SYSTEMD_CONTROL: &str = "in.zvirox.agentic_tuneup.systemd-control";

pub struct AgenticTuneupHelper;

impl AgenticTuneupHelper {
    /// Parses field 22 (`starttime`, clock ticks since boot) from
    /// `/proc/<pid>/stat` content. The comm field may contain spaces and
    /// parentheses, so parsing resumes after the *last* `)`.
    fn parse_start_time(stat: &str) -> Option<u64> {
        let rest = stat.rsplit_once(')')?.1;
        // Remainder tokens start at field 3 (state); starttime is field 22.
        rest.split_whitespace().nth(19)?.parse().ok()
    }

    /// Authorizes the D-Bus caller through Polkit. Fails closed: any error
    /// talking to the bus daemon or Polkit is an authorization denial, so a
    /// missing/broken Polkit can never silently widen root access.
    async fn authorize(conn: &Connection, header: &Header<'_>, action_id: &str) -> fdo::Result<()> {
        let sender = header.sender().ok_or_else(|| {
            fdo::Error::AccessDenied("Missing D-Bus sender for privileged call".into())
        })?;

        let cred_msg = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionCredentials",
                &(sender.as_str(),),
            )
            .await
            .map_err(|e| {
                fdo::Error::AccessDenied(format!("Could not read caller credentials: {e}"))
            })?;
        let creds: HashMap<String, OwnedValue> = cred_msg.body().deserialize().map_err(|e| {
            fdo::Error::AccessDenied(format!("Could not parse caller credentials: {e}"))
        })?;

        // Root callers (cron, admin shells) are already fully privileged.
        if creds.get("UnixUserID").and_then(|v| u32::try_from(v).ok()) == Some(0) {
            return Ok(());
        }

        let pid = creds
            .get("ProcessID")
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| fdo::Error::AccessDenied("Caller process id unavailable".into()))?;
        let stat = tokio::fs::read_to_string(format!("/proc/{pid}/stat"))
            .await
            .map_err(|e| fdo::Error::AccessDenied(format!("Could not inspect caller: {e}")))?;
        let start_time = Self::parse_start_time(&stat)
            .ok_or_else(|| fdo::Error::AccessDenied("Could not identify caller process".into()))?;

        let mut subject_details: HashMap<String, OwnedValue> = HashMap::new();
        subject_details.insert("pid".into(), OwnedValue::from(pid));
        subject_details.insert("start-time".into(), OwnedValue::from(start_time));
        let subject = Value::new(("unix-process", subject_details));
        let empty_details: HashMap<String, OwnedValue> = HashMap::new();

        // Flag 1 = AllowUserInteraction: Polkit may prompt the user, and a
        // declined prompt comes back as an error, which we deny on.
        let reply = conn
            .call_method(
                Some("org.freedesktop.PolicyKit1.Authority"),
                "/org/freedesktop/PolicyKit1/Authority",
                Some("org.freedesktop.PolicyKit1.Authority"),
                "CheckAuthorization",
                &(subject, action_id, &empty_details, 1u32, ""),
            )
            .await
            .map_err(|e| {
                fdo::Error::AccessDenied(format!("Polkit authorization unavailable: {e}"))
            })?;
        let (is_authorized, _is_challenge, _details): (bool, bool, HashMap<String, OwnedValue>) =
            reply.body().deserialize().map_err(|e| {
                fdo::Error::AccessDenied(format!("Could not parse Polkit reply: {e}"))
            })?;

        if is_authorized {
            Ok(())
        } else {
            Err(fdo::Error::AccessDenied(format!(
                "Polkit action '{action_id}' was not authorized for the caller"
            )))
        }
    }

    /// Runs a prepared command, turning a non-zero exit into a D-Bus
    /// failure carrying the command's stderr. (Every exec path previously
    /// returned stdout regardless of exit status, reporting failed package
    /// operations as successes.)
    async fn run(mut cmd: tokio::process::Command, label: &str) -> fdo::Result<String> {
        let res = cmd
            .output()
            .await
            .map_err(|e| fdo::Error::Failed(format!("Failed executing {label}: {e}")))?;
        if !res.status.success() {
            return Err(fdo::Error::Failed(format!(
                "{label} exited with {}: {}",
                res.status,
                String::from_utf8_lossy(&res.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&res.stdout).to_string())
    }

    pub async fn handle_manage_package(
        &self,
        action: &str,
        backend: &str,
        package_name: &str,
    ) -> fdo::Result<String> {
        if !is_valid_package_action(action) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Invalid package action: '{action}'"
            )));
        }
        if !is_valid_backend(backend) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Unsupported backend: '{backend}'"
            )));
        }
        if !package_name.is_empty() && !is_valid_package_name(package_name) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Invalid package name: '{package_name}'"
            )));
        }
        // Install/remove of "nothing" previously spawned e.g.
        // `apt-get install -y` or `snap remove --purge` with no target.
        if matches!(action, "install" | "remove") && package_name.is_empty() {
            return Err(fdo::Error::InvalidArgs(format!(
                "Action '{action}' requires a package name"
            )));
        }

        match backend {
            "flatpak" => Self::exec_flatpak(action, package_name).await,
            "apt" => Self::exec_apt(action, package_name).await,
            "pacman" => Self::exec_pacman(action, package_name).await,
            "dnf" => Self::exec_dnf(action, package_name).await,
            "zypper" => Self::exec_zypper(action, package_name).await,
            "snap" => Self::exec_snap(action, package_name).await,
            _ => Err(fdo::Error::NotSupported("Backend not supported".into())),
        }
    }

    pub async fn handle_vacuum_journal(&self, keep_days: u32) -> fdo::Result<String> {
        if !is_valid_keep_days(keep_days) {
            return Err(fdo::Error::InvalidArgs(
                "keep_days must be between 1 and 365".into(),
            ));
        }

        let mut cmd = tokio::process::Command::new("journalctl");
        cmd.arg(format!("--vacuum-time={}d", keep_days));
        Self::run(cmd, "journalctl --vacuum-time").await
    }

    pub async fn handle_kill_process(&self, pid: u32, signal: i32) -> fdo::Result<bool> {
        if !is_valid_signal(signal) {
            return Err(fdo::Error::InvalidArgs(
                "Signal must be 15 (SIGTERM) or 9 (SIGKILL)".into(),
            ));
        }
        if pid <= 1 {
            return Err(fdo::Error::Failed(
                "Refusing to terminate root init process (PID <= 1)".into(),
            ));
        }

        let mut cmd = tokio::process::Command::new("kill");
        cmd.arg(format!("-{signal}")).arg(pid.to_string());

        let res = cmd
            .status()
            .await
            .map_err(|e| fdo::Error::Failed(format!("Failed executing kill: {e}")))?;

        Ok(res.success())
    }

    pub async fn handle_control_service(&self, unit: &str, action: &str) -> fdo::Result<bool> {
        if !is_valid_service_unit(unit) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Invalid service unit name: '{unit}'"
            )));
        }
        if !is_valid_service_action(action) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Invalid service action: '{action}'"
            )));
        }

        let mut cmd = tokio::process::Command::new("systemctl");
        cmd.arg(action).arg(unit);

        let res = cmd
            .status()
            .await
            .map_err(|e| fdo::Error::Failed(format!("Failed executing systemctl: {e}")))?;

        Ok(res.success())
    }

    async fn exec_flatpak(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("flatpak");
        match action {
            "install" => {
                cmd.args(["install", "-y", "--noninteractive", package]);
            }
            "remove" => {
                cmd.args(["uninstall", "-y", "--noninteractive", package]);
            }
            "update" => {
                cmd.args(["update", "-y", "--noninteractive"]);
                if !package.is_empty() {
                    cmd.arg(package);
                }
            }
            "clean" | "autoremove" => {
                cmd.args(["uninstall", "--unused", "-y", "--noninteractive"]);
            }
            _ => {
                return Err(fdo::Error::InvalidArgs(
                    "Unsupported action for flatpak".into(),
                ));
            }
        }

        Self::run(cmd, "flatpak").await
    }

    async fn exec_apt(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("apt-get");
        cmd.env("DEBIAN_FRONTEND", "noninteractive");
        match action {
            "install" => {
                cmd.args(["install", "-y", package]);
            }
            "remove" => {
                cmd.args(["remove", "-y", package]);
            }
            "update" => {
                if package.is_empty() {
                    // Whole-backend update: refresh indexes, then upgrade.
                    let mut refresh = tokio::process::Command::new("apt-get");
                    refresh.env("DEBIAN_FRONTEND", "noninteractive");
                    refresh.arg("update");
                    let refreshed = Self::run(refresh, "apt-get update").await?;
                    let mut upgrade = tokio::process::Command::new("apt-get");
                    upgrade.env("DEBIAN_FRONTEND", "noninteractive");
                    upgrade.args(["upgrade", "-y"]);
                    let upgraded = Self::run(upgrade, "apt-get upgrade").await?;
                    return Ok(format!("{refreshed}{upgraded}"));
                }
                // Single-package update only; never a surprise full upgrade.
                cmd.args(["install", "-y", "--only-upgrade", package]);
            }
            "clean" => {
                cmd.arg("clean");
            }
            "autoremove" => {
                cmd.args(["autoremove", "-y"]);
            }
            _ => return Err(fdo::Error::InvalidArgs("Unsupported action for apt".into())),
        }

        Self::run(cmd, "apt-get").await
    }

    async fn exec_dnf(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("dnf");
        match action {
            "install" => {
                cmd.args(["install", "-y", package]);
            }
            "remove" => {
                cmd.args(["remove", "-y", package]);
            }
            "update" => {
                cmd.args(["upgrade", "-y"]);
                if !package.is_empty() {
                    cmd.arg(package);
                }
            }
            "clean" => {
                cmd.args(["clean", "all"]);
            }
            "autoremove" => {
                cmd.args(["autoremove", "-y"]);
            }
            _ => return Err(fdo::Error::InvalidArgs("Unsupported action for dnf".into())),
        }

        Self::run(cmd, "dnf").await
    }

    async fn exec_zypper(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("zypper");
        cmd.args(["--non-interactive", "--no-refresh"]);
        match action {
            "install" => {
                cmd.args(["install", package]);
            }
            "remove" => {
                cmd.args(["remove", package]);
            }
            "update" => {
                cmd.arg("update");
                if !package.is_empty() {
                    cmd.arg(package);
                }
            }
            "clean" => {
                cmd.args(["clean", "--all"]);
            }
            // `zypper remove` with no target removes nothing / errors in
            // confusing ways; zypper has no autoremove, so say so plainly.
            "autoremove" => {
                return Err(fdo::Error::NotSupported(
                    "zypper has no autoremove operation; remove unused packages explicitly".into(),
                ));
            }
            _ => {
                return Err(fdo::Error::InvalidArgs(
                    "Unsupported action for zypper".into(),
                ));
            }
        }

        Self::run(cmd, "zypper").await
    }

    async fn exec_snap(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("snap");
        match action {
            "install" => {
                cmd.args(["install", package]);
            }
            "remove" => {
                cmd.args(["remove", package]);
            }
            "update" => {
                cmd.arg("refresh");
                if !package.is_empty() {
                    cmd.arg(package);
                }
            }
            "clean" => {
                return Err(fdo::Error::NotSupported(
                    "snap has no cache-clean operation".into(),
                ));
            }
            "autoremove" => {
                return Err(fdo::Error::NotSupported(
                    "snap has no autoremove operation".into(),
                ));
            }
            _ => {
                return Err(fdo::Error::InvalidArgs(
                    "Unsupported action for snap".into(),
                ));
            }
        }

        Self::run(cmd, "snap").await
    }

    async fn exec_pacman(action: &str, package: &str) -> fdo::Result<String> {
        let mut cmd = tokio::process::Command::new("pacman");
        match action {
            "install" => {
                cmd.args(["-S", "--noconfirm", package]);
            }
            "remove" => {
                cmd.args(["-Rns", "--noconfirm", package]);
            }
            "update" => {
                if package.is_empty() {
                    cmd.args(["-Syu", "--noconfirm"]);
                } else {
                    cmd.args(["-S", "--noconfirm", package]);
                }
            }
            "clean" => {
                cmd.args(["-Sc", "--noconfirm"]);
            }
            "autoremove" => {
                // No shell pipe: list orphans, then remove them by name.
                // `-Qtdq` exits 1 with empty output when there are none.
                let listing = tokio::process::Command::new("pacman")
                    .args(["-Qtdq"])
                    .output()
                    .await
                    .map_err(|e| {
                        fdo::Error::Failed(format!("Failed executing pacman -Qtdq: {e}"))
                    })?;
                let text = String::from_utf8_lossy(&listing.stdout);
                let orphans: Vec<&str> = text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                if orphans.is_empty() {
                    return Ok("No orphaned packages".into());
                }
                let mut remove = tokio::process::Command::new("pacman");
                remove.args(["-Rns", "--noconfirm"]).args(&orphans);
                return Self::run(remove, "pacman -Rns (orphans)").await;
            }
            _ => {
                return Err(fdo::Error::InvalidArgs(
                    "Unsupported action for pacman".into(),
                ));
            }
        }

        Self::run(cmd, "pacman").await
    }
}

#[interface(name = "in.zvirox.AgenticTuneupHelper")]
impl AgenticTuneupHelper {
    async fn manage_package(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        action: &str,
        backend: &str,
        package_name: &str,
    ) -> fdo::Result<String> {
        Self::authorize(conn, &header, ACTION_PKG_MANAGE).await?;
        self.handle_manage_package(action, backend, package_name)
            .await
    }

    async fn vacuum_journal(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        keep_days: u32,
    ) -> fdo::Result<String> {
        Self::authorize(conn, &header, ACTION_JOURNAL_VACUUM).await?;
        self.handle_vacuum_journal(keep_days).await
    }

    async fn kill_process(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        pid: u32,
        signal: i32,
    ) -> fdo::Result<bool> {
        Self::authorize(conn, &header, ACTION_PROCESS_KILL).await?;
        self.handle_kill_process(pid, signal).await
    }

    async fn control_service(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        unit: &str,
        action: &str,
    ) -> fdo::Result<bool> {
        Self::authorize(conn, &header, ACTION_SYSTEMD_CONTROL).await?;
        self.handle_control_service(unit, action).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_start_time_from_proc_stat() {
        // Fields after comm: state is field 3, so starttime (field 22) is
        // the token at remainder index 19.
        let stat = "42 (my proc) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 999 20";
        assert_eq!(AgenticTuneupHelper::parse_start_time(stat), Some(999));
        assert_eq!(AgenticTuneupHelper::parse_start_time("garbage"), None);
        assert_eq!(AgenticTuneupHelper::parse_start_time(""), None);
    }

    #[tokio::test]
    async fn test_package_validation_rejection() {
        let helper = AgenticTuneupHelper;

        // Reject invalid action
        let res1 = helper
            .handle_manage_package("drop_database", "flatpak", "org.test.app")
            .await;
        assert!(matches!(res1, Err(fdo::Error::InvalidArgs(_))));

        // Reject a backend that does not exist at all
        let res2 = helper
            .handle_manage_package("install", "curl_pipe_sh", "testapp")
            .await;
        assert!(matches!(res2, Err(fdo::Error::InvalidArgs(_))));

        // Reject malicious package name with shell injection
        let res3 = helper
            .handle_manage_package("install", "apt", "evil;rm -rf /")
            .await;
        assert!(matches!(res3, Err(fdo::Error::InvalidArgs(_))));

        // Install/remove require a target package
        let res4 = helper.handle_manage_package("install", "apt", "").await;
        assert!(matches!(res4, Err(fdo::Error::InvalidArgs(_))));
        let res5 = helper.handle_manage_package("remove", "snap", "").await;
        assert!(matches!(res5, Err(fdo::Error::InvalidArgs(_))));
    }

    #[tokio::test]
    async fn test_unsupported_backend_actions_are_honest() {
        let helper = AgenticTuneupHelper;

        // Snap has no cache-clean; the old code ran `snap remove --purge`
        // with no target at all.
        let res = helper.handle_manage_package("clean", "snap", "").await;
        assert!(matches!(res, Err(fdo::Error::NotSupported(_))));

        // zypper has no autoremove; the old code ran a bare `zypper remove`.
        let res = helper
            .handle_manage_package("autoremove", "zypper", "")
            .await;
        assert!(matches!(res, Err(fdo::Error::NotSupported(_))));
    }

    #[tokio::test]
    async fn test_journal_vacuum_bounds() {
        let helper = AgenticTuneupHelper;

        let res_zero = helper.handle_vacuum_journal(0).await;
        assert!(matches!(res_zero, Err(fdo::Error::InvalidArgs(_))));

        let res_over = helper.handle_vacuum_journal(500).await;
        assert!(matches!(res_over, Err(fdo::Error::InvalidArgs(_))));
    }

    #[tokio::test]
    async fn test_kill_process_guard() {
        let helper = AgenticTuneupHelper;

        // Cannot kill init (PID 1)
        let res_init = helper.handle_kill_process(1, 15).await;
        assert!(res_init.is_err());

        // Cannot send arbitrary signals
        let res_sig = helper.handle_kill_process(9999, 1).await;
        assert!(matches!(res_sig, Err(fdo::Error::InvalidArgs(_))));
    }

    #[tokio::test]
    async fn test_control_service_validation() {
        let helper = AgenticTuneupHelper;

        // Reject invalid unit
        let res_unit = helper.handle_control_service("evil.sh", "restart").await;
        assert!(matches!(res_unit, Err(fdo::Error::InvalidArgs(_))));

        // Reject invalid action
        let res_act = helper
            .handle_control_service("pipewire.service", "destroy")
            .await;
        assert!(matches!(res_act, Err(fdo::Error::InvalidArgs(_))));
    }
}
