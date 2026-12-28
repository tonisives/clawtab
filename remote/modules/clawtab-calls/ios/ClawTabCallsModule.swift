import ExpoModulesCore

public class ClawTabCallsModule: Module {
    public func definition() -> ModuleDefinition {
        Name("ClawTabCalls")
        Events("onCall", "onSetup")

        OnCreate { [weak self] in
            Task { @MainActor [weak self] in
                CallCenter.shared.onCall = { self?.sendEvent("onCall", ["call": $0 ?? NSNull()]) }
                CallCenter.shared.onSetup = { self?.sendEvent("onSetup", $0) }
            }
        }
        AsyncFunction("current") { () async -> [String: Any]? in await CallCenter.shared.snapshot }
        AsyncFunction("setup") { () async -> [String: Any] in await CallCenter.shared.setup }
        AsyncFunction("enable") { () async throws -> String in try await CallCenter.shared.enable() }
        AsyncFunction("disable") { () async -> String? in await CallCenter.shared.disable() }
        AsyncFunction("say") { (text: String) async in await CallCenter.shared.typed(text) }
        AsyncFunction("setMuted") { (muted: Bool) async in await CallCenter.shared.requestMute(muted) }
        AsyncFunction("hangUp") { () async in await CallCenter.shared.requestEnd() }
    }
}

/// PushKit has to be ready before the launch is over, because iOS starts the app for a call without any screen.
public class CallsAppDelegate: ExpoAppDelegateSubscriber {
    public func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        MainActor.assumeIsolated { CallCenter.shared.launch() }
        return false
    }
}
