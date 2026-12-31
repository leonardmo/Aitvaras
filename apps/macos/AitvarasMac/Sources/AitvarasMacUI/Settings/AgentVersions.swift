import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Which Claude Code and Codex a device's chats run, and Aitvaras's own copies
/// of them (devices-and-sign-in.md, "Agent versions"; D37). The words are the
/// core's.
struct AgentVersionsGroup: View {
    let session: AppSession
    let place: Place

    private var programs: [AgentProgram] { session.programs(on: place).filter(\.setUp) }

    var body: some View {
        Group {
            if !programs.isEmpty {
                SettingsGroup(title: "Agent versions") {
                    ForEach(programs, id: \.agent) { program in
                        AgentVersionRow(program: program) {
                            session.updateAgent(program.agent, to: $0, on: place)
                        } card: {
                            VersionCard(session: session, place: place, program: program)
                        }
                    }
                }
            }
        }
        .task(id: place) { await session.lookForVersions(on: place) }
    }
}

struct AgentVersionRow<Card: View>: View {
    let program: AgentProgram
    let update: (UpdateTo) -> Void
    @ViewBuilder let card: Card

    /// What went wrong stands below, with its mark.
    private var hint: String {
        [program.line, program.failed ? nil : program.status].compactMap(\.self).joined(separator: "\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsRow(label: program.title, hint: hint) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    if program.working { ProgressView().controlSize(.small) }
                    if let label = program.update {
                        Button(label) { update(.newest) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                    if let back = program.goBack {
                        Menu {
                            Button(back) { update(.previous) }
                        } label: {
                            Image(systemName: "ellipsis")
                        }
                        .menuStyle(.borderlessButton)
                        .menuIndicator(.hidden)
                        .fixedSize()
                        .accessibilityLabel("Options for the version of \(program.title)")
                    }
                }
            }
            if program.failed || program.card != nil {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                    if program.failed, let status = program.status { ProblemLine(text: status) }
                    if program.card != nil { card }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, AitvarasTokens.Space.lg)
                .padding(.top, AitvarasTokens.Space.xs)
                .padding(.bottom, AitvarasTokens.Space.lg)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Version of \(program.title)")
    }
}

/// The card an update waits on, where it can be answered here.
struct VersionCard: View {
    let session: AppSession
    let place: Place
    let program: AgentProgram

    var body: some View {
        if let id = program.card,
            let card = session.allApprovals.first(where: { $0.place == place && $0.card.id == id })
        {
            ApprovalCardBox(card: card, session: session)
                .id(card.id)
        }
    }
}

extension AgentProgram {
    /// Add Agent… gets the CLI itself, or already does.
    var offersInstall: Bool { update != nil || working || card != nil }
}

/// A CLI that isn't there, in Add Agent…: Aitvaras gets its own copy.
struct AgentInstall: View {
    let session: AppSession
    let place: Place
    let program: AgentProgram

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text(
                "\(program.title) isn't on \(session.name(of: place)) yet. Aitvaras can get its own copy from \(program.agent.maker)."
            )
            .fixedSize(horizontal: false, vertical: true)
            if let status = program.status {
                if program.failed {
                    ProblemLine(text: status)
                } else {
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        if program.working { ProgressView().controlSize(.small) }
                        Text(status).foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    }
                }
            }
            VersionCard(session: session, place: place, program: program)
            if let label = program.update {
                Button(label) { session.updateAgent(program.agent, to: .newest, on: place) }
                    .buttonStyle(.aitvaras(.secondary, size: .sm))
            }
        }
    }
}
