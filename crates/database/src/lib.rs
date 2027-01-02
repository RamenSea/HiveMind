#![forbid(unsafe_code)]

mod cluster;
use cluster::{Cluster, Result};
use std::os::unix::process::CommandExt;
use uuid::Uuid;

use clap::{Arg, ArgMatches, Command};
use serde_json::{json, Value};

const CHECKED_ALLOCATIONS: &str = "
    SELECT a.id, d.oid AS db_oid,
        CASE WHEN r.oid=a.role_oid AND NOT r.rolsuper
            AND NOT r.rolcreatedb AND NOT r.rolcreaterole AND NOT r.rolreplication AND NOT r.rolbypassrls
            AND (d.oid=a.db_oid OR (d.oid IS NULL AND a.state='deleting')
                 OR (a.db_oid IS NULL AND a.state='creating' AND d.oid IS NULL))
            THEN a.state ELSE 'quarantine' END AS state
    FROM public.allocations a
    LEFT JOIN pg_roles r ON r.rolname=a.id
    LEFT JOIN pg_database d ON d.datname=a.id";

fn allocation(id: &str) -> Result<&str> {
    let suffix = id.strip_prefix("hm_").ok_or("invalid allocation")?;
    if suffix.len() != 32
        || !suffix
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("invalid allocation".into());
    }
    Ok(id)
}

impl Cluster {
    fn setup(&self) -> Result<()> {
        self.sql(
            "REVOKE ALL ON DATABASE postgres,template1,template0 FROM PUBLIC;
                  REVOKE ALL ON SCHEMA public FROM PUBLIC;
                  CREATE TABLE IF NOT EXISTS public.allocations(
                     id text PRIMARY KEY,
                     state text NOT NULL,
                     role_oid oid NOT NULL,
                     db_oid oid
                  )",
        )?;
        let pending = self.sql(
            "SELECT id FROM public.allocations WHERE state IN ('creating','suspending','deleting')",
        )?;
        for id in pending.lines() {
            self.reconcile(allocation(id)?)?;
        }
        Ok(())
    }

    fn state(&self, id: &str) -> Result<String> {
        let state = self.sql(&format!(
            "SELECT state FROM ({CHECKED_ALLOCATIONS}) v WHERE id='{id}'"
        ))?;
        match state.as_str() {
            "" => Err("unknown allocation".into()),
            "quarantine" => Err("allocation identity mismatch; owner inspection required".into()),
            _ => Ok(state),
        }
    }

    fn create(&self) -> Result<String> {
        let id = format!("hm_{}", Uuid::new_v4().simple());
        if self.sql("SELECT count(*)<32 FROM public.allocations")? != "t" {
            return Err("allocation limit reached".into());
        }
        self.sql(&format!("CREATE ROLE {id} NOLOGIN CONNECTION LIMIT 4;
            INSERT INTO public.allocations SELECT '{id}','creating',oid,NULL FROM pg_roles WHERE rolname='{id}'"))?;
        self.reconcile(&id)?;
        Ok(id)
    }

    fn reconcile(&self, id: &str) -> Result<()> {
        let state = self.state(id)?;
        match state.as_str() {
            "creating" => {
                if self.sql(&format!(
                    "SELECT db_oid IS NULL FROM public.allocations WHERE id='{id}'"
                ))? == "t"
                {
                    self.sql(&format!(
                        "CREATE DATABASE {id} ALLOW_CONNECTIONS false CONNECTION LIMIT 4"
                    ))?;
                    self.sql(&format!("UPDATE public.allocations SET db_oid=(SELECT oid FROM pg_database WHERE datname='{id}') WHERE id='{id}'"))?;
                }
                self.sql(&format!(
                    "REVOKE ALL ON DATABASE {id} FROM PUBLIC;
                    GRANT CONNECT ON DATABASE {id} TO {id};
                    ALTER DATABASE {id} ALLOW_CONNECTIONS true"
                ))?;
                self.admin(
                    id,
                    &format!(
                        "REVOKE ALL ON SCHEMA public FROM PUBLIC;
                    GRANT USAGE, CREATE ON SCHEMA public TO {id}"
                    ),
                )?;
                self.activate(id)?;
            }
            "suspending" | "deleting" => {
                let deleting = state == "deleting";
                if self.sql(&format!(
                    "SELECT EXISTS (SELECT FROM pg_database WHERE datname='{id}')"
                ))? == "t"
                {
                    self.sql(&format!(
                        "ALTER ROLE {id} NOLOGIN; ALTER DATABASE {id} ALLOW_CONNECTIONS false"
                    ))?;
                    self.sql(&format!("SELECT pg_terminate_backend(pid,3000) FROM pg_stat_activity WHERE datname='{id}'"))?;
                    if self.sql(&format!(
                        "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname='{id}')"
                    ))? != "f"
                    {
                        return Err("connections remain; retry start".into());
                    }
                    if deleting {
                        self.sql(&format!("DROP DATABASE {id}"))?;
                    }
                }
                if deleting {
                    self.sql(&format!(
                        "DROP ROLE {id}; DELETE FROM public.allocations WHERE id='{id}'"
                    ))?;
                } else {
                    self.sql(&format!(
                        "UPDATE public.allocations SET state='suspended' WHERE id='{id}'"
                    ))?;
                }
            }
            _ => return Err("unexpected allocation state".into()),
        }
        Ok(())
    }

    fn activate(&self, id: &str) -> Result<()> {
        self.sql(&format!(
            "ALTER DATABASE {id} ALLOW_CONNECTIONS true;
            ALTER ROLE {id} LOGIN; UPDATE public.allocations SET state='ready' WHERE id='{id}'"
        ))?;
        Ok(())
    }

    fn change(&self, id: &str, op: &str) -> Result<()> {
        let next = match (op, self.state(id)?.as_str()) {
            ("suspend", "ready") => "suspending",
            ("resume", "suspended") => return self.activate(id),
            ("delete", "suspended" | "ready") => "deleting",
            _ => return Err("wrong lifecycle state; inspect list and retry start".into()),
        };
        self.sql(&format!(
            "ALTER ROLE {id} NOLOGIN; ALTER DATABASE {id} ALLOW_CONNECTIONS false;
             UPDATE public.allocations SET state='{next}' WHERE id='{id}'"
        ))?;
        self.reconcile(id)
    }
}

pub fn command(name: &'static str) -> Command {
    let mut command = Command::new(name)
        .about("Manage the owner's private PostgreSQL 16 cluster")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .after_help("HIVEMIND_DB_HOME selects the cluster directory (default ~/.hivemind-pg).");
    for (op, description) in [
        ("init", "Initialize a new cluster in a new directory"),
        (
            "start",
            "Start the cluster and reconcile pending operations",
        ),
        ("stop", "Stop the cluster and disconnect clients"),
        ("list", "List allocations, states and storage use"),
        ("create", "Provision a database and role"),
        (
            "connect",
            "Open an interactive psql session as the allocation role",
        ),
        ("suspend", "Block logins and terminate active connections"),
        ("resume", "Allow logins again"),
        ("delete", "Permanently delete a database and its role"),
    ] {
        let mut sub = Command::new(op).about(description);
        if matches!(op, "connect" | "suspend" | "resume" | "delete") {
            sub = sub.arg(Arg::new("id").required(true));
        }
        if op == "delete" {
            sub = sub.arg(
                Arg::new("confirm")
                    .long("confirm")
                    .required(true)
                    .value_name("ID")
                    .help("Repeat the allocation ID to confirm deletion"),
            );
        }
        command = command.subcommand(sub);
    }
    command
}

pub fn execute(args: &ArgMatches) -> Result<Value> {
    let (op, opts) = args.subcommand().ok_or("missing database operation")?;
    let db = Cluster::open(op == "init")?;
    match op {
        "init" => return Ok(Value::Null),
        "start" => {
            db.start()?;
            db.setup()?;
            return Ok(Value::Null);
        }
        _ => db.verify()?,
    }
    match op {
        "stop" => db.stop()?,
        "list" => {
            return Ok(serde_json::from_str(&db.sql(&format!(
                "SELECT COALESCE(json_agg(v ORDER BY id),'[]') FROM (
                        SELECT id, state, CASE WHEN state <> 'quarantine'
                            THEN pg_database_size(db_oid) END AS bytes
                        FROM ({CHECKED_ALLOCATIONS}) checked
                    ) v"
            ))?)?)
        }
        "create" => return Ok(json!({"id":db.create()?})),
        "connect" | "suspend" | "resume" | "delete" => {
            let id = allocation(opts.get_one::<String>("id").ok_or("missing id")?)?;
            if op == "connect" {
                if db.state(id)? != "ready" {
                    return Err("allocation unavailable".into());
                }
                let mut shell = db.psql(id, id)?;
                drop(db);
                return Err(shell.exec().into());
            }
            if op == "delete" && opts.get_one::<String>("confirm").map(String::as_str) != Some(id) {
                return Err("confirmation must match allocation ID".into());
            }
            db.change(id, op)?;
        }
        _ => return Err("unknown database operation".into()),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_unmanaged_sql_identifiers() {
        for bad in [
            "postgres",
            "hm_",
            "hm_0123456789012345678901234567890;",
            "hm_01234567890123456789012345678901;DROP ROLE hm_owner",
        ] {
            assert!(super::allocation(bad).is_err());
        }
    }
}
