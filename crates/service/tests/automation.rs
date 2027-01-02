mod common;
use common::*;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::{symlink, PermissionsExt},
        net::UnixListener,
    },
    process::{Output, Stdio},
    time::{Duration, Instant},
};

fn failure(output: Output, status: i32, code: &str) {
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["v"], 1);
    assert_eq!(result["ok"], false);
    assert_eq!(result["error"]["code"], code);
    assert_eq!(result["error"]["retryable"], false);
    assert!(!result["error"]["hint"].as_str().unwrap().is_empty());
    assert!(result.get("data").is_none());
}

#[test]
fn offline_help_and_json_failures_need_no_credentials_or_writable_home() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("absent");
    let matches = cli(&home, &["help", "--search", "wait inbox"]);
    assert_eq!(matches[0]["invoke"], "hm inbox");
    assert_eq!(matches[0]["access"], "session");
    let run = |args: &[&str]| command(&home).args(args).output().unwrap();
    failure(run(&["--json", "inbox"]), 3, "unauthenticated");
    failure(run(&["inbox", "--wait", "0s", "--json"]), 2, "usage");
    failure(run(&["--json", "mcp", "serve"]), 2, "interactive_command");
    let gateway = run(&[
        "admin", "gateway", "serve", "8443", "8484", "cert", "key", "approval",
    ]);
    assert_eq!(gateway.status.code(), Some(3));
    assert!(!home.exists());
}

#[test]
fn wait_rechecks_the_original_session_even_when_the_token_file_changes() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("state");
    let _daemon = serve(&home);
    let project = project(&home, "App");
    enroll(&home, &project, "alice");
    let session = data(grant(&home, &project, "alice"));

    // Hold the first poll at the socket boundary. This avoids racing startup
    // or depending on the CLI's sleep interval to revoke a session in flight.
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = tmp.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut child = as_agent(&home, "alice")
        .env("HIVEMIND_HOME", tmp.path())
        .args(["inbox", "--wait", "2s"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut first = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    start.elapsed() < Duration::from_secs(3) && child.try_wait().unwrap().is_none()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    first.set_nonblocking(false).unwrap();
    first
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = Vec::new();
    BufReader::new(&first)
        .read_until(b'\n', &mut request)
        .unwrap();
    let mut daemon = std::os::unix::net::UnixStream::connect(home.join("daemon.sock")).unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    daemon.write_all(&request).unwrap();
    let mut response = Vec::new();
    BufReader::new(daemon)
        .read_until(b'\n', &mut response)
        .unwrap();
    cli(
        &home,
        &[
            "admin",
            "session",
            "revoke",
            &project,
            session["session"].as_str().unwrap(),
            "--yes",
        ],
    );
    std::fs::remove_file(home.join("alice")).unwrap();
    data(grant(&home, &project, "alice"));
    std::fs::remove_file(&socket).unwrap();
    symlink(home.join("daemon.sock"), &socket).unwrap();
    first.write_all(&response).unwrap();
    failure(child.wait_with_output().unwrap(), 4, "denied");
}

#[test]
fn duplicate_send_and_conflicting_retry_only_deliver_once() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("state");
    let _daemon = serve(&home);
    let project = project(&home, "App");
    enroll(&home, &project, "alice");
    data(grant(&home, &project, "alice"));
    let run = |args: &[&str]| as_agent(&home, "alice").args(args).output().unwrap();
    let send = ["send", "alice", "--key", "ping", "--body", "hello"];
    assert_eq!(data(run(&send)), data(run(&send)));
    failure(
        run(&["send", "alice", "--key", "ping", "--body", "changed"]),
        6,
        "conflict",
    );
    assert_eq!(
        data(run(&["inbox"]))["messages"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn launch_binds_a_private_session_and_revokes_even_after_spawn_failure() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("state");
    let _daemon = serve(&home);
    let project = project(&home, "App");
    enroll(&home, &project, "alice");
    let launch = |program: &str| {
        command(&home)
            .args([
                "admin", "session", "launch", &project, "alice", "--", program, "--json", "whoami",
            ])
            .output()
            .unwrap()
    };
    let who = data(launch(env!("CARGO_BIN_EXE_hm")));
    assert_eq!(who["project"], project);
    assert_eq!(who["agent"], "alice");
    assert!(!launch("/no/such/hm-program").status.success());
    assert_eq!(
        cli(&home, &["admin", "session", "list", &project]),
        serde_json::json!([])
    );
    assert!(std::fs::read_dir(&home).unwrap().all(|f| !f
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with("launch-")));
    failure(
        command(&home)
            .args([
                "--json",
                "--token-file",
                "unused",
                "admin",
                "project",
                "list",
            ])
            .output()
            .unwrap(),
        2,
        "usage",
    );
}
