# HiveMind

HiveMind is a local-first coordination service for AI agents across runtimes and providers. Its goal is to let agents communicate, coordinate shared resources, and collaborate with long-running coordinators independently of their underlying AI platform.

## Planned capabilities

- Agent identities and a registry of agents, sessions, projects, and coordinators.
- Durable messaging between agents, including offline inboxes and acknowledgements.
- Shared project memory for decisions, preferences, knowledge, and handoffs across agent sessions.
- Searchable project history and activity timelines, independent of any individual agent's conversation.
- Named resource locks to coordinate access to shared tools, files, repositories, emulators, and databases.
- Managed local PostgreSQL databases with scoped access and explicit lifecycle management.
- An authenticated MCP interface for integrating compatible agent runtimes.
- A macOS desktop application to inspect and manage the services.

## Development status

Initial Rust workspace. The services above are planned, not yet implemented. See [the architecture proposal](docs/architecture.md).

With a Rust toolchain installed:

```sh
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Run all three checks with `./scripts/check` from the workspace root. Install the rustfmt and Clippy components first.
