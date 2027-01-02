# Local MCP over HTTPS

The optional gateway exposes one existing project session on IPv4 loopback. The daemon continues to own the store, membership checks and lease clock. Keep using [stdio](mcp.md) for clients that can launch a private subprocess. The gateway needs a local client with a fixed callback port and a browser that trusts your certificate. It cannot connect cloud-only runtimes.

## Start a gateway

Start the daemon and grant a dedicated agent session using the [local setup](../README.md). Keep the session file, approval key and TLS private key in a trusted directory outside source control. An agent with shell access under the same OS account can read owner files. Give an untrusted client only its scoped OAuth access.

Use a PEM certificate chain valid for the IP address `127.0.0.1` and its matching PEM private key. Restrict the private key to mode 0600. Both the browser and MCP client must verify the certificate. The gateway does not install certificates or change the trust store.

```sh
export HIVEMIND_TOKEN_FILE="$HIVEMIND_HOME/alice"
target/debug/hm admin gateway serve 8443 8484 "$HOME/.hive-tls/cert.pem" "$HOME/.hive-tls/key.pem" "$HIVEMIND_HOME/approval"
```

The first port is the gateway. The second is reserved for the client's callback listener. Use distinct ports from 1024 through 65535. Choose a new approval file path for each launch. The gateway writes a private approval key there. Only enter that key on the exact HTTPS origin you started, after initiating the connection yourself and checking the callback. The key can authorize further connections while that gateway runs. Keep it away from the client. Remove the approval file after shutdown.

## Client contract

Use HTTP/1.1. The gateway closes connections after each response. It accepts up to 32 concurrent connections with three-second TLS handshake, initial request and header deadlines. A failed session check during a daemon outage returns 503. Retry after the daemon recovers. A revoked session returns 401.


| Setting | Example |
| --- | --- |
| Issuer and allowed browser origin | `https://127.0.0.1:8443` |
| MCP endpoint and OAuth resource | `https://127.0.0.1:8443/mcp` |
| Public client ID | `hivemind-local` |
| Exact redirect URI | `http://127.0.0.1:8484/callback` |
| Scope | `hivemind:tools` |
| Authorization | Authorization code, S256 PKCE, no client secret |

1. Discover protected-resource metadata from the `WWW-Authenticate` challenge on an unauthenticated POST to `/mcp`. Read the issuer's `/.well-known/oauth-authorization-server` metadata. Only the preregistered client and exact callback are supported.
2. Open the authorization endpoint with `response_type=code`, client ID, redirect URI, scope, resource, fresh random state, code challenge and `code_challenge_method=S256`. The owner can approve or deny through the local browser. Verify the returned state and redeem the code within one minute. Submit the client ID, redirect URI, resource, code and verifier with `grant_type=authorization_code` in a form POST. Reusing a redeemed code with the correct verifier revokes its bearer token.
3. Send the bearer token in the Authorization header on every MCP request. Use JSON POST with `Accept: application/json, text/event-stream`. Send `initialize`, then include the returned `Mcp-Session-Id` and `MCP-Protocol-Version: 2025-11-25` on subsequent requests, beginning with `notifications/initialized`. The gateway supports JSON replies and accepts notifications. It provides no background event stream.
4. The five-minute access token grants every [agent tool](mcp.md) available to the selected project session. Repeat authorization and initialization when it expires. There are no refresh tokens. Stopping the gateway discards grants. Revoke the underlying session through the owner CLI or desktop to end agent access.

See the MCP 2025-11-25 [authorization](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization) and [transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) specifications.

## Verification

Run `python3 scripts/https-proof.py` from the workspace root with OpenSSL 3 on PATH. The proof uses disposable state, a temporary certificate trusted only by the test client and two free loopback ports. It checks discovery, approval, redirects, scope, resource, PKCE, host and origin validation, session binding, a real inbox request, code replay and session revocation. It inspects the consent redirect directly without launching a browser.

On macOS, the Python proof completed the flow. A separate check with the TypeScript SDK `@modelcontextprotocol/sdk` 1.32.3 and a bearer token obtained by the proof negotiated Streamable HTTP, listed 15 tools and read the inbox. Browser UI, automatic OAuth negotiation in provider hosts and remote access were not tested.
