import SwiftUI

/// The way in: what the app is, one button, and why the last try or session ended.
struct SignInView: View {
    let session: Session
    @State private var busy = false
    @State private var problem: String?

    var body: some View {
        Centred {
            VStack(spacing: Tokens.spacingL * 2) {
                AppMark(settings: .bundled)
                VStack(spacing: Tokens.spacingM) {
                    Button {
                        Task { await signIn() }
                    } label: {
                        Text(busy ? "Signing in…" : "Sign in")
                            .frame(maxWidth: 320)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(busy)
                    if let text = problem ?? session.notice {
                        Text(verbatim: text)
                            .font(.callout)
                            .foregroundStyle(Tokens.bad)
                            .multilineTextAlignment(.center)
                    }
                }
            }
        }
    }

    private func signIn() async {
        busy = true
        problem = nil
        defer { busy = false }
        do {
            try await session.signIn()
        } catch {
            problem = error.localizedDescription
        }
    }
}
