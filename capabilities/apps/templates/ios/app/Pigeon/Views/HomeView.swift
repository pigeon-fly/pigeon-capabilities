import SwiftUI

/// The signed-in app: the space's panels, and the cards waiting for the person's passkey.
struct HomeView: View {
    private enum Place: Hashable {
        case panels, approvals
    }

    let session: Session
    @State private var place = Place.panels
    @State private var waiting = 0
    @State private var push = Push.shared

    var body: some View {
        TabView(selection: $place) {
            AreasView(session: session, waiting: $waiting)
                .tabItem { Label("Panels", systemImage: "square.grid.2x2") }
                .tag(Place.panels)
            ApprovalsView(session: session, waiting: $waiting)
                .tabItem { Label("Approvals", systemImage: "checkmark.seal") }
                .badge(waiting)
                .tag(Place.approvals)
        }
        .environment(\.origin, session.origin)
        .task {
            if session.push { await push.start(session.api) }
        }
        .onChange(of: push.taps, initial: true) { _, taps in
            if taps > 0 { place = .approvals }
        }
    }
}

/// The areas and panels the space's manifest lists, in its order.
private struct AreasView: View {
    private struct Panel: Hashable {
        let space: String
        let id: String
        let title: String
    }

    private struct Choice: Identifiable {
        let id: String
        let title: String
    }

    let session: Session
    @Binding var waiting: Int
    @State private var manifest: Contract.Manifest?
    @State private var problem: String?
    /// The space whose panels are read; the manifest's own until the person picks another.
    @State private var chosen: String?
    @State private var settings = false

    var body: some View {
        NavigationStack {
            List {
                if let problem {
                    ProblemNote(text: problem)
                }
                if let manifest {
                    ForEach(manifest.areas, id: \.id) { area in
                        Section(area.title) {
                            ForEach(area.panels, id: \.id) { panel in
                                row(panel, space: chosen ?? manifest.space.id)
                            }
                        }
                    }
                }
            }
            .overlay { placeholder }
            .navigationTitle(manifest?.space.title ?? AppSettings.bundled.name)
            .navigationDestination(for: Panel.self) { panel in
                PanelScreen(
                    session: session, space: panel.space, panel: panel.id, title: panel.title)
            }
            .toolbar {
                if choices.count > 1 {
                    ToolbarItem(placement: .topBarTrailing) { picker }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Settings", systemImage: "gearshape") { settings = true }
                }
            }
            .refreshable { await load() }
            .task { await load() }
            .sheet(isPresented: $settings) { SettingsView(session: session) }
        }
    }

    private func row(_ panel: Contract.PanelRef, space: String) -> some View {
        NavigationLink(value: Panel(space: space, id: panel.id, title: panel.title)) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: panel.title)
                    .foregroundStyle(Tokens.ink)
                if !panel.description.isEmpty {
                    Text(verbatim: panel.description)
                        .font(.footnote)
                        .foregroundStyle(Tokens.muted)
                }
            }
        }
    }

    @ViewBuilder private var placeholder: some View {
        if manifest == nil && problem == nil {
            ProgressView()
        } else if let manifest, manifest.areas.isEmpty {
            ContentUnavailableView("No panels", systemImage: "square.grid.2x2")
        }
    }

    /// The spaces to pick from: this one, then those it reaches.
    private var choices: [Choice] {
        guard let manifest else { return [] }
        let own = Choice(id: manifest.space.id, title: manifest.space.title)
        return [own]
            + manifest.spaces.filter { $0.id != own.id }.map { Choice(id: $0.id, title: $0.title) }
    }

    private var picker: some View {
        Menu {
            Picker("Space", selection: $chosen) {
                ForEach(choices) { choice in
                    Text(verbatim: choice.title)
                        // The own space is "none chosen", which is what a new session starts with.
                        .tag(choice.id == manifest?.space.id ? String?.none : choice.id)
                }
            }
        } label: {
            Label("Space", systemImage: "rectangle.stack")
        }
    }

    private func load() async {
        do {
            guard let found = try await session.run({ try await session.api.manifest() })
            else { return }
            manifest = found
            waiting = found.waiting
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }
}

/// What the app is, and the way out.
private struct SettingsView: View {
    let session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var leaving = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    AppMark(settings: .bundled)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, Tokens.spacingL)
                        .listRowBackground(Color.clear)
                }
                Section {
                    LabeledContent("Server", value: session.origin.host() ?? "")
                    LabeledContent("Space", value: AppSettings.bundled.space)
                }
                Section {
                    Button("Sign out", role: .destructive) {
                        leaving = true
                        Task { await session.signOut() }
                    }
                    .disabled(leaving)
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}

/// Why something did not load, in the server's words, above what the screen still shows.
struct ProblemNote: View {
    let text: String

    var body: some View {
        Label {
            Text(verbatim: text)
                .foregroundStyle(Tokens.ink)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(Tokens.bad)
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
    }
}
