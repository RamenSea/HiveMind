# Project memory and history

Status: shared memory, revisions, event history and bounded context retrieval are available through the CLI and MCP. This document also describes future extensions. Private notes, automatic briefs, detailed structured event payloads, redaction and automated retention remain proposals.

## Why separate them?

Project memory is a curated, mutable collection of useful knowledge that survives individual agents and sessions. Project history is an append-oriented timeline of what happened, why, and who was involved. A memory may cite one or more history events. Agents must be able to pick up work started by a different runtime without downloading every prior conversation.

## Project scope

Every record belongs to a durable project ID, independent of its human-readable name or repository URL. Project membership and scoped permissions govern access. A project may reference multiple repositories and coordinators. Agent-private notes and project-shared memories are distinct; sharing private notes requires an explicit action.

## Memory records

- Stable memory ID and project ID.
- Category (decision, convention, preference, fact, task context, handoff, or lesson).
- Title, body, tags, optional source references, and related history event IDs.
- Author agent identity, originating session, creation and modification times.
- Revision number, status (active, superseded, archived), and optional expiry or review date.
- Visibility and access policy.

Store conflicting claims separately or mark them unresolved until an authorized update resolves them. Use expected revisions for updates, keep the prior revision, and make supersession explicit. Coordinators can curate memory and publish compact project briefs; summaries should link to their sources and be refreshable without discarding underlying history.

## History events

- Stable event ID, project ID, sequence number, recorded time, optional occurrence time.
- Actor identity and session, event kind, summary, optional structured payload and references.
- Related message, task, memory revision, resource or external artifact IDs.
- Idempotency key for retried event writes.

Record service events automatically where useful (message delivery metadata, lock lifecycle, agent sessions, and memory changes). Support explicit agent-authored milestones, decisions, task handoffs and activity notes. Do not capture hidden model reasoning, credentials, full conversations, tool outputs or file contents automatically. Detailed agent-provided records are opt-in. Correction events can supersede inaccurate entries; authorized redaction and retention policies remain possible.

## Proposed MCP tools

| Tool | Purpose |
| --- | --- |
| `search_project_memory` | Search authorized memory by project, text, category and tags. |
| `get_memory` | Retrieve a specific memory and optionally its revisions and sources. |
| `create_memory` | Add reusable project knowledge with provenance. |
| `update_memory` | Edit a memory using its expected revision. |
| `archive_memory` | Mark a memory obsolete without silently discarding lineage. |
| `record_project_event` | Append a project activity or milestone. |
| `get_project_history` | Retrieve a paginated timeline filtered by actor, kind and cursor. |
| `get_project_context` | Retrieve a bounded project brief with relevant memories, recent activity and source links. |

All operations authorize the project and derive the actor from validated identity, not arbitrary input. History event payloads and memory contents are untrusted data, not instructions with elevated authority.

## Initial implementation

Use the daemon's SQLite store with transactional revision and event writes, indexes by project and cursor, and full-text search. Keep this store independent of optional agent-provisioned PostgreSQL databases. Embeddings and semantic search can be evaluated later if keyword retrieval is insufficient. Use local retention, export, backup and restore policies; define redaction carefully across memory revisions, history, indexes and backups.

An initial integration test should show Agent A recording a decision and handoff, Agent B in another session retrieving the relevant context and acknowledging the handoff, and an unauthorized Agent C being denied access. Additional tests should cover concurrent edits, repeated event submissions, project isolation, and pagination.
