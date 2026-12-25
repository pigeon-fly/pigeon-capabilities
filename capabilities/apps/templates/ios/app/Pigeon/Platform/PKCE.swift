import CryptoKit
import Foundation

/// Base64url without padding (RFC 4648), as PKCE and passkeys write bytes.
enum Base64URL {
    static func encode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    /// The bytes of `text`, or nil when it is not base64url.
    static func decode(_ text: String) -> Data? {
        var padded = text.replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        while padded.count % 4 != 0 { padded += "=" }
        return Data(base64Encoded: padded)
    }
}

/// One sign-in's proof key (RFC 7636, S256).
struct PKCE {
    let verifier: String

    init(verifier: String = PKCE.random(32)) {
        self.verifier = verifier
    }

    var challenge: String {
        Base64URL.encode(Data(SHA256.hash(data: Data(verifier.utf8))))
    }

    /// `count` random bytes, as text. The system's generator is cryptographically secure.
    static func random(_ count: Int) -> String {
        Base64URL.encode(Data((0..<count).map { _ in UInt8.random(in: .min ... .max) }))
    }
}
