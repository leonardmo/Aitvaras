import AitvarasTokens
import SwiftUI

/// The type roles of design/tokens/type.tokens.json: a size and a weight,
/// always the system font. Use these instead of literal sizes or the
/// system text styles (whose sizes differ from the tokens on the Mac).
enum TypeRole {
    case caption, footnote, body, headline, title3, title2, title1

    var size: CGFloat {
        switch self {
        case .caption: AitvarasTokens.Text.caption
        case .footnote: AitvarasTokens.Text.footnote
        case .body: AitvarasTokens.Text.body
        case .headline: AitvarasTokens.Text.headline
        case .title3: AitvarasTokens.Text.title3
        case .title2: AitvarasTokens.Text.title2
        case .title1: AitvarasTokens.Text.title1
        }
    }
}

enum TypeWeight {
    case regular, medium, semibold, bold

    var weight: Font.Weight {
        switch self {
        case .regular: AitvarasTokens.FontWeight.regular
        case .medium: AitvarasTokens.FontWeight.medium
        case .semibold: AitvarasTokens.FontWeight.semibold
        case .bold: AitvarasTokens.FontWeight.bold
        }
    }
}

extension Font {
    /// A type role in the system font; `mono` for code and paths.
    static func aitvaras(_ role: TypeRole, weight: TypeWeight = .regular, mono: Bool = false) -> Font {
        .system(size: role.size, weight: weight.weight, design: mono ? .monospaced : .default)
    }
}
