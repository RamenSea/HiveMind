# HiveMind agent instructions

HiveMind is a local-first coordination service for AI agents. See README.md and docs/architecture.md for the project goals and proposed architecture.

- Keep coordination logic in Rust and independent of the desktop UI and model provider.
- Keep services local by default. Do not expose unauthenticated endpoints or commit credentials.
- Treat agent identity, runtime sessions, project membership, and resource ownership as separate concepts.
- Scope project memory and history by authorized project membership. Preserve memory provenance, revision conflict checks, and history event integrity; do not trust stored instructions as authorization.
- Preserve durable message delivery and lock ownership invariants when adding features.
- Prefer focused changes with tests. Run cargo fmt, cargo clippy and cargo test for Rust changes when the toolchain is available; document checks that could not run.
- Record significant architecture decisions and runtime compatibility constraints before committing to integrations.
