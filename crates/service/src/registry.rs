use super::*;
pub const SCHEMA:&str="
CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE members(project TEXT REFERENCES projects(id),agent TEXT,role TEXT NOT NULL,PRIMARY KEY(project,agent));
CREATE TABLE sessions(id TEXT PRIMARY KEY,project TEXT,agent TEXT,digest BLOB UNIQUE,FOREIGN KEY(project,agent) REFERENCES members(project,agent) ON DELETE CASCADE);";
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
            return Ok(json!({
            "members":pairs(tx,"SELECT agent,role FROM members WHERE project=? ORDER BY agent LIMIT 100",&p,["agent","role"])?,
            "sessions":pairs(tx,"SELECT id,agent FROM sessions WHERE project=? ORDER BY agent,id LIMIT 100",&p,["id","agent"])?,
            "messages":messages::overview(tx,&p)?,
            "leases":leases::call(tx,&a,"list_leases",&json!({}))?["leases"],
            "events":history::page(tx,&a,&json!({}),true)?["events"],
            "memories":memory::call(tx,&a,"search_project_memory",&opts)?["items"]
            }));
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
