use super::*;

/// Size the compact data object, including the already encoded history cursor.
/// Keep counts independent of how much detail fits in the caller's budget.
pub fn get(tx: &Transaction<'_>, a: &Actor, args: &Value) -> Result<Value> {
    let budget = args
        .get("budget")
        .map(|_| number(args, "budget"))
        .transpose()?
        .unwrap_or(4096);
    if !(1024..=32768).contains(&budget) {
        return Err("invalid".into());
    }

    let pending: i64 = tx.query_row(
        "SELECT count(*) FROM messages WHERE project=? AND recipient=? AND acknowledged IS NULL",
        params![a.project, a.agent],
        |r| r.get(0),
    )?;
    let inbox = messages::call(tx, a, "inbox", &json!({}))?;
    let mut opts = json!({"limit":5});
    if let Some(query) = args.get("query") {
        opts["query"] = query.clone();
    }
    let memory = memory::call(tx, a, "search_project_memory", &opts)?;
    let recent = history::page(tx, a, &json!({"limit":6}), true)?;
    let leases = leases::call(tx, a, "list_leases", &json!({}))?;
    let messages = inbox["messages"].as_array().ok_or("storage")?;
    let events = recent["events"].as_array().ok_or("storage")?;
    let memories = memory["items"].as_array().ok_or("storage")?;
    let active = leases["leases"].as_array().ok_or("storage")?;
    let latest = events
        .first()
        .map(|v| number(v, "seq"))
        .transpose()?
        .unwrap_or(0);
    let mut out = json!({
        "agent":a.agent,"role":a.role,"session":a.session,"project":a.project,
        "pending":pending,"messages":[],"memories":[],"events":[],"leases":[],
        "watermark":reliability::watermark(tx,a,latest)?,"truncated":false
    });
    let mut remaining = (budget as usize)
        .checked_sub(out.to_string().len())
        .ok_or("too_large")?;
    let mut truncated = pending > messages.len() as i64
        || !memory["next_before"].is_null()
        || !leases["next"].is_null()
        || events.len() > 5;
    // A large entry should not crowd every other section out of the brief.
    let mut include = |section: &str, item: &Value| -> Result<bool> {
        let list = out[section].as_array_mut().ok_or("storage")?;
        let size = item.to_string().len() + usize::from(!list.is_empty());
        if size > remaining {
            truncated = true;
            return Ok(false);
        }
        remaining -= size;
        list.push(item.clone());
        Ok(true)
    };
    let sections = [
        messages.len(),
        memories.len(),
        events.len().min(5),
        active.len(),
    ];
    for i in 0..sections.into_iter().max().unwrap_or(0) {
        if let Some(m) = messages.get(i) {
            include(
                "messages",
                &json!({"id":m["id"],"sender":m["sender"],"ref":m["ref"],"created":m["created"]}),
            )?;
        }
        if let Some(m) = memories.get(i) {
            if !include("memories", m)? {
                include(
                    "memories",
                    &json!({"id":m["id"],"revision":m["revision"],"title":m["title"]}),
                )?;
            }
        }
        if let Some(l) = active.get(i) {
            include("leases", l)?;
        }
        if let Some(e) = events.get(i).filter(|_| i < 5) {
            include("events", e)?;
        }
    }
    out["truncated"] = json!(truncated);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_snapshot_keeps_pending_mail_and_bounds_escaped_content() {
        let mut w = test_support::World::new();
        let send = json!({"recipient":"bob","body":"private","retry_key":"x"});
        let receipt = w.run("alice", "send_message", send).unwrap();
        w.run(
            "alice",
            "create_memory",
            json!({"title":"Parser","category":"decision","body":"\"".repeat(3000)}),
        )
        .unwrap();
        let opts = json!({"budget":1024,"query":"Parser"});
        let brief = w.run("bob", "get_project_context", opts.clone()).unwrap();
        assert!(brief.to_string().len() <= 1024);
        assert_eq!(brief["pending"], 1);
        assert_eq!(brief["messages"][0]["id"], receipt["id"]);
        assert!(brief["watermark"].is_string());
        assert_eq!(brief["truncated"], true);
        assert!(!brief.to_string().contains("private"));
        assert_eq!(
            w.run("bob", "inbox", json!({})).unwrap()["messages"][0]["id"],
            receipt["id"]
        );
        let other = w.run("other", "get_project_context", opts).unwrap();
        assert_eq!(other["pending"], 0);
        assert_eq!(other["memories"], json!([]));
    }
}
