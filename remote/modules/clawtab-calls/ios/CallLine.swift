import UIKit

/// The connection to the agent's machine through the relay. The app may not be running any JavaScript when a call
/// is answered on a locked phone, so the call has its own.
@MainActor
final class CallLine {
    var onEvent: ([String: Any]) -> Void = { _ in }
    var onFailure: (String) -> Void = { _ in }

    private let machine: String
    private let call: String
    private var socket: URLSessionWebSocketTask?
    private var ready = false
    private var closed = false
    private var waiting: [[String: Any]] = []
    /// Sent and not confirmed by the machine, by request.
    private var pending: [String: [String: Any]] = [:]
    private var failures = 0

    init(machine: String, call: String) {
        self.machine = machine
        self.call = call
    }

    func open() {
        Task { await run() }
    }

    func send(_ command: [String: Any]) {
        guard ready, let socket else {
            waiting.append(command)
            return
        }
        let id = UUID().uuidString
        pending[id] = command
        let message: [String: Any] = [
            "version": 2, "machine_id": machine, "request_id": id,
            "message": [
                "type": "host_request", "id": id, "request": ["action": "message", "command": command],
            ] as [String: Any],
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: message) else { return }
        socket.send(.string(String(decoding: data, as: UTF8.self))) { _ in }
    }

    /// Sends a last command, also when the line is still opening, and closes.
    func close(after command: [String: Any]) {
        send(command)
        onEvent = { _ in }
        onFailure = { _ in }
        // iOS suspends the app soon after a call.
        let time = UIApplication.shared.beginBackgroundTask(withName: "ClawTabCallEnd")
        Task {
            for _ in 0..<50 where !(ready && pending.isEmpty && waiting.isEmpty) {
                try? await Task.sleep(for: .milliseconds(100))
            }
            closed = true
            socket?.cancel(with: .normalClosure, reason: nil)
            UIApplication.shared.endBackgroundTask(time)
        }
    }

    private func run() async {
        while !closed {
            do {
                try await connect()
            } catch {
                guard !closed else { return }
                ready = false
                // What the machine did not confirm goes again once the line is back.
                waiting = pending.values.sorted { ($0["turn"] as? Int ?? 0) < ($1["turn"] as? Int ?? 0) } + waiting
                pending = [:]
                failures += 1
                if failures == 3 { onFailure("Can't reach the agent. Trying again") }
                try? await Task.sleep(for: .milliseconds(min(300 * failures * failures, 5000)))
            }
        }
    }

    private func connect() async throws {
        let access = try await CallAccount.token()
        guard var url = URLComponents(string: CallAccount.server.replacingOccurrences(
            of: "^http", with: "ws", options: .regularExpression) + "/v2/ws") else { throw CallError("Bad relay address") }
        url.queryItems = [
            URLQueryItem(name: "token", value: access), URLQueryItem(name: "managed_sessions", value: "1"),
        ]
        guard !closed, let address = url.url else { throw CallError("Bad relay address") }
        let socket = URLSession.shared.webSocketTask(with: address)
        // The relay starts with everything on the owner's machines.
        socket.maximumMessageSize = 8 * 1024 * 1024
        self.socket = socket
        socket.resume()
        let pings = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                socket.sendPing { error in if error != nil { socket.cancel() } }
            }
        }
        defer {
            pings.cancel()
            socket.cancel()
        }
        while true {
            let message = try await socket.receive()
            let data: Data
            switch message {
            case .string(let text): data = Data(text.utf8)
            case .data(let bytes): data = bytes
            @unknown default: continue
            }
            guard let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            read(value)
        }
    }

    private func read(_ value: [String: Any]) {
        let message = value["message"] as? [String: Any]
        if let id = value["request_id"] as? String, let command = pending.removeValue(forKey: id) {
            let error = message?["error"] as? String ?? value["message"] as? String
            if let error, command["op"] as? String != "call_end" { onFailure(error) }
            return
        }
        if value["type"] as? String == "machines" {
            guard !ready else { return }
            ready = true
            failures = 0
            let commands = waiting
            waiting = []
            commands.forEach(send)
        } else if value["machine_id"] as? String == machine, let message,
                  message["type"] as? String == "call_event", message["call_id"] as? String == call {
            onEvent(message)
        }
    }
}

/// The session the app is signed in with, from the keychain. The app keeps it readable while the phone is locked.
enum CallAccount {
    static var server: String { read("clawtab_server_url") ?? "https://relay.clawtab.cc" }

    static func token() async throws -> String {
        if let token = read("clawtab_access_token"), !expires(token) { return token }
        guard let refresh = read("clawtab_refresh_token"), let url = URL(string: server + "/auth/refresh") else {
            throw CallError("Sign in to ClawTab")
        }
        var request = URLRequest(url: url, timeoutInterval: 10)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: ["refresh_token": refresh])
        let (data, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200,
              let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let access = json["access_token"] as? String, let next = json["refresh_token"] as? String
        else { throw CallError("Could not renew the ClawTab session") }
        write("clawtab_access_token", access)
        write("clawtab_refresh_token", next)
        return access
    }

    private static func expires(_ token: String) -> Bool {
        let parts = token.split(separator: ".")
        guard parts.count == 3 else { return true }
        var body = parts[1].replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        body += String(repeating: "=", count: (4 - body.count % 4) % 4)
        guard let data = Data(base64Encoded: body),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let end = json["exp"] as? Double else { return true }
        return end - Date().timeIntervalSince1970 < 60
    }

    private static func item(_ key: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "app:no-auth",
            kSecAttrAccount as String: Data(key.utf8), kSecAttrGeneric as String: Data(key.utf8),
        ]
    }

    private static func read(_ key: String) -> String? {
        var query = item(key)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess, let data = result as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private static func write(_ key: String, _ value: String) {
        SecItemUpdate(item(key) as CFDictionary, [kSecValueData as String: Data(value.utf8)] as CFDictionary)
    }
}
