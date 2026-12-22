import Foundation
import Sparkle

/// One-button updates of a Mac app bundle through Sparkle (D32, #148).
///
/// Sparkle fetches the feed, checks its Ed25519 signature and the
/// archive's against the key in the running build's Info.plist (before
/// unpacking), and offers only a version newer than the running one. This
/// class is Sparkle's user driver: it shows no windows of its own, answers
/// "install" only for the version the user approved ([`UpdateGate`]) and
/// reports everything else as an ``UpdateState``.
@MainActor
public final class AppUpdater: NSObject {
    public private(set) var state: UpdateState {
        didSet { if state != oldValue { onChange?(state) } }
    }
    /// Called on every change of ``state``.
    public var onChange: ((UpdateState) -> Void)?
    /// The running version, as people read it.
    public let running: String
    private var gate: UpdateGate
    private var updater: SPUUpdater?
    private let problem: String?
    private let feedOverride: String?
    /// The update cycle of an approved install finished.
    public var onCycleEnd: ((_ installed: Bool, _ error: String?) -> Void)?
    private var installedVersion: String?
    /// Sparkle was told to download and install the approved version.
    /// It asks again before replacing a running app; one that isn't
    /// running (the tests' bundle) it replaces right away.
    private var repliedInstall = false
    private var startAfterCycle = false
    /// The running install waits for the app to quit ("Update on its own").
    private var atQuit = false
    /// The checked version that installs at the next quit.
    private var staged: String?
    /// A staged version is being thrown away: the user turned "Update on
    /// its own" off or keeps this version.
    private var discarding = false
    /// The cycle that throws it away has started.
    private var discardStarted = false

    /// `bundle` is the app to update (the running app's main bundle).
    /// `feedOverride` exists for the update tests, which serve a feed on
    /// loopback; the app never passes one.
    /// Whether the app opens again after an update. Off for a test feed:
    /// the new copy would start without the test's isolated profile.
    private let relaunch: Bool
    /// Where Sparkle keeps this app's settings (the host bundle's defaults).
    private let hostDefaults: UserDefaults

    public init(bundle: Bundle, pinned: Bool, feedOverride: String? = nil, relaunch: Bool = true) {
        self.relaunch = relaunch
        hostDefaults = bundle == .main
            ? .standard : UserDefaults(suiteName: bundle.bundleIdentifier) ?? .standard
        let info = bundle.infoDictionary ?? [:]
        running = info["CFBundleShortVersionString"] as? String ?? "?"
        problem = UpdateConfig.problem(in: info)
        self.feedOverride = feedOverride
        gate = UpdateGate(pinned: pinned)
        state = problem.map(UpdateState.unsupported) ?? (pinned ? .pinned : .idle)
        super.init()
        guard problem == nil else { return }
        let updater = SPUUpdater(hostBundle: bundle, applicationBundle: bundle, userDriver: self, delegate: self)
        do {
            try updater.start()
            // The feed is the Info.plist's (or the tests'), never one left
            // in the app's user defaults.
            updater.clearFeedURLFromUserDefaults()
            self.updater = updater
        } catch {
            state = .unsupported("Updates can't start: \(error.localizedDescription)")
        }
    }

    public var canUpdate: Bool { updater != nil }

    /// Checks daily in the background when on; checks only read the feed.
    public func setAutomaticChecks(_ on: Bool) {
        updater?.automaticallyChecksForUpdates = on && !gate.pinned
    }

    /// Keeps this version: no checks, no installs, until turned off.
    public func setPinned(_ on: Bool) {
        gate.setPinned(on)
        guard updater != nil else { return }
        if on {
            updater?.automaticallyChecksForUpdates = false
            state = .pinned
            discardStaged()
        } else if state == .pinned {
            state = .idle
        }
    }

    /// What the daily check does, now: a scheduled check in the
    /// background. Installs nothing unless approved. For the update tests.
    public func checkInBackground() {
        guard let updater, !gate.pinned else { return }
        updater.checkForUpdatesInBackground()
    }

    /// Looks for a newer verified release. Installs nothing.
    public func check() {
        guard let updater, !gate.pinned, !isInstalling else { return }
        state = .checking
        updater.checkForUpdateInformation()
    }

    /// Whether updates may install when the app quits. Turning it off also
    /// throws away one that already waits for that, and one still on its way.
    public func setAutomatic(_ on: Bool) {
        guard !on else { return }
        if atQuit, case .downloading(let version) = state {
            // Sparkle asks once more when it is downloaded, and gets a no.
            gate.finish()
            atQuit = false
            if startAfterCycle {
                startAfterCycle = false
                state = .available(version)
            }
        }
        discardStaged()
    }

    private func discardStaged() {
        guard let updater, staged != nil, !discarding else { return }
        discarding = true
        discardStarted = false
        gate.finish()
        // Only a cycle reaches the staged update; a running one ends first.
        if !updater.sessionInProgress { startDiscard(updater) }
    }

    private func startDiscard(_ updater: SPUUpdater) {
        discardStarted = true
        updater.checkForUpdates()
    }

    /// Installs `version` after the user approved it. Sparkle checks the
    /// feed again; anything but exactly this version installs nothing.
    /// `atQuit`: download and check it now, replace the app when it quits.
    @discardableResult
    public func install(approved version: String, atQuit: Bool = false) -> Bool {
        guard let updater, !isInstalling, !discarding, gate.approve(version) else { return false }
        self.atQuit = atQuit
        state = atQuit ? .downloading(version) : .installing(version)
        repliedInstall = false
        // One cycle at a time: after a running check ends, if one is.
        if updater.sessionInProgress {
            startAfterCycle = true
        } else {
            updater.checkForUpdates()
        }
        return true
    }

    private var isInstalling: Bool {
        switch state {
        case .installing, .downloading: true
        default: false
        }
    }

    private func fail(_ message: String) {
        gate.finish()
        state = .failed(message)
    }
}

extension AppUpdater: SPUUserDriver {
    public func show(
        _ request: SPUUpdatePermissionRequest,
        reply: @escaping (SUUpdatePermissionResponse) -> Void
    ) {
        // The setting decides; Sparkle never asks on its own.
        reply(SUUpdatePermissionResponse(automaticUpdateChecks: false, sendSystemProfile: false))
    }

    public func showUserInitiatedUpdateCheck(cancellation: @escaping () -> Void) {}

    public func showUpdateFound(
        with appcastItem: SUAppcastItem,
        state userState: SPUUserUpdateState,
        reply: @escaping (SPUUserUpdateChoice) -> Void
    ) {
        let version = appcastItem.versionString
        if discarding {
            reply(Self.choice(allowed: false, staged: userState.stage == .installing))
            discarded(offered: version)
            return
        }
        let allowed = !appcastItem.isInformationOnlyUpdate && gate.mayInstall(version)
        let choice = Self.choice(allowed: allowed, staged: userState.stage == .installing)
        if choice == .skip, version == staged {
            // A check came by while it waits for the quit: it keeps waiting.
            reply(.dismiss)
            state = .ready(version)
            return
        }
        if choice != .install {
            // A newer offer than the approved one, or no approval at all:
            // show it and wait for the user's OK.
            reply(choice)
            gate.finish()
            state = gate.pinned ? .pinned : .available(version)
            return
        }
        if atQuit, userState.stage == .installing {
            // Already downloaded and checked; it keeps waiting for the quit.
            wait(for: version, reply: reply)
            return
        }
        installedVersion = version
        repliedInstall = true
        reply(.install)
    }

    public func showUpdateReleaseNotes(with downloadData: SPUDownloadData) {}
    public func showUpdateReleaseNotesFailedToDownloadWithError(_ error: any Error) {}

    public func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        gate.finish()
        state = gate.pinned ? .pinned : .upToDate
        acknowledgement()
    }

    public func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        fail(Self.describe(error))
        acknowledgement()
    }

    public func showDownloadInitiated(cancellation: @escaping () -> Void) {}
    public func showDownloadDidReceiveExpectedContentLength(_ expectedContentLength: UInt64) {}
    public func showDownloadDidReceiveData(ofLength length: UInt64) {}
    public func showDownloadDidStartExtractingUpdate() {}
    public func showExtractionReceivedProgress(_ progress: Double) {}

    public func showReady(toInstallAndRelaunch reply: @escaping (SPUUserUpdateChoice) -> Void) {
        // Signatures passed; install now only if this is still the approved
        // version (the user may have pinned meanwhile).
        let allowed = installedVersion.map(gate.mayInstall) ?? false
        let choice = Self.choice(allowed: allowed, staged: true)
        if choice == .install, atQuit, let version = installedVersion {
            wait(for: version, reply: reply)
        } else if choice == .install {
            reply(.install)
        } else {
            reply(choice)
            repliedInstall = false
            gate.finish()
            state = gate.pinned ? .pinned : .idle
        }
    }

    /// Leaves a checked update for Sparkle to install when the app quits,
    /// which is what `.dismiss` means for a staged one.
    private func wait(for version: String, reply: (SPUUserUpdateChoice) -> Void) {
        reply(.dismiss)
        repliedInstall = false
        atQuit = false
        staged = version
        gate.finish()
        state = .ready(version)
    }

    private func discarded(offered version: String?) {
        discarding = false
        staged = nil
        state = gate.pinned ? .pinned : version.map(UpdateState.available) ?? .idle
    }

    public func showInstallingUpdate(
        withApplicationTerminated applicationTerminated: Bool,
        retryTerminatingApplication: @escaping () -> Void
    ) {}

    public func showUpdateInstalledAndRelaunched(_ relaunched: Bool, acknowledgement: @escaping () -> Void) {
        acknowledgement()
    }

    public func dismissUpdateInstallation() {}

    /// The answer to Sparkle for an offer. A staged update (downloaded,
    /// ready to replace the app) that may no longer install is cancelled
    /// with `.skip`: after `.dismiss` Sparkle would still install it when
    /// the app quits.
    public nonisolated static func choice(allowed: Bool, staged: Bool) -> SPUUserUpdateChoice {
        allowed ? .install : (staged ? .skip : .dismiss)
    }

    /// Sparkle's `.skip` also marks a version as skipped, and background
    /// checks (all of ours) then never offer it again. Every version stays
    /// offered: forget any skip before each check.
    public nonisolated static func forgetSkipped(in defaults: UserDefaults) {
        for key in ["SUSkippedVersion", "SUSkippedMajorVersion", "SUSkippedMajorSubreleaseVersion"] {
            defaults.removeObject(forKey: key)
        }
    }

    nonisolated static func describe(_ error: any Error) -> String {
        let error = error as NSError
        let detail = (error.userInfo[NSUnderlyingErrorKey] as? NSError)?.localizedDescription
        return [error.localizedDescription, detail].compactMap { $0 }.joined(separator: " ")
    }
}

extension AppUpdater: SPUUpdaterDelegate {
    public nonisolated func feedURLString(for updater: SPUUpdater) -> String? {
        MainActor.assumeIsolated { feedOverride }
    }

    public nonisolated func updaterShouldRelaunchApplication(_ updater: SPUUpdater) -> Bool {
        MainActor.assumeIsolated { relaunch }
    }

    public nonisolated func updater(
        _ updater: SPUUpdater, mayPerform updateCheck: SPUUpdateCheck
    ) throws {
        let pinned = MainActor.assumeIsolated {
            Self.forgetSkipped(in: hostDefaults)
            // Throwing a staged update away needs a cycle, also while pinned.
            return gate.pinned && !discarding
        }
        if pinned {
            throw NSError(domain: "Aitvaras", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "This Mac is kept at its version.",
            ])
        }
    }

    /// Only whole app bundles install; never an installer package.
    public nonisolated func updater(
        _ updater: SPUUpdater, shouldProceedWithUpdate item: SUAppcastItem, updateCheck: SPUUpdateCheck
    ) throws {
        guard item.installationType == "application" else {
            throw NSError(domain: "Aitvaras", code: 2, userInfo: [
                NSLocalizedDescriptionKey: "The update isn't an app bundle.",
            ])
        }
    }

    public nonisolated func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        let version = item.versionString
        MainActor.assumeIsolated {
            if case .checking = state { state = version == staged ? .ready(version) : .available(version) }
        }
    }

    public nonisolated func updaterDidNotFindUpdate(_ updater: SPUUpdater, error: any Error) {
        MainActor.assumeIsolated {
            if case .checking = state { state = .upToDate }
        }
    }

    public nonisolated func updater(
        _ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?
    ) {
        let message = error.map(Self.describe)
        let notFound = (error as NSError?).map {
            $0.domain == SUSparkleErrorDomain && $0.code == Int(SUError.noUpdateError.rawValue)
        } ?? false
        MainActor.assumeIsolated {
            cycleEnded(installing: updateCheck != .updateInformation, error: message, notFound: notFound)
        }
    }
}

extension AppUpdater {
    private func cycleEnded(installing: Bool, error: String?, notFound: Bool) {
        if discarding {
            if discardStarted {
                // Nothing was staged any more, and nothing is offered.
                discarded(offered: nil)
                if let error, !notFound { fail(error) }
            } else if let updater {
                // The cycle that just ended wasn't the one that throws it away.
                startDiscard(updater)
            }
            return
        }
        // A check: a refused feed (bad signature, garbage) is an error.
        if !installing, state == .checking {
            if let error, !notFound { state = .failed(error) } else if error != nil { state = .upToDate }
        }
        // The approved install waited for this cycle to end: a check, or a
        // scheduled one in the background that didn't install it.
        if startAfterCycle, !repliedInstall, isInstalling, !gate.pinned, let updater {
            startAfterCycle = false
            updater.checkForUpdates()
            return
        }
        startAfterCycle = false
        guard installing, isInstalling else { return }
        let installed = error == nil && repliedInstall
        if !installed {
            if notFound {
                gate.finish()
                state = .upToDate
            } else if let error {
                fail(error)
            } else if isInstalling {
                // Dismissed: a newer offer than the approved one, shown
                // as available by showUpdateFound.
                gate.finish()
            }
        }
        onCycleEnd?(installed, error)
    }
}
