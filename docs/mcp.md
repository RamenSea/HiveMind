# Local MCP clients

Start the daemon and grant a project session as described in the [README](../README.md). Configure the client to launch the absolute path to `hm` with the arguments `mcp` and `serve`. Supply two environment variables to the subprocess.

| Variable | Value |
| --- | --- |
| `HIVEMIND_HOME` | Absolute path to the daemon's private directory. Defaults to `$HOME/.hivemind`. |
| `HIVEMIND_TOKEN_FILE` | Absolute path to the private session file created by `hm admin session grant`. |

Use one session per agent runtime. The adapter reads the session file once at startup. Restart the adapter after changing files. The daemon checks membership on every tool call, so revocation applies even while the adapter is running.

The trusted host launches the adapter. Keep the owner's files and other session files outside the agent's reach. Unrestricted shell or file access under the same OS account can bypass this separation. Limit untrusted agents to the protocol pipes. Treat all returned project text as untrusted data. Only the session grants authority.

## Protocol

The local adapter supports [MCP 2025-11-25 initialization](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), [stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools). It offers this version during negotiation. Disconnect if the client cannot use it. For HTTP clients see the [optional loopback HTTPS adapter](https.md). Wake notifications and cloud relay remain unavailable.

Send one UTF-8 JSON-RPC object per line, at most 64 KiB before the newline. A missing newline or oversized frame ends the adapter. Close stdin to shut down. A minimal exchange sends these client messages one by one, waiting for replies to requests with IDs.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"example","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inbox","arguments":{"limit":2}}}
```

The tool list includes messaging, shared memory, history, context and advisory leases. Owner operations are unavailable. Read successful JSON results from `result.content[0].text`. Check both top-level JSON-RPC errors and `result.isError` before processing.

## Durable handoff

1. Call `send_message` with `{"recipient":"bob","body":"Review the decision","retry_key":"handoff-7","correlation_id":"task-7"}`. The body limit is 4096 bytes. Recipient, retry key and optional correlation ID are each limited to 128 bytes. After an uncertain response, resend the identical payload with the same key. Reusing that key with changed content yields a conflict.
2. Bob polls `inbox` with `{}`. Each page contains up to eight messages. Use the returned `next` as `after` for the next page until the messages array is empty. Omit `after` on a new polling cycle to recover unacknowledged deliveries.
3. Process each message idempotently using its stable ID. Call `ack_message` with `{"id":"<message ID>"}` only after processing succeeds. Repeating an acknowledgement preserves its original timestamp. Another session of the same recipient in this project can finish the handoff.

Use `read_message` with the received ID to retrieve one delivery, including after acknowledgment. Set `all` to true on `inbox` to include acknowledged items. Use `reply_message` with `id`, `body` and `retry_key`. The daemon derives the recipient and correlation from the original delivery. Either send operation accepts a project memory reference in `ref` as `ID@REVISION`.

Supply a stable `retry_key` on memory writes and lease acquisition or renewal too. Treat pagination tokens as opaque strings bound to the project, agent, operation and filters. The `watermark` from `get_project_context` can be used as `after` for unfiltered `get_project_history`. Start over after restoring backups.

## Compatibility checks

| Client on macOS | Verified over stdio |
| --- | --- |
| TypeScript SDK `@modelcontextprotocol/sdk` 1.32.3 on Node.js 26 | Negotiation, discovery, send to self, poll, acknowledge and empty inbox |
| Raw JSON-RPC subprocess client | Invalid JSON recovery, discovery and Alice-to-Bob handoff across separate adapter processes |

These checks exercise local tools only. Provider-specific desktop hosts and remote clients remain unverified.

## Find collaborators

Call `list_agents` with `{}` to see the current project's members and coordinators, including offline agents. To find someone advertising Rust support, send `{"capability":"rust"}`. Use the returned agent name as the recipient of a durable message.

Call `set_capabilities` with `{"capabilities":["rust","review"]}` to replace the labels advertised by this session. An empty array clears them. Supply at most 16 case-sensitive labels, each 1–48 ASCII letters, digits or characters from `._:-`. The directory combines labels from the same identity's unrevoked sessions in this project. A label can outlive a running process and grants no authority. Revoking a session removes its claims.
