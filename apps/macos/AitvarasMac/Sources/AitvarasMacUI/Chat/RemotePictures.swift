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
    /// Brings it here; the answer is its path on this Mac. `asked`: the user clicked.
    let fetch: @MainActor (_ asked: Bool) async throws -> String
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
    /// Why it didn't come. It stays until the user tries again.
    private var failed: [Key: String] = [:]
    private var coming: [Key: Task<String, any Error>] = [:]
    /// Tests replace it.
    var isMetered: @MainActor () -> Bool

    init(connection: Connection = Connection()) { isMetered = { connection.isMetered } }

    func path(_ offer: PictureOffer) -> String? { here[offer.key] }
    func isComing(_ offer: PictureOffer) -> Bool { coming[offer.key] != nil }
    func failure(_ offer: PictureOffer) -> String? { failed[offer.key] }

    /// The copy can't be drawn: the cache may have made room for others since.
    func unreadable(_ offer: PictureOffer) -> String {
        let why = "The picture couldn't be read."
        here[offer.key] = nil
        failed[offer.key] = why
        return why
    }

    /// The picture's path here, brought once however many rows ask.
    func bring(_ offer: PictureOffer, asked: Bool) async throws -> String {
        let key = offer.key
        if let path = here[key] { return path }
        if let task = coming[key] { return try await task.value }
        failed[key] = nil
        let task = Task { try await offer.fetch(asked) }
        coming[key] = task
        defer { coming[key] = nil }
        do {
            let path = try await task.value
            here[key] = path
            return path
        } catch {
            failed[key] = AppSession.describe(error)
            throw error
        }
    }
}

/// Whether what this Mac sends and gets costs the user something: a phone's
/// hotspot, or Low Data Mode. Not known yet counts as yes.
@MainActor
final class Connection {
    private let monitor = NWPathMonitor()
    private(set) var isMetered = true

    init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let metered = path.isExpensive || path.isConstrained
            MainActor.assumeIsolated { self?.isMetered = metered }
        }
        monitor.start(queue: .main)
    }

    deinit { monitor.cancel() }
}
