use std::{
    env,
    fs::{self, File},
    io::{Read, Seek},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const PORT: &str = "55432";
const OWNER: &str = "hm_owner";
const HBA: &str = "local all hm_owner peer map=hive\nlocal sameuser all peer map=hive\n";

pub struct Cluster {
    home: String,
    data: PathBuf,
    system_id: String,
    _lock: File,
}

fn command(tool: &str) -> Result<Command> {
    let bin = [
        "/opt/homebrew/opt/postgresql@16/bin",
        "/usr/local/opt/postgresql@16/bin",
        "/usr/lib/postgresql/16/bin",
    ]
    .into_iter()
    .map(Path::new)
    .find(|p| p.join("postgres").is_file())
    .ok_or("install PostgreSQL 16 first")?;
    Ok(clean(&bin.join(tool)))
}

fn clean(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin");
    cmd
}

fn run(cmd: &mut Command) -> Result<String> {
    let mut out = tempfile::tempfile()?;
    let mut child = cmd.stdin(Stdio::null()).stdout(out.try_clone()?).spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err("PostgreSQL command failed".into());
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(35) {
            let _ = child.kill();
            child.wait()?;
            return Err("PostgreSQL command timed out; check status before retrying".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    out.rewind()?;
    let mut text = String::new();
    out.take(65536).read_to_string(&mut text)?;
    Ok(text.trim().to_owned())
}

fn private_dir(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
        return Err("expected an owner-only directory".into());
    }
    Ok(())
}

impl Cluster {
    pub fn open(init: bool) -> Result<Self> {
        let dir = match env::var_os("HIVEMIND_DB_HOME") {
            Some(s) => PathBuf::from(s),
            None => {
                PathBuf::from(env::var_os("HOME").ok_or("HOME unavailable")?).join(".hivemind-pg")
            }
        };
        if !dir.is_absolute() {
            return Err("absolute path required".into());
        }
        let parent = dir.parent().ok_or("missing parent")?.canonicalize()?;
        let path = parent.join(dir.file_name().ok_or("missing name")?);
        let home = path.to_str().ok_or("invalid path")?.to_owned();
        if home.len() > 85
            || !home
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        {
            return Err("use a short absolute path without spaces or shell metacharacters".into());
        }
        let data = path.join("data");
        let config = format!(
            "listen_addresses = ''\nport = {PORT}\nunix_socket_directories = '{home}'\nunix_socket_permissions = 0700\nmax_connections = 40\n"
        );
        let os_user = run(clean(Path::new("/usr/bin/id")).arg("-un"))?;
        if !os_user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err("unsupported owner account name".into());
        }
        let ident = format!("hive {os_user} hm_owner\nhive {os_user} /^hm_[0-9a-f]{{32}}$\n");
        let files = [
            ("postgresql.conf", config.as_str()),
            ("pg_hba.conf", HBA),
            ("pg_ident.conf", ident.as_str()),
        ];
        let marker = path.join("hivemind-cluster-v1");
        if init {
            command("initdb")?;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        private_dir(&path)?;
        let lock = File::open(&path)?;
        lock.try_lock()?;
        if init {
            run(command("initdb")?
                .args([
                    "--no-locale",
                    "-E",
                    "UTF8",
                    "-U",
                    OWNER,
                    "--auth-local=peer",
                    "--auth-host=reject",
                    "-D",
                ])
                .arg(&data))?;
            for (name, contents) in files {
                fs::write(data.join(name), contents)?;
            }
        }
        private_dir(&data)?;
        if !init && !marker.is_file() {
            return Err("unmanaged directory".into());
        }
        for (name, contents) in files {
            let p = data.join(name);
            if !fs::symlink_metadata(&p)?.is_file() || fs::read_to_string(p)? != contents {
                return Err("cluster configuration mismatch".into());
            }
        }
        if fs::read_to_string(data.join("postgresql.auto.conf"))?
            .lines()
            .any(|l| !l.trim().is_empty() && !l.starts_with('#'))
        {
            return Err("unexpected cluster overrides".into());
        }
        let info = run(command("pg_controldata")?.arg(&data))?;
        let system_id = info
            .lines()
            .find_map(|line| line.strip_prefix("Database system identifier:"))
            .ok_or("missing cluster identifier")?
            .trim()
            .parse::<u64>()?
            .to_string();
        let identity = format!("{home}\n{system_id}\n");
        if init {
            fs::write(&marker, &identity)?;
        } else if fs::read_to_string(&marker)? != identity {
            return Err("cluster identity mismatch".into());
        }
        Ok(Self {
            home,
            data,
            system_id,
            _lock: lock,
        })
    }

    pub fn start(&self) -> Result<()> {
        if self.data.join("postmaster.pid").try_exists()? && self.verify().is_ok() {
            return Ok(());
        }
        run(command("pg_ctl")?
            .arg("-D")
            .arg(&self.data)
            .args(["-w", "-t", "25", "-l"])
            .arg(self.data.join("server.log"))
            .arg("start"))?;
        self.verify()
    }

    pub fn verify(&self) -> Result<()> {
        let actual = self.sql(
            "SELECT system_identifier::text || ':' || current_setting('data_directory')
             || ':' || current_setting('listen_addresses') FROM pg_control_system()",
        )?;
        if actual != format!("{}:{}:", self.system_id, self.data.display()) {
            return Err("wrong server or unexpected TCP listener".into());
        }
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        run(command("pg_ctl")?
            .arg("-D")
            .arg(&self.data)
            .args(["-w", "-t", "25", "-m", "fast", "stop"]))?;
        Ok(())
    }

    pub fn psql(&self, database: &str, role: &str) -> Result<Command> {
        let mut shell = command("psql")?;
        shell
            .env("PGCONNECT_TIMEOUT", "3")
            .env("PSQL_HISTORY", "/dev/null")
            .args([
                "-X",
                "-w",
                "-v",
                "ON_ERROR_STOP=1",
                "-h",
                &self.home,
                "-p",
                PORT,
                "-U",
                role,
                "-d",
                database,
            ]);
        Ok(shell)
    }

    pub fn admin(&self, database: &str, sql: &str) -> Result<String> {
        run(self
            .psql(database, OWNER)?
            .env(
                "PGOPTIONS",
                "-c statement_timeout=20000 -c lock_timeout=3000",
            )
            .args(["-Aqt", "-c", sql]))
    }

    pub fn sql(&self, sql: &str) -> Result<String> {
        self.admin("postgres", sql)
    }
}
