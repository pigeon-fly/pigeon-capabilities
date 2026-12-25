import Foundation

/// Why a call or a sign-in stopped, in words a person can act on.
enum Failure: LocalizedError, Equatable {
    /// The server's own problems, shown in its words.
    case problems([String])
    /// The server answered something that is not the contract.
    case unexpected(String)
    /// The person closed a system sheet.
    case cancelled
    /// There is no session any more.
    case signedOut
    case keychain(Int32)

    var errorDescription: String? {
        switch self {
        case .problems(let messages): return messages.joined(separator: "\n")
        case .unexpected(let what): return "The server answered something unexpected: \(what)."
        case .cancelled: return "Closed before it finished."
        case .signedOut: return "Your session ended. Sign in again."
        case .keychain(let status): return "The keychain refused the request (\(status))."
        }
    }
}

extension Error {
    /// Whether the app itself gave up, as when a screen closes while it loads: nothing to show.
    var isCancellation: Bool {
        self is CancellationError || (self as? URLError)?.code == .cancelled
    }
}
