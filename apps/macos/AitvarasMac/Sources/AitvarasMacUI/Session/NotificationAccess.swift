import AppKit
import UserNotifications

/// What macOS lets the app's notifications do. macOS asks the user once, at
/// the first start; after a no it refuses for good without a word, and the
/// number on the icon goes with it.
enum NotificationAccess: Equatable, Sendable {
    /// Allowed, or nobody can tell (no bundle, an isolated profile).
    case allowed
    /// The user said no, or turned them off.
    case refused
    /// Allowed, but neither shown on the screen nor counted on the icon, or
    /// one of the two.
    case partly(banners: Bool, number: Bool, list: Bool)
    /// macOS didn't even ask the user.
    case failed(String)

    init(
        status: UNAuthorizationStatus, alertStyle: UNAlertStyle, alerts: UNNotificationSetting,
        badge: UNNotificationSetting, list: UNNotificationSetting, problem: String?
    ) {
        switch status {
        case .denied: self = .refused
        case .notDetermined: self = problem.map { .failed($0) } ?? .allowed
        default:
            let (banners, number) = (alertStyle != .none && alerts != .disabled, badge != .disabled)
            self = banners && number ? .allowed : .partly(banners: banners, number: number, list: list != .disabled)
        }
    }

    /// The row in Settings; `nil` when there is nothing to say.
    var notice: (label: String, hint: String)? {
        switch self {
        case .allowed: nil
        case .refused:
            ("macOS doesn't allow notifications",
             "You don't hear when a chat needs you, and the icon shows no number. Allow them in System Settings.")
        case .partly(banners: false, let number, let list):
            (number ? "macOS shows no banners" : "macOS shows no banners and no number",
             list ? "Notifications only go to Notification Center." : "You may not notice when a chat needs you.")
        case .partly: ("macOS hides the number on the icon", "It says how much waits for your answer.")
        case .failed(let problem): ("macOS didn't ask about notifications", problem)
        }
    }

    /// This app's page in System Settings.
    static func page(of bundle: String) -> URL? {
        URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(bundle)")
    }

    @MainActor
    static func openSystemSettings() {
        guard let bundle = Bundle.main.bundleIdentifier, let page = page(of: bundle) else { return }
        NSWorkspace.shared.open(page)
    }
}
