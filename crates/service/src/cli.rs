use crate::{
    https, mcp,
    operations::{Kind, Tool, TOOLS},
    recovery, transport, Result,
};
use clap::{value_parser, Arg, ArgAction, ArgMatches, Command};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
};

const OWNER: &[Tool] = &[
    Tool {
        name: "projects",
        description: "List projects and IDs",
        required: &[],
        fields: &[],
    },
    Tool {
        name: "create_project",
        description: "Create a new project",
        required: &["name"],
        fields: &[("name", Kind::Text)],
    },
    Tool {
        name: "overview",
        description: "Inspect project members, sessions, deliveries, leases and recent activity",
        required: &["project"],
        fields: &[("project", Kind::Text), ("query", Kind::Text)],
    },
    Tool {
        name: "enroll",
        description: "Enroll an agent or change its role",
        required: &["project", "agent", "role"],
        fields: &[
            ("project", Kind::Text),
            ("agent", Kind::Text),
            ("role", Kind::Text),
        ],
    },
    Tool {
        name: "remove_member",
        description: "Remove a member and revoke all its sessions in this project",
        required: &["project", "agent"],
        fields: &[("project", Kind::Text), ("agent", Kind::Text)],
    },
    Tool {
        name: "grant",
        description: "Issue a session into a new private file",
        required: &["project", "agent"],
        fields: &[("project", Kind::Text), ("agent", Kind::Text)],
    },
    Tool {
        name: "revoke",
        description: "Revoke one session and its leases",
        required: &["project", "session"],
        fields: &[("project", Kind::Text), ("session", Kind::Text)],
    },
];

fn route(name: &str) -> (&'static str, &'static str) {
    match name {
        "projects" => ("project", "list"),
        "create_project" => ("project", "create"),
        "overview" => ("project", "show"),
        "enroll" => ("member", "add"),
        "remove_member" => ("member", "remove"),
        "grant" => ("session", "grant"),
        "revoke" => ("session", "revoke"),
        "list_agents" => ("agent", "list"),
        "set_capabilities" => ("agent", "capabilities"),
        "send_message" => ("message", "send"),
        "ack_message" => ("message", "ack"),
        "inbox" => ("message", "inbox"),
        "create_memory" => ("memory", "create"),
        "get_memory" => ("memory", "get"),
        "update_memory" => ("memory", "update"),
        "archive_memory" => ("memory", "archive"),
        "search_project_memory" => ("memory", "search"),
        "record_project_event" => ("history", "record"),
        "get_project_history" => ("history", "list"),
        "get_project_context" => ("context", "show"),
        "acquire_lease" => ("lease", "acquire"),
        "renew_lease" => ("lease", "renew"),
        "release_lease" => ("lease", "release"),
        "list_leases" => ("lease", "list"),
        _ => unreachable!("missing CLI operation: {name}"),
    }
}

fn path(name: &'static str) -> Arg {
    Arg::new(name)
        .required(true)
        .value_parser(value_parser!(PathBuf))
}
fn token_file() -> Arg {
    path("token-file")
        .long("token-file")
        .required(false)
        .help("Private session file (default HIVEMIND_TOKEN_FILE)")
}
fn option(key: &'static str, kind: Kind) -> Arg {
    let flag = match key {
        "tags" => "tag",
        "sources" => "source",
        "event_ids" => "event-id",
        "capabilities" => "capability",
        "recipient" => "to",
        _ => key,
    };
    let arg = Arg::new(key)
        .long(flag.replace('_', "-"))
        .value_name(flag.to_ascii_uppercase());
    match kind {
        Kind::Integer => {
            let arg = arg.value_parser(value_parser!(i64));
            match key {
                "ttl_ms" => arg.help("Lease duration in milliseconds (1 to 3600000)"),
                "review_at" => arg.help("Review timestamp in Unix milliseconds"),
                "expected_revision" => {
                    arg.help("Current revision, required to prevent stale writes")
                }
                "revision" => arg.help("Read an earlier revision by number"),
                "limit" => arg.help("Maximum entries in this page"),
                "after" => arg.help("Sequence cursor returned in next"),
                "before" => arg.help("Memory cursor returned in next_before"),
                _ => arg,
            }
        }
        Kind::Strings => arg
            .action(ArgAction::Append)
            .help("Repeat for multiple values. Pass an empty string to clear"),
        Kind::Text => match key {
            "body" | "summary" => arg.help("Use - to read UTF-8 from stdin"),
            "project" => arg.help("Project ID from project list"),
            "retry_key" => {
                arg.help("Stable key for this operation. Reuse only for identical retries")
            }
            "category" => {
                arg.help("decision, convention, preference, fact, task_context, handoff or lesson")
            }
            "role" => arg
                .value_parser(["coordinator", "member"])
                .help("Membership role"),
            "recipient" => arg.help("Agent name in this project"),
            "agent" => arg.help("Agent name"),
            "name" => arg.help("Project or resource name"),
            "namespace" => arg.help("Resource namespace within the project"),
            "capability" => arg.help("Exact, case-sensitive capability label"),
            "correlation_id" => arg.help("Optional reference shared by related messages"),
            "query" => arg.help("Search active memories by text"),
            "kind" => arg.help("Event kind. Record decision, milestone, handoff or activity"),
            "tag" => arg.help("Find memories with this tag"),
            "title" => arg.help("Memory title"),
            "lease_id" => arg.help("Acquisition ID from lease acquire"),
            "session" => arg.help("Session ID from project show"),
            "after" => arg.help("Lease cursor returned in next"),
            "id" => arg.help("Message or memory ID"),
            "superseded_by" => arg.help("ID of the replacement memory"),
            _ => arg,
        },
    }
}

fn command() -> Command {
    let intro = "HIVEMIND_HOME selects the state directory (default ~/.hivemind).
Agent commands use HIVEMIND_TOKEN_FILE or --token-file.

Run hivemind serve in one terminal. In a second terminal, use the project ID
returned by the first command in place of ID.

  hivemind project create --name Demo
  hivemind member add --project ID --agent alice --role member
  hivemind session grant --project ID --agent alice --out ~/.hivemind/alice
  hivemind message inbox --token-file ~/.hivemind/alice";
    let mut app = Command::new("hivemind")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Coordinate local agents, projects and shared resources")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(
            Arg::new("json")
                .long("json")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("Print command results as JSON"),
        )
        .after_help(intro)
        .subcommand(
            Command::new("serve").about("Run the foreground daemon on its private Unix socket"),
        )
        .subcommand(Command::new("status").about("Check the local daemon using owner credentials"))
        .subcommand(
            Command::new("whoami")
                .about("Show the authenticated agent, role, session and project")
                .arg(token_file()),
        )
        .subcommand(
            Command::new("completions")
                .about("Generate a shell completion script")
                .arg(
                    Arg::new("shell")
                        .required(true)
                        .value_parser(value_parser!(clap_complete::Shell)),
                ),
        );
    for (group, about) in [
        ("project", "Create, list and inspect projects (owner)"),
        ("member", "Manage project membership (owner)"),
        ("session", "Issue or revoke credentials (owner)"),
        ("agent", "Find teammates and advertise capabilities"),
        ("message", "Send, receive and acknowledge durable messages"),
        ("memory", "Curate and search revisioned project knowledge"),
        ("history", "Record and query project events"),
        ("context", "Retrieve a compact project brief"),
        ("lease", "Coordinate exclusive access to resources"),
    ] {
        let mut cmd = Command::new(group)
            .about(about)
            .subcommand_required(true)
            .arg_required_else_help(true);
        for (tools, owner) in [(OWNER, true), (TOOLS, false)] {
            for tool in tools {
                let (parent, verb) = route(tool.name);
                if group != parent {
                    continue;
                }
                let mut action = Command::new(verb).about(tool.description);
                for &(key, kind) in tool.fields {
                    action = action.arg(option(key, kind).required(tool.required.contains(&key)));
                }
                if !owner {
                    action = action.arg(token_file())
                }
                if tool.name == "update_memory" {
                    action = action.arg(
                        Arg::new("clear-review-at")
                            .long("clear-review-at")
                            .action(ArgAction::SetTrue)
                            .conflicts_with("review_at")
                            .help("Remove the scheduled review date"),
                    )
                }
                if tool.name == "grant" {
                    action = action.arg(
                        path("out")
                            .long("out")
                            .help("New token file. Existing paths are never overwritten"),
                    )
                }
                if matches!(tool.name, "revoke" | "remove_member") {
                    action = action.arg(
                        Arg::new("yes")
                            .long("yes")
                            .required(true)
                            .action(ArgAction::SetTrue)
                            .help("Confirm revocation"),
                    )
                }
                cmd = cmd.subcommand(action);
            }
        }
        app = app.subcommand(cmd);
    }
    app.subcommand(hivemind_db::command("db"))
        .subcommand(
            Command::new("backup")
                .about("Export a snapshot to a new private directory")
                .arg(path("directory")),
        )
        .subcommand(
            Command::new("restore")
                .about("Restore a trusted snapshot into a new HIVEMIND_HOME")
                .arg(path("directory")),
        )
        .subcommand(
            Command::new("mcp")
                .about("Run the MCP stdio adapter")
                .arg(token_file()),
        )
        .subcommand(
            Command::new("https")
                .about("Run the loopback OAuth MCP gateway for this session")
                .arg(token_file())
                .args(["port", "callback-port", "cert", "key", "approval-file"].map(path)),
        )
        .subcommand(
            Command::new("owner")
                .about("Run an owner operation with JSON on stdin")
                .arg(Arg::new("operation").required(true)),
        )
        .subcommand(
            Command::new("call")
                .about("Run an agent operation with JSON on stdin")
                .arg(Arg::new("operation").required(true))
                .arg(token_file()),
        )
        .subcommand(
            Command::new("grant")
                .about("Issue a session from JSON on stdin")
                .arg(path("out")),
        )
}

fn stdin() -> Result<String> {
    let mut data = Vec::new();
    io::stdin()
        .take(transport::REQUEST as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > transport::REQUEST {
        return Err("too_large".into());
    }
    String::from_utf8(data).map_err(|_| "invalid".into())
}

fn parameters(tool: &Tool, opts: &ArgMatches) -> Result<Value> {
    let mut args = json!({});
    for &(key, kind) in tool.fields {
        if !opts.contains_id(key) {
            continue;
        }
        args[key] = match kind {
            Kind::Text => {
                let s = opts.get_one::<String>(key).unwrap();
                if matches!(key, "body" | "summary") && s == "-" {
                    Value::String(stdin()?)
                } else {
                    json!(s)
                }
            }
            Kind::Integer => json!(opts.get_one::<i64>(key)),
            Kind::Strings => {
                let values = opts
                    .get_many::<String>(key)
                    .unwrap()
                    .map(String::as_str)
                    .collect::<Vec<_>>();
                if values == [""] {
                    json!([])
                } else {
                    json!(values)
                }
            }
        };
    }
    if tool.name == "update_memory" && opts.get_flag("clear-review-at") {
        args["review_at"] = Value::Null;
    }
    Ok(args)
}

fn agent(opts: &ArgMatches) -> Result<String> {
    transport::agent_token(opts.get_one("token-file"))
}

fn invoke(op: &str, opts: &ArgMatches, args: Value, owner: bool) -> Result<Value> {
    let token = if owner {
        transport::owner_token()?
    } else {
        agent(opts)?
    };
    if op == "grant" {
        let file = opts.get_one::<PathBuf>("out").ok_or("usage")?;
        return transport::grant(&token, args, file);
    }
    transport::request(&token, op, args)
}

fn execute(cmd: &str, opts: &ArgMatches) -> Result<Value> {
    match cmd {
        "status" => {
            let projects = transport::request(&transport::owner_token()?, "projects", json!({}))?;
            Ok(
                json!({"daemon":"online","projects":projects.as_array().ok_or("invalid")?.len(),"home":transport::home()?.to_string_lossy()}),
            )
        }
        "whoami" => transport::request(&agent(opts)?, "session_status", json!({})),
        "owner" | "call" | "grant" => {
            let op = if cmd == "grant" {
                "grant"
            } else {
                opts.get_one::<String>("operation").ok_or("usage")?
            };
            if cmd != "grant" && op == "grant" {
                return Err("usage".into());
            }
            let args = serde_json::from_str(&stdin()?).map_err(|_| "invalid")?;
            invoke(op, opts, args, cmd != "call")
        }
        "restore" | "backup" => {
            let home = transport::home()?;
            let backup = opts.get_one::<PathBuf>("directory").unwrap();
            let (source, dest) = if cmd == "restore" {
                (backup, &home)
            } else {
                (&home, backup)
            };
            transport::private(source, true)?;
            recovery::copy_store(source, dest, cmd == "restore")?;
            Ok(json!({"directory":dest.to_string_lossy()}))
        }
        _ => {
            let (verb, fields) = opts.subcommand().ok_or("usage")?;
            for (tools, owner) in [(OWNER, true), (TOOLS, false)] {
                if let Some(tool) = tools.iter().find(|t| route(t.name) == (cmd, verb)) {
                    return invoke(tool.name, fields, parameters(tool, fields)?, owner);
                }
            }
            Err("usage".into())
        }
    }
}

fn render(value: &Value, indent: usize, out: &mut impl Write) -> io::Result<()> {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, item) in fields {
                write!(out, "{:indent$}{}: ", "", key)?;
                if matches!(item,Value::Array(v) if !v.is_empty()) || item.is_object() {
                    writeln!(out)?;
                }
                render(item, indent + 2, out)?;
            }
            Ok(())
        }
        Value::Array(items) if !items.is_empty() => {
            for (i, item) in items.iter().enumerate() {
                if item.is_object() {
                    if i != 0 {
                        writeln!(out)?;
                    }
                } else {
                    write!(out, "{:indent$}- ", "")?;
                }
                render(item, indent, out)?;
            }
            Ok(())
        }
        Value::String(s) => writeln!(out, "{}", s.escape_debug()),
        Value::Null => writeln!(out, "-"),
        _ => writeln!(out, "{value}"),
    }
}

pub fn run() -> Result<()> {
    let args = command().get_matches();
    let (cmd, opts) = args.subcommand().ok_or("usage")?;
    let json = args.get_flag("json");
    let result = match cmd {
        "completions" => {
            let shell = *opts
                .get_one::<clap_complete::Shell>("shell")
                .ok_or("usage")?;
            clap_complete::generate(shell, &mut command(), "hivemind", &mut io::stdout().lock());
            return Ok(());
        }
        "serve" => return transport::serve(&transport::home()?),
        "mcp" => return mcp::run(&agent(opts)?),
        "https" => {
            let argv = ["port", "callback-port", "cert", "key", "approval-file"].map(|key| {
                opts.get_one::<PathBuf>(key)
                    .unwrap()
                    .clone()
                    .into_os_string()
            });
            return https::run(agent(opts)?, argv.into());
        }
        "db" => {
            if json && opts.subcommand_name() == Some("connect") {
                return Err("interactive_command".into());
            }
            match hivemind_db::execute(opts) {
                Ok(Value::Null) => json!({"ok":true}),
                Ok(data) => data,
                Err(e) => {
                    eprintln!("{e}");
                    return Err("database".into());
                }
            }
        }
        _ => execute(cmd, opts).inspect_err(|err| {
            if !matches!(cmd, "owner" | "grant" | "call") && !json {
                hint(cmd, err.0);
            }
        })?,
    };
    let mut stdout = io::stdout().lock();
    if json || matches!(cmd, "owner" | "call" | "grant") {
        writeln!(stdout, "{result}")?;
    } else if !matches!(cmd, "backup" | "restore") {
        render(&result, 0, &mut stdout)?;
    }
    Ok(())
}

fn hint(cmd: &str, code: &str) {
    let message=match code{
        "io" if cmd=="session" => "Check the daemon and file paths. Grants need a new output path.",
        "io" if matches!(cmd,"backup"|"restore")=> "Check the source and use a new destination directory.",
        "io" => "Check HIVEMIND_HOME, the credential file and whether hivemind serve is running.",
        "denied"=>"Check membership and credential permissions. Agent commands need --token-file or HIVEMIND_TOKEN_FILE.",
        "conflict"=>"Check the expected revision or whether a retry key was reused for different input.",
        "not_found"=>"Check that the ID or recipient exists in this project.",
        _=>return,
    };
    eprintln!("{message}");
}
