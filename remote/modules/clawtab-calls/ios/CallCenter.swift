import AVFoundation
import CallKit
import PushKit
import UIKit

struct CallError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

/// One call at a time: rings through CallKit, connects to the agent's machine, and keeps what the screen shows.
@MainActor
final class CallCenter: NSObject {
    static let shared = CallCenter()

    enum Phase: String { case ringing, connecting, listening, thinking, speaking, ended }

    struct Call {
        let uuid = UUID()
        let id: String
        let machine: String
        let pane: String?
        let title: String
        let agent: String
        let line: String
        var phase = Phase.ringing
        var muted = false
        var captions: [[String: String]] = []
        var error: String?
        var answered = false
        /// Counts what was said. Replies to an older turn are not read out.
        var turn = 0
    }

    var onCall: ([String: Any]?) -> Void = { _ in }
    var onSetup: ([String: Any]) -> Void = { _ in }

    private(set) var call: Call? { didSet { onCall(snapshot) } }
    private var registry: PKPushRegistry?
    private var tokenWaiters: [CheckedContinuation<String, Error>] = []
    private var progress: Double?
    private var line: CallLine?
    private var talk: CallTalk?
    private var ringing: Task<Void, Never>?
    private let calls = CXCallController()
    private lazy var provider: CXProvider = {
        let settings = CXProviderConfiguration()
        settings.supportsVideo = true
        settings.maximumCallGroups = 1
        settings.maximumCallsPerCallGroup = 1
        settings.supportedHandleTypes = [.generic]
        settings.includesCallsInRecents = false
        let provider = CXProvider(configuration: settings)
        provider.setDelegate(self, queue: nil)
        return provider
    }()

    private static let enabledKey = "clawtabCalls"
    private static let tokenKey = "clawtabCallsToken"
    /// iOS lets an app that isn't open run for about this long before a call is answered.
    private static let ringFor: Duration = .seconds(28)

    private var enabled: Bool { UserDefaults.standard.bool(forKey: Self.enabledKey) }

    // MARK: Setup

    func launch() {
        if enabled { register() }
    }

    var setup: [String: Any] {
        [
            "enabled": enabled && CallSpeech.installed,
            "token": UserDefaults.standard.string(forKey: Self.tokenKey) ?? NSNull(),
            "progress": progress ?? NSNull(),
        ]
    }

    /// Gets the microphone, the models and a token to ring. Returns the token.
    func enable() async throws -> String {
        guard progress == nil else { throw CallError("Calls are being set up") }
        guard await AVAudioApplication.requestRecordPermission() else {
            throw CallError("Allow the microphone for ClawTab in Settings")
        }
        progress = 0
        // The download stops when the phone locks.
        UIApplication.shared.isIdleTimerDisabled = true
        defer {
            progress = nil
            UIApplication.shared.isIdleTimerDisabled = false
            onSetup(setup)
        }
        try await CallSpeech.shared.install { value in
            Task { @MainActor in
                guard self.progress != nil else { return }
                self.progress = value
                self.onSetup(self.setup)
            }
        }
        UserDefaults.standard.set(true, forKey: Self.enabledKey)
        if let token = UserDefaults.standard.string(forKey: Self.tokenKey), registry != nil { return token }
        return try await withCheckedThrowingContinuation { waiter in
            tokenWaiters.append(waiter)
            register()
            Task {
                try? await Task.sleep(for: .seconds(20))
                self.token(.failure(CallError("Apple did not register this phone for calls. Try again")))
            }
        }
    }

    /// Stops ringing. Returns the token to forget. The models stay, so calls can be turned on again quickly.
    func disable() -> String? {
        let token = UserDefaults.standard.string(forKey: Self.tokenKey)
        UserDefaults.standard.removeObject(forKey: Self.enabledKey)
        UserDefaults.standard.removeObject(forKey: Self.tokenKey)
        registry?.desiredPushTypes = []
        registry = nil
        onSetup(setup)
        return token
    }

    private func register() {
        guard registry == nil else { return }
        let registry = PKPushRegistry(queue: .main)
        registry.delegate = self
        registry.desiredPushTypes = [.voIP]
        self.registry = registry
    }

    private func token(_ result: Result<String, Error>) {
        let waiters = tokenWaiters
        tokenWaiters = []
        waiters.forEach { $0.resume(with: result) }
    }

    // MARK: What the screen shows and does

    var snapshot: [String: Any]? {
        guard let call else { return nil }
        return [
            "id": call.id, "machine": call.machine, "pane": call.pane ?? NSNull(), "title": call.title,
            "agent": call.agent, "phase": call.phase.rawValue, "muted": call.muted, "answered": call.answered,
            "captions": call.captions, "error": call.error ?? NSNull(),
        ]
    }

    func typed(_ text: String) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard call?.answered == true, !text.isEmpty else { return }
        talk?.quiet()
        said(text)
    }

    func requestMute(_ muted: Bool) {
        guard let call else { return }
        calls.request(CXTransaction(action: CXSetMutedCallAction(call: call.uuid, muted: muted))) { _ in }
    }

    func requestEnd() {
        guard let call else { return }
        calls.request(CXTransaction(action: CXEndCallAction(call: call.uuid))) { error in
            // CallKit already forgot the call, so there is nobody left to ask.
            if error != nil { Task { @MainActor in self.finish(call.uuid, reason: "ended") } }
        }
    }

    // MARK: The call

    private func ring(_ push: [AnyHashable: Any], reported: @escaping () -> Void) {
        let data = push["clawtab"] as? [String: Any] ?? [:]
        let text = { (key: String) in data[key] as? String ?? "" }
        let new = Call(
            id: text("message_id"), machine: text("machine_id"), pane: data["pane_id"] as? String,
            title: text("title"), agent: text("agent"), line: text("line"))
        let update = CXCallUpdate()
        update.remoteHandle = CXHandle(type: .generic, value: new.agent.isEmpty ? "ClawTab" : new.agent)
        // The question comes first, because a locked phone cuts off a long name.
        update.localizedCallerName = [new.title, new.agent].filter { !$0.isEmpty }.joined(separator: " · ")
        // iOS opens the app for a video call, so the agent is on the screen when it is answered.
        update.hasVideo = true
        update.supportsHolding = false
        update.supportsGrouping = false
        update.supportsUngrouping = false
        update.supportsDTMF = false
        // iOS stops an app that gets a call and does not show it, so one that can't be taken is shown and ended.
        let taken = call == nil && enabled && !new.id.isEmpty
        if taken { call = new }
        provider.reportNewIncomingCall(with: new.uuid, update: update) { error in
            Task { @MainActor in
                if error != nil {
                    // A focus or the block list. The question is in the messages.
                    self.finish(new.uuid, reason: "unanswered")
                } else if !taken {
                    self.provider.reportCall(with: new.uuid, endedAt: nil, reason: .failed)
                }
                reported()
            }
        }
        guard taken else { return }
        connect(new)
        ringing = Task {
            let time = UIApplication.shared.beginBackgroundTask(withName: "ClawTabRing")
            defer { UIApplication.shared.endBackgroundTask(time) }
            try? await Task.sleep(for: Self.ringFor)
            guard !Task.isCancelled else { return }
            provider.reportCall(with: new.uuid, endedAt: nil, reason: .unanswered)
            finish(new.uuid, reason: "unanswered")
        }
    }

    /// Uses the time it rings to connect, load the models and prepare the first line.
    private func connect(_ new: Call) {
        let line = CallLine(machine: new.machine, call: new.id)
        line.onEvent = { [weak self] event in self?.received(event) }
        line.onFailure = { [weak self] message in self?.fail(message) }
        line.open()
        self.line = line
        let talk = CallTalk()
        talk.onHeard = { [weak self] text in self?.said(text) }
        talk.onPhase = { [weak self] phase in self?.show(phase) }
        talk.onFailure = { [weak self] message in self?.fail(message) }
        talk.prepare(new.line)
        self.talk = talk
    }

    private func answered() {
        guard let call, !call.answered else { return }
        ringing?.cancel()
        self.call?.answered = true
        self.call?.phase = .connecting
        self.call?.captions = [["who": "agent", "text": call.line]]
        line?.send(["op": "call_answer", "id": call.id])
    }

    private func said(_ text: String) {
        guard var next = call, next.answered, next.phase != .ended else { return }
        next.turn += 1
        next.captions.append(["who": "you", "text": text])
        next.phase = .thinking
        next.error = nil
        call = next
        line?.send(["op": "call_say", "id": next.id, "turn": next.turn, "text": text])
    }

    private func show(_ phase: Phase) {
        guard let current = call, current.answered, current.phase != .ended, current.phase != phase else { return }
        // Silence after the owner spoke is the agent thinking, until its reply starts.
        if phase == .listening, current.phase == .thinking { return }
        call?.phase = phase
    }

    private func received(_ event: [String: Any]) {
        guard let current = call else { return }
        let text = event["text"] as? String ?? ""
        let turn = event["turn"] as? Int ?? current.turn
        switch event["event"] as? String {
        case "say" where turn == current.turn:
            call?.error = nil
            call?.captions.append(["who": "agent", "text": text])
            talk?.say(text)
        case "told":
            call?.captions.append(["who": "sent", "text": text])
        case "not_told":
            fail("The agent did not get this: \(event["message"] as? String ?? "no reason given")")
        case "done" where turn == current.turn:
            // A reply that was only a message to the agent leaves nothing to read out.
            if talk?.silent != false { call?.phase = .listening }
        case "error" where turn == current.turn:
            fail(event["message"] as? String ?? "The agent's voice stopped")
        case "settled" where !current.answered:
            provider.reportCall(with: current.uuid, endedAt: nil, reason: .answeredElsewhere)
            finish(current.uuid, reason: "settled")
        case "ended":
            // An unanswered call goes on ringing: the first line and the question are here already.
            if current.answered { hangUp(after: current) }
        default: break
        }
    }

    private func fail(_ message: String) {
        guard let current = call, current.phase != .ended else { return }
        call?.error = message
        guard current.answered else { return }
        if current.phase == .thinking { call?.phase = .listening }
        // The phone may be locked or in a pocket.
        if current.error == nil { talk?.say("Sorry, something went wrong. It's on the screen.") }
    }

    private func hangUp(after current: Call) {
        provider.reportCall(with: current.uuid, endedAt: nil, reason: .remoteEnded)
        finish(current.uuid, reason: "ended")
    }

    private func finish(_ uuid: UUID, reason: String) {
        guard let current = call, current.uuid == uuid, current.phase != .ended else { return }
        ringing?.cancel()
        line?.close(after: ["op": "call_end", "id": current.id, "reason": reason])
        talk?.stop()
        line = nil
        talk = nil
        call?.phase = .ended
        call = nil
    }
}

extension CallCenter: PKPushRegistryDelegate {
    nonisolated func pushRegistry(
        _ registry: PKPushRegistry, didUpdate credentials: PKPushCredentials, for type: PKPushType
    ) {
        let token = credentials.token.map { String(format: "%02x", $0) }.joined()
        MainActor.assumeIsolated {
            UserDefaults.standard.set(token, forKey: Self.tokenKey)
            self.token(.success(token))
            onSetup(setup)
        }
    }

    nonisolated func pushRegistry(
        _ registry: PKPushRegistry, didReceiveIncomingPushWith payload: PKPushPayload, for type: PKPushType,
        completion: @escaping () -> Void
    ) {
        MainActor.assumeIsolated { ring(payload.dictionaryPayload, reported: completion) }
    }
}

extension CallCenter: CXProviderDelegate {
    nonisolated func providerDidReset(_ provider: CXProvider) {
        MainActor.assumeIsolated {
            if let call { finish(call.uuid, reason: "ended") }
        }
    }

    nonisolated func provider(_ provider: CXProvider, perform action: CXAnswerCallAction) {
        MainActor.assumeIsolated {
            do {
                try CallTalk.configure()
                answered()
                action.fulfill()
            } catch {
                action.fail()
                fail(error.localizedDescription)
            }
        }
    }

    nonisolated func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
        MainActor.assumeIsolated {
            finish(action.callUUID, reason: call?.answered == true ? "ended" : "declined")
            action.fulfill()
        }
    }

    nonisolated func provider(_ provider: CXProvider, perform action: CXSetMutedCallAction) {
        MainActor.assumeIsolated {
            call?.muted = action.isMuted
            talk?.muted = action.isMuted
            action.fulfill()
        }
    }

    /// Only from here on may a call use the microphone and the speaker.
    nonisolated func provider(_ provider: CXProvider, didActivate session: AVAudioSession) {
        MainActor.assumeIsolated { talk?.start() }
    }

    nonisolated func provider(_ provider: CXProvider, didDeactivate session: AVAudioSession) {
        MainActor.assumeIsolated { talk?.stop() }
    }
}
