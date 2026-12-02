import AitvarasCore
import Foundation
import UserNotifications

/// The notification capability (D5) on macOS: the core decides what to
/// post, this posts it through the Notification Center.
///
/// Off when the process has no bundle (package tests) or when
/// `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1` (isolated test profiles).
public final class MacNotifier: NotificationSink, @unchecked Sendable {
    private let center: UNUserNotificationCenter?

    public init(enabled: Bool) {
        center = enabled && Bundle.main.bundleIdentifier != nil ? .current() : nil
    }

    public static func fromEnvironment() -> MacNotifier {
        let disabled = ProcessInfo.processInfo.environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] == "1"
        return MacNotifier(enabled: !disabled)
    }

    /// Asks once; macOS remembers the answer.
    public func requestPermission() {
        center?.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    public func post(notification: NotificationRequest) {
        guard let center else { return }
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.body = notification.body
        if notification.needsYou {
            content.sound = .default
            content.interruptionLevel = .timeSensitive
        }
        // The ID is stable per subject, so a repost replaces the old one.
        center.add(UNNotificationRequest(identifier: notification.id, content: content, trigger: nil))
    }

    /// Removes notifications whose subject is settled.
    func withdraw(_ ids: [String]) {
        guard let center, !ids.isEmpty else { return }
        center.removeDeliveredNotifications(withIdentifiers: ids)
        center.removePendingNotificationRequests(withIdentifiers: ids)
    }
}
