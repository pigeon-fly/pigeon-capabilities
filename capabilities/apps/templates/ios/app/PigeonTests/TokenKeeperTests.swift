import XCTest

@testable import Pigeon

final class TokenKeeperTests: XCTestCase {
    private let old = TokenPair(access: "a1", refresh: "r1", expiresAt: .distantPast)

    func testCallsThatNeedANewTokenShareOneRefresh() async throws {
        let server = Server()
        let vault = MemoryVault()
        let keeper = TokenKeeper(vault: vault) { try await server.refresh($0) }
        try await keeper.keep(old)

        let tokens = try await withThrowingTaskGroup(of: String.self) { group in
            for _ in 0..<20 { group.addTask { try await keeper.access() } }
            var all: [String] = []
            for try await token in group { all.append(token) }
            return all
        }

        XCTAssertEqual(tokens, Array(repeating: "a-r1", count: 20))
        let used = await server.used
        XCTAssertEqual(used, ["r1"])
        XCTAssertEqual(TokenKeeper.stored(in: vault)?.refresh, "next")
    }

    func testARefusedTokenIsReplacedOnce() async throws {
        let server = Server()
        let keeper = TokenKeeper(vault: MemoryVault()) { try await server.refresh($0) }
        try await keeper.keep(
            TokenPair(access: "a1", refresh: "r1", expiresAt: .distantFuture))
        let held = try await keeper.access()
        XCTAssertEqual(held, "a1")
        let first = try await keeper.access(replacing: "a1")
        // A slower call that also sent `a1` gets the new token without another refresh.
        let second = try await keeper.access(replacing: "a1")
        XCTAssertEqual([first, second], ["a-r1", "a-r1"])
        let used = await server.used
        XCTAssertEqual(used, ["r1"])
    }

    func testARefreshThatEndsAfterSigningOutKeepsNothing() async throws {
        let server = Server()
        let vault = MemoryVault()
        let keeper = TokenKeeper(vault: vault) { try await server.refresh($0) }
        try await keeper.keep(old)
        let call = Task { try await keeper.access() }
        while await server.used.isEmpty { await Task.yield() }
        await keeper.forget()
        do {
            _ = try await call.value
            XCTFail("a signed-out app was given a token")
        } catch {
            XCTAssertEqual(error as? Failure, .signedOut)
        }
        XCTAssertNil(TokenKeeper.stored(in: vault))
    }

    func testAFailedRefreshIsTriedAgain() async throws {
        let server = Server(failures: 1)
        let keeper = TokenKeeper(vault: MemoryVault()) { try await server.refresh($0) }
        try await keeper.keep(old)
        do {
            _ = try await keeper.access()
            XCTFail("the first refresh fails")
        } catch {
            XCTAssertTrue(error is URLError)
        }
        let token = try await keeper.access()
        XCTAssertEqual(token, "a-r1")
    }
}

/// A server that takes its time, and remembers each refresh token it was sent.
private actor Server {
    private(set) var used: [String] = []
    private var failures: Int

    init(failures: Int = 0) {
        self.failures = failures
    }

    func refresh(_ pair: TokenPair) async throws -> TokenPair {
        used.append(pair.refresh)
        try await Task.sleep(for: .milliseconds(100))
        if failures > 0 {
            failures -= 1
            throw URLError(.networkConnectionLost)
        }
        return TokenPair(
            access: "a-\(pair.refresh)", refresh: "next", expiresAt: .distantFuture)
    }
}

private final class MemoryVault: Vault, @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String: Data] = [:]

    func data(for key: String) -> Data? {
        lock.withLock { items[key] }
    }

    func set(_ data: Data, for key: String) throws {
        lock.withLock { items[key] = data }
    }

    func remove(_ key: String) {
        lock.withLock { _ = items.removeValue(forKey: key) }
    }
}
