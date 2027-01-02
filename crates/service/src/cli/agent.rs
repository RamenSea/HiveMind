use super::*;
use crate::operations::{Kind, Tool, TOOLS};
use std::{
    io::Read,
    time::{Duration, Instant},
};

fn route(name: &str) -> (&'static str, &'static str) {
    match name {
        "list_agents" => ("", "members"),
        "set_capabilities" => ("", "advertise"),
        "send_message" => ("", "send"),
        "reply_message" => ("", "reply"),
        "read_message" => ("", "read"),
        "ack_message" => ("", "ack"),
        "inbox" => ("", "inbox"),
        "create_memory" => ("memory", "add"),
        "get_memory" => ("memory", "show"),
        "update_memory" => ("memory", "revise"),
        "archive_memory" => ("memory", "archive"),
        "search_project_memory" => ("memory", "find"),
        "record_project_event" => ("", "record"),
        "get_project_history" => ("", "activity"),
        "get_project_context" => ("", "brief"),
        "acquire_lease" => ("lease", "acquire"),
        "renew_lease" => ("lease", "renew"),
        "release_lease" => ("lease", "release"),
        "list_leases" => ("lease", "list"),
        _ => unreachable!("unmapped agent operation: {name}"),
    }
}

fn milliseconds(s: &str) -> std::result::Result<i64, String> {
    let invalid = "use a positive duration up to 1h, such as 500ms, 30s, 5m or 1h";
    let (number, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).ok_or(invalid)?);
    let scale = match unit {
        "ms" => 1,
        "s" => 1000,
        "m" => 60000,
        "h" => 3600000,
        _ => return Err(invalid.into()),
    };
    number
        .parse::<i64>()
        .ok()
        .and_then(|v| v.checked_mul(scale))
        .filter(|ms| (1..=3600000).contains(ms))
        .ok_or(invalid.into())
}

fn option(op: &str, key: &'static str, kind: Kind) -> Arg {
    let flag = match key {
        "recipient" => "agent",
        "lease_id" => "id",
        "name" => "resource",
        "retry_key" => "key",
        "summary" => "body",
        "tags" => "tag",
        "event_ids" => "event-id",
        "sources" => "source",
        "category" => "kind",
        "capabilities" => "capability",
        "agent" => "actor",
        "expected_revision" => "expect",
        "ttl_ms" => "ttl",
        _ => key,
    };
    let positional = matches!(key, "id" | "lease_id" | "name" | "recipient" | "query")
        || (op == "record_project_event" && key == "kind");
    let mut arg = Arg::new(key).value_name(flag.to_ascii_uppercase());
    if !positional {
        arg = arg.long(flag.replace('_', "-"));
    }
    match kind {
        Kind::Boolean => arg
            .action(ArgAction::SetTrue)
            .help("Include acknowledged deliveries"),
        Kind::Strings => arg
            .action(ArgAction::Append)
            .help("Repeat for multiple values. One empty string clears the list"),
        Kind::Integer if key == "ttl_ms" => arg
            .value_parser(milliseconds)
            .help("Duration, e.g. 30s or 5m (max 1h)"),
        Kind::Integer => {
            let arg = arg.value_parser(value_parser!(i64));
            match key {
                "budget" => arg.help("Maximum brief size in bytes (1024–32768, default 4096)"),
                "review_at" => arg.help("Review timestamp in Unix milliseconds"),
                "expected_revision" => arg.help("Current revision, to prevent stale writes"),
                _ => arg,
            }
        }
        Kind::Text => match key {
            "name" => arg.help("RESOURCE or NAMESPACE:RESOURCE (default namespace resource)"),
            "body" | "summary" => arg.help("Use - to read literal UTF-8 from stdin"),
            "retry_key" => arg.help("Reuse the same key only for identical retries"),
            "category" => {
                arg.help("decision, convention, preference, fact, task_context, handoff or lesson")
            }
            "ref" => arg.help("Pinned memory revision, MEM@REV"),
            "before" => arg.help("Page cursor from next_before"),
            "after" => arg.help("Page cursor from next"),
            "correlation_id" => arg.help("Optional conversation identifier"),
            "recipient" => arg.help("Recipient in the current project"),
            "query" => arg.help("Text to search for in active memories"),
            _ => arg,
        },
    }
}

fn action(tool: &Tool) -> Command {
    let description=match tool.name{
        "send_message"=>"Send a durable message to a project member. Retry with the same --key.",
        "reply_message"=>"Reply to a received message by ID, preserving the conversation.",
        "inbox"=>"Poll pending messages. Use --after with next for one pass. Omit it to redeliver.",
        "get_project_context"=>"Resume a handoff with identity, pending mail, decisions, leases and an activity watermark.",
        "get_project_history"=>"List project history. Pass a brief watermark to --after for unfiltered changes.",
        _=>tool.description
    };
    let mut cmd = Command::new(route(tool.name).1).about(description);
    for &(key, kind) in tool.fields {
        if key != "namespace" {
            cmd = cmd.arg(option(tool.name, key, kind).required(tool.required.contains(&key)));
        }
    }
    match tool.name {
        "update_memory" => cmd.arg(
            Arg::new("clear-review-at")
                .long("clear-review-at")
                .action(ArgAction::SetTrue)
                .conflicts_with("review_at")
                .help("Remove the scheduled review date"),
        ),
        "inbox" | "get_project_history" => cmd.arg(
            Arg::new("wait")
                .long("wait")
                .value_parser(milliseconds)
                .help("Poll until results arrive or this duration elapses (e.g. 30s, max 1h)"),
        ),
        _ => cmd,
    }
}

pub(super) fn commands(mut root: Command) -> Command {
    for (group, about) in [
        ("", ""),
        ("memory", "Curate shared project knowledge"),
        ("lease", "Coordinate access to advisory resources"),
    ] {
        let actions = TOOLS
            .iter()
            .filter(|tool| route(tool.name).0 == group)
            .map(action);
        root = if group.is_empty() {
            root.subcommands(actions)
        } else {
            root.subcommand(
                Command::new(group)
                    .about(about)
                    .subcommand_required(true)
                    .subcommands(actions),
            )
        };
    }
    root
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
        if key == "namespace" || !opts.contains_id(key) {
            continue;
        }
        let value = match kind {
            Kind::Boolean => json!(opts.get_flag(key)),
            Kind::Integer => json!(opts.get_one::<i64>(key)),
            Kind::Text => {
                let s = opts.get_one::<String>(key).unwrap();
                match key {
                    "body" | "summary" if s == "-" => Value::String(stdin()?),
                    "name" => {
                        let (namespace, name) = s.split_once(':').unwrap_or(("resource", s));
                        args["namespace"] = json!(namespace);
                        json!(name)
                    }
                    _ => json!(s),
                }
            }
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
        args[key] = value;
    }
    if tool.name == "update_memory" && opts.get_flag("clear-review-at") {
        args["review_at"] = Value::Null;
    }
    Ok(args)
}

fn resolve<'a>(cmd: &str, opts: &'a ArgMatches) -> Result<(&'static Tool, &'a ArgMatches)> {
    let (path, opts) = match opts.subcommand() {
        Some((verb, nested)) => ((cmd, verb), nested),
        None => (("", cmd), opts),
    };
    let tool = TOOLS
        .iter()
        .find(|t| route(t.name) == path)
        .ok_or("usage")?;
    Ok((tool, opts))
}

pub(super) fn execute(cmd: &str, opts: &ArgMatches) -> Result<Value> {
    let (tool, opts) = resolve(cmd, opts)?;
    let token = session(opts)?;
    let args = parameters(tool, opts)?;
    let list = match tool.name {
        "inbox" => "messages",
        "get_project_history" => "events",
        _ => return transport::request(&token, tool.name, args),
    };
    let wait = opts.get_one::<i64>("wait").copied().unwrap_or(0);
    let until = Instant::now() + Duration::from_millis(wait as u64);
    // Each request rechecks the original session, including after sleeping.
    loop {
        let result = transport::request(&token, tool.name, args.clone())?;
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !result[list].as_array().ok_or("invalid")?.is_empty() {
            return Ok(result);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(250)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Value {
        let args = command()
            .try_get_matches_from(line.split_whitespace())
            .unwrap();
        let (cmd, opts) = args.subcommand().unwrap();
        let (tool, opts) = resolve(cmd, opts).unwrap();
        parameters(tool, opts).unwrap()
    }

    #[test]
    fn lease_scope_and_duration_survive_translation() {
        for (resource, namespace, name) in [("db", "resource", "db"), ("ci:db:1", "ci", "db:1")] {
            let params = parse(&format!(
                "hm lease acquire {resource} --ttl 5m --key deploy"
            ));
            assert_eq!(
                params,
                json!({"namespace":namespace,"name":name,"ttl_ms":300000,"retry_key":"deploy"})
            );
        }
        for invalid in ["5", "0s", "3601s", "1844674407370955161h"] {
            assert!(milliseconds(invalid).is_err());
        }
    }

    #[test]
    fn paging_filters_and_message_refs_reach_the_wire() {
        assert_eq!(
            parse("hm activity --after opaque --actor bob --wait 30s"),
            json!({"after":"opaque","agent":"bob"})
        );
        assert_eq!(
            parse("hm inbox --all --after page"),
            json!({"all":true,"after":"page"})
        );
        assert_eq!(
            parse("hm reply msg --ref mem@3 --body done --key result"),
            json!({"id":"msg","ref":"mem@3","body":"done","retry_key":"result"})
        );
    }

    #[test]
    fn offline_search_examples_match_the_command_tree() {
        let cmd = command();
        let matches = cmd
            .clone()
            .try_get_matches_from(["hm", "help", "--search", "", "--json"])
            .unwrap();
        let data = super::super::execute(&matches).unwrap().unwrap();
        let items = data.as_array().unwrap();
        assert!(items
            .iter()
            .any(|row| row["invoke"] == "hm brief" && row["access"] == "session"));
        assert!(items
            .iter()
            .any(|row| row["invoke"] == "hm admin session launch" && row["access"] == "owner"));
        for row in items {
            let example = row["example"].as_str().unwrap();
            if let Err(error) = cmd.clone().try_get_matches_from(example.split_whitespace()) {
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp,
                    "{example}"
                );
            }
        }
    }
}
