//! SQLite never opens the original pathname, backup, journal or WAL.
//! Transform a bounded, standalone image in memory before staging anything.
use crate::guard::{denied, io};
use atp_core::CoreError;
use rusqlite::{Connection, DatabaseName, serialize::OwnedData};

pub(crate) const LIMIT: u64 = 64 * 1024 * 1024;
pub(crate) fn check_image(file: &std::fs::File) -> Result<(), CoreError> {
    use std::os::unix::fs::FileExt;
    let mut header = [0; 20];
    if file.metadata().map_err(io)?.len() > LIMIT {
        return Err(denied("oversized_cookie_database"));
    }
    file.read_exact_at(&mut header, 0).map_err(io)?;
    if !header.starts_with(b"SQLite format 3\0") || header[18..20] != [1, 1] {
        return Err(denied("unsupported_cookie_database"));
    }
    Ok(())
}

#[allow(unsafe_code)]
fn sqlite_image(bytes: &[u8]) -> Result<OwnedData, CoreError> {
    // SAFETY: rusqlite 0.33 requires a sqlite3_malloc allocation. Copy exactly
    // the allocated length and transfer ownership once to OwnedData.
    unsafe {
        let p = std::ptr::NonNull::new(
            rusqlite::ffi::sqlite3_malloc64(bytes.len() as u64).cast::<u8>(),
        )
        .ok_or_else(|| denied("cookie_memory"))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.as_ptr(), bytes.len());
        Ok(OwnedData::from_raw_nonnull(p, bytes.len()))
    }
}

pub(crate) fn filter(bytes: &[u8], keep_domains: &[String]) -> Result<(Vec<u8>, usize), CoreError> {
    if keep_domains.is_empty() {
        return Err(CoreError::cleaner(
            "cleaner.cookie_filter_without_keep_list",
            "Missing cookie keep-list",
        ));
    }
    if !bytes.starts_with(b"SQLite format 3\0") || bytes.get(18..20) != Some(&[1, 1]) {
        return Err(denied("unsupported_cookie_database"));
    }
    let mut db = Connection::open_in_memory().map_err(io)?;
    db.deserialize(DatabaseName::Main, sqlite_image(bytes)?, false)
        .map_err(io)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(io)?;
    let (table, host) = if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='cookies' AND type='table')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(io)?
    {
        ("cookies", "host_key")
    } else {
        ("moz_cookies", "host")
    };
    let placeholders = keep_domains
        .iter()
        .map(|_| format!("({host} = ? OR {host} LIKE ?)"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let values = keep_domains
        .iter()
        .flat_map(|d| [d.clone(), format!("%.{d}")]);
    let count = db
        .execute(
            &format!("DELETE FROM {table} WHERE NOT ({placeholders})"),
            rusqlite::params_from_iter(values),
        )
        .map_err(io)?;
    Ok((
        db.serialize(DatabaseName::Main).map_err(io)?.to_vec(),
        count,
    ))
}
#[cfg(test)]
mod tests {
    use rusqlite::Connection;
    use std::path::Path;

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
        if !crate::isolated() {
            return;
        }
        let dir = crate::guard::home()
            .unwrap()
            .join(".config/google-chrome/Default");
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("Cookies");

        make_db(&db);

        let original = std::fs::read(&db).unwrap();
        let store = crate::QuarantineStore::default_store();
        let rule = crate::policy::TRUSTED
            .iter()
            .find(|r| r.id == "chrome-cookies")
            .unwrap();
        let m = store
            .stage_files("cookies", &[rule.observe(&db).unwrap()])
            .unwrap();
        let backup = store
            .session_files_dir("cookies")
            .join(&m.files[0].relative_path);
        let removed = m.files[0].cookies_removed;
        assert_eq!(removed, 2, "two third-party cookies should go");
        assert_eq!(
            count_rows(&db),
            3,
            "github, api.github.com and google remain"
        );

        // The original is recoverable byte for byte.
        assert!(backup.exists());
        assert_eq!(count_rows(&backup), 5);
        store.restore_session("cookies").unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), original);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_empty_keep_list_is_refused() {
        let dir = std::env::temp_dir().join(format!("atp_cookie_guard_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("Cookies");
        make_db(&db);

        let err = super::filter(&std::fs::read(&db).unwrap(), &[]).unwrap_err();
        assert_eq!(err.code, "cleaner.cookie_filter_without_keep_list");

        // Nothing was touched.
        assert_eq!(count_rows(&db), 5);
        assert!(!dir.join("backup/Cookies").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
