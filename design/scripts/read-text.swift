// Prints the text that macOS text recognition (Vision) reads in each image,
// one line per recognized line. design/scripts/references.mjs pipes it into
// scripts/check-privacy.sh --text, so a reference screenshot can't show
// private text.
//
//   swift design/scripts/read-text.swift <image>...
import Foundation
import Vision

for path in CommandLine.arguments.dropFirst() {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    let handler = VNImageRequestHandler(url: URL(fileURLWithPath: path))
    do {
        try handler.perform([request])
    } catch {
        FileHandle.standardError.write("cannot read \(path): \(error)\n".data(using: .utf8)!)
        exit(1)
    }
    for observation in request.results ?? [] {
        if let line = observation.topCandidates(1).first?.string { print(line) }
    }
}
