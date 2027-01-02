use super::*;
pub const SCHEMA:&str="
CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE members(project TEXT REFERENCES projects(id),agent TEXT,role TEXT NOT NULL,PRIMARY KEY(project,agent));
CREATE TABLE sessions(id TEXT PRIMARY KEY,project TEXT,agent TEXT,digest BLOB UNIQUE,FOREIGN KEY(project,agent) REFERENCES members(project,agent) ON DELETE CASCADE);";
pub const MIGRATION: &str = "
CREATE TABLE temporary_sessions(
    session TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL
);";

pub fn expire(tx: &Transaction<'_>, now: i64) -> Result<()> {
    tx.execute("DELETE FROM sessions WHERE id IN (SELECT session FROM temporary_sessions WHERE expires<=?)",[now])?;
    Ok(())
}

pub fn actor(tx: &Transaction<'_>, token: &str, now: i64, tick: i64) -> Result<Actor> {
    tx.query_row("SELECT project,agent,id,role FROM sessions JOIN members USING(project,agent) WHERE digest=?",[digest(token)],|r|Ok(Actor{project:r.get(0)?,agent:r.get(1)?,session:r.get(2)?,role:r.get(3)?,now,tick})).optional()?.ok_or("denied".into())
}
fn pairs(tx: &Transaction<'_>, sql: &str, p: &str, keys: [&str; 2]) -> Result<Vec<Value>> {
    let mut stmt = tx.prepare(sql)?;
    let rows = stmt.query_map([p], |r| {
        Ok(json!({(keys[0]):r.get::<_,String>(0)?,(keys[1]):r.get::<_,String>(1)?}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
pub fn admin(tx: &Transaction<'_>, op: &str, args: &Value, now: i64, tick: i64) -> Result<Value> {
    if op == "projects" {
        return Ok(json!(pairs(
            tx,
            "SELECT id,name FROM projects WHERE id<>? ORDER BY name,id LIMIT 200",
            "",
            ["id", "name"]
        )?));
    }
    let p = if op == "create_project" {
        id()
    } else {
        field(args, "project", 36)?.to_string()
    };
    if op != "create_project"
        && !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)",
            [&p],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("not_found".into());
    }
    let (out, reference) = match op {
        "create_project" => {
            if tx.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))? >= 200 {
                return Err("capacity".into());
            }
            let name = field(args, "name", 128)?;
            tx.execute("INSERT INTO projects VALUES(?,?)", [&p, name])?;
            (json!({"id":p}), p.clone())
        }
        "overview" => {
            let a = Actor {
                project: p.clone(),
                agent: "owner".into(),
                session: String::new(),
                role: "owner".into(),
                now,
                tick,
            };
            let mut opts = json!({"limit":3});
            if let Some(q) = args.get("query") {
                opts["query"] = q.clone()
            }
            let members = pairs(
                tx,
                "SELECT agent,role FROM members WHERE project=? ORDER BY agent",
                &p,
                ["agent", "role"],
            )?;
            let sessions = pairs(
                tx,
                "SELECT id,agent FROM sessions WHERE project=? ORDER BY agent,id",
                &p,
                ["id", "agent"],
            )?;
            let mut view = json!({
                "members":members,
                "sessions":sessions,
                "messages":messages::overview(tx,&p)?,
                "leases":leases::call(tx,&a,"list_leases",&json!({}))?["leases"],
                "events":history::page(tx,&a,&json!({}),true)?["events"],
                "memories":memory::call(tx,&a,"search_project_memory",&opts)?["items"]
            });
            let mut truncated = Vec::new();
            for key in ["messages", "leases", "events", "memories"] {
                let rows = view[key].as_array_mut().ok_or("storage")?;
                let mut remaining = 48 * 1024;
                for (index, row) in rows.iter().enumerate() {
                    let bytes = row.to_string().len() + 1;
                    if bytes > remaining {
                        rows.truncate(index);
                        truncated.push(key);
                        break;
                    }
                    remaining -= bytes;
                }
            }
            view["truncated"] = json!(truncated);
            return Ok(view);
        }
        "enroll" => {
            let agent = field(args, "agent", 128)?;
            if agent == "owner"
                || !agent
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            {
                return Err("invalid".into());
            }
            if tx.query_row(
                "SELECT count(*) FROM members WHERE project=? AND agent<>?",
                [&p, agent],
                |r| r.get::<_, i64>(0),
            )? >= 100
            {
                return Err("capacity".into());
            }
            let role = field(args, "role", 16)?;
            if !matches!(role, "member" | "coordinator") {
                return Err("invalid".into());
            }
            tx.execute("INSERT INTO members VALUES(?,?,?) ON CONFLICT(project,agent) DO UPDATE SET role=excluded.role",[&p,agent,role])?;
            (json!({"agent":agent}), agent.to_owned())
        }
        "grant" => {
            let agent = field(args, "agent", 128)?;
            if tx.query_row("SELECT count(*) FROM sessions WHERE project=?", [&p], |r| {
                r.get::<_, i64>(0)
            })? >= 100
            {
                return Err("capacity".into());
            }
            let session = id();
            let token = format!("session-{}{}", id(), id());
            tx.execute(
                "INSERT INTO sessions VALUES(?,?,?,?)",
                params![session, p, agent, digest(&token)],
            )?;
            if args["temporary"] == true {
                tx.execute(
                    "INSERT INTO temporary_sessions VALUES(?,?)",
                    params![session, now + 86_400_000],
                )?;
            }
            (json!({"session":session,"token":token}), session)
        }
        "revoke" => {
            let session = field(args, "session", 36)?;
            if tx.execute(
                "DELETE FROM sessions WHERE project=? AND id=?",
                [&p, session],
            )? == 0
            {
                return Err("not_found".into());
            }
            (json!({"revoked":true}), session.to_owned())
        }
        "remove_member" => {
            let agent = field(args, "agent", 128)?;
            if tx.execute(
                "DELETE FROM members WHERE project=? AND agent=?",
                [&p, agent],
            )? == 0
            {
                return Err("not_found".into());
            }
            (json!({"removed":true}), agent.to_owned())
        }
        _ => return Err("denied".into()),
    };
    tx.execute(
        "INSERT INTO events(id,project,agent,kind,reference,created) VALUES(?,?,'owner',?,?,?)",
        params![id(), p, op, reference, now],
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_launch_cascades_while_other_sessions_remain() {
        let mut w = test_support::World::new();
        let tx = w.db.transaction().unwrap();
        let grant = admin(
            &tx,
            "grant",
            &json!({"project":"p","agent":"alice","temporary":true}),
            0,
            0,
        )
        .unwrap();
        let token = grant["token"].as_str().unwrap();
        let launched = actor(&tx, token, 0, 0).unwrap();
        leases::call(
            &tx,
            &launched,
            "acquire_lease",
            &json!({"namespace":"ci","name":"agent","ttl_ms":100}),
        )
        .unwrap();
        expire(&tx, 86_399_999).unwrap();
        assert!(actor(&tx, token, 86_399_999, 0).is_ok());
        expire(&tx, 86_400_000).unwrap();
        assert!(actor(&tx, token, 86_400_000, 0).is_err());
        let permanent = actor(&tx, "alice", 86_400_000, 0).unwrap();
        assert_eq!(
            leases::call(&tx, &permanent, "list_leases", &json!({})).unwrap()["leases"],
            json!([])
        );
    }

    #[test]
    fn large_escaped_activity_keeps_owner_controls_available() {
        let mut world = test_support::World::new();
        for n in 0..32 {
            world.run("alice", "acquire_lease", json!({
                "namespace":"\u{1}".repeat(128), "name":format!("{n:02}{}", "\u{1}".repeat(510)), "ttl_ms":5000
            })).unwrap();
        }
        for _ in 0..3 {
            world
                .run(
                    "alice",
                    "create_memory",
                    json!({
                        "category":"fact", "title":"title", "body":"x".repeat(8000)
                    }),
                )
                .unwrap();
        }
        for n in 0..10 {
            world
                .run(
                    "alice",
                    "record_project_event",
                    json!({
                        "kind":"activity", "summary":"\u{1}".repeat(2048), "retry_key":n.to_string()
                    }),
                )
                .unwrap();
        }
        let tx = world.db.transaction().unwrap();
        let view = admin(&tx, "overview", &json!({"project":"p"}), 1000, 1000).unwrap();
        assert!(json!({"result":view}).to_string().len() < 256 * 1024);
        assert_eq!(view["members"].as_array().unwrap().len(), 2);
        assert_eq!(view["sessions"].as_array().unwrap().len(), 3);
        assert_eq!(view["truncated"], json!(["leases", "events"]));
        assert_eq!(view["events"][0]["summary"], "\u{1}".repeat(2048));
    }
}
