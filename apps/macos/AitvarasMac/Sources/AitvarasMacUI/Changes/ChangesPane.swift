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
            if model.hasConflicts, model.step == .idle {
                GitBar(text: "Some files have conflicts. Fix them or ask the agent, then commit.") {
                    Button("Refresh") { Task { await model.refresh() } }
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                }
            }
            if let disagreement = model.changes?.disagreement {
                GitBar(text: disagreement) {
                    Button("Use Git's State") { Task { await model.acceptGitState() } }
                        .buttonStyle(.aitvaras(.secondary))
                }
            }
            if let reason = model.unavailable {
                EmptyState(title: "Can't show the changes", text: reason, look: .gray, action: ("Try Again", { Task { await model.refresh() } }))
            } else if model.changes == nil {
                Spacer()
                ProgressView().controlSize(.small)
                Spacer()
            } else if model.files.isEmpty {
                ChangesEmpty(model: model)
            } else {
                HStack(spacing: 0) {
                    fileList
                    DiffView(path: model.selected, rows: model.diff)
                        .background(AitvarasTokens.Color.Surface.card)
                        .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
                        .padding([.top, .trailing], AitvarasTokens.Space.md)
                }
            }
            if model.hasBar {
                ChangesBar(model: model, session: session)
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
    }

    /// "3 files in fix-login"
    private var fileCount: String {
        let count = model.files.count + model.moreFiles
        let files = count == 1 ? "1 file" : "\(count) files"
        guard let branch = model.changes?.branch else { return files }
        return "\(files) in \(branch)"
    }

    private var fileList: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(fileCount)
                    .font(.system(size: AitvarasTokens.Text.caption))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .padding(.horizontal, AitvarasTokens.Space.sm)
                    .padding(.bottom, AitvarasTokens.Space.xs)
                ForEach(model.files, id: \.path) { file in
                    FileRow(file: file, selected: file.path == model.selected) {
                        Task { await model.select(file.path) }
                    }
                }
                if model.moreFiles > 0 {
                    Text("And \(model.moreFiles) more")
                        .font(.system(size: AitvarasTokens.Text.caption))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .padding(AitvarasTokens.Space.sm)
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
        if model.hasUnpushed {
            EmptyState(title: "Everything is committed", text: detail, look: .gray)
        } else {
            EmptyState(title: "No changes", text: "Files the chat changes show up here.", look: .gray)
        }
    }

    private var detail: String {
        guard let changes = model.changes, let branch = changes.branch else { return "" }
        if changes.upstream == nil { return "\(branch) isn't pushed yet." }
        let commits = changes.ahead == 1 ? "1 commit" : "\(changes.ahead) commits"
        return "\(branch) is \(commits) ahead of origin."
    }
}

/// The bottom bar: commit, or what replaces it for this step.
private struct ChangesBar: View {
    @Bindable var model: ChangesModel
    let session: AppSession
    /// The cards that were already waiting when an action started; its own
    /// is the next one of this chat.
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
            if let card = session.allApprovals.first(where: { $0.card.chat == model.chat && !before.contains($0.id) }) {
                ApprovalCardBox(card: card, session: session)
                    .id(card.id)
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
        if !model.files.isEmpty {
            HStack(spacing: AitvarasTokens.Space.sm) {
                TextField("Commit message", text: $model.message)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { if !model.hasConflicts { Task { await model.commit() } } }
                Button("Discard…") { model.step = .confirmingDiscard }
                    .buttonStyle(.aitvaras(.destructive))
                    // A merge in progress isn't ended by restoring files.
                    .disabled(model.hasConflicts)
                Button("Commit") { Task { await model.commit() } }
                    .buttonStyle(.aitvaras(.primary))
                    .disabled(model.hasConflicts || model.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .help(model.hasConflicts ? "Fix the conflicts first" : "")
            }
        } else if model.hasUnpushed || model.offersPullRequest {
            HStack(spacing: AitvarasTokens.Space.sm) {
                if model.hasUnpushed {
                    if let refusal = model.changes?.pushRefusal {
                        sentence(refusal)
                    } else if let ahead = model.changes?.ahead, ahead > 0 {
                        sentence(ahead == 1 ? "1 commit to push" : "\(ahead) commits to push")
                    }
                }
                Spacer()
                if model.hasUnpushed {
                    // Off, not gone, so it's clear why (DS38).
                    Button("Push…") { waitForCard { await model.push() } }
                        .buttonStyle(.aitvaras(model.changes?.forge == nil ? .primary : .secondary))
                        .disabled(model.changes?.pushRefusal != nil)
                }
                if model.offersPullRequest {
                    Button("Create Pull Request…") { Task { await model.preparePullRequest() } }
                        .buttonStyle(.aitvaras(.primary))
                }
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
                    Toggle("Draft", isOn: $draft.draft).toggleStyle(.aitvaras).labelsHidden()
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
