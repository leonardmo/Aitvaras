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

    /// A row that turned grey after the keys went to it isn't taken.
    func testReturnTakesNoGreyRow() {
        let options = [option("a"), option("b", enabled: false)]
        XCTAssertEqual(PickerList.picked("a", in: options)?.id, "a")
        XCTAssertNil(PickerList.picked("b", in: options))
        XCTAssertNil(PickerList.picked(nil, in: options))
    }
}
