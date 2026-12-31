import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The terminal panel as the catalog shows it, from fixed output.
struct TerminalSection: View {
    var body: some View {
        sample("Before it runs") {
            CommandPanel(
                head: .asks(risky: true), command: "sudo rm -rf /opt/website-cache", folder: "website",
                warnings: ["Admin rights", "Deletes files", "Works outside the project folder"], close: {}
            ) { EmptyView() }
                .frame(height: 260)
        }
        sample("Runs and asks a question") {
            panel(.running, "npm create website", ended: nil, [
                line("Need to install the following packages:"), line("create-website@2.1.0"),
                line("Ok to proceed? (y) "),
            ], caret: 19)
        }
        sample("On another device") {
            CommandPanel(
                head: TerminalHead(.running), command: "sudo apt upgrade", device: "Home server", folder: "website",
                time: .init(started: 0, ended: 8_000), close: {}
            ) { EmptyView() }
                .frame(height: 170)
        }
        sample("Ended with an error, in the terminal's colors") {
            panel(.ended(code: 1), "npm test", ended: 21_000, [
                line("✓ renders the start page", TerminalColor.named(index: 2)),
                line("✗ saves the form", TerminalColor.named(index: 1)),
                line("1 passed, 1 failed", TerminalColor.named(index: 8)),
            ])
        }
        sample("Other heads") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                ForEach(Array(Self.states.enumerated()), id: \.offset) { _, state in
                    CommandPanel(head: TerminalHead(state), command: "npm start", folder: "website", close: {}) {
                        EmptyView()
                    }
                    .frame(height: 220)
                }
                ForEach([TerminalHead.away("Home server"), .waits(for: "Home server")], id: \.title) { head in
                    CommandPanel(head: head, command: "npm start", device: "Home server", folder: "website", close: {}) {
                        EmptyView()
                    }
                    .frame(height: 170)
                }
                CommandPanel(
                    head: .failed("This chat's folder is gone, so the command didn't run."), command: "npm start",
                    close: {}) { EmptyView() }
                    .frame(height: 170)
            }
        }
    }

    private static let states: [CommandState] = [.background, .cantStop, .ended(code: 0), .stoppedByUser]

    private func panel(
        _ state: CommandState, _ command: String, ended: UInt64?, _ lines: [TerminalLine], caret: UInt16? = nil
    ) -> some View {
        let output = TerminalOutput()
        output.apply([.reset(
            first: 0, lines: lines,
            cursor: caret.map { TerminalCursor(line: UInt64(lines.count - 1), column: $0) }, takesPaste: false)])
        return CommandPanel(
            head: TerminalHead(state), command: command, folder: "website",
            time: .init(started: 0, ended: ended ?? 8_000), close: {}
        ) {
            TerminalView(output: output, label: "Output of \(command)", takesKeys: state == .running)
        }
        .frame(height: 300)
    }

    private func line(_ text: String, _ color: TerminalColor? = nil) -> TerminalLine {
        let style = TerminalStyle(
            color: color, background: nil, bold: false, dim: false, italic: false, underline: false, inverse: false)
        return TerminalLine(spans: [TerminalSpan(text: text, style: style)], wrapped: false)
    }

    private func sample(_ name: String, @ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Caption(name)
            content().frame(width: AitvarasTokens.Layout.terminalWidth)
        }
    }
}
