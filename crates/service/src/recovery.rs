use crate::{init, Connection, Result};
use rusqlite::OpenFlags;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};

fn verify(db: &Connection) -> Result<()> {
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1
        || db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err("damaged_snapshot".into());
    }
    Ok(())
}

pub fn copy_store(source: &Path, destination: &Path, restore: bool) -> Result<()> {
    let (input, output) = if restore {
        ("backup.sqlite", "state.sqlite")
    } else {
        ("state.sqlite", "backup.sqlite")
    };
    let db = Connection::open_with_flags(source.join(input), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    verify(&db)?;
    fs::DirBuilder::new().mode(0o700).create(destination)?;
    let staging = destination.join("staging.sqlite");
    db.execute("VACUUM INTO ?", [staging.to_str().ok_or("invalid")?])?;
    let mut copy = Connection::open(&staging)?;
    init(&mut copy)?;
    copy.execute("DELETE FROM sessions", [])?;
    verify(&copy)?;
    drop(copy);
    fs::rename(staging, destination.join(output))?;
    Ok(())
}
