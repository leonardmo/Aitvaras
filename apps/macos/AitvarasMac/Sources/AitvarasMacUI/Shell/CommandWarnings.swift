import AitvarasTokens
import SwiftUI

/// What a command deserves a second look for (D30), in one line. The core
/// finds and words the warnings; the app only shows them.
enum CommandWarnings {
    static let color = AitvarasTokens.Color.State.needsYou

    static func line(_ warnings: [String]) -> String? {
        warnings.isEmpty ? nil : "⚠ " + warnings.joined(separator: " · ")
    }
}
