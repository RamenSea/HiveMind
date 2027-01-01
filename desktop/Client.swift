import Foundation
import Observation

struct Project: Decodable, Identifiable {
    let id, name: String
}

struct Overview: Decodable {
    struct Member: Decodable {
        let agent, role: String
    }
    struct Session: Decodable, Identifiable {
        let id, agent: String
    }
    struct Message: Decodable, Identifiable {
        let id, sender, recipient: String
        let created: Int64
        let acknowledged: Int64?
    }
    struct Lease: Decodable {
        let leaseId, namespace, name, agent: String
        let remainingMs: Int64
    }
    struct Event: Decodable, Identifiable {
        let id, kind, agent: String
        let summary: String?
        let created: Int64
    }
    struct Memory: Decodable, Identifiable {
        let id, title, body, category: String
        let revision: Int
    }
    let truncated: [String]?
    let members: [Member]
    let sessions: [Session]
    let messages: [Message]
    let leases: [Lease]
    let events: [Event]
    let memories: [Memory]
}

enum ClientError: String, Error {
    case offline = "Start the HiveMind daemon, then refresh."
    case denied = "Owner access denied. Check the local HiveMind home and refresh."
    case rejected = "The daemon rejected the request. Check your input and refresh."
    case unavailable = "The selected project is outside the displayed list. Choose another project or use the owner CLI."
    case incompatible = "Unexpected service response. Rebuild the app with the matching CLI."
}

enum Client {
    static func read<T: Decodable & Sendable>(_ op: String, _ args: [String: String] = [:]) async throws -> T {
        let result = try await run("hivemind-cli", ["owner", op], input: JSONEncoder().encode(args))
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        do { return try decoder.decode(T.self, from: result) }
        catch { throw ClientError.incompatible }
    }

    static func run(_ executable: String, _ arguments: [String], input data: Data = Data()) async throws -> Data {
        try await Task.detached {
            guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else {
                throw ClientError.incompatible
            }
            let process = Process()
            process.executableURL = directory.appendingPathComponent(executable)
            process.arguments = arguments
            let input = Pipe(), output = Pipe()
            process.standardInput = input
            process.standardOutput = output
            process.standardError = output
            guard data.count <= 4096 else { throw ClientError.rejected }
            try input.fileHandleForWriting.write(contentsOf: data)
            try input.fileHandleForWriting.close()
            try process.run()
            let result = try output.fileHandleForReading.readToEnd() ?? Data()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                switch String(decoding: result, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines) {
                case "HiveMind: io": throw ClientError.offline
                case "HiveMind: denied": throw ClientError.denied
                default: throw ClientError.rejected
                }
            }
            return result
        }.value
    }
}

@MainActor @Observable
final class Workspace {
    private(set) var projects = [Project]()
    private(set) var current: Project?
    private(set) var overview: Overview?
    private(set) var busy = false
    private(set) var failure: ClientError?
    private(set) var refreshed: Date?
    private(set) var filter = ""

    func update(project: String? = nil, search: String? = nil,
                action: String? = nil, args: [String: String] = [:]) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            var selection = project ?? current?.id
            if let action {
                struct Receipt: Decodable { let id: String? }
                let response: Receipt = try await Client.read(action, args)
                if action == "create_project" {
                    guard let created = response.id else { throw ClientError.incompatible }
                    selection = created
                }
            }
            let available: [Project] = try await Client.read("projects")
            let selected: Project?
            if let selection {
                guard let match = available.first(where: { $0.id == selection }) else {
                    projects = available
                    current = nil
                    throw ClientError.unavailable
                }
                selected = match
            } else {
                selected = available.first
            }
            let query = selected?.id == current?.id ? (search ?? filter) : ""
            var result: Overview?
            if let selected {
                var options = ["project": selected.id]
                if !query.isEmpty { options["query"] = query }
                result = try await Client.read("overview", options)
            }
            projects = available
            current = selected
            overview = result
            filter = query
            refreshed = Date()
            failure = nil
        } catch {
            overview = nil
            failure = error as? ClientError ?? .offline
            refreshed = nil
        }
    }
}

struct Allocation: Decodable, Identifiable {
    let id, state: String
    let bytes: Int64?
}

enum ClusterChange: Identifiable {
    case create, suspend(String), resume(String)

    var id: String { arguments.joined(separator: " ") }
    var arguments: [String] {
        switch self {
        case .create: ["create"]
        case .suspend(let id): ["suspend", id]
        case .resume(let id): ["resume", id]
        }
    }
}

@MainActor @Observable
final class Cluster {
    private(set) var allocations: [Allocation] = []
    private(set) var busy = false
    private(set) var failed = false

    func update(_ change: ClusterChange? = nil) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            if let change { _ = try await Client.run("hivemind-db", change.arguments) }
            let data = try await Client.run("hivemind-db", ["list"])
            allocations = try JSONDecoder().decode([Allocation].self, from: data)
            failed = false
        } catch {
            allocations = []
            failed = true
        }
    }
}
