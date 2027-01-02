#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Integer,
    Strings,
}

use Kind::*;

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub required: &'static [&'static str],
    pub fields: &'static [(&'static str, Kind)],
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_agents",
        description: "List current project members and coordinators. Optional capability filter. Labels are self-reported and do not prove availability or permission.",
        required: &[],
        fields: &[("capability", Text)],
    },
    Tool {
        name: "set_capabilities",
        description: "Replace this session’s advertised capabilities. Supply at most 16 labels of 1–48 ASCII letters, digits or ._:-. An empty array clears the list.",
        required: &["capabilities"],
        fields: &[("capabilities", Strings)],
    },
    Tool {
        name: "send_message",
        description: "Send to a project member. Reuse retry_key only for the same delivery.",
        required: &["recipient", "body", "retry_key"],
        fields: &[
            ("recipient", Text),
            ("body", Text),
            ("retry_key", Text),
            ("correlation_id", Text),
        ],
    },
    Tool {
        name: "inbox",
        description: "Poll pending messages. Use next as after. Omit after to redeliver.",
        required: &[],
        fields: &[("after", Integer), ("limit", Integer)],
    },
    Tool {
        name: "ack_message",
        description: "Acknowledge one processed inbox message by ID.",
        required: &["id"],
        fields: &[("id", Text)],
    },
    Tool {
        name: "create_memory",
        description:
            "Share a decision, convention, preference, fact, task_context, handoff or lesson.",
        required: &["category", "title", "body"],
        fields: &[
            ("category", Text),
            ("title", Text),
            ("body", Text),
            ("tags", Strings),
            ("sources", Strings),
            ("event_ids", Strings),
            ("review_at", Integer),
        ],
    },
    Tool {
        name: "get_memory",
        description: "Read one project memory, optionally at a prior revision.",
        required: &["id"],
        fields: &[("id", Text), ("revision", Integer)],
    },
    Tool {
        name: "update_memory",
        description: "Revise one or more fields of an active memory at its current revision.",
        required: &["id", "expected_revision"],
        fields: &[
            ("id", Text),
            ("expected_revision", Integer),
            ("category", Text),
            ("title", Text),
            ("body", Text),
            ("tags", Strings),
            ("sources", Strings),
            ("event_ids", Strings),
            ("review_at", Integer),
        ],
    },
    Tool {
        name: "archive_memory",
        description: "Archive a memory or name its active replacement.",
        required: &["id", "expected_revision"],
        fields: &[
            ("id", Text),
            ("expected_revision", Integer),
            ("superseded_by", Text),
        ],
    },
    Tool {
        name: "search_project_memory",
        description: "Search active project memories, newest revisions first.",
        required: &[],
        fields: &[
            ("query", Text),
            ("category", Text),
            ("tag", Text),
            ("before", Integer),
            ("limit", Integer),
        ],
    },
    Tool {
        name: "record_project_event",
        description: "Record a decision, milestone, handoff or activity. Retry with the same key.",
        required: &["kind", "summary", "retry_key"],
        fields: &[("kind", Text), ("summary", Text), ("retry_key", Text)],
    },
    Tool {
        name: "get_project_history",
        description: "Page through project history after a sequence number.",
        required: &[],
        fields: &[
            ("after", Integer),
            ("kind", Text),
            ("agent", Text),
            ("limit", Integer),
        ],
    },
    Tool {
        name: "get_project_context",
        description: "Read a compact brief of memories and recent activity.",
        required: &[],
        fields: &[("query", Text)],
    },
    Tool {
        name: "acquire_lease",
        description: "Acquire an advisory, exclusive project lease for up to one hour.",
        required: &["namespace", "name", "ttl_ms"],
        fields: &[("namespace", Text), ("name", Text), ("ttl_ms", Integer)],
    },
    Tool {
        name: "renew_lease",
        description: "Extend an unexpired lease owned by this session.",
        required: &["lease_id", "ttl_ms"],
        fields: &[("lease_id", Text), ("ttl_ms", Integer)],
    },
    Tool {
        name: "release_lease",
        description: "Release a lease owned by this session.",
        required: &["lease_id"],
        fields: &[("lease_id", Text)],
    },
    Tool {
        name: "list_leases",
        description: "List active leases in this project.",
        required: &[],
        fields: &[("after", Text)],
    },
];
