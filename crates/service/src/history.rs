use super::*;

pub const SCHEMA: &str = "
CREATE TABLE events(
    id TEXT PRIMARY KEY NOT NULL,
    project TEXT NOT NULL REFERENCES projects(id),
    seq INTEGER,
    agent TEXT NOT NULL,
    session TEXT,
    kind TEXT NOT NULL,
    reference TEXT,
    summary TEXT,
    retry TEXT,
    created INTEGER NOT NULL,
    UNIQUE(project,agent,retry),
    UNIQUE(project,seq)
);
CREATE TRIGGER event_sequence AFTER INSERT ON events
BEGIN
    UPDATE events
    SET seq=(SELECT COALESCE(MAX(seq),0)+1 FROM events WHERE project=NEW.project)
    WHERE id=NEW.id;
END;
";

pub fn call(tx: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    match op {
        "record_project_event" => {
            let kind = field(args, "kind", 32)?;
            if !matches!(kind, "decision" | "milestone" | "handoff" | "activity") {
                return Err("invalid".into());
            }
            let key = field(args, "retry_key", 128)?;
            let summary = field(args, "summary", 2048)?;
            let existing = tx
                .query_row(
                    "SELECT id,kind,summary FROM events WHERE project=? AND agent=? AND retry=?",
                    params![a.project, a.agent, key],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((id, k, s)) = existing {
                if k != kind || s != summary {
                    return Err("conflict".into());
                }
                return Ok(json!({"id":id}));
            }
            let id = id();
            tx.execute(
                "INSERT INTO events(id,project,agent,session,kind,summary,retry,created)
                 VALUES(?,?,?,?,?,?,?,?)",
                params![id, a.project, a.agent, a.session, kind, summary, key, a.now],
            )?;
            Ok(json!({"id":id}))
        }
        "get_project_history" => page(tx, a, args, false),
        "get_project_context" => {
            let mut opts = json!({"limit":2});
            if let Some(q) = args.get("query") {
                opts["query"] = q.clone();
            }
            let memories = memory::call(tx, a, "search_project_memory", &opts)?;
            let history = page(tx, a, &json!({"limit":5}), true)?;
            Ok(json!({"memories":memories["items"],"events":history["events"]}))
        }
        _ => Err("unknown_operation".into()),
    }
}
pub fn page(tx: &Transaction<'_>, a: &Actor, args: &Value, recent: bool) -> Result<Value> {
    let after = args
        .get("after")
        .map(|_| number(args, "after"))
        .transpose()?
        .unwrap_or(0);
    let limit = args
        .get("limit")
        .map(|_| number(args, "limit"))
        .transpose()?
        .unwrap_or(10);
    if after < 0 || !(1..=16).contains(&limit) {
        return Err("invalid".into());
    }
    let filter = |k| args.get(k).map(|_| field(args, k, 128)).transpose();
    let order = if recent { "DESC" } else { "ASC" };
    let mut stmt = tx.prepare(&format!(
        "SELECT seq,id,agent,session,kind,reference,summary,created
         FROM events
         WHERE project=?1 AND seq>?2
           AND (?3 IS NULL OR kind=?3)
           AND (?4 IS NULL OR agent=?4)
         ORDER BY seq {order} LIMIT ?5"
    ))?;
    let rows = stmt
        .query_map(
            params![a.project, after, filter("kind")?, filter("agent")?, limit],
            |r| {
                let text = |i: usize| r.get::<_, Option<String>>(i);
                Ok(json!({
                    "seq":r.get::<_,i64>(0)?,
                    "id":text(1)?,
                    "agent":text(2)?,
                    "session":text(3)?,
                    "kind":text(4)?,
                    "reference":text(5)?,
                    "summary":text(6)?,
                    "created":r.get::<_,i64>(7)?
                }))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = rows
        .last()
        .map(|r| r["seq"].clone())
        .unwrap_or(json!(after));
    Ok(json!({"next":next,"events":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_and_cursor_scope() {
        let mut w = test_support::World::new();
        let mut data = json!({"kind":"activity","summary":"handoff","retry_key":"a"});
        let op = "record_project_event";
        let first = w.run("alice", op, data.clone()).unwrap();
        assert_eq!(w.run("alice2", op, data.clone()).unwrap(), first);
        assert_ne!(w.run("other", op, data.clone()).unwrap(), first);
        data["summary"] = json!("changed");
        assert!(w.run("alice", op, data.clone()).is_err());
        let second = w.run("bob", op, data).unwrap();
        let page = w
            .run("alice", "get_project_history", json!({"limit":1}))
            .unwrap();
        assert_eq!(page["events"][0]["id"], first["id"]);
        let tail = w
            .run(
                "alice",
                "get_project_history",
                json!({"after":page["next"]}),
            )
            .unwrap();
        assert_eq!(tail["events"][0]["id"], second["id"]);
        assert_eq!(tail["events"][0]["seq"], 2);
        assert_eq!(tail["next"], 2);
        assert_eq!(tail["events"].as_array().unwrap().len(), 1);
    }
}
