mod admin;
mod agent;
mod discovery;

use crate::{mcp, transport, Result};
use clap::{value_parser, Arg, ArgAction, ArgMatches, Command};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

fn command() -> Command {
    let cmd = Command::new("hm")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Coordinate local agents in a HiveMind project")
        .disable_help_subcommand(true)
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(
            Arg::new("json")
                .long("json")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("Emit a versioned JSON result or error"),
        )
        .arg(
            Arg::new("token-file")
                .long("token-file")
                .value_parser(value_parser!(PathBuf))
                .global(true)
                .help("Private agent session file (default HIVEMIND_TOKEN_FILE)"),
        )
        .subcommand(Command::new("whoami").about("Verify the selected agent session and project"))
        .after_help(
            "Start with hm brief to review pending messages and recent decisions.
Search offline with hm help --search WORDS.
Set HIVEMIND_HOME to select a private state directory.",
        );
    agent::commands(cmd)
        .subcommand(
            Command::new("mcp")
                .about("Connect a restricted MCP client")
                .subcommand_required(true)
                .subcommand(
                    Command::new("serve").about("Run a session-scoped MCP adapter on stdio"),
                ),
        )
        .subcommand(admin::command())
        .subcommand(
            Command::new("completions")
                .about("Generate shell completions")
                .arg(
                    Arg::new("shell")
                        .required(true)
                        .value_parser(value_parser!(clap_complete::Shell)),
                ),
        )
        .subcommand(discovery::command())
}

fn session(opts: &ArgMatches) -> Result<String> {
    let file = opts.get_one::<PathBuf>("token-file");
    if file.is_none() && std::env::var_os("HIVEMIND_TOKEN_FILE").is_none() {
        return Err("unauthenticated".into());
    }
    transport::agent_token(file)
}

fn execute(args: &ArgMatches) -> Result<Option<Value>> {
    let (cmd, opts) = args.subcommand().ok_or("usage")?;
    match cmd {
        "mcp" | "completions" if args.get_flag("json") => Err("interactive_command".into()),
        "completions" => {
            let shell = *opts
                .get_one::<clap_complete::Shell>("shell")
                .ok_or("usage")?;
            clap_complete::generate(shell, &mut command(), "hm", &mut io::stdout().lock());
            Ok(None)
        }
        "mcp" => mcp::run(&session(opts)?).map(|_| None),
        "admin" => admin::execute(opts),
        "help" => discovery::execute(opts),
        "whoami" => transport::request(&session(opts)?, "session_status", json!({})).map(Some),
        _ => agent::execute(cmd, opts).map(Some),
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

fn failure(code: &str) -> (u8, bool, &'static str) {
    match code {
        "invalid_cursor" => (2,false,"Restart without the cursor, then keep the same identity and filters on subsequent pages."),
        "usage" | "invalid" | "too_large" | "unknown_operation" => (
            2,
            false,
            "Check the command's --help and any supplied cursor or input.",
        ),
        "interactive_command" => (
            2,
            false,
            "Omit --json for commands that own the terminal or protocol stream.",
        ),
        "cleanup_failed" => (7, false, "Check hm admin session list PROJECT and revoke any leftover launch session."),
        "child_failed" => (8, false, "The launched program failed. Check its output before retrying."),
        "home" => (2, false, "Use an absolute HIVEMIND_HOME path."),
        "unauthenticated" => (3, false, "Supply --token-file or set HIVEMIND_TOKEN_FILE."),
        "denied" => (
            4,
            false,
            "Check permissions, project membership and session validity.",
        ),
        "not_found" => (5, false, "Check the identifier in this project."),
        "conflict" => (
            6,
            false,
            "Inspect the current revision and check the key was only used for identical requests.",
        ),
        "lease_lost" => (
            6,
            false,
            "Stop protected work and reacquire the lease with a fresh key.",
        ),
        "busy" | "capacity" => (
            7,
            true,
            "Wait before retrying with the same request and key.",
        ),
        "timeout" | "io" => (
            7,
            false,
            "Check paths, permissions and daemon availability. Verify any effects before retrying.",
        ),
        _ => (8, false, "Check the local service using hm admin doctor."),
    }
}

fn render_brief(value: &Value, out: &mut impl Write) -> io::Result<()> {
    let text = |k: &str| value[k].as_str().unwrap_or_default().escape_debug();
    writeln!(
        out,
        "{} ({}) in project {}",
        text("agent"),
        text("role"),
        text("project")
    )?;
    writeln!(out, "Session  {}", text("session"))?;
    writeln!(out, "Pending  {}", value["pending"])?;
    for key in ["messages", "memories", "leases", "events"] {
        if let Some(rows) = value[key].as_array().filter(|r| !r.is_empty()) {
            writeln!(out, "\n{key}")?;
            for item in rows {
                render(item, 2, out)?;
            }
        }
    }
    writeln!(out, "\nActivity watermark  {}", text("watermark"))?;
    if value["truncated"] == true {
        writeln!(
            out,
            "More available via hm inbox, hm memory find, hm lease list or hm activity."
        )?;
    }
    if let Some(id) = value["messages"][0]["id"]
        .as_str()
        .and_then(|v| uuid::Uuid::parse_str(v).ok())
    {
        writeln!(out, "Next  hm read {id}")?;
    }
    Ok(())
}

fn finish(result: Result<Option<Value>>, json: bool, out: &mut impl Write) -> io::Result<ExitCode> {
    match result {
        Ok(data) => {
            if let Some(value) = data {
                if json {
                    writeln!(out, "{}", json!({"v":1,"ok":true,"data":value}))?
                } else {
                    render(&value, 0, out)?
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            let (status, retryable, hint) = failure(e.0);
            if json {
                writeln!(
                    out,
                    "{}",
                    json!({"v":1,"ok":false,"error":{"code":e.0,"retryable":retryable,"hint":hint}})
                )?
            } else {
                eprintln!("hm: {}\n{hint}", e.0)
            }
            Ok(ExitCode::from(status))
        }
    }
}

pub fn run() -> ExitCode {
    let argv = std::env::args_os().collect::<Vec<_>>();
    // Clap has no ArgMatches on a parse error. Ignore the launched program's argv.
    let mut json = argv
        .iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");
    let result = match command().try_get_matches_from(argv) {
        Ok(args) => {
            json = args.get_flag("json");
            match execute(&args) {
                Ok(Some(data)) if !json && args.subcommand_name() == Some("brief") => {
                    render_brief(&data, &mut io::stdout().lock())
                        .map(|_| None)
                        .map_err(Into::into)
                }
                other => other,
            }
        }
        Err(err) if !json => err.exit(),
        Err(err) if !err.use_stderr() => Ok(Some(json!({"text":err.to_string()}))),
        Err(_) => Err("usage".into()),
    };
    finish(result, json, &mut io::stdout().lock()).unwrap_or(ExitCode::from(8))
}
