import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// What the user put into a card, kept while its row is redrawn.
@MainActor
@Observable
final class CardInputs {
    /// Chosen options by question, in the order of the question's options.
    var picks: [String: Set<String>] = [:]
    /// Typed answers by question.
    var typed: [String: String] = [:]
    /// What a server's tools may do, where the user changed it, by the server
    /// and the tools it showed.
    var marks: [String: [String: ToolMarkKind]] = [:]
    /// What a card for servers lets the chat do.
    var servers = ServerAnswers()
    /// The user answered; the core hasn't said so yet.
    private(set) var sent = false
    /// A long command and its reason show whole.
    var showsAll = false
    /// What the command does, once asked.
    let explaining: Explaining

    init(explaining: Explaining.State = .none) { self.explaining = Explaining(explaining) }

    /// Starts over, except for what explains the command.
    init(keeping explaining: Explaining) { self.explaining = explaining }

    /// One answer per card. It can be given again when nothing came of it
    /// (the other device was unreachable).
    func send(if takesAnswer: () -> Bool = { true }, _ action: () -> Void) {
        guard !sent, takesAnswer() else { return }
        sent = true
        action()
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(8))
            self?.sent = false
        }
    }

    func values(for question: QuestionView) -> [String] {
        let picked = question.options.map(\.label).filter { picks[question.id]?.contains($0) == true }
        let own = (typed[question.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return own.isEmpty ? picked : picked + [own]
    }

    func pick(_ option: String, in question: QuestionView) {
        var chosen = picks[question.id] ?? []
        if question.multiple {
            if chosen.remove(option) == nil { chosen.insert(option) }
        } else {
            chosen = [option]
            // One answer: an option replaces what was typed.
            typed[question.id] = nil
        }
        picks[question.id] = chosen
    }

    func type(_ text: String, in question: QuestionView) {
        typed[question.id] = text
        if !question.multiple, !text.isEmpty { picks[question.id] = nil }
    }

    func isComplete(_ questions: [QuestionView]) -> Bool {
        questions.allSatisfy { question in
            // Nothing to choose or type: only to acknowledge.
            (question.options.isEmpty && !question.freeText) || !values(for: question).isEmpty
        }
    }
}

/// One card of the transcript, as data: what it shows and what its buttons do.
@MainActor
struct CardContent {
    enum Body {
        case request(RequestContent)
        case plan(Markdown, picture: (RemotePicture) -> PictureOffer? = { _ in nil })
        case questions([QuestionView])
        /// A code to compare with another device's, and what to do with it.
        case code(String, note: String)
        /// What there is to know, in secondary text.
        case note(String)
    }

    enum Tone { case needsYou, risk, quiet }

    var symbol: String
    var title: String
    var subtitle: String?
    var tone: Tone
    var body: Body
    /// Leading to trailing; `.plain` ones sit alone on the left.
    var buttons: [RowButton] = []
    /// Its place among the cards that wait: "1 of 3".
    var count: (@MainActor () -> String?)?
    /// Explains its command; nil where nothing does.
    var explain: CardExplanation?
    /// Set by a row, which has to change its height too; without `toggleAll`
    /// the card keeps it itself.
    var showsAll = false
    var toggleAll: (@MainActor () -> Void)?
}

/// A card that asks for something (transcript-and-cards.md, "Cards"): a tile
/// and a headline, the thing itself, then the answer.
struct AskCard: View {
    let content: CardContent
    let inputs: CardInputs
    @Environment(\.cardSource) private var source
    @Environment(\.cardTakesAnswer) private var takesAnswer

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            if hasBody {
                details
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, AitvarasTokens.Space.lg)
                    .padding(.bottom, 14)
            }
            if !content.buttons.isEmpty {
                CardLine()
                foot
            }
        }
        .background { CardSurface(tone: content.tone) }
        .animation(.easeOut(duration: AitvarasTokens.Duration.standard), value: inputs.explaining.state)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(CardSource.label(waits: waits, from: source, content.title))
        // What explains it can come after the card, such as with a paired
        // device's chats, or when the user turns explanations on. And the
        // view can go on with another card's inputs.
        .onChange(of: content.explain.map { _ in ObjectIdentifier(inputs.explaining) }, initial: true) { explain() }
    }

    /// The card is there already: it never waits for this. A failed one is
    /// tried again on Explain only, not each time the card comes into view.
    private func explain() {
        guard inputs.explaining.state == .none, let explain = content.explain else { return }
        inputs.explaining.start(explain.ask, changed: explain.resized)
    }

    private var waits: Bool { content.tone != .quiet }

    private var head: some View {
        CardHead(
            symbol: content.symbol, title: content.title, subtitle: content.subtitle, words: words, tone: content.tone,
            count: content.count?())
    }

    private var showsAll: Bool { content.toggleAll == nil ? inputs.showsAll : content.showsAll }

    private var words: HeadWords? {
        guard case .request(let request) = content.body else { return nil }
        return request.head(content.explain == nil ? nil : inputs.explaining.state, all: showsAll)
    }

    private var hasBody: Bool {
        switch content.body {
        case .request(let request): request.command != nil || request.detail != nil || !request.texts.isEmpty || request.risky || request.more != nil
        case .plan, .questions, .code, .note: true
        }
    }

    @ViewBuilder private var details: some View {
        switch content.body {
        case .request(let request):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                RequestBody(content: request, showsAll: showsAll, explainAgain: explainAgain) {
                    if let toggle = content.toggleAll { toggle() } else { inputs.showsAll.toggle() }
                }
                if let server = request.server, !server.asks.isEmpty { ServerChoices(server: server, inputs: inputs) }
            }
        case .plan(let plan, let picture): MarkdownBlocks(markdown: plan, picture: picture)
        case .note(let note):
            Text(verbatim: note)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
        case .code(let code, let note):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                Text(verbatim: note)
                    .font(.system(size: AitvarasTokens.Text.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                CodeWell(code: code)
            }
        case .questions(let questions):
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                ForEach(questions, id: \.id) { question in
                    QuestionBody(question: question, showsPrompt: questions.count > 1, inputs: inputs)
                }
            }
        }
    }

    private var explainAgain: (@MainActor () -> Void)? {
        guard words?.retries == true, let explain = content.explain else { return nil }
        return { inputs.explaining.start(explain.ask, changed: explain.resized) }
    }

    private var foot: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            ForEach(buttons.filter { $0.element.kind == .plain }, id: \.offset) { button($0.element) }
                .padding(.leading, -AitvarasTokens.Control.paddingMd)
            Spacer(minLength: 0)
            ForEach(buttons.filter { $0.element.kind != .plain }, id: \.offset) { button($0.element) }
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, 10)
        .disabled(inputs.sent)
    }

    private var buttons: [(offset: Int, element: RowButton)] { Array(content.buttons.enumerated()) }

    private func button(_ button: RowButton) -> some View {
        let incomplete = switch content.body {
        case .questions(let questions): !inputs.isComplete(questions)
        // Several servers, and each says Not.
        case .request(let request):
            button.kind == .primary && request.server.map { $0.asks.count > 1 && !inputs.servers.any($0.asks) } == true
        default: false
        }
        return Button(button.title) { inputs.send(if: takesAnswer.takesAnswer, button.action) }
            .buttonStyle(.aitvaras(button.style))
            .disabled(incomplete || button.blocked != nil)
            .help(button.blocked ?? "")
    }
}

/// A card's head: a tile, a headline, and "1 of 3" when others wait too.
struct CardHead: View {
    let symbol: String
    let title: String
    var subtitle: String?
    /// A command's words: what it does or why the agent runs it, each marked
    /// as whose it is.
    var words: HeadWords?
    let tone: CardContent.Tone
    var count: String?
    /// The tile of something that went well.
    var finished = false
    @Environment(\.cardSource) private var from
    private var source: CardSource? { from?.overChat == true ? nil : from }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            Image(systemName: symbol)
                .font(.system(size: 17))
                .foregroundStyle(
                    tone == .quiet && !finished
                        ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Palette.Neutral.ink)
                .frame(width: 36, height: 36)
                .background(tile, in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                if let words, words.titled {
                    fromSubchat {
                        Text([title, subtitle].compactMap(\.self).joined(separator: ". "))
                            .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
                            .foregroundStyle(tone == .risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.secondary)
                            .accessibilityAddTraits(.isHeader)
                    }
                    if let headline = words.headline {
                        Text(verbatim: headline)
                            .font(.system(size: AitvarasTokens.Text.title3, weight: AitvarasTokens.FontWeight.semibold))
                            .id(headline)
                            .transition(.opacity)
                    } else {
                        ExplanationBars().transition(.opacity)
                    }
                    if let note = words.note {
                        Text(note)
                            .font(.system(size: AitvarasTokens.Text.footnote))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                    if let said = words.said {
                        Text(verbatim: said)
                            .font(.system(size: AitvarasTokens.Text.body))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            .padding(.top, AitvarasTokens.Space.s)
                    }
                } else {
                    Text(title)
                        .font(.system(size: AitvarasTokens.Text.title3, weight: AitvarasTokens.FontWeight.semibold))
                        .accessibilityAddTraits(.isHeader)
                }
                if words?.titled != true, subtitle != nil || source != nil {
                    fromSubchat {
                        if let subtitle {
                            Text(subtitle)
                                .font(.system(size: AitvarasTokens.Text.footnote))
                                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        }
                    }
                }
            }
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            if let count { WaitingCount(text: count) }
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.vertical, 14)
    }

    /// The quiet line, which in a parent starts with the subchat's name.
    @ViewBuilder private func fromSubchat(@ViewBuilder _ line: () -> some View) -> some View {
        if let source {
            HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                CardSourceLink(source: source)
                line()
            }
        } else {
            line()
        }
    }

    private var tile: AnyShapeStyle {
        func diagonal(_ gradient: Gradient) -> AnyShapeStyle {
            AnyShapeStyle(LinearGradient(gradient: gradient, startPoint: .topLeading, endPoint: .bottomTrailing))
        }
        if finished { return diagonal(AitvarasTokens.Gradient.finished) }
        return switch tone {
        case .needsYou: diagonal(AitvarasTokens.Gradient.needsYou)
        case .risk: diagonal(AitvarasTokens.Gradient.risk)
        case .quiet: AnyShapeStyle(AitvarasTokens.Color.Fill.secondary)
        }
    }
}

extension RowButton {
    var style: AitvarasButtonStyle.Kind {
        switch kind {
        case .primary: .primary
        case .normal: .secondary
        case .plain: .plain
        case .destructive: .destructive
        }
    }
}

/// The glass a card sits on; one that waits for the user drifts slowly.
struct CardSurface: View {
    let tone: CardContent.Tone

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous)
        shape
            .fill(AitvarasTokens.Color.Surface.card)
            .overlay {
                switch tone {
                case .needsYou: NeedsYouBackground(tint: .card)
                case .risk: NeedsYouBackground(tint: .riskCard)
                case .quiet: EmptyView()
                }
            }
            .overlay {
                LinearGradient(
                    stops: [
                        .init(color: AitvarasTokens.Color.Surface.gloss, location: 0),
                        .init(color: AitvarasTokens.Color.Surface.gloss.opacity(0), location: 0.55),
                    ], startPoint: .top, endPoint: .bottom)
            }
            .clipShape(shape)
            .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.separator, lineWidth: 0.5) }
            .tokenShadow(AitvarasTokens.Shadow.card)
            .accessibilityHidden(true)
    }
}

/// The exact request: the command in a terminal, the rest in a well, and
/// what makes it risky on the bottom edge.
struct RequestBody: View {
    let content: RequestContent
    var showsAll = false
    /// Set after a failed explanation.
    var explainAgain: (@MainActor () -> Void)?
    var toggleAll: @MainActor () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let stopped = content.stopped {
                HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "hand.raised").accessibilityHidden(true)
                    Text("The reviewer stopped this: \(Text(verbatim: stopped).fontWeight(AitvarasTokens.FontWeight.regular))")
                        .fixedSize(horizontal: false, vertical: true)
                }
                .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
                .foregroundStyle(AitvarasTokens.Color.Risk.text)
                .padding(.horizontal, AitvarasTokens.Space.md)
                .padding(.vertical, AitvarasTokens.Space.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(AitvarasTokens.Color.Risk.fill)
                .accessibilityElement(children: .combine)
                .accessibilityLabel("The reviewer stopped this: \(stopped)")
            }
            if let unreviewed = content.unreviewed {
                HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "eye").accessibilityHidden(true)
                    Text(verbatim: unreviewed).fixedSize(horizontal: false, vertical: true)
                }
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(.horizontal, AitvarasTokens.Space.md)
                .padding(.vertical, AitvarasTokens.Space.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(AitvarasTokens.Color.Surface.cardWell)
                .accessibilityElement(children: .combine)
            }
            if let command = content.shown(all: showsAll).command {
                Text("\(Text(verbatim: "$ ").foregroundStyle(AitvarasTokens.Palette.Dusk.light))\(Text(verbatim: command).foregroundStyle(AitvarasTokens.Color.Text.terminalCommand).fontWeight(AitvarasTokens.FontWeight.semibold))")
                    .modifier(MonoBlock())
                    .background(AitvarasTokens.Color.Surface.terminal)
            }
            if let detail = content.detail {
                Text(verbatim: detail)
                    .foregroundStyle(
                        content.command == nil
                            ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Color.Text.terminal)
                    .modifier(MonoBlock(top: content.command == nil))
                    .background(
                        content.command == nil
                            ? AitvarasTokens.Color.Surface.cardWell : AitvarasTokens.Color.Surface.terminal)
            }
            ForEach(Array(content.texts.enumerated()), id: \.offset) { index, sent in
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                    if !sent.label.isEmpty {
                        Text(verbatim: sent.label)
                            .font(.system(size: AitvarasTokens.Text.footnote))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                    Text(verbatim: sent.text)
                        .font(.system(size: AitvarasTokens.Text.body))
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                        .textSelection(.enabled)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, AitvarasTokens.Space.md)
                .padding(.vertical, AitvarasTokens.Space.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(AitvarasTokens.Color.Surface.cardWell, in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
                .padding(.bottom, index + 1 < content.texts.count ? AitvarasTokens.Space.sm : 0)
                .accessibilityElement(children: .combine)
            }
            if let more = content.more {
                Button(showsAll ? "Show less" : more, action: toggleAll)
                    .buttonStyle(.aitvaras(.plain, size: .sm))
                    .padding(AitvarasTokens.Space.xxs)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(AitvarasTokens.Color.Surface.cardWell)
            }
            if let explainAgain {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Text(HeadWords.failed)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    Button("Explain", action: explainAgain).buttonStyle(.aitvaras(.plain, size: .sm))
                }
                .padding(.leading, AitvarasTokens.Space.md)
                .padding(.vertical, AitvarasTokens.Space.xxs)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(AitvarasTokens.Color.Surface.cardWell)
            }
            if !content.warnings.isEmpty { WarningStrip(warnings: content.warnings) }
            if let entry = content.alwaysCommand {
                HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                    Image(systemName: "checklist").accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                        Text("Always allow stores exactly this, for this project's folder:")
                        Text(verbatim: entry)
                            .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                            .foregroundStyle(AitvarasTokens.Color.Text.primary)
                            .textSelection(.enabled)
                        Text(RequestContent.listNote)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(.horizontal, AitvarasTokens.Space.md)
                .padding(.vertical, AitvarasTokens.Space.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(AitvarasTokens.Color.Surface.cardWell)
                .accessibilityElement(children: .combine)
            }
        }
        .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
    }

    private struct MonoBlock: ViewModifier {
        var top = true

        func body(content: Content) -> some View {
            content
                .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                .lineSpacing(3)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.top, top ? AitvarasTokens.Space.md : 0)
                .padding(.bottom, AitvarasTokens.Space.md)
        }
    }
}

/// One question: a well per option, and one to type in.
private struct QuestionBody: View {
    let question: QuestionView
    let showsPrompt: Bool
    let inputs: CardInputs

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
            if showsPrompt {
                Text(question.prompt)
                    .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.semibold))
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(question.options, id: \.label, content: option)
            if question.freeText {
                OwnAnswer(text: Binding(
                    get: { inputs.typed[question.id] ?? "" },
                    set: { inputs.type($0, in: question) }))
            }
        }
    }

    private func option(_ option: QuestionOptionView) -> some View {
        let on = inputs.picks[question.id]?.contains(option.label) == true
        return Button { inputs.pick(option.label, in: question) } label: {
            HStack(spacing: AitvarasTokens.Space.md) {
                mark(on)
                VStack(alignment: .leading, spacing: 1) {
                    Text(option.label)
                        .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.medium))
                    if !option.description.isEmpty {
                        Text(option.description)
                            .font(.system(size: AitvarasTokens.Text.footnote))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                }
                .multilineTextAlignment(.leading)
                .foregroundStyle(AitvarasTokens.Color.Text.primary)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .modifier(Well(minHeight: 48, on: on))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    @ViewBuilder private func mark(_ on: Bool) -> some View {
        if question.multiple {
            Image(systemName: on ? "checkmark.square.fill" : "square")
                .font(.system(size: 16))
                .foregroundStyle(on ? AitvarasTokens.Color.Line.focus : AitvarasTokens.Color.Text.secondary)
        } else {
            Circle()
                .strokeBorder(
                    on ? AitvarasTokens.Color.Line.focus : AitvarasTokens.Color.Text.secondary,
                    lineWidth: on ? 5 : 1.5)
                .frame(width: 16, height: 16)
        }
    }
}

/// The well itself is the text field: no box inside a box.
private struct OwnAnswer: View {
    @Binding var text: String
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.md) {
            Image(systemName: "pencil")
                .frame(width: 16)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .accessibilityHidden(true)
            TextField("Something else…", text: $text)
                .textFieldStyle(.plain)
                .font(.system(size: AitvarasTokens.Text.body))
                .focused($focused)
                .accessibilityLabel("Your own answer")
        }
        .modifier(Well(minHeight: 40, on: focused || !text.isEmpty))
        .contentShape(.rect)
        .onTapGesture { focused = true }
    }
}

struct Well: ViewModifier {
    let minHeight: CGFloat
    let on: Bool

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
        content
            .padding(.horizontal, 14)
            .padding(.vertical, AitvarasTokens.Space.s)
            .frame(maxWidth: .infinity, minHeight: minHeight, alignment: .leading)
            .background(on ? AitvarasTokens.Color.Surface.selection : AitvarasTokens.Color.Surface.cardWell, in: shape)
            .overlay { if on { shape.strokeBorder(AitvarasTokens.Color.Line.focus, lineWidth: 1.5) } }
    }
}

/// The transcript's own Markdown blocks inside a card.
private struct MarkdownBlocks: NSViewRepresentable {
    let markdown: Markdown
    let picture: (RemotePicture) -> PictureOffer?

    func makeNSView(context: Context) -> Stack { Stack() }

    func updateNSView(_ view: Stack, context: Context) {
        view.show(MarkdownLayouts.parts(markdown, color: AitvarasTokens.Color.Text.primary, picture: picture))
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: Stack, context: Context) -> CGSize? {
        let width = proposal.replacingUnspecifiedDimensions(by: CGSize(width: 400, height: 0)).width
        guard width.isFinite, width > 0 else { return nil }
        return CGSize(width: width, height: nsView.height(width: width))
    }

    final class Stack: NSView {
        private var layouts = RowLayout(parts: [])

        override var isFlipped: Bool { true }

        func show(_ parts: [RowLayout.Part]) {
            subviews.forEach { $0.removeFromSuperview() }
            layouts = RowLayout(parts: parts)
            for part in parts {
                switch part {
                case .markdown(let part): addSubview(MarkdownPartView(part))
                case .text(let text): addSubview(TranscriptRowView.label(text))
                default: break
                }
            }
            needsLayout = true
        }

        func height(width: CGFloat) -> CGFloat {
            let heights = layouts.parts.map { layouts.height(of: $0, width: width) }
            return ceil(heights.reduce(0, +) + CGFloat(max(0, heights.count - 1)) * RowLayout.partGap)
        }

        override func layout() {
            super.layout()
            var y: CGFloat = 0
            for (part, view) in zip(layouts.parts, subviews) {
                let height = layouts.height(of: part, width: bounds.width)
                view.frame = NSRect(x: 0, y: y, width: bounds.width, height: height)
                y += height + RowLayout.partGap
            }
        }
    }
}

extension CardContent {
    /// A tool the agent wants to use.
    init(
        request: RequestContent, place: String? = nil, buttons: [RowButton], count: (@MainActor () -> String?)? = nil
    ) {
        self.init(
            symbol: request.symbol, title: request.title,
            subtitle: [request.reason, place.map { "On \($0)" }].compactMap(\.self).joined(separator: ". ").nilIfEmpty,
            tone: request.risky ? .risk : .needsYou, body: .request(request), buttons: buttons, count: count)
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

/// Parts what a card says from its buttons.
struct CardLine: View {
    var body: some View {
        Rectangle().fill(AitvarasTokens.Color.Line.separator).frame(height: 1)
    }
}
