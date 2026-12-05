//! Domain-aware cookie pruning.
//!
//! Cookie databases are files, but emptying one wholesale signs you out of
//! every site at once. This module clears the rows whose host is *not* in the
//! rule's keep-list, leaves the file in place, and first copies the untouched
//! database into quarantine so Undo restores it byte for byte.

use atp_core::{CoreError, ErrorKind};
use rusqlite::Connection;
use std::path::Path;

/// Backs up a cookie database and removes the cookies outside the keep-list.
///
/// Returns the number of rows removed. `backup_path` receives the original
/// bytes before anything is modified, so a failure after the copy still leaves
/// a recoverable original.
pub fn filter_cookie_database(
    db_path: &Path,
    keep_domains: &[String],
    backup_path: &Path,
) -> Result<usize, CoreError> {
    if keep_domains.is_empty() {
        return Err(CoreError::new(
            ErrorKind::Cleaner,
            "cleaner.cookie_filter_without_keep_list",
            false,
            "Refusing to filter cookies with an empty keep-list: every domain would be cleared.",
            None,
        ));
    }

    if let Some(parent) = backup_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            CoreError::new(
                ErrorKind::Cleaner,
                "cleaner.cookie_backup_failed",
                false,
                format!("Could not create the quarantine directory for the cookie backup: {e}"),
                None,
            )
        })?;
    }

    std::fs::copy(db_path, backup_path).map_err(|e| {
        CoreError::new(
            ErrorKind::Cleaner,
            "cleaner.cookie_backup_failed",
            false,
            format!(
                "Could not back up {} before filtering cookies: {e}",
                db_path.display()
            ),
            None,
        )
    })?;

    let conn = Connection::open(db_path).map_err(|e| {
        CoreError::new(
            ErrorKind::Cleaner,
            "cleaner.cookie_db_unreadable",
            false,
            format!(
                "Could not open the cookie database {}: {e}",
                db_path.display()
            ),
            None,
        )
    })?;

    // Keep a cookie when its host is the domain itself or any subdomain of it.
    // SQLite's LIKE treats `.` literally, so the subdomain pattern needs the
    // `%` wildcard in front.
    let placeholders = keep_domains
        .iter()
        .map(|_| "(host_key = ? OR host_key LIKE ?)")
        .collect::<Vec<_>>()
        .join(" OR ");

    let mut params: Vec<String> = Vec::with_capacity(keep_domains.len() * 2);
    for domain in keep_domains {
        let bare = domain.trim_start_matches('.');
        params.push(bare.to_string());
        params.push(format!("%.{bare}"));
    }

    let sql = format!("DELETE FROM cookies WHERE NOT ({placeholders})");
    let removed = conn
        .execute(&sql, rusqlite::params_from_iter(params.iter()))
        .map_err(|e| {
            CoreError::new(
                ErrorKind::Cleaner,
                "cleaner.cookie_filter_failed",
                false,
                format!(
                    "Could not remove out-of-scope cookies from {}: {e}",
                    db_path.display()
                ),
                None,
            )
        })?;

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a cookie database shaped like a Chromium `Cookies` file.
    fn make_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE cookies (
                creation_utc INTEGER NOT NULL,
                host_key TEXT NOT NULL,
                name TEXT NOT NULL,
                value TEXT NOT NULL,
                path TEXT NOT NULL,
                expires_utc INTEGER NOT NULL,
                is_secure INTEGER NOT NULL,
                is_httponly INTEGER NOT NULL
            );"
            .trim(),
        )
        .unwrap();

        for (host, name) in [
            ("github.com", "session"),
            ("api.github.com", "token"),
            ("google.com", "sid"),
            ("tracker.example.com", "uid"),
            ("ads.other.net", "id"),
        ] {
            conn.execute(
                "INSERT INTO cookies (creation_utc, host_key, name, value, path, expires_utc, is_secure, is_httponly)
                 VALUES (0, ?1, ?2, 'x', '/', 0, 0, 0)",
                rusqlite::params![host, name],
            )
            .unwrap();
        }
    }

    fn count_rows(path: &Path) -> usize {
        let conn = Connection::open(path).unwrap();
        conn.query_row("SELECT COUNT(*) FROM cookies", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn test_filtered_out_hosts_are_removed() {
        let dir = std::env::temp_dir().join(format!("atp_cookie_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("Cookies");
        let backup = dir.join("backup/Cookies");
        make_db(&db);

        let removed = filter_cookie_database(
            &db,
            &["github.com".to_string(), "google.com".to_string()],
            &backup,
        )
        .unwrap();

        assert_eq!(removed, 2, "two third-party cookies should go");
        assert_eq!(
            count_rows(&db),
            3,
            "github, api.github.com and google remain"
        );

        // The original is recoverable byte for byte.
        assert!(backup.exists());
        assert_eq!(count_rows(&backup), 5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_empty_keep_list_is_refused() {
        let dir = std::env::temp_dir().join(format!("atp_cookie_guard_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("Cookies");
        make_db(&db);

        let err = filter_cookie_database(&db, &[], &dir.join("backup/Cookies")).unwrap_err();
        assert_eq!(err.code, "cleaner.cookie_filter_without_keep_list");

        // Nothing was touched.
        assert_eq!(count_rows(&db), 5);
        assert!(!dir.join("backup/Cookies").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
