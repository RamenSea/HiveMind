use crate::{event, field, id, number, Actor, Result};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub const SCHEMA: &str = "
CREATE TABLE messages (
    project TEXT NOT NULL REFERENCES projects(id),
    recipient TEXT NOT NULL,
    seq INTEGER NOT NULL,
    id TEXT NOT NULL UNIQUE,
    sender TEXT NOT NULL,
    retry TEXT NOT NULL,
    correlation TEXT,
    body TEXT NOT NULL,
    created INTEGER NOT NULL,
    acknowledged INTEGER,
    PRIMARY KEY(project, recipient, seq),
    UNIQUE(project, sender, retry)
);
CREATE INDEX pending_messages ON messages(project, recipient, seq) WHERE acknowledged IS NULL;
CREATE INDEX recent_messages ON messages(project, created, id);
";

pub const MIGRATION: &str = "
ALTER TABLE messages ADD COLUMN reply_to TEXT REFERENCES messages(id);
ALTER TABLE messages ADD COLUMN memory_ref TEXT;
";

pub const OPS: &[&str] = &[
    "read_message",
    "reply_message",
    "send_message",
    "inbox",
    "ack_message",
];

pub fn call(db: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    match op {
        "read_message" => read(db, a, field(args, "id", 128)?),
        "send_message" | "reply_message" => send(db, a, args, op == "reply_message"),
        "inbox" => inbox(db, a, args),
        "ack_message" => acknowledge(db, a, field(args, "id", 128)?),
        _ => Err("invalid".into()),
    }
}

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "seq":row.get::<_,i64>("seq")?,
        "id":row.get::<_,String>("id")?,
        "sender":row.get::<_,String>("sender")?,
        "body":row.get::<_,String>("body")?,
        "correlation_id":row.get::<_,Option<String>>("correlation")?,
        "created":row.get::<_,i64>("created")?,
        "acknowledged":row.get::<_,Option<i64>>("acknowledged")?,
        "reply_to":row.get::<_,Option<String>>("reply_to")?,
        "ref":row.get::<_,Option<String>>("memory_ref")?
    }))
}

fn read(db: &Transaction<'_>, a: &Actor, id: &str) -> Result<Value> {
    db.query_row(
        "SELECT * FROM messages WHERE project=? AND recipient=? AND id=?",
        params![a.project, a.agent, id],
        decode,
    )
    .optional()?
    .ok_or("not_found".into())
}

fn send(db: &Transaction<'_>, a: &Actor, args: &Value, reply: bool) -> Result<Value> {
    let body = field(args, "body", 4096)?;
    let key = field(args, "retry_key", 128)?;
    let reference = args
        .get("ref")
        .map(|_| field(args, "ref", 96))
        .transpose()?;
    let parent;
    let (recipient, correlation, reply_to, retry) = if reply {
        if args.get("recipient").is_some() || args.get("correlation_id").is_some() {
            return Err("invalid".into());
        }
        let id = field(args, "id", 128)?;
        parent = read(db, a, id)?;
        // A raw send key cannot contain NUL, including keys predating replies.
        (
            field(&parent, "sender", 128)?,
            Some(parent["correlation_id"].as_str().unwrap_or(id)),
            Some(id),
            format!("\0{key}"),
        )
    } else {
        (
            field(args, "recipient", 128)?,
            args.get("correlation_id")
                .map(|_| field(args, "correlation_id", 128))
                .transpose()?,
            None,
            key.to_owned(),
        )
    };

    let prior = db
        .query_row(
            "SELECT id, recipient=?4 AND body=?5 AND correlation IS ?6 AND reply_to IS ?7 AND memory_ref IS ?8
         FROM messages WHERE project=?1 AND sender=?2 AND retry=?3",
            params![a.project, a.agent, retry, recipient, body, correlation,reply_to,reference],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?;
    if let Some((original, same)) = prior {
        return if same {
            Ok(json!({"id":original}))
        } else {
            Err("conflict".into())
        };
    }

    if let Some(reference) = reference {
        let (memory, rev) = reference.split_once('@').ok_or("invalid")?;
        let revision = rev.parse::<i64>().map_err(|_| "invalid")?;
        if revision < 1 || revision.to_string() != rev {
            return Err("invalid".into());
        }
        crate::memory::call(
            db,
            a,
            "get_memory",
            &json!({"id":memory,"revision":revision}),
        )?;
    }

    let message = id();
    let inserted = db.execute(
        "INSERT INTO messages(project,recipient,seq,id,sender,retry,correlation,body,created,reply_to,memory_ref)
         SELECT ?1,?2,(SELECT coalesce(max(seq),0)+1 FROM messages WHERE project=?1 AND recipient=?2),
                ?3,?4,?5,?6,?7,?8,?9,?10 FROM members WHERE project=?1 AND agent=?2",
        params![a.project,recipient,message,a.agent,retry,correlation,body,a.now,reply_to,reference],
    )?;
    if inserted == 0 {
        return Err("not_found".into());
    }
    event(db, a, "message.sent", &message)?;
    Ok(json!({"id":message}))
}

fn inbox(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let after = args
        .get("after")
        .map(|_| number(args, "after"))
        .transpose()?
        .unwrap_or(0);
    let limit = args
        .get("limit")
        .map(|_| number(args, "limit"))
        .transpose()?
        .unwrap_or(8);
    if after < 0 || !(1..=8).contains(&limit) {
        return Err("invalid".into());
    }
    let all = args
        .get("all")
        .map(|v| v.as_bool().ok_or("invalid"))
        .transpose()?
        .unwrap_or(false);
    // Keep the pending-only predicate visible to SQLite's partial index.
    let filter = if all { "" } else { "AND acknowledged IS NULL" };
    let mut query = db.prepare(&format!(
        "SELECT * FROM messages WHERE project=?1 AND recipient=?2 AND seq>?3
          {filter} ORDER BY seq LIMIT ?4"
    ))?;
    let messages = query
        .query_map(params![a.project, a.agent, after, limit], decode)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = messages
        .last()
        .map(|m| m["seq"].clone())
        .unwrap_or(json!(after));
    Ok(json!({"messages":messages,"next":next}))
}

fn acknowledge(db: &Transaction<'_>, a: &Actor, message: &str) -> Result<Value> {
    let acknowledged = db
        .query_row(
            "SELECT acknowledged FROM messages WHERE project=?1 AND recipient=?2 AND id=?3",
            params![a.project, a.agent, message],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?
        .ok_or("not_found")?;
    if acknowledged.is_none() {
        db.execute(
            "UPDATE messages SET acknowledged=?1 WHERE id=?2",
            params![a.now, message],
        )?;
        event(db, a, "message.acknowledged", message)?;
    }
    Ok(json!({"id":message,"acknowledged":acknowledged.unwrap_or(a.now)}))
}

pub fn overview(db: &Transaction<'_>, project: &str) -> Result<Value> {
    let mut query = db.prepare(
        "SELECT id,sender,recipient,created,acknowledged FROM messages
         WHERE project=?1 ORDER BY created DESC,id DESC LIMIT 50",
    )?;
    let messages = query
        .query_map([project], |row| {
            Ok(json!({
                "id":row.get::<_,String>(0)?,
                "sender":row.get::<_,String>(1)?,
                "recipient":row.get::<_,String>(2)?,
                "created":row.get::<_,i64>(3)?,
                "acknowledged":row.get::<_,Option<i64>>(4)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(messages))
}

#[cfg(test)]
mod tests {
    use crate::test_support::World;
    use serde_json::json;

    #[test]
    fn a_lost_send_reply_can_be_recovered_but_not_rewritten() {
        let mut w = World::new();
        let send =
            json!({"recipient":"bob","retry_key":"issue-1","body":"Ready","correlation_id":"task"});
        let receipt = w.run("alice", "send_message", send.clone()).unwrap();
        assert_eq!(
            receipt,
            w.run("alice2", "send_message", send.clone()).unwrap()
        );
        for (key, value) in [
            ("recipient", "alice"),
            ("body", "Changed"),
            ("correlation_id", "other"),
        ] {
            let mut changed = send.clone();
            changed[key] = json!(value);
            assert!(w.run("alice", "send_message", changed).is_err());
        }
        let inbox = w.run("bob", "inbox", json!({})).unwrap();
        assert_eq!(inbox["messages"].as_array().unwrap().len(), 1);
        assert_eq!(inbox["messages"][0]["id"], receipt["id"]);
        assert_eq!(inbox["messages"][0]["correlation_id"], "task");
    }

    #[test]
    fn one_agent_can_reuse_a_retry_key_across_projects_without_crossing_inboxes() {
        let mut w = World::new();
        let send = json!({"recipient":"alice","retry_key":"same","body":"Private reminder"});
        let first = w.run("alice", "send_message", send.clone()).unwrap();
        let second = w.run("other", "send_message", send).unwrap();
        assert_ne!(first["id"], second["id"]);
        assert!(w.run("other", "ack_message", first.clone()).is_err());
        for (session, receipt) in [("alice2", first), ("other", second)] {
            let page = w.run(session, "inbox", json!({})).unwrap();
            assert_eq!(page["messages"].as_array().unwrap().len(), 1);
            assert_eq!(page["messages"][0]["id"], receipt["id"]);
        }
    }

    #[test]
    fn only_the_recipient_can_stop_redelivery_and_retries_keep_the_first_ack_time() {
        let mut w = World::new();
        let send = json!({"recipient":"bob","retry_key":"1","body":"Ready"});
        assert!(w.run("other", "send_message", send.clone()).is_err());
        let receipt = w.run("alice", "send_message", send).unwrap();
        for outsider in ["alice", "other"] {
            assert_eq!(
                w.run(outsider, "inbox", json!({})).unwrap()["messages"],
                json!([])
            );
            assert!(w.run(outsider, "ack_message", receipt.clone()).is_err());
        }
        for _ in 0..2 {
            assert_eq!(
                w.run("bob", "inbox", json!({})).unwrap()["messages"][0]["id"],
                receipt["id"]
            );
        }
        let ack = w.run("bob", "ack_message", receipt.clone()).unwrap();
        w.advance(1000);
        assert_eq!(ack, w.run("bob", "ack_message", receipt).unwrap());
        assert_eq!(
            w.run("bob", "inbox", json!({})).unwrap()["messages"],
            json!([])
        );
    }

    #[test]
    fn acknowledging_the_first_page_does_not_skip_the_second() {
        let mut w = World::new();
        for key in ["1", "2"] {
            w.run(
                "alice",
                "send_message",
                json!({"recipient":"bob","retry_key":key,"body":key}),
            )
            .unwrap();
        }
        let page = w.run("bob", "inbox", json!({"limit":1})).unwrap();
        assert_eq!(page["messages"][0]["body"], "1");
        w.run(
            "bob",
            "ack_message",
            json!({"id":page["messages"][0]["id"]}),
        )
        .unwrap();
        let second = w
            .run("bob", "inbox", json!({"after":page["next"]}))
            .unwrap();
        assert_eq!(second["messages"][0]["body"], "2");
        assert!(w.run("bob", "inbox", json!({"limit":-1})).is_err());
    }

    #[test]
    fn only_the_recipient_can_read_and_reply_even_after_acknowledging() {
        let mut w = World::new();
        let send = json!({"recipient":"bob","retry_key":"x","body":"review"});
        let msg = w.run("alice", "send_message", send).unwrap();
        let reply = json!({"id":msg["id"],"retry_key":"x","body":"ok"});
        for session in ["alice", "other"] {
            assert!(w.run(session, "read_message", msg.clone()).is_err());
            assert!(w.run(session, "reply_message", reply.clone()).is_err());
        }
        w.run("bob", "ack_message", msg.clone()).unwrap();
        let read = w.run("bob", "read_message", msg.clone()).unwrap();
        assert!(read["acknowledged"].is_number());
        assert_eq!(
            w.run("bob", "inbox", json!({"all":true})).unwrap()["messages"][0],
            read
        );
        let receipt = w.run("bob", "reply_message", reply.clone()).unwrap();
        assert_eq!(
            receipt,
            w.run("bob", "reply_message", reply.clone()).unwrap()
        );
        let response = w.run("alice2", "read_message", receipt).unwrap();
        assert_eq!(response["reply_to"], msg["id"]);
        assert_eq!(response["correlation_id"], msg["id"]);
        let next = w
            .run(
                "alice",
                "reply_message",
                json!({"id":response["id"],"retry_key":"x","body":"great"}),
            )
            .unwrap();
        assert_eq!(
            w.run("bob", "read_message", next.clone()).unwrap()["correlation_id"],
            msg["id"]
        );
        let mut changed = reply;
        changed["id"] = next["id"].clone();
        assert!(w.run("bob", "reply_message", changed).is_err());
    }
    #[test]
    fn retry_keys_bind_exact_project_memory_revisions() {
        let mut w = World::new();
        let memory = w
            .run(
                "alice",
                "create_memory",
                json!({"category":"decision","title":"Parser","body":"retained"}),
            )
            .unwrap();
        let id = memory["id"].as_str().unwrap();
        let mut send =
            json!({"recipient":"alice","retry_key":"x","body":"review","ref":format!("{id}@1")});
        assert!(w.run("other", "send_message", send.clone()).is_err());
        let receipt = w.run("alice", "send_message", send.clone()).unwrap();
        w.run(
            "alice",
            "update_memory",
            json!({"id":id,"expected_revision":1,"title":"Changed"}),
        )
        .unwrap();
        assert_eq!(
            receipt,
            w.run("alice2", "send_message", send.clone()).unwrap()
        );
        send["ref"] = json!(format!("{id}@2"));
        assert!(w.run("alice", "send_message", send.clone()).is_err());
        send["retry_key"] = json!("y");
        send["ref"] = json!(format!("{id}@3"));
        assert!(w.run("alice", "send_message", send).is_err());
    }
}
