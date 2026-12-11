import AitvarasCore
import AitvarasTokens
import AppKit
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

/// A file on its way into the composer (design/components/attachments.md).
struct StagedAttachment: Identifiable, Equatable {
    enum State: Equatable {
        case staging
        case ready(AttachmentView)
        /// With the reason, as the core or the conversion words it.
        case refused(String)
    }

    let id = UUID()
    let name: String
    var state: State

    var core: AttachmentView? {
        if case .ready(let view) = state { view } else { nil }
    }
}

/// One tile: a picture's thumbnail, or a chip with the file's name.
struct AttachmentTileModel: Identifiable, Equatable {
    var id: String
    var name: String
    /// "PDF · 2.1 MB", the reason it was refused, or where the file stays.
    var detail: String
    var symbol: String
    /// Shown as a thumbnail when set.
    var picture: String?
    var refused = false
    var busy = false
    /// For the tooltip: how it was sent.
    var note: String?

    init(id: String, name: String, detail: String, symbol: String, picture: String? = nil) {
        self.id = id
        self.name = name
        self.detail = detail
        self.symbol = symbol
        self.picture = picture
    }

    init(_ view: AttachmentView, owner: String? = nil) {
        self.init(
            id: view.id, name: view.name,
            detail: view.path == nil && owner != nil ? "On \(owner!)" : Self.detail(view),
            symbol: Self.symbol(view.kind), picture: view.kind == .image ? view.path : nil)
        if let width = view.sentWidth, let height = view.sentHeight {
            note = "Sent scaled to \(width) × \(height)"
        }
    }

    /// A staged file: its ID is the composer's, so it can be removed.
    init(_ staged: StagedAttachment) {
        switch staged.state {
        case .staging:
            self.init(id: "", name: staged.name, detail: "Adding…", symbol: "doc")
            busy = true
        case .ready(let view):
            self.init(view)
        case .refused(let reason):
            self.init(id: "", name: staged.name, detail: reason, symbol: "exclamationmark.triangle.fill")
            refused = true
        }
        id = staged.id.uuidString
    }

    static func symbol(_ kind: AttachmentKind) -> String {
        switch kind {
        case .image: "photo"
        case .pdf: "doc.richtext"
        case .file: "doc"
        }
    }

    static func detail(_ view: AttachmentView) -> String {
        let kind = switch view.kind {
        case .pdf: "PDF"
        case .image, .file:
            UTType(mimeType: view.mediaType)?.preferredFilenameExtension?.uppercased()
                ?? view.mediaType.split(separator: "/").last.map { $0.uppercased() } ?? "File"
        }
        return "\(kind) · \(view.bytes.formatted(.byteCount(style: .file)))"
    }
}

/// The tiles of one message, wrapping onto more lines when narrow.
struct AttachmentTiles: View {
    let tiles: [AttachmentTileModel]
    var open: (AttachmentTileModel) -> Void = { _ in }
    var remove: ((AttachmentTileModel) -> Void)?

    static let size: CGFloat = 56
    static let spacing = AitvarasTokens.Space.s
    /// A file's chip wraps its text beyond this.
    static let chipMax: CGFloat = 260

    var body: some View {
        FlowLayout(spacing: Self.spacing, itemWidth: Self.chipMax) {
            ForEach(tiles) { tile in
                AttachmentTile(tile: tile, open: { open(tile) }, remove: remove.map { remove in { remove(tile) } })
            }
        }
    }
}

struct AttachmentTile: View {
    let tile: AttachmentTileModel
    let open: () -> Void
    let remove: (() -> Void)?
    @FocusState private var focused: Bool

    var body: some View {
        // Not disabled while adding or when refused: that would fade it.
        Button { if canOpen { open() } } label: { face }
            .buttonStyle(.plain)
            .focusable(remove != nil)
            .focused($focused)
            .onKeyPress(.space) {
                if canOpen { open() }
                return .handled
            }
            .onKeyPress(keys: [.delete, .deleteForward]) { _ in
                guard let remove else { return .ignored }
                remove()
                return .handled
            }
            .overlay(alignment: .topTrailing) {
                if let remove {
                    Button(action: remove) {
                        Image(systemName: "xmark")
                            .font(.system(size: 8, weight: AitvarasTokens.FontWeight.bold))
                            .frame(width: 16, height: 16)
                            .background(AitvarasTokens.Color.Surface.content, in: .circle)
                            .overlay { Circle().strokeBorder(AitvarasTokens.Color.Line.border, lineWidth: 0.5) }
                            .tokenShadow(AitvarasTokens.Shadow.card)
                    }
                    .buttonStyle(.plain)
                    .offset(x: 5, y: -5)
                    .help("Remove \(tile.name)")
                    .accessibilityLabel("Remove \(tile.name)")
                }
            }
            .help(([tile.name, tile.detail] + (tile.note.map { [$0] } ?? [])).joined(separator: "\n"))
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(tile.name), \(tile.detail)")
            .accessibilityHint(tile.refused ? "" : "Space opens Quick Look")
    }

    private var canOpen: Bool { !tile.busy && !tile.refused }

    @ViewBuilder private var face: some View {
        let shape = RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
        if let path = tile.picture {
            AttachmentThumbnail(path: path)
                .frame(width: AttachmentTiles.size, height: AttachmentTiles.size)
                .background(AitvarasTokens.Color.Fill.secondary)
                .clipShape(shape)
                .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.border, lineWidth: 1) }
                .overlay { if focused { shape.strokeBorder(AitvarasTokens.Color.Line.focus, lineWidth: 2) } }
        } else {
            HStack(spacing: AitvarasTokens.Space.s) {
                Group {
                    if tile.busy {
                        ProgressView().controlSize(.small)
                    } else {
                        Image(systemName: tile.symbol)
                            .font(.system(size: AitvarasTokens.Text.title3))
                            .foregroundStyle(
                                tile.refused ? AitvarasTokens.Color.Accent.destructive : AitvarasTokens.Color.Text.secondary)
                    }
                }
                .frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(tile.name)
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(tile.detail)
                        .foregroundStyle(
                            tile.refused ? AitvarasTokens.Color.Accent.destructive : AitvarasTokens.Color.Text.secondary)
                        .lineLimit(2)
                }
                .font(.system(size: AitvarasTokens.Text.footnote))
            }
            .padding(.horizontal, AitvarasTokens.Space.md)
            .frame(height: AttachmentTiles.size)
            .background(
                tile.refused ? AitvarasTokens.Color.Surface.cardWell : AitvarasTokens.Color.Fill.secondary,
                in: shape)
            .overlay { if focused { shape.strokeBorder(AitvarasTokens.Color.Line.focus, lineWidth: 2) } }
        }
    }
}

/// A picture's thumbnail, read off the main thread.
struct AttachmentThumbnail: View {
    let path: String
    @State private var image: NSImage?

    var body: some View {
        ZStack {
            if let image {
                Image(nsImage: image).resizable().scaledToFill()
            } else {
                Image(systemName: "photo").foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            }
        }
        .task(id: path) { image = await Thumbnails.image(path) }
    }
}

/// Small copies of attached pictures, kept while the app runs.
@MainActor
enum Thumbnails {
    private static var cache: [String: NSImage] = [:]

    static func image(_ path: String) async -> NSImage? {
        if let image = cache[path] { return image }
        let pixels = Int(AttachmentTiles.size * 2)
        let image = await Task.detached(priority: .utility) { () -> NSImage? in
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: pixels,
            ]
            guard let source = CGImageSourceCreateWithURL(URL(filePath: path) as CFURL, nil),
                  let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            else { return nil }
            return NSImage(cgImage: thumbnail, size: .zero)
        }.value
        if let image { cache[path] = image }
        return image
    }
}

/// Lays its views out in lines, left to right, wrapping when a line is full.
struct FlowLayout: Layout {
    var spacing: CGFloat
    /// The most any one view is offered; it may take less.
    var itemWidth: CGFloat = .infinity

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let lines = lines(subviews, width: proposal.width ?? .infinity)
        let width = lines.map(\.width).max() ?? 0
        let height = lines.map(\.height).reduce(0, +) + CGFloat(max(0, lines.count - 1)) * spacing
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for line in lines(subviews, width: bounds.width) {
            var x = bounds.minX
            for (index, size) in line.items {
                subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += line.height + spacing
        }
    }

    private struct Line {
        var items: [(Int, CGSize)] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func lines(_ subviews: Subviews, width: CGFloat) -> [Line] {
        var lines: [Line] = []
        var line = Line()
        for (index, subview) in subviews.enumerated() {
            var size = subview.sizeThatFits(ProposedViewSize(width: min(itemWidth, width), height: nil))
            size.width = min(size.width, width)
            if !line.items.isEmpty, line.width + spacing + size.width > width {
                lines.append(line)
                line = Line()
            }
            line.width += (line.items.isEmpty ? 0 : spacing) + size.width
            line.height = max(line.height, size.height)
            line.items.append((index, size))
        }
        if !line.items.isEmpty { lines.append(line) }
        return lines
    }
}

/// What the chat shows while a file is dragged over it.
struct DropToAttach: View {
    var body: some View {
        RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous)
            .fill(AitvarasTokens.Color.Surface.selection)
            .overlay {
                RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous)
                    .strokeBorder(AitvarasTokens.Color.Line.focus, lineWidth: 2)
            }
            .overlay {
                Label("Drop to attach", systemImage: "paperclip")
                    .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.semibold))
            }
            .padding(AitvarasTokens.Space.sm)
            .allowsHitTesting(false)
    }
}
