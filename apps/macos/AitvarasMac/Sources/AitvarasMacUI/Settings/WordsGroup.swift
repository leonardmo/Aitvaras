import AitvarasCore
import AitvarasTokens
import SwiftUI

/// All devices > Dictation: the words dictation writes the user's way.
struct WordsPage: View {
    let model: SettingsModel

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) {
            PageTitle("Dictation")
            ForEach(model.rows(on: .dictation), id: \.id) { row in
                WordsGroup(row: row, highlighted: model.highlighted == row.id) { model.set($0, $1) }
            }
        }
    }
}

/// A list of words, here and on a project's page
/// (settings-and-empty-states.md, "Pages").
struct WordsGroup: View {
    let row: SettingRow
    var highlighted = false
    let change: (String, String?) -> Void
    @State private var typed = ""
    @State private var problem: String?
    @State private var hovered: String?
    @FocusState private var focused: String?

    private var words: [String] { SettingJSON.strings(row.valueJson) ?? [] }

    var body: some View {
        SettingsGroup(title: row.group) {
            SettingsRow(label: row.name, hint: row.hint, highlighted: highlighted) { EmptyView() }
            ForEach(words, id: \.self) { word in
                SettingsRow(label: word) {
                    Button { remove(word) } label: { Image(systemName: "xmark") }
                        .buttonStyle(.plain)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .focused($focused, equals: word)
                        .opacity(hovered == word || focused == word ? 1 : 0)
                        .help("Remove")
                        .accessibilityLabel("Remove \(word)")
                }
                .contentShape(.rect)
                .onHover { inside in
                    if inside { hovered = word } else if hovered == word { hovered = nil }
                }
            }
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                TextField("Add a word", text: $typed)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(add)
                    .onChange(of: typed) { problem = nil }
                if let problem {
                    Text(problem)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.sm)
        }
    }

    private func add() {
        guard case .words(let most, let maxLength) = row.control, !WordList.trimmed(typed).isEmpty else { return }
        problem = WordList.problem(typed, in: words, most: Int(most), maxLength: Int(maxLength))
        guard problem == nil else { return }
        change(row.id, SettingJSON.array(words + [WordList.trimmed(typed)]))
        typed = ""
    }

    private func remove(_ word: String) {
        change(row.id, SettingJSON.array(words.filter { $0 != word }))
    }
}

/// What may be added to a list of words.
enum WordList {
    static func trimmed(_ typed: String) -> String {
        typed.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    static func problem(_ typed: String, in words: [String], most: Int, maxLength: Int) -> String? {
        let word = trimmed(typed)
        let length = word.unicodeScalars.count
        if words.contains(word) { return "This word is there already." }
        if words.count >= most { return "At most \(most) words." }
        if length < 2 { return "At least 2 characters." }
        if length > maxLength { return "At most \(maxLength) characters." }
        return word.contains { $0.isLetter || $0.isNumber } ? nil : "A word needs a letter or a number."
    }
}
