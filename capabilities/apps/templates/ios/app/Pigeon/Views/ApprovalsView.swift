import SwiftUI

/// The cards waiting for the person. An approval carries a fresh passkey assertion made for that
/// card's digest; the app's token alone never approves.
struct ApprovalsView: View {
    let session: Session
    @Binding var waiting: Int
    @State private var cards: [Contract.Card]?
    @State private var problem: String?
    /// The card being answered, so nothing is sent twice.
    @State private var busy: String?
    @State private var rejecting: Contract.Card?
    /// What came of the last answer, in the server's word.
    @State private var outcome: String?

    var body: some View {
        NavigationStack {
            ScrollViewReader { scroll in
                list(scroll)
            }
            .navigationTitle("Approvals")
        }
    }

    private func list(_ scroll: ScrollViewProxy) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Tokens.spacingL) {
                if let problem {
                    ProblemNote(text: problem)
                }
                if let outcome {
                    Text(verbatim: outcome)
                        .font(.callout)
                        .foregroundStyle(Tokens.muted)
                }
                ForEach(cards ?? [], id: \.id) { card in
                    CardView(
                        card: card, busy: busy == card.id, enabled: busy == nil,
                        approve: { Task { await approve(card) } },
                        reject: { rejecting = card })
                }
            }
            .padding(Tokens.spacingL)
            .frame(maxWidth: 700)
            .frame(maxWidth: .infinity)
        }
        .background(Tokens.background)
        .overlay { placeholder }
        .refreshable { await load() }
        // Again when a notification is tapped while this screen shows.
        .task(id: Push.shared.taps) {
            await load()
            await show(Push.shared.takeCard(), in: scroll)
        }
        .confirmationDialog(
            "Reject this?", isPresented: isRejecting, titleVisibility: .visible,
            presenting: rejecting
        ) { card in
            Button("Reject", role: .destructive) { Task { await reject(card) } }
            Button("Cancel", role: .cancel) {}
        } message: { card in
            Text(verbatim: card.title)
        }
    }

    @ViewBuilder private var placeholder: some View {
        if cards == nil && problem == nil {
            ProgressView()
        } else if let cards, cards.isEmpty {
            ContentUnavailableView("Nothing is waiting", systemImage: "checkmark.seal")
        }
    }

    private var isRejecting: Binding<Bool> {
        Binding(get: { rejecting != nil }, set: { if !$0 { rejecting = nil } })
    }

    private func load() async {
        do {
            guard let found = try await session.run({ try await session.api.cards() })
            else { return }
            cards = found
            waiting = found.count
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    /// Brings the card a notification named into view. One no longer waiting leaves the list as
    /// it is.
    private func show(_ card: String?, in scroll: ScrollViewProxy) async {
        guard let card, cards?.contains(where: { $0.id == card }) == true else { return }
        // The list lays its cards out before it can scroll to one.
        try? await Task.sleep(for: .milliseconds(100))
        withAnimation { scroll.scrollTo(card, anchor: .top) }
    }

    private func approve(_ card: Contract.Card) async {
        await answer(card) {
            let begin = try await session.api.beginApproval(card.id)
            // The passkey signs for what the server says now; that must be what was shown.
            guard begin.digest == card.digest else {
                throw Failure.problems(["This changed since it was shown. Check it again."])
            }
            let assertion = try await PasskeyPrompt().assertion(for: begin)
            return try await session.api.finishApproval(card.id, assertion)
        }
    }

    private func reject(_ card: Contract.Card) async {
        await answer(card) { try await session.api.reject(card.id) }
    }

    /// Sends one answer, then reads the cards again whatever came of it.
    private func answer(_ card: Contract.Card, _ send: () async throws -> String) async {
        guard busy == nil else { return }
        busy = card.id
        outcome = nil
        defer { busy = nil }
        var failure: String?
        do {
            if let status = try await session.run(send) {
                outcome = "\(card.title): \(status)"
            }
        } catch Failure.cancelled {
            return
        } catch {
            failure = error.localizedDescription
        }
        await load()
        if let failure { problem = failure }
    }
}

private struct CardView: View {
    let card: Contract.Card
    let busy: Bool
    let enabled: Bool
    let approve: () -> Void
    let reject: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingM) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Text(verbatim: card.title)
                        .font(.headline)
                        .foregroundStyle(Tokens.ink)
                        .accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 0)
                    if busy { ProgressView() }
                }
                Text(verbatim: "\(card.space) · \(card.status)")
                    .font(.footnote)
                    .foregroundStyle(Tokens.muted)
            }
            VStack(alignment: .leading, spacing: 4) {
                ForEach(card.lines.indices, id: \.self) { index in
                    Text(verbatim: card.lines[index])
                        .font(.callout)
                        .foregroundStyle(Tokens.ink)
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                Moment(ms: card.askedMs, prefix: "Asked by \(card.askedBy), ")
                Moment(ms: card.expiresMs, prefix: "Expires ")
                Text(verbatim: card.digest)
                    .font(.caption2.monospaced())
                    .foregroundStyle(Tokens.muted)
                    .textSelection(.enabled)
                    .accessibilityLabel(Text(verbatim: "Digest \(card.digest)"))
            }
            HStack(spacing: Tokens.spacingM) {
                Button(action: approve) {
                    Text("Approve")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                Button(role: .destructive, action: reject) {
                    Text("Reject")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
            }
            .controlSize(.large)
            .disabled(!enabled)
        }
        .padding(Tokens.spacingL)
        .background(Tokens.surface, in: shape)
        .overlay(shape.strokeBorder(Tokens.line, lineWidth: 1))
    }

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: Tokens.radius, style: .continuous)
    }
}
