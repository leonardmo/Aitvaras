import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// What the Model chip offers (#282): models from the CLI's list, effort
/// that follows the model, and a retired model that holds Send.
final class ModelChoiceTests: XCTestCase {
    private func model(_ id: String, default isDefault: Bool = false, efforts: [String] = []) -> ChatModel {
        ChatModel(
            id: id, name: id.uppercased(), description: "", efforts: efforts, defaultEffort: efforts.first,
            isDefault: isDefault, more: false)
    }

    private var list: [ChatModel] {
        [model("big", default: true, efforts: ["low", "high"]), model("small")]
    }

    func testANewChatPinsTheDefaultModel() {
        let choice = ModelChoice.pinned(agent: .claudeCode, model: "", effort: "", in: list)
        XCTAssertEqual(choice, ModelChoice(agent: .claudeCode, model: "big", effort: "low"))
        XCTAssertEqual(choice.title(in: list), "Claude · BIG · Low")
    }

    func testARememberedModelThatIsGoneFallsBackToTheDefault() {
        let choice = ModelChoice.pinned(agent: .codex, model: "gone", effort: "high", in: list)
        XCTAssertEqual(choice, ModelChoice(agent: .codex, model: "big", effort: "high"))
    }

    func testEffortFollowsTheModel() {
        let start = ModelChoice(agent: .claudeCode, model: "big", effort: "high")
        XCTAssertEqual(start.with(model: list[1]).effort, "", "small has no effort levels")
        XCTAssertEqual(
            ModelChoice(agent: .claudeCode, model: "small", effort: "").with(model: list[0]).effort, "low",
            "the model's default where the old effort doesn't fit")
        XCTAssertEqual(start.with(model: list[0]).effort, "high")
    }

    func testWithoutAListOnlyTheDefault() {
        let choice = ModelChoice.pinned(agent: .codex, model: "gpt-x", effort: "high", in: [])
        XCTAssertEqual(choice, ModelChoice(agent: .codex, model: "", effort: ""))
        XCTAssertEqual(choice.title(in: []), "Codex · Default model")
        XCTAssertFalse(choice.isRetired(in: []))
        XCTAssertNil(choice.sentModel, "the core takes the project's setting")
        XCTAssertNil(choice.sentEffort)
    }

    func testARetiredModel() {
        let choice = ModelChoice(agent: .claudeCode, model: "old", effort: "")
        XCTAssertTrue(choice.isRetired(in: list))
        XCTAssertFalse(ModelChoice(agent: .claudeCode, model: "big", effort: "").isRetired(in: list))
        XCTAssertFalse(ModelChoice(agent: .claudeCode, model: "", effort: "").isRetired(in: list))
    }
}
