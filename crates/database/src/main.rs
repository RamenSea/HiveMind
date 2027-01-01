#![forbid(unsafe_code)]

mod cluster;
use cluster::{Cluster, Result};
use std::os::unix::process::CommandExt;
use uuid::Uuid;

const USAGE: &str = "usage: hivemind-db init | start | stop | create | list | connect ID | suspend ID | resume ID | delete ID --confirm ID";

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

    fn create(&self) -> Result<()> {
        let id = format!("hm_{}", Uuid::new_v4().simple());
        if self.sql("SELECT count(*)<32 FROM public.allocations")? != "t" {
            return Err("allocation limit reached".into());
        }
        self.sql(&format!("CREATE ROLE {id} NOLOGIN CONNECTION LIMIT 4;
            INSERT INTO public.allocations SELECT '{id}','creating',oid,NULL FROM pg_roles WHERE rolname='{id}'"))?;
        self.reconcile(&id)?;
        println!("{id}");
        Ok(())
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

fn run(args: &[String]) -> Result<()> {
    let Some(op) = args.first().map(String::as_str) else {
        return Err(USAGE.into());
    };
    let db = Cluster::open(op == "init" && args.len() == 1)?;
    match (op, &args[1..]) {
        ("init", []) => return Ok(()),
        ("start", []) => {
            db.start()?;
            return db.setup();
        }
        _ => db.verify()?,
    }
    match (op, &args[1..]) {
        ("stop", []) => db.stop(),
        ("list", []) => {
            println!(
                "{}",
                db.sql(&format!(
                    "SELECT COALESCE(json_agg(v ORDER BY id),'[]') FROM (
                        SELECT id, state, CASE WHEN state <> 'quarantine'
                            THEN pg_database_size(db_oid) END AS bytes
                        FROM ({CHECKED_ALLOCATIONS}) checked
                    ) v"
                ))?
            );
            Ok(())
        }
        ("create", []) => db.create(),
        ("connect", [id]) => {
            if db.state(allocation(id)?)? != "ready" {
                return Err("allocation unavailable".into());
            }
            let mut shell = db.psql(id, id)?;
            drop(db);
            Err(shell.exec().into())
        }
        ("suspend" | "resume", [id]) => db.change(allocation(id)?, op),
        ("delete", [id, flag, confirm]) if flag == "--confirm" && confirm == id => {
            db.change(allocation(id)?, op)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    if let Err(err) = run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("hivemind-db: {err}");
        std::process::exit(1)
    }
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
