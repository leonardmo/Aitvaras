import AitvarasTokens
import SwiftUI

/// How full a chat's context is: a 44 pt pill that fills from the left.
struct ContextPill: View {
    /// 0 to 1.
    let used: Double

    var body: some View {
        Image(systemName: "text.alignleft")
            .font(.system(size: AitvarasTokens.Text.footnote))
            .frame(width: 44, height: AitvarasTokens.Control.heightMd)
            .background(alignment: .leading) {
                LinearGradient(
                    colors: [
                        AitvarasTokens.Palette.Dusk.light.opacity(0.45),
                        AitvarasTokens.Palette.Dusk.violet.opacity(0.45),
                    ], startPoint: .leading, endPoint: .trailing)
                    .frame(width: 44 * min(max(used, 0), 1))
            }
            .background(AitvarasTokens.Color.Fill.secondary)
            .overlay {
                LinearGradient(
                    stops: [.init(color: AitvarasTokens.Color.Surface.gloss, location: 0), .init(color: .clear, location: 0.55)],
                    startPoint: .top, endPoint: .bottom)
            }
            .clipShape(.capsule)
    }
}
