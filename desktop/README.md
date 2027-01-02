# HiveMind for macOS

This local SwiftUI client requires macOS 14 or later, Xcode with Swift 6 and the Rust workspace toolchain. Build from the repository root.

```sh
desktop/build
target/debug/hm admin service start
```

In another terminal, launch the app with `open target/debug/HiveMind.app`. For a custom `HIVEMIND_HOME`, run `target/debug/HiveMind.app/Contents/MacOS/HiveMind` from a shell with the same absolute directory configured as the daemon. A custom `CARGO_TARGET_DIR` replaces `target` in these paths. Rebuild after changing the service because the app bundles a matching CLI. The development build stays in the build directory. Closing the window leaves the daemon running.

Use **New Project** or ⌘N, then **Agents → Manage Agent** to enroll a member. Saving an existing agent ID changes its role. Use the CLI to grant a session and hand off its credential privately. The desktop client only shows session IDs. Confirming **Revoke** ends that session. Confirming **Remove** ends all of the agent’s sessions in the selected project.

The sidebar switches projects and views. Press ⌘R for a fresh snapshot, including after a daemon restart. Remaining lease times reflect the last refresh. The owner overview is bounded. It lists up to 200 projects, 100 members and 100 sessions per project, 50 recent deliveries, 10 timeline events, 32 leases and three active memories. Searching memory shows the latest matching entries. The desktop shows message metadata only. If the response hits the byte limit, the app names the sections that were shortened.

## Owner databases

Use **Owner databases** in the sidebar to open the separate PostgreSQL panel, even when the coordination daemon is offline. Initialize and start the [owner’s local PostgreSQL cluster](../crates/database/README.md) through the CLI first. When using a custom `HIVEMIND_DB_HOME`, launch the app executable from the shell with the same setting. The selected project has no effect here. You can inspect storage and state, create a database, suspend access or resume access. Suspending disconnects clients and can lose uncommitted transactions. Refresh after a failure before retrying, since a create could have succeeded. Deletion is CLI-only.

## Verification

Run `desktop/check` to build the app, validate the property list, and exercise the Swift client and workspace model against a disposable daemon using the bundled CLI. The check covers two projects, isolation, enrollment, grant and revocation, delivery metadata, leases, event history, memory search, removal, permission denial and reconnect. For a visual check, open the app on a disposable home, switch between projects, verify that ⌘R reflects new activity, then stop and restart the daemon and refresh after each change.

Run `desktop/check --postgres` with PostgreSQL 16 installed to also verify list, create, suspend and resume in a disposable cluster with the coordination daemon stopped.

## Optional login service

For a local development install, copy the built app into a trusted location under your account, such as `~/Applications/HiveMind.app`. Keep the app there while the service is installed. Stop any manually started default daemon first. The login service uses the default `~/.hivemind` directory. The generator needs Python 3.

```sh
mkdir -p "$HOME/Library/LaunchAgents"
job="$HOME/Library/LaunchAgents/local.hivemind.daemon.plist"
desktop/launch-agent "$HOME/Applications/HiveMind.app" > "$job"
plutil -lint "$job" && launchctl bootstrap "gui/$(id -u)" "$job"
```

To uninstall the service, run `launchctl bootout "gui/$(id -u)/local.hivemind.daemon"` and move its plist to the Trash. This preserves project data. Unload the job before replacing the application. The build is unsigned for distribution. No automatic installation or login registration happens during build or testing.
