import AitvarasTokens
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// The states of design/samples.json, which every app draws, so they can be
/// looked at side by side (`make samples`). Nothing is compared here: that is
/// for the eye.
@MainActor
final class SharedSamplesTests: XCTestCase {
    private static let root = (1...6).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }

    private struct Section: Decodable { let states: [String: String] }

    func testEverySharedStateIsDrawn() throws {
        let data = try Data(contentsOf: Self.root.appendingPathComponent("design/samples.json"))
        let wanted = try JSONDecoder().decode([String: Section].self, from: data)
            .flatMap { section, content in content.states.keys.map { "\(section)-\($0)" } }
        let samples = samples
        XCTAssertEqual(samples.keys.sorted(), wanted.sorted(), "design/samples.json and this list name other states")
        let output = ProcessInfo.processInfo.environment["AITVARAS_SAMPLES_DIR"].map { URL(fileURLWithPath: $0, isDirectory: true) }
        for (name, sample) in samples {
            for dark in [false, true] {
                let image = try Snapshots.render(
                    sample.view.padding(AitvarasTokens.Space.lg).background(AitvarasTokens.Color.Surface.content),
                    width: sample.width, dark: dark)
                XCTAssertGreaterThan(image.pixelsHigh, 100, name)
                // The corner is the background.
                let brightness = try XCTUnwrap(image.colorAt(x: 4, y: 4)?.usingColorSpace(.sRGB)).brightnessComponent
                XCTAssertTrue(dark ? brightness < 0.2 : brightness > 0.9, "\(name), dark: \(dark), has a background of \(brightness)")
                guard let output else { continue }
                try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
                try png.write(to: output.appendingPathComponent("\(name)-\(dark ? "dark" : "light").png"))
            }
        }
    }

    private var samples: [String: (view: AnyView, width: CGFloat)] {
        var all: [String: (AnyView, CGFloat)] = [:]
        for case let (name?, panel) in GallerySample.panels {
            all["activity-\(name)"] = (
                panel.activity.phase.isActive
                    ? AnyView(TurnPanel(model: panel).frame(height: panel.height)) : AnyView(TurnSummary(model: panel)),
                760)
        }
        let cards = GallerySample.cards
        for (name, index) in [
            "command": 0, "explaining": 1, "unexplained": 2, "risky": 3, "long": 4, "outside-sandbox": 5,
            "stopped-by-reviewer": 7, "server": 10, "server-command": 11, "question": 13, "plan": 14,
            "servers": 15, "server-new": 16, "server-changed": 17,
        ] {
            all["cards-\(name)"] = (AnyView(AskCard(content: cards[index].0, inputs: cards[index].1)), 760)
        }
        all["cards-proposal"] = (
            AnyView(ConfigurationProposalCard(proposal: GallerySample.proposal, target: nil, kept: nil) { nil }), 760)
        all["cards-skill"] = (
            AnyView(ConfigurationProposalCard(proposal: GallerySample.skill, target: nil, kept: nil) { nil }), 760)
        all["cards-handover"] = (AnyView(ComposerSection.card(blocked: nil, summarizing: false)), 760)
        for (name, model) in ["list": GallerySample.sidebar, "subchats": GallerySample.subchatSidebar] {
            all["chats-\(name)"] = (
                AnyView(
                    SidebarContent(
                        model: model, actions: SidebarActions(), appearance: GallerySample.appearance,
                        folded: GallerySample.folded, projectMenu: { _, _, _ in EmptyView() }, collapsed: [])
                        .frame(width: AitvarasTokens.Layout.sidebarWidth, height: name == "list" ? 640 : 400)
                        .background { SidebarBackdrop(gradient: AitvarasTokens.Backdrop.dusk) }),
                AitvarasTokens.Layout.sidebarWidth + 2 * AitvarasTokens.Space.lg)
        }
        all["composer-servers"] = (AnyView(GallerySample.servers), 760)
        all["cards-start-subchat"] = (AnyView(GallerySample.startCard), 760)
        all["cards-start-states"] = (AnyView(GallerySample.startStates), 760)
        all["cards-from-subchat"] = (AnyView(GallerySample.cardFromSubchat), 760)
        all["cards-any-chat"] = (AnyView(GallerySample.anyChat), 760)
        all["composer-subchats"] = (AnyView(GallerySample.strip(folded: false)), 700)
        all["composer-subchats-folded"] = (AnyView(GallerySample.strip(folded: true)), 700)
        all["composer-accounts"] = (
            AnyView(VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) { ComposerSection().accountRows }
                .frame(maxWidth: .infinity, alignment: .leading)), 760)
        all["composer-switch"] = (AnyView(ComposerSection.accountsPicker.frame(maxWidth: .infinity, alignment: .leading)), 760)
        all["composer-usage"] = (AnyView(ComposerSection.details.frame(maxWidth: .infinity)), 280)
        all["composer-row"] = (AnyView(ComposerSection().row), 700)
        all["composer-newer-model"] = (AnyView(GallerySample.newerModel), 700)
        all["access-can-ask"] = (AnyView(GallerySample.accessRows(.canAsk)), 760)
        all["access-asked"] = (AnyView(GallerySample.accessRows(.waits(askedMs: 1))), 760)
        all["access-turned-down"] = (AnyView(GallerySample.accessRows(.turnedDown)), 760)
        all["access-card"] = (AnyView(GallerySample.accessCard()), 760)
        all["files-arrived"] = (AnyView(GallerySample.files(GallerySample.arrivedFiles)), 760)
        all["files-waiting"] = (AnyView(GallerySample.files(GallerySample.waitingFiles)), 760)
        all["access-same-name"] = (AnyView(GallerySample.accessCard(sameName: true)), 760)
        return all
    }
}
