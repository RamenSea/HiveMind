use serde_json::Value;
use std::{
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};
const BIN: &str = env!("CARGO_BIN_EXE_hm");
pub struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}
pub fn command(dir: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("HIVEMIND_HOME", dir)
        .env_remove("HIVEMIND_TOKEN_FILE");
    c
}
pub fn serve(dir: &Path) -> Daemon {
    let mut daemon = Daemon(
        command(dir)
            .args(["admin", "service", "start"])
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while std::os::unix::net::UnixStream::connect(dir.join("daemon.sock")).is_err() {
        assert!(start.elapsed() < Duration::from_secs(5) && daemon.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(5));
    }
    daemon
}
pub fn project(dir: &Path, name: &str) -> String {
    cli(dir, &["admin", "project", "create", name])["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
pub fn enroll(dir: &Path, p: &str, agent: &str) {
    cli(dir, &["admin", "member", "grant", p, agent]);
}
pub fn grant(dir: &Path, p: &str, agent: &str) -> std::process::Output {
    command(dir)
        .args(["--json", "admin", "session", "grant", p, agent, "--out"])
        .arg(dir.join(agent))
        .output()
        .unwrap()
}
pub fn as_agent(dir: &Path, agent: &str) -> Command {
    let mut c = command(dir);
    c.env("HIVEMIND_TOKEN_FILE", dir.join(agent)).arg("--json");
    c
}
pub fn data(output: std::process::Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    let v: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v["v"], 1);
    assert_eq!(v["ok"], true);
    v["data"].clone()
}
pub fn cli(dir: &Path, args: &[&str]) -> Value {
    let output = command(dir).arg("--json").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    data(output)
}
