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

pub const OPS: &[&str] = &["send_message", "inbox", "ack_message"];

pub fn call(db: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    match op {
        "send_message" => send(db, a, args),
        "inbox" => inbox(db, a, args),
        "ack_message" => acknowledge(db, a, field(args, "id", 128)?),
        _ => Err("invalid".into()),
    }
}

fn send(db: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let recipient = field(args, "recipient", 128)?;
    let body = field(args, "body", 4096)?;
    let retry = field(args, "retry_key", 128)?;
    let correlation = args
        .get("correlation_id")
        .map(|_| field(args, "correlation_id", 128))
        .transpose()?;

    let prior = db
        .query_row(
            "SELECT id, recipient=?4 AND body=?5 AND correlation IS ?6
         FROM messages WHERE project=?1 AND sender=?2 AND retry=?3",
            params![a.project, a.agent, retry, recipient, body, correlation],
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

    let message = id();
    let inserted = db.execute(
        "INSERT INTO messages(project,recipient,seq,id,sender,retry,correlation,body,created)
         SELECT ?1,?2,(SELECT coalesce(max(seq),0)+1 FROM messages WHERE project=?1 AND recipient=?2),
                ?3,?4,?5,?6,?7,?8 FROM members WHERE project=?1 AND agent=?2",
        params![a.project,recipient,message,a.agent,retry,correlation,body,a.now],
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
    let mut query = db.prepare(
        "SELECT seq,id,sender,body,correlation,created FROM messages
         WHERE project=?1 AND recipient=?2 AND seq>?3 AND acknowledged IS NULL
         ORDER BY seq LIMIT ?4",
    )?;
    let mut rows = query.query(params![a.project, a.agent, after, limit])?;
    let mut messages = Vec::new();
    let mut next = after;
    while let Some(row) = rows.next()? {
        next = row.get(0)?;
        messages.push(json!({
            "seq":next,
            "id":row.get::<_,String>(1)?,
            "sender":row.get::<_,String>(2)?,
            "body":row.get::<_,String>(3)?,
            "correlation_id":row.get::<_,Option<String>>(4)?,
            "created":row.get::<_,i64>(5)?
        }));
    }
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
}
