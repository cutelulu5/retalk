//! The only persistent profile data is the local contacts table.
use super::{ContactBook, ProfileError, Result};
use rusqlite::{Connection, OpenFlags};
use std::{fs, io, time::Duration};

impl ContactBook {
    pub(super) fn open(&self) -> Result<Connection> {
        let parent = self.0.parent().ok_or(ProfileError::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&self.0) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        // XDG_CONFIG_HOME and /tmp may themselves be symlinks. Resolve the
        // directory only, so SQLite still refuses a symlink in the last slot.
        let path = parent.canonicalize()?.join(self.0.file_name().ok_or(ProfileError::InvalidInput)?);
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_millis(100))?;
        db.execute_batch("PRAGMA secure_delete=ON; PRAGMA trusted_schema=OFF;")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS contacts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                account TEXT NOT NULL, app TEXT NOT NULL, name TEXT NOT NULL,
                prefs TEXT NOT NULL DEFAULT '{}', secret BLOB NOT NULL,
                evidence TEXT NOT NULL DEFAULT '{}',
                UNIQUE(account,app,name));",
        )?;
        Ok(db)
    }
}
