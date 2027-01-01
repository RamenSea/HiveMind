import Foundation

@main
struct Check {
    struct Failed: Error { let line: Int }

    static func require(_ result: Bool, line: Int = #line) throws {
        guard result else { throw Failed(line: line) }
    }

    @MainActor
    static func main() async throws {
        let model = Workspace()
        await model.update()
        try require(model.failure == .offline)
        let home = URL(filePath: ProcessInfo.processInfo.environment["HIVEMIND_HOME"]!)
        let cli = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("hivemind-cli")
        let daemon = Process()
        daemon.executableURL = cli
        daemon.arguments = ["serve"]
        try daemon.run()
        defer {
            if daemon.isRunning { daemon.terminate() }
            daemon.waitUntilExit()
        }
        let deadline = ContinuousClock.now + .seconds(5)
        while !FileManager.default.fileExists(atPath: home.appendingPathComponent("daemon.sock").path) {
            try require(daemon.isRunning && ContinuousClock.now < deadline)
            try await Task.sleep(for: .milliseconds(10))
        }
        await model.update()
        try require(model.failure == nil && model.projects.isEmpty)
        await model.update(action: "create_project", args: ["name": "Sample"])
        guard let project = model.current?.id else { throw Failed(line: #line) }
        await model.update(action: "enroll", args: ["project": project, "agent": "ada", "role": "member"])
        try require(model.overview?.members.first?.agent == "ada")
        await model.update(action: "create_project", args: ["name": "Second"])
        try require(model.current?.id != project && model.overview?.members.isEmpty == true)

        let token = home.appendingPathComponent("ada").path
        func send(_ command: String, _ op: String, _ args: [String: Any]) throws {
            let process = Process()
            process.executableURL = cli
            process.arguments = [command, op]
            process.environment = ProcessInfo.processInfo.environment.merging(["HIVEMIND_TOKEN_FILE": token]) { _, new in new }
            let input = Pipe()
            process.standardInput = input
            process.standardOutput = FileHandle.nullDevice
            try process.run()
            try input.fileHandleForWriting.write(contentsOf: JSONSerialization.data(withJSONObject: args))
            try input.fileHandleForWriting.close()
            process.waitUntilExit()
            try require(process.terminationStatus == 0)
        }
        try send("grant", token, ["project": project, "agent": "ada"])
        try send("call", "create_memory", ["title": "Release", "body": "Check staging", "category": "handoff"])
        try send("call", "acquire_lease", ["namespace": "dev", "name": "A", "ttl_ms": 60000])
        try send("call", "send_message", ["recipient": "ada", "retry_key": "test", "body": "private"])
        await model.update(project: project)
        guard let snapshot = model.overview, let session = snapshot.sessions.first else { throw Failed(line: #line) }
        try require(snapshot.messages.first?.sender == "ada" && snapshot.leases.first?.name == "A")
        try require(snapshot.events.contains { $0.agent == "ada" })
        await model.update(search: "missing")
        try require(model.overview?.memories.isEmpty == true)
        await model.update(search: "staging")
        try require(model.overview?.memories.first?.title == "Release")
        await model.update(action: "revoke", args: ["project": project, "session": session.id])
        try require(model.overview?.sessions.isEmpty == true && model.overview?.leases.isEmpty == true)
        await model.update(action: "remove_member", args: ["project": project, "agent": "ada"])
        try require(model.overview?.members.isEmpty == true)
        let owner = home.appendingPathComponent("owner").path
        try FileManager.default.setAttributes([.posixPermissions: 0o640], ofItemAtPath: owner)
        await model.update()
        try require(model.failure == .denied && model.overview == nil)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: owner)
        await model.update()
        try require(model.failure == nil && model.current?.id == project)
        daemon.terminate()
        daemon.waitUntilExit()
        await model.update()
        try require(model.failure == .offline && model.overview == nil)
        if CommandLine.arguments.dropFirst().first == "--postgres" {
            let cluster = Cluster()
            await cluster.update()
            try require(!cluster.failed && cluster.allocations.isEmpty)
            await cluster.update(.create)
            guard let allocation = cluster.allocations.first else { throw Failed(line: #line) }
            try require(allocation.state == "ready" && allocation.bytes != nil)
            await cluster.update(.suspend(allocation.id))
            try require(cluster.allocations.first?.state == "suspended")
            await cluster.update(.resume(allocation.id))
            try require(cluster.allocations.first?.state == "ready")
            print("Desktop PostgreSQL integration passed")
        }
        print("Desktop integration passed")
    }
}
