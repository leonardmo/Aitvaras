import AVFoundation

/// Where dictation gets its sound. Tests bring their own: nothing in a test
/// ever records.
protocol Microphone: Sendable {
    /// Asks the user the first time; later it only says what they chose.
    func isAllowed() async -> Bool
    /// Returns once it listens. `sound` gets 16-bit little-endian samples,
    /// one channel, 16,000 a second, with how loud each twentieth of a second
    /// was (0 to 1). `ended` is called at most once, when it stops by itself.
    func start(
        sound: @escaping @Sendable (Data, [Float]) -> Void, ended: @escaping @Sendable (MicrophoneProblem) -> Void
    ) async throws
    /// After this neither is called again.
    func stop() async
}

enum MicrophoneProblem: Error, Equatable {
    case notAllowed, missing
    /// It listens, but nothing comes.
    case silent
}

/// The Mac's own microphone, the one chosen in System Settings.
final class SystemMicrophone: Microphone, @unchecked Sendable {
    /// Everything below is only touched here: starting takes a moment, and
    /// changes of the device arrive on any thread.
    private let queue = DispatchQueue(label: "app.aitvaras.microphone", qos: .userInitiated)
    private var engine: AVAudioEngine?
    private var observer: NSObjectProtocol?
    private var sound: (@Sendable (Data, [Float]) -> Void)?
    private var ended: (@Sendable (MicrophoneProblem) -> Void)?
    /// Counts the starts, so a watch for an earlier one does nothing.
    private var run = 0
    private var heard = false
    private var triedAgain = false

    /// With nothing by then it is started once more, then given up.
    static let patience = DispatchTimeInterval.seconds(2)
    /// The end of the last word is still on its way when the user stops.
    static let tail = Duration.milliseconds(150)

    func isAllowed() async -> Bool { await AVCaptureDevice.requestAccess(for: .audio) }

    func start(
        sound: @escaping @Sendable (Data, [Float]) -> Void, ended: @escaping @Sendable (MicrophoneProblem) -> Void
    ) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
            queue.async { [self] in
                (self.sound, self.ended, triedAgain) = (sound, ended, false)
                done.resume(with: Result { try listen() })
            }
        }
    }

    func stop() async {
        try? await Task.sleep(for: Self.tail)
        await withCheckedContinuation { done in
            queue.async { [self] in
                (sound, ended) = (nil, nil)
                silence()
                done.resume()
            }
        }
    }

    private func listen() throws {
        silence()
        run += 1
        heard = false
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0, let converter = SoundConverter(from: format) else {
            throw MicrophoneProblem.missing
        }
        let current = run
        input.installTap(onBus: 0, bufferSize: AVAudioFrameCount(format.sampleRate / 10), format: format) {
            @Sendable [weak self] buffer, _ in
            // The buffer is the engine's again after this.
            guard let (data, levels) = converter.convert(buffer), !data.isEmpty, let self else { return }
            queue.async { self.deliver(data, levels, from: current) }
        }
        do { try engine.start() } catch {
            input.removeTap(onBus: 0)
            throw MicrophoneProblem.missing
        }
        self.engine = engine
        // Headphones came or went: the engine stopped, and the format is
        // another one.
        observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
        ) { @Sendable [weak self] _ in
            guard let self else { return }
            queue.async { self.again(after: current) }
        }
        queue.asyncAfter(deadline: .now() + Self.patience) { [weak self] in self?.look(at: current) }
    }

    private func deliver(_ data: Data, _ levels: [Float], from run: Int) {
        guard run == self.run else { return }
        heard = true
        sound?(data, levels)
    }

    private func look(at run: Int) {
        guard run == self.run, engine != nil, !heard else { return }
        guard !triedAgain else { return end(.silent) }
        triedAgain = true
        again(after: run)
    }

    private func again(after run: Int) {
        guard run == self.run, engine != nil else { return }
        do { try listen() } catch { end(.missing) }
    }

    private func end(_ problem: MicrophoneProblem) {
        let ended = ended
        (sound, self.ended) = (nil, nil)
        silence()
        ended?(problem)
    }

    private func silence() {
        if let observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        run += 1
    }
}

/// From whatever the microphone gives to what the core takes. Used by one
/// thread at a time.
final class SoundConverter: @unchecked Sendable {
    static let rate = 16_000.0
    /// Samples a bar of the sound wave stands for.
    static let bar = 800
    /// An input without a microphone is quieter than this (-60 dB).
    static let nothing: Float = 0.001

    private let converter: AVAudioConverter
    private let format: AVAudioFormat
    /// The input with its channels in one.
    private let single: AVAudioFormat
    private let ratio: Double
    /// Inputs that had sound. One without a microphone doesn't make the
    /// others quieter.
    private var used: Set<Int> = []

    init?(from input: AVAudioFormat) {
        guard input.commonFormat == .pcmFormatFloat32,
              let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Self.rate, channels: 1, interleaved: true),
              let single = AVAudioFormat(standardFormatWithSampleRate: input.sampleRate, channels: 1),
              let converter = AVAudioConverter(from: single, to: format)
        else { return nil }
        (self.converter, self.format, self.single, ratio) = (converter, format, single, Self.rate / input.sampleRate)
    }

    /// Every channel counts: a microphone may be on any input of an
    /// interface, and the system's converter leaves some out.
    private func mixed(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        guard let output = AVAudioPCMBuffer(pcmFormat: single, frameCapacity: buffer.frameCapacity),
              let from = buffer.floatChannelData, let to = output.floatChannelData?[0]
        else { return nil }
        let (channels, frames) = (Int(buffer.format.channelCount), Int(buffer.frameLength))
        output.frameLength = buffer.frameLength
        for channel in 0..<channels where !used.contains(channel) {
            if (0..<frames).contains(where: { abs(from[channel][$0 * buffer.stride]) > Self.nothing }) { used.insert(channel) }
        }
        let share = Float(max(1, used.count))
        for frame in 0..<frames {
            var sum: Float = 0
            for channel in 0..<channels { sum += from[channel][frame * buffer.stride] }
            to[frame] = sum / share
        }
        return output
    }

    func convert(_ buffer: AVAudioPCMBuffer) -> (Data, [Float])? {
        let room = AVAudioFrameCount((Double(buffer.frameLength) * ratio).rounded(.up)) + 64
        guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: room), let mixed = mixed(buffer)
        else { return nil }
        nonisolated(unsafe) var given = false
        nonisolated(unsafe) let input = mixed
        var error: NSError?
        converter.convert(to: output, error: &error) { _, status in
            // Kept open: the next buffer goes on where this one ends.
            status.pointee = given ? .noDataNow : .haveData
            defer { given = true }
            return given ? nil : input
        }
        guard error == nil, let samples = output.int16ChannelData?[0] else { return nil }
        let all = UnsafeBufferPointer(start: samples, count: Int(output.frameLength))
        return (Data(buffer: all), Self.levels(all))
    }

    /// How loud each twentieth of a second is, on a scale the ear knows:
    /// 0 is a quiet room (-50 dB), 1 a loud voice (-10 dB).
    static func levels(_ samples: UnsafeBufferPointer<Int16>) -> [Float] {
        stride(from: 0, to: samples.count, by: bar).map { start in
            let part = samples[start..<min(start + bar, samples.count)]
            let power = part.reduce(0.0) { $0 + pow(Double($1) / 32768, 2) } / Double(part.count)
            let decibels = 10 * log10(max(power, 1e-10))
            return Float(min(1, max(0, (decibels + 50) / 40)))
        }
    }
}
