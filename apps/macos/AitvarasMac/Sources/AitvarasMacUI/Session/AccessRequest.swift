import AitvarasCore

/// A device that asks to use this Mac or a paired one (D35). An answer
/// counts only for the request made at `askedMs`.
struct AccessRequest: Equatable, Identifiable {
    let place: Place
    let row: AccessRow
    let askedMs: UInt64

    var id: String { "\(place.deviceId ?? "mac") \(row.device)" }

    /// The rows that ask and can be answered here.
    static func list(_ rows: [AccessRow], place: Place) -> [AccessRequest] {
        rows.compactMap { row in
            guard row.canAllow, case .waits(let askedMs) = row.ask else { return nil }
            return AccessRequest(place: place, row: row, askedMs: askedMs)
        }
    }

    /// The notification the core posted for it.
    func notification(me: String?) -> String? {
        (place.deviceId ?? me).map { "device-asks-\($0)-\(row.device)" }
    }
}
