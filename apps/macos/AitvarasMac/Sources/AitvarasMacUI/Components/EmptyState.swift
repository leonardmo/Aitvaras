import AitvarasTokens
import SwiftUI

/// An empty page (settings-and-empty-states.md, "Empty states"): centered,
/// the dragon, a title, one sentence, at most one primary action.
struct EmptyState: View {
    let title: String
    var text = ""
    var look: DragonMark.Look = .ember
    var action: (title: String, run: () -> Void)?

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.md) {
            DragonMark(size: 64, look: look)
            Text(title)
                .font(.aitvaras(.title3, weight: .semibold))
                .multilineTextAlignment(.center)
            if !text.isEmpty {
                Text(text)
                    .font(.aitvaras(.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)
            }
            if let action {
                Button(action.title, action: action.run)
                    .buttonStyle(.aitvaras(.primary))
                    .padding(.top, AitvarasTokens.Space.xs)
            }
        }
        .padding(AitvarasTokens.Space.s2xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
