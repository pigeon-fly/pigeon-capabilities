import SwiftUI

/// The entry point. `Pigeon.json` decides which app this is: one that only says what it is, or
/// one a person signs in to.
@main
struct PigeonApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var session = Session.bundled()

    var body: some Scene {
        WindowGroup {
            if let session {
                Root(session: session)
            } else {
                AboutView(settings: .bundled)
            }
        }
    }
}

/// The signed-in app, or the way in.
private struct Root: View {
    let session: Session

    var body: some View {
        if session.signedIn {
            HomeView(session: session)
        } else {
            SignInView(session: session)
        }
    }
}
