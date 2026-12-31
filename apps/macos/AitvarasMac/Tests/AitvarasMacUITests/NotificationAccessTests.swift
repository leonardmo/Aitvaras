import UserNotifications
import XCTest
@testable import AitvarasMacUI

/// Settings says when macOS keeps notifications back, which macOS itself
/// tells only the app.
final class NotificationAccessTests: XCTestCase {
    private func access(
        _ status: UNAuthorizationStatus, _ style: UNAlertStyle = .banner, alerts: UNNotificationSetting = .enabled,
        badge: UNNotificationSetting = .enabled, list: UNNotificationSetting = .enabled, problem: String? = nil
    ) -> NotificationAccess {
        NotificationAccess(status: status, alertStyle: style, alerts: alerts, badge: badge, list: list, problem: problem)
    }

    func testANoIsShownWhateverElseMacOSSays() {
        XCTAssertEqual(access(.denied, .none, badge: .disabled, problem: "Not allowed"), .refused)
        XCTAssertEqual(access(.denied).notice?.label, "macOS doesn't allow notifications")
    }

    func testAnErrorIsShownWhenTheQuestionNeverCame() {
        XCTAssertEqual(access(.notDetermined, problem: "Broken"), .failed("Broken"))
        XCTAssertEqual(access(.notDetermined, problem: "Broken").notice?.hint, "Broken")
        XCTAssertNil(access(.notDetermined).notice, "the question is on the screen")
    }

    func testWhatIsTurnedOffInSystemSettingsIsNamed() {
        XCTAssertNil(access(.authorized).notice)
        XCTAssertNil(access(.authorized, .alert, problem: "from before the user allowed them").notice)
        XCTAssertEqual(access(.authorized, .none).notice?.label, "macOS shows no banners")
        XCTAssertEqual(access(.authorized, alerts: .disabled).notice?.label, "macOS shows no banners")
        XCTAssertEqual(access(.authorized, .none).notice?.hint, "Notifications only go to Notification Center.")
        XCTAssertEqual(access(.authorized, .none, list: .disabled).notice?.hint, "You may not notice when a chat needs you.")
        XCTAssertEqual(access(.authorized, badge: .disabled).notice?.label, "macOS hides the number on the icon")
        XCTAssertEqual(access(.authorized, .none, badge: .disabled).notice?.label, "macOS shows no banners and no number")
    }

    func testTheButtonOpensTheAppsOwnPage() {
        XCTAssertEqual(
            NotificationAccess.page(of: "app.example")?.absoluteString,
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=app.example")
    }

    func testAnIsolatedProfileSaysNothing() async {
        let access = await MacNotifier(enabled: false).access()
        XCTAssertEqual(access, .allowed)
    }
}
