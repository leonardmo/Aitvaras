#if DEBUG
import AppKit
import SwiftUI
import AitvarasCore
import AitvarasAgents
import AitvarasStore

/// No AXUIElement client, event posting, screen capture or system automation.
/// All objects and events belong to the single window created here.
@MainActor enum SelfDriver {
    static var requested: Bool { ProcessInfo.processInfo.environment["AITVARAS_SELF_DRIVE"] != nil }

    /// Called before SwiftUI can present its normal scene. Prohibited activation
    /// plus a nonactivating panel prevents even an accidental key-window request.
    static func prepareLaunch() {
        NSApp.setActivationPolicy(.prohibited)
        // SwiftUI builds its accessibility tree only once an assistive client asks for it.
        // This asks from inside, for this process alone, with no system permission.
        NSApp.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
    }

    /// Normal delegate shutdown runs first, but a test run must always end.
    private static func finish() {
        Task.detached { try? await Task.sleep(for: .seconds(10)); exit(0) }
        NSApp.terminate(nil)
    }

    static func run() async {
        let env = ProcessInfo.processInfo.environment
        guard let output = env["AITVARAS_SELF_DRIVE_OUTPUT"], !output.isEmpty else {
            FileHandle.standardError.write(Data("Self-drive requires AITVARAS_SELF_DRIVE_OUTPUT\n".utf8))
            exit(1)
        }
        let directory = URL(fileURLWithPath: output, isDirectory: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        func save(_ results: [SelfDriveResult]) throws {
            try encoder.encode(results).write(to: directory.appendingPathComponent("results.json"), options: .atomic)
        }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            guard AitvarasPaths.isIsolated, env["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] == "1" else {
                throw SelfDriveFailure("Self-drive requires an isolated state directory and disabled external integrations")
            }
            guard let path = env["AITVARAS_SELF_DRIVE"], !path.isEmpty else {
                throw SelfDriveFailure("Missing scenario path")
            }
            let scenario = try SelfDriveScenario.parse(Data(contentsOf: URL(fileURLWithPath: path)))
            var size = NSSize(width: 1080, height: 720)
            if let rawSize = env["AITVARAS_SELF_DRIVE_SIZE"] {
                let parts = rawSize.split(separator: "x", omittingEmptySubsequences: false)
                // Match the normal scene's content minimum in AitvarasApp.
                guard parts.count == 2, let width = Double(parts[0]), let height = Double(parts[1]),
                      width.isFinite, height.isFinite, width >= 800, height >= 500 else {
                    throw SelfDriveFailure("AITVARAS_SELF_DRIVE_SIZE requires WIDTHxHEIGHT, at least 800x500 points")
                }
                size = NSSize(width: width, height: height)
            }
            var appearance: NSAppearance?
            if let rawAppearance = env["AITVARAS_SELF_DRIVE_APPEARANCE"] {
                guard rawAppearance == "light" || rawAppearance == "dark" else {
                    throw SelfDriveFailure("AITVARAS_SELF_DRIVE_APPEARANCE requires light or dark")
                }
                appearance = NSAppearance(named: rawAppearance == "light" ? .aqua : .darkAqua)
            }
            let window = SelfDriveWindow(contentRect: NSRect(origin: .zero, size: size),
                                         styleMask: [.titled, .nonactivatingPanel], backing: .buffered, defer: false)
            window.contentMinSize = NSSize(width: 800, height: 500)
            window.alphaValue = 0
            window.ignoresMouseEvents = true
            window.hidesOnDeactivate = false
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: MainWindow().environment(AppModel.shared))
            window.orderFront(nil) // Never makeKey, activate or orderFrontRegardless.
            await AppModel.shared.bootstrapIfNeeded()
            if scenario.seed?.contains(.homeAttention) == true {
                guard let stores = AppModel.shared.stores else { throw SelfDriveFailure("No stores to seed") }
                try HomeAttentionFixtures.seed(into: stores)
                AppModel.shared.refreshSidebandData()
                AppModel.shared.refreshMonitoring()
            }
            if scenario.seed?.contains(.settingsProposals) == true {
                _ = try AppModel.shared.executeSettingsTool("propose", arguments: .object([
                    "reason": .string("Use a lower speaking volume."),
                    "changes": .object(["voice.volume": .number(0.6)])
                ]), source: .init(channel: "fixture"))
                do {
                    _ = try AppModel.shared.executeSettingsTool("propose", arguments: .object([
                        "reason": .string("Request a protected permission."),
                        "changes": .object(["access.mail": .bool(true)])
                    ]), source: .init(channel: "fixture"))
                    throw SelfDriveFailure("A protected setting accepted a proposal")
                } catch SettingsToolError.userOnly {}
            }
            // Bootstrap applies the profile preference to existing windows first.
            // Only this driver's window gets the explicit test override.
            if let appearance { window.appearance = appearance }
            window.setContentSize(size)
            if let chat = AppModel.shared.chatModel, let stores = AppModel.shared.stores {
                let modelKeys: [(AgentProvider, String?)] = [
                    (.codex, "AITVARAS_SELF_DRIVE_CODEX_MODEL"), (.claude, "AITVARAS_SELF_DRIVE_CLAUDE_MODEL"),
                    (.local, "AITVARAS_SELF_DRIVE_LOCAL_MODEL"), (.copilot, nil)
                ]
                for (provider, key) in modelKeys where key.flatMap({ env[$0] })?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
                    || env["AITVARAS_SELF_DRIVE_PROVIDER"] == provider.rawValue {
                    let choice = AgentProviderChoice(provider: provider)
                    if try stores.providerProfile(choice) == nil {
                        let root = AitvarasPaths.stateDirectory
                        try stores.createProviderProfile(kind: provider, name: provider.displayName,
                            stateDirectory: root, claudeDefaultDirectory: root, useExistingCLI: true)
                    }
                }
                chat.reloadProfiles()
            }
            if let model = env["AITVARAS_SELF_DRIVE_CODEX_MODEL"]?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
                AppModel.shared.chatModel?.selfDriveCodexModel = model
            }
            if let model = env["AITVARAS_SELF_DRIVE_CLAUDE_MODEL"]?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
                AppModel.shared.chatModel?.selfDriveClaudeModel = model
            }
            if let model = env["AITVARAS_SELF_DRIVE_LOCAL_MODEL"]?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
                AppModel.shared.chatModel?.selfDriveLocalModel = model
            }
            if let folder = env["AITVARAS_SELF_DRIVE_PROJECT"] {
                var isDirectory: ObjCBool = false
                guard folder.hasPrefix("/"), FileManager.default.fileExists(atPath: folder, isDirectory: &isDirectory), isDirectory.boolValue,
                      AppModel.shared.createWorkspaceProject(title: "Self-drive project", instructions: "",
                          folderURLs: [URL(fileURLWithPath: folder, isDirectory: true)]) else {
                    throw SelfDriveFailure("Self-drive project folder is unavailable")
                }
                AppModel.shared.startNewAgentChat(projectID: AppModel.shared.selectedWorkspaceProjectID)
            }
            if let rawProvider = env["AITVARAS_SELF_DRIVE_PROVIDER"] {
                guard let provider = AgentProvider(rawValue: rawProvider),
                      let chat = AppModel.shared.chatModel else {
                    throw SelfDriveFailure("Invalid initial self-drive provider")
                }
                chat.setProvider(provider)
                guard chat.provider == provider else {
                    throw SelfDriveFailure("Could not select initial self-drive provider")
                }
            }
            let projectID = AppModel.shared.chatModel?.newProjectID
            var chats: [UUID] = []
            func resolve(_ identifier: String?) throws -> String? {
                guard var identifier else { return nil }
                if identifier.contains("$project") {
                    guard let projectID else { throw SelfDriveFailure("No self-drive project") }
                    identifier = identifier.replacingOccurrences(of: "$project", with: projectID.uuidString)
                }
                for number in (1...20).reversed() where identifier.contains("$chat\(number)") {
                    guard chats.count >= number else { throw SelfDriveFailure("Chat reference has not been created by the scenario") }
                    identifier = identifier.replacingOccurrences(of: "$chat\(number)", with: chats[number - 1].uuidString)
                }
                return identifier
            }
            let surface = SelfDriveSurface(window: window)
            let results = try await SelfDriveRecorder.run(scenario, perform: { step in
                if let delay = step.delay { try await Task.sleep(for: .seconds(delay)) }
                var resolved = step
                resolved.identifier = try resolve(step.identifier)
                resolved.within = try resolve(step.within)
                resolved.anyOf = try step.anyOf?.map { try resolve($0)! }
                let result = try await surface.perform(resolved, directory: directory)
                if let id = AppModel.shared.selectedWorkspaceChatID, !chats.contains(id) { chats.append(id) }
                return result
            }, checkpoint: save)
            finish()
            // Normal delegate shutdown remains responsible for provider cleanup.
            if results.contains(where: { $0.status == "failed" }) {
                FileHandle.standardError.write(Data("Self-drive completed with failed steps; inspect results.json\n".utf8))
            }
        } catch {
            // Setup errors have no scenario step. Keep them separate from the
            // one-entry-per-step report rather than inventing a scenario entry.
            if !FileManager.default.fileExists(atPath: directory.appendingPathComponent("results.json").path) {
                try? save([])
            }
            try? Data(error.localizedDescription.utf8).write(to: directory.appendingPathComponent("startup-error.txt"))
            FileHandle.standardError.write(Data("Self-drive setup failed; inspect startup-error.txt\n".utf8))
            finish()
        }
    }
}

@MainActor private final class SelfDriveWindow: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

#endif
