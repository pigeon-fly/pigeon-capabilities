import Observation
import UIKit
import UserNotifications

/// This device's registration for pushes, and where a tapped one leads.
@MainActor
@Observable
final class Push {
    static let shared = Push()

    /// How many notifications the person tapped: each opens Approvals and reads it again.
    private(set) var taps = 0
    /// The card the last tapped one names, until Approvals takes it.
    @ObservationIgnored private var card: String?

    @ObservationIgnored private var api: API?
    @ObservationIgnored private var token: String?

    /// Asks the person (iOS asks once), then registers with Apple. Apple's token arrives at the
    /// app delegate and goes to the server from there.
    func start(_ api: API) async {
        self.api = api
        let granted = try? await UNUserNotificationCenter.current()
            .requestAuthorization(options: [.alert, .sound, .badge])
        if granted == true { UIApplication.shared.registerForRemoteNotifications() }
    }

    /// The person tapped a notification that names `card`, if it names one.
    func tapped(card: String?) {
        self.card = card
        taps += 1
    }

    /// The card to show, once.
    func takeCard() -> String? {
        defer { card = nil }
        return card
    }

    /// Best effort: a failed registration is tried again at the next start. A space with pushes
    /// off refuses it (`runtime.push_off`), which means only that none will come.
    func received(_ deviceToken: Data) async {
        let hex = deviceToken.map { String(format: "%02x", $0) }.joined()
        guard let api, token != hex else { return }
        do {
            try await api.registerDevice(token: hex, environment: Self.environment)
            token = hex
        } catch {
            token = nil
        }
    }

    /// Forgets this device, here and (best effort) at the server.
    func stop() async {
        UIApplication.shared.unregisterForRemoteNotifications()
        try? await api?.removeDevice()
        api = nil
        token = nil
    }

    /// Which of Apple's services gave the token: the provisioning profile says. An app from the
    /// App Store has no profile in it and is always production.
    static var environment: String {
        if let profile = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
            let data = try? Data(contentsOf: profile),
            let found = profileEnvironment(in: data)
        {
            return found
        }
        #if DEBUG
            return "development"
        #else
            return "production"
        #endif
    }

    /// `aps-environment` in a profile: a signed envelope around a plist.
    nonisolated static func profileEnvironment(in data: Data) -> String? {
        guard let start = data.range(of: Data("<?xml".utf8)),
            let end = data.range(
                of: Data("</plist>".utf8), options: [], in: start.lowerBound..<data.endIndex),
            let plist = try? PropertyListSerialization.propertyList(
                from: data.subdata(in: start.lowerBound..<end.upperBound), format: nil)
                as? [String: Any],
            let entitlements = plist["Entitlements"] as? [String: Any],
            let value = entitlements["aps-environment"] as? String
        else { return nil }
        return ["development", "production"].contains(value) ? value : nil
    }
}

/// Apple's push callbacks. In an app without pushes none of them is ever called.
final class AppDelegate: NSObject, UIApplicationDelegate {
    private let taps = NotificationTaps()

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // Set before launch ends, or a tap that started the app is lost.
        if AppSettings.bundled.push { UNUserNotificationCenter.current().delegate = taps }
        return true
    }

    func application(
        _ application: UIApplication,
        didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data
    ) {
        Task { @MainActor in await Push.shared.received(deviceToken) }
    }
}

/// Notifications while the app runs, and taps. The completion-handler forms: UIKit wants them
/// called on the main thread, where iOS calls these.
final class NotificationTaps: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler:
            @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }

    /// The only push so far says a card waits, so a tap opens Approvals, at that card. Nothing
    /// is answered from the notification itself.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if response.actionIdentifier == UNNotificationDefaultActionIdentifier {
            let card = Self.card(in: response.notification.request.content.userInfo)
            Task { @MainActor in Push.shared.tapped(card: card) }
        }
        completionHandler()
    }

    /// The card a push names: `{"aps": …, "card": "<id>"}`.
    static func card(in payload: [AnyHashable: Any]) -> String? {
        payload["card"] as? String
    }
}
