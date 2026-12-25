import Foundation
import Observation

/// Whether a person is signed in, and the calls made for them.
@MainActor
@Observable
final class Session {
    private(set) var signedIn: Bool
    /// Why the server ended the last session; nil after the person's own sign-out.
    private(set) var notice: String?

    let origin: URL
    let push: Bool
    let api: API
    private let oauth: OAuth
    private let keeper: TokenKeeper

    init(origin: URL, push: Bool, vault: any Vault) {
        let oauth = OAuth(origin: origin, vault: vault)
        let keeper = TokenKeeper(vault: vault) { try await oauth.refresh($0) }
        self.origin = origin
        self.push = push
        self.oauth = oauth
        self.keeper = keeper
        self.api = API(origin: origin, keeper: keeper)
        self.signedIn = TokenKeeper.stored(in: vault) != nil
    }

    /// This app's session; nil when nobody signs in to it.
    static func bundled() -> Session? {
        guard let origin = AppSettings.bundled.service else { return nil }
        return Session(
            origin: origin, push: AppSettings.bundled.push,
            vault: Keychain(service: origin.absoluteString))
    }

    func signIn() async throws {
        let pair = try await oauth.signIn(name: AppSettings.bundled.name)
        try await keeper.keep(pair)
        notice = nil
        signedIn = true
    }

    /// The person's sign-out: the server forgets the device and the tokens if it can be reached,
    /// and this device forgets them either way.
    func signOut() async {
        if push { await Push.shared.stop() }
        if let pair = await keeper.current { await oauth.revoke(pair) }
        await end(notice: nil)
    }

    /// Runs a call for a screen: nil when it was given up, its value, or the error thrown. A
    /// session the server ended goes back to the sign-in screen.
    func run<T>(_ call: () async throws -> T) async throws -> T? {
        do {
            return try await call()
        } catch Failure.signedOut {
            await end(notice: Failure.signedOut.errorDescription)
            return nil
        } catch where error.isCancellation {
            return nil
        }
    }

    private func end(notice: String?) async {
        await keeper.forget()
        self.notice = notice
        signedIn = false
    }
}
