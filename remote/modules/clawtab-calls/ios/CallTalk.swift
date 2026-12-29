import AVFoundation
import FluidAudio

/// The sound of a call: hears the owner, reads the agent's sentences out, and stops when the owner talks over them.
@MainActor
final class CallTalk {
    var onHeard: (String) -> Void = { _ in }
    var onPhase: (CallCenter.Phase) -> Void = { _ in }
    var onFailure: (String) -> Void = { _ in }
    /// What the microphone hears while muted is not looked at.
    var muted = false

    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let format = AVAudioFormat(standardFormatWithSampleRate: CallSpeech.rate, channels: 1)!
    private var running = false
    private var stopped = false
    private var listening: Task<Void, Never>?
    private var observer: NSObjectProtocol?

    /// Sentences the voice is still making, and the ones handed to the player.
    private var sentences: [Task<[Float], Never>] = []
    private var scheduled: [AVAudioPCMBuffer] = []
    private var making: Task<Void, Never>?
    /// Changes when the player starts over, so what it reports about earlier sound is ignored.
    private var plays = 0
    private var speaking: Bool { !sentences.isEmpty || !scheduled.isEmpty }
    /// Nothing is being said, or will be before the next sentence comes in.
    var silent: Bool { !speaking }

    /// The mode for video calls uses the loudspeaker unless headphones are connected.
    static func configure() throws {
        try AVAudioSession.sharedInstance().setCategory(
            .playAndRecord, mode: .videoChat, options: [.allowBluetoothHFP, .defaultToSpeaker])
    }

    func prepare(_ line: String) {
        Task {
            do { try await CallSpeech.shared.load() } catch { onFailure(error.localizedDescription) }
        }
        say(line)
    }

    /// Reads a sentence after the ones before it. The next one is made while the one before plays.
    func say(_ text: String) {
        guard !stopped, !text.isEmpty else { return }
        let before = sentences.last
        sentences.append(Task {
            _ = await before?.value
            return Task.isCancelled ? [] : await CallSpeech.shared.audio(for: text)
        })
        if running { play() }
    }

    /// Drops everything that was still to be said.
    func quiet() {
        making?.cancel()
        making = nil
        sentences.forEach { $0.cancel() }
        sentences = []
        scheduled = []
        plays += 1
        player.stop()
        if running { player.play() }
    }

    func start() {
        guard !running, !stopped else { return }
        do {
            try startEngine()
        } catch {
            onFailure("The microphone did not start: \(error.localizedDescription)")
            return
        }
        running = true
        play()
        // Headphones that connect or go away change the format, and stop the engine.
        observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.running, !self.engine.isRunning else { return }
                do { try self.startEngine() } catch { self.onFailure(error.localizedDescription) }
            }
        }
    }

    func stop() {
        guard !stopped else { return }
        quiet()
        stopped = true
        if running {
            running = false
            listening?.cancel()
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
        }
        if let observer { NotificationCenter.default.removeObserver(observer) }
        Task { await CallSpeech.shared.unload() }
    }

    private func startEngine() throws {
        engine.stop()
        listening?.cancel()
        let input = engine.inputNode
        input.removeTap(onBus: 0)
        // Takes the agent's own voice out of what the microphone hears.
        if !input.isVoiceProcessingEnabled { try input.setVoiceProcessingEnabled(true) }
        if player.engine == nil {
            engine.attach(player)
            engine.connect(player, to: engine.mainMixerNode, format: format)
        }
        let (chunks, sink) = AsyncStream.makeStream(of: [Float].self)
        input.installTap(onBus: 0, bufferSize: 2048, format: nil, block: Self.tap(into: sink))
        engine.prepare()
        try engine.start()
        // What was cut off when the sound moved to other headphones is said again.
        plays += 1
        player.stop()
        scheduled.forEach(hand)
        player.play()
        listening = Task { await listen(to: chunks) }
    }

    /// Runs on the audio thread. Hands over 256 ms at 16 kHz at a time, which is what the speech detector takes.
    private nonisolated static func tap(into sink: AsyncStream<[Float]>.Continuation) -> AVAudioNodeTapBlock {
        let converter = SampleConverter(rate: 16_000)
        var collected: [Float] = []
        return { buffer, _ in
            collected += converter.samples(buffer)
            while collected.count >= VadManager.chunkSize {
                sink.yield(Array(collected.prefix(VadManager.chunkSize)))
                collected.removeFirst(VadManager.chunkSize)
            }
        }
    }

    private func play() {
        guard making == nil else { return }
        making = Task {
            while let next = sentences.first {
                let samples = await next.value
                guard !Task.isCancelled else { return }
                sentences.removeFirst()
                schedule(samples)
            }
            making = nil
        }
    }

    private func schedule(_ samples: [Float]) {
        let count = AVAudioFrameCount(samples.count)
        guard count > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count) else {
            if silent { onPhase(.listening) }
            return
        }
        buffer.frameLength = count
        samples.withUnsafeBufferPointer { buffer.floatChannelData![0].update(from: $0.baseAddress!, count: samples.count) }
        scheduled.append(buffer)
        onPhase(.speaking)
        hand(buffer)
    }

    private func hand(_ buffer: AVAudioPCMBuffer) {
        let plays = self.plays
        player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { _ in
            Task { @MainActor in
                guard plays == self.plays, !self.scheduled.isEmpty else { return }
                self.scheduled.removeFirst()
                if self.silent { self.onPhase(.listening) }
            }
        }
    }

    // MARK: Hearing

    /// A chunk is 256 ms. A finished sentence ends after two quiet ones. One that sounds unfinished gets two seconds,
    /// because the owner is thinking.
    private static let pause = 2
    private static let longPause = 8
    private static let longest = 60 * 4

    private func listen(to chunks: AsyncStream<[Float]>) async {
        var state = VadStreamState.initial()
        var before: [[Float]] = []
        var spoken: [[Float]] = []
        var loud = 0
        var quiet = 0
        var draft: Task<String?, Never>?
        for await chunk in chunks {
            guard !Task.isCancelled, !stopped else { return }
            guard !muted, let heard = await CallSpeech.shared.voice(in: chunk, state) else {
                if !spoken.isEmpty { player.play() }
                (before, spoken, loud, quiet, draft) = ([], [], 0, 0, nil)
                continue
            }
            state = heard.state
            // What is left of the agent's voice after echo removal is weak, so talking over it has to be clear.
            let over = speaking && spoken.isEmpty
            let speech = heard.probability > (over ? 0.8 : 0.5)
            if spoken.isEmpty {
                before = before.suffix(2) + [chunk]
                loud = speech ? loud + 1 : 0
                guard loud >= (over ? 2 : 1) else { continue }
                spoken = before
                before = []
                quiet = 0
                // Only pauses, so a cough does not lose the rest of the sentence. A reply that comes in now waits too.
                player.pause()
                continue
            }
            spoken.append(chunk)
            if speech {
                quiet = 0
                draft?.cancel()
                draft = nil
                if spoken.count < Self.longest { continue }
            } else {
                quiet += 1
            }
            // Turned into text at the first quiet moment, so it is ready when the pause is long enough.
            if draft == nil {
                let samples = Array(spoken.joined())
                draft = Task { try? await CallSpeech.shared.text(of: samples) }
            }
            guard quiet >= Self.pause || spoken.count >= Self.longest else { continue }
            let text = await draft?.value ?? ""
            if quiet < Self.longPause, spoken.count < Self.longest, Self.unfinished(text) { continue }
            (spoken, loud, quiet, draft) = ([], 0, 0, nil)
            if text.isEmpty {
                player.play()
            } else {
                self.quiet()
                onHeard(text)
            }
        }
    }

    private static func unfinished(_ text: String) -> Bool {
        guard let last = text.last else { return false }
        return !".?!".contains(last) || text.hasSuffix("...")
    }
}
