use crate::{https, id, recovery, transport, Result};
use clap::{value_parser, Arg, ArgAction, ArgMatches, Command};
use serde_json::{json, Value};
use std::{ffi::OsString, fs, path::PathBuf};

fn group(name: &'static str, description: &'static str) -> Command {
    Command::new(name)
        .about(description)
        .subcommand_required(true)
}
fn text(name: &'static str) -> Arg {
    Arg::new(name).required(true)
}
fn path(name: &'static str) -> Arg {
    text(name).value_parser(value_parser!(PathBuf))
}
fn confirm() -> Arg {
    Arg::new("yes")
        .long("yes")
        .action(ArgAction::SetTrue)
        .required(true)
        .help("Confirm revocation and release of affected leases")
}
fn target(command: Command) -> Command {
    command.arg(text("project")).arg(text("agent"))
}
pub(super) fn command() -> Command {
    group(
        "admin",
        "Manage local installations and project access as the trusted owner",
    )
    .subcommand(Command::new("doctor").about("Check the private home, owner credential and daemon"))
    .subcommand(
        group("service", "Operate the local daemon")
            .subcommand(Command::new("start").about("Serve in the foreground until interrupted"))
            .subcommand(Command::new("status").about("Check connectivity and count projects")),
    )
    .subcommand(
        group("project", "Manage durable projects")
            .subcommand(
                Command::new("create")
                    .about("Create a project")
                    .arg(text("name")),
            )
            .subcommand(Command::new("list").about("List project names and IDs"))
            .subcommand(
                Command::new("show")
                    .about("Inspect members, sessions and recent activity")
                    .arg(text("project"))
                    .arg(Arg::new("query").long("query")),
            ),
    )
    .subcommand(
        group("member", "Manage project membership")
            .subcommand(
                target(Command::new("grant").about("Enroll an agent or change their role")).arg(
                    Arg::new("role")
                        .long("role")
                        .default_value("member")
                        .value_parser(["member", "coordinator"]),
                ),
            )
            .subcommand(
                target(Command::new("revoke").about("Remove membership and revoke all sessions"))
                    .arg(confirm()),
            ),
    )
    .subcommand(
        group("session", "Manage project credentials")
            .subcommand(
                target(
                    Command::new("grant").about("Write a session credential to a new private file"),
                )
                .arg(path("out").long("out")),
            )
            .subcommand(
                target(
                    Command::new("launch")
                        .about("Run a trusted program with a session lasting at most 24 hours"),
                )
                .arg(
                    text("program")
                        .last(true)
                        .num_args(1..)
                        .value_parser(value_parser!(OsString)),
                ),
            )
            .subcommand(
                Command::new("list")
                    .about("List active project sessions")
                    .arg(text("project")),
            )
            .subcommand(
                Command::new("revoke")
                    .about("Revoke one session")
                    .arg(text("project"))
                    .arg(text("session"))
                    .arg(confirm()),
            ),
    )
    .subcommand(
        group("state", "Manage private SQLite snapshots")
            .subcommand(
                Command::new("backup")
                    .about("Export to a new directory")
                    .arg(path("directory")),
            )
            .subcommand(
                Command::new("restore")
                    .about("Restore a trusted backup into a new HIVEMIND_HOME")
                    .arg(path("directory")),
            ),
    )
    .subcommand(
        group(
            "gateway",
            "Operate the authenticated loopback HTTPS adapter",
        )
        .subcommand(
            Command::new("serve")
                .about("Serve MCP for the selected agent session")
                .args(["port", "callback-port", "cert", "key", "approval-file"].map(path)),
        ),
    )
    .subcommand(hivemind_db::command("db"))
}

fn launch(token: &str, args: Value, opts: &ArgMatches) -> Result<()> {
    let mut argv = opts.get_many::<OsString>("program").ok_or("usage")?;
    let executable = argv.next().ok_or("usage")?;
    let path = transport::home()?.join(format!("launch-{}", id()));
    let project = args["project"].clone();
    let issued = transport::grant(token, args, &path)?;
    let exit = std::process::Command::new(executable)
        .args(argv)
        .env("HIVEMIND_TOKEN_FILE", &path)
        .status();
    let removed = fs::remove_file(path);
    match transport::request(
        token,
        "revoke",
        json!({"project":project,"session":issued["session"]}),
    ) {
        Ok(_) | Err(crate::Error("not_found")) => (),
        Err(_) => return Err("cleanup_failed".into()),
    }
    removed?;
    if !exit?.success() {
        return Err("child_failed".into());
    }
    Ok(())
}

pub(super) fn execute(opts: &ArgMatches) -> Result<Option<Value>> {
    let json = opts.get_flag("json");
    let (group, sub) = opts.subcommand().ok_or("usage")?;
    if group != "gateway" && opts.contains_id("token-file") {
        return Err("usage".into());
    }
    let (verb, m) = sub.subcommand().unwrap_or(("", sub));
    if json
        && matches!(
            (group, verb),
            ("service", "start") | ("gateway", "serve") | ("session", "launch") | ("db", "connect")
        )
    {
        return Err("interactive_command".into());
    }
    let path = |key: &str| m.get_one::<PathBuf>(key).ok_or("usage");
    match (group, verb) {
        ("service", "start") => return transport::serve(&transport::home()?).map(|_| None),
        ("gateway", "serve") => {
            let argv = ["port", "callback-port", "cert", "key", "approval-file"]
                .map(|key| m.get_one::<PathBuf>(key).unwrap().clone().into_os_string());
            return https::run(
                transport::agent_token(opts.get_one("token-file"))?,
                argv.into(),
            )
            .map(|_| None);
        }
        ("db", _) => {
            return hivemind_db::execute(sub)
                .map(|data| {
                    Some(if data.is_null() {
                        json!({"completed":true})
                    } else {
                        data
                    })
                })
                .map_err(|e| {
                    if !json {
                        eprintln!("{e}");
                    }
                    crate::Error("database")
                })
        }
        ("state", _) => {
            let home = transport::home()?;
            let backup = path("directory")?;
            let restore = verb == "restore";
            let (src, dst) = if restore {
                (backup, &home)
            } else {
                (&home, backup)
            };
            transport::private(src, true)?;
            recovery::copy_store(src, dst, restore)?;
            return Ok(Some(json!({"directory":dst.to_string_lossy()})));
        }
        _ => (),
    }
    let token = transport::owner_token()?;
    let request = |op, args| transport::request(&token, op, args);
    let mut args = json!({});
    for key in ["project", "name", "agent", "role", "session", "query"] {
        if let Ok(Some(v)) = m.try_get_one::<String>(key) {
            args[key] = json!(v);
        }
    }
    let data = match (group, verb) {
        ("doctor", "") | ("service", "status") => {
            let projects = request("projects", args)?;
            json!({"daemon":"online","projects":projects.as_array().ok_or("invalid")?.len(),"home":transport::home()?.to_string_lossy(),"owner":"authenticated"})
        }
        ("project", "create") => request("create_project", args)?,
        ("project", "list") => request("projects", args)?,
        ("project", "show") => request("overview", args)?,
        ("member", "grant") => request("enroll", args)?,
        ("member", "revoke") => request("remove_member", args)?,
        ("session", "list") => request("overview", args)?["sessions"].take(),
        ("session", "grant") => transport::grant(&token, args, path("out")?)?,
        ("session", "launch") => {
            args["temporary"] = json!(true);
            return launch(&token, args, m).map(|_| None);
        }
        ("session", "revoke") => request("revoke", args)?,
        _ => return Err("usage".into()),
    };
    Ok(Some(data))
}
