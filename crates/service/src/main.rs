#![forbid(unsafe_code)]
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

mod brief;
mod cli;
mod directory;
mod history;
mod https;
mod leases;
mod mcp;
mod memory;
mod messages;
mod oauth;
mod operations;
mod recovery;
mod registry;
pub(crate) mod reliability;
#[cfg(test)]
mod test_support;
mod transport;

#[derive(Debug, PartialEq)]
struct Error(&'static str);
impl From<&'static str> for Error {
    fn from(s: &'static str) -> Self {
        Self(s)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self("storage")
    }
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self("io")
    }
}
type Result<T> = std::result::Result<T, Error>;
fn field<'a>(v: &'a Value, k: &str, max: usize) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.contains('\0'))
        .ok_or("invalid".into())
}
fn number(v: &Value, k: &str) -> Result<i64> {
    v[k].as_i64().ok_or("invalid".into())
}
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token).to_vec()
}
struct Actor {
    project: String,
    agent: String,
    session: String,
    role: String,
    now: i64,
    tick: i64,
}
fn event(db: &Transaction<'_>, a: &Actor, kind: &str, reference: &str) -> Result<()> {
    db.execute(
        "INSERT INTO events(id,project,agent,session,kind,reference,created) VALUES(?,?,?,?,?,?,?)",
        params![id(), a.project, a.agent, a.session, kind, reference, a.now],
    )?;
    Ok(())
}
const SCHEMA_VERSION: i64 = 3;

fn initial_schema(tx: &Transaction<'_>) -> Result<()> {
    for schema in [
        registry::SCHEMA,
        history::SCHEMA,
        messages::SCHEMA,
        memory::SCHEMA,
        leases::SCHEMA,
    ] {
        tx.execute_batch(schema)?;
    }
    tx.pragma_update(None, "user_version", 1)?;
    Ok(())
}

fn init(db: &mut Connection) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    let tx = db.transaction()?;
    let version = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if !(0..=SCHEMA_VERSION).contains(&version) {
        return Err("schema".into());
    }
    if version == 0 {
        initial_schema(&tx)?;
    }
    if version < 2 {
        tx.execute_batch(directory::SCHEMA)?;
        tx.pragma_update(None, "user_version", 2)?;
    }
    if version < 3 {
        tx.execute_batch(messages::MIGRATION)?;
        tx.execute_batch(registry::MIGRATION)?;
        reliability::migrate(&tx)?;
        tx.pragma_update(None, "user_version", 3)?;
    }
    tx.execute("DELETE FROM leases", [])?;
    tx.commit()?;
    Ok(())
}
fn domain(tx: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    if op == "session_status" {
        Ok(json!({"session":a.session,"project":a.project,"agent":a.agent,"role":a.role}))
    } else if messages::OPS.contains(&op) {
        messages::call(tx, a, op, args)
    } else if directory::OPS.contains(&op) {
        directory::call(tx, a, op, args)
    } else if memory::OPS.contains(&op) {
        memory::call(tx, a, op, args)
    } else if leases::OPS.contains(&op) {
        leases::call(tx, a, op, args)
    } else {
        history::call(tx, a, op, args)
    }
}
fn main() -> std::process::ExitCode {
    cli::run()
}
