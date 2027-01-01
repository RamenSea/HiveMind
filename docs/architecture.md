# Architecture proposal

Status: this document records the original proposal. See the [README](../README.md) for runnable commands and the [delivery plan](build-plan.md) for the implementation sequence.

The local service uses Rust, a private Unix socket and SQLite. The project directory aggregates self-reported capabilities from unrevoked sessions. The SwiftUI client bundles the owner CLI and a separate PostgreSQL 16 manager. Agents connect through stdio or an opt-in loopback HTTPS gateway. Direct PostgreSQL access stays owner-only. Remote relays, provider-specific wake integrations, hard disk quotas and enforceable fencing remain future work.

## Process model

A persistent Rust daemon owns coordination state and exposes authenticated interfaces. The macOS desktop app is a management client, rather than the process responsible for keeping agents connected. A user-level launch agent is the proposed macOS lifecycle mechanism.

```text
Agent runtimes       Desktop UI       CLI
      |                   |            |
      | MCP / adapters    |            |
      +-------------------+------------+
                          |
                 HiveMind daemon
                          |
          +---------------+----------------+
          |               |                |
  Coordination services             Database manager
  (registry, messages, locks,              |
   project memory and history)        Local PostgreSQL
          |
      SQLite state
```

## Service boundaries

- **Registry:** durable logical identities, runtime sessions, projects, capabilities and coordinator membership. Sessions are distinct from identities.
- **Messaging:** direct messages, correlation IDs, stable message IDs, delivery acknowledgements, persistent inboxes and optional notifications. Start with at-least-once delivery and idempotent handling.
- **Project memory:** a project-scoped, durable and searchable knowledge store for reusable context, decisions, conventions, open questions, and handoffs. Memory entries have stable IDs, author provenance, revision history, and links to supporting history. Updates use optimistic concurrency so agents cannot silently overwrite each other.
- **Project history:** an append-oriented, queryable event timeline for agent sessions, messages, decisions, milestones, and explicit activity records. History and memory are related but distinct: memory represents currently useful knowledge; history preserves what happened. See [project context](project-context.md).
- **Locking:** named, namespaced, advisory resources. Start with exclusive leases; add shared locks, waiting, atomic multi-resource acquisition and administrative release when required. Renewals and releases must verify ownership and lease identity. Expired owners cannot assume they still have exclusive access. Fencing is required when a protected resource must enforce ownership.
- **PostgreSQL:** provision databases and distinct roles under a managed local cluster initially; separate clusters are a future option when stronger isolation is needed. Enforce quotas, explicit retention policies, and opt-in deletion. Do not expose databases publicly by default.
- **MCP:** expose scoped tools to agents using authenticated transport. Runtime-specific adapters handle capabilities that MCP alone cannot supply, such as waking an idle agent.
- **Desktop:** visibility into agents, message history, project memory, project timelines, locks, database lifecycle and authorization.

## Security and connectivity

Bind the initial HTTP service to loopback only. Keep credentials out of logs and repositories; use macOS Keychain for long-lived secrets where appropriate. Authenticate each runtime or agent session and derive its identity and permissions from validated credentials, not tool-call arguments.

OAuth-protected MCP is the intended interface. Investigate each target client's supported transport, authorization flow and network reachability before implementing. Cloud-hosted agents generally cannot directly reach a Mac's loopback server; a separately authenticated outbound relay or other reviewed connectivity solution may be needed. Do not expose an unauthenticated development endpoint as a substitute.

MCP tool calls alone do not guarantee unsolicited model turns. Offline delivery, polling or supported runtime wake mechanisms must be designed separately.

## Proposed stack

Rust and Cargo for the core services; Tokio for async execution, Axum for HTTP, SQLite for internal state, PostgreSQL for managed project databases. Evaluate the Rust MCP SDK for protocol support and Tauri with React/TypeScript for the macOS management UI. These dependencies are candidates, not committed requirements.

## Milestones

1. Core model and daemon lifecycle, with secure binding and a persistent store.
2. Agent registration and durable messaging between two local clients.
3. OAuth-protected MCP integration and runtime interoperability testing.
4. Project memory and history, with shared retrieval, attribution, and revision control.
5. Resource locking with lease expiry, ownership validation and concurrency tests.
6. Managed PostgreSQL provisioning and lifecycle.
7. macOS dashboard and packaging.
