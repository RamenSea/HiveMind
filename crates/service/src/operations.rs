#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Integer,
    Strings,
    Boolean,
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
        description: "Send to a project member. Reuse retry_key only for the same delivery. Optional ref is a memory ID@revision.",
        required: &["recipient", "body", "retry_key"],
        fields: &[
            ("recipient", Text),
            ("body", Text),
            ("retry_key", Text),
            ("correlation_id", Text),
            ("ref", Text),
        ],
    },
    Tool {
        name: "read_message",
        description: "Read a received message by ID without acknowledging it, even after acknowledgment.",
        required: &["id"],
        fields: &[("id", Text)],
    },
    Tool {
        name: "reply_message",
        description: "Reply to a received message by ID. Reuse retry_key for retries. Optional ref is a memory ID@revision.",
        required: &["id", "body", "retry_key"],
        fields: &[("id", Text), ("body", Text), ("retry_key", Text), ("ref", Text)],
    },
    Tool {
        name: "inbox",
        description: "Poll pending messages. Set all for acknowledged mail too. Use next as after. Omit after to redeliver.",
        required: &[],
        fields: &[("after", Text), ("limit", Integer), ("all", Boolean)],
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
        required: &["category", "title", "body", "retry_key"],
        fields: &[
            ("retry_key", Text),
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
        required: &["id", "expected_revision", "retry_key"],
        fields: &[
            ("retry_key", Text),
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
        required: &["id", "expected_revision", "retry_key"],
        fields: &[
            ("retry_key", Text),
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
            ("before", Text),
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
        description: "Page through history with next as after, keeping filters unchanged.",
        required: &[],
        fields: &[
            ("after", Text),
            ("kind", Text),
            ("agent", Text),
            ("limit", Integer),
        ],
    },
    Tool {
        name: "get_project_context",
        description: "Read a bounded project snapshot. Use watermark as after for unfiltered get_project_history.",
        required: &[],
        fields: &[("query", Text), ("budget", Integer)],
    },
    Tool {
        name: "acquire_lease",
        description: "Acquire an advisory, exclusive project lease for up to one hour.",
        required: &["namespace", "name", "ttl_ms", "retry_key"],
        fields: &[
            ("retry_key", Text),
            ("namespace", Text),
            ("name", Text),
            ("ttl_ms", Integer),
        ],
    },
    Tool {
        name: "renew_lease",
        description: "Extend an unexpired lease owned by this session.",
        required: &["lease_id", "ttl_ms", "retry_key"],
        fields: &[
            ("retry_key", Text),
            ("lease_id", Text),
            ("ttl_ms", Integer),
        ],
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
