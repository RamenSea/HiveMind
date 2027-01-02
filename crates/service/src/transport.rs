use super::*;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub const REQUEST: usize = 65536;
const PROTOCOL: u64 = 1;
const RESPONSE: usize = 262144;
const TIMEOUT: Duration = Duration::from_secs(3);
pub fn home() -> Result<PathBuf> {
    let dir = if let Some(d) = env::var_os("HIVEMIND_HOME") {
        PathBuf::from(d)
    } else {
        PathBuf::from(env::var_os("HOME").ok_or("home")?).join(".hivemind")
    };
    if !dir.is_absolute() {
        return Err("home".into());
    }
    Ok(dir)
}
pub fn private(path: &Path, dir: bool) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
        || (if dir { !m.is_dir() } else { !m.is_file() })
    {
        return Err("denied".into());
    }
    Ok(())
}
fn read_key(path: &Path, prefix: &str) -> Result<String> {
    private(path, false)?;
    let mut token = String::new();
    File::open(path)?.take(128).read_to_string(&mut token)?;
    if !token.starts_with(prefix) || token.len() != prefix.len() + 72 {
        return Err("denied".into());
    }
    Ok(token)
}
pub fn create(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?)
}
fn parse(buf: &[u8]) -> Result<Value> {
    serde_json::from_slice(buf).map_err(|_| "invalid".into())
}
fn receive(stream: &mut UnixStream, max: usize) -> Result<Value> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        stream.set_read_timeout(Some(TIMEOUT.checked_sub(start.elapsed()).ok_or("timeout")?))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err("io".into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max {
            return Err("too_large".into());
        }
        if buf.contains(&b'\n') {
            return parse(&buf);
        }
    }
}
fn send(stream: &mut UnixStream, mut data: String) -> Result<()> {
    data.push('\n');
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(data.as_bytes())?;
    Ok(())
}
pub fn request(token: &str, op: &str, args: Value) -> Result<Value> {
    let dir = home()?;
    private(&dir, true)?;
    let mut stream = UnixStream::connect(dir.join("daemon.sock"))?;
    // Older daemons dispatch on "op" and ignore new fields such as temporary.
    // Omitting that key makes them reject the request before any mutation.
    let req = json!({"v":PROTOCOL,"token":token,"operation":op,"args":args}).to_string();
    if req.len() >= REQUEST {
        return Err("too_large".into());
    }
    send(&mut stream, req)?;
    let mut response = receive(&mut stream, RESPONSE)?;
    if let Some(err) = response["error"].as_str() {
        return Err(match err {
            "denied" => "denied",
            "not_found" => "not_found",
            "conflict" => "conflict",
            "invalid" => "invalid",
            "invalid_cursor" => "invalid_cursor",
            "too_large" => "too_large",
            "lease_lost" => "lease_lost",
            "busy" => "busy",
            "capacity" => "capacity",
            "storage" => "storage",
            "unknown_operation" => "unknown_operation",
            _ => "rejected",
        }
        .into());
    }
    response
        .get_mut("result")
        .map(Value::take)
        .ok_or("invalid".into())
}
pub fn elapsed() -> Duration {
    #[cfg(target_os = "linux")]
    let clock = rustix::time::ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    let clock = rustix::time::ClockId::Monotonic;
    let t = rustix::time::clock_gettime(clock);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

fn handle(db: &mut Connection, owner: &[u8], req: &Value) -> Result<String> {
    if req["v"] != PROTOCOL || req.get("op").is_some() {
        return Err("invalid".into());
    }
    let token = field(req, "token", 128)?;
    let op = field(req, "operation", 64)?;
    let args = &req["args"];
    if !args.is_object() {
        return Err("invalid".into());
    }
    let tx = db.transaction()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "clock")?
        .as_millis() as i64;
    let tick = elapsed().as_millis() as i64;
    registry::expire(&tx, now)?;
    let result = if digest(token) == owner {
        registry::admin(&tx, op, args, now, tick)?
    } else {
        let a = registry::actor(&tx, token, now, tick)?;
        reliability::call(&tx, &a, op, args)?
    };
    let reply = json!({"result":result}).to_string();
    if reply.len() >= RESPONSE {
        return Err("too_large".into());
    }
    tx.commit()?;
    Ok(reply)
}
pub(crate) fn create_owner(key: &Path) -> Result<()> {
    let mut f = create(key)?;
    write!(f, "owner-{}{}", id(), id())?;
    f.sync_all()?;
    Ok(())
}
pub(crate) fn lock_directory(dir: &Path) -> Result<File> {
    private(dir, true)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("lock"))?;
    lock.try_lock().map_err(|_| "already_running")?;
    Ok(lock)
}
pub fn serve(dir: &Path) -> Result<()> {
    if !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    let _lock = lock_directory(dir)?;
    if dir.join("backup.sqlite").try_exists()? || dir.join("staging.sqlite").try_exists()? {
        return Err("snapshot_directory".into());
    }
    let key = dir.join("owner");
    let store = dir.join("state.sqlite");
    if !key.try_exists()? && !store.try_exists()? {
        create_owner(&key)?;
    }
    let owner = digest(&read_key(&key, "owner-")?);
    let mut db = Connection::open(store)?;
    init(&mut db)?;
    let socket = dir.join("daemon.sock");
    if socket.try_exists()? {
        if !fs::symlink_metadata(&socket)?.file_type().is_socket() {
            return Err("socket_path".into());
        }
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(socket)?;
    for incoming in listener.incoming() {
        let mut stream = incoming?;
        let reply = receive(&mut stream, REQUEST)
            .and_then(|v| handle(&mut db, &owner, &v))
            .unwrap_or_else(|e| json!({"error":e.0}).to_string());
        let _ = send(&mut stream, reply);
    }
    Ok(())
}
pub fn grant(owner: &str, args: Value, destination: &Path) -> Result<Value> {
    match fs::symlink_metadata(destination) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        _ => return Err("io".into()),
    }
    let staging = destination.with_file_name(format!(".hivemind-{}", id()));
    let mut file = create(&staging)?;
    let project = args["project"].clone();
    let result = (|| {
        let issued = request(owner, "grant", args)?;
        let session = field(&issued, "session", 36)?;
        let mut publish = || -> Result<()> {
            file.write_all(field(&issued, "token", 128)?.as_bytes())?;
            file.sync_all()?;
            fs::hard_link(&staging, destination)?;
            Ok(())
        };
        if let Err(e) = publish() {
            request(
                owner,
                "revoke",
                json!({"project":project,"session":session}),
            )?;
            return Err(e);
        }
        Ok(json!({"session": session}))
    })();
    fs::remove_file(&staging)?;
    result
}

pub fn owner_token() -> Result<String> {
    let dir = home()?;
    private(&dir, true)?;
    read_key(&dir.join("owner"), "owner-")
}

pub fn agent_token(file: Option<&PathBuf>) -> Result<String> {
    private(&home()?, true)?;
    let path = file
        .cloned()
        .or_else(|| env::var_os("HIVEMIND_TOKEN_FILE").map(PathBuf::from))
        .ok_or("denied")?;
    read_key(&path, "session-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_wire_requests_cannot_issue_sessions() {
        let mut world = test_support::World::new();
        let owner = digest("owner");
        let args = json!({"project":"p","agent":"alice","temporary":true});
        for request in [
            json!({"token":"owner","op":"grant","args":args}),
            json!({"token":"owner","operation":"grant","args":args}),
            json!({"v":2,"token":"owner","operation":"grant","args":args}),
        ] {
            assert!(handle(&mut world.db, &owner, &request).is_err());
        }
        assert_eq!(
            world
                .db
                .query_row("SELECT count(*) FROM temporary_sessions", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
