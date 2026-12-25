import SwiftUI

/// One panel: its blocks as the server drew them.
struct PanelScreen: View {
    let session: Session
    let space: String
    let panel: String
    let title: String
    @State private var read: Contract.PanelRead?
    @State private var problem: String?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Tokens.spacingL) {
                if let problem {
                    ProblemNote(text: problem)
                }
                if let read {
                    ForEach(read.blocks.indices, id: \.self) { index in
                        BlockCard(block: read.blocks[index])
                    }
                }
            }
            .padding(Tokens.spacingL)
            .frame(maxWidth: 900)
            .frame(maxWidth: .infinity)
        }
        .background(Tokens.background)
        .overlay {
            if read == nil && problem == nil {
                ProgressView()
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { await load() }
    }

    private func load() async {
        do {
            guard
                let found = try await session.run({
                    try await session.api.read(space: space, panel: panel)
                })
            else { return }
            read = found
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }
}
