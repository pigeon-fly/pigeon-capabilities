import Foundation
import Security

/// Where the app keeps its sign-in. A protocol, so tests keep it in memory.
protocol Vault: Sendable {
    func data(for key: String) -> Data?
    func set(_ data: Data, for key: String) throws
    func remove(_ key: String)
}

/// The keychain, on this device only: never in a backup or on another device.
struct Keychain: Vault {
    /// One origin's items, so an app rebuilt for another origin never sends it an old token.
    let service: String

    func data(for key: String) -> Data? {
        var query = item(key)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess else { return nil }
        return out as? Data
    }

    func set(_ data: Data, for key: String) throws {
        remove(key)
        var query = item(key)
        query[kSecValueData as String] = data
        // After the first unlock, not only while unlocked: iOS may start the app early.
        query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else { throw Failure.keychain(status) }
    }

    func remove(_ key: String) {
        SecItemDelete(item(key) as CFDictionary)
    }

    private func item(_ key: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
        ]
    }
}
