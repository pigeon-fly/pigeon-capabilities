import Foundation

/// `Pigeon.json` in the bundle: whose app this is and what it may do (docs/apps.md).
struct AppSettings: Decodable, Equatable, Sendable {
    let contract: Int
    let space: String
    let name: String
    let version: String
    let build: Int
    /// The commit of the shell this app is built from.
    let source: String
    /// The space's origin; none in an app nobody signs in to.
    let origin: URL?
    let signIn: Bool
    let push: Bool

    private enum CodingKeys: String, CodingKey {
        case contract, space, name, version, build, source, origin, push
        case signIn = "sign_in"
    }

    /// Where the app signs in and reads from, when it does either.
    var service: URL? { signIn ? origin : nil }

    static func decode(_ data: Data) throws -> AppSettings {
        try JSONDecoder().decode(AppSettings.self, from: data)
    }

    /// This app's own. A bundle without it is a broken build, so the app stops at once.
    static let bundled: AppSettings = {
        guard let url = Bundle.main.url(forResource: "Pigeon", withExtension: "json"),
            let data = try? Data(contentsOf: url),
            let settings = try? decode(data)
        else { fatalError("Pigeon.json is missing or cannot be read") }
        return settings
    }()
}
