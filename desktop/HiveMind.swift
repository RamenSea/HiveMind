import SwiftUI

@main
struct HiveMindApp: App {
    var body: some Scene {
        Window("HiveMind", id: "hivemind") { Dashboard() }
            .defaultSize(width: 980, height: 660)
    }
}

private enum Panel: String, CaseIterable, Identifiable {
    case timeline = "Timeline", agents = "Agents", messages = "Messages", memory = "Memory", leases = "Leases"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .timeline: "clock"
        case .agents: "person.2"
        case .messages: "tray"
        case .memory: "books.vertical"
        case .leases: "lock"
        }
    }
}

private struct Removal: Identifiable {
    let project: Project
    let agent: String
    let session: String?
    var id: String { session ?? agent }
}

private struct Dashboard: View {
    @State private var model = Workspace()
    @State private var panel = Panel.timeline
    @State private var databases = false
    @State private var newProject = false
    @State private var enroll = false
    @State private var removal: Removal?
    @State private var query = ""

    var body: some View {
        NavigationSplitView {
            VStack(alignment: .leading, spacing: 12) {
                Label("HiveMind", systemImage: "hexagon.fill")
                    .font(.title2.weight(.bold)).foregroundStyle(.teal)
                    .padding(.horizontal).padding(.top, 14)
                Menu {
                    ForEach(model.projects) { project in
                        Button("\(project.name) · \(project.id.prefix(8))") {
                            query = ""
                            Task { await model.update(project: project.id) }
                        }
                    }
                    Divider()
                    Button("New Project…") { newProject = true }
                } label: { Text(model.current?.name ?? "Select a project").lineLimit(1) }
                .padding(.horizontal)
                List(Panel.allCases, selection: $panel) { item in
                    Label(item.rawValue, systemImage: item.symbol).padding(.vertical, 4)
                }
                Divider()
                Button("Owner databases…", systemImage: "externaldrive") { databases = true }
                    .padding(.horizontal)
                HStack {
                    Circle().fill(model.failure != nil ? Color.orange : .teal).frame(width: 8, height: 8)
                    if model.busy {
                        Text("Updating…")
                    } else if let refreshed = model.refreshed {
                        Text("As of \(refreshed.formatted(date: .omitted, time: .standard))")
                    } else { Text("No snapshot") }
                }
                .font(.callout).foregroundStyle(.secondary).padding([.horizontal, .bottom])
            }
            .navigationSplitViewColumnWidth(min: 180, ideal: 208, max: 300)
        } detail: {
            Group {
                if let error = model.failure {
                    ContentUnavailableView {
                        Label("Couldn’t update HiveMind", systemImage: "exclamationmark.triangle")
                    } description: { Text(error.rawValue) } actions: {
                        Button("Refresh") { refresh() }
                    }
                } else if let project = model.current, let snapshot = model.overview {
                    content(project, snapshot)
                } else if model.busy {
                    ProgressView()
                } else {
                    ContentUnavailableView {
                        Label("Create a project", systemImage: "folder.badge.plus")
                    } description: {
                        Text("A project keeps your agents, shared memory and activity together.")
                    } actions: {
                        Button("New Project…") { newProject = true }.buttonStyle(.borderedProminent)
                    }
                }
            }
            .navigationTitle(panel.rawValue)
            .toolbar {
                Button("New Project", systemImage: "folder.badge.plus") { newProject = true }
                    .keyboardShortcut("n")
                Button("Refresh", systemImage: "arrow.clockwise") { refresh() }
                    .keyboardShortcut("r")
            }
        }
        .frame(minWidth: 740, minHeight: 460)
        .disabled(model.busy)
        .task { await model.update() }
        .sheet(isPresented: $databases) { DatabasePanel() }
        .sheet(isPresented: $newProject) {
            Entry { name, _ in
                query = ""
                Task { await model.update(action: "create_project", args: ["name": name]) }
            }
        }
        .sheet(isPresented: $enroll) {
            if let project = model.current {
                Entry(project: project) { agent, role in
                    Task { await model.update(action: "enroll", args: [
                        "project": project.id, "agent": agent, "role": role
                    ]) }
                }
            }
        }
        .alert(item: $removal) { item in
            let verb = item.session == nil ? "Remove agent" : "Revoke session"
            let scope = item.session.map { "Session \($0)" } ?? "All sessions"
            return Alert(title: Text("\(verb)?"),
                         message: Text("\(scope) for \(item.agent) in \(item.project.name) will lose access and release held leases."),
                         primaryButton: .destructive(Text(verb)) {
                             Task {
                                 if let session = item.session {
                                     await model.update(action: "revoke", args: [
                                        "project": item.project.id, "session": session
                                     ])
                                 } else {
                                     await model.update(action: "remove_member", args: [
                                        "project": item.project.id, "agent": item.agent
                                     ])
                                 }
                             }
                         }, secondaryButton: .cancel())
        }
    }

    private func refresh() { Task { await model.update() } }

    @ViewBuilder
    private func content(_ project: Project, _ data: Overview) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                VStack(alignment: .leading, spacing: 6) {
                    Text(project.name).font(.title.bold()).lineLimit(1)
                    Text(project.id).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                }
                Spacer()
                if panel == .agents {
                    Button("Manage Agent…", systemImage: "person.badge.plus") { enroll = true }
                        .buttonStyle(.borderedProminent)
                }
            }.padding(.horizontal, 22).padding(.top, 16)
            if let sections = data.truncated, !sections.isEmpty {
                Label("Response size limit reached. Partial results for " + sections.joined(separator: ", "),
                      systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange).padding(.horizontal, 22)
            }
            if panel == .memory {
                HStack {
                    TextField("Search memory", text: $query).onSubmit { search() }
                    Button("Search") { search() }.disabled(query.utf8.count > 256)
                    Button("Clear") { query = ""; search() }
                }.padding(.horizontal, 22)
            }
            List {
                switch panel {
                case .timeline:
                    Section("Recent activity") {
                        if data.events.isEmpty { Text("No events recorded.") }
                        ForEach(data.events) { event in
                            HStack(alignment: .top) {
                                Image(systemName: "circle.fill").font(.caption2).foregroundStyle(.teal).padding(.top, 4)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(event.kind.replacingOccurrences(of: "_", with: " ").capitalized).bold()
                                    Text(event.agent).foregroundStyle(.secondary)
                                    if let summary = event.summary { Text(summary).textSelection(.enabled) }
                                }
                                Spacer()
                                timestamp(event.created)
                            }.padding(.vertical, 6)
                        }
                    }
                case .agents:
                    Section("Members") {
                        if data.members.isEmpty { Text("Use Manage Agent to enroll your first member.") }
                        ForEach(data.members, id: \.agent) { member in
                            HStack {
                                Label(member.agent, systemImage: "person.crop.circle").font(.headline)
                                Text(member.role).foregroundStyle(.secondary)
                                Spacer()
                                Button("Remove…", role: .destructive) {
                                    removal = Removal(project: project, agent: member.agent, session: nil)
                                }
                            }
                        }
                    }
                    Section("Sessions") {
                        if data.sessions.isEmpty { Text("Grant a session in the CLI to connect an agent.") }
                        ForEach(data.sessions) { session in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(session.agent).bold()
                                    Text(session.id).font(.caption.monospaced()).textSelection(.enabled)
                                }
                                Spacer()
                                Button("Revoke…", role: .destructive) {
                                    removal = Removal(project: project, agent: session.agent, session: session.id)
                                }
                            }
                        }
                    }
                case .messages:
                    Section("Recent deliveries") {
                        if data.messages.isEmpty { Text("No messages sent in this project.") }
                        ForEach(data.messages) { message in
                            HStack {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text("\(message.sender) → \(message.recipient)").bold()
                                    timestamp(message.created)
                                    Text(message.id).font(.caption.monospaced()).textSelection(.enabled)
                                }
                                Spacer()
                                if message.acknowledged == nil {
                                    Label("Pending", systemImage: "clock").foregroundStyle(.secondary)
                                } else {
                                    Label("Acknowledged", systemImage: "checkmark.circle").foregroundStyle(.teal)
                                }
                            }.padding(.vertical, 6)
                        }
                    }
                case .memory:
                    Section(model.filter.isEmpty ? "Recent memories" : "Results for “\(model.filter)”") {
                        if data.memories.isEmpty { Text(model.filter.isEmpty ? "No active memories." : "No matching memories.") }
                        ForEach(data.memories) { item in
                            VStack(alignment: .leading, spacing: 8) {
                                Text("\(item.category.uppercased())   /   REV \(item.revision)")
                                    .font(.caption.monospaced()).foregroundStyle(.secondary)
                                Text(item.title).font(.headline)
                                Text(item.body).textSelection(.enabled)
                            }.padding(.vertical, 6)
                        }
                    }
                case .leases:
                    Section("Active leases at refresh") {
                        if data.leases.isEmpty { Text("No active leases at the last refresh.") }
                        ForEach(data.leases, id: \.leaseId) { lease in
                            HStack {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text("\(lease.namespace) / \(lease.name)").bold()
                                    Text(lease.agent).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Text("\(lease.remainingMs) ms remaining").monospacedDigit()
                            }.padding(.vertical, 4)
                        }
                    }
                }
            }.listStyle(.inset)
        }
    }

    private func timestamp(_ ms: Int64) -> some View {
        Text(Date(timeIntervalSince1970: Double(ms) / 1000), format: .dateTime.month().day().hour().minute())
            .font(.callout).foregroundStyle(.secondary)
    }

    private func search() {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if term.utf8.count <= 256 { Task { await model.update(search: term) } }
    }
}

private struct Entry: View {
    @Environment(\.dismiss) private var dismiss
    @State private var value = ""
    @State private var role = "member"
    var project: Project?
    let submit: (String, String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(project == nil ? "New project" : "Manage agent").font(.title2.bold())
            TextField(project == nil ? "Project name" : "Agent ID", text: $value)
            if let project {
                Picker("Role", selection: $role) {
                    Text("Member").tag("member")
                    Text("Coordinator").tag("coordinator")
                }.pickerStyle(.segmented)
                Text("Saving an existing agent changes its role in \(project.name). Use letters, numbers, periods, underscores or hyphens.")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") { submit(value, role); dismiss() }
                    .disabled(value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || value.utf8.count > 128)
                    .keyboardShortcut(.defaultAction)
            }
        }.padding(24).frame(width: 380)
    }
}

private struct DatabasePanel: View {
    @Environment(\.dismiss) private var dismiss
    @State private var cluster = Cluster()
    @State private var pending: ClusterChange?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Owner databases").font(.title.bold())
            Text("This PostgreSQL cluster belongs to the local owner. Project selection and agent membership do not apply.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if cluster.busy {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if cluster.failed {
                ContentUnavailableView("Couldn’t verify cluster state", systemImage: "externaldrive.badge.exclamationmark",
                    description: Text("Check the cluster with hivemind-db. Initialize and start it in the CLI if needed. Refresh before retrying a change."))
            } else if cluster.allocations.isEmpty {
                ContentUnavailableView("No databases yet", systemImage: "externaldrive")
            } else {
                List(cluster.allocations) { item in
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(item.id).font(.body.monospaced()).textSelection(.enabled)
                            HStack {
                                Text(item.state.capitalized)
                                if let bytes = item.bytes {
                                    Text(bytes, format: .byteCount(style: .file))
                                }
                            }.foregroundStyle(.secondary)
                        }
                        Spacer()
                        if item.state == "ready" {
                            Button("Suspend…") { pending = .suspend(item.id) }
                        } else if item.state == "suspended" {
                            Button("Resume…") { pending = .resume(item.id) }
                        }
                    }.padding(.vertical, 6)
                }
            }
            HStack {
                Button("Create Database…") { pending = .create }.disabled(cluster.failed)
                Button("Refresh") { Task { await cluster.update() } }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.disabled(cluster.busy)
        }
        .padding(24).frame(width: 590, height: 420)
        .interactiveDismissDisabled(cluster.busy)
        .task { await cluster.update() }
        .alert(item: $pending) { change in
            let message: String
            switch change {
            case .create: message = "Create a database and role on the owner’s cluster? Storage is not capped."
            case .suspend(let id): message = "Suspend \(id)? All clients will disconnect and uncommitted work may be lost."
            case .resume(let id): message = "Allow connections to \(id) again?"
            }
            return Alert(title: Text("Confirm database change"), message: Text(message),
                         primaryButton: .default(Text("Confirm")) { Task { await cluster.update(change) } }, secondaryButton: .cancel())
        }
    }
}
