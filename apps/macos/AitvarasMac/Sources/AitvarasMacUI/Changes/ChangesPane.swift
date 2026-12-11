import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// A chat's files: the changed ones on the left, the picked one's diff on
/// the right, commit and the rest at the bottom. It takes the chat's whole
/// area, so a diff has room.
struct ChangesPane: View {
    @Bindable var model: ChangesModel
    /// For the cards that push, discard and pull requests wait for.
    let session: AppSession

    var body: some View {
        VStack(spacing: 0) {
            if let disagreement = model.changes?.disagreement {
                GitBar(text: disagreement) {
                    Button("Use Git's State") { Task { await model.acceptGitState() } }
                        .buttonStyle(.aitvaras(.secondary))
                }
            }
            if model.changes == nil {
                Spacer()
                ProgressView().controlSize(.small)
                Spacer()
            } else if model.files.isEmpty {
                ChangesEmpty(model: model)
            } else {
                HStack(spacing: 0) {
                    fileList
                    AitvarasTokens.Color.Line.separator.frame(width: 1)
                    DiffView(path: model.selected, rows: model.diff)
                }
            }
            AitvarasTokens.Color.Line.separator.frame(height: 1)
            ChangesBar(model: model, session: session)
        }
        .background(AitvarasTokens.Color.Surface.content)
    }

    private var fileList: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(model.files.count == 1 ? "1 changed file" : "\(model.files.count) changed files")
                    .font(.system(size: AitvarasTokens.Text.caption))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .padding(.horizontal, AitvarasTokens.Space.sm)
                    .padding(.bottom, AitvarasTokens.Space.xs)
                ForEach(model.files, id: \.path) { file in
                    FileRow(file: file, selected: file.path == model.selected) {
                        Task { await model.select(file.path) }
                    }
                }
            }
            .padding(.vertical, AitvarasTokens.Space.md)
            .padding(.horizontal, AitvarasTokens.Space.sm)
        }
        .frame(width: 220)
    }
}

/// A file's one-letter change, name and folder.
struct FileRow: View {
    let file: ChangedFileRow
    let selected: Bool
    let pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(spacing: AitvarasTokens.Space.s) {
                Text(ChangeLetter.letter(file.change))
                    .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold, design: .monospaced))
                    .foregroundStyle(
                        file.change == .conflicted ? AitvarasTokens.Color.Accent.destructive : AitvarasTokens.Color.Text.secondary)
                    .frame(width: 14)
                Text(name)
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !folder.isEmpty {
                    Text(folder)
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                        .lineLimit(1)
                        .truncationMode(.head)
                }
                Spacer(minLength: 0)
            }
            .font(.system(size: AitvarasTokens.Text.footnote))
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .frame(height: AitvarasTokens.Layout.rowHeight)
            .background(
                selected ? AitvarasTokens.Color.Surface.selection : .clear,
                in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .help(file.from.map { "\(file.path), renamed from \($0)" } ?? file.path)
        .accessibilityLabel("\(ChangeLetter.name(file.change)): \(file.path)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var name: String { (file.path as NSString).lastPathComponent }
    private var folder: String { (file.path as NSString).deletingLastPathComponent }
}

enum ChangeLetter {
    static func letter(_ change: FileChangeKind) -> String {
        switch change {
        case .modified: "M"
        case .added: "A"
        case .untracked: "N"
        case .deleted: "D"
        case .renamed: "R"
        case .typeChanged: "T"
        case .conflicted: "!"
        }
    }

    static func name(_ change: FileChangeKind) -> String {
        switch change {
        case .modified: "Modified"
        case .added: "Added"
        case .untracked: "New"
        case .deleted: "Deleted"
        case .renamed: "Renamed"
        case .typeChanged: "Type changed"
        case .conflicted: "Conflict"
        }
    }
}

/// The picked file's diff: line numbers, sign, text.
struct DiffView: View {
    let path: String?
    let rows: [DiffRow]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let path {
                Text(path)
                    .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.semibold))
                    .lineLimit(1)
                    .truncationMode(.head)
                    .padding(.horizontal, AitvarasTokens.Space.md)
                    .padding(.top, AitvarasTokens.Space.md)
                    .padding(.bottom, AitvarasTokens.Space.s)
            }
            if rows.isEmpty {
                Text(path == nil ? "Pick a file to see its changes." : "No text changes to show.")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .padding(AitvarasTokens.Space.md)
                Spacer()
            } else {
                GeometryReader { viewport in
                    ScrollView([.vertical, .horizontal]) {
                        // Tints span the pane, or the longest line.
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                                DiffLine(row: row).frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .frame(minWidth: viewport.size.width, alignment: .leading)
                        .padding(.bottom, AitvarasTokens.Space.md)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .textSelection(.enabled)
    }
}

private struct DiffLine: View {
    let row: DiffRow

    var body: some View {
        HStack(spacing: 0) {
            Text(row.kind == .removed ? row.old.map(String.init) ?? "" : row.new.map(String.init) ?? "")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .frame(width: 38, alignment: .trailing)
                .padding(.trailing, AitvarasTokens.Space.s)
            Text(row.sign)
                .foregroundStyle(signColor)
                .frame(width: 16, alignment: .leading)
            Text(row.text.isEmpty ? " " : row.text)
                .foregroundStyle(
                    row.kind == .hunk ? AitvarasTokens.Color.Text.tertiary : AitvarasTokens.Color.Text.primary)
                .fixedSize()
                .padding(.trailing, AitvarasTokens.Space.md)
            Spacer(minLength: 0)
        }
        .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
        .monospacedDigit()
        .frame(minHeight: 20)
        .background(background)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibility)
    }

    private var background: Color {
        switch row.kind {
        case .added: AitvarasTokens.Color.State.finishedTint
        case .removed: AitvarasTokens.Color.Risk.fill
        case .context, .hunk: .clear
        }
    }

    private var signColor: Color {
        switch row.kind {
        case .added: AitvarasTokens.Color.State.finished
        case .removed: AitvarasTokens.Color.Risk.text
        case .context, .hunk: .clear
        }
    }

    private var accessibility: String {
        switch row.kind {
        case .added: "Added: \(row.text)"
        case .removed: "Removed: \(row.text)"
        case .context, .hunk: row.text
        }
    }
}

/// No changed files: what's left to push, or that everything is done.
private struct ChangesEmpty: View {
    let model: ChangesModel

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.s) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: AitvarasTokens.Text.title2))
                .foregroundStyle(AitvarasTokens.Color.State.finished)
            Text("No changes")
                .font(.system(size: AitvarasTokens.Text.title3, weight: AitvarasTokens.FontWeight.semibold))
            Text(detail)
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var detail: String {
        guard let changes = model.changes, let branch = changes.branch else { return "Everything is committed." }
        if changes.upstream == nil { return "Everything is committed on \(branch). It isn't pushed yet." }
        if changes.ahead > 0 {
            return "\(changes.ahead == 1 ? "1 commit" : "\(changes.ahead) commits") on \(branch) to push."
        }
        return "Everything on \(branch) is committed and pushed."
    }
}

/// The bottom bar: commit, or what replaces it for this step.
private struct ChangesBar: View {
    @Bindable var model: ChangesModel
    let session: AppSession
    /// The cards that were already waiting when an action started; its own
    /// card is the next one on this Mac.
    @State private var before: Set<String> = []
    /// Its card was answered; the action runs.
    @State private var answered = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
            if let notice = model.notice {
                HStack(spacing: AitvarasTokens.Space.s) {
                    Text(notice)
                        .foregroundStyle(model.failed ? AitvarasTokens.Color.Accent.destructive : AitvarasTokens.Color.Text.secondary)
                        .textSelection(.enabled)
                    if let opened = model.opened {
                        Link("Open in Browser", destination: opened)
                    }
                }
                .font(.system(size: AitvarasTokens.Text.footnote))
            }
            content
        }
        .padding(.horizontal, AitvarasTokens.Space.md)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var content: some View {
        switch model.step {
        case .confirmingDiscard:
            HStack(spacing: AitvarasTokens.Space.sm) {
                sentence(
                    "Discard \(model.files.count == 1 ? "1 file" : "\(model.files.count) files")? Their changes are lost. This can't be undone.")
                Spacer()
                Button("Cancel") { model.step = .idle }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Discard") { waitForCard { await model.discard() } }
                    .buttonStyle(.aitvaras(.destructiveConfirm))
            }
        case .pullRequest(let draft):
            PullRequestForm(draft: draft, cancel: { model.step = .idle }) { draft in
                waitForCard { await model.openPullRequest(draft) }
            }
        case .waitingForCard(let text):
            // The card waits here, where it was asked for, and in Activity.
            if let card = session.allApprovals.first(where: { $0.place == .mac && !before.contains($0.id) }) {
                ApprovalCardBox(card: card, session: session)
                    .onDisappear { answered = true }
            } else {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    ProgressView().controlSize(.small)
                    sentence(answered ? "Working…" : text)
                    Spacer()
                }
            }
        case .working:
            HStack(spacing: AitvarasTokens.Space.sm) {
                ProgressView().controlSize(.small)
                sentence("Working…")
                Spacer()
            }
        case .idle:
            idle
        }
    }

    @ViewBuilder private var idle: some View {
        if model.hasConflicts {
            HStack(spacing: AitvarasTokens.Space.sm) {
                sentence("Git has conflicts in this folder. Resolve them in your editor or Terminal, then refresh.")
                Spacer()
                Button("Refresh") { Task { await model.refresh() } }.buttonStyle(.aitvaras(.secondary))
            }
        } else if !model.files.isEmpty {
            HStack(spacing: AitvarasTokens.Space.sm) {
                TextField("Commit message", text: $model.message)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { Task { await model.commit() } }
                Button("Discard…") { model.step = .confirmingDiscard }
                    .buttonStyle(.aitvaras(.destructive))
                Button("Commit") { Task { await model.commit() } }
                    .buttonStyle(.aitvaras(.primary))
                    .disabled(model.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        } else if model.hasUnpushed || model.offersPullRequest {
            HStack(spacing: AitvarasTokens.Space.sm) {
                if model.hasUnpushed, let refusal = model.changes?.pushRefusal {
                    sentence(refusal)
                }
                Spacer()
                if model.hasUnpushed, model.changes?.pushRefusal == nil {
                    Button("Push") { waitForCard { await model.push() } }
                        .buttonStyle(.aitvaras(model.changes?.forge == nil ? .primary : .secondary))
                }
                if model.offersPullRequest {
                    Button("Create Pull Request…") { Task { await model.preparePullRequest() } }
                        .buttonStyle(.aitvaras(.primary))
                }
            }
        } else {
            HStack {
                sentence("Nothing to commit or push.")
                Spacer()
                Button("Refresh") { Task { await model.refresh() } }.buttonStyle(.aitvaras(.secondary))
            }
        }
    }

    private func waitForCard(_ action: @escaping () async -> Void) {
        before = Set(session.allApprovals.map(\.id))
        answered = false
        Task { await action() }
    }

    private func sentence(_ text: String) -> some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The pull request, checked before its card: title, description, target
/// branch, draft. In the bar, not a sheet.
struct PullRequestForm: View {
    @State var draft: PullRequestDraft
    let cancel: () -> Void
    let create: (PullRequestDraft) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text("Create a pull request")
                .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.semibold))
            Grid(alignment: .leading, horizontalSpacing: AitvarasTokens.Space.sm, verticalSpacing: AitvarasTokens.Space.s) {
                GridRow {
                    label("Title")
                    TextField("Title", text: $draft.title).textFieldStyle(.roundedBorder)
                }
                GridRow(alignment: .top) {
                    label("Description")
                    TextEditor(text: $draft.description)
                        .font(.system(size: AitvarasTokens.Text.body))
                        .frame(height: 84)
                        .scrollContentBackground(.hidden)
                        .padding(4)
                        .background(
                            AitvarasTokens.Color.Surface.cardWell,
                            in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
                }
                GridRow {
                    label("Into")
                    TextField("Branch", text: $draft.base).textFieldStyle(.roundedBorder).frame(maxWidth: 220)
                }
                GridRow {
                    label("Draft")
                    Toggle("", isOn: $draft.draft).toggleStyle(.switch).labelsHidden()
                }
            }
            HStack {
                Text("From \(draft.head)")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Spacer()
                Button("Cancel", action: cancel)
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Create…") { create(draft) }
                    .buttonStyle(.aitvaras(.primary))
                    .disabled(draft.title.trimmingCharacters(in: .whitespaces).isEmpty || draft.base.isEmpty)
            }
        }
    }

    private func label(_ text: String) -> some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .gridColumnAlignment(.trailing)
    }
}

/// A bar under the header when git and the chat disagree.
struct GitBar<Action: View>: View {
    let text: String
    @ViewBuilder let action: Action

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "arrow.triangle.branch")
                .foregroundStyle(AitvarasTokens.Color.State.needsYou)
            Text(text)
                .font(.system(size: AitvarasTokens.Text.body))
                .fixedSize(horizontal: false, vertical: true)
            Spacer()
            action
        }
        .padding(.horizontal, AitvarasTokens.Space.md)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .background(
            AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous)
                .strokeBorder(AitvarasTokens.Color.Line.separator)
        }
        .padding(.horizontal, AitvarasTokens.Space.md)
        .padding(.top, AitvarasTokens.Space.sm)
    }
}
