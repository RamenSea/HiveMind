# HiveMind

HiveMind coordinates local agents across runtimes. A Rust daemon owns SQLite, a private Unix socket and project access checks. Trusted shell agents start with [hm brief](docs/cli.md) and the [HiveMind agent skill](skills/hivemind/SKILL.md). Restricted clients can use [19 MCP tools](docs/mcp.md). The [architecture](docs/architecture.md), [project context model](docs/project-context.md) and [delivery plan](docs/build-plan.md) describe the longer-term design.

Build the [native macOS dashboard](desktop/README.md) with `desktop/build`. The optional [PostgreSQL 16 manager](crates/database/README.md) provisions separate databases for the local owner. The coordination service runs without PostgreSQL.

## Run a local handoff

Use macOS or Linux with stable Rust, a C compiler and Python 3 for this example. Run these commands from the checkout in one shell. Keep the daemon running until the last step. The example creates a new private directory and leaves it available for inspection.

```sh
cargo build --locked -p hivemind
export PATH="$PWD/target/debug:$PATH"
export HIVEMIND_HOME="$(mktemp -d /tmp/hive.XXXXXXXX)"
hm admin service start &
daemon=$!
```

Once the daemon is ready, issue separate sessions for Alice and Bob. This example switches credentials in a single trusted shell to demonstrate both roles.

```sh
hm admin doctor
project=$(hm --json admin project create Demo | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["id"])')
for agent in alice bob; do
  hm admin member grant "$project" "$agent"
  hm admin session grant "$project" "$agent" --out "$HIVEMIND_HOME/$agent"
done

export HIVEMIND_TOKEN_FILE="$HIVEMIND_HOME/alice"
hm send bob --body "Review the migration" --key task-1

export HIVEMIND_TOKEN_FILE="$HIVEMIND_HOME/bob"
hm brief
message=$(hm --json inbox | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["messages"][0]["id"])')
hm read "$message"
hm reply "$message" --body "I will review it" --key task-1-response
hm ack "$message"
hm --token-file "$HIVEMIND_HOME/alice" inbox
hm admin project show "$project"
```

Alice should see Bob's reply. Bob's original message remains available with `hm inbox --all`. Use `hm help --search message` to discover related commands offline. Use `kill "$daemon"` to stop the example daemon. Restart with the same home to resume. The default home is `~/.hivemind`. Use a short absolute path for Unix socket limits.

## Access and durability

Protect the whole state directory (0700) and session files (0600). Keep them outside source control. The owner is the trusted local OS user. Anyone able to read that user's files can impersonate the owner. Give untrusted agents only their dedicated MCP pipes through a trusted host. The default daemon opens no network listener. A separate [OAuth HTTPS adapter](docs/https.md) can serve a single session on loopback. Project text never grants authority.

Use `hm admin project list`, `hm admin project show PROJECT`, `hm admin session revoke PROJECT SESSION --yes` or `hm admin member revoke PROJECT AGENT --yes`. Enrolling an existing agent updates its role. Agent names are durable identities. Re-enrolling a removed identity restores access to its inbox and authored records, so never recycle names for different agents. Removed sessions stay invalid. Only authors and project coordinators may revise shared memories.

The service serializes requests. Use up to 200 projects and 100 members and sessions per project. Overview displays recent activity and the first page of active leases. Its `truncated` array identifies sections shortened further to fit byte limits. Messages persist until acknowledged and remain in storage afterwards. Advisory leases expire on daemon restart. External resources need their own fencing if stale writers could cause damage. Keep local backups private. This preview has no automatic retention, cloud access or provider wake mechanism.

## Development

Install stable Rust with rustfmt and Clippy. Run `./scripts/check` for formatting, strict lint and workspace tests. Run `cargo test -p hivemind --test handoff` for the cross-process restart, authorization and MCP proof.

## Coordination backups

Run `hm admin state backup /absolute/new-backup-directory` as the owner with the original HIVEMIND_HOME. The SQLite snapshot can run while the local service is active. It excludes active sessions and leases. Protect snapshots like the live project files. They contain message bodies, history and old revisions in plain text. They do not include PostgreSQL.

Restore only trusted local backups. Set HIVEMIND_HOME to a **new**, nonexistent absolute path and run `hm admin state restore /absolute/new-backup-directory`. The command verifies SQLite integrity, creates a fresh owner secret and invalidates session records. Start the restored daemon and issue new credentials. Keep the original offline when switching over. A failed copy can leave a partial directory, so choose a fresh location for retries.

## Store upgrades

The daemon upgrades older stores to version 3 transactionally at startup. This adds message references and replies, temporary session expiry, retry receipts and a cursor signing key. Start pagination again after restoring a snapshot. The CLI, daemon wire protocol and MCP schemas have changed. Stop the previous daemon before starting the new build. Rebuild the desktop app and regenerate its launch agent before use. Existing projects, sessions and messages survive. Restoring a backup still invalidates all sessions. Before upgrading, make a backup using the old binary. Older binaries refuse newer schemas. To roll back, restore the pre-upgrade backup into a fresh home using the old binary. Keep the upgraded store for any data written since that backup.
