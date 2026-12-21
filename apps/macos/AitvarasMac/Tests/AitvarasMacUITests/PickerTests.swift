import AitvarasCore
import XCTest
@testable import AitvarasMacUI

@MainActor
final class PickerTests: XCTestCase {
    private func option(_ id: String, selected: Bool = false, enabled: Bool = true) -> PickerOption {
        PickerOption(id: id, symbol: "cloud", title: id, detail: "", selected: selected, enabled: enabled) {}
    }

    /// The arrow keys start at the chosen row, skip what can't be chosen and
    /// stop at the ends.
    func testTheArrowKeysMoveThroughTheChoices() {
        let options = [option("a"), option("b", selected: true), option("c", enabled: false), option("d")]
        XCTAssertEqual(PickerList.next(from: nil, by: 1, in: options), "d")
        XCTAssertEqual(PickerList.next(from: nil, by: -1, in: options), "a")
        XCTAssertEqual(PickerList.next(from: "d", by: 1, in: options), "d")
        XCTAssertEqual(PickerList.next(from: "gone", by: 1, in: options), "d")
        XCTAssertEqual(PickerList.next(from: nil, by: 1, in: [option("a"), option("b")]), "a")
        XCTAssertNil(PickerList.next(from: nil, by: 1, in: [option("a", enabled: false)]))
        XCTAssertNil(PickerList.next(from: nil, by: 1, in: []))
    }

    func testAModelsDescriptionLosesTheRepeatedName() {
        func short(_ description: String) -> String {
            ChatModel(
                id: "m", name: "M", description: description, efforts: [], defaultEffort: nil, isDefault: false,
                more: false
            ).shortDescription
        }
        XCTAssertEqual(short("Large 5 \u{B7} Best for hard work"), "Best for hard work")
        XCTAssertEqual(short("Best for hard work"), "Best for hard work")
        XCTAssertEqual(short(""), "")
    }
}
