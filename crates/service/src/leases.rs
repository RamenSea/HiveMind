use crate::{event, field, id, number, Actor, Result};
use hivemind_core::ResourceKey;
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub const SCHEMA: &str = "
CREATE TABLE leases (
    id TEXT PRIMARY KEY NOT NULL,
    project TEXT NOT NULL,
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    deadline INTEGER NOT NULL,
    UNIQUE(project, namespace, name)
);
CREATE INDEX lease_expiry ON leases(project, deadline);
CREATE INDEX lease_page ON leases(project, id);
CREATE INDEX lease_session ON leases(session);
";

pub const OPS: &[&str] = &[
    "acquire_lease",
    "renew_lease",
    "release_lease",
    "list_leases",
];

pub fn call(db: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    match op {
        "list_leases" => list(db, a, args),
        "release_lease" => {
            let lease = field(args, "lease_id", 36)?;
            let released = db.execute(
                "DELETE FROM leases WHERE id=? AND project=? AND session=? AND deadline>?",
                params![lease, a.project, a.session, a.tick],
            )?;
            if released == 0 {
                return Err("lease_lost".into());
            }
            event(db, a, "lease.released", lease)?;
            Ok(json!({"released": true}))
        }
        "acquire_lease" => acquire(db, a, args),
        "renew_lease" => renew(db, a, args),
        _ => Err("invalid".into()),
    }
}

fn deadline(tick: i64, args: &Value) -> Result<i64> {
    let ttl = number(args, "ttl_ms")?;
    if !(1..=3_600_000).contains(&ttl) {
        return Err("invalid".into());
    }
    tick.checked_add(ttl).ok_or("invalid".into())
}

fn acquire(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let deadline = deadline(a.tick, args)?;
    let resource = ResourceKey::new(field(args, "namespace", 128)?, field(args, "name", 512)?)
        .map_err(|_| "invalid")?;
    let lease = id();
    db.execute(
        "DELETE FROM leases WHERE project=? AND deadline<=?",
        params![a.project, a.tick],
    )?;
    let acquired = db.execute(
        "INSERT INTO leases(id, project, namespace, name, session, deadline)
         VALUES(?, ?, ?, ?, ?, ?) ON CONFLICT(project, namespace, name) DO NOTHING",
        params![
            lease,
            a.project,
            resource.namespace(),
            resource.name(),
            a.session,
            deadline
        ],
    )?;
    if acquired == 0 {
        return Err("busy".into());
    }
    event(db, a, "lease.acquired", &lease)?;
    Ok(json!({"lease_id":lease,"remaining_ms":deadline - a.tick}))
}

fn renew(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let deadline = deadline(a.tick, args)?;
    let lease = field(args, "lease_id", 36)?;
    let renewed = db.execute(
        "UPDATE leases SET deadline=? WHERE id=? AND project=? AND session=? AND deadline>?",
        params![deadline, lease, a.project, a.session, a.tick],
    )?;
    if renewed == 0 {
        return Err("lease_lost".into());
    }
    event(db, a, "lease.renewed", lease)?;
    Ok(json!({"lease_id":lease,"remaining_ms":deadline - a.tick}))
}

// A successful retry must not imply ownership after expiry, release or restart.
pub fn current(db: &Transaction<'_>, a: &Actor, lease: &str) -> Result<Value> {
    let deadline = db
        .query_row(
            "SELECT deadline FROM leases WHERE id=? AND project=? AND session=? AND deadline>?",
            params![lease, a.project, a.session, a.tick],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .ok_or("lease_lost")?;
    Ok(json!({"lease_id":lease,"remaining_ms":deadline-a.tick}))
}

fn list(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let after = match args.get("after") {
        None => "",
        Some(_) => field(args, "after", 36)?,
    };
    const PAGE: u16 = 32;
    let mut stmt = db.prepare(
        "SELECT l.id, l.namespace, l.name, s.agent, l.deadline
         FROM leases l JOIN sessions s ON l.session=s.id AND l.project=s.project
         WHERE l.project=? AND l.deadline>? AND l.id>? ORDER BY l.id LIMIT ?",
    )?;
    let mut rows = stmt.query(params![a.project, a.tick, after, PAGE + 1])?;
    let mut leases: Vec<Value> = Vec::new();
    let mut next = Value::Null;
    while let Some(row) = rows.next()? {
        if leases.len() == usize::from(PAGE) {
            next = leases[usize::from(PAGE) - 1]["lease_id"].clone();
            break;
        }
        leases.push(json!({
            "lease_id": row.get::<_, String>(0)?,
            "namespace": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?,
            "agent": row.get::<_, String>(3)?,
            "remaining_ms": row.get::<_, i64>(4)? - a.tick
        }));
    }
    Ok(json!({"leases": leases, "next": next}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::World;

    fn resource() -> Value {
        json!({"namespace":"tool", "name":"ios", "ttl_ms":100})
    }

    #[test]
    fn exactly_one_contender_owns_the_resource() {
        use std::sync::Barrier;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("leases.sqlite");
        World::new()
            .db
            .execute("VACUUM INTO ?", [path.to_str().unwrap()])
            .unwrap();
        let start = Barrier::new(2);
        let acquire = |who| {
            start.wait();
            let mut db = rusqlite::Connection::open(&path).unwrap();
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            let actor = crate::registry::actor(&tx, who, 1000, 1000).unwrap();
            let result = call(&tx, &actor, "acquire_lease", &resource());
            if result.is_ok() {
                tx.commit().unwrap();
            }
            result
        };
        std::thread::scope(|s| {
            let first = s.spawn(|| acquire("alice"));
            let second = acquire("bob");
            let results = [first.join().unwrap(), second];
            assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
            assert!(results.contains(&Err("busy".into())));
        });
    }

    #[test]
    fn wall_clock_changes_cannot_steal_or_extend_leases() {
        let mut w = World::new();
        w.run("alice", "acquire_lease", resource()).unwrap();
        w.now += 3_600_000;
        assert_eq!(
            w.run("bob", "acquire_lease", resource()),
            Err("busy".into())
        );
        w.advance(100);
        w.now -= 3_601_000;
        w.run("bob", "acquire_lease", resource()).unwrap();
    }

    #[test]
    fn session_revocation_and_restart_free_the_resource_immediately() {
        let mut w = World::new();
        w.run("alice", "acquire_lease", resource()).unwrap();
        w.db.execute("DELETE FROM sessions WHERE id='alice'", [])
            .unwrap();
        w.run("bob", "acquire_lease", resource()).unwrap();
        crate::init(&mut w.db).unwrap();
        w.run("alice2", "acquire_lease", resource()).unwrap();
    }

    #[test]
    fn active_lease_pages_do_not_repeat_or_drop_the_boundary() {
        let mut w = World::new();
        let mut ids = vec![];
        for n in 0..33 {
            let mut args = resource();
            args["name"] = json!(n.to_string());
            let lease = w.run("alice", "acquire_lease", args).unwrap();
            ids.push(lease["lease_id"].as_str().unwrap().to_owned());
        }
        ids.sort();
        let page = w.run("bob", "list_leases", json!({})).unwrap();
        assert_eq!(page["next"], ids[31]);
        assert_eq!(page["leases"].as_array().unwrap().len(), 32);
        let last = w
            .run("bob", "list_leases", json!({"after":page["next"]}))
            .unwrap();
        assert_eq!(last["leases"][0]["lease_id"], ids[32]);
        assert!(last["next"].is_null());
    }

    #[test]
    fn only_the_owning_session_can_mutate_a_live_lease() {
        let mut w = World::new();
        let lease = w.run("alice", "acquire_lease", resource()).unwrap();
        let args = json!({"lease_id":lease["lease_id"], "ttl_ms":200});
        for who in ["alice2", "bob", "other"] {
            assert!(w.run(who, "renew_lease", args.clone()).is_err());
            assert!(w.run(who, "release_lease", args.clone()).is_err());
        }
        w.advance(50);
        w.run("alice", "renew_lease", args.clone()).unwrap();
        w.advance(100);
        let page = w.run("bob", "list_leases", json!({})).unwrap();
        assert_eq!(page["leases"][0]["remaining_ms"], 100);
        w.run("alice", "release_lease", args).unwrap();
        w.run("bob", "acquire_lease", resource()).unwrap();
    }

    #[test]
    fn expiry_and_reacquisition_reject_stale_handles_even_for_same_session() {
        let mut w = World::new();
        let first = w.run("alice", "acquire_lease", resource()).unwrap();
        let stale = json!({"lease_id":first["lease_id"], "ttl_ms":100});
        w.advance(100);
        assert!(w.run("alice", "renew_lease", stale.clone()).is_err());
        assert!(w.run("alice", "release_lease", stale.clone()).is_err());
        assert_eq!(
            w.run("bob", "list_leases", json!({})).unwrap()["leases"],
            json!([])
        );
        let second = w.run("alice", "acquire_lease", resource()).unwrap();
        assert_ne!(first["lease_id"], second["lease_id"]);
        assert!(w.run("alice", "release_lease", stale).is_err());
        assert!(w.run("bob", "acquire_lease", resource()).is_err());
    }

    #[test]
    fn project_and_namespace_are_both_part_of_the_key() {
        let mut w = World::new();
        w.run("alice", "acquire_lease", resource()).unwrap();
        w.run("other", "acquire_lease", resource()).unwrap();
        let mut another = resource();
        another["namespace"] = json!("simulator");
        w.run("bob", "acquire_lease", another).unwrap();
        let page = w.run("other", "list_leases", json!({})).unwrap();
        assert_eq!(page["leases"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn invalid_lifetimes_cannot_pin_or_wrap_a_lease() {
        let mut w = World::new();
        for ttl in [0, -1, 3_600_001, i64::MAX] {
            let mut args = resource();
            args["ttl_ms"] = json!(ttl);
            assert!(w.run("alice", "acquire_lease", args).is_err());
        }
        w.run("bob", "acquire_lease", resource()).unwrap();
    }
}
