// Generate a standalone browser fixture from the production renderer.
// Usage: node desktop/tests/nfn-fixture.mjs /tmp/clawtab-nfn-fixture.html
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
const root = new URL("../../shared/src/nfn/", import.meta.url);
const read = name => readFileSync(new URL(name, root), "utf8");
const setup = String.raw`
window.fixture = { ignoredAgents: [], todos: {items: []}, calls: [], records: new Map(), contextCalls: 0, autoYesPanes: new Set(), heldOps: new Set(), deferred: [], surfaces: [], nativeEvents: [], settings: { delivery: "enhanced", placement: "notch", display: "primary", focus: "follow", preview_seconds: 8, hover_expand: false, sound: true, menu_bar_icon: true, position: null } };
window.webkit = { messageHandlers: { nfn: { postMessage(value) {
  if (value.native) window.fixture.nativeEvents.push(value);
  if (value.native === "surface") window.fixture.surfaces.push({ ...value, at: performance.now() });
  if (!value.command) return;
  const { command, token } = value, fixture = window.fixture;
  fixture.calls.push(command);
  const complete = (error = null) => {
  if (error) { window.nfn.receive({ type: "response", token, error }); return; }
  if (command.op.startsWith("todo")) {
    if (!fixture.todoError && command.op === "todo_update") fixture.todos.items.find(item => item.id === command.id).checked = command.checked;
    if (!fixture.todoError && command.op === "todo_add" && !fixture.todos.items.some(item => item.text === command.text && item.group === command.group)) fixture.todos.items.push({ id: "new-task", text: command.text, group: command.group, depth: 0, checked: false });
    setTimeout(() => window.nfn.receive({ type: "response", token, error: fixture.todoError, value: command.op === "todo_focus" ? {focused:true} : fixture.todos }), 1); return;
  }
  const record = fixture.records.get(command.id);
  let response = record || {};
  if (command.op === "session_targets") response = { targets: fixture.sessionTargets || [] };
  if (command.op === "media") {
    const source = record?.request.media?.[command.index]?.src;
    const bytes = source === "/fixture/review.mp4" ? fixture.videoBytes : source === "/fixture/review-portrait.mp4" ? fixture.portraitVideoBytes : null;
    if (!bytes || command.index !== 0 || command.offset > bytes.length || command.length > 256 * 1024) {
      window.nfn.receive({ type: "response", token, error: "Fixture attachment unavailable" }); return;
    }
    const part = bytes.slice(command.offset, command.offset + command.length);
    response = { size: bytes.length, offset: command.offset, mime: "video/mp4", data: btoa(Array.from(part, byte => String.fromCharCode(byte)).join("")) };
  }
  if (command.op === "save_settings") {
    if (fixture.settingsError) {
      setTimeout(() => window.nfn.receive({ type: "response", token, error: fixture.settingsError }), 1);
      return;
    }
    fixture.settings = { ...fixture.settings, ...command.patch };
    response = { settings: fixture.settings };
  }
  if (command.op === "context") { fixture.contextCalls++; response = { source: record?.request.source, log: fixture.log || "Review ready\nWaiting for input", models: ["gpt-5.6-sol"], plugins: [] }; }
  if (command.op === "handle_card") {
    record.request.data.sections.flatMap(section => section.cards).find(card => card.id === command.card_id).handled_at = Date.now();
  }
  if (command.op === "dismiss_card") {
    const cards = record.request.data.sections.flatMap(section => section.cards);
    cards.find(card => card.id === command.card_id).dismissed_at = Date.now();
    if (cards.every(card => card.dismissed_at)) record.dismissed_at = Date.now();
  }
  if (command.op === "read") record.read_at = Date.now();
  if (command.op === "dismiss" || command.op === "kill_session") { record.dismissed_at = Date.now(); record.read_at = Date.now(); }
  if (command.op === "auto_yes") {
    if (fixture.autoYesError) {
      setTimeout(() => window.nfn.receive({ type: "response", token, error: fixture.autoYesError }), 1);
      return;
    }
    const pane = record.request.source.pane_id;
    fixture.setAutoYes(pane, !fixture.autoYesPanes.has(pane));
    response = { auto_yes: fixture.autoYesPanes.has(pane) };
    setTimeout(() => window.nfn.receive(fixture.snapshot()), 2);
  }
  if (command.op === "dismiss_many") {
    response = { records: command.ids.map(id => { const record = fixture.records.get(id); record.dismissed_at = Date.now(); record.read_at = Date.now(); return record; }) };
  }
  if (command.op === "ignored_agents") response = { agents: fixture.ignoredAgents, jobs: fixture.ignoredJobs || [] };
  if (command.op === "ignore_job_success") {
    fixture.ignoredJobs = command.ignored ? [...new Set([...(fixture.ignoredJobs || []), command.job_id])] : (fixture.ignoredJobs || []).filter(job => job !== command.job_id);
    response = { records: [...fixture.records.values()].filter(record => record.request.source.job_id === command.job_id && record.request.kind === "completed").map(record => { record.ignored = command.ignored; return record; }) };
  }
  if (command.op === "ignore" || command.op === "unignore") {
    const ignored = command.op === "ignore";
    const agent = ignored ? { id: record.id, source: record.request.source, title: record.request.title } : fixture.ignoredAgents.find(agent => agent.id === command.id);
    if (ignored) fixture.ignoredAgents.push(agent);
    else fixture.ignoredAgents = fixture.ignoredAgents.filter(agent => agent.id !== command.id);
    response = { agents: fixture.ignoredAgents, records: [...fixture.records.values()].filter(record => record.request.source.pane_id === agent.source.pane_id).map(record => { record.ignored = ignored; return record; }) };
  }
  if (command.op === "respond") {
    if (fixture.responseError) {
      setTimeout(() => window.nfn.receive({ type: "response", token, error: fixture.responseError }), 1);
      return;
    }
    if (record.request.actions.find(action => action.id === command.action_id)?.kind === "focus") {
      response = { focused: true, record };
    } else if (command.action_id === "reply" && record.request.source.session_id && (record.status !== "pending" || record.dismissed_at || record.ignored)) {
      response = { record, replied: true };
    } else {
      record.status = "resolved";
      record.response = { action_id: command.action_id, text: command.text, decisions: command.decisions };
    }
  }
  if (command.op === "focus" || response.focused) {
    if (fixture.focusError) {
      setTimeout(() => window.nfn.receive({ type: "response", token, error: fixture.focusError }), 1);
      return;
    }
    response = { focused: true, record };
    if (!command.pane_id && fixture.sessionTargets?.length > 1) response = { targets: fixture.sessionTargets };
  }
  if (command.op === "list") response = { records: fixture.listRecords(command.pending_only).filter(record => (command.query || "").toLowerCase().split(/\s+/).filter(Boolean).every(term => JSON.stringify(record.request).toLowerCase().includes(term))).slice(command.offset, command.offset + 50), next_offset: command.offset + 50 };
  setTimeout(() => window.nfn.receive({ type: "response", token, value: response }), 1);
  };
  if (fixture.heldOps.has(command.op)) fixture.deferred.push({ command, complete }); else complete();
} } } };
window.fixture.record = (id, actions = 4) => ({
  id, status: "pending", read_at: null, dismissed_at: null, created_at: Date.now(),
    request: { title: "Review the launch post", body: "The launch post is ready. Review the changes and decide how to continue.\n<img src=x onerror=window.unsafeMarkup=true>", template: "review", response_destination: "agent_message", source: { pane_id: '%' + id, provider: "codex", branch: "launch", cwd: "~/projects/clawtab" },
    data: { diff: "- Previous caption\n+ New launch caption", plan: "Review the caption\nApprove publication" },
    media: [], actions: ["Approve", "Request changes", "Reject", "Later"].slice(0, actions).map((label, i) => ({ id: String(i), label, kind: "choice" })) }
});
window.fixture.listRecords = pendingOnly => {
  const items = [...window.fixture.records.values()].filter(r => !pendingOnly || (["pending", "delivering"].includes(r.status) && !r.dismissed_at && !r.ignored));
  return window.fixture.serverOrder ? items.sort((a, b) => b.created_at - a.created_at || a.id.localeCompare(b.id)) : items;
};
window.fixture.setAutoYes = (pane, enabled) => {
  if (enabled) window.fixture.autoYesPanes.add(pane); else window.fixture.autoYesPanes.delete(pane);
  if (enabled) for (const record of window.fixture.records.values()) {
    if (record.status === "pending" && record.question_id && record.request.source.pane_id === pane) record.status = "resolved";
  }
};
window.fixture.snapshot = (arrival = null) => ({ todos: window.fixture.todos, type: "snapshot", visible: true, preview: false, records: JSON.parse(JSON.stringify(window.fixture.listRecords(true).slice(0,50))), pending_count: window.fixture.listRecords(true).length, arrival, auto_yes_panes: [...window.fixture.autoYesPanes],
  settings: { ...window.fixture.settings }, platform: { displays: [{id:"test-display",name:"Test display"}] }, templates: { templates: [{ id: "review", layout: [{ type: "text", field: "body" }, { type: "row", children: [{ type: "diff", field: "data.diff" }, { type: "plan", field: "data.plan" }] }, { type: "reply" }, { type: "choices" }, { type: "logs" }] }] } });
`;
const ready = String.raw`
window.fixture.records.set("first", window.fixture.record("first"));
window.nfn.receive(window.fixture.snapshot("first"));
`;
const videoReady = String.raw`
const review = window.fixture.record("video-review");
review.request = { title: "Review the bmux post", body: "Review the copy and screen recording before posting.", template: "social-review", response_destination: "result",
  source: { pane_id: "%video-review", provider: "codex" },
  media: [{ kind: "video", src: "/fixture/review.mp4", alt: "Real bmux session preview and agent handoff" }],
  data: { targets: [{ id: "x", platform: "x", account: "@totovoto", body: "In bmux I can preview browser sessions and jump to the agent's tmux pane.\n\nhttps://bmux.cc", revision: "a".repeat(64), media_indices: [0] }] },
  actions: [{ id: "decide", kind: "choice", label: "Send platform decisions" }] };
window.fixture.records.set(review.id, review);
window.nfn.receive(window.fixture.snapshot(review.id));
`;
const native = process.argv.includes("--native");
// Tart's no-graphics mode marks every page hidden. These UI scenarios exercise a visible card.
const visibility = process.argv.includes("--headless-visible")
  ? `Object.defineProperty(document, "hidden", { configurable: true, get: () => false }); Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });\n`
  : "";
const todoFileIndex = process.argv.indexOf("--todo-data");
const todoData = todoFileIndex >= 0 ? JSON.parse(readFileSync(process.argv[todoFileIndex + 1], "utf8")) : { linked: true, note: "/notes/today.md", items: [
  { id: "release", text: "Prepare the release", group: "clawtab", depth: 0, checked: false, agent: { pane: "%42", state: "working", summary: "Checking the release artifacts" } },
  { id: "posting", text: "Verify posting", group: "clawtab", depth: 1, checked: false, agent: { pane: "%42", state: "working" } },
  { id: "screenshots", text: "Organize research screenshots", group: "gp", depth: 0, checked: false }
] };
const todoSetup = process.argv.includes("--todos") || todoFileIndex >= 0 ? `window.fixture.todos = ${JSON.stringify(todoData)}; window.nfn.receive({type:"todos",todos:window.fixture.todos});` : "";
const fixtureSetup = native ? setup.slice(0, setup.indexOf("window.webkit =")) + setup.slice(setup.indexOf("window.fixture.record")) : setup;
const reviewImage = `data:image/png;base64,${readFileSync(new URL("../../docs/readme-pics/agent-and-shell-side-by-side.png", import.meta.url)).toString("base64")}`;
const mediaFileIndex = process.argv.indexOf("--media-file");
const portraitFileIndex = process.argv.indexOf("--portrait-media-file");
const videoSetup = [[mediaFileIndex, "videoBytes"], [portraitFileIndex, "portraitVideoBytes"]].map(([index, key]) => index < 0 ? "" : `window.fixture.${key} = Uint8Array.from(atob(${JSON.stringify(readFileSync(process.argv[index + 1]).toString("base64"))}), c => c.charCodeAt(0));`).join("\n");
// Animation assertions use a fixed preference, including on CI's reduced-motion desktop.
const motionSetup = process.argv.includes("--enable-motion") ? `
const systemMatchMedia = window.matchMedia.bind(window);
window.matchMedia = query => {
  const result = systemMatchMedia(query);
  if (query === "(prefers-reduced-motion: reduce)") Object.defineProperty(result, "matches", { get: () => false });
  return result;
};` : "";
const document = read("surface.html").replace("/* NFN_CSS */", read("surface.css") + (native ? "" : "\nbody{background:#202126;padding:24px;display:flex;justify-content:center}"))
  .replace("/* NFN_SETTING_TOOLTIP_CSS */", read("setting-tooltip.css"))
  .replace("/* NFN_SETTING_HELP */", read("setting-help.json"))
  .replace("/* NFN_JS */", visibility + fixtureSetup + videoSetup + motionSetup + `\nwindow.fixture.reviewImage = ${JSON.stringify(reviewImage)};\n` + "\n/* NFN_RUNTIME */\n" + ["vendor/marked.js", "vendor/purify.js", "markdown.js", "surface.js"].map(read).join("\n") + "\n" + (process.argv.includes("--video-preview") ? videoReady : ready) + "\n" + todoSetup);
writeFileSync(process.argv[2] || fileURLToPath(new URL("./nfn-fixture.html", import.meta.url)), document);
