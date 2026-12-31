import AitvarasCore
import Foundation
import Network

/// A picture in an answer that is on the device that runs the chat (chat.md,
/// "Pictures of a chat on another device").
struct RemotePicture: Hashable {
    /// As the answer calls it.
    let reference: String
    let version: String
    let bytes: UInt64
    let small: Bool
}

/// What a row can do about such a picture.
@MainActor
struct PictureOffer {
    let picture: RemotePicture
    let chat: String
    let seq: UInt64
    let shelf: PictureShelf
    /// Brings it here; the answer is its path on this Mac.
    let fetch: @MainActor () async throws -> String
    /// Opens the one that is here.
    let show: (_ path: String) -> Void

    fileprivate var key: PictureShelf.Key { .init(chat: chat, seq: seq, picture: picture) }

    /// Large ones, and all on a metered connection, wait for a click.
    var loadsItself: Bool { picture.small && !shelf.isMetered() }
}

/// The pictures that came from other devices. Rows are drawn anew all the
/// time; this keeps them from asking twice.
@MainActor
final class PictureShelf {
    fileprivate struct Key: Hashable {
        let chat: String
        let seq: UInt64
        let picture: RemotePicture
    }

    private var here: [Key: String] = [:]
    private var coming: [Key: Task<String, any Error>] = [:]
    /// Tests replace it.
    var isMetered: @MainActor () -> Bool = { Connection.shared.isMetered }

    func path(_ offer: PictureOffer) -> String? { here[offer.key] }
    func isComing(_ offer: PictureOffer) -> Bool { coming[offer.key] != nil }
    func forget(_ offer: PictureOffer) { here[offer.key] = nil }

    /// The picture's path here, brought once however many rows ask.
    func bring(_ offer: PictureOffer) async throws -> String {
        let key = offer.key
        if let path = here[key] { return path }
        if let task = coming[key] { return try await task.value }
        let task = Task { try await offer.fetch() }
        coming[key] = task
        defer { coming[key] = nil }
        let path = try await task.value
        here[key] = path
        return path
    }
}

/// Whether what this Mac sends and gets costs the user something: a phone's
/// hotspot, or Low Data Mode.
@MainActor
private final class Connection {
    static let shared = Connection()
    private let monitor = NWPathMonitor()

    init() { monitor.start(queue: .global(qos: .utility)) }

    var isMetered: Bool {
        let path = monitor.currentPath
        return path.isExpensive || path.isConstrained
    }
}
