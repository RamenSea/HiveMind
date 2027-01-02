mod common;
use common::*;
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Stdio};
fn mcp(dir: &Path) -> Value {
    let mut child = command(dir)
        .env("HIVEMIND_TOKEN_FILE", dir.join("bob"))
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"proof","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_project_context","arguments":{"query":"SQLite"}}}),
    ] {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let reply: Value = serde_json::from_str(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
#[test]
fn offline_handoff_through_local_clients() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let home = tmp.path().join("state");
    let d = home.as_path();
    let daemon = serve(d);
    let p = project(d, "Build");
    let other = project(d, "Separate");
    for agent in ["alice", "bob", "eve"] {
        let target = if agent == "eve" { &other } else { &p };
        enroll(d, target, agent);
        assert!(data(grant(d, target, agent)).get("token").is_none());
    }
    // A session cannot cross into the owner API even with raw socket access.
    let mut stream = std::os::unix::net::UnixStream::connect(d.join("daemon.sock")).unwrap();
    let token = std::fs::read_to_string(d.join("alice")).unwrap();
    writeln!(
        stream,
        "{}",
        json!({"v":1,"token":token,"operation":"projects","args":{}})
    )
    .unwrap();
    let denied: Value = serde_json::from_reader(stream).unwrap();
    assert_eq!(denied, json!({"error":"unknown_operation"}));
    let alice = |args: &[&str]| data(as_agent(d, "alice").args(args).output().unwrap());
    let decision = alice(&[
        "record",
        "decision",
        "--body",
        "Use SQLite",
        "--key",
        "choice",
    ]);
    let memory = alice(&[
        "memory",
        "add",
        "--kind",
        "decision",
        "--title",
        "Store",
        "--body",
        "SQLite",
        "--event-id",
        decision["id"].as_str().unwrap(),
        "--key",
        "store",
    ]);
    let reference = format!("{}@1", memory["id"].as_str().unwrap());
    let send = [
        "send",
        "bob",
        "--body",
        "Review store",
        "--key",
        "one",
        "--ref",
        &reference,
    ];
    let sent = alice(&send);
    drop(daemon);
    let _daemon = serve(d);
    assert_eq!(alice(&send), sent);
    assert_eq!(mcp(d)["memories"][0]["id"], memory["id"]);
    let mid = sent["id"].as_str().unwrap();
    for args in [
        ["memory", "show", memory["id"].as_str().unwrap()].as_slice(),
        &["read", mid],
    ] {
        assert_eq!(
            as_agent(d, "eve")
                .args(args)
                .output()
                .unwrap()
                .status
                .code(),
            Some(5)
        );
    }
    let bob = |args: &[&str]| data(as_agent(d, "bob").args(args).output().unwrap());
    let brief = bob(&["brief", "--budget", "2048"]);
    assert!(brief.to_string().len() <= 2048);
    assert_eq!(brief["pending"], 1);
    assert_eq!(brief["messages"][0]["id"], mid);
    assert_eq!(bob(&["read", mid])["ref"], reference);
    assert_eq!(bob(&["inbox"])["messages"][0]["id"], mid);
    let reply = ["reply", mid, "--body", "Done", "--key", "result"];
    assert_eq!(bob(&reply), bob(&reply));
    let result = alice(&["inbox", "--wait", "1s"]);
    assert_eq!(result["messages"][0]["reply_to"], mid);
    assert_eq!(result["messages"].as_array().unwrap().len(), 1);
    bob(&["ack", mid]);
    assert_eq!(bob(&["inbox"])["messages"], json!([]));
    assert_eq!(bob(&["inbox", "--all"])["messages"][0]["id"], mid);
    let overview = cli(d, &["admin", "project", "show", &p]);
    assert!(overview["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == mid && m["acknowledged"].is_number()));
    assert_eq!(overview["sessions"].as_array().unwrap().len(), 2);
    cli(d, &["admin", "member", "revoke", &p, "bob", "--yes"]);
    enroll(d, &p, "bob");
    assert_eq!(
        as_agent(d, "bob")
            .arg("inbox")
            .output()
            .unwrap()
            .status
            .code(),
        Some(4)
    );
}

#[test]
fn refuses_unknown_schema_and_preserves_unrelated_socket_path() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = tmp.path().join("state");
    let d = serve(&dir);
    assert!(!command(&dir)
        .args(["admin", "service", "start"])
        .output()
        .unwrap()
        .status
        .success());
    drop(d);
    let path = dir.join("daemon.sock");
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "important").unwrap();
    let out = command(&dir)
        .args(["admin", "service", "start"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("socket_path"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "important");
    let db = rusqlite::Connection::open(dir.join("state.sqlite")).unwrap();
    db.execute_batch("PRAGMA user_version=42").unwrap();
    let out = command(&dir)
        .args(["admin", "service", "start"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("schema"));
}

#[test]
fn rejected_grant_leaves_path_available_and_retry_preserves_issued_token() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = tmp.path().join("state");
    let _daemon = serve(&dir);
    let p = project(&dir, "Build");
    let issue = || grant(&dir, &p, "alice");
    assert!(!issue().status.success());
    assert!(!dir.join("alice").exists());
    enroll(&dir, &p, "alice");
    let issued = data(issue());
    assert!(!issue().status.success());
    assert!(as_agent(&dir, "alice")
        .arg("inbox")
        .output()
        .unwrap()
        .status
        .success());
    let view = cli(&dir, &["admin", "project", "show", &p]);
    assert_eq!(
        view["sessions"],
        json!([{"id":issued["session"], "agent":"alice"}])
    );
}

#[test]
fn private_snapshot_keeps_history_but_invalidates_grants() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = tmp.path().join("original");
    let backup = tmp.path().join("backup");
    let fresh = tmp.path().join("new");
    let _server = serve(&dir);
    let p = project(&dir, "Build");
    enroll(&dir, &p, "alice");
    data(grant(&dir, &p, "alice"));
    assert!(command(&dir)
        .args(["admin", "state", "backup"])
        .arg(&backup)
        .status()
        .unwrap()
        .success());
    assert!(!command(&dir)
        .args(["admin", "state", "restore"])
        .arg(&backup)
        .output()
        .unwrap()
        .status
        .success());
    assert!(command(&fresh)
        .args(["admin", "state", "restore"])
        .arg(&backup)
        .status()
        .unwrap()
        .success());
    let _fresh = serve(&fresh);
    let view = cli(&fresh, &["admin", "project", "show", &p]);
    assert_eq!(view["sessions"], json!([]));
    assert_eq!(view["members"][0]["agent"], "alice");
    assert_eq!(view["events"][0]["kind"], "grant");
    assert!(
        std::fs::read(dir.join("owner")).unwrap() != std::fs::read(fresh.join("owner")).unwrap()
    );
    assert!(as_agent(&dir, "alice")
        .arg("inbox")
        .output()
        .unwrap()
        .status
        .success());
    std::fs::write(backup.join("backup.sqlite"), "bad").unwrap();
    let bad = tmp.path().join("bad");
    assert!(!command(&bad)
        .args(["admin", "state", "restore"])
        .arg(&backup)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bad.exists());
}

#[test]
fn named_commands_deliver_stdin_without_leaking_credentials_or_interpreting_controls() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let home = tmp.path().join("state");
    let dir = home.as_path();
    let _daemon = serve(dir);
    let p = cli(dir, &["admin", "project", "create", "Local demo"]);
    let project = p["id"].as_str().unwrap();
    assert_eq!(cli(dir, &["admin", "project", "list"])[0]["id"], project);
    assert_eq!(cli(dir, &["admin", "service", "status"])["projects"], 1);
    let secret = dir.join("alice");
    let file = secret.to_str().unwrap();
    cli(
        dir,
        &[
            "admin", "member", "grant", project, "alice", "--role", "member",
        ],
    );
    let grant = cli(
        dir,
        &["admin", "session", "grant", project, "alice", "--out", file],
    );
    assert_eq!(grant.as_object().unwrap().len(), 1);
    let session = grant["session"].as_str().unwrap();
    assert_eq!(
        cli(dir, &["whoami", "--token-file", file])["session"],
        session
    );
    let mut send = command(dir)
        .env("HIVEMIND_TOKEN_FILE", file)
        .args([
            "send",
            "alice",
            "--body",
            "-",
            "--key",
            "one",
            "--correlation-id",
            "task",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let body = "first line\n\x1b[31m second line";
    send.stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let reply = send.wait_with_output().unwrap();
    assert!(reply.status.success());
    let sent = data(reply);
    let inbox = ["inbox", "--token-file", file];
    let output = command(dir).args(inbox).output().unwrap();
    assert!(output.status.success());
    assert!(!output.stdout.contains(&0x1b));
    let msg = &cli(dir, &inbox)["messages"][0];
    assert_eq!(msg["body"], body);
    assert_eq!(msg["correlation_id"], "task");
    assert_eq!(msg["id"], sent["id"]);
    cli(
        dir,
        &["ack", msg["id"].as_str().unwrap(), "--token-file", file],
    );
    assert_eq!(cli(dir, &inbox)["messages"], json!([]));
    let revoke = ["admin", "session", "revoke", project, session];
    assert!(!command(dir).args(revoke).output().unwrap().status.success());
    assert_eq!(
        cli(dir, &["admin", "project", "show", project])["sessions"][0]["id"],
        session
    );
    cli(dir, &[&revoke[..], &["--yes"]].concat());
    assert!(!command(dir).args(inbox).output().unwrap().status.success());
    cli(
        dir,
        &["admin", "member", "revoke", project, "alice", "--yes"],
    );
}

#[test]
fn mcp_rejects_invalid_home_before_serving_with_an_external_session() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("state");
    let _daemon = serve(&home);
    let p = project(&home, "Demo");
    enroll(&home, &p, "ada");
    data(grant(&home, &p, "ada"));
    let insecure = tmp.path().join("shared");
    std::fs::create_dir(&insecure).unwrap();
    std::fs::set_permissions(&insecure, std::fs::Permissions::from_mode(0o755)).unwrap();
    let starts = |dir: &Path| {
        command(dir)
            .args(["mcp", "serve", "--token-file"])
            .arg(home.join("ada"))
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(starts(&home));
    assert!(!starts(&tmp.path().join("missing")));
    assert!(!starts(Path::new(".")));
    assert!(!starts(&insecure));
}

#[test]
fn typed_flags_preserve_lists_revisions_history_links_and_lease_ownership() {
    let tmp = tempfile::Builder::new()
        .prefix("hm")
        .tempdir_in("/tmp")
        .unwrap();
    let home = tmp.path().join("state");
    let d = home.as_path();
    let _daemon = serve(d);
    let p = project(d, "Demo");
    enroll(d, &p, "ada");
    data(grant(d, &p, "ada"));
    let file = d.join("ada");
    let agent = |args: &[&str]| {
        cli(
            d,
            &[args, &["--token-file", file.to_str().unwrap()]].concat(),
        )
    };
    agent(&[
        "advertise",
        "--capability",
        "review",
        "--capability",
        "build",
    ]);
    assert_eq!(
        agent(&["members", "--capability", "build"])["agents"][0]["capabilities"],
        json!(["build", "review"])
    );
    let event = agent(&[
        "record",
        "decision",
        "--body",
        "Database choice",
        "--key",
        "db",
    ]);
    assert_eq!(
        agent(&["activity", "--kind", "decision", "--limit", "1"])["events"][0]["id"],
        event["id"]
    );
    let memory = agent(&[
        "memory",
        "add",
        "--key",
        "db-choice",
        "--kind",
        "decision",
        "--title",
        "Database",
        "--body",
        "SQLite",
        "--review-at",
        "2000000000000",
        "--event-id",
        event["id"].as_str().unwrap(),
        "--tag",
        "db",
        "--tag",
        "local",
    ]);
    let id = memory["id"].as_str().unwrap();
    assert_eq!(
        agent(&["memory", "find", "--tag", "db"])["items"][0]["tags"],
        json!(["db", "local"])
    );
    assert_eq!(agent(&["brief", "SQLite"])["memories"][0]["id"], id);
    assert_eq!(
        agent(&["memory", "revise", "--key", "change", id, "--expect", "1", "--tag", ""])["tags"],
        json!([])
    );
    assert_eq!(
        agent(&["memory", "show", id, "--revision", "1"])["event_ids"][0],
        event["id"]
    );
    assert_eq!(
        agent(&["memory", "show", id])["review_at"],
        2000000000000_i64
    );
    let update = [
        "memory",
        "revise",
        "--key",
        "remove-date",
        id,
        "--expect",
        "2",
        "--clear-review-at",
    ];
    let conflict = command(d)
        .env("HIVEMIND_TOKEN_FILE", &file)
        .args(update)
        .args(["--review-at", "2000000000000"])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
    assert_eq!(agent(&update).get("review_at"), Some(&Value::Null));
    agent(&["memory", "archive", "--key", "archive", id, "--expect", "3"]);
    assert_eq!(agent(&["memory", "find"])["items"], json!([]));
    let lock = agent(&[
        "lease",
        "acquire",
        "dev:emulator",
        "--ttl",
        "30s",
        "--key",
        "dev",
    ]);
    let key = lock["lease_id"].as_str().unwrap();
    agent(&["lease", "renew", key, "--ttl", "1m", "--key", "renew"]);
    assert_eq!(agent(&["lease", "list"])["leases"][0]["lease_id"], key);
    agent(&["lease", "release", key]);
    assert_eq!(agent(&["lease", "list"])["leases"], json!([]));
}

#[test]
fn temporary_grant_is_not_dispatchable_by_an_unversioned_daemon() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let dir = tmp.path();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = dir.join("owner");
    std::fs::write(&owner, format!("owner-{}", "x".repeat(72))).unwrap();
    std::fs::set_permissions(owner, std::fs::Permissions::from_mode(0o600)).unwrap();
    let listener = UnixListener::bind(dir.join("daemon.sock")).unwrap();
    let mut client = command(dir)
        .args([
            "admin", "session", "launch", "p", "alice", "--", "hm", "brief",
        ])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    listener.set_nonblocking(true).unwrap();
    let timeout = std::time::Duration::from_secs(5);
    let start = std::time::Instant::now();
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(start.elapsed() < timeout && client.try_wait().unwrap().is_none());
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    stream.set_read_timeout(Some(timeout)).unwrap();
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).unwrap();
    let request: Value = serde_json::from_str(&line).unwrap();
    writeln!(stream, "{}", json!({"error":"invalid"})).unwrap();
    assert!(!client.wait().unwrap().success());
    assert!(request.get("op").is_none());
    assert_eq!(request["operation"], "grant");
    assert_eq!(request["args"]["temporary"], true);
}
