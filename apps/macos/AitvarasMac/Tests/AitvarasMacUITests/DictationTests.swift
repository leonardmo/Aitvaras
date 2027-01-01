import AitvarasCore
import AVFoundation
@testable import AitvarasMacUI
import XCTest

/// Dictation in the composers (composer.md, "Dictation"). Nothing here
/// records: the microphone is a stand-in.
@MainActor
final class DictationTests: XCTestCase {
    private let chat = DraftPlace.chat(id: "c")
    private var core: FakeDictationCore!
    private var microphone: FakeMicrophone!
    private var drafts: Drafts!
    private var dictation: Dictation!
    private var errors: [String] = []
    private let saves = Saves()

    override func setUp() async throws {
        core = FakeDictationCore()
        microphone = FakeMicrophone()
        drafts = Drafts { [saves] _, text, _, _ in try await saves.note(text) }
        dictation = Dictation(core: core, microphone: microphone, drafts: drafts)
        dictation.report = { [weak self] in self?.errors.append("\($0)") }
        show(.ready)
        dictation.shows(chat)
    }

    private func show(_ state: SpeechModelState, _ recordings: [DictationRecording] = []) {
        dictation.apply(DictationView(model: SpeechModel(name: "M", size: 669_000_000, state: state), recordings: recordings))
    }

    private func recording(_ stage: DictationStage, place: DraftPlace? = nil) -> DictationRecording {
        DictationRecording(id: "r1", place: place ?? chat, seconds: 42, stage: stage)
    }

    private func until(_ what: String, seconds: Int = 5, _ holds: () -> Bool) async {
        for _ in 0..<seconds * 100 where !holds() { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(holds(), what)
    }

    private func isRecording(in place: DraftPlace) -> Bool {
        if case .recording = dictation.field(in: place) { true } else { false }
    }

    // MARK: Both endings

    func testTheMicPutsTheTextAtTheCursor() async {
        let draft = drafts[chat]
        draft.text = "Fix the, please"
        draft.selected = NSRange(location: 7, length: 0)
        await dictation.start(in: draft)
        XCTAssertTrue(isRecording(in: chat))
        var spoke = 0
        dictation.speaks = { spoke += 1 }
        microphone.say(Data([1, 2]), [0.5])
        await until("the wave moves") { dictation.levels == [0.5] }
        XCTAssertEqual(spoke, 1)
        dictation.press(in: draft)
        await until("it ends") { core.calls.contains("finish r1 false") }
        XCTAssertEqual(core.calls, ["begin", "append 2", "finish r1 false"])
        XCTAssertTrue(microphone.stopped)
        show(.ready, [recording(.transcribing(send: false))])
        XCTAssertEqual(dictation.field(in: chat), .transcribing(id: "r1"))
        show(.ready, [recording(.text(text: "flaky test", changes: [], send: false))])
        XCTAssertEqual(draft.text, "Fix the flaky test, please")
        XCTAssertEqual(draft.takeCaret(), 18)
        // The same view again adds nothing.
        show(.ready, [recording(.text(text: "flaky test", changes: [], send: false))])
        XCTAssertEqual(draft.text, "Fix the flaky test, please")
        await until("the recording goes") { core.calls.last == "discard r1" }
        XCTAssertEqual(errors, [])
    }

    func testSendGoesToTheChatItWasPressedInWhileAnotherIsOpen() async {
        let draft = drafts[chat]
        draft.text = "Please:"
        await dictation.start(in: draft)
        var sent: [String] = []
        dictation.stop(send: { message, _ in
            sent.append(message)
            return true
        })
        await until("it ends") { core.calls.contains("finish r1 true") }
        dictation.shows(.chat(id: "other"))
        show(.ready, [recording(.text(text: "run the tests", changes: [], send: true))])
        await until("it is sent") { sent == ["Please: run the tests"] }
        await until("the message is gone") { draft.text.isEmpty }
        XCTAssertEqual(drafts[.chat(id: "other")].text, "")
    }

    func testNothingSaidSendsNothing() async {
        let draft = drafts[chat]
        draft.text = "Typed"
        await dictation.start(in: draft)
        dictation.stop(send: { _, _ in
            XCTFail("sent")
            return true
        })
        await until("it ends") { core.calls.contains("finish r1 true") }
        show(.ready, [recording(.text(text: "", changes: [], send: true))])
        XCTAssertEqual(draft.text, "Typed")
        XCTAssertEqual(dictation.note?.text, "Nothing was said.")
        XCTAssertFalse(draft.sending)
    }

    func testDiscardingLeavesTheMessage() async {
        let draft = drafts[chat]
        draft.text = "Typed"
        await dictation.start(in: draft)
        dictation.discard(in: chat)
        XCTAssertEqual(dictation.field(in: chat), .text)
        await until("it goes") { core.calls.last == "discard r1" }
        XCTAssertTrue(microphone.stopped)
        XCTAssertEqual(draft.text, "Typed")
    }

    /// The text of a new chat's recording follows the message into the chat.
    func testTheTextFollowsAMovedMessage() async {
        let draft = drafts[.newChat(project: nil)]
        dictation.shows(draft.place)
        await dictation.start(in: draft)
        dictation.press(in: draft)
        await until("it ends") { core.calls.contains("finish r1 false") }
        drafts.move(draft, to: chat)
        let place = DraftPlace.newChat(project: nil)
        show(.ready, [recording(.transcribing(send: false), place: place)])
        XCTAssertEqual(dictation.field(in: chat), .transcribing(id: "r1"))
        XCTAssertEqual(dictation.field(in: place), .text)
        show(.ready, [recording(.text(text: "Hello", changes: [], send: false), place: place)])
        XCTAssertEqual(drafts[chat].text, "Hello")
    }

    /// The whole way with the real engine and model, by hand only
    /// (docs/TESTING.md): sound in the microphone's place, text in the message.
    /// `AITVARAS_LIVE_DICTATE`, `AITVARAS_LIVE_MODEL` (called
    /// `<its SHA-256>.gguf`) and `AITVARAS_LIVE_SOUND` (a sound file).
    func testTheRealEngineWritesIntoTheMessage() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let engine = environment["AITVARAS_LIVE_DICTATE"], let model = environment["AITVARAS_LIVE_MODEL"],
              let sound = environment["AITVARAS_LIVE_SOUND"]
        else { throw XCTSkip("needs the engine, the model and a sound file") }
        let state = FileManager.default.temporaryDirectory.appending(path: "dictation-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        let models = state.appending(path: "dictation/model")
        try FileManager.default.createDirectory(at: models, withIntermediateDirectories: true)
        try FileManager.default.copyItem(
            at: URL(filePath: model), to: models.appending(path: URL(filePath: model).lastPathComponent))
        let notifier = MacNotifier(enabled: false)
        let core = try AitvarasCore.open(
            options: CoreOptions(
                dbPath: state.appending(path: "a.sqlite").path, frameMs: nil, agentsEnabled: false,
                speechEngine: engine),
            notifications: notifier)
        let session = AppSession(core: core, notifier: notifier, microphone: microphone)
        // Nothing is downloaded: the whole file is there.
        session.dictation.download()
        await until("the model is ready", seconds: 60) { session.dictation.view?.model?.state == SpeechModelState.ready }

        let draft = session.drafts[.newChat(project: nil)]
        session.dictation.shows(draft.place)
        draft.text = "Typed before."
        await session.dictation.start(in: draft)
        let file = try AVAudioFile(forReading: URL(filePath: sound))
        let converter = try XCTUnwrap(SoundConverter(from: file.processingFormat))
        while file.framePosition < file.length {
            let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 4096))
            try file.read(into: buffer)
            let (data, levels) = try XCTUnwrap(converter.convert(buffer))
            microphone.say(data, levels)
        }
        session.dictation.press(in: draft)
        let stopped = ContinuousClock.now
        await until("the text is there", seconds: 60) { draft.text != "Typed before." }
        print("text after \(ContinuousClock.now - stopped): \(draft.text)")
        XCTAssertTrue(draft.text.hasPrefix("Typed before. "))
        await until("the sound is gone") {
            (try? FileManager.default.contentsOfDirectory(atPath: state.appending(path: "dictation/recordings").path))?.isEmpty == true
        }
        await session.close()
    }

    // MARK: Nothing said is lost

    func testTheSoundGoesOnlyOnceItsTextIsSaved() async {
        let draft = drafts[chat]
        await dictation.start(in: draft)
        dictation.press(in: draft)
        await until("it ends") { core.calls.contains("finish r1 false") }
        saves.hold = true
        show(.ready, [recording(.text(text: "said", changes: [], send: false))])
        XCTAssertEqual(draft.text, "said")
        await until("the message is being saved") { saves.waiting }
        XCTAssertFalse(core.calls.contains("discard r1"))
        // The user goes on writing meanwhile.
        draft.text += " and typed"
        saves.hold = false
        await until("the recording goes") { core.calls.contains("discard r1") }
        XCTAssertEqual(saves.texts, ["said"])
        await drafts.close()
        XCTAssertEqual(saves.texts, ["said", "said and typed"])
    }

    /// As for a subchat of a chat on a local model: saving picks the model.
    func testTheSoundGoesAlsoWhenSavingChangesTheMessage() async {
        drafts.kept = { draft in
            draft.choose(.mode(.ask), on: .mac, onPi: false)
            return draft.pick
        }
        show(.ready, [recording(.text(text: "said", changes: [], send: false))])
        await until("the recording goes") { core.calls.contains("discard r1") }
    }

    /// The recording the user threw away doesn't come back.
    func testQuittingWaitsForWhatWasDiscarded() async {
        await dictation.start(in: drafts[chat])
        microphone.stopsSlowly = true
        dictation.discard(in: chat)
        await dictation.close()
        XCTAssertEqual(core.calls, ["begin", "discard r1"])
    }

    /// Return while macOS asks for the microphone.
    func testSendBeforeItListensSendsWhatIsWritten() async {
        let draft = drafts[chat]
        draft.text = "Typed"
        microphone.asks = true
        dictation.press(in: draft)
        await until("macOS asks") { microphone.asked == 1 }
        var sent: [String] = []
        dictation.stop(send: { message, _ in
            sent.append(message)
            return true
        })
        await until("it is sent") { sent == ["Typed"] && draft.text.isEmpty }
        microphone.asks = false
        try? await Task.sleep(for: .milliseconds(30))
        XCTAssertNil(dictation.running)
        XCTAssertEqual(core.calls, [])
    }

    func testSendBeforeItListensSendsNoEmptyMessage() async {
        microphone.asks = true
        dictation.press(in: drafts[chat])
        await until("macOS asks") { microphone.asked == 1 }
        dictation.stop(send: { _, _ in
            XCTFail("sent")
            return true
        })
        XCTAssertFalse(drafts[chat].sending)
        microphone.asks = false
        try? await Task.sleep(for: .milliseconds(30))
    }

    /// The clock stands while macOS asks: nothing is recorded yet.
    func testTheClockStartsWhenItListens() async throws {
        microphone.asks = true
        dictation.press(in: drafts[chat])
        await until("macOS asks") { microphone.asked == 1 }
        XCTAssertEqual(dictation.field(in: chat), .recording(since: nil))
        let answered = Date.now
        microphone.asks = false
        await until("it listens") { dictation.running?.began != nil }
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(dictation.running?.began), answered)
    }

    /// Also one that was already becoming text.
    func testQuittingWaitsForADiscardedTranscription() async {
        core.discardsSlowly = true
        show(.ready, [recording(.transcribing(send: false))])
        dictation.discard(in: chat)
        await dictation.close()
        XCTAssertEqual(core.calls, ["discard r1"])
    }

    /// The new chat took the message while it was being saved.
    func testTheSoundStaysWhenTheMovedMessageCannotBeSaved() async {
        let new = drafts[.newChat(project: nil)]
        saves.hold = true
        show(.ready, [recording(.text(text: "said", changes: [], send: false), place: new.place)])
        await until("the message is being saved") { saves.waiting }
        drafts.move(new, to: chat)
        saves.failsAfter = 1
        saves.hold = false
        await until("both were tried") { saves.tries >= 2 }
        await dictation.close()
        XCTAssertEqual(drafts[chat].text, "said")
        XCTAssertFalse(core.calls.contains("discard r1"))
    }

    func testTheSoundStaysWhenItsTextCannotBeSaved() async {
        saves.fails = true
        show(.ready, [recording(.text(text: "said", changes: [], send: false))])
        await until("it was tried") { saves.tries == 1 }
        await drafts.close()
        await dictation.close()
        XCTAssertEqual(drafts[chat].text, "said")
        XCTAssertFalse(core.calls.contains("discard r1"))
    }

    /// ⌘Q while it becomes text: the drafts are saved for the last time, so
    /// the text stays with the core, and the recording is there next time.
    func testATextThatComesWhileTheAppQuitsKeepsItsSound() async {
        let draft = drafts[chat]
        await dictation.start(in: draft)
        dictation.press(in: draft)
        await until("it ends") { core.calls.contains("finish r1 false") }
        await dictation.close()
        await drafts.close()
        show(.ready, [recording(.text(text: "said", changes: [], send: false))])
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(draft.text, "")
        XCTAssertFalse(core.calls.contains("discard r1"))
        await dictation.start(in: draft)
        XCTAssertNil(dictation.running)
    }

    // MARK: One after the other

    /// The mic, ✕ and the mic again while macOS asks for the microphone.
    func testPressesWhileMacOSAsksMakeOneRecording() async {
        let draft = drafts[chat]
        let other = drafts[.chat(id: "other")]
        microphone.asks = true
        dictation.press(in: draft)
        await until("macOS asks") { microphone.asked == 1 }
        dictation.discard(in: chat)
        XCTAssertNil(dictation.running)
        dictation.shows(other.place)
        dictation.press(in: other)
        await until("it waits") { isRecording(in: other.place) }
        microphone.asks = false
        await until("it records") { dictation.running?.id != nil }
        XCTAssertEqual(core.calls, ["begin"])
        dictation.press(in: other)
        await until("it ends") { core.calls.last == "finish r1 false" }
        show(.ready, [recording(.text(text: "hello", changes: [], send: false), place: other.place)])
        XCTAssertEqual(other.text, "hello")
        XCTAssertEqual(draft.text, "")
        XCTAssertEqual(errors, [])
    }

    /// The end of a discarded recording never stops the next one.
    func testTheNextRecordingWaitsForTheEndOfTheLast() async {
        let draft = drafts[chat]
        await dictation.start(in: draft)
        microphone.stopsSlowly = true
        dictation.discard(in: chat)
        await dictation.start(in: draft)
        XCTAssertEqual(core.calls, ["begin", "discard r1", "begin"])
        XCTAssertTrue(isRecording(in: chat))
        XCTAssertTrue(microphone.listens)
    }

    /// Send right after the end would send the message without what was said.
    func testNothingCanBeSentBetweenTheEndAndTheText() async {
        let draft = drafts[chat]
        await dictation.start(in: draft)
        show(.ready, [recording(.recording)])
        dictation.press(in: draft)
        XCTAssertEqual(dictation.field(in: chat), .transcribing(id: "r1"))
        await until("it ends") { core.calls.contains("finish r1 false") && dictation.running == nil }
        XCTAssertEqual(dictation.field(in: chat), .transcribing(id: "r1"), "the core hasn't said it yet")
        show(.ready, [recording(.failed(problem: .failed))])
        XCTAssertEqual(dictation.field(in: chat), .text)
    }

    func testDiscardingRightAfterTheEnd() async {
        let draft = drafts[chat]
        await dictation.start(in: draft)
        microphone.stopsSlowly = true
        dictation.press(in: draft)
        dictation.discard(in: chat)
        await until("it goes") { core.calls.last == "discard r1" }
        XCTAssertEqual(core.calls, ["begin", "discard r1"])
        XCTAssertEqual(dictation.field(in: chat), .text)
        XCTAssertNil(dictation.running)
        XCTAssertEqual(errors, [])
    }

    // MARK: What goes wrong

    func testLeavingTheChatEndsTheRecording() async {
        await dictation.start(in: drafts[chat])
        dictation.shows(nil)
        await until("it ends") { core.calls.contains("finish r1 false") }
        XCTAssertTrue(microphone.stopped)
    }

    func testARefusedMicrophoneRecordsNothing() async {
        microphone.allowed = false
        await dictation.start(in: drafts[chat])
        XCTAssertEqual(dictation.note?.kind, .microphoneSettings)
        XCTAssertEqual(dictation.field(in: chat), .text)
        XCTAssertEqual(core.calls, [])
    }

    func testAMissingMicrophoneSaysSo() async {
        microphone.problem = .missing
        await dictation.start(in: drafts[chat])
        XCTAssertEqual(dictation.note?.text, "No microphone found.")
        await until("it is kept") { core.calls == ["begin", "interrupt r1"] }
        XCTAssertEqual(errors, [])
    }

    func testAMicrophoneThatGoesAwayKeepsTheRecording() async {
        await dictation.start(in: drafts[chat])
        microphone.say(Data([1, 2]), [1])
        microphone.end(.silent)
        await until("it is kept") { core.calls.last == "interrupt r1" }
        XCTAssertEqual(core.calls, ["begin", "append 2", "interrupt r1"])
        show(.ready, [recording(.failed(problem: .interrupted))])
        XCTAssertEqual(dictation.failed(in: chat)?.id, "r1")
        XCTAssertNil(dictation.failed(in: .chat(id: "other")))
    }

    func testAFullDiskEndsItAndKeepsWhatThereIs() async {
        core.appendFails = true
        await dictation.start(in: drafts[chat])
        microphone.say(Data([1, 2]), [1])
        await until("it is kept") { core.calls.last == "interrupt r1" }
        XCTAssertEqual(errors.count, 1)
        XCTAssertTrue(microphone.stopped)
    }

    func testTheLongestRecordingEndsByItself() async {
        core.goesOn = false
        await dictation.start(in: drafts[chat])
        microphone.say(Data([1, 2]), [1])
        await until("it ends") { core.calls.contains("finish r1 false") }
    }

    func testQuittingLeavesTheRecordingWithTheCore() async {
        await dictation.start(in: drafts[chat])
        microphone.say(Data([1, 2]), [1])
        await dictation.close()
        XCTAssertTrue(microphone.stopped)
        XCTAssertEqual(core.calls, ["begin", "append 2"])
    }

    // MARK: The model

    func testTheFirstPressAsksBeforeItDownloads() async {
        show(.missing)
        dictation.press(in: drafts[chat])
        XCTAssertEqual(dictation.asksToDownload, chat)
        XCTAssertEqual(core.calls, [])
        show(.downloading(done: 1))
        dictation.press(in: drafts[chat])
        XCTAssertEqual(core.calls, [])
        show(.ready)
        XCTAssertEqual(dictation.note?.text, "You can dictate now.")
    }

    func testACopyWithoutTheEngineHasNoMic() {
        dictation.apply(DictationView(model: nil, recordings: []))
        XCTAssertFalse(dictation.isThere)
        dictation.press(in: drafts[chat])
        XCTAssertNil(dictation.asksToDownload)
    }

    func testTheWords() {
        let model = { SpeechModel(name: "M", size: 668_757_119, state: $0) }
        XCTAssertEqual(DictationWords.download(model(.downloading(done: 210_000_000))), "Speech model: 210 of 669 MB")
        XCTAssertNil(DictationWords.download(model(.ready)))
        XCTAssertEqual(
            DictationWords.failure(.closed, seconds: 42), "Aitvaras closed before this recording was text (0:42).")
    }

    // MARK: Text and sound

    func testRecordingsStayOutOfBackups() throws {
        let state = FileManager.default.temporaryDirectory.appendingPathComponent("aitvaras-dictation-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        Dictation.keepOutOfBackups(state)
        let folder = state.appendingPathComponent("dictation")
        XCTAssertEqual(try folder.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        XCTAssertEqual(
            try FileManager.default.attributesOfItem(atPath: folder.path)[.posixPermissions] as? Int, 0o700)
    }

    func testInsertedTextKeepsWhatIsThere() {
        let draft = Draft(chat)
        draft.insert("Hello.")
        XCTAssertEqual(draft.text, "Hello.")
        draft.insert("Again.")
        XCTAssertEqual(draft.text, "Hello. Again.")
        draft.selected = NSRange(location: 0, length: 6)
        draft.insert("Bye")
        XCTAssertEqual(draft.text, "Bye Again.")
        // An emoji is two units; a selection past the end is the end.
        draft.text = "👍"
        draft.selected = NSRange(location: 40, length: 0)
        draft.insert("ok")
        XCTAssertEqual(draft.text, "👍 ok")
        XCTAssertEqual(draft.takeCaret(), 5)
        XCTAssertNil(draft.takeCaret())
    }

    func testTheWaveShowsTheLatest() {
        XCTAssertEqual(SoundWave.shown([1, 0.5], bars: 3, still: false), [0, 1, 0.5])
        XCTAssertEqual(SoundWave.shown([1, 0.5, 0.2], bars: 2, still: false), [0.5, 0.2])
        XCTAssertEqual(SoundWave.shown([1, 0.5], bars: 6, still: true), [0.5, 0, 0, 0, 0, 0.5])
        XCTAssertEqual(SoundWave.shown([1], bars: 0, still: true), [])
    }

    /// A stereo 48 kHz tone arrives as 16 kHz mono of the same length and
    /// pitch.
    func testSoundIsConverted() throws {
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2))
        let converter = try XCTUnwrap(SoundConverter(from: format))
        var sound = Data()
        for part in 0..<10 {
            let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 4800))
            buffer.frameLength = 4800
            for channel in 0..<2 {
                let samples = try XCTUnwrap(buffer.floatChannelData)[channel]
                for frame in 0..<4800 {
                    samples[frame] = 0.5 * sin(2 * .pi * 440 * Float(part * 4800 + frame) / 48_000)
                }
            }
            sound += try XCTUnwrap(converter.convert(buffer)).0
        }
        let samples = sound.withUnsafeBytes { Array($0.bindMemory(to: Int16.self)) }
        // The filter keeps the last few milliseconds; `tail` is longer.
        XCTAssertEqual(Double(samples.count), 16_000, accuracy: 400)
        let crossings = zip(samples, samples.dropFirst()).filter { $0 < 0 && $1 >= 0 }.count
        XCTAssertEqual(Double(crossings) / Double(samples.count) * 16_000, 440, accuracy: 4)
        samples.withUnsafeBufferPointer { XCTAssertGreaterThan(SoundConverter.levels($0)[5], 0.9) }
        [Int16](repeating: 0, count: 800).withUnsafeBufferPointer { XCTAssertEqual(SoundConverter.levels($0), [0]) }
    }

    /// The microphone can be on any input of an interface.
    func testEveryChannelIsHeard() throws {
        let stereo = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2))
        let interleaved = try XCTUnwrap(AVAudioFormat(
            commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 2, interleaved: true))
        let layout = try XCTUnwrap(AVAudioChannelLayout(layoutTag: kAudioChannelLayoutTag_DiscreteInOrder | 4))
        let four = AVAudioFormat(standardFormatWithSampleRate: 48_000, channelLayout: layout)
        for format in [stereo, interleaved, four] {
            for channel in 0..<Int(format.channelCount) {
                let converter = try XCTUnwrap(SoundConverter(from: format))
                let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 9600))
                buffer.frameLength = 9600
                let samples = try XCTUnwrap(buffer.floatChannelData)
                for frame in 0..<9600 {
                    for other in 0..<Int(format.channelCount) {
                        samples[other][frame * buffer.stride] =
                            other == channel ? 0.5 * sin(2 * .pi * 440 * Float(frame) / 48_000) : 0
                    }
                }
                let levels = try XCTUnwrap(converter.convert(buffer)).1
                XCTAssertGreaterThan(try XCTUnwrap(levels.dropFirst().first), 0.95, "\(format), channel \(channel)")
            }
        }
    }
}

/// Notes what it is asked for. `append` comes from another thread.
private final class FakeDictationCore: DictationCore, @unchecked Sendable {
    private let lock = NSLock()
    private var noted: [String] = []
    var appendFails = false
    var discardsSlowly = false
    var goesOn = true

    var calls: [String] { lock.withLock { noted } }
    private func note(_ call: String) { lock.withLock { noted.append(call) } }

    func beginDictation(place: DraftPlace) async throws -> String {
        note("begin")
        return "r1"
    }

    func appendDictation(id: String, sound: Data) throws -> Bool {
        if appendFails { throw CocoaError(.fileWriteOutOfSpace) }
        note("append \(sound.count)")
        return goesOn
    }

    func finishDictation(id: String, send: Bool) async throws { note("finish \(id) \(send)") }
    func interruptDictation(id: String) async throws { note("interrupt \(id)") }
    func retryDictation(id: String) async throws { note("retry \(id)") }
    func discardDictation(id: String) async throws {
        if discardsSlowly { try? await Task.sleep(for: .milliseconds(50)) }
        note("discard \(id)")
    }
    func downloadSpeechModel() async throws { note("download") }
    func pauseSpeechModel() async throws { note("pause") }
    func removeSpeechModel() async throws { note("remove") }
}

final class FakeMicrophone: Microphone, @unchecked Sendable {
    var allowed = true
    var problem: MicrophoneProblem?
    private(set) var stopped = false
    private(set) var listens = false
    /// macOS's question stays open.
    var asks = false
    private(set) var asked = 0
    var stopsSlowly = false
    private var sound: (@Sendable (Data, [Float]) -> Void)?
    private var ended: (@Sendable (MicrophoneProblem) -> Void)?

    func isAllowed() async -> Bool {
        asked += 1
        while asks { try? await Task.sleep(for: .milliseconds(5)) }
        return allowed
    }

    func start(
        sound: @escaping @Sendable (Data, [Float]) -> Void, ended: @escaping @Sendable (MicrophoneProblem) -> Void
    ) async throws {
        if let problem { throw problem }
        (self.sound, self.ended) = (sound, ended)
        listens = true
    }

    func stop() async {
        if stopsSlowly { try? await Task.sleep(for: .milliseconds(50)) }
        (stopped, listens) = (true, false)
    }

    func say(_ data: Data, _ levels: [Float]) { sound?(data, levels) }
    func end(_ problem: MicrophoneProblem) { ended?(problem) }
}

/// The saved messages, which can take their time or fail.
private final class Saves: @unchecked Sendable {
    var hold = false
    var fails = false
    /// Saves that work before they fail.
    var failsAfter = Int.max
    private(set) var texts: [String] = []
    private(set) var tries = 0
    private(set) var waiting = false

    func note(_ text: String) async throws {
        while hold {
            waiting = true
            try? await Task.sleep(for: .milliseconds(5))
        }
        tries += 1
        if fails || tries > failsAfter { throw CocoaError(.fileWriteOutOfSpace) }
        texts.append(text)
    }
}
