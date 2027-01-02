//! Daemon boundary for durable mutation receipts and scoped page tokens.
//! The caller authenticates inside this same transaction on every request.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};

pub fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE receipts (
            project TEXT NOT NULL REFERENCES projects(id),
            agent TEXT NOT NULL,
            session TEXT NOT NULL,
            operation TEXT NOT NULL,
            retry TEXT NOT NULL,
            fingerprint BLOB NOT NULL,
            result TEXT NOT NULL,
            PRIMARY KEY(project,agent,session,operation,retry)
        );
        CREATE TABLE cursor_key (id INTEGER PRIMARY KEY CHECK (id=1), secret BLOB NOT NULL);",
    )?;
    reset_cursor_key(tx)
}

// Restored stores can reuse sequence numbers for different events. Never accept
// a page token from another branch of a snapshot.
pub fn reset_cursor_key(db: &Connection) -> Result<()> {
    let secret = digest(&format!("{}{}", id(), id()));
    db.execute("INSERT OR REPLACE INTO cursor_key VALUES(1,?)", [secret])?;
    Ok(())
}

pub fn call(tx: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    match op {
        "create_memory" | "update_memory" | "archive_memory" => mutate(tx, a, op, args, ""),
        "acquire_lease" | "renew_lease" | "release_lease" => mutate(tx, a, op, args, &a.session),
        "inbox" | "get_project_history" | "search_project_memory" | "list_leases" => {
            page(tx, a, op, args)
        }
        _ => domain(tx, a, op, args),
    }
}

fn mutate(tx: &Transaction<'_>, a: &Actor, op: &str, args: &Value, session: &str) -> Result<Value> {
    let key = if op == "release_lease" {
        field(args, "lease_id", 36)?
    } else {
        field(args, "retry_key", 128)?
    };
    let mut payload = args.clone();
    payload
        .as_object_mut()
        .ok_or("invalid")?
        .remove("retry_key");
    let fingerprint = digest(&payload.to_string());
    let previous = tx
        .query_row(
            "SELECT fingerprint,result FROM receipts
         WHERE project=? AND agent=? AND session=? AND operation=? AND retry=?",
            params![a.project, a.agent, session, op, key],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((original, result)) = previous {
        if fingerprint != original {
            return Err("conflict".into());
        }
        let receipt: Value = serde_json::from_str(&result).map_err(|_| "storage")?;
        match op {
            "update_memory" | "archive_memory" => memory::authorize_edit(a, &receipt)?,
            "acquire_lease" | "renew_lease" => {
                return leases::current(tx, a, field(&receipt, "lease_id", 36)?)
            }
            _ => {}
        }
        return Ok(receipt);
    }
    let result = domain(tx, a, op, &payload)?;
    tx.execute(
        "INSERT INTO receipts(project,agent,session,operation,retry,fingerprint,result)
         VALUES(?,?,?,?,?,?,?)",
        params![
            a.project,
            a.agent,
            session,
            op,
            key,
            fingerprint,
            result.to_string()
        ],
    )?;
    Ok(result)
}

// Only the page position is transmitted. Authentication binds it to the query,
// including scope and filters. A different page size is intentionally allowed.
struct Cursor(Hmac<Sha256>);
impl Cursor {
    fn new(tx: &Transaction<'_>, a: &Actor, op: &str, filters: Value) -> Result<Self> {
        let secret: Vec<u8> = tx.query_row("SELECT secret FROM cursor_key", [], |r| r.get(0))?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&secret).map_err(|_| "storage")?;
        mac.update(
            json!([a.project, a.agent, op, filters])
                .to_string()
                .as_bytes(),
        );
        Ok(Self(mac))
    }

    fn encode(mut self, position: &Value) -> String {
        let mut bytes = position.to_string().into_bytes();
        self.0.update(&bytes);
        bytes.extend_from_slice(&self.0.finalize().into_bytes());
        URL_SAFE_NO_PAD.encode(bytes)
    }

    fn decode(&self, token: &Value) -> Result<Value> {
        let encoded = token
            .as_str()
            .filter(|s| s.len() <= 128)
            .ok_or("invalid_cursor")?;
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| "invalid_cursor")?;
        let (data, tag) = bytes.split_at(bytes.len().checked_sub(32).ok_or("invalid_cursor")?);
        let mut mac = self.0.clone();
        mac.update(data);
        mac.verify_slice(tag).map_err(|_| "invalid_cursor")?;
        serde_json::from_slice(data).map_err(|_| "invalid_cursor".into())
    }
}

pub fn watermark(tx: &Transaction<'_>, a: &Actor, seq: i64) -> Result<String> {
    Ok(Cursor::new(tx, a, "get_project_history", json!({}))?.encode(&json!(seq)))
}

fn page(tx: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    let (input, output) = if op == "search_project_memory" {
        ("before", "next_before")
    } else {
        ("after", "next")
    };
    let mut filters = args.as_object().ok_or("invalid")?.clone();
    filters.remove("limit");
    filters.remove(input);
    if op == "inbox" && filters.get("all") == Some(&Value::Bool(false)) {
        filters.remove("all");
    }
    let cursor = Cursor::new(tx, a, op, Value::Object(filters))?;
    let mut decoded = args.clone();
    if let Some(token) = args.get(input) {
        decoded[input] = cursor.decode(token)?;
    }
    let mut result = domain(tx, a, op, &decoded)?;
    if !result[output].is_null() {
        result[output] = Value::String(cursor.encode(&result[output]));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::World;

    fn request(w: &mut World, token: &str, op: &str, args: &Value) -> Result<Value> {
        let tx = w.db.transaction()?;
        let actor = registry::actor(&tx, token, w.now, w.now)?;
        let result = call(&tx, &actor, op, args)?;
        tx.commit()?;
        Ok(result)
    }

    fn decision(key: &str) -> Value {
        json!({"category":"decision","title":"Runtime","body":"Rust","retry_key":key})
    }

    #[test]
    fn committed_memory_survives_lost_response_and_demotion_blocks_privileged_replay() {
        let mut w = World::new();
        let mut create = decision("m");
        let first = request(&mut w, "bob", "create_memory", &create).unwrap();
        init(&mut w.db).unwrap();
        assert_eq!(
            request(&mut w, "bob", "create_memory", &create).unwrap(),
            first
        );
        create["body"] = json!("Swift");
        assert_eq!(
            request(&mut w, "bob", "create_memory", &create),
            Err(Error("conflict"))
        );
        let update =
            json!({"id":first["id"],"expected_revision":1,"title":"Platform","retry_key":"m"});
        let changed = request(&mut w, "alice", "update_memory", &update).unwrap();
        assert_eq!(
            request(&mut w, "alice2", "update_memory", &update).unwrap(),
            changed
        );
        assert_eq!(
            w.db.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        w.db.execute("UPDATE members SET role='member' WHERE agent='alice'", [])
            .unwrap();
        assert_eq!(
            request(&mut w, "alice", "update_memory", &update),
            Err(Error("denied"))
        );
    }

    #[test]
    fn replay_neither_extends_nor_resurrects_a_lease_or_releases_a_new_one() {
        let mut w = World::new();
        let take = json!({"namespace":"test","name":"sim","ttl_ms":100,"retry_key":"a"});
        let first = request(&mut w, "alice", "acquire_lease", &take).unwrap();
        assert_eq!(
            request(&mut w, "alice2", "acquire_lease", &take),
            Err(Error("busy"))
        );
        w.advance(10);
        assert_eq!(
            request(&mut w, "alice", "acquire_lease", &take).unwrap()["remaining_ms"],
            90
        );
        let renew = json!({"lease_id":first["lease_id"],"ttl_ms":200,"retry_key":"a"});
        request(&mut w, "alice", "renew_lease", &renew).unwrap();
        w.advance(5);
        assert_eq!(
            request(&mut w, "alice", "renew_lease", &renew).unwrap()["remaining_ms"],
            195
        );
        let release = json!({"lease_id":first["lease_id"]});
        request(&mut w, "alice", "release_lease", &release).unwrap();
        assert_eq!(
            request(&mut w, "alice", "acquire_lease", &take),
            Err(Error("lease_lost"))
        );
        request(&mut w, "alice2", "acquire_lease", &take).unwrap();
        request(&mut w, "alice", "release_lease", &release).unwrap();
        assert_eq!(
            request(&mut w, "bob", "acquire_lease", &take),
            Err(Error("busy"))
        );
        init(&mut w.db).unwrap();
        assert_eq!(
            request(&mut w, "alice2", "acquire_lease", &take),
            Err(Error("lease_lost"))
        );
    }

    #[test]
    fn watermark_resumes_after_restart_and_rejects_different_scope_or_filter() {
        let mut w = World::new();
        request(&mut w, "alice", "create_memory", &decision("1")).unwrap();
        let snapshot = request(&mut w, "alice", "get_project_context", &json!({})).unwrap();
        let resume = json!({"after":snapshot["watermark"]});
        init(&mut w.db).unwrap();
        let second = request(&mut w, "alice", "create_memory", &decision("2")).unwrap();
        let history = "get_project_history";
        let page = request(&mut w, "alice2", history, &resume).unwrap();
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["events"][0]["reference"],
            format!("{}:1", second["id"].as_str().unwrap())
        );
        for (token, op, args) in [
            ("bob", history, resume.clone()),
            ("other", history, resume.clone()),
            ("alice", "inbox", resume.clone()),
            (
                "alice",
                history,
                json!({"after":resume["after"],"agent":"alice"}),
            ),
            ("alice", history, json!({"after":5})),
            ("alice", history, json!({"after":"invalid"})),
        ] {
            assert_eq!(
                request(&mut w, token, op, &args),
                Err(Error("invalid_cursor"))
            );
        }
        let search = "search_project_memory";
        let page = request(&mut w, "alice", search, &json!({"query":"Rust","limit":1})).unwrap();
        assert!(page["next_before"].is_string());
        let mut args = json!({"query":"Rust","before":page["next_before"]});
        let tail = request(&mut w, "alice", search, &args).unwrap();
        assert_eq!(tail["items"].as_array().unwrap().len(), 1);
        assert_eq!(tail["next_before"], Value::Null);
        args["query"] = json!("Swift");
        assert_eq!(
            request(&mut w, "alice", search, &args),
            Err(Error("invalid_cursor"))
        );
    }
}
