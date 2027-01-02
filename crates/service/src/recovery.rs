use crate::{init, transport, Connection, Result};
use rusqlite::OpenFlags;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};

fn verify(db: &Connection) -> Result<()> {
    if !(1..=crate::SCHEMA_VERSION)
        .contains(&db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?)
        || db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err("damaged_snapshot".into());
    }
    Ok(())
}

pub fn copy_store(source: &Path, destination: &Path, restore: bool) -> Result<()> {
    let input = if restore {
        "backup.sqlite"
    } else {
        "state.sqlite"
    };
    let db = Connection::open_with_flags(source.join(input), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    verify(&db)?;
    fs::DirBuilder::new().mode(0o700).create(destination)?;
    publish(&db, destination, restore)
}

fn publish(db: &Connection, destination: &Path, restore: bool) -> Result<()> {
    let _lock = transport::lock_directory(destination)?;
    for entry in fs::read_dir(destination)? {
        if entry?.file_name() != "lock" {
            return Err("destination_in_use".into());
        }
    }
    let output = if restore {
        "state.sqlite"
    } else {
        "backup.sqlite"
    };
    let staging = destination.join("staging.sqlite");
    db.execute("VACUUM INTO ?", [staging.to_str().ok_or("invalid")?])?;
    let mut copy = Connection::open(&staging)?;
    init(&mut copy)?;
    copy.execute("DELETE FROM sessions", [])?;
    crate::reliability::reset_cursor_key(&copy)?;
    verify(&copy)?;
    drop(copy);
    fs::hard_link(&staging, destination.join(output))?;
    if restore {
        transport::create_owner(&destination.join("owner"))?;
    }
    fs::remove_file(staging)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_and_its_restores_use_independent_cursor_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Connection::open(tmp.path().join("state.sqlite")).unwrap();
        init(&mut db).unwrap();
        let secret = |store: &Connection| {
            store
                .query_row("SELECT secret FROM cursor_key", [], |row| {
                    row.get::<_, Vec<u8>>(0)
                })
                .unwrap()
        };
        let backup = tmp.path().join("backup");
        copy_store(tmp.path(), &backup, false).unwrap();
        let archived = Connection::open(backup.join("backup.sqlite")).unwrap();
        assert_ne!(secret(&db), secret(&archived));
        let restored = tmp.path().join("restored");
        copy_store(&backup, &restored, true).unwrap();
        let restored = Connection::open(restored.join("state.sqlite")).unwrap();
        assert_ne!(secret(&archived), secret(&restored));
        assert_ne!(secret(&db), secret(&restored));
    }

    #[test]
    fn daemon_starting_in_new_destination_prevents_publication() {
        let mut db = Connection::open_in_memory().unwrap();
        init(&mut db).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("state");
        fs::DirBuilder::new().mode(0o700).create(&dest).unwrap();
        let lock = transport::lock_directory(&dest).unwrap();
        for (restore, output) in [(true, "state.sqlite"), (false, "backup.sqlite")] {
            assert!(publish(&db, &dest, restore).is_err());
            assert!(!dest.join(output).exists());
        }
        fs::write(dest.join("state.sqlite"), b"live state").unwrap();
        drop(lock);
        assert!(publish(&db, &dest, true).is_err());
        assert_eq!(fs::read(dest.join("state.sqlite")).unwrap(), b"live state");
    }
}
