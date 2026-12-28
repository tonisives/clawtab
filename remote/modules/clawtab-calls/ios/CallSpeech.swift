import AVFoundation
import FluidAudio

/// Speech to text and the voice, both on the phone's Neural Engine, which works while the phone is locked.
actor CallSpeech {
    static let shared = CallSpeech()

    /// What the voice plays at.
    static let rate = 24_000.0

    private static let folder = URL.applicationSupportDirectory.appending(path: "clawtab-calls")
    private static var complete: URL { folder.appending(path: "complete") }
    static var installed: Bool { FileManager.default.fileExists(atPath: complete.path) }

    /// Set while the voice is made and removed after. Core ML can stop the whole app there, so after two such ends in a
    /// row calls use the voice that comes with iOS.
    private static let crashKey = "clawtabCallsVoiceRuns"

    private let pipeline = CoherePipeline()
    private var cohere: CoherePipeline.LoadedModels?
    private var vad: VadManager?
    private var kokoro: KokoroAneManager?
    private var voiceLoad: Task<Void, Never>?
    private var earsLoad: Task<Void, Error>?

    /// Downloads what is missing and runs everything once, so iOS prepares the models now and not in the first call.
    func install(progress: @escaping @Sendable (Double) -> Void) async throws {
        try FileManager.default.createDirectory(at: Self.folder, withIntermediateDirectories: true)
        var folder = Self.folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        // The hub counts a download as the first half, before models are compiled.
        try await ModelHub.download(.cohereTranscribe2NanoCoreml, to: Self.folder, variant: "base") {
            progress(min($0.fractionCompleted * 2, 1) * 0.7)
        }
        progress(0.7)
        try await loadKokoro()
        progress(0.9)
        _ = await audio(for: "Calls are ready.")
        _ = try await text(of: [Float](repeating: 0, count: 16_000))
        try Data().write(to: Self.complete)
        progress(1)
    }

    /// The voice comes first, because it speaks first.
    func load() async throws {
        await loadVoice()
        try await loadEars()
    }

    /// Between calls the models would only take memory.
    func unload() {
        (kokoro, cohere, vad, voiceLoad, earsLoad) = (nil, nil, nil, nil, nil)
    }

    private func loadVoice() async {
        if voiceLoad == nil {
            voiceLoad = Task {
                do { try await loadKokoro() } catch { NSLog("[calls] voice: %@", error.localizedDescription) }
            }
        }
        await voiceLoad?.value
    }

    private func loadKokoro() async throws {
        guard kokoro == nil, UserDefaults.standard.integer(forKey: Self.crashKey) < 2 else { return }
        let voice = KokoroAneManager(
            variant: .english, defaultVoice: "af_heart", directory: Self.folder, computeUnits: .aneTailCpu)
        try await voice.initialize(prewarm: .stages)
        kokoro = voice
    }

    private func loadEars() async throws {
        let task = earsLoad ?? Task {
            vad = try await VadManager(config: VadConfig(computeUnits: .cpuOnly), modelDirectory: Self.folder)
            let models = Self.folder.appending(path: Repo.cohereTranscribe2NanoCoreml.folderName)
            cohere = try await CoherePipeline.loadModels(
                encoderDir: models, decoderDir: models, vocabDir: models, model: .transcribe2Nano,
                computeUnits: .cpuAndNeuralEngine, wordTimestamps: false)
        }
        earsLoad = task
        do { try await task.value } catch {
            earsLoad = nil
            throw error
        }
    }

    /// How likely a chunk of 256 ms is speech, 0 to 1.
    func voice(in chunk: [Float], _ state: VadStreamState) async -> VadStreamResult? {
        try? await vad?.processStreamingChunk(chunk, state: state)
    }

    /// What is said in a recording at 16 kHz, "" for silence.
    func text(of samples: [Float]) async throws -> String {
        try await loadEars()
        guard let cohere else { throw CallError("Speech to text is not ready") }
        return try await pipeline.transcribeLong(
            audio: samples, models: cohere, language: .english, transcriptMode: .clean
        ).text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A sentence as sound.
    func audio(for text: String) async -> [Float] {
        await loadVoice()
        if let kokoro {
            let runs = UserDefaults.standard.integer(forKey: Self.crashKey)
            UserDefaults.standard.set(runs + 1, forKey: Self.crashKey)
            let result = try? await kokoro.synthesizeDetailed(text: text)
            UserDefaults.standard.set(0, forKey: Self.crashKey)
            if let result, !result.samples.isEmpty { return result.samples }
        }
        return await SystemVoice.audio(for: text)
    }
}

/// The voice that comes with iOS, as samples, so it plays and stops like the other one.
@MainActor
private enum SystemVoice {
    private static let synthesizer = AVSpeechSynthesizer()

    static func audio(for text: String) async -> [Float] {
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = AVSpeechSynthesisVoice.speechVoices()
            .filter { $0.language.hasPrefix("en") }
            .max { $0.quality.rawValue < $1.quality.rawValue }
        let converter = SampleConverter(rate: CallSpeech.rate)
        return await withCheckedContinuation { done in
            var samples: [Float] = []
            var finished = false
            synthesizer.write(utterance) { buffer in
                guard !finished, let buffer = buffer as? AVAudioPCMBuffer else { return }
                if buffer.frameLength == 0 {
                    finished = true
                    done.resume(returning: samples)
                } else {
                    samples += converter.samples(buffer)
                }
            }
        }
    }
}

/// Turns buffers of any format into mono samples at one rate. Keeps its place between buffers.
final class SampleConverter {
    private let output: AVAudioFormat
    private var converter: AVAudioConverter?

    init(rate: Double) {
        output = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false)!
    }

    func samples(_ buffer: AVAudioPCMBuffer) -> [Float] {
        if converter?.inputFormat != buffer.format {
            converter = AVAudioConverter(from: buffer.format, to: output)
            // Voice processing can add channels for echo and noise. The first one is the voice.
            if buffer.format.channelCount > 1 { converter?.channelMap = [0] }
        }
        let size = AVAudioFrameCount(Double(buffer.frameLength) * output.sampleRate / buffer.format.sampleRate) + 32
        guard let converter, let result = AVAudioPCMBuffer(pcmFormat: output, frameCapacity: size) else { return [] }
        var given = false
        converter.convert(to: result, error: nil) { _, status in
            status.pointee = given ? .noDataNow : .haveData
            defer { given = true }
            return given ? nil : buffer
        }
        guard let data = result.floatChannelData else { return [] }
        return Array(UnsafeBufferPointer(start: data[0], count: Int(result.frameLength)))
    }
}
