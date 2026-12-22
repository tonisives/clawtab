const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const ts = require("../desktop/node_modules/typescript");
const source = fs.readFileSync(require("node:path").join(__dirname, "../remote/src/lib/capturedShell.ts"), "utf8");
const load = (host, legacy = false, machineRequest = () => assert.fail("Unexpected legacy request")) => {
  const shellCache = {};
  vm.runInNewContext(ts.transpileModule(fs.readFileSync(require("node:path").join(__dirname, "../remote/src/lib/cacheMessageShell.ts"), "utf8"), { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText, { exports: shellCache });
  const exports = {};
  vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText, {
    exports, require: name => name === "./cacheMessageShell" ? shellCache : ({ machineHostRequest: host, machineRequest, machineState: () => ({ machines: [{ id: "machine-a", capabilities: legacy ? [] : ["messages_v1"] }, { id: "machine-b", capabilities: legacy ? [] : ["messages_v1"] }], snapshots: { "machine-a": { detected_processes: { processes: [{ pane_id: "%12", tmux_session: "session-a" }] } } } }), splitResource: key => {
      const [machine, id] = key.split("::"); return id ? { machine, id } : null;
    } }),
  });
  return { ...exports, cacheMessageShell: shellCache.cacheMessageShell };
};

test("opening a details shell captures the correct pane without taking control or resizing it", async () => {
  const requests = [];
  const { capturedShellCommand, capturedShellSnapshot } = load(async (machine, request) => {
    requests.push({ machine, ...request }); return { log: "latest output" };
  });
  const command = capturedShellCommand("machine-a::%12");
  await command({ op: "read", id: "synthetic" });
  assert.equal(requests.length, 0);
  assert.equal((await command({ op: "context" })).log, "latest output");
  assert.deepEqual(JSON.parse(JSON.stringify(requests)), [{ machine: "machine-a", action: "message", command: { op: "pane_context", pane_id: "%12" } }]);
  const snapshot = capturedShellSnapshot("machine-a::%12", true);
  assert.equal(snapshot.shell_only, true);
  assert.equal(snapshot.records[0].request.source.pane_id, "machine-a::%12");
  await assert.rejects(command({ op: "resize", cols: 40, rows: 20 }), /Unsupported shell operation/);
  assert.equal(requests.length, 1);
});

test("details sends literal shell input to the owning machine without creating a PTY", async () => {
  const requests = [];
  const { capturedShellCommand } = load(async (machine, request) => { requests.push({ machine, ...request }); return { sent: true }; });
  await capturedShellCommand("machine-b::managed:agent")({ op: "shell_input", text: "hello\r\x1b[A\x03" });
  assert.deepEqual(JSON.parse(JSON.stringify(requests)), [{ machine: "machine-b", action: "message", command: { op: "pane_input", pane_id: "managed:agent", text: "hello\r\x1b[A\x03" } }]);
});

test("details includes the latest notification capture in its first local document", () => {
  const { cacheMessageShell, capturedShellSnapshot } = load(() => assert.fail("first paint must not need the host"));
  cacheMessageShell({ source: { pane_id: "machine-a::%12" }, log: "first capture" });
  cacheMessageShell({ source: { pane_id: "machine-a::%12" }, log: "latest capture\nไทย" });
  const snapshot = capturedShellSnapshot("machine-a::%12", true);
  assert.equal(snapshot.shell_cache["machine-a::%12"], "latest capture\nไทย");
  assert.equal(capturedShellSnapshot("machine-b::%12", true).shell_cache["machine-a::%12"], undefined);
  cacheMessageShell({ source: { pane_id: "machine-a::%12" }, log: "" });
  assert.equal(capturedShellSnapshot("machine-a::%12", true).shell_cache["machine-a::%12"], "");
});


test("older included machines capture their existing pane without the unsupported message API", async () => {
  const requests = [];
  const { capturedShellCommand, capturedShellSnapshot } = load(() => assert.fail("unsupported message API"), true, async (machine, request) => {
    requests.push({ machine, ...request }); return { logs: "Sign in with ChatGPT" };
  });
  const value = await capturedShellCommand("machine-a::%12")({ op: "context" });
  assert.equal(value.log, "Sign in with ChatGPT");
  assert.equal(capturedShellSnapshot("machine-a::%12", true).shell_cache["machine-a::%12"], value.log);
  assert.deepEqual(JSON.parse(JSON.stringify(requests)), [{ machine: "machine-a", type: "get_detected_process_logs", pane_id: "%12", tmux_session: "session-a", lines: 200 }]);
});

test("older machines preserve literal text and navigation keys without submitting every keystroke", async () => {
  const requests = [];
  const { capturedShellCommand } = load(() => assert.fail("unsupported message API"), true, async (machine, request) => { requests.push({ machine, ...request }); return {}; });
  const command = capturedShellCommand("machine-a::%12");
  await command({ op: "shell_input", text: "Enter\r\x1b[A\x7f\x03" });
  assert.equal(requests[0].type, "take_control");
  assert.deepEqual(requests.slice(1).map(request => request.key), ["E", "n", "t", "e", "r", "Enter", "Up", "BSpace", "C-c"]);
  assert.ok(requests.every(request => request.pane_id === "%12"));
  assert.ok(requests.slice(1).every(request => request.type === "tmux_pane_key"));
  await command({ op: "shell_input", text: "\x1b[B" });
  assert.equal(requests.at(-2).type, "take_control", "a later batch renews the expired relay lease");
  assert.equal(requests.at(-1).key, "Down");
});

test("older shells report control failures before forwarding any input", async () => {
  const requests = [];
  const { capturedShellCommand } = load(() => assert.fail("unsupported message API"), true, async (machine, request) => {
    requests.push(request);
    throw new Error("Machine is offline");
  });
  await assert.rejects(capturedShellCommand("machine-a::%12")({ op: "shell_input", text: "\x03" }), /Machine is offline/);
  assert.deepEqual(requests.map(request => request.type), ["take_control"]);
});

function choices(host) {
  const question = { pane_id: "machine-b::%12", question_id: "machine-b::first",
    options: [{ number: "1", label: "Yes" }, { number: "3", label: "No" }] };
  const errors = [], answers = [], ordinary = [], records = [], actions = [];
  const state = { questions: [question], answerQuestion: id => answers.push(id) };
  const platform = { OS: "web" };
  const modules = {
    react: { useMemo: fn => fn() },
    "react-native": { Platform: platform },
    "../store/notifications": { useNotificationStore: { getState: () => state } },
    "../lib/capturedShell": load(host),
    "../lib/platform": { alertError: (...args) => errors.push(args) },
    "../lib/messageActions": { messageAction: async action => { actions.push(action); } },
    "../store/messages": { useMessageStore: { getState: () => ({ records }) }, questionMessage: records => records[0] },
  };
  const hooks = {};
  const source = fs.readFileSync(require.resolve("../remote/src/hooks/useQuestionTransport.ts"), "utf8");
  vm.runInNewContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText,
    { exports: hooks, require: name => modules[name], Error });
  const base = { sendInput: async (...args) => ordinary.push(args) };
  return { question, platform, state, answers, errors, ordinary, records, actions,
    send: hooks.choiceSender(question, "claude"),
    transport: (provider = "claude") => hooks.useQuestionTransport(base, question, provider) };
}

test("web Claude choices send the exact key to the owning pane from standalone and split details", async () => {
  for (const digit of ["1", "3"]) {
    const calls = [];
    const app = choices(async (machine, request) => { calls.push([machine, request.command]); return { sent: true }; });
    if (digit === "1") await app.send(digit);
    else await app.transport().sendInput("machine-b::build", digit);
    assert.deepEqual(JSON.parse(JSON.stringify(calls)), [["machine-b", { op: "pane_input", pane_id: "%12", text: digit }]]);
    assert.deepEqual(app.answers, [app.question.question_id]);
    assert.deepEqual(app.ordinary, []);
  }
});

test("approvals wait for confirmation, ignore repeat taps and leave failed choices available", async () => {
  let pending, calls = 0;
  const app = choices(() => { calls++; return new Promise((resolve, reject) => { pending = { resolve, reject }; }); });
  const first = app.send("1");
  await app.send("3");
  assert.equal(calls, 1);
  assert.deepEqual(app.answers, []);
  pending.reject(new Error("Offline"));
  await first;
  assert.equal(app.errors[0][1], "Offline");
  assert.deepEqual(app.answers, []);
  const retry = app.send("3");
  pending.resolve({ sent: true });
  await retry;
  assert.deepEqual(app.answers, [app.question.question_id]);
  app.state.questions = [{ ...app.question, question_id: "machine-b::next" }];
  await app.send("1");
  assert.equal(calls, 2);
});

test("phones answer Claude the same way as the web", async () => {
  const calls = [];
  const app = choices(async (machine, request) => { calls.push(request.command.text); return { sent: true }; });
  app.platform.OS = "ios";
  await app.send("3");
  assert.deepEqual(calls, ["3"]);
  assert.deepEqual(app.answers, [app.question.question_id]);
});

test("other agents and command prompts answer through their message without terminal control", async () => {
  for (const provider of ["codex", "claude"]) {
    const app = choices(() => assert.fail("unexpected key"));
    if (provider === "claude") app.question.input_mode = "command";
    app.records.push({ machine_id: "machine-b", id: "message", request: { actions: [{ id: "option-1" }, { id: "option-3" }] } });
    await app.transport(provider).sendInput("build", "3");
    assert.deepEqual(JSON.parse(JSON.stringify(app.actions)), [{ machine: "machine-b", id: "message", op: "respond", action_id: "option-3" }]);
    assert.deepEqual(app.answers, [app.question.question_id]);
    assert.deepEqual(app.ordinary, []);
  }
  const keys = [];
  const app = choices(async (machine, request) => { keys.push(request.command.text); return { sent: true }; });
  await app.transport("codex").sendInput("build", "1");
  assert.deepEqual(keys, ["1", "\r"], "a question without a message is typed and submitted");
  app.question.input_mode = "select";
  app.state.questions = [app.question];
  await app.transport("codex").sendInput("build", "1");
  assert.equal(keys.length, 2);
  assert.match(app.errors[0][1], /Open the message/);
});

test("free text keeps its original input handling", async () => {
  const app = choices(() => assert.fail("unexpected key"));
  await app.transport().sendInput("build", "3", "an explanation");
  await app.transport().sendInput("build", "continue");
  assert.equal(app.ordinary.length, 2);
  assert.deepEqual(app.answers, []);
});
