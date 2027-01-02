use crate::{event, field, id, number, Actor, Result};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub const OPS: &[&str] = &[
    "create_memory",
    "get_memory",
    "update_memory",
    "archive_memory",
    "search_project_memory",
];

pub const SCHEMA: &str = "
CREATE TABLE memory_revisions(
    search_id INTEGER PRIMARY KEY,
    seq INTEGER NOT NULL,
    project TEXT NOT NULL REFERENCES projects(id),
    id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    record TEXT NOT NULL,
    UNIQUE(project,id,revision)
);
CREATE UNIQUE INDEX memory_cursor ON memory_revisions(project,seq);
CREATE VIRTUAL TABLE memory_search USING fts5(title,body,tags);
";

const EDITABLE: &[&str] = &[
    "category",
    "title",
    "body",
    "tags",
    "sources",
    "event_ids",
    "review_at",
];

fn category(args: &Value) -> Result<&str> {
    match field(args, "category", 32)? {
        value @ ("decision" | "convention" | "preference" | "fact" | "task_context" | "handoff"
        | "lesson") => Ok(value),
        _ => Err("invalid".into()),
    }
}

fn validate(db: &Transaction<'_>, a: &Actor, record: &Value) -> Result<()> {
    category(record)?;
    field(record, "title", 256)?;
    field(record, "body", 8192)?;
    if !record["review_at"].is_null() {
        number(record, "review_at")?;
    }
    for (key, max) in [("tags", 64), ("sources", 512), ("event_ids", 64)] {
        let entries = record[key]
            .as_array()
            .filter(|v| v.len() <= 16)
            .ok_or("invalid")?;
        for item in entries {
            let text = item
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.contains('\0'))
                .ok_or("invalid")?;
            if key == "event_ids"
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE project=? AND id=?)",
                    params![a.project, text],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err("invalid".into());
            }
        }
    }
    Ok(())
}

fn decode(record: &str) -> Result<Value> {
    serde_json::from_str(record).map_err(|_| "storage".into())
}

fn load(db: &Transaction<'_>, a: &Actor, key: &str, revision: Option<i64>) -> Result<(i64, Value)> {
    let (search_id, record): (i64, String) = db
        .query_row(
            "SELECT search_id,record FROM memory_revisions
         WHERE project=?1 AND id=?2 AND (?3 IS NULL OR revision=?3)
         ORDER BY revision DESC LIMIT 1",
            params![a.project, key, revision],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or("not_found")?;
    Ok((search_id, decode(&record)?))
}

fn search(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let query = args
        .get("query")
        .map(|_| field(args, "query", 256))
        .transpose()?
        .map(|text| format!("\"{}\"", text.replace('"', "\"\"")));
    let tag = args
        .get("tag")
        .map(|_| field(args, "tag", 64))
        .transpose()?;
    let kind = args.get("category").map(|_| category(args)).transpose()?;
    let before = args
        .get("before")
        .map(|_| number(args, "before"))
        .transpose()?
        .unwrap_or(i64::MAX);
    let limit = args
        .get("limit")
        .map(|_| number(args, "limit"))
        .transpose()?
        .unwrap_or(5);
    if !(1..=10).contains(&limit) || before < 1 {
        return Err("invalid".into());
    }
    let mut stmt = db.prepare(
        "SELECT seq,record FROM memory_revisions
         JOIN memory_search ON memory_search.rowid=search_id
         WHERE project=?1 AND seq<?2
           AND (?3 IS NULL OR search_id IN (SELECT rowid FROM memory_search WHERE memory_search MATCH ?3))
           AND (?4 IS NULL OR json_extract(record,'$.category')=?4)
           AND (?5 IS NULL OR EXISTS(SELECT 1 FROM json_each(record,'$.tags') WHERE value=?5))
         ORDER BY seq DESC LIMIT ?6",
    )?;
    let mut rows = stmt.query(params![a.project, before, query, kind, tag, limit + 1])?;
    let mut items = Vec::new();
    let mut cursor = None;
    while let Some(row) = rows.next()? {
        if items.len() == limit as usize {
            return Ok(json!({"items":items,"next_before":cursor}));
        }
        cursor = Some(row.get::<_, i64>(0)?);
        items.push(decode(&row.get::<_, String>(1)?)?);
    }
    Ok(json!({"items":items,"next_before":null}))
}

pub fn authorize_edit(a: &Actor, record: &Value) -> Result<()> {
    if record["author"] != a.agent && a.role != "coordinator" {
        return Err("denied".into());
    }
    Ok(())
}

pub fn call(db: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    if op == "search_project_memory" {
        return search(db, a, args);
    }
    if op == "get_memory" {
        let revision = args
            .get("revision")
            .map(|_| number(args, "revision"))
            .transpose()?;
        return Ok(load(db, a, field(args, "id", 64)?, revision)?.1);
    }
    let fields = args.as_object().ok_or("invalid")?;
    for key in fields.keys() {
        let allowed = match op {
            "create_memory" => EDITABLE.contains(&key.as_str()),
            "update_memory" => {
                matches!(key.as_str(), "id" | "expected_revision")
                    || EDITABLE.contains(&key.as_str())
            }
            "archive_memory" => {
                matches!(key.as_str(), "id" | "expected_revision" | "superseded_by")
            }
            _ => false,
        };
        if !allowed {
            return Err("invalid".into());
        }
    }
    let (key, revision, mut record) = if op == "create_memory" {
        (
            id(),
            1,
            json!({
                "project":a.project, "author":a.agent, "session":a.session,
                "created":a.now, "status":"active", "visibility":"project",
                "tags":[], "sources":[], "event_ids":[]
            }),
        )
    } else {
        let key = field(args, "id", 64)?;
        let expected = number(args, "expected_revision")?;
        let (search_id, mut record) = load(db, a, key, None)?;
        authorize_edit(a, &record)?;
        if record["revision"] != expected || record["status"] != "active" {
            return Err("conflict".into());
        }
        if op == "archive_memory" {
            if let Some(target) = args.get("superseded_by") {
                let replacement = field(args, "superseded_by", 64)?;
                if replacement == key || load(db, a, replacement, None)?.1["status"] != "active" {
                    return Err("invalid".into());
                }
                record["status"] = json!("superseded");
                record["superseded_by"] = target.clone();
            } else {
                record["status"] = json!("archived");
            }
        } else if op != "update_memory" || fields.len() == 2 {
            return Err("invalid".into());
        }
        db.execute("DELETE FROM memory_search WHERE rowid=?", [search_id])?;
        (key.to_owned(), expected + 1, record)
    };
    for name in EDITABLE {
        if let Some(value) = args.get(*name) {
            record[*name] = value.clone();
        }
    }
    record["id"] = json!(key);
    record["revision"] = json!(revision);
    record["editor"] = json!(a.agent);
    record["editor_session"] = json!(a.session);
    record["modified"] = json!(a.now);
    validate(db, a, &record)?;
    let serialized = record.to_string();
    if record["status"] == "active" && serialized.len() > 16 * 1024 {
        return Err("invalid".into());
    }
    db.execute(
        "INSERT INTO memory_revisions(project,id,revision,record,seq)
         SELECT ?1,?2,?3,?4,COALESCE(MAX(seq),0)+1 FROM memory_revisions WHERE project=?1",
        params![a.project, key, revision, serialized],
    )?;
    if record["status"] == "active" {
        db.execute(
            "INSERT INTO memory_search(rowid,title,body,tags) VALUES(?,?,?,?)",
            params![
                db.last_insert_rowid(),
                record["title"].as_str(),
                record["body"].as_str(),
                record["tags"].to_string()
            ],
        )?;
    }
    event(db, a, op, &format!("{key}:{revision}"))?;
    Ok(record)
}

#[cfg(test)]
mod tests {
    use crate::test_support::World;
    use serde_json::{json, Value};

    fn handoff() -> Value {
        json!({"title":"Release", "body":"Verify staging", "category":"handoff", "tags":["ops"]})
    }

    #[test]
    fn competing_edits_preserve_author_and_previous_revision() {
        let mut w = World::new();
        let original = w.run("bob", "create_memory", handoff()).unwrap();
        let edit = json!({"id":original["id"],"expected_revision":1,"body":"Publish release"});
        let saved = w.run("alice", "update_memory", edit.clone()).unwrap();
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["author"], original["author"]);
        assert_eq!(saved["session"], original["session"]);
        assert_ne!(saved["editor_session"], original["session"]);
        assert!(w.run("bob", "update_memory", edit).is_err());
        let prior = w
            .run(
                "alice",
                "get_memory",
                json!({"id":saved["id"],"revision":1}),
            )
            .unwrap();
        assert_eq!(prior, original);
        assert_eq!(
            w.run("bob", "get_memory", json!({"id":saved["id"]}))
                .unwrap(),
            saved
        );
    }

    #[test]
    fn search_indexes_only_active_current_revisions() {
        let mut w = World::new();
        let original = w.run("alice", "create_memory", handoff()).unwrap();
        let id = &original["id"];
        let query = json!({"query":"staging","tag":"ops","category":"handoff"});
        assert_eq!(
            w.run("bob", "search_project_memory", query.clone())
                .unwrap()["items"],
            json!([original])
        );
        assert!(w
            .run(
                "alice",
                "update_memory",
                json!({"id":id,"expected_revision":1,"event_ids":["missing"]})
            )
            .is_err());
        assert_eq!(
            w.run("bob", "search_project_memory", query.clone())
                .unwrap()["items"],
            json!([original])
        );
        let saved = w
            .run(
                "alice",
                "update_memory",
                json!({"id":id,"expected_revision":1,"body":"Deploy now"}),
            )
            .unwrap();
        assert_eq!(
            w.run("bob", "search_project_memory", query).unwrap()["items"],
            json!([])
        );
        assert_eq!(
            w.run("bob", "search_project_memory", json!({"query":"deploy"}))
                .unwrap()["items"],
            json!([saved])
        );
        assert_eq!(
            w.run("bob", "search_project_memory", json!({"tag":"dev"}))
                .unwrap()["items"],
            json!([])
        );
        w.run(
            "alice",
            "archive_memory",
            json!({"id":id,"expected_revision":2}),
        )
        .unwrap();
        assert_eq!(
            w.run("bob", "search_project_memory", json!({})).unwrap()["items"],
            json!([])
        );
        assert_eq!(
            w.run("bob", "get_memory", json!({"id":id})).unwrap()["status"],
            "archived"
        );
    }

    #[test]
    fn shared_memory_cannot_be_made_private_or_changed_by_unrelated_members() {
        let mut w = World::new();
        let mut private = handoff();
        private["visibility"] = json!("private");
        assert!(w.run("alice", "create_memory", private).is_err());
        let entry = w.run("alice", "create_memory", handoff()).unwrap();
        let foreign = w.run("other", "create_memory", handoff()).unwrap();
        let id = &entry["id"];
        assert!(w.run("other", "get_memory", json!({"id":id})).is_err());
        assert_eq!(
            w.run("other", "search_project_memory", json!({"query":"staging"}))
                .unwrap()["items"],
            json!([foreign])
        );
        assert!(w
            .run(
                "bob",
                "archive_memory",
                json!({"id":id,"expected_revision":1})
            )
            .is_err());
        assert!(w
            .run(
                "alice",
                "archive_memory",
                json!({"id":id,"expected_revision":1,"superseded_by":foreign["id"]})
            )
            .is_err());
        let replacement = w.run("alice", "create_memory", handoff()).unwrap();
        let page = w
            .run("alice", "search_project_memory", json!({"limit":1}))
            .unwrap();
        assert_eq!(page["items"], json!([replacement]));
        assert_eq!(page["next_before"], 2);
        let next = w
            .run(
                "alice",
                "search_project_memory",
                json!({"before":page["next_before"],"limit":1}),
            )
            .unwrap();
        assert_eq!(next, json!({"items":[entry],"next_before":null}));
        let archived = w
            .run(
                "alice",
                "archive_memory",
                json!({"id":id,"expected_revision":1,"superseded_by":replacement["id"]}),
            )
            .unwrap();
        assert_eq!(archived["status"], "superseded");
        assert_eq!(archived["superseded_by"], replacement["id"]);
    }
}
