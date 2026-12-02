// Checks that every SF Symbol named in design/glyphs.json exists on this
// Mac. Material and Lucide names are checked by scripts/build.mjs; SF Symbols
// can only be checked on Apple platforms (make design runs this on macOS).
//
//   swift design/scripts/check-glyphs.swift design/glyphs.json
import AppKit

let url = URL(fileURLWithPath: CommandLine.arguments[1])
guard let root = try? JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any],
      let glyphs = root["glyphs"] as? [[String: String]] else {
    FileHandle.standardError.write("cannot read \(url.path)\n".data(using: .utf8)!)
    exit(1)
}
let missing = glyphs.compactMap { g -> String? in
    guard let sf = g["sf"] else { return "\(g["name"] ?? "?"): no sf" }
    return NSImage(systemSymbolName: sf, accessibilityDescription: nil) == nil ? "\(g["name"]!): \(sf)" : nil
}
if missing.isEmpty {
    print("glyphs: all \(glyphs.count) SF Symbols exist")
} else {
    FileHandle.standardError.write("glyphs: SF Symbols missing on this Mac: \(missing.joined(separator: ", "))\n".data(using: .utf8)!)
    exit(1)
}
