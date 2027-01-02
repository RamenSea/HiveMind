# HiveMind command line

Build from the repository root with `cargo build --locked -p hivemind`. Run `target/debug/hivemind --help` or put the directory on your shell's PATH for the examples below.

```sh
export PATH="$PWD/target/debug:$PATH"
hivemind --version
hivemind message send --help
hivemind completions zsh > _hivemind
```

Use `hivemind completions --help` to list shells. Help and completions work offline.

## Local setup

Start `hivemind serve` in a terminal. The daemon uses `~/.hivemind` by default. To choose a new private location set `HIVEMIND_HOME` to the same absolute path for every client. See the [two-agent walkthrough](../README.md#run-a-local-handoff) for a disposable example.

In another terminal, run `hivemind status` and `hivemind project create --name Demo`. Set `project` to the returned ID. The following commands run as the trusted OS owner and work independently of the selected agent session.

```sh
hivemind project list
hivemind member add --project "$project" --agent alice --role coordinator
hivemind member add --project "$project" --agent bob --role member
hivemind session grant --project "$project" --agent alice --out "$HOME/.hivemind/alice"
hivemind project show --project "$project"
```

Adding an existing member updates its role. A grant prints a session ID and writes its secret to a new private file. Keep session files outside the repository. Use a new file for each additional session. Only pass a file path on the command line.

```sh
export HIVEMIND_TOKEN_FILE="$HOME/.hivemind/alice"
hivemind whoami
hivemind agent capabilities --capability rust --capability review
hivemind agent list --capability rust
hivemind agent list --json
```

An explicit `--token-file PATH` on an agent command overrides the environment. Running a command with the owner's shell access is privileged even when an agent token is selected. Restrict untrusted agents to their dedicated [MCP adapter](mcp.md).

## Messaging

```sh
printf '%s' "Review the migration" | hivemind message send --to bob --body - --retry-key task-1 --correlation-id release
hivemind message inbox --limit 5
hivemind message ack --id "$message_id"
```

Use `--body -` with input from a private file for sensitive text. Shell history and process listings may expose command arguments.

Send as Alice. Poll and acknowledge as Bob using Bob's own session file. Set `message_id` to the received ID. Use `--after` with the previous page's `next`. Omit it on the next polling cycle. Keep a retry key stable for identical submissions. The recipient must poll the inbox. This command does not start an external agent or inject input into its terminal.

## Shared memory, activity and handoffs

```sh
hivemind history record --kind decision --summary "Use SQLite" --retry-key storage-1
hivemind history list --agent alice --limit 10
hivemind memory create --category decision --title Storage --body "Use SQLite" --tag database --tag local --event-id "$event_id"
hivemind memory search --query SQLite --tag database
hivemind memory get --id "$memory_id" --revision 1
hivemind memory update --id "$memory_id" --expected-revision 1 --body "Use SQLite with FTS5"
hivemind context show --query SQLite
hivemind memory archive --id "$memory_id" --expected-revision 2
```

Set `event_id` and `memory_id` from the creation results. Use `--summary -` or `--body -` for UTF-8 input from stdin, including trailing newlines. Repeat `--tag`, `--event-id`, `--source` or `--capability` for lists. A single empty string clears that list. An outdated revision fails with `conflict`. Retrieve the current record before retrying.

On `memory update`, use `--review-at` to set a review date in Unix milliseconds or `--clear-review-at` to remove it. Omit both to keep the stored review date.

## Advisory resource leases

```sh
hivemind lease acquire --namespace ios --name simulator --ttl-ms 60000
hivemind lease list
hivemind lease renew --lease-id "$lease_id" --ttl-ms 60000
hivemind lease release --lease-id "$lease_id"
```

Set `lease_id` from the acquisition result. Only the acquiring session may renew or release the lease. Expiry, revocation and daemon restart invalidate ownership. Stop using a protected resource if a renewal fails.

## Administration and automation

- Inspect the target with `hivemind project show --project "$project"`. Revoke one session with `hivemind session revoke --project "$project" --session "$session" --yes`. Removing a member with `hivemind member remove --project "$project" --agent bob --yes` revokes all their sessions in that project.
- Use `hivemind backup NEW_DIRECTORY` and `HIVEMIND_HOME=/new/home hivemind restore BACKUP_DIRECTORY` for [private snapshots](../README.md#coordination-backups).
- Use `hivemind db --help` for the [owner PostgreSQL manager](../crates/database/README.md). It shares its implementation with `hivemind-db`. Use `hivemind db list --json` to inspect allocations. Interactive `db connect` requires a terminal or psql input. Deletion requires the allocation ID again with `--confirm`.
- Use `hivemind mcp` for stdio or `hivemind https --help` for the [loopback gateway](https.md). These processes use their protocol streams.
- Use `--json` for structured results. Diagnostics go to stderr. Successful commands exit 0. Invalid command syntax exits 2 and service errors exit 1. The original `call OP`, `owner OP` and `grant PATH` commands still take one JSON object on stdin and return JSON. For example, `echo '{}' | hivemind call inbox`.
