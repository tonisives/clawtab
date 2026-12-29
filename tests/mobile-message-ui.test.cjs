const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("../desktop/node_modules/typescript");
const base = path.resolve(__dirname, "../remote/src/lib");
const shared = {
  resourceKey: (machine, id) => `${machine}::${id}`,
  messagePending: record => !record.ignored && !record.dismissed_at && ["pending", "delivering"].includes(record.status),
};
const modules = { "@clawtab/shared": shared };
function load(name) {
  if (modules[name]) return modules[name];
  const exports = {};
  const source = ts.transpileModule(fs.readFileSync(path.join(base, `${name}.ts`), "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  vm.runInNewContext(source, { exports, require: dependency => load(dependency.replace(/^\.\//, "")) });
  return modules[name] = exports;
}
const routes = load("messageRoutes");
const { messageNotificationRoute } = load("messageNotificationRoute");
const presentation = load("messagePresentation");
const { messageSurfaceController } = load("messageSurfaceController");
const { messageTodosController, messageTodoMachine, isMessageTodoCommand } = load("messageTodosController");
const record = (machine, id = "same-id", extra = {}) => ({
  machine_id: machine, id, status: "pending", created_at: 10,
  request: { title: "Review post", body: "Caption", template: "social-review", source: { pane_id: `${machine}::%1` },
    actions: [{ id: "approve", kind: "choice", label: "Post to X" }], media: [{ kind: "video", src: "https://cdn.clawtab.cc/review.mp4", alt: "Launch preview" }] },
  ...extra,
});

test("specific message routes preserve machine and escaped message IDs", () => {
  const target = routes.messageTarget({ machine_id: "mac-a", message_id: "review/#?caption" });
  assert.equal(routes.messagePath(target), "/notifications/message/review%2F%23%3Fcaption?machine=mac-a");
  assert.equal(routes.messageTarget({ message_id: "review" }), null);
  assert.equal(routes.messageTarget({ machine_id: "", message_id: "review" }), null);
});

test("local and APNs notification body taps select the same exact message", () => {
  const clawtab = { event: "message", machine_id: "mac-b", message_id: "approval-8" };
  const local = { notification: { request: { content: { data: { clawtab } } } } };
  const remote = { notification: { request: { content: { data: {} }, trigger: { payload: { clawtab } } } } };
  assert.equal(messageNotificationRoute(local), "/notifications/message/approval-8?machine=mac-b");
  assert.equal(messageNotificationRoute(remote), messageNotificationRoute(local));
  assert.equal(messageNotificationRoute({ notification: { request: { content: { data: {} } } } }), null);
});

test("surface record identity and arrivals distinguish hosts with identical IDs", () => {
  const a = record("mac-a"), b = record("mac-b");
  assert.equal(presentation.surfaceRecord(a).id, "mac-a::same-id");
  assert.equal(presentation.surfaceRecord(a).request.template, "social-review");
  assert.equal(presentation.targetRecord([a, b], { machine: "mac-b", id: "same-id" }), b);
});

test("ignored agents from different machines retain their host when restored", async () => {
  const h = harness([]);
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    return { agents: [{ id: "same-agent", title: machine, source: { pane_id: "%1" } }] };
  };
  const result = await h.controller.execute({ op: "ignored_agents" });
  assert.deepEqual(Array.from(result.agents, agent => agent.id).sort(), ["mac-a::same-agent", "mac-b::same-agent"]);
  await h.controller.execute({ op: "unignore", id: "mac-b::same-agent" });
  assert.deepEqual(h.calls.at(-1), { machine: "mac-b", op: "unignore", id: "same-agent" });
  assert.equal(h.calls.filter(command => command.op === "get").length, 0);
});

test("job success preferences are scoped to the owning machine", async () => {
  const h = harness([]);
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    if (command.op === "ignored_agents") return { jobs: ["project/repair"] };
    return { records: [record(machine, "completion", { ignored: command.ignored })] };
  };
  const result = await h.controller.execute({ op: "ignored_agents" });
  assert.deepEqual(Array.from(result.jobs).sort(), ["mac-a::project/repair", "mac-b::project/repair"]);
  const muted = await h.controller.execute({ op: "ignore_job_success", job_id: "mac-b::project/repair", ignored: true });
  assert.equal(muted.records[0].id, "mac-b::completion");
  assert.equal(muted.records[0].ignored, true);
  assert.deepEqual(h.calls.at(-1), { machine: "mac-b", op: "ignore_job_success", job_id: "project/repair", ignored: true });
  await h.controller.execute({ op: "ignore_job_success", job_id: "mac-a::project/repair", ignored: false });
  assert.deepEqual(h.calls.at(-1), { machine: "mac-a", op: "ignore_job_success", job_id: "project/repair", ignored: false });
});

test("ignoring an agent updates its messages from the owning host", async () => {
  const h = harness();
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    return { records: [record(machine, command.id, { ignored: true })] };
  };
  const result = await h.controller.execute({ op: "ignore", id: "mac-b::same-id" });
  assert.equal(result.records[0].id, "mac-b::same-id");
  assert.equal(result.records[0].ignored, true);
  assert.deepEqual(h.calls, [{ machine: "mac-b", op: "ignore", id: "same-id" }]);
});

test("new messages never open a screen or a banner while the app is in use", async () => {
  let handler;
  const exports = {};
  const source = ts.transpileModule(fs.readFileSync(path.resolve(base, "notifications.ts"), "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  vm.runInNewContext(source, { exports, require: name => name === "react-native" ? { Platform: { OS: "ios" } }
    : { setNotificationHandler: value => { handler = value; } } });
  const shown = await handler.handleNotification();
  assert.equal(shown.shouldShowBanner, false);
  assert.equal(shown.shouldPlaySound, false);
  assert.equal(shown.shouldShowList, true);
  const layout = fs.readFileSync(path.resolve(base, "../../app/_layout.tsx"), "utf8");
  assert.doesNotMatch(layout, /MessageArrival|messagePath/);
});

function harness(records = [record("mac-a"), record("mac-b")]) {
  const calls = [], opened = [];
  const options = {
    records: () => records,
    machines: () => [{ id: "mac-a", online: true }, { id: "mac-b", online: true }],
    host: async (machine, command) => {
      calls.push({ machine, ...command });
      if (command.op === "list") return { records: records.filter(record => record.machine_id === machine) };
      if (command.op === "get") return record(machine, command.id);
      if (command.op === "context") return { log: "Ready", source: { pane_id: "%1" } };
      return {};
    },
    update: value => records.push(value),
    navigate: value => opened.push(value),
    act: async action => {
      calls.push(action);
      records = records.map(record => record.machine_id === action.machine && record.id === action.id
        ? { ...record, status: "resolved", response: { action_id: action.action_id, text: action.text } } : record);
    },
  };
  return { controller: messageSurfaceController(options), calls, opened, options };
}

test("killing a message session targets its owning host and updates the dismissed record", async () => {
  const h = harness();
  const calls = [], updates = [];
  h.options.host = async (machine, command) => {
    calls.push({ machine, ...command });
    return record(machine, command.id, { dismissed_at: 99 });
  };
  h.options.update = value => updates.push(value);
  const result = await h.controller.execute({ op: "kill_session", id: "mac-b::same-id" });
  assert.deepEqual(calls, [{ machine: "mac-b", op: "kill_session", id: "same-id" }]);
  assert.equal(result.dismissed_at, 99);
  assert.equal(updates[0].machine_id, "mac-b");
});

test("surface replies target the owning machine and preserve social action and text", async () => {
  const h = harness();
  const result = await h.controller.execute({ op: "respond", id: "mac-b::same-id", action_id: "approve", text: "Final caption" });
  assert.equal(result.id, "mac-b::same-id");
  assert.equal(result.status, "resolved");
  assert.deepEqual(JSON.parse(JSON.stringify(h.calls)), [{ machine: "mac-b", id: "same-id", op: "respond", action_id: "approve", text: "Final caption" }]);
});

test("missing deep-link record is fetched from its machine before opening", async () => {
  const h = harness([]);
  const result = await h.controller.execute({ op: "get", id: "mac-b::older-message" });
  assert.equal(result.id, "mac-b::older-message");
  assert.equal(result.request.source.pane_id, "mac-b::%1");
  assert.equal(result.request.media[0].kind, "video");
  await h.controller.execute({ op: "focus", id: "mac-b::older-message" });
  assert.equal(h.opened[0].request.source.pane_id, "mac-b::%1");
  assert.equal(h.calls.length, 1);
});

test("Open resumes a closed reminder session on its host without focusing the desktop", async () => {
  const original = record("mac-b");
  original.request.deliver_at = 123;
  original.request.source.session_id = "saved-session";
  const h = harness([original]);
  const calls = [];
  h.options.host = async (machine, command) => {
    calls.push({ machine, ...command });
    if (command.op === "session_targets") return { targets: [] };
    if (command.op === "resume") return { record: { ...original, request: { ...original.request, source: { session_id: "saved-session", pane_id: "%9" } } } };
    throw Error(`Unexpected operation ${command.op}`);
  };
  await h.controller.execute({ op: "focus", id: "mac-b::same-id" });
  assert.deepEqual(calls, [{ machine: "mac-b", op: "session_targets", id: "same-id" }, { machine: "mac-b", op: "resume", id: "same-id" }]);
  assert.equal(h.opened[0].request.source.pane_id, "mac-b::%9");
});

test("a shared conversation offers its panes and navigates only to a verified selection", async () => {
  const original = record("mac-b");
  original.request.source.session_id = "shared-thread";
  original.request.actions.push({ id: "focus", kind: "focus", label: "Open" });
  const h = harness([original]);
  const targets = [{ pane_id: "%10" }, { pane_id: "%12" }];
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    assert.equal(command.op, "session_targets");
    return { targets };
  };
  const result = await h.controller.execute({ op: "respond", id: "mac-b::same-id", action_id: "focus" });
  assert.equal(result.targets.length, 2);
  assert.equal(h.opened.length, 0);
  await h.controller.execute({ op: "focus", id: "mac-b::same-id", pane_id: "%10" });
  assert.equal(h.opened[0].request.source.pane_id, "mac-b::%10");
  assert.equal(original.request.source.pane_id, "mac-b::%1");
  targets.shift();
  await assert.rejects(h.controller.execute({ op: "focus", id: "mac-b::same-id", pane_id: "%10" }), /no longer showing/);
  assert.equal(h.opened.length, 1);
  assert.ok(h.calls.every(call => call.machine === "mac-b" && call.id === "same-id"));
});

test("a live message refresh replaces cached pending state after an answer elsewhere", async () => {
  const h = harness();
  const updates = [];
  h.options.host = async (machine, command) => record(machine, command.id, { status: "resolved" });
  h.options.update = value => updates.push(value);
  const result = await h.controller.execute({ op: "get", id: "mac-b::same-id" });
  assert.equal(result.status, "resolved");
  assert.equal(updates[0].status, "resolved");
  assert.equal(updates[0].machine_id, "mac-b");
  assert.equal(updates[0].request.source.pane_id, "mac-b::%1");
});

test("a fresh pending list excludes handled messages left in local caches", async () => {
  const h = harness();
  await h.controller.execute({ op: "list", offset: 0, pending_only: true });
  h.options.host = async () => ({ records: [] });
  const result = await h.controller.execute({ op: "list", offset: 0, pending_only: true });
  assert.equal(result.records.length, 0);
});

test("offline machines keep their cached messages available during a live list refresh", async () => {
  const h = harness();
  h.options.machines = () => [{ id: "mac-a", online: true }, { id: "mac-b", online: false }];
  h.options.host = async () => ({ records: [] });
  const result = await h.controller.execute({ op: "list", offset: 0, pending_only: true });
  assert.equal(result.records.length, 1);
  assert.equal(result.records[0].id, "mac-b::same-id");
});

test("message search forwards the query and filters cached offline messages before pagination", async () => {
  const matched = record("mac-b", "match"); matched.request.body = "Unique caption";
  const h = harness([record("mac-a"), record("mac-b"), matched]);
  h.options.machines = () => [{ id: "mac-a", online: true }, { id: "mac-b", online: false }];
  const result = await h.controller.execute({ op: "list", offset: 0, pending_only: true, query: "UNIQUE caption" });
  assert.deepEqual(Array.from(result.records, record => record.id), ["mac-b::match"]);
  assert.equal(h.calls[0].query, "UNIQUE caption");
});

test("context keeps scoped source IDs for remote agent navigation", async () => {
  const h = harness();
  const result = await h.controller.execute({ op: "context", id: "mac-b::same-id" });
  assert.equal(result.source.pane_id, "mac-b::%1");
  assert.equal(h.calls[0].id, "same-id");
});

test("message history merges hosts without collapsing equal IDs", async () => {
  const h = harness();
  const result = await h.controller.execute({ op: "list", offset: 0, pending_only: true });
  assert.equal(result.records.length, 2);
  assert.notEqual(result.records[0].id, result.records[1].id);
});

test("offline replies stay visible until the host confirms a decision", async () => {
  const h = harness();
  h.options.act = async () => {};
  await assert.rejects(h.controller.execute({ op: "respond", id: "mac-a::same-id", action_id: "approve" }), /Saved. Waiting/);
});

test("generated mobile document uses the production surface and native bridge", () => {
  const { messageDocument } = require("../remote/scripts/message-surface.cjs");
  const document = messageDocument();
  assert.match(document, /maximum-scale=1,user-scalable=no/);
  assert.doesNotMatch(document, /touch-action:pan-y pinch-zoom/);
  assert.ok(document.includes(fs.readFileSync(path.resolve(__dirname, "../shared/src/nfn/surface.js"), "utf8")));
  assert.ok(document.includes("window.ReactNativeWebView.postMessage"));
  assert.ok(document.includes("media-src https: clawtab-nfn:"));
});

test("shared task actions use the selected host and open its agent in the remote app", async () => {
  const calls = [], opened = [], updates = [];
  const execute = messageTodosController({
    machine: () => ({ id: "mac-b", online: true }),
    host: async (machine, command) => { calls.push({ machine, ...command }); return { items: [{ id: "task", agent: { pane: "%8" } }] }; },
    update: value => updates.push(value), openAgent: pane => opened.push(pane),
  });
  await execute({ op: "todo_add", text: "Review launch", group: "ClawTab" });
  await execute({ op: "todo_update", id: "task", checked: true });
  await execute({ op: "todo_start", id: "task", cwd: "/projects/clawtab" });
  await execute({ op: "todo_refresh" });
  await execute({ op: "todo_focus", id: "task" });
  assert.deepEqual(calls.map(call => call.op), ["todo_add", "todo_update", "todo_start", "todo_refresh", "todo_refresh"]);
  assert.ok(calls.every(call => call.machine === "mac-b"));
  assert.equal(calls[2].cwd, "/projects/clawtab");
  assert.deepEqual(opened, ["mac-b::%8"]);
  assert.equal(updates.length, 5);
});

test("opening a missing conversation never navigates to its stale pane", async () => {
  const execute = messageTodosController({
    machine: () => ({ id: "mac-a", online: true }),
    host: async () => ({ items: [{ id: "task", agent: { pane: "%8", connected: false } }] }),
    update: () => {}, openAgent: () => assert.fail("must not open stale pane"),
  });
  await assert.rejects(execute({ op: "todo_focus", id: "task" }), /Agent not found/);
});

test("a late task snapshot cannot overwrite the newly selected machine", async () => {
  let machine = { id: "mac-a", online: true }, finish;
  const updates = [];
  const execute = messageTodosController({ machine: () => machine,
    host: () => new Promise(resolve => { finish = resolve; }), update: value => updates.push(value), openAgent: () => {},
  });
  const pending = execute({ op: "todos" });
  machine = { id: "mac-b", online: true };
  finish({ items: [] });
  await pending;
  assert.equal(updates.length, 0);
});

test("a message-specific task view never falls back to another machine", () => {
  const a = { id: "mac-a", online: true, owned: true };
  const b = { id: "mac-b", online: false, owned: true };
  assert.equal(messageTodoMachine([a], "mac-a", "mac-b::review"), undefined);
  assert.equal(messageTodoMachine([a, b], "mac-a", "mac-b::review"), b);
  assert.equal(messageTodoMachine([a, b], "mac-a", null), a);
  assert.equal(messageTodoMachine([a, b], null, null), a);
});

test("remote task controls reject desktop source linking and disconnected mutations", async () => {
  const execute = messageTodosController({ machine: () => ({ id: "mac-a", online: false }),
    host: async () => assert.fail("offline task must not send"), update: () => {}, openAgent: () => {},
  });
  assert.equal(isMessageTodoCommand({ op: "todo_link" }), false);
  await assert.rejects(execute({ op: "todo_link", note: "/notes/today.md" }), /Unsupported/);
  await assert.rejects(execute({ op: "todo_update", id: "task", checked: true }), /Connect/);
});

test("the local document paints its exact initial message before the ready bridge responds", () => {
  const { messageSurfaceInitialDocument } = load("messageSurfaceBootstrap");
  const snapshot = { type: "snapshot", remote: true, records: [record("mac-b")] };
  const html = messageSurfaceInitialDocument("<html><body></body></html>", { snapshot, selection: "mac-b::same-id", popup: true });
  const sent = [];
  vm.runInNewContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], { window: { nfn: { receive: value => sent.push(value) } } });
  assert.equal(sent.length, 2);
  assert.equal(JSON.stringify(sent[0]), JSON.stringify(snapshot));
  assert.equal(JSON.stringify(sent[1]), JSON.stringify({ type: "open_record", id: "mac-b::same-id", popup: true }));
});

test("opening Messages starts with pending cards before the bridge is ready", () => {
  const { messageSurfaceInitialDocument } = load("messageSurfaceBootstrap");
  const html = messageSurfaceInitialDocument("<html><body></body></html>", {
    snapshot: { type: "snapshot", pending_count: 4 },
  });
  const sent = [];
  vm.runInNewContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], { window: { nfn: { receive: value => sent.push(value) } } });
  assert.equal(sent.at(-1).type, "latest");
});

test("initial message data cannot terminate the bootstrap script and inactive popups stay empty", () => {
  const { messageSurfaceInitialDocument } = load("messageSurfaceBootstrap");
  const document = "<html><body></body></html>", text = "</script><script>window.injected=true</script>\u2028\u2029";
  const html = messageSurfaceInitialDocument(document, { snapshot: { type: "snapshot", text } });
  assert.equal((html.match(/<script>/g) || []).length, 1);
  const sent = [];
  vm.runInNewContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], { window: { nfn: { receive: value => sent.push(value) } } });
  assert.equal(sent[0].text, text);
  assert.equal(sent[1].type, "show");
  assert.equal(messageSurfaceInitialDocument(document, { snapshot: {}, active: false }), document);
});

test("bootstrap follows vendor scripts containing body tags and preserves replacement tokens", () => {
  const { messageSurfaceInitialDocument } = load("messageSurfaceBootstrap");
  const vendor = '<script>window.vendor="</body></html>";</script>';
  const document = `<html><body>${vendor}</body></html>\n`;
  const html = messageSurfaceInitialDocument(document, { snapshot: { type: "snapshot", text: "$& $` $'" } });
  assert.ok(html.includes(vendor), "vendor JavaScript remains intact");
  const sent = [], window = { nfn: { receive: value => sent.push(value) } };
  for (const script of html.matchAll(/<script>([\s\S]*?)<\/script>/g)) vm.runInNewContext(script[1], { window });
  assert.equal(window.vendor, "</body></html>");
  assert.equal(sent[0].text, "$& $` $'");
});

for (const variant of ["MessageSurface.web.tsx", "MessageSurface.tsx"]) {
  test(`${variant}: clearing and restoring a deep link cannot retain the previous message`, () => {
    const refs = [], effects = [], sent = [];
    let cursor = 0, lastRoot, keyboardOverlap = 0, focused = true;
    const react = {
      useRef: value => refs[cursor++] ??= { current: value },
      useState: value => { const state = refs[cursor++] ??= { value: typeof value === "function" ? value() : value }; return [state.value, next => { state.value=next; }]; },
      useCallback: callback => callback,
      useEffect: (effect, dependencies) => {
        const index = cursor++;
        const previous = refs[index];
        if (!previous || !dependencies || dependencies.some((value, i) => !Object.is(value, previous.dependencies?.[i]))) {
          refs[index] = { dependencies }; effects.push(effect);
        }
      },
    };
    const target = { postMessage: value => sent.push(value) };
    const frame = { contentWindow: target, injectJavaScript: source => vm.runInNewContext(source, { document: { querySelector: () => null, querySelectorAll: () => [], activeElement: null }, window: { ReactNativeWebView: { postMessage() {} }, nfn: { receive: value => sent.push(value) } } }) };
    const dependencies = {
      react, "react/jsx-runtime": { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }) },

      "react-native-webview": { default: "WebView" },
      "react-native": { View: "View", Platform: { OS: "ios" }, Keyboard: { dismiss() {} } },
      "react-native-safe-area-context": { useSafeAreaInsets: () => ({ bottom: 34 }) },
      "../hooks/useMessageKeyboard": { useMessageKeyboard: () => ({ host: { current: null }, overlap: keyboardOverlap, safeAreaInsets: { bottom: 34 }, horizontalInsets: { left: 0, right: 0 }, onLayout() {} }) },
      "../lib/messageSurfaceDocument.generated": { default: "<html><body></body></html>" },
      "../lib/messageSurfaceBootstrap": load("messageSurfaceBootstrap"),
      "../lib/messageKeyboardViewport": load("messageKeyboardViewport"),
      "./NotificationChrome": { initialNotificationChrome: { screen: "list", reply: false }, NotificationChrome: "NotificationChrome" },
      "./TerminalKeyboardToolbar": { TERMINAL_KEYBOARD_TOOLBAR_HEIGHT: 48, TerminalKeyboardToolbar: "TerminalKeyboardToolbar" },
      "./TerminalWriteDialog": { TerminalWriteDialog: "TerminalWriteDialog" },
      "./MessageTextSelection": { MessageTextSelection: "MessageTextSelection" },
      "./ShellKeyboardInput": { ShellKeyboardInput: "ShellKeyboardInput" },
      "../hooks/useResponsive": { useResponsive: () => ({ isIosPhoneLandscape: false }) },
      "expo-router/react-navigation": { useIsFocused: () => focused },
      "../lib/messageSelection": load("messageSelection"),
    };
    const source = ts.transpileModule(fs.readFileSync(path.resolve(base, `../components/${variant}`), "utf8"), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
    }).outputText;
    const exports = {};
    vm.runInNewContext(source, { exports, require: name => dependencies[name], setTimeout: () => 1, clearTimeout() {}, window: { matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }), addEventListener() {}, removeEventListener() {} } });
    const render = (selection, active = true, pendingCount = 0) => {
      cursor = 0; effects.length = 0;
      const root = exports.MessageSurface({ snapshot: { type: "snapshot", pending_count: pendingCount }, selection, active, onCommand: async () => ({}) });
      lastRoot = root;
      const node = root.type === "View" ? root.props.children.find(child => child?.type === "WebView") : root;
      node.props.ref.current = frame;
      effects.forEach(effect => effect());
      return node;
    };
    const initial = render("mac-a::review");
    if (!variant.includes(".web")) {
      assert.equal(initial.props.hideKeyboardAccessoryView, true);
      assert.equal(initial.props.contentInsetAdjustmentBehavior, "never");
      assert.equal(initial.props.scrollEnabled, false, "nested shell scrolling cannot offset the native WebView");
      assert.ok(initial.props.source.html.includes('"native_keyboard":true'), "native input is selected before the first paint");
    }
    if (variant.includes(".web")) initial.props.onLoad();
    else initial.props.onMessage({ nativeEvent: { data: JSON.stringify({ nfn: { preview_ready: true } }) } });
    assert.equal(sent.at(-1).id, "mac-a::review");
    render(null);
    assert.equal(sent.at(-1).type, "show");
    render(null, true, 4);
    assert.equal(sent.at(-1).type, "latest", "host hydration opens pending cards");
    render("mac-a::review");
    assert.equal(sent.at(-1).type, "open_record");
    assert.equal(sent.at(-1).id, "mac-a::review");
    const initialSource = variant.includes(".web") ? initial.props.srcDoc : initial.props.source;
    const inactive = render(null, false);
    assert.equal(sent.at(-1).type, "hide");
    const reopened = render("mac-b::other");
    assert.equal(sent.at(-1).id, "mac-b::other");
    assert.equal(variant.includes(".web") ? reopened.props.srcDoc : reopened.props.source, initialSource, "the warm renderer document is not reloaded on activation or selection changes");
    assert.equal(variant.includes(".web") ? inactive.props.srcDoc : inactive.props.source, initialSource);
    if (!variant.includes(".web")) {
      let focusedInput = false;
      lastRoot.props.children.find(child => child?.type === "ShellKeyboardInput").props.ref.current = {
        focus() { focusedInput = true; }, blur() { focusedInput = false; },
      };
      reopened.props.onMessage({nativeEvent:{data:JSON.stringify({nfn:{native:"shell_keyboard",active:true}})}});
      assert.equal(focusedInput, true, "shell typing focuses a native input outside WebKit");
      reopened.props.onMessage({nativeEvent:{data:JSON.stringify({nfn:{native:"chrome",screen:"message",reply:true}})}});
      render("mac-b::other");
      const toolbar=lastRoot.props.children.find(child=>child?.type==="TerminalKeyboardToolbar");
      assert.ok(toolbar, "reply renders the keyboard controls");
      assert.equal(toolbar.props.inline,true,"controls take space in the visible layout");
      assert.equal(lastRoot.props.style.paddingTop,undefined,"native header owns the top inset during reply");
      keyboardOverlap = 344; render("mac-b::other");
      assert.equal(lastRoot.props.style.paddingBottom,344,"the shell and inline toolbar move above the keyboard together");
      assert.ok(lastRoot.props.children.find(child=>child?.type==="TerminalKeyboardToolbar"));
      reopened.props.onMessage({ nativeEvent: { data: JSON.stringify({ nfn: { native: "selection_gesture", active: true } }) } });
      assert.equal(focusedInput, false, "selection releases native editing without touching WebKit input state");
      render("mac-b::other");
      keyboardOverlap = 0; render("mac-b::other");
      assert.equal(lastRoot.props.style.paddingBottom, 344, "keyboard dismissal cannot move text under a native selection gesture");
      const beforeRefocus = sent.length;
      lastRoot.props.children.find(child => child?.type === "NotificationChrome").props.send("reply_focus");
      assert.equal(sent.length, beforeRefocus, "the React host cannot steal focus from an in-progress selection");
      reopened.props.onMessage({ nativeEvent: { data: JSON.stringify({ nfn: { native: "selection_gesture", active: false } }) } });
      render("mac-b::other");
      assert.equal(lastRoot.props.style.paddingBottom,34,"dismissal restores the bottom safe area after selection ends");
      toolbar.props.onDismiss(); assert.equal(sent.at(-1).action,"reply_close");
      toolbar.props.onSend("\x1b[A"); assert.equal(sent.at(-1).text,"\x1b[A");
      toolbar.props.onSelect();
      lastRoot.props.children.find(child => child?.type === "NotificationChrome").props.send("reply_focus");
      reopened.props.onMessage({ nativeEvent: { data: JSON.stringify({ nfn: { native: "selection_text", text: "Frozen shell output" } }) } });
      const selecting = render("mac-b::other", true, 4);
      const selectionView = lastRoot.props.children.find(child => child?.type === "MessageTextSelection");
      assert.equal(selectionView.props.text, "Frozen shell output");
      assert.equal(selecting.props.containerStyle.display, "none", "the whole WebView container leaves the selection layout");
      assert.equal(lastRoot.props.children.some(child => child?.type === "TerminalKeyboardToolbar"), false);
      assert.equal(selecting.props.source, initialSource);
      render("mac-b::other", true, 2);
      assert.equal(lastRoot.props.children.find(child => child?.type === "MessageTextSelection").props.text, "Frozen shell output", "live snapshots cannot alter the selected text");
      selectionView.props.onDone();
      const restored = render("mac-b::other");
      assert.equal(restored.props.containerStyle.display, "flex");
      assert.equal(restored.props.source, initialSource, "Done restores the same cached shell");
      restored.props.onMessage({ nativeEvent: { data: JSON.stringify({ nfn: {
        native: "selection_text", gesture: true, text: "Long-pressed shell output", selection: { start: 13, end: 18 },
      } }) } });
      render("mac-b::other");
      const heldSelection = lastRoot.props.children.find(child => child?.type === "MessageTextSelection");
      assert.equal(heldSelection.props.text, "Long-pressed shell output", "holding output opens selection without the toolbar action");
      assert.equal(heldSelection.props.selection.start, 13);
      assert.equal(heldSelection.props.selection.end, 18);
      heldSelection.props.onDone();
      focused = false;
      render("mac-b::other");
      assert.equal(sent.at(-1).type, "mobile_visibility");
      assert.equal(sent.at(-1).active, false, "details suspends the covered notification surface");
      assert.equal(lastRoot.props.pointerEvents, "none", "the covered WebView cannot intercept the details gesture");
      focused = true;
      const returned = render("mac-b::other");
      assert.ok(sent.some(value => value.type === "mobile_visibility" && value.active === true));
      assert.equal(returned.props.source, initialSource, "returning repairs the viewport without reloading the shell");
      dependencies["../lib/messageSurfaceDocument.generated"].default="<html><body>Updated surface</body></html>";
      const updated=render("mac-b::other");
      assert.notEqual(updated.props.source,initialSource,"updated renderer code refreshes the native document");
    }
  });
}

test("the message title bar holds the title, queries and one menu", () => {
  const options = [], sent = [], confirmed = [];
  const states = []; let cursor = 0;
  const jsx = (type, props) => ({ type, props });
  const process = { pane_id: "mac::%1", cwd: "/home/me/app", first_query: "Fix the login test", last_query: "Now run it again" };
  const dependencies = {
    react: { useLayoutEffect: effect => effect(), useEffect: () => {}, useCallback: value => value, useMemo: callback => callback(), useRef: current => ({ current }),
      useState: value => { const index = cursor++; if (!(index in states)) states[index] = value; return [states[index], next => { states[index] = next; }]; } },
    "react/jsx-runtime": { jsx, jsxs: jsx, Fragment: "Fragment" },
    "react-native": { Animated: { Value: class { interpolate(value) { return value; } }, View: "Animated.View" }, View: "View", Modal: "Modal", Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text",
      StyleSheet: { create: value => value, absoluteFill: {} }, useWindowDimensions: () => ({ width: 402 }) },
    "expo-router": { useNavigation: () => ({ setOptions: value => options.push(value) }) },
    "@expo/vector-icons": { Ionicons: "Ionicons" },
    "@clawtab/shared": { colors: {}, SegmentedControl: "SegmentedControl", compactPath: value => value },
    "../demo/data": { DEMO_PROCESSES: [] },
    "../lib/platform": { confirm: (title, text, accept) => { confirmed.push(title); accept(); } },
    "../store/jobs": { useJobsStore: select => select({ detectedProcesses: [process] }) },
    "./MessageAgentSheet": { MessageAgentSheet: "MessageAgentSheet" },
  };
  const source = ts.transpileModule(fs.readFileSync(path.resolve(base, "../components/NotificationChrome.tsx"), "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
  }).outputText;
  const exports = {}; vm.runInNewContext(source, { exports, require: name => dependencies[name] });
  const message = { id: "mac::one", title: "Fix login", detail: "app · 5m", pinned: false, pane: "mac::%1", can_ignore: true, agent_ignored: false, job_ignored: false };
  const render = (extra = {}) => { cursor = 0; return exports.NotificationChrome({ enabled: true, bottom: 34, send: (...args) => sent.push(args),
    state: { screen: "message", counter: "1 / 4", pending: 4, canNavigate: true, reply: false, message, ...extra } }); };
  const nodes = tree => { const found = []; const visit = node => { if (Array.isArray(node)) node.forEach(visit); else if (node?.props) { if (typeof node.type === "function") { visit(node.type(node.props)); return; } found.push(node); visit(node.props.children); } }; visit(tree); return found; };
  const text = tree => nodes(tree).filter(node => node.type === "Text").map(node => node.props.children);

  assert.ok(!text(render()).includes("First query"), "the bar starts compact");
  assert.deepEqual(text(options.at(-1).headerTitle()), ["Fix login", "app · 5m"], "the bar has two lines and no counter");
  assert.ok(!nodes(options.at(-1).headerTitle()).some(node => /chevron/.test(node.props.name)), "the bar has no paging arrows");
  options.at(-1).headerTitle().props.onAccessibilityAction({ nativeEvent: { actionName: "next" } });
  assert.deepEqual(sent.at(-1), ["next"], "screen readers can still page between messages");

  options.at(-1).headerTitle().props.onPress();
  const expanded = text(render());
  assert.ok(expanded.includes("Fix the login test") && expanded.includes("Now run it again"), "tapping the title shows both queries");
  assert.ok(!text(render({ message: { ...message, id: "mac::two" } })).includes("First query"), "the next message starts compact");
  render(); options.at(-1).headerTitle().props.onPress();
  assert.ok(!text(render()).includes("First query"), "tapping again collapses the bar");

  options.at(-1).headerLeft().props.onPress();
  const sheet = nodes(render()).find(node => node.type === "MessageAgentSheet");
  assert.equal(sheet.props.paneId, "mac::%1");
  assert.deepEqual(Array.from(sheet.props.menu, item => item.title), ["Pending notifications (4)", "Tasks", "Ignore agent", "Dismiss notification"]);
  sheet.props.menu[2].onPress();
  assert.deepEqual([confirmed, sent.at(-1)], [["Ignore agent?"], ["ignore_agent", "mac::one"]]);
  assert.ok(!nodes(render()).some(node => node.type === "MessageAgentSheet"), "choosing a row closes the sheet");
  sheet.props.menu[3].onPress();
  assert.deepEqual(sent.at(-1), ["dismiss", "mac::one"], "a menu action names the message it was opened for");
});

test("reply keeps native navigation and lays the shared keyboard controls in flow", () => {
  const options = [], sent = [];
  let dismissed = 0;
  const jsx = (type, props) => ({ type, props });
  const dependencies = {
    react: { useLayoutEffect: effect => effect(), useState: value => [value, () => {}], useCallback: value => value, useEffect: () => {}, useMemo: callback => callback(), useRef: current => ({ current }) },
    "react/jsx-runtime": { jsx, jsxs: jsx },
    "react-native": { Animated: { Value: class { interpolate(value) { return value; } }, View: "Animated.View" }, View: "View", Modal: "Modal", Pressable: "Pressable", Text: "Text", TouchableOpacity: "TouchableOpacity", StyleSheet: { create: value => value }, useWindowDimensions: () => ({ width: 402 }) },
    "expo-router": { useNavigation: () => ({ setOptions: value => options.push(value) }), useRouter: () => ({}) },
    "@expo/vector-icons": { Ionicons: "Ionicons" },
    "@clawtab/shared": { colors: {}, SegmentedControl: "SegmentedControl", compactPath: value => value ?? "" },
    "../demo/data": { DEMO_PROCESSES: [] }, "../lib/platform": {}, "./MessageAgentSheet": {},
    "../store/jobs": { useJobsStore: select => select({ detectedProcesses: [] }) },
    "../theme/spacing": { radius: { sm: 4 } },
    "./TerminalPasteButton": { TerminalPasteButton: "TerminalPasteButton" },
  };
  const component = name => {
    const source=ts.transpileModule(fs.readFileSync(path.resolve(base, `../components/${name}.tsx`), "utf8"), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
    }).outputText;
    const exports={}; vm.runInNewContext(source,{exports,require:name=>dependencies[name]}); return exports[name];
  };
  const chrome=component("NotificationChrome")({state:{screen:"message",counter:"1 / 4",canNavigate:true,reply:true},send:value=>sent.push(value),bottom:34,enabled:true});
  const labels=[];
  const collect=node=>{ if(Array.isArray(node)) node.forEach(collect); else if(node?.props) { if(node.type==="Text") labels.push(node.props.children); collect(node.props.children); } };
  collect(chrome);
  assert.deepEqual(labels,["Pending notifications","Tasks"],"message menu omits text selection");
  assert.equal(options.at(-1).headerShown,true,"reply retains the native title bar and its close button");
  assert.ok(options.at(-1).headerTitle());
  const toolbar=component("TerminalKeyboardToolbar")({bottom:0,inline:true,dismissIcon:"close",onDismiss:()=>dismissed++,onSend:value=>sent.push(value),onWrite(){},menuOpen:false,onMenuOpenChange(){}});
  const style=Object.assign({},...toolbar.props.style);
  assert.equal(style.position,"relative");
  toolbar.props.children.find(child=>child?.props.accessibilityLabel==="Dismiss keyboard").props.onPress();
  toolbar.props.children.find(child=>child?.props.accessibilityLabel==="Up arrow").props.onPress();
  assert.equal(dismissed,1); assert.equal(sent.at(-1),"\x1b[A");
});

test("Open reuses the session targets already loaded by the notification", async () => {
  const original = record("mac-b"); original.request.source.session_id = "thread";
  const h = harness([original]);
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    return { targets: [{ pane_id: "%12" }] };
  };
  await h.controller.execute({ op: "session_targets", id: "mac-b::same-id" });
  await h.controller.execute({ op: "focus", id: "mac-b::same-id" });
  assert.equal(h.calls.length, 1, "opening a verified pane has no second network wait");
  assert.equal(h.opened[0].request.source.pane_id, "mac-b::%12");
});


test("a card opens its own saved conversation without focusing the desktop", async () => {
  const h = harness([record("mac-a")]);
  h.options.host = async (machine, command) => {
    h.calls.push({ machine, ...command });
    if (command.op === "get") return record(machine, command.id);
    if (command.op === "resume") return { source: { pane_id: "%77", session_id: "card-session" } };
    throw Error(command.op);
  };
  await h.controller.execute({ op: "focus", id: "mac-a::same-id", card_id: "post-two" });
  assert.deepEqual(h.calls.at(-1), { machine:"mac-a", op:"resume", id:"same-id", card_id:"post-two" });
  assert.equal(h.opened.at(-1).request.source.pane_id,"mac-a::%77");
  assert.equal(h.opened.at(-1).request.source.session_id,"card-session");
});
