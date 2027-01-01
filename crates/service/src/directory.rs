use crate::{event, Actor, Result};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const SCHEMA: &str = "
CREATE TABLE session_capabilities(
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY(session,label)
);
";

pub const OPS: &[&str] = &["list_agents", "set_capabilities"];

fn label(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| {
            (1..=48).contains(&s.len())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
        })
        .ok_or("invalid".into())
}

pub fn call(db: &Transaction<'_>, a: &Actor, op: &str, args: &Value) -> Result<Value> {
    let fields = args.as_object().ok_or("invalid")?;
    match op {
        "list_agents" if fields.keys().all(|k| k == "capability") => {
            let filter = args.get("capability").map(label).transpose()?;
            list(db, &a.project, filter)
        }
        "set_capabilities" if fields.len() == 1 => {
            let values = args["capabilities"]
                .as_array()
                .filter(|v| v.len() <= 16)
                .ok_or("invalid")?;
            let labels = values.iter().map(label).collect::<Result<BTreeSet<_>>>()?;
            db.execute(
                "DELETE FROM session_capabilities WHERE session=?",
                [&a.session],
            )?;
            let mut insert =
                db.prepare("INSERT INTO session_capabilities(session,label) VALUES(?,?)")?;
            for capability in &labels {
                insert.execute(params![a.session, capability])?;
            }
            event(db, a, "capabilities.updated", &a.agent)?;
            Ok(json!({"capabilities":labels}))
        }
        _ => Err("invalid".into()),
    }
}

fn list(db: &Transaction<'_>, project: &str, filter: Option<&str>) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT m.agent,m.role,c.label FROM members m
         LEFT JOIN sessions s ON s.project=m.project AND s.agent=m.agent
         LEFT JOIN session_capabilities c ON c.session=s.id
         WHERE m.project=?",
    )?;
    let mut rows = stmt.query([project])?;
    let mut members = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let member = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
        let caps = members.entry(member).or_insert_with(BTreeSet::new);
        if let Some(cap) = row.get::<_, Option<String>>(2)? {
            caps.insert(cap);
        }
    }
    let agents = members
        .into_iter()
        .filter(|(_, caps)| filter.is_none_or(|cap| caps.contains(cap)))
        .map(|((agent, role), caps)| json!({"agent":agent,"role":role,"capabilities":caps}))
        .collect::<Vec<_>>();
    Ok(json!({"agents":agents}))
}

#[cfg(test)]
mod tests {
    use crate::test_support::World;
    use serde_json::json;

    #[test]
    fn discovery_merges_current_sessions_in_one_project_only() {
        let mut w = World::new();
        for (session, labels) in [
            ("alice", vec!["test", "build", "build"]),
            ("alice2", vec!["test", "review"]),
            ("other", vec!["deploy"]),
        ] {
            w.run(session, "set_capabilities", json!({"capabilities":labels}))
                .unwrap();
        }
        let alice =
            json!({"agent":"alice","role":"coordinator","capabilities":["build","review","test"]});
        assert_eq!(
            w.run("bob", "list_agents", json!({"capability":"review"}))
                .unwrap(),
            json!({"agents":[alice]})
        );
        assert_eq!(
            w.run("bob", "list_agents", json!({"capability":"deploy"}))
                .unwrap(),
            json!({"agents":[]})
        );
        w.run("alice", "set_capabilities", json!({"capabilities":[]}))
            .unwrap();
        let members = w.run("bob", "list_agents", json!({})).unwrap();
        assert_eq!(
            members["agents"][0]["capabilities"],
            json!(["review", "test"])
        );
        w.db.execute(
            "DELETE FROM sessions WHERE project='p' AND agent='alice'",
            [],
        )
        .unwrap();
        assert_eq!(
            w.run("bob", "list_agents", json!({})).unwrap(),
            json!({"agents":[
                {"agent":"alice","role":"coordinator","capabilities":[]},
                {"agent":"bob","role":"member","capabilities":[]}
            ]})
        );
    }

    #[test]
    fn invalid_claims_cannot_replace_labels_or_confer_authority() {
        let mut w = World::new();
        w.run(
            "bob",
            "set_capabilities",
            json!({"capabilities":["coordinator"]}),
        )
        .unwrap();
        for bad in [
            json!({"capabilities":["deploy"],"session":"alice"}),
            json!({"capabilities":["test",""]}),
            json!({"capabilities":["é"]}),
            json!({"capabilities":["x".repeat(49)]}),
            json!({"capabilities":vec!["x";17]}),
        ] {
            assert!(w.run("bob", "set_capabilities", bad).is_err());
        }
        assert!(w.run("bob", "list_agents", json!({"project":"q"})).is_err());
        assert_eq!(
            w.run("alice", "list_agents", json!({"capability":"coordinator"}))
                .unwrap(),
            json!({"agents":[{"agent":"bob","role":"member","capabilities":["coordinator"]}]})
        );
        let entries = w.run("alice", "get_project_history", json!({})).unwrap();
        assert_eq!(entries["events"].as_array().unwrap().len(), 1);
        assert!(!entries.to_string().contains("coordinator"));
    }
}
