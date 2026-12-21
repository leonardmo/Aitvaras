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
