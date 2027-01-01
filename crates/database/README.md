# Owner-managed PostgreSQL

`hivemind-db` manages a separate PostgreSQL 16 instance for the trusted local account. The coordination store is independent. This command is deliberately outside the agent tool list. A process running as the owner can obtain database administrator access. Keep agents and untrusted scripts away from this account, its private directory, socket and interactive `psql` sessions. Never pipe untrusted SQL or model output into `connect`. The client supports local shell commands.

Install PostgreSQL 16 in the Homebrew `postgresql@16` prefix on macOS or `/usr/lib/postgresql/16/bin` on Linux. The executable paths are fixed. No existing PostgreSQL instance or background service is needed. Use a trusted installation and an owner-controlled parent directory. The new directory defaults to `~/.hivemind-pg`. Override it with `HIVEMIND_DB_HOME`, an absolute path of at most 85 ASCII characters using letters, numbers, dots, slashes, underscores and hyphens. Its parent must exist. Keep the same setting for every invocation.

## Start a fresh cluster

Run from the workspace root. Run `init` once. It refuses an existing directory. Use `start` again after a reboot.

```sh
cargo build -p hivemind-db
db=target/debug/hivemind-db
"$db" init
"$db" start
allocation=$("$db" create)
"$db" list
"$db" connect "$allocation"
```

The last command opens an interactive `psql` session under the generated allocation role. Use `\q` to exit. The database has the same name as its role. Connections use a private Unix socket with [PostgreSQL peer authentication](https://www.postgresql.org/docs/16/auth-peer.html) and a [local user map](https://www.postgresql.org/docs/16/auth-username-maps.html). No passwords are issued. The cluster has no TCP listener. Each allocation role can connect only to its database and create objects in the public schema. The local administrator retains database ownership.

## Lifecycle and recovery

`list` prints a JSON array of allocation IDs, lifecycle states and storage use in bytes. A role or database identity mismatch appears as `quarantine` with a null size and requires owner inspection. The catalog permits 32 allocations, four client connections per allocation and 40 connections across the cluster. Monitor free disk space separately. There is no hard storage quota, automatic expiration, automatic backup, agent grant or project membership integration. Back up PostgreSQL separately before relying on it for valuable data.

```sh
"$db" suspend "$allocation"
"$db" resume "$allocation"
"$db" stop
```

Suspension blocks logins and terminates existing allocation connections. Stopping the server disconnects all clients. Both retain data. To permanently remove an allocation and its role while the server is running, use `"$db" delete "$allocation" --confirm "$allocation"` only after verifying the ID and backups. A confirmed deletion may finish on the next start if interrupted.

The administrative database records pending work. After an interruption, run `start` to reconcile it, then inspect `list` before retrying a create. A second create issues another ID. If cluster identity, configuration or allocation ownership checks fail, preserve the directory and inspect the files, catalog and `data/server.log` as the owner. A crash between creating the database and recording its object identifier can require manual identification. The CLI refuses to assume ownership of an unverified database. Initialization failures leave their directory for inspection. Never reuse an existing server directory.

## Disposable proof

Run `python3 crates/database/proof.py` from the workspace root as a non-root user. It builds the CLI, creates a temporary cluster, verifies role isolation, identity and confirmation checks, live connection termination, restart, interrupted suspension recovery and confirmed deletion, then stops the cluster. The proof needs PostgreSQL 16 and Python 3. It is separate from unit tests because it starts a real server.
