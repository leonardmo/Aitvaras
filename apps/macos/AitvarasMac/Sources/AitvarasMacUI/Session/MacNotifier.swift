import AitvarasCore
import Foundation
import UserNotifications

/// The notification capability (D5) on macOS: the core decides what to
/// post, this posts it through the Notification Center.
///
/// Off when the process has no bundle (package tests) or when
/// `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1` (isolated test profiles).
///
/// The user's two switches are applied in the core. This adds what only the
/// window knows: nothing for the chat the user is looking at (DS29).
public final class MacNotifier: NSObject, NotificationSink, UNUserNotificationCenterDelegate, @unchecked Sendable {
    private let center: UNUserNotificationCenter?
    private let lock = NSLock()
    private var watched: String?
    /// Why macOS couldn't ask the user, from the last request.
    private var problem: String?

    public init(enabled: Bool) {
        center = enabled && Bundle.main.bundleIdentifier != nil ? .current() : nil
        super.init()
        center?.delegate = self
    }

    /// Opens what a pressed notification is about. One pressed before this is
    /// set, as when it started the app, comes as soon as it is.
    @MainActor var open: ((SidebarSelection?) -> Void)? {
        didSet {
            guard let open, let first = pressed else { return }
            pressed = nil
            open(first.target)
        }
    }
    @MainActor private var pressed: (target: SidebarSelection?, Void)?

    @MainActor func press(_ target: SidebarSelection?) {
        if let open { open(target) } else { pressed = (target, ()) }
    }

    /// The same for a file that arrived.
    @MainActor var openFile: ((FileNotice) -> Void)? {
        didSet {
            guard let openFile, let file = pressedFile else { return }
            pressedFile = nil
            openFile(file)
        }
    }
    @MainActor private var pressedFile: FileNotice?

    @MainActor func press(_ file: FileNotice) {
        if let openFile { openFile(file) } else { pressedFile = file }
    }

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { return }
        if let file = FileNotice(id: response.notification.request.identifier) { return await press(file) }
        let target = NoticeTarget.read(response.notification.request.content.userInfo)
        await press(target)
    }

    /// This Mac's own chat on screen in the front window, if any.
    func looking(at chat: String?) {
        lock.withLock { watched = chat }
    }

    /// Whether `notification` is news to the user right now.
    func isNews(_ notification: NotificationRequest) -> Bool {
        guard let chat = notification.chat else { return true }
        return lock.withLock { watched } != chat
    }

    /// Also while the app is in front: the chat it's about isn't on screen.
    public func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    public static func fromEnvironment() -> MacNotifier {
        let disabled = ProcessInfo.processInfo.environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] == "1"
        return MacNotifier(enabled: !disabled)
    }

    /// Asks once; macOS remembers the answer. After a no it comes back with an
    /// error at once, which `access` tells as what it is.
    public func requestPermission() {
        center?.requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] _, error in
            guard let self else { return }
            lock.withLock { self.problem = error?.localizedDescription }
        }
    }

    /// What macOS allows right now.
    func access() async -> NotificationAccess {
        guard let center else { return .allowed }
        let settings = await center.notificationSettings()
        return NotificationAccess(
            status: settings.authorizationStatus, alertStyle: settings.alertStyle, alerts: settings.alertSetting,
            badge: settings.badgeSetting, list: settings.notificationCenterSetting, problem: lock.withLock { problem })
    }

    public func post(notification: NotificationRequest) {
        guard isNews(notification) else { return }
        post(notification, opening: NoticeTarget.of(notification))
    }

    public func takeDown(id: String) { withdraw([id]) }

    /// For tests, which have no Notification Center.
    @MainActor var posted: ((NotificationRequest, SidebarSelection) -> Void)?

    /// About a chat of a paired device.
    @MainActor func postForDevice(_ notification: NotificationRequest, opening target: SidebarSelection) {
        posted?(notification, target)
        post(notification, opening: target)
    }

    private func post(_ notification: NotificationRequest, opening target: SidebarSelection?) {
        guard let center else { return }
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.body = notification.body
        content.userInfo = target.map(NoticeTarget.info) ?? [:]
        if notification.needsYou {
            content.sound = notification.silent ? nil : .default
            content.interruptionLevel = .timeSensitive
        }
        // The ID is stable per subject, so a repost replaces the old one.
        center.add(UNNotificationRequest(identifier: notification.id, content: content, trigger: nil))
    }

    /// After a start: removes what an earlier run posted under `prefix`,
    /// except `kept`.
    func withdrawOthers(prefix: String, keeping kept: Set<String>) {
        guard let center else { return }
        center.getDeliveredNotifications { [weak self] shown in
            self?.withdraw(shown.map(\.request.identifier).filter { $0.hasPrefix(prefix) && !kept.contains($0) })
        }
    }

    /// Removes notifications whose subject is settled.
    func withdraw(_ ids: [String]) {
        guard let center, !ids.isEmpty else { return }
        center.removeDeliveredNotifications(withIdentifiers: ids)
        center.removePendingNotificationRequests(withIdentifiers: ids)
    }
}
