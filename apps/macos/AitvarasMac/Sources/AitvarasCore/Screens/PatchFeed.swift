import Foundation

/// Receives a screen's batches on a core thread and hands them to the main
/// thread in order. One class for every screen: a new screen adds a
/// one-line conformance below.
///
/// `DispatchQueue.main.async` rather than a `Task`: it keeps delivery order
/// and runs within the current run-loop pass, so a batch reaches the screen
/// in the next frame.
public final class PatchFeed<Patch: Sendable>: @unchecked Sendable {
    // Only called on the main thread.
    private let deliver: @MainActor ([Patch]) -> Void

    public init(_ deliver: @escaping @MainActor ([Patch]) -> Void) {
        self.deliver = deliver
    }

    func forward(_ patches: [Patch]) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                self.deliver(patches)
            }
        }
    }
}

extension PatchFeed: ProjectsListener where Patch == ProjectsPatch {
    public func onPatches(patches: [ProjectsPatch]) { forward(patches) }
}

extension PatchFeed: ApprovalsListener where Patch == ApprovalsPatch {
    public func onPatches(patches: [ApprovalsPatch]) { forward(patches) }
}

extension PatchFeed: ActivityListener where Patch == ActivityPatch {
    public func onPatches(patches: [ActivityPatch]) { forward(patches) }
}

extension PatchFeed: ChatsListener where Patch == ChatsPatch {
    public func onPatches(patches: [ChatsPatch]) { forward(patches) }
}

extension PatchFeed: TranscriptListener where Patch == TranscriptPatch {
    public func onPatches(patches: [TranscriptPatch]) { forward(patches) }
}

extension PatchFeed: DevicesListener where Patch == DevicesPatch {
    public func onPatches(patches: [DevicesPatch]) { forward(patches) }
}

extension PatchFeed: GroupListener where Patch == GroupPatch {
    public func onPatches(patches: [GroupPatch]) { forward(patches) }
}

extension PatchFeed: DeviceListener where Patch == DevicePatch {
    public func onPatches(patches: [DevicePatch]) { forward(patches) }
}

extension PatchFeed: UsageListener where Patch == UsagePatch {
    public func onPatches(patches: [UsagePatch]) { forward(patches) }
}

extension PatchFeed: MirrorsListener where Patch == MirrorsPatch {
    public func onPatches(patches: [MirrorsPatch]) { forward(patches) }
}

extension PatchFeed: SettingsListener where Patch == SettingsPatch {
    public func onPatches(patches: [SettingsPatch]) { forward(patches) }
}

extension PatchFeed: PermissionsListener where Patch == PermissionsPatch {
    public func onPatches(patches: [PermissionsPatch]) { forward(patches) }
}

extension PatchFeed: McpServersListener where Patch == McpServersPatch {
    public func onPatches(patches: [McpServersPatch]) { forward(patches) }
}

extension PatchFeed: MemoryListener where Patch == MemoryPatch {
    public func onPatches(patches: [MemoryPatch]) { forward(patches) }
}

extension PatchFeed: SubchatsListener where Patch == SubchatsPatch {
    public func onPatches(patches: [SubchatsPatch]) { forward(patches) }
}

extension PatchFeed: TerminalListener where Patch == TerminalPatch {
    public func onPatches(patches: [TerminalPatch]) { forward(patches) }
}

/// The whole list each time: there are at most a few dozen.
extension PatchFeed: CommandsListener where Patch == CommandRow {
    public func onCommands(commands: [CommandRow]) { forward(commands) }
}

extension PatchFeed: FilesListener where Patch == FilesPatch {
    public func onPatches(patches: [FilesPatch]) { forward(patches) }
}
