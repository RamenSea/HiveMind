use super::*;

pub(super) fn command() -> Command {
    Command::new("help")
        .about("Search available commands offline or show help for one command")
        .arg(
            Arg::new("search")
                .long("search")
                .value_name("WORDS")
                .conflicts_with("command")
                .help("Match all words in any order"),
        )
        .arg(Arg::new("command").num_args(1..).value_name("COMMAND"))
}

pub(super) fn execute(opts: &ArgMatches) -> Result<Option<Value>> {
    let mut root = super::command();
    root.build();
    if let Some(words) = opts.get_one::<String>("search") {
        let query = words.to_lowercase();
        let mut results = Vec::new();
        search(&root, "hm", &query, &mut results);
        results.sort_by_key(|(rank, _)| *rank);
        return Ok(Some(Value::Array(
            results.into_iter().map(|(_, row)| row).collect(),
        )));
    }
    let mut cmd = &mut root;
    if let Some(path) = opts.get_many::<String>("command") {
        for part in path {
            cmd = cmd.find_subcommand_mut(part).ok_or("usage")?;
        }
    }
    if opts.get_flag("json") {
        return Ok(Some(json!({"help":cmd.render_long_help().to_string()})));
    }
    cmd.print_long_help()?;
    Ok(None)
}

fn search(cmd: &Command, path: &str, query: &str, results: &mut Vec<(usize, Value)>) {
    if cmd.has_subcommands() {
        for child in cmd
            .get_subcommands()
            .filter(|c| !c.is_hide_set() && c.get_name() != "help")
        {
            search(
                child,
                &format!("{path} {}", child.get_name()),
                query,
                results,
            );
        }
        return;
    }
    let description = cmd.get_about().map(ToString::to_string).unwrap_or_default();
    let options = cmd
        .get_arguments()
        .filter(|arg| !arg.is_hide_set())
        .map(|arg| arg.get_long().unwrap_or(arg.get_id().as_str()))
        .collect::<Vec<_>>()
        .join(" ");
    let haystack = format!("{path} {description} {options}").to_lowercase();
    if !query.split_whitespace().all(|word| haystack.contains(word)) {
        return;
    }
    let usage = cmd.clone().render_usage().to_string();
    let rank = query
        .split_whitespace()
        .filter(|word| !path.contains(word))
        .count();
    let access = if path.starts_with("hm admin gateway ") {
        "session"
    } else if path.starts_with("hm admin ") {
        "owner"
    } else if path == "hm completions" {
        "offline"
    } else {
        "session"
    };
    let example = match path {
        "hm brief" => "hm brief parser --budget 4096".into(),
        "hm send" => "hm send bob --body - --key parser-42".into(),
        "hm reply" => "hm reply MSG --body - --key parser-42-result".into(),
        "hm inbox" => "hm inbox --wait 30s".into(),
        "hm memory revise" => "hm memory revise MEM --expect 1 --body - --key parser-43".into(),
        "hm lease acquire" => "hm lease acquire tests/parser --ttl 5m --key parser-42-tests".into(),
        _ => format!("{path} --help"),
    };
    let row = json!({
        "invoke":path,
        "description":description,
        "usage":usage,
        "access":access,
        "example":example
    });
    results.push((rank, row));
}
