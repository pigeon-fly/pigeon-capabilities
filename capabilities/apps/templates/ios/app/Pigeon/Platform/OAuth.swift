import AuthenticationServices
import Foundation
import UIKit

/// OAuth 2.1 with the space's origin (docs/apps.md, "Signing in"): register once, PKCE, an https
/// callback, one-use refresh tokens.
struct OAuth: Sendable {
    static let callbackPath = "/_pigeon/oauth/callback"
    private static let clientKey = "client_id"

    let origin: URL
    let vault: any Vault

    /// The whole sign-in, in the system's browser sheet.
    @MainActor
    func signIn(name: String) async throws -> TokenPair {
        guard let host = origin.host() else { throw Failure.unexpected("no host to sign in to") }
        let client = try await clientID(name: name)
        let pkce = PKCE()
        let state = PKCE.random(16)
        do {
            let page = endpoint("authorize").appending(queryItems: [
                URLQueryItem(name: "response_type", value: "code"),
                URLQueryItem(name: "client_id", value: client),
                URLQueryItem(name: "redirect_uri", value: callback),
                URLQueryItem(name: "code_challenge", value: pkce.challenge),
                URLQueryItem(name: "code_challenge_method", value: "S256"),
                URLQueryItem(name: "state", value: state),
            ])
            let answer = try await WebSheet().open(page, host: host, path: Self.callbackPath)
            let code = try Self.code(in: answer, state: state)
            return try await token([
                "grant_type": "authorization_code", "code": code, "redirect_uri": callback,
                "client_id": client, "code_verifier": pkce.verifier,
            ])
        } catch {
            // The owner may have revoked this client; the next try registers a new one.
            vault.remove(Self.clientKey)
            throw error
        }
    }

    /// Trades the refresh token for a new pair. A refused one means the session is over.
    func refresh(_ old: TokenPair) async throws -> TokenPair {
        guard let client = storedClient else { throw Failure.signedOut }
        do {
            return try await token([
                "grant_type": "refresh_token", "refresh_token": old.refresh, "client_id": client,
            ])
        } catch is Refusal {
            throw Failure.signedOut
        }
    }

    /// Tells the server to forget the session. Best effort: signing out never waits on it.
    func revoke(_ pair: TokenPair) async {
        _ = try? await post(
            "revoke",
            form: [
                "token": pair.refresh, "token_type_hint": "refresh_token",
                "client_id": storedClient ?? "",
            ])
        vault.remove(Self.clientKey)
    }

    /// The code in the callback, once its state is the one this sign-in sent.
    static func code(in callback: URL, state: String) throws -> String {
        let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems ?? []
        func item(_ name: String) -> String? { items.first { $0.name == name }?.value }
        guard item("state") == state else {
            throw Failure.unexpected("the sign-in came back with another state")
        }
        if let error = item("error") {
            throw Failure.problems([item("error_description") ?? error])
        }
        guard let code = item("code"), !code.isEmpty else {
            throw Failure.unexpected("the sign-in came back without a code")
        }
        return code
    }

    /// `fields` as a form body. Everything but letters, digits and `-._~` is escaped.
    static func form(_ fields: [String: String]) -> Data {
        var plain = CharacterSet(charactersIn: "-._~")
        plain.insert(charactersIn: "a"..."z")
        plain.insert(charactersIn: "A"..."Z")
        plain.insert(charactersIn: "0"..."9")
        let pairs = fields.sorted { $0.key < $1.key }.map { field in
            field.key + "=" + (field.value.addingPercentEncoding(withAllowedCharacters: plain) ?? "")
        }
        return Data(pairs.joined(separator: "&").utf8)
    }

    // MARK: The endpoints

    private var callback: String { origin.at(Self.callbackPath).absoluteString }

    private var storedClient: String? {
        vault.data(for: Self.clientKey).map { String(decoding: $0, as: UTF8.self) }
    }

    private func endpoint(_ name: String) -> URL {
        origin.at("/_pigeon/oauth/\(name)")
    }

    /// The registered client's id, registering this install the first time.
    private func clientID(name: String) async throws -> String {
        if let storedClient { return storedClient }
        struct Registration: Encodable {
            let client_name: String
            let redirect_uris: [String]
        }
        struct Registered: Decodable {
            let client_id: String
        }
        let body = try JSONEncoder().encode(
            Registration(client_name: "\(name) for iOS", redirect_uris: [callback]))
        let data = try await post("register", body: body, type: "application/json")
        guard let answer = try? JSONDecoder().decode(Registered.self, from: data) else {
            throw Failure.unexpected("no client id")
        }
        try vault.set(Data(answer.client_id.utf8), for: Self.clientKey)
        return answer.client_id
    }

    private func token(_ fields: [String: String]) async throws -> TokenPair {
        struct Issued: Decodable {
            let access_token: String
            let refresh_token: String
            let expires_in: Double
        }
        let data = try await post("token", form: fields)
        guard let issued = try? JSONDecoder().decode(Issued.self, from: data) else {
            throw Failure.unexpected("no tokens")
        }
        return TokenPair(
            access: issued.access_token, refresh: issued.refresh_token,
            expiresAt: Date.now.addingTimeInterval(issued.expires_in))
    }

    private func post(_ name: String, form: [String: String]) async throws -> Data {
        try await post(
            name, body: Self.form(form), type: "application/x-www-form-urlencoded")
    }

    private func post(_ name: String, body: Data, type: String) async throws -> Data {
        var request = URLRequest(url: endpoint(name))
        request.httpMethod = "POST"
        request.httpBody = body
        request.setValue(type, forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let (data, status) = try await HTTP.send(request)
        switch status {
        case 200..<300: return data
        // The request itself is refused; a server's own trouble is not a refusal.
        case 400, 401, 403, 404: throw Refusal(data: data, status: status)
        default: throw Failure.unexpected("HTTP \(status)")
        }
    }
}

/// OAuth's own error answer (RFC 6749, 5.2).
private struct Refusal: LocalizedError {
    private struct Body: Decodable {
        let error: String?
        let error_description: String?
    }

    let errorDescription: String?

    init(data: Data, status: Int) {
        let body = try? JSONDecoder().decode(Body.self, from: data)
        errorDescription =
            body?.error_description ?? body?.error ?? "The server refused (HTTP \(status))."
    }
}

/// One sign-in page in the system's browser sheet, over the app's own window.
@MainActor
private final class WebSheet: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?

    /// Opens `page` and answers the callback's URL.
    func open(_ page: URL, host: String, path: String) async throws -> URL {
        defer { session = nil }
        return try await withCheckedThrowingContinuation { continuation in
            let session = ASWebAuthenticationSession(
                url: page, callback: .https(host: host, path: path)
            ) { callback, error in
                if let callback {
                    continuation.resume(returning: callback)
                } else {
                    continuation.resume(throwing: WebSheet.explain(error))
                }
            }
            // The browser's own session, so a person already signed in to the console only allows.
            session.prefersEphemeralWebBrowserSession = false
            session.presentationContextProvider = self
            self.session = session
            if !session.start() {
                // A session that does not start calls nothing back.
                continuation.resume(throwing: Failure.unexpected("the sign-in page did not open"))
            }
        }
    }

    /// iOS also ends the session as "cancelled" when the origin does not name this app in its
    /// association file, so its code is always shown.
    nonisolated static func explain(_ error: Error?) -> Error {
        guard let error else { return Failure.cancelled }
        let ns = error as NSError
        return Failure.problems([
            "Sign-in closed before it finished (\(ns.domain) \(ns.code)). If you did not close it, "
                + "the link between this app and its server may not be ready yet: try again in a few minutes."
        ])
    }

    nonisolated func presentationAnchor(for session: ASWebAuthenticationSession)
        -> ASPresentationAnchor
    {
        MainActor.assumeIsolated { AppWindow.current() }
    }
}

/// The window a system sheet is shown over. It must be the app's own: iOS refuses a new window
/// that belongs to no scene.
@MainActor
enum AppWindow {
    static func current() -> ASPresentationAnchor {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
        if let window = scene?.keyWindow ?? scene?.windows.first { return window }
        if let scene { return UIWindow(windowScene: scene) }
        return ASPresentationAnchor()
    }
}
