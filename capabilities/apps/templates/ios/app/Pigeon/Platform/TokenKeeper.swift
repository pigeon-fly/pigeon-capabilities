import Foundation

/// An access token and the refresh token that replaces both, once.
struct TokenPair: Codable, Equatable, Sendable {
    var access: String
    var refresh: String
    var expiresAt: Date
}

/// The one holder of the tokens. A refresh token is used once, so two calls that find the access
/// token old share one refresh instead of racing with the same token.
actor TokenKeeper {
    typealias Refresh = @Sendable (TokenPair) async throws -> TokenPair

    private static let key = "tokens"
    private let vault: any Vault
    private let refresh: Refresh
    private var pair: TokenPair?
    private var refreshing: Task<TokenPair, Error>?
    /// Moves at each sign-in and sign-out, so a refresh that ends after one is thrown away.
    private var generation = 0

    init(vault: any Vault, refresh: @escaping Refresh) {
        self.vault = vault
        self.refresh = refresh
        self.pair = Self.stored(in: vault)
    }

    /// The pair `vault` holds, if any.
    static func stored(in vault: any Vault) -> TokenPair? {
        vault.data(for: key).flatMap { try? JSONDecoder().decode(TokenPair.self, from: $0) }
    }

    var current: TokenPair? { pair }

    /// A token to send now: the held one while it has a minute left, else a new one.
    func access() async throws -> String {
        guard let pair else { throw Failure.signedOut }
        if pair.expiresAt > Date.now.addingTimeInterval(60) { return pair.access }
        return try await renewed(pair).access
    }

    /// A token to send after the server refused `rejected`. Another call may already have
    /// replaced it.
    func access(replacing rejected: String) async throws -> String {
        guard let pair else { throw Failure.signedOut }
        if pair.access != rejected { return pair.access }
        return try await renewed(pair).access
    }

    /// Keeps a new sign-in's tokens.
    func keep(_ new: TokenPair) throws {
        generation += 1
        refreshing = nil
        try save(new)
    }

    /// Forgets the tokens.
    func forget() {
        generation += 1
        refreshing = nil
        pair = nil
        vault.remove(Self.key)
    }

    private func renewed(_ old: TokenPair) async throws -> TokenPair {
        if let refreshing { return try await refreshing.value }
        let started = generation
        let task = Task { try await self.trade(old, started: started) }
        refreshing = task
        defer { if generation == started { refreshing = nil } }
        return try await task.value
    }

    private func trade(_ old: TokenPair, started: Int) async throws -> TokenPair {
        let new = try await refresh(old)
        guard generation == started else { throw Failure.signedOut }
        try save(new)
        return new
    }

    private func save(_ new: TokenPair) throws {
        pair = new
        try vault.set(JSONEncoder().encode(new), for: Self.key)
    }
}
