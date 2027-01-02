use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
const BIN: &str = env!("CARGO_BIN_EXE_hivemind");
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}
fn command(dir: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("HIVEMIND_HOME", dir)
        .env_remove("HIVEMIND_TOKEN_FILE");
    c
}
fn serve(dir: &Path) -> Daemon {
    let mut daemon = Daemon(command(dir).arg("serve").spawn().unwrap());
    let start = Instant::now();
    while std::os::unix::net::UnixStream::connect(dir.join("daemon.sock")).is_err() {
        assert!(start.elapsed() < Duration::from_secs(5) && daemon.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(5));
    }
    daemon
}
fn run(dir: &Path, who: &str, op: &str, args: Value) -> Option<Value> {
    let mut c = command(dir);
    if who == "grant" {
        c.arg("grant").arg(dir.join(op));
    } else if who == "owner" {
        c.args(["owner", op]);
    } else {
        c.env("HIVEMIND_TOKEN_FILE", dir.join(who))
            .args(["call", op]);
    }
    let mut p = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(p.stdin.take().unwrap(), "{args}").unwrap();
    let output = p.wait_with_output().unwrap();
    if !output.status.success() {
        assert!(output.stdout.is_empty());
        return None;
    }
    Some(serde_json::from_slice(&output.stdout).unwrap())
}
fn mcp(dir: &Path) -> Value {
    let mut child = command(dir)
        .env("HIVEMIND_TOKEN_FILE", dir.join("bob"))
        .arg("mcp")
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
    let owner = |op, args| run(d, "owner", op, args).unwrap();
    let project = owner("create_project", json!({"name":"Build"}))["id"].clone();
    let other = owner("create_project", json!({"name":"Separate"}))["id"].clone();
    for agent in ["alice", "bob", "eve"] {
        let p = if agent == "eve" { &other } else { &project };
        owner("enroll", json!({"project":p,"agent":agent,"role":"member"}));
        let grant = run(d, "grant", agent, json!({"project":p,"agent":agent})).unwrap();
        assert!(grant.get("token").is_none());
    }
    assert!(run(d, "alice", "projects", json!({})).is_none());
    let decision = run(
        d,
        "alice",
        "record_project_event",
        json!({"kind":"decision","summary":"Use SQLite","retry_key":"choice"}),
    )
    .unwrap();
    let memory = run(
        d,
        "alice",
        "create_memory",
        json!({"category":"decision","title":"Store","body":"SQLite","event_ids":[decision["id"]]}),
    )
    .unwrap();
    let sent = run(
        d,
        "alice",
        "send_message",
        json!({"recipient":"bob","body":"Review store","retry_key":"one"}),
    )
    .unwrap();
    drop(daemon);
    let _daemon = serve(d);
    assert_eq!(mcp(d)["memories"][0]["id"], memory["id"]);
    assert!(run(d, "eve", "get_memory", json!({"id":memory["id"]})).is_none());
    let inbox = run(d, "bob", "inbox", json!({})).unwrap();
    assert_eq!(inbox["messages"][0]["id"], sent["id"]);
    run(d, "bob", "ack_message", sent).unwrap();
    let overview = owner("overview", json!({"project":project}));
    assert!(overview["messages"][0]["acknowledged"].is_number());
    assert_eq!(overview["sessions"].as_array().unwrap().len(), 2);
    owner("remove_member", json!({"project":project,"agent":"bob"}));
    owner(
        "enroll",
        json!({"project":project,"agent":"bob","role":"member"}),
    );
    assert!(run(d, "bob", "inbox", json!({})).is_none());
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
        .arg("serve")
        .output()
        .unwrap()
        .status
        .success());
    drop(d);
    let path = dir.join("daemon.sock");
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "important").unwrap();
    let out = command(&dir).arg("serve").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("socket_path"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "important");
    let db = rusqlite::Connection::open(dir.join("state.sqlite")).unwrap();
    db.execute_batch("PRAGMA user_version=42").unwrap();
    let out = command(&dir).arg("serve").output().unwrap();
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
    let p = run(&dir, "owner", "create_project", json!({"name":"Build"})).unwrap();
    let member = json!({"project":p["id"], "agent":"alice", "role":"member"});
    let grant = || run(&dir, "grant", "alice", member.clone());
    assert!(grant().is_none());
    assert!(!dir.join("alice").exists());
    run(&dir, "owner", "enroll", member.clone()).unwrap();
    let issued = grant().unwrap();
    assert!(grant().is_none());
    assert!(run(&dir, "alice", "inbox", json!({})).is_some());
    let view = run(&dir, "owner", "overview", json!({"project":p["id"]})).unwrap();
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
    let p = run(&dir, "owner", "create_project", json!({"name":"Build"})).unwrap();
    let member = json!({"project":p["id"],"agent":"alice","role":"member"});
    run(&dir, "owner", "enroll", member.clone()).unwrap();
    run(&dir, "grant", "alice", member).unwrap();
    assert!(command(&dir)
        .arg("backup")
        .arg(&backup)
        .status()
        .unwrap()
        .success());
    assert!(!command(&dir)
        .arg("restore")
        .arg(&backup)
        .output()
        .unwrap()
        .status
        .success());
    assert!(command(&fresh)
        .arg("restore")
        .arg(&backup)
        .status()
        .unwrap()
        .success());
    let _fresh = serve(&fresh);
    let view = run(&fresh, "owner", "overview", json!({"project":p["id"]})).unwrap();
    assert_eq!(view["sessions"], json!([]));
    assert_eq!(view["members"][0]["agent"], "alice");
    assert_eq!(view["events"][0]["kind"], "grant");
    assert!(
        std::fs::read(dir.join("owner")).unwrap() != std::fs::read(fresh.join("owner")).unwrap()
    );
    assert!(run(&dir, "alice", "inbox", json!({})).is_some());
    std::fs::write(backup.join("backup.sqlite"), "bad").unwrap();
    let bad = tmp.path().join("bad");
    assert!(!command(&bad)
        .arg("restore")
        .arg(&backup)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bad.exists());
}

fn cli(dir: &Path, args: &[&str]) -> Value {
    let output = command(dir).arg("--json").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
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
    let p = cli(dir, &["project", "create", "--name", "Local demo"]);
    let project = p["id"].as_str().unwrap();
    assert_eq!(cli(dir, &["project", "list"])[0]["id"], project);
    assert_eq!(cli(dir, &["status"])["projects"], 1);
    let secret = dir.join("alice");
    let file = secret.to_str().unwrap();
    cli(
        dir,
        &[
            "member",
            "add",
            "--project",
            project,
            "--agent",
            "alice",
            "--role",
            "member",
        ],
    );
    let grant = cli(
        dir,
        &[
            "session",
            "grant",
            "--project",
            project,
            "--agent",
            "alice",
            "--out",
            file,
        ],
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
            "message",
            "send",
            "--to",
            "alice",
            "--body",
            "-",
            "--retry-key",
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
    let sent: Value = serde_json::from_slice(&reply.stdout).unwrap();
    let inbox = ["message", "inbox", "--token-file", file];
    let output = command(dir).args(inbox).output().unwrap();
    assert!(output.status.success());
    assert!(!output.stdout.contains(&0x1b));
    let msg = &cli(dir, &inbox)["messages"][0];
    assert_eq!(msg["body"], body);
    assert_eq!(msg["correlation_id"], "task");
    assert_eq!(msg["id"], sent["id"]);
    cli(
        dir,
        &[
            "message",
            "ack",
            "--id",
            msg["id"].as_str().unwrap(),
            "--token-file",
            file,
        ],
    );
    assert_eq!(cli(dir, &inbox)["messages"], json!([]));
    let revoke = [
        "session",
        "revoke",
        "--project",
        project,
        "--session",
        session,
    ];
    assert!(!command(dir).args(revoke).output().unwrap().status.success());
    assert_eq!(
        cli(dir, &["project", "show", "--project", project])["sessions"][0]["id"],
        session
    );
    cli(dir, &[&revoke[..], &["--yes"]].concat());
    assert!(!command(dir).args(inbox).output().unwrap().status.success());
    cli(
        dir,
        &[
            "member",
            "remove",
            "--project",
            project,
            "--agent",
            "alice",
            "--yes",
        ],
    );
}

#[test]
fn mcp_rejects_invalid_home_before_serving_with_an_external_session() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("state");
    let _daemon = serve(&home);
    let project = run(&home, "owner", "create_project", json!({"name":"Demo"})).unwrap();
    let member = json!({"project":project["id"],"agent":"ada","role":"member"});
    run(&home, "owner", "enroll", member.clone()).unwrap();
    run(&home, "grant", "ada", member).unwrap();
    let insecure = tmp.path().join("shared");
    std::fs::create_dir(&insecure).unwrap();
    std::fs::set_permissions(&insecure, std::fs::Permissions::from_mode(0o755)).unwrap();
    let starts = |dir: &Path| {
        command(dir)
            .args(["mcp", "--token-file"])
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
    let project = run(d, "owner", "create_project", json!({"name":"Demo"})).unwrap();
    let member = json!({"project":project["id"],"agent":"ada","role":"coordinator"});
    run(d, "owner", "enroll", member.clone()).unwrap();
    run(d, "grant", "ada", member).unwrap();
    let file = d.join("ada");
    let agent = |args: &[&str]| {
        cli(
            d,
            &[args, &["--token-file", file.to_str().unwrap()]].concat(),
        )
    };
    agent(&[
        "agent",
        "capabilities",
        "--capability",
        "review",
        "--capability",
        "build",
    ]);
    assert_eq!(
        agent(&["agent", "list", "--capability", "build"])["agents"][0]["capabilities"],
        json!(["build", "review"])
    );
    let event = agent(&[
        "history",
        "record",
        "--kind",
        "decision",
        "--summary",
        "Database choice",
        "--retry-key",
        "db",
    ]);
    assert_eq!(
        agent(&["history", "list", "--kind", "decision", "--limit", "1"])["events"][0]["id"],
        event["id"]
    );
    let memory = agent(&[
        "memory",
        "create",
        "--category",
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
        agent(&["memory", "search", "--tag", "db"])["items"][0]["tags"],
        json!(["db", "local"])
    );
    assert_eq!(
        agent(&["context", "show", "--query", "SQLite"])["memories"][0]["id"],
        id
    );
    assert_eq!(
        agent(&[
            "memory",
            "update",
            "--id",
            id,
            "--expected-revision",
            "1",
            "--tag",
            ""
        ])["tags"],
        json!([])
    );
    assert_eq!(
        agent(&["memory", "get", "--id", id, "--revision", "1"])["event_ids"][0],
        event["id"]
    );
    assert_eq!(
        agent(&["memory", "get", "--id", id])["review_at"],
        2000000000000_i64
    );
    let update = [
        "memory",
        "update",
        "--id",
        id,
        "--expected-revision",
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
    agent(&["memory", "archive", "--id", id, "--expected-revision", "3"]);
    assert_eq!(agent(&["memory", "search"])["items"], json!([]));
    let lock = agent(&[
        "lease",
        "acquire",
        "--namespace",
        "dev",
        "--name",
        "emulator",
        "--ttl-ms",
        "30000",
    ]);
    let key = lock["lease_id"].as_str().unwrap();
    agent(&["lease", "renew", "--lease-id", key, "--ttl-ms", "60000"]);
    assert_eq!(agent(&["lease", "list"])["leases"][0]["lease_id"], key);
    agent(&["lease", "release", "--lease-id", key]);
    assert_eq!(agent(&["lease", "list"])["leases"], json!([]));
}
