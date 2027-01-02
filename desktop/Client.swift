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
    case capacity = "The project, member or session limit has been reached."
    case denied = "Owner access denied. Check the local HiveMind home and refresh."
    case rejected = "The daemon rejected the request. Check your input and refresh."
    case unavailable = "The selected project is outside the displayed list. Choose another project or use the owner CLI."
    case incompatible = "Unexpected service response. Rebuild the app with the matching CLI."
}

enum Client {
    static func read<T: Decodable & Sendable>(_ op: String, _ args: [String: String] = [:]) async throws -> T {
        func value(_ key: String) throws -> String {
            guard let v = args[key], !v.utf8.contains(0) else { throw ClientError.rejected }
            return v
        }
        let command: [String]
        switch op {
        case "projects": command = ["project", "list"]
        case "create_project": command = ["project", "create", "--", try value("name")]
        case "overview":
            var show = ["project", "show", try value("project")]
            if args["query"] != nil { show.append("--query=" + (try value("query"))) }
            command = show
        case "enroll": command = ["member", "grant", "--role", try value("role"), "--", try value("project"), try value("agent")]
        case "revoke": command = ["session", "revoke", "--yes", "--", try value("project"), try value("session")]
        case "remove_member": command = ["member", "revoke", "--yes", "--", try value("project"), try value("agent")]
        default: throw ClientError.incompatible
        }
        return try await run(command)
    }

    static func failure(status: Int32, result: Data) -> ClientError {
        switch status {
        case 7:
            struct Failure: Decodable {
                struct Detail: Decodable { let code: String }
                let v: Int
                let error: Detail
            }
            guard let reply = try? JSONDecoder().decode(Failure.self, from: result), reply.v == 1 else {
                return .incompatible
            }
            switch reply.error.code {
            case "capacity": return .capacity
            case "io", "timeout": return .offline
            default: return .rejected
            }
        case 3, 4: return .denied
        default: return .rejected
        }
    }

    private struct Envelope<T: Decodable>: Decodable { let v: Int; let data: T }
    static func run<T: Decodable & Sendable>(_ arguments: [String]) async throws -> T {
        try await Task.detached {
            guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else {
                throw ClientError.incompatible
            }
            let process = Process()
            process.executableURL = directory.appendingPathComponent("hm")
            process.arguments = ["--json", "admin"] + arguments
            let output = Pipe()
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            try process.run()
            let result = try output.fileHandleForReading.readToEnd() ?? Data()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                throw failure(status: process.terminationStatus, result: result)
            }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            guard let reply = try? decoder.decode(Envelope<T>.self, from: result), reply.v == 1 else {
                throw ClientError.incompatible
            }
            return reply.data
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
            if let change {
                struct Receipt: Decodable {}
                let _: Receipt = try await Client.run(["db"] + change.arguments)
            }
            allocations = try await Client.run(["db", "list"])
            failed = false
        } catch {
            allocations = []
            failed = true
        }
    }
}
