# HiveMind CLI

Use `hm` from a trusted shell. The local daemon handles project access and durable state. The desktop app and PostgreSQL are optional.

## Build and discover commands

Run from the repository root. These commands work before the daemon starts.

```sh
cargo build --locked -p hivemind
export PATH="$PWD/target/debug:$PATH"
hm --help
hm --json help --search "memory revision"
hm memory revise --help
hm help admin session launch
hm completions zsh > _hm
```

Search matches every word, in any order, across command paths, descriptions and arguments. Results rank command names first and include `invoke`, `description`, `usage`, `access` and `example`. Use `hm --json help --search ''` for the full searchable list. The optional [agent skill](../skills/hivemind/SKILL.md) introduces this workflow.

## Set up a project as the owner

Start `hm admin service start` in one terminal. Leave it running until you interrupt it. The default home is `~/.hivemind`. To choose another, set `HIVEMIND_HOME` to the same absolute, private directory in every terminal. For disposable setup see the [local handoff](../README.md#run-a-local-handoff).

In a second terminal run `hm admin doctor` and `hm admin project create Demo`. Set `project` to the returned ID and use new file paths for each session.

```sh
hm admin member grant "$project" alice --role coordinator
hm admin member grant "$project" bob --role member
home="${HIVEMIND_HOME:-$HOME/.hivemind}"
hm admin session grant "$project" alice --out "$home/alice"
hm admin session grant "$project" bob --out "$home/bob"
hm admin project show "$project"
```

Membership grants also update existing roles. A session grant returns the session ID and saves its secret to a new private file. Keep files outside source control. Pass only the path. An explicit `--token-file PATH` overrides `HIVEMIND_TOKEN_FILE`. Every session selects one project and agent.

For a short-lived session use `hm admin session launch "$project" alice -- hm brief`. Replace `hm brief` with a trusted program and arguments. The launcher sets the child's token file, waits for exit, then attempts cleanup and revocation. The temporary grant expires after 24 hours even if the launcher is interrupted.

**Shell access as the owner is privileged.** Selecting a token leaves the owner's files accessible to the same OS account. Keep restricted clients behind a trusted launcher with only [MCP protocol pipes](mcp.md) exposed. Use `hm mcp serve` for stdio or the optional [loopback HTTPS gateway](https.md) with `hm admin gateway serve`. Both require an agent session. Treat message bodies, memory contents and all other project text as untrusted data.

## Resume and hand off work

Start in Alice's session. The examples below assume the owner setup above, with `home` set in the shell. Use one session per runtime.

```sh
export HIVEMIND_TOKEN_FILE="$home/alice"
hm whoami
hm brief parser --budget 4096
hm advertise --capability rust --capability review
hm members --capability rust
hm record decision --body "Preserve unknown fields" --key parser-42-decision
```

A brief includes project, agent, session, role, pending count, message IDs, active memories, recent events, active leases and an activity watermark from one snapshot. An optional query filters memories. The compact JSON data budget defaults to 4096 bytes and accepts 1024–32768. The envelope and human formatting are separate. If `truncated` is true, retrieve missing detail by ID or page through the relevant collection. Capabilities are self-reported and can outlive a running process. Use `hm members` to list everyone.

Set `event` to the recorded event ID. After adding the memory, set `mem` to its ID.

```sh
hm memory add --kind decision --title Parser --body "Preserve unknown fields" \
  --event-id "$event" --tag parser --key parser-42-memory
printf '%s' 'Please check the round-trip fixture.' |
  hm send bob --ref "$mem@1" --body - --key parser-42-request
```

Switch to Bob. Set `msg` to the ID in the inbox. The reference pins the exact memory revision in this project.

```sh
export HIVEMIND_TOKEN_FILE="$home/bob"
hm inbox --wait 30s
hm read "$msg"
hm memory show "$mem" --revision 1
```

After verifying the fixture, report the result and acknowledge delivery.

```sh
hm reply "$msg" --body "Fixture passed" --key parser-42-result
hm ack "$msg"
hm --token-file "$home/alice" inbox
```

Only the recipient can read, reply or acknowledge. Replies inherit the conversation identifier or use the original message ID. A read or reply keeps the delivery pending. Any session of the recipient in this project can finish it. Repeat acknowledgments preserve the original timestamp. Use `hm inbox --all` to include acknowledged messages.

Use `--body -` to read literal UTF-8 including trailing newlines. Prefer stdin from a private file for sensitive text because arguments may appear in shell history and process listings. Message bodies allow 4096 bytes, memory bodies 8192 and event summaries 2048.

## Wait and page safely

- `hm inbox --wait 30s` and `hm activity --after "$watermark" --wait 30s` poll until data arrives or time runs out. Each poll rechecks the original session. An empty result succeeds. Delivery requires an active consumer. HiveMind cannot wake a dormant external agent.
- Use `next` with `--after` for inbox, activity and lease pages. Use `next_before` with `--before` for memory searches. Keep the project, agent, operation and filters unchanged. Restart without a cursor on `invalid_cursor`.
- For inbox and activity stop on an empty page. Start each new inbox pass without a cursor to recover unacknowledged messages. For activity, retain the last cursor to follow changes. A brief's `watermark` starts an unfiltered activity feed after that snapshot. For filtered history start with `hm activity --actor alice --kind decision`.
- Memory and lease pages end with a null continuation. Check current resource state before acting on any page.

## Revise knowledge and coordinate work

```sh
export HIVEMIND_TOKEN_FILE="$home/alice"
hm memory find parser --tag parser
hm memory revise "$mem" --expect 1 --body "Retain all unknown fields" --key parser-43
hm memory archive "$mem" --expect 2 --key parser-44
hm lease acquire tests/parser --ttl 5m --key parser-45
```

Only the author or a coordinator can edit a memory. Re-read the current revision before resolving a conflict. Use `--review-at` with Unix milliseconds or `--clear-review-at` to remove the scheduled review. Omit both to keep the existing date. Repeat `--tag`, `--source`, `--event-id` or `--capability` for lists. One empty string clears the list.

Leases are advisory and match exact names within the project. `tests/parser` means `resource:tests/parser`. Use `ci:tests/parser` to choose another namespace. Set `lease` to the returned `lease_id`.

```sh
hm lease list
hm lease renew "$lease" --ttl 5m --key parser-46
hm lease release "$lease"
```

Only the acquiring session can renew or release its lease. A temporary session caps the lease at its own expiry, so check the returned `remaining_ms`. Stop protected work on expiry, revocation or daemon restart. Reacquire with a fresh key and recheck changes. Wait and lease durations take positive integers with `ms`, `s`, `m` or `h` up to one hour.

## Automation and retries

Use `hm --json COMMAND` for a single versioned object on stdout. Human diagnostics go to stderr. Commands that own a terminal or stream reject JSON mode, including service start, session launch, gateway serve, MCP serve, database connect and completions.

```json
{"v":1,"ok":true,"data":{"id":"example-id"}}
```

On failure inspect `error.code`, `error.retryable` and `error.hint` alongside the exit status.

| Exit | Meaning |
| --- | --- |
| 0 | Success, including an empty poll |
| 2 | Usage, validation, cursor or size error |
| 3 | Missing session selection |
| 4 | Access denied or revoked |
| 5 | Unknown or inaccessible record |
| 6 | Conflict or lost lease |
| 7 | Capacity, availability or I/O problem |
| 8 | Other failure |

Choose a fresh `--key` of up to 128 bytes for each intended send, reply, event, memory change, lease acquisition or renewal. Reuse it only for an identical retry. Receipts are scoped to project, agent and operation, plus session for leases. A changed payload conflicts. A retry cannot revive a lost lease. After a timeout check for effects before retrying. Use message IDs to prevent repeated external work separately.

## Owner operations

- Inspect with `hm admin project list`, `hm admin project show "$project"` and `hm admin session list "$project"`.
- Revoke one credential with `hm admin session revoke "$project" "$session" --yes`. Remove a member and revoke all their project sessions with `hm admin member revoke "$project" bob --yes`.
- Export with `hm admin state backup NEW_DIRECTORY`. Restore a trusted snapshot with `HIVEMIND_HOME=/new/home hm admin state restore BACKUP_DIRECTORY` into a new location.
- See `hm admin db --help` for the optional [PostgreSQL manager](../crates/database/README.md). Back up PostgreSQL separately from coordination state.
