import AitvarasCore
import AitvarasUpdates
import Foundation
import Observation
import Security

/// This Mac's update section (D32, #148): what the signed feed offers, the
/// Update button and its card. Sparkle finds and verifies the update
/// (`AppUpdater`); the core asks for the user's OK through the policy and
/// logs it, and only then does the updater install exactly that version.
@MainActor
@Observable
public final class UpdatesModel {
    public private(set) var state: UpdateState
    public let running: String
    /// The card for the update, while it waits for the user's answer.
    public private(set) var card: Card?
    public private(set) var asking = false
    public private(set) var answering = false
    public private(set) var feedback: String?

    public struct Card: Equatable {
        public let id: String
        public let summary: String
    }

    @ObservationIgnored private let core: AitvarasCore
    @ObservationIgnored private let updater: AppUpdater?
    @ObservationIgnored private let bundleURL: URL

    /// `enabled` is false in isolated test profiles: they never reach the
    /// network for updates.
    init(core: AitvarasCore, bundle: Bundle = .main, enabled: Bool) {
        self.core = core
        bundleURL = bundle.bundleURL
        let running = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "?"
        self.running = running
        var enabled = enabled
        var feed: String?
        #if DEBUG
        // Trying the whole update in the app (docs/TESTING.md, "Mac
        // updates"): a Debug build may take a test feed, even in an
        // isolated profile. Release builds only use their own feed.
        if let test = ProcessInfo.processInfo.environment["AITVARAS_TEST_UPDATE_FEED"], !test.isEmpty {
            enabled = true
            feed = test
        }
        #endif
        if enabled {
            let updater = AppUpdater(bundle: bundle, pinned: false, feedOverride: feed, relaunch: feed == nil)
            self.updater = updater
            state = updater.state
        } else {
            updater = nil
            state = .unsupported("Updates are off in this test profile.")
        }
        updater?.onChange = { [weak self] state in
            self?.state = state
            self?.updateOnItsOwn()
        }
    }

    /// "Update on its own", as the core has it.
    @ObservationIgnored private var automatic = false

    /// Downloads and checks an offered version, to install when the user
    /// quits. The core checks the setting itself and logs it (D14, D32).
    private func updateOnItsOwn() {
        guard automatic, case .available(let version) = state, let updater, !asking else { return }
        let installer = SparkleInstaller(updater: updater, atQuit: true)
        Task {
            do {
                _ = try await core.updateAppOnItsOwn(
                    app: Self.appName, running: running, offered: version, installer: installer)
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }

    /// The three settings, as the core has them.
    func apply(checkAutomatically: Bool, keepVersion: Bool, automatic: Bool) {
        self.automatic = automatic && !keepVersion
        updater?.setPinned(keepVersion)
        updater?.setAutomaticChecks(checkAutomatically || automatic)
        updater?.setAutomatic(self.automatic)
        updateOnItsOwn()
    }

    public func check() {
        feedback = nil
        updater?.check()
    }

    /// The version the Update button installs now.
    var offered: String? {
        switch state {
        case .available(let version), .ready(let version): version
        default: nil
        }
    }

    /// The Update button: a card first, through the policy.
    public func requestUpdate() {
        guard let version = offered, let updater, !asking else { return }
        asking = true
        feedback = nil
        let listener = UpdateCardListener { [weak self] id, summary in
            self?.card = Card(id: id, summary: summary)
        }
        let installer = SparkleInstaller(updater: updater)
        let bundleURL = bundleURL
        Task {
            defer {
                asking = false
                card = nil
            }
            do {
                let keychainAsks = await Self.keychainAsks(at: bundleURL)
                let started = try await core.updateApp(
                    app: Self.appName, running: running, offered: version,
                    keychainAsks: keychainAsks, installer: installer, listener: listener)
                if !started { feedback = "Not updated." }
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }

    public func answer(approved: Bool) {
        guard let card else { return }
        answering = true
        Task {
            defer { answering = false }
            do {
                if approved {
                    try await core.approve(cardId: card.id, forProject: false)
                } else {
                    try await core.deny(cardId: card.id, reason: nil)
                }
            } catch {
                feedback = AppSession.describe(error)
            }
        }
    }

    /// Whether macOS will ask for the app's Keychain item after an update:
    /// a build without an Apple team (self-signed or ad hoc) has its items
    /// tied to the exact build (D32). The card says so. Read off the main
    /// thread.
    nonisolated static func keychainAsks(at url: URL) async -> Bool {
        await Task.detached { !hasAppleTeam(url) }.value
    }

    /// Whether the code at `url` is signed by an Apple team (Developer ID).
    /// Reads only the signature, never the Keychain.
    nonisolated static func hasAppleTeam(_ url: URL) -> Bool {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code else {
            return false
        }
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &info)
            == errSecSuccess, let info = info as? [String: Any]
        else { return false }
        return (info[kSecCodeInfoTeamIdentifier as String] as? String)?.isEmpty == false
    }

    #if DEBUG
    /// Snapshot tests draw the card without a core.
    func showForTesting(card: Card) { self.card = card }
    #endif

    static var appName: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String ?? "Aitvaras"
    }
}

private final class UpdateCardListener: AppUpdateListener {
    let present: @MainActor @Sendable (String, String) -> Void

    init(present: @escaping @MainActor @Sendable (String, String) -> Void) {
        self.present = present
    }

    func confirm(cardId: String, summary: String) {
        Task { @MainActor in present(cardId, summary) }
    }
}

/// The core's call into the updater, once the user approved. Runs on a
/// core thread; the updater lives on the main thread.
private final class SparkleInstaller: AppInstaller, @unchecked Sendable {
    // Only touched on the main thread.
    private let updater: AppUpdater
    private let atQuit: Bool

    init(updater: AppUpdater, atQuit: Bool = false) {
        self.updater = updater
        self.atQuit = atQuit
    }

    func install(version: String) -> String? {
        let started = DispatchQueue.main.sync {
            MainActor.assumeIsolated { updater.install(approved: version, atQuit: atQuit) }
        }
        return started ? nil : "The update can't start now (this Mac keeps its version, or another update runs)."
    }
}
