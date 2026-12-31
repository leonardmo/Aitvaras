import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The Memory page (D20; pages.md, "Memory"): search and three filters in
/// the header, then Recent changes with Undo, Always known, and the other
/// memories, each with where it came from and its tags. A row's menu
/// edits, flags, shows the history or trashes; the trash restores or
/// deletes for good.
struct MemoryPane: View {
    let session: AppSession
    @Bindable var model: MemoryModel

    var body: some View {
        VStack(spacing: 0) {
            header
            ScrollView {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
                    filters
                    if model.rows.hasLoaded, model.sections.isEmpty {
                        empty
                    }
                    ForEach(model.sections) { section in
                        SettingsGroup(title: MemoryModel.title(of: section.id)) {
                            ForEach(section.rows, id: \.key) { row in
                                switch row.item {
                                case .change(let change):
                                    MemoryChangeLine(change: change) { model.undo(change) }
                                case .memory(let memory):
                                    MemoryRowView(memory: memory, model: model) { model.erase(memory) }
                                }
                            }
                        }
                    }
                }
                .frame(maxWidth: AitvarasTokens.Layout.settingsWidth, alignment: .leading)
                .padding(AitvarasTokens.Space.xl)
                .frame(maxWidth: .infinity)
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
        .sheet(item: Binding(
            get: { model.editing.map(MemorySheetRequest.edit) ?? (model.adding ? MemorySheetRequest.add : nil) },
            set: { if $0 == nil { model.editing = nil; model.adding = false } })
        ) { request in
            MemorySheet(request: request, model: model, projects: projectChoices)
        }
        .sheet(item: $model.eraseConfirmation) { card in
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                Text("Delete this memory now?")
                    .font(.headline)
                Text(verbatim: card.text)
                    .lineLimit(6)
                    .fixedSize(horizontal: false, vertical: true)
                Text("It will be erased on all your devices, with its history. This can’t be undone.")
                HStack {
                    Spacer()
                    Button("Cancel") { model.answerErase(card, approve: false) }
                        .keyboardShortcut(.cancelAction)
                    Button("Delete Now", role: .destructive) { model.answerErase(card, approve: true) }
                }
                .disabled(model.submittingErase)
            }
            .padding(AitvarasTokens.Space.xl)
            .frame(width: 380)
            .interactiveDismissDisabled()
        }
    }

    private var header: some View {
        PaneHeader {
            PaneTitle(title: "Memory")
            Spacer()
            TextField("Search memory", text: $model.filter.search)
                .textFieldStyle(.roundedBorder)
                .frame(maxWidth: 260)
                .onExitCommand { model.filter.search = "" }
            Button("Add…") { model.adding = true }
                .buttonStyle(.aitvaras(.secondary))
        }
    }

    private var filters: some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            Picker("Where", selection: $model.filter.scope) {
                Text("Everywhere").tag(MemoryScopeFilter.all)
                Text("General only").tag(MemoryScopeFilter.general)
                ForEach(projectChoices, id: \.id) { project in
                    Text(project.name).tag(MemoryScopeFilter.project(projectId: project.id))
                }
            }
            Picker("State", selection: $model.filter.state) {
                Text("In use").tag(MemoryStateFilter.inUse)
                Text("Archived").tag(MemoryStateFilter.archived)
                Text("Trash").tag(MemoryStateFilter.trash)
            }
            Picker("Kind", selection: $model.filter.kind) {
                Text("All kinds").tag(MemoryKindFilter.all)
                Text("Always known").tag(MemoryKindFilter.alwaysKnown)
                Text("Local models only").tag(MemoryKindFilter.localModelsOnly)
            }
        }
        .labelsHidden()
        .pickerStyle(.menu)
        .fixedSize()
    }

    private var empty: some View {
        let (title, text) = emptyText
        return EmptyState(title: title, text: text, look: .gray)
    }

    private var emptyText: (String, String) {
        if !model.filter.search.trimmingCharacters(in: .whitespaces).isEmpty { return ("No matches", "") }
        return switch model.filter.state {
        case .inUse: ("Nothing remembered yet", "Facts appear here as you chat. You can edit or forget each one.")
        case .archived: ("Nothing archived", "When there are too many, the least used are archived.")
        case .trash: ("Trash is empty", "")
        }
    }

    /// Projects a memory can belong to; General's memories are general.
    private var projectChoices: [ProjectRow] {
        session.projects.rows.filter { $0.id != session.generalProjectId }
    }
}

/// One memory: the fact, where it came from, its tags, and its menu.
struct MemoryRowView: View {
    let memory: MemoryRow
    let model: MemoryModel
    let erase: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: 2) {
                Text(memory.title)
                    .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.medium))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                Text(memory.text)
                    .font(.system(size: AitvarasTokens.Text.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                    .fixedSize(horizontal: false, vertical: true)
                Text(hint)
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .textSelection(.enabled)
            Spacer(minLength: AitvarasTokens.Space.md)
            tags
            trailing
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(minHeight: 44)
        .contentShape(.rect)
        .onTapGesture(count: 2) { if !trashed { model.editing = memory } }
        .contextMenu { menu }
    }

    private var trashed: Bool {
        if case .trashed = memory.state { true } else { false }
    }

    private var hint: String {
        if case .trashed(let erase) = memory.state { return MemoryWords.erasing(at: erase) }
        return MemoryWords.source(memory.source) + ", " + MemoryWords.age(memory.changedMs).lowercased()
    }

    private var tags: some View {
        HStack(spacing: AitvarasTokens.Space.xs) {
            MemoryTag(symbol: memory.projectId == nil ? nil : "folder", text: MemoryWords.scope(memory))
            if memory.sensitive { MemoryTag(symbol: "lock", text: "Local models only") }
        }
    }

    @ViewBuilder private var trailing: some View {
        if trashed {
            HStack(spacing: AitvarasTokens.Space.xs) {
                Button("Restore") { model.restore(memory) }
                    .buttonStyle(.aitvaras(.secondary, size: .sm))
                Button("Delete Now…", action: erase)
                    .buttonStyle(.aitvaras(.destructive, size: .sm))
            }
        } else {
            Menu { menu } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
            }
            .menuStyle(.button)
            .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
            .menuIndicator(.hidden)
            .fixedSize()
            .help("More")
            .accessibilityLabel("More")
        }
    }

    @ViewBuilder private var menu: some View {
        if trashed {
            Button("Restore") { model.restore(memory) }
            Button("Delete Now…", role: .destructive, action: erase)
        } else {
            Button("Edit…") { model.editing = memory }
            Toggle("Always Known", isOn: Binding(
                get: { memory.alwaysKnown }, set: { model.setAlwaysKnown(memory, $0) }))
            Toggle("Local Models Only", isOn: Binding(
                get: { memory.sensitive }, set: { model.setLocalModelsOnly(memory, $0) }))
            Button("Show History…") { model.editing = memory }
            if memory.state == .archived {
                Button("Restore") { model.restore(memory) }
            }
            Divider()
            Button("Move to Trash", role: .destructive) { model.trash(memory) }
        }
    }
}

/// A change in Recent changes or a memory's history: what happened, who
/// did it and when, and Undo while it is the memory's latest change.
struct MemoryChangeLine: View {
    let change: MemoryChangeRow
    var undo: (() -> Void)?

    var body: some View {
        SettingsRow(label: label, hint: MemoryWords.by(change.by) + ", " + MemoryWords.age(change.atMs).lowercased()) {
            if change.canUndo, let undo {
                Button("Undo", action: undo)
                    .buttonStyle(.aitvaras(.plain, size: .sm))
            }
        }
    }

    private var label: String {
        if let before = change.textBefore, change.fields.contains(.text) {
            return MemoryWords.change(change) + " (was “\(before)”)"
        }
        return MemoryWords.change(change)
    }
}

/// A small tag: the project, "Everywhere", "Local models only".
struct MemoryTag: View {
    var symbol: String?
    let text: String

    var body: some View {
        HStack(spacing: 3) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 10)).accessibilityHidden(true)
            }
            Text(text)
        }
        .font(.system(size: AitvarasTokens.Text.caption))
        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        .lineLimit(1)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(AitvarasTokens.Color.Fill.hover, in: .capsule)
        .fixedSize()
    }
}

/// What the sheet does: add a memory, or edit one with its history.
enum MemorySheetRequest: Identifiable, Equatable {
    case add
    case edit(MemoryRow)

    var id: String {
        switch self {
        case .add: "add"
        case .edit(let memory): memory.id
        }
    }
}

/// Adding or editing a memory (pages.md: "Editing is a sheet with the
/// history"). Only what the user changed is sent, so a change an agent
/// made meanwhile to another field stays.
struct MemorySheet: View {
    let request: MemorySheetRequest
    let model: MemoryModel
    let projects: [ProjectRow]
    @Environment(\.dismiss) private var dismiss

    @State private var title = ""
    @State private var text = ""
    @State private var projectId: String?
    @State private var alwaysKnown = false
    @State private var localOnly = false
    @State private var history: [MemoryChangeRow] = []
    @State private var saving = false
    @State private var saveError: String?

    /// The limits the core enforces.
    static let maxTitle = 80
    static let maxText = 600

    private var original: MemoryRow? {
        if case .edit(let memory) = request { memory } else { nil }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
            PageTitle(original == nil ? "Add memory" : "Edit memory")
            Form {
                TextField("Title", text: $title)
                TextField("Text", text: $text, axis: .vertical)
                    .lineLimit(3...8)
                Picker("Used in", selection: $projectId) {
                    Text("Everywhere").tag(String?.none)
                    ForEach(projects, id: \.id) { project in
                        Text(project.name).tag(String?.some(project.id))
                    }
                }
                Toggle("Always known", isOn: $alwaysKnown)
                    .toggleStyle(.aitvaras)
                Toggle("Local models only", isOn: $localOnly)
                    .toggleStyle(.aitvaras)
            }
            .formStyle(.columns)
            if text.count > Self.maxText || title.count > Self.maxTitle {
                Text("At most \(Self.maxTitle) characters for the title and \(Self.maxText) for the text.")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Accent.destructive)
            }
            if original != nil, !history.isEmpty {
                ScrollView {
                    SettingsGroup(title: "History") {
                        ForEach(history, id: \.id) { change in
                            MemoryChangeLine(change: change)
                        }
                    }
                }
                .frame(maxHeight: 220)
            }
            HStack {
                if let original {
                    Button("Move to Trash") {
                        model.trash(original)
                        dismiss()
                    }
                    .buttonStyle(.aitvaras(.destructive))
                }
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button(original == nil ? "Add" : "Save") { submit() }
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(!valid)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: 460)
        .disabled(saving)
        .interactiveDismissDisabled(saving)
        .safeAreaInset(edge: .bottom) {
            if let saveError {
                Text(saveError)
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding([.horizontal, .bottom], AitvarasTokens.Space.xl)
            }
        }
        .task {
            guard let original else { return }
            title = original.title
            text = original.text
            projectId = original.projectId
            alwaysKnown = original.alwaysKnown
            localOnly = original.sensitive
            let loaded = await model.history(of: original)
            guard !Task.isCancelled, model.editing?.id == original.id else { return }
            history = loaded
        }
    }

    private var trimmedTitle: String { title.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var trimmedText: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var valid: Bool {
        !trimmedTitle.isEmpty && !trimmedText.isEmpty
            && trimmedTitle.count <= Self.maxTitle && trimmedText.count <= Self.maxText
    }

    private func scope(_ id: String?) -> MemoryScopeInput {
        id.map { MemoryScopeInput.project(projectId: $0) } ?? .general
    }

    private func submit() {
        saving = true
        saveError = nil
        Task {
            defer { saving = false }
            do {
                try await save()
                dismiss()
            } catch {
                saveError = AppSession.describe(error)
            }
        }
    }

    private func save() async throws {
        guard let original else {
            try await model.add(NewMemoryInput(
                title: trimmedTitle, text: trimmedText, scope: scope(projectId),
                alwaysKnown: alwaysKnown, sensitive: localOnly))
            return
        }
        let edit = Self.edit(
            from: original, title: trimmedTitle, text: trimmedText, projectId: projectId,
            alwaysKnown: alwaysKnown, localOnly: localOnly)
        try await model.save(original, edit)
    }

    /// Only the fields that differ from what the sheet opened with.
    static func edit(
        from original: MemoryRow, title: String, text: String, projectId: String?,
        alwaysKnown: Bool, localOnly: Bool
    ) -> MemoryEditInput {
        MemoryEditInput(
            title: title == original.title ? nil : title,
            text: text == original.text ? nil : text,
            scope: projectId == original.projectId
                ? nil : (projectId.map { MemoryScopeInput.project(projectId: $0) } ?? .general),
            alwaysKnown: alwaysKnown == original.alwaysKnown ? nil : alwaysKnown,
            sensitive: localOnly == original.sensitive ? nil : localOnly)
    }
}
