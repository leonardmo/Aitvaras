import AitvarasCore
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ContextSizesTests: XCTestCase {
    private func defaults() -> UserDefaults {
        let name = "context-sizes-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: name) }
        return UserDefaults(suiteName: name)!
    }

    func testASizeIsKeptPerAgentAndModel() {
        let defaults = defaults()
        let sizes = ContextSizes(defaults: defaults)
        XCTAssertNil(sizes.size(of: "sonnet", agent: .claudeCode))
        sizes.note(200_000, model: "sonnet", agent: .claudeCode)
        XCTAssertEqual(sizes.size(of: "sonnet", agent: .claudeCode), 200_000)
        XCTAssertNil(sizes.size(of: "sonnet", agent: .codex), "another agent's model of the same name")
        XCTAssertEqual(ContextSizes(defaults: defaults).size(of: "sonnet", agent: .claudeCode), 200_000)
    }

    func testNothingIsKeptForNoModelOrNoWindow() {
        let sizes = ContextSizes(defaults: defaults())
        sizes.note(200_000, model: "", agent: .claudeCode)
        sizes.note(0, model: "sonnet", agent: .claudeCode)
        XCTAssertTrue(sizes.tokens.isEmpty)
    }

    /// The CLI says how large the context is as a turn ends, for the model
    /// that turn began on.
    func testASizeBelongsToTheModelItsTurnBeganOn() {
        let sizes = ContextSizes(defaults: defaults())
        func shows(_ working: Bool, _ window: UInt64?, _ model: String) {
            sizes.shows(("c", working, window, .claudeCode, model))
        }
        func size(_ model: String) -> UInt64? { sizes.size(of: model, agent: .claudeCode) }
        shows(true, nil, "opus")
        shows(true, 200_000, "opus")
        XCTAssertNil(size("opus"), "not before it ended")
        shows(false, 200_000, "opus")
        XCTAssertEqual(size("opus"), 200_000)

        // Changed between turns: the old window stays until the next turn's.
        sizes.changed("c", working: false)
        shows(false, 200_000, "haiku")
        sizes.shows(nil)
        shows(false, 200_000, "haiku")
        XCTAssertNil(size("haiku"), "also after the chat was closed and opened again")
        shows(true, 200_000, "haiku")
        shows(false, 1_000_000, "haiku")
        XCTAssertEqual(size("haiku"), 1_000_000)

        // Changed during a turn: that one still ends on the old model.
        shows(true, 1_000_000, "haiku")
        sizes.changed("c", working: true)
        shows(true, 1_000_000, "sonnet")
        shows(false, 1_000_000, "sonnet")
        XCTAssertNil(size("sonnet"))
        shows(true, 1_000_000, "sonnet")
        shows(false, 500_000, "sonnet")
        XCTAssertEqual(size("sonnet"), 500_000)
    }

    func testGarbageInTheStoreIsIgnored() {
        let defaults = defaults()
        defaults.set("not a dictionary", forKey: "modelContextSizes")
        XCTAssertTrue(ContextSizes(defaults: defaults).tokens.isEmpty)
    }

    func testTheSizeAsText() {
        XCTAssertEqual(ContextSizes.text(200_000), "200k")
        XCTAssertEqual(ContextSizes.text(1_000_000), "1M")
        XCTAssertEqual(ContextSizes.text(1_500_000), "1.5M")
        XCTAssertEqual(ContextSizes.text(272_000), "272k")
    }

    func testOnlyAMissingOrSignedOutAgentIsAProblem() {
        XCTAssertEqual(ChatAgent.problem(.missing), "Not installed")
        XCTAssertEqual(ChatAgent.problem(.signedOut), "Signed out")
        XCTAssertNil(ChatAgent.problem(.signedIn))
        XCTAssertNil(ChatAgent.problem(.apiKey))
        XCTAssertNil(ChatAgent.problem(.unknown))
    }
}
