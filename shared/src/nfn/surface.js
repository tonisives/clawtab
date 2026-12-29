/* Shared by the daemon's WKWebView and the settings preview iframe. */
(() => {
  "use strict";
  const host = document.getElementById("surface");
  const records = new Map(), drafts = new Map(), promises = new Map();
  const replyStates = new Map();
  const historyReplySent = new Set();
  let historyRecordId = null;
  const socialDrafts = new Map();
  const sectionSelections = new Map();
  let openContext = null;
  // Submitted cards stay out of this pass until the daemon confirms their state.
  const actionsInProgress = new Map(), actionErrors = new Map(), retryIds = new Set();
  const contextErrors = new Map(), shellInputErrors = new Set();
  let reviewVersion = 0;
  let snapshot = {}, current = null, expanded = false, details = false, queue = false, history = false, preview = false;
  let renderedId = null, card = null, logTimer = null, collapseTimer = null, remaining = 8000, timerStarted = 0;
  let hovering = false, focused = false, contextRequest = null, serial = 0, placement = "right";
  let historyOffset = 0, historyItems = [], pendingOffset = 50, hasMoreHistory = false, loadingQueue = false;
  let completionTimer = null, navigating = false, unseenPending = 0;
  let menu = null;
  let queueReturnId = null;
  let settingsOpen = false, settingsBusy = false, settingsReturnExpanded = false, settingsReturnMenu = null;
  let barActions = null;
  const pendingCopies = new Map();
  let copySequence = 0;
  let copiedNoticeTimer = null;
  let explicitOpen = false, presented = false, hiddenByUser = false;
  let geometry = {}, layoutAnimation = null, contentAnimations = [], lastSize = "", renderedLayout = "";
  let resizedSize = null, resizing = null, resizeRightOffset = 0;
  let nativeWindowFocus = null;
  let watchedPane = null, paneWatchRevision = 0, messagePaneFocused = false, showFocusedPane = false;
  const autoYesBusy = new Set();
  const openingSessions = new Set();
  const viewedPinnedCompletions = new Set();
  const sessionTargets = new Map();
  const remoteMedia = new Map();
  const selectedNotifications = new Set();
  let bulkBusy = false, queueError = "";
  let ignoredOpen = false, ignoredAgents = [], ignoredBusy = false;
  let ignoredJobs = [], ignoredJobsLoaded = false;
  let settingsTab = "appearance";
  let queueQuery = "", queueCursor = null, queueCount = "";
  let checkMode = false, savedBarView = null, queueRestore = null;
  let searchItems = [], searchOffset = 0, searchMore = false, searchBusy = false, searchVersion = 0, searchTimer = null;
  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const arrivalClaws = [{"d":"M625 130 L588 156 L536 197 L474 251 L420 301 L404 314 L400 318 L396 324 L392 337 L384 353 L370 367 L348 382 L342 394 L298 464 L250 552 L250 554 L238 576 L238 578 L228 597 L224 608 L210 635 L190 689 L190 691 L204 676 L220 652 L260 597 L276 577 L280 570 L284 565 L320 518 L328 511 L360 472 L362 471 L364 467 L378 454 L408 430 L416 408 L416 405 L426 384 L436 374 L454 360 L462 344 L484 317 L488 310 L492 305 L514 276 L516 275 L518 271 L558 221 L560 217 L622 141 L626 135 L626 131Z","top":[625,130],"bottom":[190,691]},{"d":"M778 185 L734 216 L680 256 L602 319 L566 350 L552 360 L548 367 L536 391 L532 396 L518 409 L492 422 L490 424 L482 436 L430 500 L398 545 L394 549 L342 630 L302 700 L268 767 L244 820 L238 836 L240 837 L241 838 L242 837 L250 828 L258 815 L320 731 L384 650 L460 561 L466 555 L498 533 L504 523 L504 521 L512 505 L516 499 L546 464 L550 456 L560 440 L564 436 L582 425 L586 421 L646 348 L648 347 L650 343 L658 335 L720 260 L722 259 L726 253 L766 207 L778 191 L780 186Z","top":[778,185],"bottom":[241,838]},{"d":"M821 324 L768 363 L682 432 L648 457 L646 459 L634 484 L618 498 L592 512 L590 515 L504 631 L502 634 L466 689 L430 749 L410 788 L412 792 L506 691 L596 600 L624 574 L650 557 L660 531 L666 521 L676 511 L690 501 L694 497 L700 488 L712 472 L720 463 L738 438 L816 338 L822 328 L822 325Z","top":[821,324],"bottom":[411,792]}];
  let arrivalTimer = null, arrivalIcon = null, lastArrivalId = null;
  const arrivalDuration = 2500;
  const arrivalClamp = value => Math.max(0, Math.min(1, value));
  function arrivalSpring(frame, damping, stiffness, mass = 1) {
    if (frame <= 0) return 0;
    const t = frame / 60, decay = damping / (2 * mass), frequency = Math.sqrt(stiffness / mass - decay * decay);
    return 1 - Math.exp(-decay * t) * (Math.cos(frequency * t) + decay / frequency * Math.sin(frequency * t));
  }
  function arrivalEase(value, x1, y1, x2, y2) {
    const x = arrivalClamp(value), curve = (t, a, b) => 3 * (1 - t) ** 2 * t * a + 3 * (1 - t) * t * t * b + t ** 3;
    let low = 0, high = 1;
    for (let i = 0; i < 16; i++) { const mid = (low + high) / 2; if (curve(mid, x1, x2) < x) low = mid; else high = mid; }
    return curve((low + high) / 2, y1, y2);
  }
  function arrivalFrame(icon, frame) {
    const pop = arrivalSpring(frame, 14, 180), expand = arrivalSpring(frame - 26, 11, 120, .9);
    const scale = frame >= 150 ? 1 : .36 * pop + .64 * expand;
    const jolt = Math.sin(arrivalSpring(frame - 60, 9, 260) * Math.PI) * (1 - arrivalClamp((frame - 60) / 26)) ** 2;
    const rise = arrivalEase((frame - 82) / 16, .2, .8, .3, 1);
    const height = frame >= 150 ? 0 : rise * (1 - arrivalSpring(frame - 98, 10, 210));
    const lift = -64 * height, clawScale = 1 + .06 * height;
    const thump = frame >= 105 && frame < 135 ? Math.sin(arrivalSpring(frame - 105, 8, 300) * Math.PI) * (1 - arrivalClamp((frame - 105) / 30)) : 0;
    icon.querySelector('.arrival-tile').setAttribute('transform', `translate(${-10 * jolt} ${10 * jolt}) rotate(${-2.2 * jolt} 512 512) translate(512 512) scale(${scale * (1 + .02 * thump)} ${scale * (1 - .03 * thump)}) translate(-512 -512)`);
    const shadow = icon.querySelector('.arrival-shadow feDropShadow');
    shadow.setAttribute('dx', -6 * Math.max(height, 0)); shadow.setAttribute('dy', 6 + 40 * Math.max(height, 0));
    shadow.setAttribute('stdDeviation', 5 + 16 * Math.max(height, 0)); shadow.setAttribute('flood-opacity', .35 + .25 * Math.max(height, 0));
    arrivalClaws.forEach((claw, i) => {
      const start = 56 + i * 4, progress = arrivalEase((frame - start) / 13, .55, 0, .25, 1);
      icon.querySelector(`[data-cut="${i}"]`).setAttribute('stroke-dasharray', `${frame >= 150 ? 1 : progress} 2`);
      icon.querySelector(`[data-claw="${i}"]`).setAttribute('transform', `translate(${-lift * .25} ${lift}) scale(${clawScale})`);
      const glint = icon.querySelector(`[data-glint="${i}"]`), [tx, ty] = claw.top, [bx, by] = claw.bottom;
      const fade = arrivalClamp((frame - start) / 2) * (1 - arrivalClamp((frame - start - 13) / 7));
      glint.setAttribute('opacity', frame >= 150 ? 0 : fade);
      glint.setAttribute('transform', `translate(${tx + (bx - tx) * progress} ${ty + (by - ty) * progress})`);
    });
    icon.dataset.frame = String(frame);
  }
  function arrivalLogo() {
    const svg = (tag, attributes = {}) => { const node = document.createElementNS('http://www.w3.org/2000/svg', tag); for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value); return node; };
    const icon = svg('svg', {viewBox: '0 0 1024 1024', class: 'brand-icon claw-arrival', 'aria-hidden': 'true'});
    const defs = svg('defs'), gradient = svg('linearGradient', {id: 'arrival-fill', x1: 0, y1: 0, x2: 1, y2: 1});
    gradient.append(svg('stop', {offset: 0, 'stop-color': '#5659B6'}), svg('stop', {offset: 1, 'stop-color': '#4A4DA6'}));
    const filter = svg('filter', {id: 'arrival-shadow', class: 'arrival-shadow', x: '-50%', y: '-50%', width: '200%', height: '200%'});
    filter.append(svg('feDropShadow', {dx: 0, dy: 6, stdDeviation: 5, 'flood-color': '#14143f', 'flood-opacity': .4}));
    defs.append(gradient, filter); icon.append(defs);
    const tile = svg('g', {class: 'arrival-tile'}); tile.append(svg('rect', {width: 1024, height: 1024, rx: 228, fill: 'url(#arrival-fill)'}));
    arrivalClaws.forEach((claw, i) => {
      const [tx, ty] = claw.top, [bx, by] = claw.bottom, ex = (bx - tx) * .08, ey = (by - ty) * .08;
      const mask = svg('mask', {id: `arrival-cut-${i}`, maskUnits: 'userSpaceOnUse', x: -200, y: -200, width: 1424, height: 1424});
      mask.append(svg('path', {'data-cut': i, d: `M${tx - ex} ${ty - ey} Q${(tx + bx) / 2 - 70} ${(ty + by) / 2 - 20} ${bx + ex} ${by + ey}`, pathLength: 1, stroke: '#fff', 'stroke-width': 300, fill: 'none', 'stroke-dasharray': '1 2'})); defs.append(mask);
      const group = svg('g', {mask: `url(#arrival-cut-${i})`});
      group.append(svg('path', {d: claw.d, fill: '#2B2C6E'}), svg('path', {'data-claw': i, d: claw.d, fill: '#fff', filter: 'url(#arrival-shadow)'})); tile.append(group);
      const glint = svg('g', {'data-glint': i, opacity: 0});
      glint.append(svg('circle', {r: 24, fill: '#cfd1ff', opacity: .4}), svg('circle', {r: 9, fill: '#fff'})); tile.append(glint);
    });
    icon.append(tile); arrivalFrame(icon, 150); return icon;
  }
  function stopArrivalAnimation() {
    clearTimeout(arrivalTimer); arrivalTimer = null;
    if (arrivalIcon) { arrivalFrame(arrivalIcon, 150); arrivalIcon.dataset.arrival = 'settled'; arrivalIcon.closest('.brand')?.classList.remove('arriving'); arrivalIcon = null; }
  }
  function animateArrival() {
    stopArrivalAnimation();
    const icon = host.querySelector('.claw-arrival');
    if (!icon || host.classList.contains('empty')) return;
    if (reducedMotion.matches || geometry.reduce_motion) return;
    icon.closest('.brand').classList.add('arriving');
    arrivalIcon = icon; icon.dataset.arrival = 'playing';
    const started = performance.now();
    // Passive WKWebView panels can suspend native timelines. Use elapsed time.
    function advance() {
      const elapsed = Math.min(arrivalDuration, performance.now() - started);
      arrivalFrame(icon, elapsed * .06);
      if (elapsed >= arrivalDuration) stopArrivalAnimation(); else arrivalTimer = setTimeout(advance, 16);
    }
    advance();
  }
  reducedMotion.addEventListener('change', () => { if (reducedMotion.matches) stopArrivalAnimation(); });

  let todosOpen = false, todoData = { items: [] }, todoError = "", todoBusy = false, todoOptionsOpen = false, todoAddOpen = false;
  const todoDraft = { text: "", group: "", cwd: "", note: null, agents: null };
  function todoItems() { return todoData.items || []; }
  function toggleTodos() {
    if (todosOpen) { todosOpen = false; collapse(true); return; }
    leaveSettings(); pauseTimer(); stopContext();
    todoAddOpen = false; todosOpen = true; hiddenByUser = false; explicitOpen = true; expanded = true;
    queue = false; current = null; details = false; menu = null;
    native({ native: "presentation", active: true }); render();
    if (!preview) call({ op: "todos" }).then(value => { todoData = value; render(); }).catch(error => { todoError = error.message; render(); });
  }
  async function todoAction(command) {
    if (todoBusy) return;
    todoBusy = true; todoError = ""; render();
    try {
      const result = await call(command);
      if (result.items) todoData = result;
      if (command.op === "todo_add") { todoDraft.text = ""; todoAddOpen = false; }
    } catch (error) { todoError = String(error.message || error); }
    finally { todoBusy = false; render(); }
  }
  function todoInput(label, key, placeholder) {
    if (todoDraft[key] == null) todoDraft[key] = todoData[key] || "";
    const input = el("input"); input.value = todoDraft[key]; input.placeholder = placeholder;
    input.setAttribute("aria-label", label);
    input.addEventListener("input", () => { todoDraft[key] = input.value; });
    return input;
  }
  function renderTodos() {
    let view = host.querySelector(".todo-view");
    const signature = JSON.stringify([todoData, todoBusy, todoError, todoAddOpen]);
    if (view?._signature === signature) return view;
    const scroll = view?.querySelector(".todo-items")?.scrollTop || 0;
    const focusedKey = document.activeElement?.getAttribute("aria-label"), selection = document.activeElement?.selectionStart;
    view?.remove(); view = el("section", "todo-view"); view._signature = signature;
    view.setAttribute("aria-label", "Tasks");
    const items = todoItems(), done = items.filter(item => item.checked).length;
    const heading = el("div", "todo-heading");
    heading.append(el("h1", "", "Tasks"), el("span", "hint", `${done} / ${items.length} complete`)); view.append(heading);
    const refresh = button(todoBusy ? "Refreshing..." : "Refresh agents", () => todoAction({ op: "todo_refresh" }), "utility todo-refresh");
    refresh.disabled = todoBusy; if (!mobileHost()) heading.append(refresh);
    heading.append(button(todoAddOpen ? "Cancel" : "+", () => { todoAddOpen = !todoAddOpen; render(); if (todoAddOpen) host.querySelector('.todo-add input')?.focus(); }, "utility todo-add-toggle"));
    heading.querySelector(".todo-add-toggle")?.setAttribute("aria-label", todoAddOpen ? "Cancel new task" : "Add task");
    if (todoData.linked && !mobileHost()) {
      const source = el("div", "hint todo-source", `Synced with ${todoData.note}`); source.title = todoData.note; view.append(source);
    }
    const notice = el("div", "notice", todoError || todoData.error); notice.setAttribute("role", "status"); view.append(notice);
    const list = el("div", "todo-items");
    let group = null;
    const stateNames = { working: "Working", started: "Agent started", done: "Agent finished · awaiting review", blocked: "Blocked" };
    for (const item of items) {
      if (item.group !== group) {
        group = item.group;
        const groupItems = items.filter(task => task.group === group);
        list.append(el("h2", "todo-group", `${group} · ${groupItems.filter(task => task.checked).length}/${groupItems.length}`));
      }
      const row = el("div", `todo-row ${item.checked ? "complete" : ""}`);
      row.style.paddingLeft = `${12 + Math.min(item.depth, 4) * 14}px`;
      const checkbox = el("input"); checkbox.type = "checkbox"; checkbox.checked = item.checked;
      checkbox.disabled = todoBusy; checkbox.setAttribute("aria-label", `Complete ${item.text}`);
      checkbox.addEventListener("change", () => todoAction({ op: "todo_update", id: item.id, checked: checkbox.checked }));
      const body = el("div", "todo-body"); body.append(el("div", "todo-title", item.text));
      const agent = item.agent;
      if (agent) {
        body.append(el("div", `todo-state ${agent.state || ""}`, item.checked ? "Complete" : agent.connected === false ? "Agent not found" : stateNames[agent.state] || "Agent linked"));
        if (agent.summary || agent.blocker) body.append(el("div", "hint todo-summary", agent.blocker || agent.summary));
      }
      row.append(checkbox, body);
      if (agent?.pane) {
        const open = button("Open agent", () => todoAction({ op: "todo_focus", id: item.id }), "utility todo-agent"); open.disabled = todoBusy; row.append(open);
      } else if (!item.checked) {
        const start = button("Start agent", () => {
          if (!todoDraft.cwd.trim()) { todoOptionsOpen = true; todoAddOpen = true; todoError = "Enter the agent working directory below first"; render(); return; }
          todoAction({ op: "todo_start", id: item.id, cwd: todoDraft.cwd });
        }, "utility todo-agent"); start.disabled = todoBusy; row.append(start);
      }
      list.append(row);
    }
    if (!items.length) list.append(el("p", "hint", "Add a task or link a Markdown checklist below."));
    view.append(list);
    const form = el("form", "todo-add");
    const text = todoInput("New task", "text", "Add a task"); text.required = true;
    const groupInput = todoInput("Task group", "group", "ClawTab group / tmux session"); groupInput.required = true; groupInput.setAttribute("list", "todo-groups");
    const groups = el("datalist"); groups.id = "todo-groups";
    for (const name of new Set(items.map(item => item.group))) { const option = el("option"); option.value = name; groups.append(option); }
    const add = button(todoBusy ? "Saving..." : "Add task", () => {}, "primary"); add.type = "submit"; add.disabled = todoBusy;
    form.append(text, groupInput, groups, add);
    if (mobileHost()) form.append(todoInput("Agent working directory", "cwd", "Working directory"));
    form.addEventListener("submit", event => { event.preventDefault(); todoAction({ op: "todo_add", text: todoDraft.text, group: todoDraft.group }); });
    form.hidden = !todoAddOpen; view.append(form);
    const options = el("details", "todo-options"); options.open = todoOptionsOpen; options.addEventListener("toggle", () => { todoOptionsOpen = options.open; }); options.append(el("summary", "hint", "Source and agent settings"));
    options.append(el("label", "hint", "Working directory for new Codex agents"), todoInput("Agent working directory", "cwd", "/path/to/project"));
    options.append(el("p", "hint", "Start agent opens a tmux window in the task's group using Codex Sol 6.1 with high reasoning."));
    if (!snapshot.remote) {
      options.append(todoInput("Markdown source path", "note", todoData.note || "/path/to/tasks.md"), todoInput("Agent mapping path", "agents", "Optional /path/to/agents.json"));
      const link = button("Link Markdown checklist", () => todoAction({ op: "todo_link", note: todoDraft.note || "", agents: todoDraft.agents || null })); link.disabled = todoBusy; options.append(link);
    }
    if (!mobileHost()) view.append(options);
    view._restoreFocus = () => {
      list.scrollTop = scroll;
      if (focusedKey) {
        const input = [...view.querySelectorAll("input")].find(input => input.getAttribute("aria-label") === focusedKey);
        if (input && !input.disabled) { input.focus({ preventScroll: true }); if (input.type !== "checkbox" && selection != null) input.setSelectionRange(selection, selection); }
      }
    };
    return view;
  }
  function updateTodoRing(top) {
    let control = top.querySelector(".todo-toggle");
    if (!control) { control = button("", toggleTodos, "utility todo-toggle"); top.append(control); }
    const items = todoItems(), done = items.filter(item => item.checked).length;
    control.setAttribute("aria-label", `Tasks: ${done} of ${items.length} complete`);
    control.setAttribute("aria-pressed", String(todosOpen)); control.title = "Tasks";
    control.replaceChildren();
    const ring = el("span", "todo-ring"); ring.style.setProperty("--todo-progress", `${items.length ? done / items.length * 360 : 0}deg`);
    ring.append(el("span", "", String(items.length - done))); control.append(ring);
  }

  function native(value) {
    if (snapshot.demo && value.native === "external_link") return;
    if (window.webkit?.messageHandlers?.nfn) window.webkit.messageHandlers.nfn.postMessage(value);
    else if (window.ReactNativeWebView) window.ReactNativeWebView.postMessage(JSON.stringify({ nfn: value }));
    else if (window.parent !== window) window.parent.postMessage({ nfn: value }, "*");
  }
  function call(command) {
    if (preview) {
      if (command.op === "context") return Promise.resolve({ id: command.id, log: "Reviewing the draft...\nPreview ready for your decision.", source: records.get(command.id)?.request.source || {}, models: [], plugins: [] });
      if (["read", "dismiss"].includes(command.op)) return Promise.resolve({});
      native({ preview_action: command }); return Promise.resolve({ preview: true });
    }
    const token = String(++serial);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { promises.delete(token); reject(new Error("No response from daemon; check the request before trying again")); }, 65000);
      promises.set(token, { resolve, reject, timer }); native({ token, command });
    });
  }
  function el(tag, className, text) {
    const node = document.createElement(tag); if (className) node.className = className;
    if (text != null) node.textContent = text; return node;
  }
  function button(text, action, className = "") {
    const node = el("button", className, text); node.type = "button";
    node.addEventListener("click", action); return node;
  }
  function externalLink(text, href, className = "") {
    const link = el("a", className, text);
    link.href = href; link.target = "_blank"; link.rel = "noopener noreferrer";
    link.addEventListener("click", event => {
      event.preventDefault(); event.stopPropagation();
      native({ native: "external_link", text: href });
    });
    return link;
  }
  const messageDateFormat = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  function messageTimestamp(record) {
    const date = new Date(record.created_at);
    const node = el("time", "message-timestamp", messageDateFormat.format(date));
    node.dateTime = date.toISOString(); node.title = date.toLocaleString();
    updateTimestamp(node);
    return node;
  }
  function relativeTimestamp(record) {
    const node = messageTimestamp(record); node.classList.add("relative-time");
    updateTimestamp(node); return node;
  }
  function updateTimestamp(node) {
    const age = Math.max(0, (Date.now() - Date.parse(node.dateTime)) / 1000);
    node.dataset.age = age < 3600 ? "fresh" : age < 86400 ? "today" : "older";
    if (!node.classList.contains("relative-time")) return;
    const unit = [[604800, "w"], [86400, "d"], [3600, "h"], [60, "m"]].find(([seconds]) => age >= seconds);
    node.textContent = unit ? `${Math.floor(age / unit[0])}${unit[1]}` : "jn";
  }
  setInterval(() => { host.querySelectorAll(".message-timestamp").forEach(updateTimestamp); syncMobileChrome(); }, 30000);
  function iconButton(label, path, action, className = "") {
    const control = button("", action, `utility icon-button ${className}`);
    control.setAttribute("aria-label", label); control.title = label;
    control.append(strokeIcon(path));
    return control;
  }
  function strokeIcon(path) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 24 24"); svg.setAttribute("fill", "none"); svg.setAttribute("stroke", "currentColor"); svg.setAttribute("stroke-width", "2"); svg.setAttribute("stroke-linecap", "round"); svg.setAttribute("stroke-linejoin", "round"); svg.setAttribute("aria-hidden", "true");
    const shape = document.createElementNS(svg.namespaceURI, "path"); shape.setAttribute("d", path); svg.append(shape);
    return svg;
  }
  function openMenuIndicator(control) {
    control.querySelector(".open-chevron")?.remove();
    const icon = strokeIcon("m6 9 6 6 6-6"); icon.classList.add("open-chevron"); control.append(icon);
  }
  function pending(record) { return record.status === "pending" || record.status === "delivering"; }
  function pinIndicator() {
    const marker = el("span", "pinned-session"); marker.title = "Pinned session";
    marker.setAttribute("role", "img"); marker.setAttribute("aria-label", "Pinned session");
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 448 512"); svg.setAttribute("fill", "currentColor");
    svg.setAttribute("stroke", "currentColor"); svg.setAttribute("stroke-width", "0");
    svg.setAttribute("stroke-linecap", "round"); svg.setAttribute("stroke-linejoin", "round"); svg.setAttribute("aria-hidden", "true");
    const shape = document.createElementNS(svg.namespaceURI, "path");
    shape.setAttribute("d", "M320 32H128v32h32v160l-64 64v32h112v128l16 32 16-32V320h112v-32l-64-64V64h32Z");
    svg.append(shape); marker.append(svg); return marker;
  }
  function hasAgent(record) { const source = record.request.source; return Boolean(source?.pane_id && (source.agent_pid || source.provider || record.question_id)); }
  function pendingRecords(includeActions = false) { return [...records.values()].filter(r => pending(r) && !r.dismissed_at && !r.ignored && (includeActions || !actionInProgress(r))).sort((a, b) => a.created_at - b.created_at); }
  function agentKey(record) {
    const source = record.request.source || {};
    if (!source.pane_id && !(source.job_id && source.run_id)) return null;
    return JSON.stringify([record.machine_id, source.pane_id, source.session_id, source.agent_pid,
      source.agent_started_at, source.job_id, source.run_id]);
  }
  function threadKey(record) {
    if (record.request.deliver_at) return JSON.stringify([record.machine_id, "reminder", record.id]);
    if (record.request.template === "social-review" || (record.request.data?.outreach || record.request.data?.sections)) return JSON.stringify([record.machine_id, "review", record.id]);
    const job = record.request.source?.job_id;
    return job ? JSON.stringify([record.machine_id, "job", job]) : agentKey(record);
  }
  function messageOrder(a, b) { return a.created_at - b.created_at || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0); }
  function actionInProgress(record) {
    if (actionsInProgress.has(record.id)) return true;
    const key = threadKey(record);
    return key && [...actionsInProgress.keys()].some(id => {
      const handled = records.get(id);
      return handled && threadKey(handled) === key && messageOrder(record, handled) <= 0;
    });
  }
  function pendingCards() {
    const threads = new Map();
    for (const record of pendingRecords().sort(messageOrder)) threads.set(threadKey(record) || record.id, record);
    return [...threads.values()].sort(messageOrder);
  }
  function navigationCards() {
    const items = pendingCards(), viewed = records.get(current);
    // A received update must not remove the page under the user's finger,
    // including when the host supersedes the message being read.
    if (mobileHost() && viewed && !viewed.dismissed_at && !viewed.ignored && !actionInProgress(viewed)
      && !items.some(record => record.id === viewed.id)) items.push(viewed);
    return items.sort(messageOrder);
  }
  function priorityCompletion(items) {
    return items.find(record => record.id !== current && record.pinned && !record.read_at
      && !viewedPinnedCompletions.has(record.id) && record.request.data?.event === "agent_finished");
  }
  function navigationTarget(items, step) {
    const index = items.findIndex(record => record.id === current);
    return priorityCompletion(items) || (step > 0 && items.find(record => record.id !== current && retryIds.has(record.id)))
      || items[(Math.max(index, 0) + step + items.length) % items.length];
  }
  function cardMessages(record) {
    const key = threadKey(record);
    return [...records.values()].filter(item => item.id === record.id || (key && threadKey(item) === key
      && pending(item) && !item.dismissed_at && !item.ignored && messageOrder(item, record) < 0)).sort(messageOrder);
  }
  function cardSignature(record) { return JSON.stringify([cardMessages(record).map(item => [item.id, item.created_at, item.request]), template(record), record.details_available, record.pinned, record.response, ignoredJobs.includes(record.request.source?.job_id)]); }
  function pendingCount() { return pendingCards().length + unseenPending; }
  function updateUnseenPending() {
    const incoming = new Set((snapshot.records || []).map(record => record.id));
    const knownPending = pendingRecords(true).filter(record => incoming.has(record.id) || !actionsInProgress.has(record.id));
    unseenPending = Math.max(0, (snapshot.pending_count || 0) - knownPending.length);
  }
  function addPendingPage(result) {
    const before = pendingRecords(true).length;
    for (const record of result.records || []) records.set(record.id, record);
    unseenPending = Math.max(0, unseenPending - (pendingRecords(true).length - before));
    pendingOffset = result.next_offset || pendingOffset + 50;
    if ((result.records?.length || 0) < 50) unseenPending = 0;
  }
  const mobileShellCache = new Map(), mobileShellContexts = new Map();
  const mobileContextRequests = new Map(), mobileShellCapturedAt = new Map(), mobilePreloadAttempts = new Map();
  let mobilePreloads = 0;
  let shellReply = false, shellSending = false, shellInputTimer = null, lastMobileChrome = "", mobileArrival = 0, receivedMobileSnapshot = false;
  const shellInputQueue = [];
  let shellEchoTimers = [], shellInputRevision = 0;
  const mobileHost = () => Boolean(window.ReactNativeWebView);
  function captureMobileShell(id, useCache = false) {
    if (useCache && mobileShellContexts.has(id) && Date.now() - mobileShellCapturedAt.get(id) < 15000) {
      return Promise.resolve(mobileShellContexts.get(id));
    }
    if (mobileContextRequests.has(id)) return mobileContextRequests.get(id);
    const request = call({ op: "context", id }).then(value => {
      mobileShellCache.set(id, value.log); mobileShellContexts.set(id, value); mobileShellCapturedAt.set(id, Date.now());
      return value;
    }).finally(() => mobileContextRequests.delete(id));
    mobileContextRequests.set(id, request);
    return request;
  }
  function preloadMobileShells() {
    if (!snapshot.remote || preview || document.hidden || !snapshot.visible || hiddenByUser || settingsOpen || todosOpen || !queue && !current) return;
    const now = Date.now();
    for (const record of pendingCards().reverse()) {
      if (mobilePreloads >= 2) break;
      const id = record.id;
      if (id === current || !hasBlock(template(record).layout, "logs") || record.details_available === false || mobileContextRequests.has(id)
        || now - (mobileShellCapturedAt.get(id) || 0) < 15000 || now - (mobilePreloadAttempts.get(id) || 0) < 15000) continue;
      mobilePreloadAttempts.set(id, now); mobilePreloads++;
      captureMobileShell(id).catch(() => {}).finally(() => { mobilePreloads--; preloadMobileShells(); });
    }
  }
  // The native title bar replaces the card heading and its options menu.
  function mobileMessage(record) {
    const source = record.request.source || {};
    const heading = hasAgent(record) && !Array.isArray(record.request.data?.sections) ? sourceHeading(record) : { title: record.request.title };
    return { id: record.id, title: heading.title, pinned: Boolean(record.pinned),
      detail: [heading.group, card?.querySelector(".heading .message-timestamp")?.textContent, card?._status.textContent].filter(Boolean).join(" · "),
      pane: source.pane_id, cwd: source.cwd, model: source.model, window: source.window_name,
      can_ignore: Boolean(agentKey(record)),
      agent_ignored: ignoredAgents.some(item => agentKey({ machine_id: item.machine_id, request: { source: item.source } }) === agentKey(record)),
      job: source.job_id, job_ignored: ignoredJobs.includes(source.job_id) };
  }
  function syncMobileChrome() {
    if (!mobileHost()) return;
    const items = navigationCards(), index = items.findIndex(record => record.id === current);
    const state = { screen: todosOpen ? "tasks" : settingsOpen ? "settings" : queue ? "list" : current ? "message" : "list",
      counter: current && index >= 0 ? (index + 1) + " / " + (items.length + unseenPending) : pendingCount() + " pending",
      pending: pendingCount(), canNavigate: Boolean(current && items.length > 1), reply: shellReply, arrival: mobileArrival,
      message: current && records.has(current) && !queue && !settingsOpen && !todosOpen ? mobileMessage(records.get(current)) : null };
    const signature = JSON.stringify(state);
    if (signature !== lastMobileChrome) { lastMobileChrome = signature; native({ native: "chrome", ...state }); }
  }
  function followMobileShell() {
    if (mobileHost() && details && card?._followLogs && !hasLogSelection(card._logs)) {
      card._content.scrollTop = card._content.scrollHeight;
    }
  }
  async function flushShellInput() {
    shellInputTimer = null;
    if (shellSending || !shellInputQueue.length) return;
    shellSending = true;
    const item = shellInputQueue.shift();
    try {
      const value = await call({ op: "shell_input", ...item });
      shellInputRevision++;
      if (typeof value?.log === "string" && current === item.id) showLog(value.log);
      if (shellInputErrors.delete(item.id)) { actionErrors.delete(item.id); if (current === item.id) updateCard(); }
    }
    catch (error) { shellInputErrors.add(item.id); showError(new Error("Input was not sent: " + String(error.message || error)), item.id); }
    finally {
      shellSending = false;
      if (shellInputQueue.length) flushShellInput();
      else followShellEcho(item.id);
    }
  }
  // Programs redraw a moment after they receive a key. Check again soon instead
  // of waiting for the regular one-second refresh.
  function followShellEcho(id) {
    shellEchoTimers.forEach(clearTimeout);
    shellEchoTimers = [0, 80, 200, 450].map(delay => setTimeout(() => { if (current === id) refreshContext(); }, delay));
  }
  function sendShellInput(text) {
    if (!text || !current) return;
    const last = shellInputQueue.at(-1);
    if (last?.id === current) last.text += text;
    else shellInputQueue.push({ id: current, text });
    // Keys typed while a request is in flight are sent together after it.
    if (!shellSending && !shellInputTimer) shellInputTimer = setTimeout(flushShellInput, 0);
  }
  function setShellReply(open) {
    if (!card || !records.get(current)?.request.source?.pane_id) return;
    shellReply = open;
    if (open) {
      clearTimeout(completionTimer); pauseTimer(); expanded = true; details = true; syncCardDetails(records.get(current));
      if (!snapshot.native_keyboard && !card._shellInput) {
        const input = el("textarea", "shell-keyboard");
        input.setAttribute("aria-label", "Type into shell");
        input.setAttribute("autocapitalize", "none"); input.setAttribute("autocorrect", "off"); input.spellcheck = false;
        let previous = "";
        input.addEventListener("input", event => {
          if (event.isComposing) return;
          const value = input.value;
          let prefix = 0; while (prefix < value.length && prefix < previous.length && value[prefix] === previous[prefix]) prefix++;
          sendShellInput("\x7f".repeat(Array.from(previous.slice(prefix)).length) + value.slice(prefix).replace(/\n/g, "\r"));
          previous = value;
        });
        input.addEventListener("keydown", event => {
          if (event.isComposing || event.metaKey) return;
          const control = event.ctrlKey && /^[a-z@\[\]\\^_]$/i.test(event.key)
            ? String.fromCharCode(event.key.toUpperCase().charCodeAt(0) & 31) : null;
          const keys = { Backspace: "\x7f", Enter: "\r", ArrowUp: "\x1b[A", ArrowDown: "\x1b[B", ArrowRight: "\x1b[C", ArrowLeft: "\x1b[D", Escape: "\x1b", Tab: "\t" };
          const text = control ?? keys[event.key];
          if (text) { event.preventDefault(); event.stopPropagation(); sendShellInput(text); }
        });
        card.append(input); card._shellInput = input;
      }
    }
    host.classList.toggle("shell-reply", open);
    if (open) {
      card._followLogs = true; followMobileShell();
      if (snapshot.native_keyboard) native({ native: "shell_keyboard", active: true });
      else card._shellInput.focus({ preventScroll: true });
      startContext();
      requestAnimationFrame(followMobileShell);
    } else {
      card._shellInput?.blur();
      if (snapshot.native_keyboard) native({ native: "shell_keyboard", active: false });
      render(false);
    }
    syncMobileChrome(); size();
  }
  window.addEventListener("resize", () => { requestAnimationFrame(followMobileShell); });
  window.addEventListener("message_layout", followMobileShell);
  function stripAnsi(text) { return String(text || "").replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "").replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, ""); }
  const ansiCodes = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g;
  const edgeSpace = "(?:[ \\t]|\\x1b\\[[0-?]*[ -/]*[@-~]|\\x1b\\][^\\x07\\x1b]*(?:\\x07|\\x1b\\\\))+";
  const leadingSpace = new RegExp("^" + edgeSpace), trailingSpace = new RegExp(edgeSpace + "$");
  const keepCodes = text => (text.match(ansiCodes) || []).join("");
  function textColumns(text) {
    let columns = 0;
    for (const char of text) {
      if (/\p{M}|\u200d|\ufe0f/u.test(char)) continue;
      columns += /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe6f\uff00-\uff60\uffe0-\uffe6]|\p{Emoji_Presentation}/u.test(char) ? 2 : 1;
    }
    return columns;
  }
  const terminalRule = text => /^─{20}/.test(text) && !/[│┌┬┐├┼┤└┴┘]/.test(text);
  const terminalTable = text => /^\s*[│┌├└].*[│┐┤┘]$/.test(text || "");
  // Claude Code breaks its text at the width of the host pane, so tmux sees hard
  // line breaks. Join those rows again to let them wrap at the width shown here.
  function joinClaudeRows(lines) {
    const rows = lines.map(line => stripAnsi(line).trimEnd());
    const columns = rows.findLast(terminalRule)?.length;
    if (!columns || !rows.some(row => /^\s*[⏺●⎿❯]/.test(row))) return lines;
    const marker = /^\s*(?:[-*•⏺●⎿❯✻✽※☐☒✔]|\d+[.)]|\[.\])\s+/, fixed = /[─│┌┬┐├┼┤└┴┘╭╮╰╯]|^\s*\d+ +[+-]? /;
    const joined = [];
    let indent = 0;
    rows.forEach((row, index) => {
      const previous = rows[index - 1], next = row.trimStart(), spaces = row.length - next.length;
      const continues = previous && next && spaces > 0 && spaces === indent && !marker.test(row)
        && !fixed.test(row) && !fixed.test(previous) && !/[;{}]$/.test(previous)
        && textColumns(previous) > columns / 2 && textColumns(previous) <= columns && textColumns(previous) + 1 + textColumns(next.split(" ", 1)[0]) > columns - 2;
      if (!continues) {
        indent = marker.exec(row)?.[0].length ?? spaces;
        joined.push(lines[index]);
        return;
      }
      // A word longer than the row is split without a space.
      const split = textColumns(previous) === columns && !previous.trimStart().includes(" ");
      joined.push(joined.pop().replace(trailingSpace, keepCodes) + (split ? "" : " ") + lines[index].replace(leadingSpace, keepCodes));
    });
    return joined;
  }
  // Full-screen agents keep their input at the bottom of the host pane. The unused
  // rows above it can fill a phone screen, so keep at most two of them.
  function limitBlankRows(lines) {
    const kept = [];
    let blank = 0, codes = "";
    for (const line of lines) {
      blank = stripAnsi(line).trim() ? 0 : blank + 1;
      if (blank > 2) { codes += keepCodes(line); continue; }
      kept.push(codes + line); codes = "";
    }
    return kept;
  }
  // Programs often print an address without marking it as a link.
  function linkedText(part, rows, row) {
    const pieces = []; let last = 0;
    for (const match of part.matchAll(/https?:\/\/[^\s<>"'`│┃|]+/g)) {
      let shown = match[0].replace(/[.,;:!?*]+$/, "");
      for (const [open, close] of [["(", ")"], ["[", "]"]]) {
        while (shown.endsWith(close) && shown.split(close).length > shown.split(open).length) shown = shown.slice(0, -1);
      }
      let href = shown;
      // An address that fills its row continues on the next one.
      const width = Math.max(...rows.map(text => text.length));
      if (match[0] === shown && rows[row].endsWith(shown) && rows[row].length >= width - 1) {
        href += rows[row + 1]?.match(/^\s*([^\s<>"'`│┃|]+)/)?.[1] || "";
      }
      try { new URL(href); } catch { continue; }
      if (match.index > last) pieces.push(el("span", "", part.slice(last, match.index)));
      pieces.push(externalLink(shown, href));
      last = match.index + shown.length;
    }
    if (!pieces.length) return el("span", "", part);
    if (last < part.length) pieces.push(el("span", "", part.slice(last)));
    const node = el("span");
    for (const piece of pieces) node.append(piece);
    return node;
  }
  function renderAnsi(parent, raw) {
    // Match the palette in shared/util/ansi.ts, using text nodes for terminal output.
    const palette = ["#4a4a4a", "#ff6b6b", "#69db7c", "#ffd43b", "#74c0fc", "#da77f2", "#66d9e8", "#dee2e6", "#868e96", "#ff8787", "#8ce99a", "#ffe066", "#a5d8ff", "#e599f7", "#99e9f2", "#f8f9fa"];
    const color256 = n => {
      if (!Number.isInteger(n) || n < 0 || n > 255) return undefined;
      if (n < 16) return palette[n];
      if (n >= 232) { const gray = 8 + (n - 232) * 10; return `rgb(${gray},${gray},${gray})`; }
      const cube = n - 16, channel = value => value ? 55 + value * 40 : 0;
      return `rgb(${channel(Math.floor(cube / 36))},${channel(Math.floor(cube % 36 / 6))},${channel(cube % 6)})`;
    };
    // A pane capture includes unused screen rows after its last output.
    const lines = String(raw).replace(/\r\n?/g, "\n").split("\n");
    while (lines.length && !stripAnsi(lines[lines.length - 1]).trim()) lines.pop();
    let prefix = "";
    while (lines.length && !stripAnsi(lines[0]).trim()) prefix += (lines.shift().match(/\x1b\[[0-?]*[ -/]*[@-~]/g) || []).join("");
    const shown = joinClaudeRows(limitBlankRows(lines));
    const visibleRows = shown.map(line => stripAnsi(line).trimEnd());
    const text = prefix + shown.join("\n"), fragment = document.createDocumentFragment();
    let row = 0, hyperlink, table;
    let last = 0, foreground, background, bold = false, dim = false, italic = false, underline = false, inverse = false;
    const append = value => {
      if (!value) return;
      for (const part of value.split(/(\n)/)) {
        if (part === "\n") {
          row++;
          if (!terminalTable(visibleRows[row])) table = null;
          (table || fragment).append(document.createTextNode(part));
          continue;
        }
        if (!part || !visibleRows[row]) continue;
        // Table rows keep their columns and scroll sideways when they do not fit.
        if (!table && terminalTable(visibleRows[row])) { table = el("span", "terminal-table"); fragment.append(table); }
        const node = hyperlink ? externalLink(part, hyperlink) : linkedText(part, visibleRows, row);
        if (terminalRule(part) && terminalRule(visibleRows[row])) {
          // Keep a divider on one row, with room for its label.
          const rest = visibleRows[row].length - part.trimEnd().length;
          node.className = "terminal-rule"; node.style.maxWidth = `calc(100% - ${rest}ch)`;
        }
        Object.assign(node.style, { color: inverse ? background || "#000" : foreground || "", backgroundColor: inverse ? foreground || "#dee2e6" : background || "", fontWeight: bold ? "bold" : "", opacity: dim ? ".6" : "", fontStyle: italic ? "italic" : "", textDecoration: underline ? "underline" : "" });
        (table || fragment).append(node);
      }
    };
    for (const match of text.matchAll(/\x1b\[([0-?]*[ -/]*)([@-~])|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[@-~]/g)) {
      append(text.slice(last, match.index)); last = match.index + match[0].length;
      if (match[0].startsWith("\x1b]8;")) {
        const href = match[0].slice(4).replace(/^[^;]*;/, "").replace(/(?:\x07|\x1b\\)$/, "");
        try { const url = new URL(href); hyperlink = ["http:", "https:"].includes(url.protocol) ? href : undefined; }
        catch { hyperlink = undefined; }
      }
      if (match[2] !== "m") continue;
      const params = (match[1] || "0").split(";");
      for (let i = 0; i < params.length; i++) {
        const parts = params[i].split(":").map(Number), code = parts[0];
        if (code === 0) { foreground = background = undefined; bold = dim = italic = underline = inverse = false; }
        else if (code === 1) bold = true;
        else if (code === 2) dim = true;
        else if (code === 3) italic = true;
        else if (code === 4) underline = true;
        else if (code === 7) inverse = true;
        else if (code === 22) bold = dim = false;
        else if (code === 23) italic = false;
        else if (code === 24) underline = false;
        else if (code === 27) inverse = false;
        else if (code === 39) foreground = undefined;
        else if (code === 49) background = undefined;
        else if (code >= 30 && code <= 37) foreground = palette[code - 30];
        else if (code >= 90 && code <= 97) foreground = palette[code - 90 + 8];
        else if (code >= 40 && code <= 47) background = palette[code - 40];
        else if (code >= 100 && code <= 107) background = palette[code - 100 + 8];
        else if (code === 38 || code === 48) {
          const colon = parts.length > 1, mode = colon ? parts[1] : Number(params[i + 1]);
          let color;
          if (mode === 5) { color = color256(colon ? parts[2] : Number(params[i + 2])); if (!colon) i += 2; }
          else if (mode === 2) {
            const rgb = colon ? parts.slice(parts.length >= 6 ? 3 : 2) : params.slice(i + 2, i + 5).map(Number);
            if (rgb.length === 3 && rgb.every(n => Number.isInteger(n) && n >= 0 && n <= 255)) color = `rgb(${rgb.join(",")})`;
            if (!colon) i += 4;
          }
          if (color) { if (code === 38) foreground = color; else background = color; }
        }
      }
    }
    append(text.slice(last)); parent.replaceChildren(fragment);
  }
  function field(request, path) {
    let value = request;
    for (const key of String(path || "body").split(".")) {
      if (!value || typeof value !== "object" || !Object.prototype.hasOwnProperty.call(value, key)) return "";
      value = value[key];
    }
    return typeof value === "string" ? value : value == null ? "" : JSON.stringify(value, null, 2);
  }
  function metaText(source) {
    return [source.provider, source.model, source.branch, source.cwd].filter(Boolean).join(" · ");
  }
  function sourceHeading(record) {
    const source = record.request.source || {};
    const clean = value => typeof value === "string" ? stripAnsi(value).trim() : "";
    const group = source.group == null ? clean(source.cwd?.replace(/\/$/, "").split("/").pop()) : clean(source.group);
    // Agents in a split window share its name, so it cannot tell their cards apart.
    const own = source.window_panes > 1 ? [source.task, source.pane_title] : [];
    const title = [source.agent_title, ...own, source.window_name, source.pane_title, source.task, record.request.title].map(clean).find(Boolean);
    return { group, title };
  }
  function messageBody(record) {
    const node = el("div", "message");
    window.nfnMarkdown(node, messageText(record), text => native({ native: "external_link", text }));
    return node;
  }
  function messageText(record) {
    const body = stripAnsi(record.request.body).trim();
    if (!record.question_id) return body;
    const lines = body.split(/\r?\n/).map(line => line.trim()).filter(line => line && !/^[-─━═_]{3,}$/.test(line));
    let question = -1;
    lines.forEach((line, index) => { if (line.endsWith("?")) question = index; });
    return (question >= 0 ? lines.slice(question) : lines.slice(-6))
      .filter(line => !/^[>❯]?\s*\d+[.)]\s/.test(line)).join("\n");
  }
  function queueSummary(record) {
    const identity = sourceHeading(record);
    return {
      title: [identity.group, identity.title].filter(Boolean).join("/"),
      message: (messageText(record) || stripAnsi(record.request.title).trim()).replace(/\s+/g, " ")
    };
  }
  function template(record) {
    const templates = snapshot.templates_by_machine?.[record.machine_id] || snapshot.templates;
    return templates?.templates?.find(t => t.id === record.request.template) || { layout: [{ type: "text", field: "body" }, { type: "media" }, { type: "reply" }, { type: "logs" }] };
  }
  function size() {
    const bounds = host.getBoundingClientRect(), hidden = host.classList.contains("empty");
    const width = hidden ? 0 : bounds.width, height = hidden ? 0 : Math.ceil(bounds.height);
    const rightOffset = canResize() && resizedSize ? resizeRightOffset : 0;
    const resizable = Boolean(canResize());
    const signature = `${width}:${height}:${rightOffset}:${resizable}`;
    if (signature === lastSize) return;
    lastSize = signature; native({ native: "surface", width, height, right_offset: rightOffset, resizable });
  }
  function stopAnimation() {
    layoutAnimation?.cancel(); layoutAnimation = null;
    contentAnimations.forEach(animation => animation.cancel()); contentAnimations = [];
    for (const node of host.children) node.style.width = "";
  }
  function animateLayout(before, fadeContent = true) {
    if (host.classList.contains("empty") || snapshot.remote) { size(); return; }
    const after = host.getBoundingClientRect();
    if (!reducedMotion.matches && !geometry.reduce_motion &&
        (Math.abs(before.width - after.width) > 1 || Math.abs(before.height - after.height) > 1)) {
      // Keep text at its final reading width while the surrounding shape grows.
      // Reflowing every animation frame makes the controls and output jump.
      for (const node of host.querySelectorAll(":scope > .top, :scope > .card, :scope > .queue, :scope > .notification-settings, :scope > .todo-view, :scope > .menu-overlay, :scope > .bar-actions-view")) {
        node.style.width = `${after.width - (placement === "notch" ? 0 : 2)}px`;
        if (fadeContent && !node.classList.contains("top") && !node.classList.contains("card")) {
          const fade = node.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 280, delay: 60, fill: "backwards" });
          fade.pause(); contentAnimations.push(fade);
        }
      }
      const opening = !before.height;
      const pillWidth = placement === "notch" ? (geometry.notch_width || 220) : 224;
      const pillHeight = placement === "notch" ? (geometry.overlap || 38) + 32 : 36;
      layoutAnimation = host.animate([
        { width: `${Math.max(before.width, Math.min(after.width, pillWidth))}px`, height: `${Math.max(before.height, Math.min(after.height, pillHeight))}px`, opacity: opening ? 0 : 1 },
        { width: `${after.width}px`, height: `${after.height}px`, opacity: 1 }
      ], { duration: 360, easing: "cubic-bezier(.22, 1, .36, 1)" });
      const animation = layoutAnimation;
      // WebKit may stop its animation timeline for a nonactivating notch panel.
      // Advance this short transition from elapsed time so it always completes.
      animation.pause();
      const started = performance.now();
      function advance() {
        if (layoutAnimation !== animation || animation.playState === "finished") return;
        animation.currentTime = Math.min(360, performance.now() - started);
        contentAnimations.forEach(fade => { fade.currentTime = animation.currentTime; });
        if (animation.currentTime >= 360) animation.finish(); else setTimeout(advance, 16);
      }
      advance();
      animation.finished.then(() => {
        if (layoutAnimation === animation) {
          layoutAnimation = null;
          contentAnimations.forEach(fade => fade.cancel()); contentAnimations = [];
          for (const node of host.children) node.style.width = "";
          if (card?._followLogs) card._content.scrollTop = card._content.scrollHeight;
          fitReviewHeight(); size(); syncNativePointerHover();
        }
      }).catch(() => {});
    }
    size();
  }
  function fitReviewHeight() {
    if (!card?.matches(".social-card, .stack-card") || snapshot.remote || resizedSize || layoutAnimation || details || menu || queue || settingsOpen || todosOpen || barActions) return;
    const body = card._body;
    host.style.height = "";
    const needed = Math.ceil(host.getBoundingClientRect().height + body.scrollHeight - body.clientHeight + card.scrollHeight - card.clientHeight);
    const height = Math.min(geometry.max_height || 860, Math.max(280, needed));
    host.style.height = `${height}px`;
  }
  new ResizeObserver(() => { fitReviewHeight(); fitOpenMenuHeight(); positionAcknowledgementMenu(); positionOpenMenu(); size(); syncNativePointerHover(); }).observe(host);
  const cardSizeObserver = new ResizeObserver(() => { fitReviewHeight(); size(); });
  let observedCard = null;
  function observeCardSize() {
    if (observedCard === card) return;
    cardSizeObserver.disconnect(); observedCard = card;
    if (card?.matches(".social-card, .stack-card")) {
      for (const node of [...card.children, ...card._body.children]) cardSizeObserver.observe(node);
    }
  }
  function stopMedia() {
    host.querySelectorAll("video").forEach(video => video.pause());
    setTimeout(cleanupRemoteMedia, 0);
  }
  function cleanupRemoteMedia() {
    for (const [element, state] of remoteMedia) {
      if (element.isConnected) continue;
      state.cancelled = true;
      if (element.tagName === "VIDEO") { element.removeAttribute("src"); element.load(); }
      if (state.url) URL.revokeObjectURL(state.url);
      remoteMedia.delete(element);
    }
  }
  async function loadRemoteMedia(element, status, record, index) {
    const state = { cancelled: false, url: null }; remoteMedia.set(element, state);
    try {
      const metadata = await call({ op: "media", id: record.id, index, offset: 0, length: 0 });
      if (!Number.isSafeInteger(metadata.size) || metadata.size <= 0 || metadata.size > 128 * 1024 * 1024) throw new Error("Attachment is empty or exceeds 128 MiB");
      const parts = []; let offset = 0;
      while (offset < metadata.size) {
        if (state.cancelled || !element.isConnected) return;
        const chunk = await call({ op: "media", id: record.id, index, offset, length: Math.min(256 * 1024, metadata.size - offset) });
        if (chunk.offset !== offset || chunk.size !== metadata.size) throw new Error("Attachment changed during transfer. Open it again.");
        const bytes = Uint8Array.from(atob(chunk.data), character => character.charCodeAt(0));
        if (!bytes.length || bytes.length > 256 * 1024 || offset + bytes.length > metadata.size) throw new Error("Invalid attachment range");
        parts.push(bytes); offset += bytes.length;
        status.textContent = `Loading attachment ${Math.round(offset / metadata.size * 100)}%`;
      }
      if (state.cancelled || !element.isConnected) return;
      state.url = URL.createObjectURL(new Blob(parts, { type: metadata.mime }));
      element.src = state.url; element.hidden = false; status.remove();
    } catch (error) {
      if (!state.cancelled && element.isConnected) status.textContent = String(error.message || error);
    }
  }
  function stopContext(keepMedia = false) { clearInterval(logTimer); logTimer = null; contextRequest = null; if (!keepMedia) stopMedia(); }
  function pauseTimer() {
    if (collapseTimer) { clearTimeout(collapseTimer); collapseTimer = null; remaining = Math.max(0, remaining - (performance.now() - timerStarted)); }
  }
  function resumeTimer() {
    if (expanded || queue || hovering || focused || actionsInProgress.has(current) || !current || collapseTimer || barActions || paneFocusHidesBar()) return;
    const record = records.get(current);
    if (record?.request.template !== "update") return;
    if (record.request.data?.event === "agent_alert" && pending(record)) return;
    timerStarted = performance.now(); collapseTimer = setTimeout(collapse, Math.max(100, remaining));
  }
  function collapse(keepVisible, finished = false) {
    if (!finished) {
      if (settingsOpen) savedBarView = { kind: "settings", id: current, tab: settingsTab };
      else if (todosOpen) savedBarView = { kind: "todos" };
      else if (queue) savedBarView = { kind: "queue", history, ignored: ignoredOpen, query: queueQuery, cursor: queueCursor, scroll: host.querySelector(".queue-content")?.scrollTop || 0 };
      else if (current) savedBarView = { kind: "record", id: current };
    }
    if (!finished) reviewVersion++;
    if (typeof keepVisible !== "boolean") keepVisible = explicitOpen && !pendingCount();
    barActions = null;
    finishResize(); resizedSize = null; resizeRightOffset = 0;
    leaveSettings(); todosOpen = false;
    presented = false; explicitOpen = keepVisible === true; native({ native: "presentation", active: explicitOpen });
    clearTimeout(completionTimer); pauseTimer(); stopContext(); expanded = false; details = false; queue = false; current = null; focused = false; menu = null;
    native({ native: "keyboard_exit", restore: true });
    native({ native: "text_focus", active: false }); render();
  }
  function hideBar() {
    hiddenByUser = true; queueReturnId = null; collapse(false);
  }
  function advanceClosedSession(previous) {
    if (mobileHost() || previous?.id !== current || !pending(previous)) return;
    const record = records.get(current);
    const closed = previous.request.source?.pane_id && record?.status === "expired";
    const resumed = previous.request.data?.event === "agent_finished" && record?.status === "resolved";
    if (!closed && !resumed) return;
    queueReturnId = null;
    advanceAfter(previous, Boolean(closed));
  }
  function resetHandledActions() {
    for (const [id, action] of actionsInProgress) if (!action.pending) actionsInProgress.delete(id);
  }
  function toggleBar() {
    if (current || queue || expanded || todosOpen) collapse();
    else {
      resetHandledActions();
      restoreBarView();
    }
  }
  function restoreBarView() {
    const priority = priorityCompletion(pendingCards());
    if (priority) { openRecord(priority.id); return; }
    const view = savedBarView;
    if (view?.kind === "queue") { showQueue(view.history, view); return; }
    if (view?.kind === "todos") { toggleTodos(); return; }
    if (view?.id && records.has(view.id) && pending(records.get(view.id)) && !records.get(view.id).dismissed_at) openRecord(view.id);
    else if (pendingCount()) openLatest();
    else { showQueue(true); return; }
    if (view?.kind === "settings") { settingsTab = view.tab; openSettings(); }
  }
  function defaultDetails(record) {
    return Boolean(snapshot.remote && record?.request.source?.pane_id) || Boolean(record?.request.source?.job_id && (record.request.kind === "failed" || /^failed\b/.test(record.request.data?.event || "")));
  }
  function openRecord(id, fromHistory = false) {
    if (current !== id) card?._logs?._cancelSelection?.();
    if (snapshot.remote) window.nfnPaging?.opening();
    const record = records.get(id), key = record && threadKey(record);
    if (!mobileHost() && record && pending(record) && !record.dismissed_at && !record.ignored && key) id = pendingCards().find(item => threadKey(item) === key)?.id || id;
    shellReply = false;
    todosOpen = false;
    if (actionsInProgress.has(id)) return;
    if (record?.pinned && record.request.data?.event === "agent_finished") viewedPinnedCompletions.add(id);
    historyRecordId = fromHistory ? id : null;
    leaveSettings();
    const replyFocused = card?._reply && document.activeElement === card._reply;
    clearTimeout(completionTimer); pauseTimer(); stopContext(); current = id; queueReturnId = id; expanded = true; details = defaultDetails(records.get(id)) || Boolean(snapshot.shell_only || resizedSize?.showDetails) || (snapshot.remote && record?.request.source?.pane_id); queue = false; renderedId = null; menu = null;
    syncMobileChrome();
    call({ op: "read", id }).catch(error => showError(error, id)); render();
    startContext();
    if (replyFocused && card?._reply) card._reply.focus({ preventScroll: true });
  }
  function openLatest() {
    resetHandledActions();
    const latest = pendingCards().at(-1);
    if (latest) openRecord(latest.id);
    else { queueReturnId = null; collapse(true); }
  }
  async function navigate(step) {
    if (navigating) { if (snapshot.remote) window.nfnPaging?.cancel(); return; }
    const id = current, version = reviewVersion;
    navigating = true;
    try {
      let items = navigationCards(), index = items.findIndex(record => record.id === current);
      while (!priorityCompletion(items) && unseenPending > 0 && (index + step >= items.length || index + step < 0)) {
        const result = await call({ op: "list", offset: pendingOffset, pending_only: true });
        addPendingPage(result);
        if (current !== id || version !== reviewVersion || queue || settingsOpen) return;
        items = navigationCards(); index = items.findIndex(record => record.id === current);
      }
      if (items.length) {
        const next = navigationTarget(items, step);
        if (snapshot.remote && next.id !== current) window.nfnPaging?.willNavigate(step);
        openRecord(next.id);
        if (snapshot.remote) window.nfnPaging?.didNavigate();
        if (!snapshot.remote && current !== id && current === next.id) {
          card?.querySelector('.open-session[aria-label="Open session"]:not(:disabled)')?.click();
        }
      }
    } catch (error) { if (snapshot.remote) window.nfnPaging?.cancel(); showError(error); }
    finally { navigating = false; }
  }
  function startContext() {
    if (!details || !current || queue || settingsOpen || barActions || document.hidden || paneFocusHidesBar()) return;
    refreshContext(true);
    if (!logTimer) logTimer = setInterval(refreshContext, 1000);
  }
  function toggleDetails() {
    if (snapshot.demo) return;
    if (records.get(current)?.details_available === false) return;
    pauseTimer(); stopContext(true); expanded = true; details = !details;
    if (details) {
      if (resizedSize) {
        resizedSize.showDetails = true;
        resizedSize.height = Math.max(resizedSize.height, Math.min(geometry.max_height || 860, geometry.list_max_height || innerHeight * .8));
      }
    }
    else { finishResize(); resizedSize = null; resizeRightOffset = 0; }
    menu = null; render(); startContext();
  }
  function toggleMenu(next) {
    const closingAcknowledgement = menu === "acknowledge" && next === menu;
    if (menu === "agent") contextRequest = null;
    pauseTimer(); expanded = true; menu = menu === next ? null : next; render();
    if (closingAcknowledgement) card?.querySelector("[aria-haspopup=menu]")?.focus({ preventScroll: true });
    if (menu === "agent") refreshContext(); else startContext();
  }
  function showQueue(showHistory = false, restore = null) {
    shellReply = false;
    todosOpen = false;
    resetHandledActions();
    leaveSettings();
    if (current) queueReturnId = current;
    clearTimeout(completionTimer); pauseTimer(); stopContext(); expanded = true; details = false; queue = true; history = showHistory === true; ignoredOpen = Boolean(restore?.ignored); current = null; renderedId = null; menu = null; selectedNotifications.clear(); checkMode = false; queueError = "";
    queueRestore = restore;
    if (restore) { queueQuery = restore.query; queueCursor = restore.cursor; }
    if (queueQuery.trim() && !ignoredOpen) scheduleSearch(restore); else render();
    queueCount = "";
    if (!snapshot.remote && hasWindowFocus()) updateQueueCursor(host.querySelector(".queue"), !restore);
    if (ignoredOpen) loadIgnoredAgents(); else if (history && !queueQuery.trim() && (!restore || !historyItems.length)) loadHistory(true);
  }
  async function toggleQueue() {
    if (settingsOpen) { showQueue(); return; }
    if (!queue) { showQueue(); return; }
    if (queueReturnId) {
      try {
        const record = records.get(queueReturnId) || await call({ op: "get", id: queueReturnId });
        if (!record.dismissed_at) { records.set(record.id, record); openRecord(record.id); return; }
      } catch (error) { showError(error); }
    }
    if (pendingCount()) await openLatest(); else collapse();
  }
  function showError(error, id = current) {
    const message = String(error.message || error);
    if (id) actionErrors.set(id, message);
    if (id !== current) return;
    const notice = host.querySelector(".notice"); if (notice) notice.textContent = message;
    const menuNotice = host.querySelector(".menu-notice"); if (menuNotice) menuNotice.textContent = message;
  }
  async function advanceAfter(record, keepVisible = false) {
    const version = reviewVersion;
    const next = () => {
      const items = pendingCards();
      return items.find(item => retryIds.has(item.id)) || items.find(item => item.created_at >= record.created_at) || items[0];
    };
    // Reload from the front when draining a page: completed actions shift server offsets.
    let offset = 0;
    while (current === record.id && version === reviewVersion && !queue && !settingsOpen) {
      const item = next();
      if (item) { openRecord(item.id); return; }
      if (!unseenPending) { collapse(keepVisible, true); return; }
      try {
        const result = await call({ op: "list", offset, pending_only: true });
        addPendingPage(result); offset = result.next_offset ?? offset + 50;
      } catch (error) { showError(error, record.id); return; }
    }
  }
  async function focusSession(id, command) {
    if (snapshot.demo) return;
    if (openingSessions.has(id) || actionsInProgress.has(id)) return;
    openingSessions.add(id); actionErrors.delete(id);
    expanded = true; pauseTimer(); render();
    try {
      const value = await call(command);
      if (value.record) records.set(id, value.record);
      if (value.targets) {
        sessionTargets.set(id, value.targets);
        if (current === id) { menu = "sessions"; host.querySelector(".menu-overlay")?.remove(); }
      } else if (value.focused && current === id && menu === "sessions") menu = null;
    } catch (error) { showError(error, id); }
    finally { openingSessions.delete(id); render(); }
  }
  async function loadSessionTargets(record, node) {
    if (preview || record.request.source?.pane_id || record.request.source?.agent || !record.request.source?.session_id) return;
    try {
      const value = await call({ op: "session_targets", id: record.id });
      sessionTargets.set(record.id, value.targets || []);
      if (!node.isConnected) return;
      const count = value.targets?.length || 0;
      if (count > 1 && node._openSession) {
        node._openSession.textContent = `Open (${count})`;
        node._openSession.title = `This conversation is open in ${count} panes. Choose where to open it.`;
        node._openSession.setAttribute("aria-haspopup", "dialog"); openMenuIndicator(node._openSession);
        const hint = button(`Session open in ${count} panes`, () => focusSession(record.id, { op: "focus", id: record.id }), "utility session-locations");
        node._notice.after(hint);
      }
    } catch (_) { /* Opening the session reports connection errors on demand. */ }
  }
  async function performAction(id, command, accept = () => {}) {
    if (snapshot.demo) return;
    if (actionsInProgress.has(id)) return;
    if (preview) {
      try { accept(await call(command)); } catch (error) { showError(error, id); }
      return;
    }
    const record = records.get(id);
    if (!record) return;
    const version = reviewVersion, state = { pending: true };
    const handled = cardMessages(record);
    for (const item of handled) { actionsInProgress.set(item.id, state); actionErrors.delete(item.id); retryIds.delete(item.id); }
    pauseTimer();
    const response = call(command);
    if (current === id && !queue && !settingsOpen) advanceAfter(record);
    try {
      const value = await response;
      const updated = value.record || (value.id ? value : null);
      if (updated) records.set(id, updated);
      if (updated && (!pending(updated) || updated.dismissed_at)) {
        for (const item of cardMessages(record)) if (item.id !== id) records.set(item.id, { ...item, status: "superseded" });
      }
      if (value.status === "resolved") drafts.delete(id);
      accept(value);
    } catch (error) {
      for (const item of handled) { actionsInProgress.delete(item.id); if (!records.has(item.id)) records.set(item.id, item); }
      if (!records.has(id)) records.set(id, record);
      showError(error, id);
      const latest = records.get(id);
      if (pending(latest) && !latest.dismissed_at) {
        retryIds.add(id);
        if (version === reviewVersion && !current && !queue && !settingsOpen && !hiddenByUser) openRecord(id);
      }
    } finally {
      state.pending = false;
      render(); resumeTimer();
    }
  }
  function singleSocialTarget(record) {
    const targets = record?.request.template === "social-review" && record.request.data?.targets;
    return Array.isArray(targets) && targets.length === 1 ? targets[0] : null;
  }
  function acknowledge(record) {
    if (actionsInProgress.has(record.id)) return;
    const target = singleSocialTarget(record);
    if (target) {
      performAction(record.id, { op: "respond", id: record.id, action_id: "decide", decisions: [{ target_id: target.id, revision: target.revision, decision: "deny", comment: null }] });
      return;
    }
    if (record.request.deliver_at) { performAction(record.id, { op: "dismiss", id: record.id }); return; }
    if (record.request.source?.pane_id) toggleMenu("acknowledge");
    else performAction(record.id, { op: "dismiss", id: record.id });
  }
  function revisionChoice(record) {
    if (record?.request.template !== "social-review" || record.request.data?.platform !== "X") return null;
    const actions = record.request.actions || [];
    return actions.some(action => action.id === "post" && action.kind === "choice")
      ? actions.find(action => action.id === "revise" && action.kind === "choice") : null;
  }
  async function act(id, action_id, text) {
    if (records.get(id)?.request.actions?.some(action => action.id === action_id && action.kind === "focus")) {
      return focusSession(id, { op: "respond", id, action_id, text: null });
    }
    if (action_id === "reply" && archivedRecord(records.get(id)) && savedConversation(records.get(id))) {
      if (!text?.trim() || actionsInProgress.has(id)) return;
      const state = { pending: true };
      actionsInProgress.set(id, state); actionErrors.delete(id); historyReplySent.delete(id); render();
      try {
        const value = await call({ op: "respond", id, action_id, text });
        if (value.record) records.set(id, value.record);
        drafts.delete(id); historyReplySent.add(id);
        if (current === id && card?._reply) card._reply.value = "";
      } catch (error) { showError(error, id); }
      finally { actionsInProgress.delete(id); render(); }
      return;
    }
    const target = singleSocialTarget(records.get(id));
    if (target && action_id === "reply") {
      if (!text?.trim()) return;
      await performAction(id, { op: "respond", id, action_id: "decide", decisions: [{ target_id: target.id, revision: target.revision, decision: "revise", comment: text.trim() }] });
      return;
    }
    const revision = revisionChoice(records.get(id));
    if (revision && (action_id === "reply" || action_id === "post" && text?.trim())) action_id = revision.id;
    const dismissOnly = records.get(id)?.request.template === "update" && action_id === "acknowledge";
    await performAction(id, dismissOnly ? { op: "dismiss", id } : { op: "respond", id, action_id, text: text || null });
  }
  function renderBlocks(blocks, parent, record, detail, controls = {}) {
    for (const block of blocks || []) {
      const kind = block.type;
      if (["row", "column"].includes(kind)) {
        const node = el("div", kind); parent.append(node); renderBlocks(block.children, node, record, detail, controls); continue;
      }
      if (["choices", "reply", "logs", "media"].includes(kind)) { if (controls[kind] && (detail || kind === "choices")) parent.append(controls[kind]); continue; }
      if (!detail && kind !== "text") continue;
      const text = kind === "metadata" ? metaText(record.request.source || {}) : field(record.request, block.field || (kind === "text" ? "body" : `data.${kind}`));
      if (!text) continue;
      const section = el("div", "block");
      if (block.label || ["command", "diff", "plan"].includes(kind)) section.append(el("div", "block-label", block.label || kind));
      const node = el(kind === "text" || kind === "metadata" ? "div" : "pre", kind === "text" ? "body" : kind === "metadata" ? "meta" : "code");
      if (kind === "diff") {
        for (const line of text.split("\n")) node.append(el("span", `diff-line ${line.startsWith("+") ? "diff-add" : line.startsWith("-") ? "diff-remove" : ""}`, line));
      } else node.textContent = stripAnsi(text);
      section.append(node); parent.append(section);
    }
  }
  function hasBlock(layout, kind) { return (layout || []).some(b => b.type === kind || hasBlock(b.children, kind)); }
  function mediaView(record, indices) {
    const media = el("div", "media");
    for (const index of indices) {
      const item = record.request.media?.[index];
      if (!item) continue;
      const element = el(item.kind === "video" ? "video" : "img");
      const frame = el("div", item.kind === "video" ? "media-item video-preview" : "media-item");
      frame.append(element);
      if (item.kind === "video") {
        element.controls = false; element.playsInline = true; element.preload = "auto"; element.muted = true;
        element.setAttribute("aria-label", item.alt || "Post video");
        const poster = el("img", "video-thumbnail"); poster.alt = item.alt || "Video thumbnail"; poster.hidden = true;
        let playbackStarted = false, thumbnailQueued = false;
        frame.append(poster);
        const play = iconButton("Play video", "M8 5v14l11-7z", () => {
          play.hidden = true; play.disabled = true; frame.querySelector(".media-error")?.remove();
          element.play().catch(error => {
            play.hidden = false; play.disabled = false; play.title = error.message;
            const status = el("div", "hint media-error", "Video could not start. Try again."); status.setAttribute("role", "status"); frame.append(status);
          });
        }, "media-play");
        play.setAttribute("aria-label", "Play video"); play.disabled = true;
        frame.append(play);
        element.addEventListener("loadedmetadata", () => {
          frame.style.aspectRatio = `${element.videoWidth} / ${element.videoHeight}`;
          play.disabled = false;
          queueThumbnail();
          if (!element.currentTime && element.paused) element.currentTime = Math.min(.1, element.duration / 2);
        });
        const thumbnail = () => {
          thumbnailQueued = false;
          if (!element.isConnected || element.poster || !element.videoWidth || element.readyState < 2 || element.seeking) return;
          try {
            const canvas = document.createElement("canvas");
            canvas.width = Math.min(element.videoWidth, 1280); canvas.height = Math.round(canvas.width * element.videoHeight / element.videoWidth);
            canvas.getContext("2d").drawImage(element, 0, 0, canvas.width, canvas.height);
            element.poster = canvas.toDataURL("image/jpeg", .85);
            poster.src = element.poster; poster.hidden = playbackStarted;
          } catch { /* Cross-origin videos still display their decoded first frame. */ }
        };
        const queueThumbnail = () => {
          if (element.poster || thumbnailQueued) return;
          thumbnailQueued = true;
          if (element.requestVideoFrameCallback) element.requestVideoFrameCallback(thumbnail);
          else setTimeout(thumbnail, 100);
        };
        element.addEventListener("loadeddata", queueThumbnail); element.addEventListener("seeked", queueThumbnail);
        element.addEventListener("playing", () => { playbackStarted = true; element.controls = true; play.hidden = true; poster.hidden = true; });
        if (!item.src.startsWith("/")) remoteMedia.set(element, { cancelled: false, url: null });
      } else { element.alt = item.alt || record.request.title; element.loading = "eager"; }
      if (item.src.startsWith("/") && (snapshot.remote || item.kind === "video")) {
        element.hidden = true;
        const status = el("div", "hint media-loading", "Loading attachment..."); status.setAttribute("role", "status"); frame.append(status);
        loadRemoteMedia(element, status, record, index);
      } else element.src = item.src.startsWith("/") ? `clawtab-nfn://media/${record.id}/${index}` : item.src;
      element.addEventListener("error", () => { frame.querySelector(".media-play")?.remove(); frame.querySelector(".video-thumbnail")?.remove(); element.replaceWith(el("div", "hint", `${item.kind === "video" ? "Video" : "Image"} unavailable`)); });
      media.append(frame);
    }
    return media;
  }
  const socialPlatforms = {
    reddit: "Reddit", x: "X", instagram: "Instagram", tiktok: "TikTok", youtube: "YouTube",
    threads: "Threads", linkedin: "LinkedIn", bluesky: "Bluesky", mastodon: "Mastodon"
  };
  // Official assets and their source downloads are recorded in social-brand-assets.json.
  const socialBrandAssets = {
    reddit: "https://cdn.clawtab.cc/assets/social/reddit-2245d08bef7b.png",
    x: "https://cdn.clawtab.cc/assets/social/x-dd46f96b6f47.svg",
    instagram: "https://cdn.clawtab.cc/assets/social/instagram-3347813e9e8f.svg",
    youtube: "https://cdn.clawtab.cc/assets/social/youtube-1027b1b05177.png",
    threads: "https://cdn.clawtab.cc/assets/social/threads-2d569c12fb51.svg",
    linkedin: "https://cdn.clawtab.cc/assets/social/linkedin-ed22a5ab46c1.png",
    bluesky: "https://cdn.clawtab.cc/assets/social/bluesky-bc6913b3ec57.svg",
    mastodon: "https://cdn.clawtab.cc/assets/social/mastodon-7364fa0c83fc.svg"
  };
  function socialBrand(platform, className = "social-platform-mark", showName = false) {
    const name = Object.hasOwn(socialPlatforms, platform) ? socialPlatforms[platform] : platform;
    const mark = el("span", className);
    if (!Object.hasOwn(socialBrandAssets, platform)) { mark.textContent = name; return mark; }
    const icon = el("img", "social-brand-icon");
    icon.src = socialBrandAssets[platform]; icon.alt = showName ? "" : name;
    icon.width = 24; icon.height = 24; icon.referrerPolicy = "no-referrer";
    icon.addEventListener("error", () => { mark.replaceChildren(document.createTextNode(name)); }, { once: true });
    mark.append(icon);
    if (showName) mark.append(document.createTextNode(name));
    return mark;
  }
  function socialPost(record, target) {
    const platform = target.platform.toLowerCase(), known = Object.hasOwn(socialPlatforms, platform);
    const post = el("article", `social-post${known ? ` ${platform}-post` : ""}`);
    const shortVideo = ["tiktok", "youtube"].includes(platform);
    if (shortVideo) post.classList.add("short-video-post");
    post.setAttribute("aria-label", `${target.platform} post preview`);
    const handle = platform === "linkedin" || target.account.startsWith("@") ? target.account : `@${target.account}`;
    const name = target.display_name || target.account.replace(/^@/, "");
    const header = el("div", "social-post-header"), identity = el("div", "social-identity");
    const avatar = el("div", "social-avatar", name.slice(0, 1).toUpperCase()); avatar.setAttribute("aria-hidden", "true");
    identity.append(el("strong", "social-name", name), el("span", "social-account", handle));
    const media = target.media_indices?.length ? mediaView(record, target.media_indices) : null;
    header.append(avatar, identity);
    if (!shortVideo || !media) header.append(socialBrand(known ? platform : target.platform));
    const caption = el("div", "social-caption");
    if (target.title) caption.append(el("strong", "social-title", target.title));
    const copy = el("div", "social-body");
    for (const part of (target.body || "").split(/(https?:\/\/[^\s]+)/g)) {
      copy.append(/^https?:\/\//.test(part) ? el("span", "social-post-link", part) : document.createTextNode(part));
    }
    caption.append(copy);
    const engagement = el("div", "social-engagement"); engagement.setAttribute("aria-hidden", "true");
    const icons = {
      like: "M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1.1-1.1a5.5 5.5 0 0 0-7.8 7.8L12 21l8.8-8.6a5.5 5.5 0 0 0 0-7.8z",
      comment: "M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9H13a8.5 8.5 0 0 1 8 8v.5z",
      repost: "M17 2l4 4-4 4M3 11V8a2 2 0 0 1 2-2h16M7 22l-4-4 4-4m14-1v3a2 2 0 0 1-2 2H3",
      share: "M12 16V3m-5 5 5-5 5 5M5 13v7h14v-7"
    };
    for (const [label, path] of Object.entries(icons)) {
      const item = el("span", "social-engagement-item");
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"); svg.setAttribute("viewBox", "0 0 24 24");
      const shape = document.createElementNS(svg.namespaceURI, "path"); shape.setAttribute("d", path); svg.append(shape); item.append(svg);
      if (platform === "linkedin") item.append(el("span", "", { like: "Like", comment: "Comment", repost: "Repost", share: "Send" }[label]));
      engagement.append(item);
    }
    if (shortVideo && media) {
      const stage = el("div", "social-video-stage"); stage.append(media, engagement);
      post.append(socialBrand(platform, "social-video-brand", true), stage, header, caption);
    } else if (platform === "instagram" && media) {
      post.append(header, media, engagement, caption);
    } else {
      post.append(header, caption); if (media) post.append(media); if (platform !== "x" && !target.outreach) post.append(engagement);
    }
    return post;
  }
  function copyReply(text, control) {
    const token = `reply-copy-${++copySequence}`;
    control.disabled = true; control.setAttribute("aria-label", "Copying reply"); control.title = "Copying reply";
    pendingCopies.set(token, control);
    native({ native: "copy_text", text, token });
  }
  function showCopied() {
    const notice = host.querySelector(".copy-notice");
    if (!notice) return;
    clearTimeout(copiedNoticeTimer);
    notice.classList.add("visible");
    notice.setAttribute("aria-hidden", "false");
    copiedNoticeTimer = setTimeout(() => {
      notice.classList.remove("visible");
      notice.setAttribute("aria-hidden", "true");
    }, 1200);
  }
  function outreachCard(record) {
    const draft = record.request.data?.outreach;
    if (!draft || typeof draft.body !== "string") return null;
    const questions = Array.isArray(draft.questions) ? draft.questions.filter(text => typeof text === "string" && text.trim()) : [];
    const section = el("section", "outreach-review");
    section.setAttribute("aria-label", questions.length ? "Post needing your input" : "Outreach draft");
    const email = draft.channel === "email";
    const post = el("article", email ? "social-post email-post" : "social-post outreach-thread");
    if (email) {
      post.setAttribute("aria-label", "Email draft preview");
      post.append(el("div", "email-recipient", `To: ${draft.recipient || "Recipient"}`));
      if (draft.subject) post.append(el("strong", "social-title", draft.subject));
      post.append(el("div", "social-body", draft.body));
    } else {
      post.setAttribute("aria-label", questions.length ? "Original post and private questions" : "Reply preview");
      const source = el("div", "outreach-original");
      const header = el("div", "outreach-original-header");
      const metadata = el("div", "outreach-post-meta");
      let published = draft.published_at;
      if (!published) {
        const status = /^https:\/\/(?:www\.)?(?:x|twitter)\.com\/[^/]+\/status\/(\d+)/.exec(draft.source_url || "");
        if (status) published = Number((BigInt(status[1]) >> 22n) + 1288834974657n);
      }
      const date = published == null ? null : new Date(published);
      if (date && Number.isFinite(date.getTime())) {
        const time = el("time", "meta outreach-post-date", date.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" }));
        time.dateTime = date.toISOString(); time.title = date.toLocaleString(); metadata.append(time);
      }
      metadata.append(socialBrand((draft.platform || "Message").toLowerCase()));
      header.append(el("strong", "social-name", draft.recipient || "Recipient"), metadata);
      source.append(header);
      if (draft.source_excerpt) source.append(el("blockquote", "outreach-source-excerpt", draft.source_excerpt));
      if (questions.length) {
        const input = el("div", "outreach-questions");
        input.append(el("p", "", "No original reply drafted."));
        if (draft.missing_context) input.append(el("p", "", draft.missing_context));
        input.append(el("strong", "", "Questions for you"));
        const list = el("ul"); questions.forEach(text => list.append(el("li", "", text))); input.append(list);
        post.append(source, input);
      } else {
        const reply = el("div", "outreach-reply");
        const arrow = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        arrow.setAttribute("viewBox", "0 0 24 24"); arrow.setAttribute("role", "img"); arrow.setAttribute("aria-label", "Reply");
        const shape = document.createElementNS(arrow.namespaceURI, "path");
        shape.setAttribute("d", "M5 4v8a4 4 0 0 0 4 4h11m-5-5 5 5-5 5"); arrow.append(shape);
        reply.append(arrow, el("div", "social-body", draft.body));
        post.append(source, reply);
      }
    }
    if (questions.length) { section.append(post); return section; }
    const copy = iconButton("Copy reply", "M9 9h11v11H9zM5 15H4V4h11v1", () => copyReply(draft.body, copy), "copy-reply");
    const footer = el("div", "outreach-footer"); footer.append(copy);
    section.append(post, footer);
    return section;
  }
  function openOptions(record, item = null) {
    const request = item || record.request, data = request.data || {}, draft = data.outreach;
    const configured = request.open_options ?? data.open_options;
    const options = Array.isArray(configured) ? configured : draft ? [
      { label: "Original post", url: draft.source_url }, { label: "Profile", url: draft.profile_url },
      { label: "CRM", url: draft.review_url }, { label: "Published email", url: draft.email_source },
      { label: "Agent", kind: "agent" }
    ] : [];
    const discovered = window.nfnMessageLinks(data.latest_agent_message || request.body);
    const files = item || !Array.isArray(data.files) ? [] : data.files.map((file, index) => ({ label: file?.name, kind: "file", index, size: file?.size }));
    const combined = [...files, ...options, ...discovered];
    const source = item?.source || record.request.source;
    if ((files.length || discovered.length) && !combined.some(option => option?.kind === "agent")
      && (source?.pane_id || source?.session_id || source?.agent)) combined.push({ label: "Agent", kind: "agent" });
    const seen = new Set();
    return combined.filter(option => {
      if (!option || typeof option.label !== "string") return false;
      if (option.kind === "file") return files.includes(option);
      if (option.kind === "agent") {
        if (seen.has("agent") || !(source?.pane_id || source?.session_id || source?.agent)) return false;
        seen.add("agent"); return true;
      }
      try {
        const url = new URL(option.url);
        if (!(discovered.includes(option) ? ["https:", "http:"].includes(url.protocol) : url.protocol === "https:") || seen.has(url.href)) return false;
        seen.add(url.href); return true;
      } catch { return false; }
    });
  }
  function openFile(record, file) {
    menu = null; render();
    if (snapshot.remote) native({ native: "open_file", id: record.id, index: file.index, text: file.label });
    else call({ op: "open_file", id: record.id, index: file.index }).catch(error => showError(error, record.id));
  }
  function fileSize(bytes) {
    if (!Number.isFinite(bytes)) return "";
    return bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }
  function showOpenMenu(record, item = null) {
    openContext = { record, item, options: openOptions(record, item) };
    host.querySelector('.menu-overlay[data-menu="open"]')?.remove();
    if (menu === "open") menu = null;
    toggleMenu("open");
  }
  function messageSections(record, node) {
    const sections = record.request.data?.sections;
    if (!Array.isArray(sections)) return null;
    const container = el("div", "message-sections");
    for (const original of sections) {
      const section = { ...original, cards: original.cards?.filter(item => !item.dismissed_at) };
      if (!Array.isArray(section.cards) || !section.cards.length) continue;
      const region = el("section", "message-section"); region.setAttribute("aria-label", section.title || "Cards");
      const header = el("div", "section-heading"), title = el("h2", "", section.title || "Cards");
      const key = JSON.stringify([record.id, section.id]);
      let selected = sectionSelections.get(key);
      let index = Math.max(0, section.cards.findIndex(item => item.id === selected));
      const count = el("span", "meta"), page = el("div", "section-page");
      page.tabIndex = 0; page.setAttribute("aria-roledescription", "carousel");
      const previous = iconButton("Previous post", "m14 6-6 6 6 6", () => select(index - 1), "section-previous");
      const next = iconButton("Next post", "m10 6 6 6-6 6", () => select(index + 1), "section-next");
      const controls = el("div", "section-controls"); const dismiss = iconButton("Dismiss draft", "M6 6l12 12M18 6 6 18", async () => {
        dismiss.disabled = true;
        try {
          const updated = await call({ op: "dismiss_card", id: record.id, card_id: section.cards[index].id });
          records.set(record.id, updated);
          if (updated.dismissed_at) advanceAfter(updated);
          renderedId = null; render();
        } catch (error) { showError(error, record.id); dismiss.disabled = false; }
      }, "section-dismiss");
      const handled = iconButton("Mark draft handled", "m5 12 4 4L19 6", async () => {
        handled.disabled = true;
        try {
          const updated = await call({ op: "handle_card", id: record.id, card_id: section.cards[index].id });
          records.set(record.id, updated); renderedId = null; render();
        } catch (error) { showError(error, record.id); handled.disabled = false; }
      }, "section-handled");
      controls.append(previous, count, next);
      const deck = el("div", "section-deck");
      for (let i = Math.min(2, section.cards.length - 1); i > 0; i--) {
        const layer = el("div", `section-underlay layer-${i}`); layer.setAttribute("aria-hidden", "true"); deck.append(layer);
      }
      deck.append(page);
      header.append(title, controls); region.append(header, deck); container.append(region);
      function select(value) {
        index = ((value % section.cards.length) + section.cards.length) % section.cards.length;
        const item = section.cards[index]; sectionSelections.set(key, item.id);
        node._activeSectionCard = item;
        count.textContent = `${index + 1} / ${section.cards.length}`;
        const cardControls = el("div", "section-card-controls"); handled.disabled = Boolean(item.handled_at);
        handled.setAttribute("aria-pressed", String(Boolean(item.handled_at)));
        handled.setAttribute("aria-label", item.handled_at ? "Draft handled" : "Mark draft handled");
        handled.title = item.handled_at ? "Draft handled" : "Mark draft handled";
        cardControls.append(handled, dismiss);
        page.replaceChildren(cardControls); page.setAttribute("aria-label", `${section.title || "Cards"}: ${index + 1} of ${section.cards.length}`);
        if (item.title && !item.data?.outreach) page.append(el("h3", "section-card-title", item.title));
        const virtual = { ...record, request: { ...record.request, ...item } };
        if (item.body) page.append(messageBody(virtual));
        const outreach = outreachCard(virtual); if (outreach) page.append(outreach);
        else if (item.media?.length) page.append(mediaView(virtual, item.media.map((_, i) => i)));
        page.scrollTop = 0;
        if (node._openSession) node._openSession.disabled = !openOptions(record, item).length;
        previous.disabled = next.disabled = section.cards.length === 1;
        // Content settles in one layout pass; movement can overflow the native panel.
        if (node.isConnected) { stopAnimation(); fitReviewHeight(); size(); }
      }
      let start = null;
      page.addEventListener("touchstart", event => {
        if (event.touches.length !== 1 || event.target.closest("a,button,input,textarea,video,audio")) { start = null; return; }
        const touch = event.touches[0]; start = { x: touch.clientX, y: touch.clientY, at: performance.now() };
      }, { passive: true });
      page.addEventListener("touchmove", event => {
        if (!start || event.touches.length !== 1) return;
        const touch = event.touches[0], dx = touch.clientX - start.x, dy = touch.clientY - start.y;
        if (Math.abs(dy) > 12 && Math.abs(dy) >= Math.abs(dx)) start = null;
        else if (Math.abs(dx) > 12 && Math.abs(dx) > Math.abs(dy) * 1.5) event.preventDefault();
      }, { passive: false });
      page.addEventListener("touchend", event => {
        const point = start; start = null;
        if (!point || performance.now() - point.at > 350 || event.touches.length || window.getSelection()?.isCollapsed === false) return;
        const touch = event.changedTouches[0]; if (!touch) return;
        const dx = touch.clientX - point.x, dy = touch.clientY - point.y;
        if (Math.abs(dx) > 48 && Math.abs(dx) > Math.abs(dy) * 1.5) select(index + (dx < 0 ? 1 : -1));
      }, { passive: true });
      page.addEventListener("touchcancel", () => { start = null; });
      let lastWheel = 0;
      page.addEventListener("wheel", event => {
        if (Math.abs(event.deltaX) < 20 || Math.abs(event.deltaX) <= Math.abs(event.deltaY) * 1.5) return;
        event.preventDefault();
        if (performance.now() - lastWheel < 500) return;
        lastWheel = performance.now(); select(index + (event.deltaX > 0 ? 1 : -1));
      }, { passive: false });
      page.addEventListener("keydown", event => {
        if (event.target !== page || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
        event.preventDefault(); event.stopPropagation(); select(index + (event.key === "ArrowLeft" ? -1 : 1));
      });
      select(index);
    }
    return container;
  }
  function socialReview(record, node) {
    const targets = record.request.data?.targets;
    if (record.request.template !== "social-review" || !Array.isArray(targets)) return false;
    let state = socialDrafts.get(record.id);
    const revision = targets.map(target => target.revision).join(":");
    if (!state || state.revision !== revision || record.response?.decisions) {
      const saved = record.response?.decisions || [];
      state = { revision, active: targets[0]?.id, decisions: targets.map(target => saved.find(item => item.target_id === target.id) || {
        target_id: target.id, revision: target.revision, decision: null, comment: ""
      }) };
      socialDrafts.set(record.id, state);
    }
    node.classList.add("social-card");
    const review = el("section", "social-review"), tabs = el("div", "segments social-tabs"), panels = el("div");
    tabs.setAttribute("role", "tablist"); tabs.setAttribute("aria-label", "Platform drafts");
    const controls = [], tabControls = [], refresh = [];
    const single = targets.length === 1;
    const footer = el("div", "social-footer"), submit = button(single ? "Approve" : "Send platform decisions", () => {
      if (single && state.decisions[0].decision !== "revise") state.decisions[0].decision = "approve";
      if (state.decisions.some(item => !item.decision || item.decision === "revise" && !item.comment?.trim())) return;
      performAction(record.id, { op: "respond", id: record.id, action_id: "decide", decisions: state.decisions.map(item => ({
        target_id: item.target_id, revision: item.revision, decision: item.decision, comment: item.decision === "approve" ? null : item.comment?.trim() || null
      })) });
    }, "primary social-submit");
    controls.push(submit);
    targets.forEach((target, index) => {
      const decision = state.decisions[index];
      const panel = el("section", "social-platform"); panel.id = `social-platform-${index}`; panel.setAttribute("role", "tabpanel");
      const showPost = () => {
        if (!panel._post) { panel._post = socialPost(record, target); panel.prepend(panel._post); }
      };
      const tab = button(socialPlatforms[target.platform.toLowerCase()] || target.platform, () => {
        state.active = target.id;
        for (const [i, control] of tabControls.entries()) {
          control.setAttribute("aria-selected", String(targets[i].id === state.active));
          panels.children[i].hidden = targets[i].id !== state.active;
          if (panels.children[i].hidden) panels.children[i].querySelectorAll("video").forEach(video => video.pause());
        }
        showPost();
      });
      tab.setAttribute("role", "tab"); tab.setAttribute("aria-controls", panel.id); tab.setAttribute("aria-selected", String(target.id === state.active));
      panel.hidden = target.id !== state.active; tabControls.push(tab); tabs.append(tab);
      if (!panel.hidden) showPost();
      const actions = el("div", "social-decisions"), feedback = el("div", "social-feedback");
      const comment = el("textarea"); comment.rows = 2; comment.value = decision.comment || "";
      comment.maxLength = 32000;
      comment.setAttribute("aria-label", `Changes or comment for ${target.platform}`); comment.placeholder = "Describe changes for this platform...";
      comment.addEventListener("input", () => { decision.comment = comment.value; decision.decision = "revise"; updateCard(); });
      feedback.append(el("label", "social-feedback-label", `Feedback for ${target.platform}`), comment);
      const approve = single ? submit : button("Approve", () => { decision.decision = decision.comment?.trim() ? "revise" : "approve"; updateCard(); });
      approve.setAttribute("aria-label", single ? "Approve post" : `Approve ${target.platform}`);
      const revise = button("Request changes", () => {
        decision.decision = decision.decision === "revise" ? null : "revise"; updateCard();
        if (decision.decision === "revise") { native({ native: "text_focus", active: true }); comment.focus({ preventScroll: true }); comment.scrollIntoView({ block: "nearest" }); }
      });
      revise.setAttribute("aria-label", `Request changes for ${target.platform}`);
      const deny = button("Deny", () => {
        decision.decision = "deny";
        if (single) performAction(record.id, { op: "respond", id: record.id, action_id: "decide", decisions: [{
          target_id: decision.target_id, revision: decision.revision, decision: "deny", comment: decision.comment?.trim() || null
        }] });
        else updateCard();
      }, "utility social-deny");
      deny.setAttribute("aria-label", `Deny ${target.platform}`);
      controls.push(comment, revise, deny); if (!single) controls.push(approve);
      if (single) { actions.append(approve); footer.append(actions); }
      else { actions.append(approve, revise, deny); panel.append(feedback, actions); }
      refresh.push(() => {
        feedback.hidden = decision.decision !== "revise";
        revise.textContent = decision.decision === "revise" ? "Cancel changes" : "Request changes";
        revise.setAttribute("aria-expanded", String(!feedback.hidden));
        if (single) { submit.textContent = decision.decision === "revise" ? "Send feedback" : "Approve"; submit.setAttribute("aria-label", decision.decision === "revise" ? "Send feedback" : "Approve post"); }
        else for (const [control, value] of [[approve, "approve"], [revise, "revise"], [deny, "deny"]]) control.setAttribute("aria-pressed", String(decision.decision === value));
      });
      panels.append(panel);
    });
    if (!single) review.append(tabs);
    review.append(panels);
    const library = record.request.data?.library_url;
    if (typeof library === "string" && library.startsWith("https://content.tonis.dev/")) {
      review.append(externalLink("Open in content library", library, "social-library"));
    }
    if (!single) footer.append(submit);
    node._socialControls = controls;
    node._updateSocial = () => {
      refresh.forEach(update => update());
      submit.disabled = !pending(records.get(record.id) || record) || actionsInProgress.has(record.id) || state.decisions.some(item =>
        (!single && !item.decision) || item.decision === "revise" && !item.comment?.trim());
    };
    node.append(review, footer);
    return true;
  }
  function autoYesControl(record, inCard = false) {
    const row = el("div", "auto-yes");
    if (inCard) row.classList.add("answer-auto-yes"); else row.append(el("span", "", "Auto-yes"));
    const control = button("", async () => {
      const pane = record.request.source.pane_id;
      if (autoYesBusy.has(pane)) return;
      autoYesBusy.add(pane); updateAutoYes();
      try {
        await performAction(record.id, { op: "auto_yes", id: record.id }, value => {
          if (typeof value.auto_yes === "boolean") {
            const panes = new Set(snapshot.auto_yes_panes || []);
            if (value.auto_yes) panes.add(pane); else panes.delete(pane);
            snapshot.auto_yes_panes = [...panes];
          }
        });
      } finally { autoYesBusy.delete(pane); updateAutoYes(); }
    }, `auto-yes-switch${inCard ? " auto-yes-button" : ""}`);
    control.setAttribute("role", "switch"); control.setAttribute("aria-label", "Auto-yes for this agent");
    control.title = "Automatically answers this agent's prompts until you turn it off";
    control.dataset.pane = record.request.source.pane_id;
    control.append(el("span", "switch-state"));
    if (!inCard) control.append(el("span", "switch-track"));
    row.append(control);
    return row;
  }
  function updateAutoYes(root = host) {
    for (const control of root.querySelectorAll(".auto-yes-switch")) {
      const enabled = (snapshot.auto_yes_panes || []).includes(control.dataset.pane);
      if (control.getAttribute("aria-checked") !== String(enabled)) control.setAttribute("aria-checked", String(enabled));
      const label = control.querySelector(".switch-state");
      const text = control.classList.contains("auto-yes-button") ? enabled ? "! Auto ON" : "! Yes all" : enabled ? "On" : "Off";
      if (label.textContent !== text) label.textContent = text;
      const disabled = autoYesBusy.has(control.dataset.pane);
      if (control.disabled !== disabled) control.disabled = disabled;
    }
  }
  function savedConversation(record) {
    return Boolean(record?.request.source?.session_id && ["codex", "claude", "opencode", "antigravity", "hermes"].includes(record.request.source.provider));
  }
  function archivedRecord(record) {
    return Boolean(record && (!pending(record) || record.dismissed_at || record.ignored));
  }
  function historyCard(record) { return historyRecordId === record.id || archivedRecord(record); }
  function createCard(record, readOnly = false) {
    if (!readOnly && record.details_available === false) details = false;
    const node = el("article", "card");
    node._wasPending = pending(record) && !record.dismissed_at;
    node._signature = cardSignature(record);
    const stacked = Array.isArray(record.request.data?.sections);
    const heading = el("div", "heading"), agent = hasAgent(record), identity = sourceHeading(record);
    const job = record.request.source?.job_id;
    const title = el("h1", "", agent && !stacked ? identity.title : record.request.title); title.title = job || title.textContent;
    if (agent && !stacked) { heading.classList.add("agent-heading"); const group = el("span", "source-group", identity.group); group.title = identity.group; heading.append(group); }
    heading.append(title);
    const tools = el("div", "heading-tools"); heading.append(tools);
    if (record.pinned) tools.append(pinIndicator());
    tools.append(relativeTimestamp(record));
    const status = el("span", "status"); tools.append(status); node._status = status;
    if (hasAgent(record) || job) {
      const options = iconButton("Notification options", "M5 12h.01M12 12h.01M19 12h.01", () => toggleMenu("options"), "options-toggle");
      options.title = "Notification options"; options.setAttribute("aria-label", "Notification options"); options.setAttribute("aria-haspopup", "dialog"); node._options = options; tools.append(options);
    }
    node.append(heading);
    const body = el("div", "message-content"); node._body = body; node.append(body);
    if (record.request.data?.reminder) body.append(el("div", "notification-title source-attribution", `Scheduled by ${record.request.data.reminder.creator_label}`));
    if (!agent && !stacked) {
      const source = record.request.source || {};
      const definition = snapshot.settings?.agent_definitions?.[source.agent?.type];
      const identifier = source.agent?.data?.[definition?.identifier_field] || source.agent?.id;
      const label = [source.group, source.agent_title || source.task || identifier, source.browser_pane_id ? `BMUX pane ${source.browser_pane_id}` : source.pane_id ? `Pane ${source.pane_id}` : ""].filter(Boolean).join(" · ");
      if (label) body.append(el("div", "notification-title source-attribution", label));
    }
    if (agent && !stacked && !record.question_id && record.request.title !== identity.group && record.request.title !== identity.title) body.append(el("div", "notification-title", record.request.title));
    const messages = cardMessages(record);
    node._messages = [];
    if (messages.length > 1) {
      const thread = el("ol", "message-thread"); thread.setAttribute("aria-label", `${messages.length} messages from this agent`);
      for (const item of messages) {
        const entry = el("li", "message-thread-item"); entry.dataset.id = item.id;
        const header = el("div", "message-header");
        header.append(el("div", "hint", `${item.id === record.id ? "Latest · " : ""}${item.request.title}`), relativeTimestamp(item));
        entry.append(header, messageBody(item));
        node._messages.push({ record: item, element: entry });
        thread.append(entry);
      }
      node._thread = thread; body.append(thread);
    } else {
      const message = messageBody(record);
      body.append(message); node._messages.push({ record, element: message });
    }
    const layout = template(record).layout;
    const content = el("div", "details-content"); node._content = content;
    let previousScroll = 0;
    content.addEventListener("scroll", () => {
      node._followLogs = content.scrollHeight - content.scrollTop - content.clientHeight < 30;
      if (snapshot.shell_only && content.scrollTop !== previousScroll) native({ native: "shell_scroll", direction: content.scrollTop < previousScroll ? "up" : "down" });
      previousScroll = content.scrollTop;
    });
    const sections = messageSections(record, node);
    if (sections) { node.classList.add("stack-card"); body.append(sections); }
    const outreach = outreachCard(record);
    if (outreach) body.append(outreach);
    const bundle = socialReview(record, node);
    if (bundle) {
      const review = node.querySelector(".social-review");
      body.append(review);
    } else if (record.request.media?.length) body.append(mediaView(record, record.request.media.map((_, index) => index)));
    const actions = el("div", "actions"); node._actions = actions;
    const choices = record.request.actions || [];
    for (const [index, action] of choices.filter(action => !bundle && action.kind !== "focus" && !(historyCard(record) && action.id === "acknowledge")).entries()) {
      const control = button(action.label, () => action.id === "acknowledge" ? acknowledge(record) : act(record.id, action.id, drafts.get(record.id) || ""), index === 0 ? "primary" : "");
      control.title = action.label;
      control.dataset.actionId = action.id;
      actions.append(control);
    }
    const answerRow = el("div", "answer-row"); answerRow.append(actions);
    node.append(answerRow);
    const questionOptions = agent && choices.length > 0 && (record.question_id || ["question", "permission", "agent-approval"].includes(record.request.template));
    if (questionOptions) {
      node.append(autoYesControl(record, true));
    }
    let replyToggle = null;
    if (!snapshot.demo && (!bundle || singleSocialTarget(record)) && (record.request.source?.pane_id || savedConversation(record) || record.request.template !== "update" && hasBlock(layout, "reply"))) {
      const toAgent = Boolean(record.question_id || savedConversation(record) || record.request.response_destination === "agent_message" || record.request.template === "update" && (record.request.source?.pane_id || record.request.deliver_at && record.request.source?.session_id));
      const reply = el("div", "reply");
      const revision = revisionChoice(record);
      const replyLabel = revision || singleSocialTarget(record) ? "Changes to the draft" : toAgent ? "Reply to agent" : "Your reply";
      const open = replyStates.get(record.id) ?? Boolean(drafts.get(record.id));
      const toggle = button("Reply", () => {
        if (mobileHost() && !archivedRecord(record) && !singleSocialTarget(record) && record.request.source?.pane_id && !record.request.deliver_at) { setShellReply(true); return; }
        const next = !(replyStates.get(record.id) ?? Boolean(drafts.get(record.id)));
        const previousReplyHeight = reply.hidden ? 0 : reply.offsetHeight + 12;
        replyStates.set(record.id, next); pauseTimer(); expanded = true;
        reply.hidden = !next; row.hidden = !next; toggle.setAttribute("aria-expanded", String(next));
        if (resizedSize) resizedSize.height = Math.min(geometry.max_height || 860, resizedSize.height + (next ? reply.offsetHeight + 12 : 0) - previousReplyHeight);
        render(false);
        if (next) { native({ native: "text_focus", active: true }); input.focus({ preventScroll: true }); }
      }, "utility reply-toggle");
      toggle.setAttribute("aria-expanded", String(open)); toggle.setAttribute("aria-controls", "notification-reply-row");
      replyToggle = toggle; reply.hidden = !open;
      const label = el("label", "reply-label", replyLabel); label.htmlFor = "notification-reply"; reply.append(label);
      const row = el("div", "reply-row");
      row.id = "notification-reply-row"; row.hidden = !open;
      const input = el("textarea"); input.id = "notification-reply"; input.rows = 2;
      input.setAttribute("aria-label", replyLabel);
      input.placeholder = revision ? "Describe the changes..." : "Message...";
      input.value = drafts.get(record.id) || "";
      input.addEventListener("input", () => { drafts.set(record.id, input.value); updateCard(); });
      input.addEventListener("keydown", event => { if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) { event.preventDefault(); act(record.id, "reply", input.value); } });
      node._reply = input; row.append(input);
      const send = button(revision?.label || "Send", () => act(record.id, "reply", input.value), "primary send");
      send.title = `${revision?.label || "Send reply"} (Command + Enter)`; node._send = send; row.append(send); reply.append(row); node.append(reply);
    }
    const notice = el("div", "notice"); notice.setAttribute("role", "status"); node._notice = notice; node.append(notice);
    const utilities = el("div", "controls");
    {
      const detailButton = iconButton(details ? "Hide details" : "Details", "m6 9 6 6 6-6", toggleDetails, "details-toggle");
      detailButton.disabled = record.details_available === false;
      if (detailButton.disabled) detailButton.title = "Details are unavailable for this message";
      detailButton.setAttribute("aria-expanded", String(details)); node._detailsButton = detailButton; utilities.append(detailButton);
    }
    if (!snapshot.remote && record.request.source?.browser_pane_id && record.request.source?.browser_session) {
      utilities.classList.add("session-controls");
      const openBrowser = button("Open browser", async () => {
        openBrowser.disabled = true;
        try { await call({ op: "open_browser", id: record.id }); }
        catch (error) { showError(error); }
        finally { openBrowser.disabled = false; }
      }, "primary open-session");
      openBrowser.title = "Open the browser session and select this pane";
      utilities.append(openBrowser);
    } else if (record.request.source?.pane_id || snapshot.settings?.agent_definitions?.[record.request.source?.agent?.type]?.focus_command || savedConversation(record) || choices.some(action => action.kind === "focus")) {
      utilities.classList.add("session-controls");
      const focus = choices.find(action => action.kind === "focus");
      const openSession = button("Open", () => focus ? act(record.id, focus.id, "") : focusSession(record.id, { op: "focus", id: record.id }), "primary open-session");
      openSession.setAttribute("aria-label", "Open session"); openSession.title = "Open the originating session"; node._openSession = openSession; utilities.append(openSession);
    }
    if (sections || openOptions(record).length) {
      utilities.querySelector(".open-session")?.remove();
      const open = button("Open", () => showOpenMenu(record, node._activeSectionCard || null), "primary open-session");
      open.setAttribute("aria-haspopup", "dialog"); open.setAttribute("aria-label", "Open destinations"); openMenuIndicator(open);
      node._openAvailable = () => openOptions(record, node._activeSectionCard || null).length > 0;
      node._openSession = open; utilities.append(open);
    }
    let openJob = null;
    if (record.request.source?.job_id && record.details_available !== false) {
      openJob = button("Go to job", async () => {
        openJob.disabled = true;
        try { await call({ op: "open_job", id: record.id }); }
        catch (error) { showError(error); }
        finally { openJob.disabled = false; }
      }, "open-job");
      openJob.title = "Show job folder in Finder";
    }
    if (!utilities.querySelector(".open-session") && !record.request.source?.job_id) {
      const openSession = button("Open", () => focusSession(record.id, { op: "focus", id: record.id }), "primary open-session");
      openSession.setAttribute("aria-label", "Open session"); openSession.disabled = true; openSession.title = "This message has no originating session";
      utilities.classList.add("session-controls"); utilities.append(openSession);
    }
    if (actions.childElementCount === 1 && actions.firstElementChild.dataset.actionId === "acknowledge") {
      utilities.classList.add("session-controls");
      utilities.append(actions);
    }
    const footerActions = el("div", "footer-actions segmented-control");
    footerActions.setAttribute("role", "group"); footerActions.setAttribute("aria-label", "Message actions");
    const sessionControl = utilities.querySelector(".open-session");
    if (sessionControl) footerActions.append(sessionControl);
    if (openJob) footerActions.append(openJob);
    utilities.classList.add("session-controls");
    if (actions.parentElement === utilities) footerActions.append(actions);
    else if (!historyCard(record)) {
      const control = button("Got it", () => acknowledge(record), "primary acknowledge");
      node._acknowledge = control; footerActions.append(control);
    }
    const ack = footerActions.querySelector(".acknowledge, [data-action-id=acknowledge]");
    if (ack && !singleSocialTarget(record) && record.request.source?.pane_id) {
      ack.setAttribute("aria-haspopup", "menu"); ack.setAttribute("aria-expanded", "false");
    }
    if (replyToggle) footerActions.append(replyToggle);
    utilities.append(footerActions);
    node.append(utilities);
    if (!readOnly) loadSessionTargets(record, node);
    return node;
  }
  function syncCardDetails(record, node = card, showDetails = details) {
    if (!node) return;
    node._body.hidden = false;
    if (node._detailsButton) {
      node._detailsButton.setAttribute("aria-label", showDetails ? "Hide details" : "Details");
      if (!node._detailsButton.disabled) node._detailsButton.title = showDetails ? "Hide details" : "Details";
      node._detailsButton.setAttribute("aria-expanded", String(showDetails));
    }
    const content = node._content;
    syncMobileMessages(node, showDetails);
    if (!showDetails) {
      if (content.isConnected) {
        content.hidden = true;
      }
      return;
    }
    content.hidden = false;
    if (content.isConnected) return;
    const layout = template(record).layout, primitives = {};
    if (hasBlock(layout, "logs")) {
      const section = el("div", "log-output");
      if (!mobileHost()) section.append(el("div", "block-label", "Recent output"));
      const cached = snapshot.remote ? mobileShellCache.get(record.id) : null;
      const logs = el("pre", "logs", cached == null ? "Loading recent output..." : "");
      if (cached != null) { logs._raw = cached; renderAnsi(logs, cached); }
      if (mobileHost()) installLogSelection(logs, Boolean(record.request.source?.pane_id));
      node._logs = logs; section.append(logs); primitives.logs = section;
    }
    // Keep the message and inline media mounted while Details shows the output.
    const detailBlocks = blocks => (blocks || []).filter(block => !["text", "media", "choices", "reply"].includes(block.type))
      .map(block => block.children ? { ...block, children: detailBlocks(block.children) } : block);
    renderBlocks(detailBlocks(layout), content, record, true, primitives);
    node._followLogs = true;
    node._body.append(content);
    syncMobileMessages(node, showDetails);
    if (snapshot.remote) {
      const follow = () => {
        if (node.isConnected && node._followLogs && !hasLogSelection(node._logs)) content.scrollTop = content.scrollHeight;
      };
      const observer = new ResizeObserver(() => { if (!node.isConnected) observer.disconnect(); else follow(); });
      observer.observe(content);
      if (node._logs) observer.observe(node._logs);
      requestAnimationFrame(follow);
    }
  }
  function syncMobileMessages(node, showDetails) {
    const shell = snapshot.remote && showDetails && Boolean(node._logs?._raw?.trim());
    for (const item of node._messages || []) item.element.hidden = Boolean(shell && item.record.question_id);
    if (node._thread) node._thread.hidden = node._messages.every(item => item.element.hidden);
  }
  function updateCard() {
    if (!card || !current) return;
    const record = records.get(current); if (!record) return;
    const wasPending = card._wasPending;
    if (card._signature !== cardSignature(record) && !shellReply && !hasLogSelection(card._logs)) {
      const scroll = card._content.scrollTop, follow = card._followLogs, active = document.activeElement === card._reply;
      const selection = card._reply ? [card._reply.selectionStart, card._reply.selectionEnd] : null;
      stopContext();
      const replacement = createCard(record); card.replaceWith(replacement); card = replacement;
      syncCardDetails(record); card._followLogs = follow; card._content.scrollTop = scroll;
      if (active && card._reply) { card._reply.focus({ preventScroll: true }); if (selection) card._reply.setSelectionRange(...selection); }
      startContext();
    }
    const isPending = pending(record) && !record.dismissed_at && !record.ignored;
    const canReply = isPending || savedConversation(record) && archivedRecord(record);
    if (card._thread && !card._thread._positioned) { card._thread.scrollTop = card._thread.scrollHeight; card._thread._positioned = true; }
    card._wasPending = isPending;
    if (wasPending && !isPending && !preview && !shellReply && !mobileHost()) {
      clearTimeout(completionTimer);
      const id = current;
      completionTimer = setTimeout(() => {
        if (current !== id || queue) return;
        advanceAfter(record);
      }, 180);
    }
    const update = record.request.template === "update";
    const alert = record.request.data?.event === "agent_alert";
    const busy = actionsInProgress.has(current);
    card._status.classList.toggle("alert", alert && isPending);
    card._status.textContent = record.ignored ? "Ignored" : record.status === "delivering" || busy ? "Sending..." : isPending ? (alert ? "! Alert" : "") : record.status === "resolved" ? (alert ? "Recovered" : update ? "Seen" : "Sent") : record.status;
    card.querySelector(".acknowledge[aria-haspopup=menu], [data-action-id=acknowledge][aria-haspopup=menu]")?.setAttribute("aria-expanded", String(menu === "acknowledge"));
    card._options?.setAttribute("aria-expanded", String(menu === "options" || menu === "agent" || menu === "ignore"));
    const feedback = Boolean(drafts.get(record.id)?.trim());
    for (const control of card._actions.querySelectorAll("button")) control.disabled = control.dataset.actionId === "acknowledge"
      ? busy || Boolean(record.dismissed_at || record.ignored)
      : !isPending || busy || Boolean(record.question_id && feedback) || Boolean(revisionChoice(record) && control.dataset.actionId === "post" && feedback);
    if (card._openSession) card._openSession.disabled = busy || Boolean(card._openAvailable && !card._openAvailable());
    if (card._acknowledge) card._acknowledge.disabled = busy || Boolean(record.dismissed_at || record.ignored);
    if (historyCard(record)) card.querySelectorAll('.acknowledge, [data-action-id="acknowledge"]').forEach(control => control.remove());
    if (card._send) card._send.disabled = !canReply || busy || !card._reply.value.trim();
    if (card._reply) card._reply.readOnly = !canReply || busy;
    for (const control of card._socialControls || []) control.disabled = !isPending || busy;
    card._updateSocial?.();
    if (actionErrors.has(current)) card._notice.textContent = actionErrors.get(current);
    else if (historyReplySent.has(current)) card._notice.textContent = "Reply sent";
    else if (contextErrors.has(current)) card._notice.textContent = contextErrors.get(current);
    else if (record.error) card._notice.textContent = record.error;
    else if (record.ignored) card._notice.textContent = record.request.kind === "completed" && ignoredJobs.includes(record.request.source?.job_id) ? "Successful runs ignored for this job" : "Agent ignored";
    else if (!isPending) card._notice.textContent = record.response ? (update ? "Acknowledged" : "Reply sent") : `Request ${record.status}`;
    else card._notice.textContent = "";
    updateAutoYes();
  }
  function installLogSelection(logs, canReply) {
    if (snapshot.native_selection && window.nfnMobile?.selectText) {
      // Hand selection to the native read-only text view, outside WebKit's
      // gesture recognizers and the notification gallery's swipe handler.
      let touch = null, timer = null;
      logs.classList.add("native-text-selection");
      const cancel = () => {
        clearTimeout(timer); timer = null; touch = null; logs._selecting = false;
        window.nfnMobile.releaseSelection(logs);
      };
      logs._cancelSelection = cancel;
      logs.addEventListener("touchstart", event => {
        cancel();
        if (event.touches.length !== 1) return;
        const point = event.touches[0];
        touch = { x: point.clientX, y: point.clientY, at: performance.now() };
        logs._selecting = true; window.nfnMobile.holdSelection(logs);
        timer = setTimeout(() => {
          const point = touch;
          if (!point || !logs.isConnected) { cancel(); return; }
          window.nfnMobile.selectText(logs, point.x, point.y);
          cancel();
        }, 500);
      }, { passive: true });
      logs.addEventListener("touchmove", event => {
        const point = event.touches[0];
        if (touch && (!point || event.touches.length !== 1 || Math.hypot(point.clientX - touch.x, point.clientY - touch.y) >= 8)) cancel();
      }, { passive: true });
      logs.addEventListener("touchcancel", cancel, { passive: true });
      logs.addEventListener("touchend", () => {
        const point = touch;
        cancel();
        if (canReply && point && performance.now() - point.at < 350) setShellReply(true);
      }, { passive: true });
      return;
    }
    let touch = null, releaseTimer = null, touching = false;
    const hasRange = () => {
      const selection = window.getSelection();
      return selection && !selection.isCollapsed && (logs.contains(selection.anchorNode) || logs.contains(selection.focusNode));
    };
    const finish = () => {
      if (touching || hasRange()) return;
      logs._selecting = false;
      window.nfnMobile?.releaseSelection(logs);
    };
    const hold = () => {
      clearTimeout(releaseTimer); logs._selecting = true;
      window.nfnMobile?.holdSelection(logs);
      // iOS cannot select output while the separate shell input owns editing.
      if (document.activeElement?.classList.contains("shell-keyboard")) document.activeElement.blur();
    };
    const release = () => {
      clearTimeout(releaseTimer);
      // WebKit can cancel pointer events when its native selection gesture wins.
      // Keep the DOM stable until selectionchange has established the range.
      releaseTimer = setTimeout(finish, 1000);
    };
    logs.addEventListener("touchstart", () => { touching = true; hold(); }, { passive: true });
    logs.addEventListener("touchend", () => { touching = false; release(); }, { passive: true });
    logs.addEventListener("touchcancel", () => { touching = false; release(); }, { passive: true });
    logs._selectionChanged = () => { if (!touching && !touch && !hasRange()) finish(); };
    logs._cancelSelection = () => {
      touch = null; touching = false; clearTimeout(releaseTimer); logs._selecting = false;
      window.nfnMobile?.releaseSelection(logs);
    };
    logs.addEventListener("pointerdown", event => {
      hold();
      touch = { x: event.clientX, y: event.clientY, at: performance.now() };
    });
    logs.addEventListener("pointermove", event => {
      if (touch && Math.hypot(event.clientX - touch.x, event.clientY - touch.y) >= 8) {
        touch = null; release();
      }
    });
    logs.addEventListener("pointercancel", () => { touch = null; release(); });
    logs.addEventListener("pointerup", event => {
      const start = touch; touch = null;
      release();
      const selection = window.getSelection();
      if (canReply && start && performance.now() - start.at < 350
        && Math.hypot(event.clientX - start.x, event.clientY - start.y) < 8
        && (!selection || selection.isCollapsed)) {
        touching = false; finish(); clearTimeout(releaseTimer); setShellReply(true);
      }
    });
  }
  function hasLogSelection(logs) {
    const selection = window.getSelection();
    return Boolean(logs && (logs._selecting || selection && !selection.isCollapsed
      && (logs.contains(selection.anchorNode) || logs.contains(selection.focusNode))));
  }
  let selectionCopyTimer = null, selectionPointerDown = false, lastCopiedSelection = "";
  function copyMessageSelection() {
    clearTimeout(selectionCopyTimer);
    const selection = window.getSelection();
    const inMessage = node => {
      const element = node?.nodeType === 1 ? node : node?.parentElement;
      return element?.closest("#surface > .card")
        && !element.closest("input,textarea,select,button,[contenteditable='true']");
    };
    if (!selection || selection.isCollapsed || !inMessage(selection.anchorNode) || !inMessage(selection.focusNode)) {
      lastCopiedSelection = "";
      return;
    }
    const text = selection.toString();
    if (!text.trim() || text === lastCopiedSelection) return;
    lastCopiedSelection = text;
    native({ native: "copy_text", text });
  }
  document.addEventListener("selectionchange", () => {
    card?._logs?._selectionChanged?.();
    clearTimeout(selectionCopyTimer);
    if (!selectionPointerDown) selectionCopyTimer = setTimeout(copyMessageSelection, 200);
  });
  document.addEventListener("pointerdown", () => { selectionPointerDown = true; clearTimeout(selectionCopyTimer); });
  document.addEventListener("pointerup", () => { selectionPointerDown = false; copyMessageSelection(); });
  document.addEventListener("pointercancel", () => { selectionPointerDown = false; });
  document.addEventListener("keyup", copyMessageSelection);
  function showLog(log) {
    if (!card?._logs || card._logs._raw === log || hasLogSelection(card._logs)) return false;
    const logs = card._logs, scroller = card._content;
    const atBottom = logs._raw == null || card._followLogs && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 30;
    logs._raw = log; renderAnsi(logs, log || "No output yet");
    card._followLogs = atBottom;
    if (atBottom) scroller.scrollTop = scroller.scrollHeight;
    return true;
  }
  async function refreshContext(useCache = false) {
    if ((!details && menu !== "agent") || queue || settingsOpen || !current || !card || contextRequest?.card === card) return;
    const id = current, request = { card }, inputRevision = shellInputRevision; contextRequest = request;
    const ownsContext = () => contextRequest === request && id === current && card === request.card
      && (details || menu === "agent") && !queue && !settingsOpen;
    try {
      const value = await (snapshot.remote ? captureMobileShell(id, useCache && menu !== "agent") : call({ op: "context", id }));
      if (!ownsContext()) return;
      contextErrors.delete(id);
      if (actionErrors.get(id) === "Machine is offline") actionErrors.delete(id);
      updateCard();
      // A capture requested before the last key was sent can be older than what is shown.
      const changedLogs = inputRevision === shellInputRevision && card._logs && card._logs._raw !== value.log;
      const before = changedLogs ? host.getBoundingClientRect() : null;
      if (changedLogs) showLog(value.log);
      syncMobileMessages(card, details);
      const agent = host.querySelector(".agent-controls");
      if (agent && agent.dataset.built !== "yes") {
        const beforeMenu = host.getBoundingClientRect();
        agent.replaceChildren();
        agent.dataset.built = "yes";
        if (value.source?.provider === "codex" && value.models?.length) {
          const row = el("div", "model-controls"), models = el("select"), effort = el("select"); models.setAttribute("aria-label", "Model"); effort.setAttribute("aria-label", "Reasoning effort");
          for (const model of value.models) { const option = el("option", "", model); option.value = model; models.append(option); }
          if (value.source.model) models.value = value.source.model;
          for (const level of ["low", "medium", "high", "xhigh", "max"]) { const option = el("option", "", level); option.value = level; effort.append(option); } effort.value = "high";
          row.append(models, effort, button("Set model", async () => { try { await call({ op: "model", id, model: models.value, effort: effort.value }); } catch (error) { showError(error); } })); agent.append(row);
        }
        buildPlugins(agent, value.plugins || [], value.models || [], id);
        if (!agent.childElementCount) agent.append(el("div", "meta", "No controls available"));
        animateLayout(beforeMenu, false);
      }
      if (before && !layoutAnimation) animateLayout(before, false);
    } catch (error) {
      if (ownsContext()) {
        const message = String(error.message || error); contextErrors.set(id, message);
        if (card._logs && card._logs._raw == null) card._logs.textContent = message;
        updateCard();
      }
    }
    finally { if (contextRequest === request) contextRequest = null; }
  }
  function buildPlugins(parent, plugins, models, id) {
    if (!plugins.length) return;
    const group = el("div", "plugin-controls"), select = el("select"), fields = el("div", "plugin-fields");
    select.setAttribute("aria-label", "Agent action");
    for (const plugin of plugins) { const option = el("option", "", plugin.title); option.value = plugin.id; option.disabled = !plugin.available; select.append(option); }
    const inputs = new Map();
    function renderFields() {
      fields.replaceChildren(); inputs.clear(); const plugin = plugins.find(p => p.id === select.value); if (!plugin) return;
      for (const parameter of plugin.parameters || []) {
        const label = el("label", "", parameter.title);
        const options = parameter.options?.length ? parameter.options : parameter.kind === "model" ? models : parameter.kind === "effort" ? ["low", "medium", "high", "xhigh", "max"] : parameter.kind === "boolean" ? ["false", "true"] : [];
        const input = el(options.length ? "select" : "input");
        for (const option of options) { const element = el("option", "", option); element.value = option; input.append(element); }
        if (parameter.default_value) input.value = parameter.default_value;
        inputs.set(parameter.name, input); label.append(input); fields.append(label);
      }
    }
    select.addEventListener("change", () => { const before = host.getBoundingClientRect(); renderFields(); animateLayout(before, false); }); renderFields();
    group.append(select, fields, button("Run action", async () => {
      const parameters = Object.fromEntries([...inputs].map(([key, input]) => [key, input.value]));
      try { const value = await call({ op: "plugin", id, action_id: select.value, parameters }); if (card?._notice) card._notice.textContent = value.run?.progress || "Action started"; } catch (error) { showError(error); }
    })); parent.append(group);
  }
  async function selectAllNotifications(checked) {
    if (bulkBusy) return;
    selectedNotifications.clear();
    if (!checked) { render(); return; }
    bulkBusy = true; queueError = ""; render();
    try {
      while (unseenPending > 0) addPendingPage(await call({ op: "list", offset: pendingOffset, pending_only: true }));
      for (const record of pendingCards()) selectedNotifications.add(record.id);
    } catch (error) { queueError = String(error.message || error); }
    finally { bulkBusy = false; render(); }
  }
  async function dismissNotifications(ids) {
    if (bulkBusy || !ids.length) return;
    bulkBusy = true; queueError = ""; render();
    try {
      const previous = ids.flatMap(id => records.has(id) ? cardMessages(records.get(id)).filter(item => item.id !== id) : []);
      const result = await call({ op: "dismiss_many", ids });
      for (const record of previous) records.set(record.id, { ...record, status: "superseded" });
      for (const record of result.records || []) { records.set(record.id, record); selectedNotifications.delete(record.id); }
      searchItems = searchItems.filter(record => !ids.includes(record.id));
      pendingOffset = pendingRecords().length;
      historyItems = []; historyOffset = 0;
    } catch (error) { queueError = String(error.message || error); }
    finally { bulkBusy = false; render(); }
  }
  async function loadIgnoredAgents() {
    ignoredBusy = true; queueError = ""; render();
    try { const result = await call({ op: "ignored_agents" }); ignoredAgents = result.agents || []; ignoredJobs = result.jobs || []; }
    catch (error) { queueError = String(error.message || error); }
    finally { ignoredBusy = false; render(); }
  }
  async function setJobSuccessIgnored(job, ignored, record) {
    if (ignoredBusy) return;
    ignoredBusy = true; render();
    try {
      const result = await call({ op: "ignore_job_success", job_id: job, ignored });
      for (const item of result.records || []) records.set(item.id, item);
      ignoredJobs = ignored ? [...new Set([...ignoredJobs, job])] : ignoredJobs.filter(item => item !== job);
      queueError = "";
      if (record && current === record.id && records.get(record.id)?.ignored) await advanceAfter(record);
    } catch (error) {
      if (record) showError(error, record.id); else queueError = String(error.message || error);
    } finally { ignoredBusy = false; render(); }
  }
  async function setAgentIgnored(record, ignored) {
    if (ignoredBusy) return;
    ignoredBusy = true; render();
    try {
      const result = await call({ op: ignored ? "ignore" : "unignore", id: record.id });
      for (const item of result.records || []) records.set(item.id, item);
      if (result.agents) ignoredAgents = result.agents;
      if (ignored) {
        menu = null;
        if (current === record.id) await advanceAfter(record);
      } else {
        ignoredAgents = ignoredAgents.filter(agent => agent.id !== record.id);
      }
      queueError = "";
    } catch (error) {
      if (ignored) showError(error, record.id); else queueError = String(error.message || error);
    } finally { ignoredBusy = false; render(); }
  }
  function updateQueueCursor(list, moveFocus = false) {
    const rows = [...list.querySelectorAll("[data-queue-record]")];
    let index = rows.findIndex(row => row.dataset.queueRecord === queueCursor);
    if (index < 0) index = queueCursor ? Math.min(list._cursorIndex || 0, Math.max(0, rows.length - 1)) : 0;
    list._cursorIndex = index;
    queueCursor = rows[index]?.dataset.queueRecord || null;
    rows.forEach((row, position) => {
      row.dataset.selected = String(position === index);
      row.querySelector(".queue-number").textContent = String(Math.abs(position - index));
    });
    const mode = list.querySelector(".queue-mode");
    if (mode) mode.textContent = `${document.activeElement === list._search ? "SEARCH" : checkMode ? "SELECT" : "NORMAL"}${queueCount ? ` ${queueCount}` : ""}>`;
    if (moveFocus && rows[index]) {
      rows[index].querySelector(".queue-item").focus({ preventScroll: true });
      rows[index].scrollIntoView({ block: "nearest" });
    }
  }
  function scheduleSearch(restore = null) {
    clearTimeout(searchTimer); ++searchVersion;
    searchItems = []; searchOffset = 0; searchMore = false; searchBusy = Boolean(queueQuery.trim());
    queueRestore = restore; queueCursor = restore?.cursor || null; queueCount = ""; queueError = ""; selectedNotifications.clear();
    render();
    if (queueQuery.trim()) searchTimer = setTimeout(() => searchMessages(true), 150);
  }
  function toggleCheckMode() {
    if (history || ignoredOpen || bulkBusy) return;
    checkMode = !checkMode; selectedNotifications.clear(); queueCount = ""; render();
  }
  async function searchMessages(reset = false) {
    const version = searchVersion, query = queueQuery.trim(), pendingOnly = !history;
    if (!query) return;
    searchBusy = true; render();
    try {
      const offset = reset ? 0 : searchOffset;
      const result = await call({ op: "list", offset, pending_only: pendingOnly, query });
      if (version !== searchVersion) return;
      searchItems = reset ? result.records || [] : [...searchItems, ...(result.records || [])];
      searchOffset = result.next_offset || offset + 50; searchMore = result.records?.length === 50;
    } catch (error) { if (version === searchVersion) queueError = String(error.message || error); }
    finally { if (version === searchVersion) { searchBusy = false; render(); } }
  }
  function renderQueue() {
    let list = host.querySelector(".queue");
    if (!list) {
      list = el("div", "queue");
      const segments = el("div", "segments"); segments.setAttribute("role", "tablist"); segments.setAttribute("aria-label", "Notifications");
      for (const [label, isHistory] of [["Pending", false], ["History", true]]) {
        const tab = button(label, () => {
          if (history === isHistory && !ignoredOpen) return;
          list._scroll[history ? "history" : "pending"] = list._content.scrollTop;
          history = isHistory; ignoredOpen = false; queueCursor = null; queueRestore = null; checkMode = false; selectedNotifications.clear(); queueError = "";
          if (queueQuery.trim()) scheduleSearch(); else render();
          list._content.scrollTop = list._scroll[history ? "history" : "pending"] || 0;
          if (history && !queueQuery.trim()) loadHistory(true);
        });
        tab.setAttribute("role", "tab"); tab.dataset.history = String(isHistory); segments.append(tab);
      }
      const ignored = button("Ignored agents", () => { ignoredOpen = true; ++searchVersion; clearTimeout(searchTimer); selectedNotifications.clear(); loadIgnoredAgents(); });
      ignored.setAttribute("role", "tab"); ignored.dataset.ignored = "true"; segments.append(ignored);
      list._scroll = {};
      const search = el("div", "queue-search");
      const mode = el("span", "queue-mode", "NORMAL>"); mode.setAttribute("aria-label", "Navigation mode");
      list._search = el("input"); list._search.type = "search"; list._search.placeholder = "Search messages (/)";
      list._search.setAttribute("aria-label", "Search messages"); list._search.autocomplete = "off";
      list._search.addEventListener("input", () => { queueQuery = list._search.value; scheduleSearch(); if (!queueQuery.trim() && history && !historyItems.length) loadHistory(true); });
      list._checkMode = button("Select", toggleCheckMode, "utility queue-check-mode"); list._checkMode.setAttribute("aria-label", "Select messages");
      search.append(mode, list._search, list._checkMode); list._searchBar = search;
      list._content = el("div", "queue-content");
      list.append(segments, search, list._content);
      list.addEventListener("focusin", event => {
        const row = event.target.closest("[data-queue-record]");
        if (row) queueCursor = row.dataset.queueRecord;
        updateQueueCursor(list);
      });
      list.addEventListener("focusout", () => requestAnimationFrame(() => updateQueueCursor(list)));
    }
    list._searchBar.hidden = ignoredOpen;
    list._checkMode.hidden = history; list._checkMode.disabled = bulkBusy;
    list._checkMode.textContent = checkMode ? "Done" : "Select"; list._checkMode.setAttribute("aria-pressed", String(checkMode));
    if (list._search.value !== queueQuery) list._search.value = queueQuery;
    for (const tab of list.querySelectorAll('[role="tab"]')) tab.setAttribute("aria-selected", String(ignoredOpen ? tab.dataset.ignored === "true" : tab.dataset.history === String(history)));
    if (ignoredOpen) {
      const signature = JSON.stringify(["ignored", ignoredAgents, ignoredJobs, ignoredBusy, queueError]);
      if (list.dataset.signature === signature) return list;
      list.dataset.signature = signature; list._content.replaceChildren();
      if (queueError) list._content.append(el("div", "notice", queueError));
      for (const agent of ignoredAgents) {
        const row = el("div", "queue-row ignored-agent");
        const identity = sourceHeading({ request: { source: agent.source, title: agent.title } });
        const label = el("div", "queue-item"); label.append(el("strong", "", [identity.group, identity.title].filter(Boolean).join("/")), el("div", "meta", agent.machine_id));
        const restore = button("Stop ignoring", () => setAgentIgnored(agent, false), "utility"); restore.disabled = ignoredBusy;
        row.append(label, restore); list._content.append(row);
      }
      for (const job of ignoredJobs) {
        const row = el("div", "queue-row ignored-job");
        const label = el("div", "queue-item"); label.append(el("strong", "", job), el("div", "meta", "Successful runs ignored"));
        const restore = button("Notify on success", () => setJobSuccessIgnored(job, false), "utility"); restore.disabled = ignoredBusy;
        row.append(label, restore); list._content.append(row);
      }
      if (!ignoredAgents.length && !ignoredJobs.length) list._content.append(el("div", "empty-state", ignoredBusy ? "Loading..." : "No ignored agents or jobs"));
      return list;
    }
    const searching = Boolean(queueQuery.trim()), items = searching ? searchItems : history ? historyItems : pendingCards();
    const signature = JSON.stringify([history, checkMode, queueQuery, items.map(record => [record.id, record.created_at, record.read_at, record.pinned, queueSummary(record)]), [...selectedNotifications], bulkBusy, queueError, loadingQueue, hasMoreHistory, unseenPending, searchBusy, searchMore]);
    if (list.dataset.signature === signature) { updateQueueCursor(list); return list; }
    list.dataset.signature = signature;
    const content = list._content, scroll = content.scrollTop, rowFocused = Boolean(document.activeElement?.closest("[data-queue-record]"));
    content.replaceChildren();
    if (!history && checkMode && items.length) {
      const toolbar = el("div", "queue-selection");
      const label = el("label"); const selectAll = el("input"); selectAll.type = "checkbox"; selectAll.setAttribute("aria-label", "Select all notifications");
      selectAll.checked = (searching || unseenPending === 0) && items.every(record => selectedNotifications.has(record.id));
      selectAll.indeterminate = selectedNotifications.size > 0 && !selectAll.checked; selectAll.disabled = bulkBusy;
      selectAll.addEventListener("change", () => {
        if (!searching) { selectAllNotifications(selectAll.checked); return; }
        for (const record of items) { if (selectAll.checked) selectedNotifications.add(record.id); else selectedNotifications.delete(record.id); }
        render();
      });
      label.append(selectAll, el("span", "", bulkBusy ? "Updating..." : searching ? "Select results" : "Select all")); toolbar.append(label);
      if (selectedNotifications.size) {
        const dismiss = button(`Dismiss (${selectedNotifications.size})`, () => dismissNotifications([...selectedNotifications]), "utility dismiss-selected");
        dismiss.disabled = bulkBusy; toolbar.append(dismiss);
      }
      content.append(toolbar);
    }
    if (queueError) { const notice = el("div", "notice", queueError); notice.setAttribute("role", "status"); content.append(notice); }
    for (const record of items) {
      const summary = queueSummary(record);
      const row = el("div", "queue-row");
      row.dataset.queueRecord = record.id;
      const number = el("span", "queue-number"); number.setAttribute("aria-hidden", "true"); row.append(number);
      if (!history && checkMode) {
        const checkbox = el("input"); checkbox.type = "checkbox"; checkbox.checked = selectedNotifications.has(record.id); checkbox.disabled = bulkBusy;
        checkbox.setAttribute("aria-label", `Select ${summary.title}`);
        checkbox.addEventListener("change", () => { if (checkbox.checked) selectedNotifications.add(record.id); else selectedNotifications.delete(record.id); render(); }); row.append(checkbox);
      }
      const item = button("", () => { records.set(record.id, record); openRecord(record.id, history); }, `queue-item ${record.read_at ? "" : "unread"}`);
      const header = el("div", "message-header");
      const title = el("span", "queue-title");
      if (record.pinned) title.append(pinIndicator());
      title.append(el("strong", "", summary.title));
      header.append(title, relativeTimestamp(record));
      item.append(header, el("div", "meta", summary.message)); row.append(item);
      if (!history) {
        const dismiss = iconButton(`Dismiss ${summary.title}`, "M6 6l12 12M18 6L6 18", () => dismissNotifications([record.id]), "dismiss-item");
        dismiss.disabled = bulkBusy; row.append(dismiss);
      }
      content.append(row);
    }
    if (!items.length) content.append(el("div", "empty-state", (searching ? searchBusy : loadingQueue) ? "Loading..." : searching ? "No matching messages" : history ? "No notification history" : "No pending requests"));
    if (searching ? searchMore : (history && hasMoreHistory) || (!history && unseenPending > 0)) {
      const more = button((searching ? searchBusy : loadingQueue) ? "Loading..." : "Load more", () => searching ? searchMessages() : loadHistory(), "utility");
      more.disabled = searching ? searchBusy : loadingQueue; content.append(more);
    }
    content.scrollTop = scroll;
    updateQueueCursor(list, rowFocused);
    return list;
  }
  async function loadHistory(reset = false) {
    if (loadingQueue) return;
    const isHistory = history;
    loadingQueue = true; render();
    try {
      const offset = isHistory ? reset ? 0 : historyOffset : pendingOffset;
      const result = await call({ op: "list", offset, pending_only: !isHistory });
      if (isHistory) { historyItems = reset ? result.records || [] : [...historyItems, ...(result.records || [])]; historyOffset = result.next_offset || offset + 50; hasMoreHistory = result.records?.length === 50; }
      else addPendingPage(result);
    } catch (error) { queueError = String(error.message || error); }
    finally { loadingQueue = false; render(); }
  }
  function positionAcknowledgementMenu() {
    const overlay = host.querySelector(".acknowledge-overlay"), panel = overlay?.querySelector(".acknowledge-menu");
    const trigger = card?.querySelector("[aria-haspopup=menu]");
    if (!panel || !trigger) return;
    const anchor = trigger.getBoundingClientRect(), bounds = overlay.getBoundingClientRect();
    const nativeFooter = mobileHost() && snapshot.native_chrome;
    const center = nativeFooter ? bounds.width / 2 : anchor.left + anchor.width / 2 - bounds.left;
    const left = Math.max(0, Math.min(center - panel.offsetWidth / 2, bounds.width - panel.offsetWidth));
    panel.style.left = `${left}px`;
    panel.style.bottom = `${nativeFooter ? 8 : Math.max(0, bounds.bottom - anchor.top + 8)}px`;
  }
  function fitOpenMenuHeight() {
    if (snapshot.remote || layoutAnimation || barActions) return;
    const overlay = host.querySelector(".open-overlay"), panel = overlay?.querySelector(".open-menu");
    const trigger = card?._openSession;
    if (!panel || !trigger) return;
    const available = trigger.getBoundingClientRect().top - overlay.getBoundingClientRect().top - 16;
    const needed = panel.scrollHeight + panel.offsetHeight - panel.clientHeight;
    if (needed <= available) return;
    const height = Math.min(geometry.max_height || 860, Math.ceil(host.getBoundingClientRect().height + needed - available));
    host.style.minHeight = `${height}px`;
  }
  function positionOpenMenu() {
    const overlay = host.querySelector(".open-overlay"), panel = overlay?.querySelector(".open-menu");
    const trigger = card?._openSession;
    if (!panel || !trigger) return;
    const anchor = trigger.getBoundingClientRect(), bounds = overlay.getBoundingClientRect();
    if (mobileHost() && snapshot.native_chrome) {
      panel.style.left = `${Math.max(8, (bounds.width - panel.offsetWidth) / 2)}px`;
      panel.style.bottom = "8px";
      panel.style.maxHeight = `${Math.max(80, bounds.height - 16)}px`;
      return;
    }
    panel.style.left = `${Math.max(8, Math.min(anchor.left - bounds.left, bounds.width - panel.offsetWidth - 8))}px`;
    panel.style.bottom = `${Math.max(8, bounds.bottom - anchor.top + 8)}px`;
    panel.style.maxHeight = `${Math.max(80, anchor.top - bounds.top - 16)}px`;
  }
  function renderMenu() {
    const existing = host.querySelector(".menu-overlay");
    if (!menu || !current || settingsOpen) { existing?.remove(); return; }
    if (existing?.dataset.menu === menu && existing.dataset.id === (current || "") && existing.dataset.state === JSON.stringify([ignoredJobs, ignoredAgents, ignoredBusy])) return;
    existing?.remove();
    const record = records.get(current), overlay = el("div", "menu-overlay");
    overlay.dataset.menu = menu; overlay.dataset.id = current || ""; overlay.dataset.state = JSON.stringify([ignoredJobs, ignoredAgents, ignoredBusy]);
    const panel = el("div", "menu-panel"); panel.setAttribute("role", "dialog"); panel.setAttribute("aria-label", menu === "sessions" ? "Choose a pane" : menu === "agent" ? "Agent controls" : menu === "ignore" ? "Ignore agent" : menu === "open" ? "Open" : "Notification options");
    const heading = el("div", "menu-heading");
    if (menu === "agent" || menu === "ignore") { const back = button("‹", () => toggleMenu("options"), "utility nav-step"); back.setAttribute("aria-label", "Back to options"); heading.append(back); }
    heading.append(el("span", "", menu === "sessions" ? "Choose a pane" : menu === "agent" ? "Agent controls" : menu === "ignore" ? "Ignore agent" : menu === "open" ? "Open" : "Options"));
    const close = button("×", () => toggleMenu(menu), "utility close"); close.setAttribute("aria-label", "Close menu"); heading.append(close); panel.append(heading);
    if (menu === "open" && openContext) {
      overlay.classList.add("open-overlay"); panel.classList.add("open-menu");
      for (const option of openContext.options) {
        const action = option.kind === "agent" ? button(option.label, () => {
          const context = openContext; menu = null; render();
          focusSession(context.record.id, { op: "focus", id: context.record.id, ...(context.item ? { card_id: context.item.id } : {}) });
        }, "utility menu-link") : option.kind === "file" ? button("", () => openFile(openContext.record, option), "utility menu-link menu-file")
          : externalLink(option.label, option.url, "menu-link");
        if (option.kind === "file") action.append(el("span", "menu-file-name", option.label), el("span", "meta", fileSize(option.size)));
        if (option.kind === "agent" && !snapshot.remote && !preview) action.setAttribute("aria-keyshortcuts", "O");
        const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        svg.setAttribute("viewBox", "0 0 24 24"); svg.setAttribute("fill", "none");
        svg.setAttribute("stroke", "currentColor"); svg.setAttribute("stroke-width", "2");
        svg.setAttribute("stroke-linecap", "round"); svg.setAttribute("stroke-linejoin", "round"); svg.setAttribute("aria-hidden", "true");
        const path = document.createElementNS(svg.namespaceURI, "path");
        path.setAttribute("d", option.kind === "agent"
          ? "M12 3v3m-7 4H3v6h2m14-6h2v6h-2M5 6h14v14H5ZM9 11h.01M15 11h.01M9 16h6"
          : option.kind === "file" ? "M14 3H6v18h12V7zM14 3v4h4M9 12h6M9 16h6"
          : "M10 13a5 5 0 0 0 7 .2l3-3a5 5 0 0 0-7-7l-2 2m3 6a5 5 0 0 0-7-.2l-3 3a5 5 0 0 0 7 7l2-2");
        svg.append(path); action.prepend(svg);
        if (option.kind !== "agent" && option.kind !== "file") action.addEventListener("click", () => { menu = null; render(); startContext(); });
        panel.append(action);
      }
    } else if (menu === "sessions") {
      const targets = sessionTargets.get(record.id) || [];
      panel.append(el("p", "session-locations-summary", `This conversation is open in ${targets.length} panes.`));
      for (const target of targets) {
        const label = [target.program, target.group, target.window_name, target.pane_id].filter(Boolean).join(" · ");
        const action = button(label, () => focusSession(record.id, { op: "focus", id: record.id, pane_id: target.pane_id }), "utility menu-link session-target");
        action.append(el("span", "session-target-title", [target.title, target.origin ? "Message origin" : ""].filter(Boolean).join(" · ")));
        action.disabled = openingSessions.has(record.id); panel.append(action);
      }
    } else if (menu === "acknowledge") {
      overlay.classList.add("acknowledge-overlay"); panel.classList.add("acknowledge-menu");
      panel.setAttribute("role", "menu"); panel.setAttribute("aria-label", "Session actions"); heading.remove();
      for (const [label, op] of [["Keep session alive", "dismiss"], ["Kill session", "kill_session"]]) {
        const action = button(label, () => performAction(record.id, { op, id: record.id }), `utility session-action${op === "kill_session" ? " destructive" : ""}`);
        action.setAttribute("role", "menuitem"); panel.append(action);
      }
      panel.addEventListener("keydown", event => {
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        const items = [...panel.querySelectorAll("[role=menuitem]")], index = items.indexOf(document.activeElement);
        items[event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : (index + (event.key === "ArrowUp" ? -1 : 1) + items.length) % items.length].focus();
      });
    } else if (menu === "options") {
      if (hasAgent(record)) {
        panel.append(autoYesControl(record));
        const controls = button("Agent controls", () => toggleMenu("agent"), "utility menu-link");
        controls.setAttribute("aria-haspopup", "dialog"); panel.append(controls);
      }
      if (agentKey(record)) {
        const agentIgnored = ignoredAgents.some(agent => agentKey({ machine_id: agent.machine_id, request: { source: agent.source } }) === agentKey(record));
        const ignore = button(agentIgnored ? "Stop ignoring agent" : "Ignore agent", () => agentIgnored ? setAgentIgnored(record, false) : toggleMenu("ignore"), "utility menu-link");
        ignore.disabled = ignoredBusy; if (!agentIgnored) ignore.setAttribute("aria-haspopup", "dialog"); panel.append(ignore);
      }
      const job = record.request.source?.job_id;
      if (job) {
        const ignored = ignoredJobs.includes(job);
        const toggle = button(ignored ? "Notify on successful runs" : "Ignore successful runs", () => setJobSuccessIgnored(job, !ignored, record), "utility job-notification-toggle");
        toggle.title = `Successful runs for ${job}. Failures still notify.`;
        toggle.setAttribute("aria-pressed", String(ignored)); toggle.disabled = ignoredBusy; panel.append(toggle);
      }
      panel.append(button("Notification settings", () => openSettings("options"), "utility menu-link"));
      const dismiss = button("Dismiss notification", () => performAction(record.id, { op: "dismiss", id: record.id }), "utility dismiss"); dismiss.title = "Remove this card from Pending"; panel.append(dismiss);
    } else if (menu === "ignore") {
      panel.append(el("p", "ignore-description", "Hide notifications from this agent until you stop ignoring it in the Ignored agents list."));
      const confirm = button("Confirm ignore agent", () => setAgentIgnored(record, true), "utility confirm-ignore");
      confirm.disabled = ignoredBusy; panel.append(confirm);
      panel.append(button("Cancel", () => toggleMenu("options"), "utility"));
    } else if (menu === "agent") panel.append(el("div", "agent-controls", "Loading..."));
    const notice = el("div", "notice menu-notice"); notice.setAttribute("role", "status"); panel.append(notice);
    overlay.append(panel); overlay.addEventListener("click", event => { if (event.target === overlay) toggleMenu(menu); }); host.append(overlay);
    if (menu === "acknowledge") { positionAcknowledgementMenu(); panel.querySelector("[role=menuitem]").focus({ preventScroll: true }); }
    if (menu === "sessions") panel.querySelector(".session-target")?.focus({ preventScroll: true });
    positionOpenMenu();
    updateAutoYes();
  }
  function leaveSettings() {
    if (!settingsOpen) return;
    settingsOpen = false;
    focused = false;
    native({ native: "text_focus", active: false });
    native({ native: "settings", active: false });
  }
  function closeSettings() {
    leaveSettings(); expanded = settingsReturnExpanded; menu = settingsReturnMenu; settingsReturnMenu = null; render(); startContext(); if (!menu) resumeTimer();
  }
  function openSettings(returnMenu = null) {
    if (snapshot.remote) return;
    todosOpen = false;
    if (settingsOpen) return;
    hiddenByUser = false;
    settingsReturnExpanded = expanded; settingsReturnMenu = typeof returnMenu === "string" ? returnMenu : null;
    clearTimeout(completionTimer); pauseTimer(); stopContext(); menu = null; settingsOpen = true; expanded = true;
    native({ native: "settings", active: true }); render();
  }
  async function saveSettings(patch, view) {
    if (settingsBusy) return;
    settingsBusy = true;
    if (view) {
      view.setAttribute("aria-busy", "true"); view._notice.textContent = "";
      for (const input of view.querySelectorAll("input, select")) input.disabled = true;
    }
    try {
      const result = await call({ op: "save_settings", patch });
      if (result.settings) snapshot.settings = result.settings;
      return true;
    } catch (error) {
      if (!view) { openSettings(); view = host.querySelector(".notification-settings"); }
      if (view) view._notice.textContent = String(error.message || error);
      return false;
    } finally { settingsBusy = false; view?.setAttribute("aria-busy", "false"); render(); }
  }
  function activeSilence() {
    const silence = snapshot.settings?.silence;
    return silence && silence.until > Date.now() ? silence : null;
  }
  const cornerOptions = [["top_left", "Top left"], ["top_right", "Top right"], ["bottom_left", "Bottom left"], ["bottom_right", "Bottom right"]];
  function toggleSilence(preset, view) {
    return setSilence(activeSilence()?.preset === preset ? null : preset, view);
  }
  async function setSilence(preset, view) {
    const until = preset === "today" ? new Date().setHours(24, 0, 0, 0) : Date.now() + (preset === "1h" ? 60 : 15) * 60000;
    if (!await saveSettings({ silence: preset ? { preset, until } : null }, view)) return;
    if (preset) hideBar();
    else {
      hiddenByUser = false;
      if (barActions) closeBarActions();
      else render();
    }
  }
  function showBarActions(releaseFocus) {
    if (snapshot.remote || preview || barActions) return;
    const previousFocus = document.activeElement;
    finishResize(); clearTimeout(completionTimer); pauseTimer(); stopContext();
    barActions = { previousFocus, releaseFocus, wasHidden: host.classList.contains("empty"), duration: "1h" };
    native({ native: "presentation", active: true });
    render();
    host.querySelector('.bar-actions-view [data-silence="1h"]').focus({ preventScroll: true });
    refreshHints();
  }
  function closeBarActions(restoreFocus = true) {
    const { previousFocus, releaseFocus } = barActions;
    barActions = null;
    native({ native: "presentation", active: explicitOpen || presented });
    if (releaseFocus) native({ native: "keyboard_exit", restore: restoreFocus });
    render(); startContext(); resumeTimer();
    if (!releaseFocus && restoreFocus) previousFocus?.focus({ preventScroll: true });
  }
  async function moveToCorner(view) {
    const actions = barActions;
    if (!await saveSettings({ placement: "corner" }, view) || barActions !== actions) return;
    resizeRightOffset = 0;
    if (actions.wasHidden && !activeSilence()) { hiddenByUser = false; explicitOpen = true; }
    closeBarActions();
  }
  function renderBarActions() {
    let view = host.querySelector(".bar-actions-view");
    if (!view) {
      view = el("section", "bar-actions-view");
      view.setAttribute("aria-labelledby", "bar-actions-heading");
      const heading = el("div", "settings-heading"), title = el("h1", "", "Message bar");
      title.id = "bar-actions-heading";
      heading.append(title, button("Cancel", () => closeBarActions(), "utility"));
      const action = (key, label, run, className = "utility bar-action") => {
        const control = button("", run, className);
        control.setAttribute("aria-keyshortcuts", key);
        const caption = el("span", "", label), hint = el("kbd", "", key);
        hint.setAttribute("aria-hidden", "true");
        control.append(caption, hint);
        return control;
      };
      const hide = action("H", "Hide bar", hideBar);
      view._move = action("M", "", () => moveToCorner(view));
      const silence = action("S", "Silence messages", () => setSilence(barActions.duration, view));
      const choices = el("div", "silence-choices");
      choices.setAttribute("role", "group"); choices.setAttribute("aria-label", "Duration");
      for (const [key, preset, label] of [["5", "15m", "15 minutes"], ["1", "1h", "1 hour"], ["3", "today", "Rest of today"]]) {
        const choice = action(key, label, () => setSilence(preset, view), "silence-choice");
        choice.dataset.silence = preset;
        choice.addEventListener("focus", () => {
          barActions.duration = preset;
          for (const other of choices.children) other.classList.toggle("selected", other === choice);
        });
        choices.append(choice);
      }
      choices.addEventListener("keydown", event => {
        const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -1, ArrowDown: 1 }[event.key];
        if (!step || event.altKey || event.ctrlKey || event.metaKey) return;
        const buttons = [...choices.children], index = buttons.indexOf(document.activeElement);
        event.preventDefault(); buttons[(index + step + buttons.length) % buttons.length].focus();
      });
      view._resume = action("R", "Resume messages", () => setSilence(null, view), "utility silence-resume");
      view._notice = el("div", "notice"); view._notice.setAttribute("role", "status");
      const silenceSection = el("div", "bar-silence");
      silenceSection.append(silence, choices, view._resume);
      view.append(heading, hide, view._move, silenceSection, view._notice); host.prepend(view);
    }
    const corner = cornerOptions.find(([id]) => id === snapshot.settings?.move_corner)?.[1] || "Top right";
    view._move.firstElementChild.textContent = `Move to ${corner.toLowerCase()}`;
    view._resume.hidden = !activeSilence();
  }
  function renderSettings() {
    let view = host.querySelector(".notification-settings");
    if (!view) {
      view = el("section", "notification-settings"); view.setAttribute("aria-label", "Notification settings");
      const descriptions = JSON.parse(document.getElementById("notification-setting-help").textContent);
      const withHelp = (key, row, controls) => {
        const wrapper = el("div", "setting-with-help");
        const tooltip = el("span", "setting-tooltip", descriptions[key]);
        tooltip.id = `setting-help-${key}`; tooltip.setAttribute("role", "tooltip");
        for (const control of controls) control.setAttribute("aria-describedby", tooltip.id);
        wrapper.addEventListener("focusin", () => wrapper.setAttribute("data-setting-focus", ""));
        wrapper.addEventListener("focusout", event => {
          if (!wrapper.contains(event.relatedTarget)) wrapper.removeAttribute("data-setting-focus");
        });
        const trackPointer = event => {
          if (event.pointerType === "mouse" && !host.hasAttribute("data-native-pointer")) {
            positionPointerTooltip(wrapper, event.clientX, event.clientY);
          }
        };
        wrapper.addEventListener("pointerenter", trackPointer);
        wrapper.addEventListener("pointermove", trackPointer);
        wrapper.addEventListener("pointerleave", () => {
          if (!host.hasAttribute("data-native-pointer")) wrapper.removeAttribute("data-setting-pointer");
        });
        wrapper.append(row, tooltip);
        return wrapper;
      };
      view.addEventListener("scroll", () => positionSettingTooltips(view), { passive: true });
      const heading = el("div", "settings-heading");
      if (settingsReturnMenu) {
        const back = button("‹", closeSettings, "utility nav-step"); back.setAttribute("aria-label", "Back to options"); heading.append(back);
      }
      heading.append(el("h1", "", "Notifications"), button("Close bar", hideBar, "utility close-bar")); view.append(heading);
      const silence = el("div", "setting-row silence-row"), presets = el("div", "segments silence-presets");
      presets.setAttribute("role", "group"); presets.setAttribute("aria-label", "Silence messages");
      for (const [preset, title] of [["15m", "15m"], ["1h", "1h"], ["today", "Today"]]) {
        const choice = button(title, () => toggleSilence(preset, view)); choice.dataset.silence = preset; presets.append(choice);
      }
      view._silenceLabel = el("span", "", "Silence"); silence.append(view._silenceLabel, presets);
      view.append(withHelp("silence", silence, presets.children));
      const tabs = el("div", "segments settings-tabs segmented-control"); tabs.setAttribute("role", "tablist"); tabs.setAttribute("aria-label", "Settings sections");
      const panels = new Map(); view.append(tabs);
      for (const [id, title] of [["appearance", "Appearance"], ["delivery", "Delivery"], ["shortcuts", "Shortcuts"]]) {
        const tab = button(title, () => { settingsTab = id; render(); });
        tab.setAttribute("role", "tab"); tab.id = `settings-tab-${id}`; tab.dataset.settingsTab = id;
        tab.setAttribute("aria-controls", `settings-panel-${id}`); tabs.append(tab);
        const panel = el("div", "settings-fields"); panel.id = `settings-panel-${id}`; panel.setAttribute("role", "tabpanel");
        panel.setAttribute("aria-labelledby", tab.id); panel.dataset.settingsPanel = id; panels.set(id, panel); view.append(panel);
      }
      tabs.addEventListener("keydown", event => {
        if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
        event.preventDefault(); event.stopPropagation();
        const buttons = [...tabs.children], index = buttons.indexOf(document.activeElement);
        const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : (index + (event.key === "ArrowLeft" ? -1 : 1) + buttons.length) % buttons.length;
        buttons[next].click(); buttons[next].focus();
      });
      const fields = [
        ["placement", "Position", [["notch", "Notch"], ["right", "Right side"], ["corner", "Corner"], ["custom", "Custom"]]],
        ["move_corner", "Move corner", cornerOptions],
        ["display", "Display", []],
        ["delivery", "Delivery", [["enhanced", "ClawTab"], ["native", "macOS"], ["both", "Both"]]],
        ["focus", "Focus", [["follow", "Follow macOS"], ["independent", "Always show"]]],
        ["preview_seconds", "Update duration", null],
        ["hover_expand", "Expand on hover", "checkbox"],
        ["hide_on_pane_focus", "Hide while viewing the message’s tmux pane", "checkbox"],
        ["keyboard_hints", "Keyboard hints (double Option)", "checkbox"],
        ["focus_shortcut", "Focus shortcut", "text"],
        ["silence_shortcut", "Message bar actions shortcut", "text"],
        ["sound", "Sound", "checkbox"],
        ["menu_bar_icon", "Menu bar icon", "checkbox"],
        ["require_agent_identity", "Require agent identification", "checkbox"],
        ["mobile_when_idle", "Send to mobile when idle", "checkbox"],
        ["idle_seconds", "Idle time before mobile delivery", null],
      ];
      for (const [key, title, options] of fields) {
        const category = ["keyboard_hints", "focus_shortcut", "silence_shortcut"].includes(key) ? "shortcuts" : ["delivery", "sound", "mobile_when_idle", "idle_seconds"].includes(key) ? "delivery" : "appearance";
        const form = panels.get(category);
        const row = el("label", "setting-row"), input = el(Array.isArray(options) ? "select" : "input");
        input.dataset.setting = key; input.setAttribute("aria-label", title);
        if (Array.isArray(options)) for (const [value, text] of options) { const option = el("option", "", text); option.value = value; input.append(option); }
        else if (options === "checkbox") input.type = "checkbox";
        else if (options === "text") { input.type = "text"; }
        else { input.type = "number"; input.min = key === "idle_seconds" ? "10" : "2"; input.max = key === "idle_seconds" ? "3600" : "120"; input.step = "1"; input.required = true; }
        input.addEventListener("change", () => {
          if (!input.checkValidity()) { view._notice.textContent = input.validationMessage; return; }
          const value = input.type === "checkbox" ? input.checked : input.type === "number" ? Number(input.value) : input.value;
          const patch = { [key]: value };
          if (key === "placement" && value === "custom") patch.position = snapshot.settings?.position || { right: 16, top: 12 };
          saveSettings(patch, view);
        });
        row.append(el("span", "", title), input); form.append(withHelp(key, row, [input]));
        if (key === "placement") {
          const position = el("div", "setting-position"); view._position = position;
          for (const [axis, label] of [["right", "From right"], ["top", "From top"]]) {
            const row = el("label", "setting-row"), input = el("input"); input.type = "number"; input.min = "0"; input.step = "any"; input.required = true;
            input.dataset.position = axis; input.setAttribute("aria-label", label);
            input.addEventListener("change", () => {
              if (!input.checkValidity()) { view._notice.textContent = input.validationMessage; return; }
              saveSettings({ position: { ...snapshot.settings.position, [axis]: Number(input.value) } }, view);
            });
            row.append(el("span", "", label), input); position.append(withHelp(axis, row, [input]));
          }
          form.append(position);
        }
      }
      const help = el("dl", "shortcut-help");
      for (const [keys, action] of [
        ["Focus shortcut", "Show and focus the bar. Press again to return to your app."],
        ["Message bar actions", "H hides, M moves, S silences, and 1–3 apply a duration."],
        ["Option, Option", "Toggle button hints while the bar has focus."],
        ["H / L", "Previous / next message card."],
        ["J / K", "Next / previous list row. Prefix with a count, such as 3j."],
        ["Enter", "Got it on a message card; open the selected message in a list."],
        ["O", "Open the message's session or browser."],
        ["O, O", "Open Agent when the Open menu has multiple destinations."],
        ["D / R", "Show Details / reply to the agent."],
        ["Command + Enter", "Send the reply."],
        ["V / Space", "Toggle selection mode / check the selected message."],
        ["D", "Dismiss the selected pending message."],
        ["/", "Search the current message list. Escape returns to navigation and keeps the search."],
        ["Home / End", "First / last list row."],
        ["Escape", "Clear a count or search, close settings, or collapse the bar."],
      ]) help.append(el("dt", "", keys), el("dd", "", action));
      panels.get("shortcuts").append(el("p", "shortcuts-note", "Both shortcuts work from any app. Leave a field blank to turn it off."), help);
      view._notice = el("div", "notice settings-notice"); view._notice.setAttribute("role", "status"); view.append(view._notice);
    }
    for (const tab of view.querySelectorAll("[data-settings-tab]")) {
      const active = tab.dataset.settingsTab === settingsTab;
      tab.setAttribute("aria-selected", String(active)); tab.tabIndex = active ? 0 : -1;
    }
    for (const panel of view.querySelectorAll("[data-settings-panel]")) panel.hidden = panel.dataset.settingsPanel !== settingsTab;
    if (shortcutError) view._notice.textContent = shortcutError;
    const values = { delivery: "enhanced", placement: "notch", move_corner: "top_right", display: "primary", focus: "follow", preview_seconds: 8, hover_expand: false, keyboard_hints: false, focus_shortcut: "Ctrl+Alt+w", silence_shortcut: "Ctrl+Alt+b", sound: true, menu_bar_icon: true, mobile_when_idle: true, idle_seconds: 60, ...snapshot.settings };
    const display = view.querySelector('[data-setting="display"]');
    const displays = [["primary", "Primary display"], ["built_in", "Built-in display"], ["pointer", "Follow pointer"], ...(snapshot.platform?.displays || []).map(item => [item.id, item.name])];
    if (!displays.some(([id]) => id === values.display)) displays.push([values.display, "Saved display"]);
    const displaySignature = JSON.stringify(displays);
    if (display.dataset.options !== displaySignature) {
      display.dataset.options = displaySignature; display.replaceChildren();
      for (const [value, text] of displays) { const option = el("option", "", text); option.value = value; display.append(option); }
    }
    for (const input of view.querySelectorAll("[data-setting]")) {
      input.disabled = settingsBusy;
      if (!settingsBusy && document.activeElement !== input) {
        if (input.type === "checkbox") input.checked = Boolean(values[input.dataset.setting]); else input.value = values[input.dataset.setting];
      }
    }
    const silence = activeSilence();
    view._silenceLabel.textContent = !silence ? "Silence" : silence.preset === "today" ? "Silenced today"
      : `Silenced until ${new Date(silence.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
    for (const choice of view.querySelectorAll("[data-silence]")) {
      choice.disabled = settingsBusy; choice.setAttribute("aria-pressed", String(silence?.preset === choice.dataset.silence));
    }
    view._position.hidden = values.placement !== "custom";
    for (const input of view.querySelectorAll("[data-position]")) {
      input.disabled = settingsBusy;
      if (!settingsBusy && document.activeElement !== input) input.value = values.position?.[input.dataset.position] || 0;
    }
    return view;
  }
  function positionSettingTooltips(view) {
    const top = view.getBoundingClientRect().top;
    for (const wrapper of view.querySelectorAll(".setting-with-help")) {
      const tooltip = wrapper.lastElementChild;
      if (!tooltip.offsetHeight) continue;
      wrapper.toggleAttribute("data-tooltip-below", wrapper.getBoundingClientRect().top - top < tooltip.offsetHeight);
    }
  }
  function positionPointerTooltip(wrapper, x, y) {
    wrapper.setAttribute("data-setting-pointer", "");
    const height = wrapper.lastElementChild.offsetHeight;
    const top = y + 18 + height <= innerHeight - 4 ? y + 18 : Math.max(4, y - height - 8);
    wrapper.style.setProperty("--setting-pointer-x", `${x}px`);
    wrapper.style.setProperty("--setting-tooltip-y", `${top}px`);
  }
  function canResize() {
    return current && !queue && !settingsOpen && !todosOpen && !barActions && !preview && !snapshot.remote;
  }
  function applyResizedSize() {
    const active = canResize() && resizedSize;
    host.classList.toggle("user-sized", Boolean(active));
    host.style.minHeight = "";
    host.style.width = active ? `${resizedSize.width}px` : "";
    host.style.height = active ? `${resizedSize.height}px` : "";
  }
  function normalResizeSize() {
    const width = host.style.width, height = host.style.height, classes = host.className;
    const contentDisplay = card?._content.style.display, bodyHidden = card?._body.hidden;
    host.style.width = ""; host.style.height = "";
    host.classList.remove("user-sized", "details-open");
    if (card) { card._content.style.display = "none"; card._body.hidden = false; }
    const bounds = host.getBoundingClientRect();
    host.style.width = width; host.style.height = height; host.className = classes;
    if (card) { card._content.style.display = contentDisplay; card._body.hidden = bodyHidden; }
    return { width: bounds.width, height: bounds.height };
  }
  function resizeTo(width, height, origin) {
    const east = placement !== "notch" && origin.edge.includes("e");
    // Native geometry arrives asynchronously as the right edge moves.
    const maxWidth = origin.maxWidth || (east ? geometry.max_width_e : geometry.max_width) || geometry.max_width || 1000;
    const maxHeight = Math.min(geometry.max_height || 860, geometry.list_max_height || Infinity);
    width = Math.round(Math.max(Math.min(520, maxWidth), Math.min(width, maxWidth)));
    height = Math.round(Math.max(Math.min(280, maxHeight), Math.min(height, maxHeight)));
    const showDetails = details;
    resizedSize = { width, height, showDetails };
    if (east && !geometry.corner) resizeRightOffset = origin.rightOffset + width - origin.width;
    expanded = true; pauseTimer(); stopAnimation(); applyResizedSize();
    size();
  }
  function finishResize(event) {
    if (!resizing || event && event.pointerId !== resizing.pointerId) return;
    const { control, pointerId } = resizing; resizing = null; delete host.dataset.resizeEdge;
    document.removeEventListener("pointermove", moveResize);
    document.removeEventListener("pointerup", finishResize);
    document.removeEventListener("pointercancel", finishResize);
    if (control.hasPointerCapture(pointerId)) control.releasePointerCapture(pointerId);
    host.classList.remove("resizing");
    setPointerFocus(pointerInside);
  }
  function moveResize(event) {
    if (!resizing || event.pointerId !== resizing.pointerId || resizing.native && !event.nativeResize) return;
    const { x, y, width, height, edge } = resizing;
    const dx = event.screenX - x, dy = event.screenY - y;
    if (!resizing.started && Math.hypot(dx, dy) < 3) return;
    event.preventDefault();
    resizing.started = true;
    host.classList.add("resizing");
    const horizontal = edge.includes("w") ? -dx : edge.includes("e") ? dx : 0;
    const vertical = edge.includes("s") ? dy * (geometry.align_bottom ? -1 : 1) : 0;
    resizeTo(width + horizontal * (placement === "notch" ? 2 : 1), height + vertical, resizing);
  }
  function renderResizeHandles() {
    for (const edge of ["w", "e", "s", "sw", "se"]) {
      let control = host.querySelector(`[data-resize="${edge}"]`);
      if (!control) {
        control = el("div", `resize-handle resize-${edge}`); control.dataset.resize = edge;
        control.setAttribute("role", "separator"); control.tabIndex = 0;
        control.setAttribute("aria-label", edge.length > 1 ? "Resize message bar" : edge === "s" ? "Resize message bar height" : "Resize message bar width");
        control.setAttribute("aria-orientation", edge === "s" ? "horizontal" : "vertical");
        control.addEventListener("pointerdown", event => {
          if (event.button !== 0 || !canResize()) return;
          event.preventDefault(); event.stopPropagation(); finishResize(); stopAnimation();
          const bounds = host.getBoundingClientRect();
          resizing = { control, edge, pointerId: event.pointerId, x: event.screenX, y: event.screenY, width: bounds.width, height: bounds.height, normal: normalResizeSize(), rightOffset: resizeRightOffset, native: Boolean(geometry.native_resize), maxWidth: (placement !== "notch" && edge.includes("e") ? geometry.max_width_e : geometry.max_width), started: false };
          host.dataset.resizeEdge = edge;
          setPointerFocus(pointerInside);
          control.setPointerCapture(event.pointerId);
          document.addEventListener("pointermove", moveResize);
          document.addEventListener("pointerup", finishResize);
          document.addEventListener("pointercancel", finishResize);
        });
        control.addEventListener("lostpointercapture", finishResize);
        control.addEventListener("keydown", event => {
          const horizontal = edge.includes("w") || edge.includes("e"), vertical = edge.includes("s");
          const dx = horizontal ? ({ ArrowLeft: -16, ArrowRight: 16 }[event.key] || 0) : 0;
          const dy = vertical ? ({ ArrowUp: -16, ArrowDown: 16 }[event.key] || 0) * (geometry.align_bottom ? -1 : 1) : 0;
          if (!canResize() || !dx && !dy) return;
          event.preventDefault(); event.stopPropagation(); stopAnimation();
          const bounds = host.getBoundingClientRect();
          const origin = { edge, width: bounds.width, normal: normalResizeSize(), rightOffset: resizeRightOffset };
          resizeTo(bounds.width + dx * (edge.includes("w") ? -1 : 1) * (placement === "notch" ? 2 : 1), bounds.height + dy, origin);
        });
        host.append(control);
      }
      control.hidden = !canResize() || Boolean(geometry.corner && edge.includes(geometry.align_left ? "w" : "e"));
    }
  }
  function draggableBar(control) {
    let origin = null, dragged = false;
    control.addEventListener("pointerdown", event => {
      if (event.button !== 0 || preview || snapshot.remote) return;
      origin = { x: event.screenX, y: event.screenY, pointerId: event.pointerId }; dragged = false;
      document.addEventListener("pointermove", move);
      document.addEventListener("pointerup", finish);
      document.addEventListener("pointercancel", finish);
    });
    const move = event => {
      if (!origin || event.pointerId !== origin.pointerId) return;
      const dx = event.screenX - origin.x, dy = event.screenY - origin.y;
      if (!dragged && Math.hypot(dx, dy) < 5) return;
      if (!dragged) { resizeRightOffset = 0; control.setPointerCapture(event.pointerId); pauseTimer(); stopAnimation(); native({ native: "drag", phase: "start", dx, dy }); }
      dragged = true;
    };
    const finish = () => {
      if (!origin) return;
      const pointerId = origin.pointerId;
      origin = null;
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", finish);
      document.removeEventListener("pointercancel", finish);
      if (dragged) native({ native: "drag", phase: "end" });
      if (control.hasPointerCapture(pointerId)) control.releasePointerCapture(pointerId);
      resumeTimer();
    };
    control.addEventListener("lostpointercapture", finish);
    control.addEventListener("click", event => {
      if (dragged) { event.preventDefault(); event.stopImmediatePropagation(); dragged = false; }
    }, true);
  }
  function watchMessagePane() {
    if (nativeWindowFocus === null || preview || snapshot.remote) return;
    const source = records.get(current)?.request.source;
    const pane = snapshot.settings?.hide_on_pane_focus && !hiddenByUser && /^%\d+$/.test(source?.pane_id)
      ? { pane_id: source.pane_id, pane_pid: source.pane_pid, tmux_socket: source.tmux_socket }
      : null;
    const signature = pane && JSON.stringify(pane);
    if (signature === watchedPane) return;
    watchedPane = signature;
    messagePaneFocused = false; showFocusedPane = false;
    native({ native: "watch_message_pane", revision: ++paneWatchRevision, pane });
  }
  function paneFocusHidesBar() {
    return messagePaneFocused && !showFocusedPane && !nativeWindowFocus && !settingsOpen && !todosOpen && !queue && !barActions;
  }
  function render(animate = true) {
    watchMessagePane();
    if (snapshot.remote && (queue || settingsOpen || todosOpen || !current)) window.nfnPaging?.finish();
    syncFocusAppearance();
    if (records.get(current)?.details_available === false) details = false;
    if (reducedMotion.matches || geometry.reduce_motion) stopArrivalAnimation();
    const before = host.getBoundingClientRect();
    // The native east-edge limit follows the animated width. It affects the
    // next manual drag, not this transition's destination.
    const { max_width_e, native_resize, ...layoutGeometry } = geometry;
    const signature = JSON.stringify(barActions ? ["actions", layoutGeometry, Boolean(activeSilence())]
      : [current, expanded, details, queue, settingsOpen, todosOpen, menu, replyStates.get(current), resizedSize, layoutGeometry, snapshot.visible, records.get(current)?.request]);
    const continuingAnimation = layoutAnimation && signature === renderedLayout;
    if (!continuingAnimation) stopAnimation();
    renderedLayout = signature;
    if (barActions) {
      host.className = `${placement} expanded bar-actions-open`;
      applyResizedSize();
      renderBarActions();
      if (!animate) size(); else if (!continuingAnimation) animateLayout(before);
      syncNativePointerHover();
      return;
    }
    host.querySelector(".bar-actions-view")?.remove();
    if (paneFocusHidesBar()) {
      stopArrivalAnimation(); pauseTimer();
      if (!host.classList.contains("empty")) stopContext();
      host.className = "empty"; syncNativePointerHover(); size(); return;
    }
    const count = pendingCount();
    if (!presented && !hiddenByUser && current && records.has(current) && (snapshot.visible || explicitOpen) && !preview) {
      presented = true; native({ native: "presentation", active: true });
    }
    if (!preview && !settingsOpen && !todosOpen && (hiddenByUser || (!explicitOpen && !presented && (!snapshot.visible || (!current && !queue && !count && !todoItems().length))))) { stopArrivalAnimation(); host.className = "empty"; host.replaceChildren(); renderedId = null; card = null; stopContext(); syncNativePointerHover(); size(); return; }
    host.className = `${placement} ${expanded ? "expanded" : !current ? "pill" : ""} ${details && !settingsOpen ? "details-open" : ""} ${settingsOpen ? "settings-open" : ""} ${queue && !settingsOpen ? "queue-open" : ""} ${menu ? "menu-open" : ""} ${todosOpen ? "todos-open" : ""}`;
    applyResizedSize(); renderResizeHandles();
    let top = host.querySelector(".top");
    if (!top) {
      top = el("div", "top"); host.prepend(top);
      top.addEventListener("contextmenu", event => { event.preventDefault(); openSettings(); });
      const toggle = button("", toggleBar, "bar-toggle");
      draggableBar(toggle); top.append(toggle);
      const latest = button("", openSettings, "utility brand icon-button"); latest.title = "Notification settings"; latest.setAttribute("aria-label", "Notification settings");
      latest.append(arrivalLogo()); top.append(latest);
      const controls = el("div", "top-actions");
      controls.append(iconButton("Previous notification", "M14 6l-6 6 6 6", () => navigate(-1), "nav-step previous"));
      controls.append(el("span", "count"));
      controls.append(iconButton("Next notification", "M10 6l6 6-6 6", () => navigate(1), "nav-step next"));
      top.append(controls);
      const list = iconButton("Notification list", "M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01", toggleQueue, "list-toggle");
      top.append(list);
    }
    let copyNotice = host.querySelector(".copy-notice");
    if (!copyNotice) {
      copyNotice = el("div", "copy-notice", "copied");
      copyNotice.setAttribute("role", "status"); copyNotice.setAttribute("aria-live", "polite"); copyNotice.setAttribute("aria-hidden", "true");
      host.append(copyNotice);
    }
    updateTodoRing(top);
    const items = navigationCards(), index = items.findIndex(record => record.id === current);
    const isOpen = Boolean(current || queue || expanded), toggle = top.querySelector(".bar-toggle");
    toggle.setAttribute("aria-label", isOpen ? "Collapse notifications" : "Expand notifications"); toggle.setAttribute("aria-expanded", String(isOpen));
    toggle.title = `${isOpen ? "Collapse" : "Open"} notifications. Drag to move.`;
    let countButton = top.querySelector(".count");
    if (isOpen !== (countButton.tagName === "BUTTON")) {
      const label = isOpen ? button("", () => mobileHost() ? showQueue() : queue && !settingsOpen ? toggleQueue() : settingsOpen ? openLatest() : toggleBar(), "utility count") : el("span", "count");
      if (isOpen) draggableBar(label);
      countButton.replaceWith(label); countButton = label;
    }
    const navigationCount = mobileHost() && current ? items.length + unseenPending : count;
    countButton.textContent = current && index >= 0 && !settingsOpen ? `${index + 1} / ${navigationCount}` : `${count} pending`;
    if (isOpen) countButton.title = queue || settingsOpen ? "Return to notification" : "Collapse notifications";
    for (const step of top.querySelectorAll(".nav-step")) step.hidden = !current || navigationCount < 2 || settingsOpen;
    top.querySelector(".list-toggle").setAttribute("aria-pressed", String(queue && !settingsOpen));
    if (!settingsOpen) host.querySelector(".notification-settings")?.remove();
    if (!todosOpen) host.querySelector(".todo-view")?.remove();
    if (todosOpen) {
      host.querySelector(".card")?.remove(); host.querySelector(".queue")?.remove(); host.querySelector(".notification-settings")?.remove();
      card = null; renderedId = null; const view = renderTodos(); if (!view.isConnected) host.append(view); view._restoreFocus?.(); view._restoreFocus = null;
    } else if (settingsOpen) {
      host.querySelector(".card")?.remove(); host.querySelector(".queue")?.remove(); card = null; renderedId = null;
      const view = renderSettings(); if (!view.isConnected) host.append(view);
      positionSettingTooltips(view);
    } else if (queue) {
      host.querySelector(".card")?.remove();
      const list = renderQueue(); if (!list.isConnected) host.append(list); card = null; renderedId = null;
      if (queueRestore && !(ignoredOpen ? ignoredBusy : queueQuery.trim() ? searchBusy : loadingQueue)) {
        queueCursor = queueRestore.cursor; list._content.scrollTop = queueRestore.scroll; queueRestore = null;
        if (!ignoredOpen) updateQueueCursor(list);
      }
    } else if (current && records.has(current)) {
      host.querySelector(".queue")?.remove();
      if (renderedId !== current) {
        host.querySelector(".card")?.remove(); card = createCard(records.get(current)); host.append(card); renderedId = current;
      }
      updateCard(); syncCardDetails(records.get(current));
    } else { host.querySelector(".card")?.remove(); host.querySelector(".queue")?.remove(); renderedId = null; card = null; }
    renderMenu(); fitOpenMenuHeight(); positionAcknowledgementMenu(); positionOpenMenu(); cleanupRemoteMedia(); observeCardSize(); fitReviewHeight(); if (resizing || !animate) size(); else if (!continuingAnimation) animateLayout(before, !queue && !menu && !settingsOpen);
    host.classList.toggle("shell-answers", Boolean(snapshot.shell_answers));
    host.classList.toggle("demo-surface", Boolean(snapshot.demo));
    host.classList.toggle("native-mobile", mobileHost() || Boolean(snapshot.shell_only)); host.classList.toggle("native-chrome", Boolean(mobileHost() && snapshot.native_chrome)); host.classList.toggle("shell-only", Boolean(snapshot.shell_only)); host.classList.toggle("shell-reply", shellReply); syncMobileChrome(); preloadMobileShells();
    followMobileShell();
    if (snapshot.remote) window.nfnPaging?.reconcile();
    syncNativePointerHover();
  }
  function receive(value) {
    if (value.type === "copy_result") {
      const control = pendingCopies.get(value.token); pendingCopies.delete(value.token);
      if (control) {
        control.disabled = false;
        const label = value.error ? "Copy failed. Retry" : "Reply copied to clipboard";
        control.setAttribute("aria-label", label); control.title = value.error || label;
        control.querySelector("path").setAttribute("d", value.error ? "M12 8v5m0 3h.01M12 3 2 21h20Z" : "m5 12 4 4L19 6");
        setTimeout(() => {
          if (!control.isConnected) return;
          control.setAttribute("aria-label", "Copy reply"); control.title = "Copy reply";
          control.querySelector("path").setAttribute("d", "M9 9h11v11H9zM5 15H4V4h11v1");
        }, 2000);
      } else if (!value.token && !value.error) {
        showCopied();
      }
      return;
    }
    if (value.type === "mobile_visibility" && mobileHost()) {
      snapshot.visible = Boolean(value.active);
      window.nfnMobile?.setActive(snapshot.visible);
      if (snapshot.visible) { startContext(); refreshContext(); }
      else { stopContext(); if (shellReply) setShellReply(false); card?._shellInput?.blur(); }
      return;
    }
    if (value.type === "mobile_action" && mobileHost()) {
      if (value.action === "list") showQueue();
      else if (value.action === "previous") navigate(-1);
      else if (value.action === "next") navigate(1);
      else if (value.action === "tasks") toggleTodos();
      else if (value.action === "settings") openSettings();
      else if (value.action === "reply_close") setShellReply(false);
      else if (value.action === "reply_focus" && !hasLogSelection(card?._logs)) card?._shellInput?.focus({ preventScroll: true });
      else if (value.action === "shell_input" && shellReply && typeof value.text === "string") {
        sendShellInput(value.text); card?._shellInput?.focus({ preventScroll: true });
      }
      else if (value.action === "reply") {
        if (!archivedRecord(records.get(current)) && !singleSocialTarget(records.get(current)) && records.get(current)?.request.source?.pane_id && !records.get(current)?.request.deliver_at) setShellReply(true);
        else card?.querySelector(".reply-toggle")?.click();
      }
      else if (value.action === "open") card?.querySelector(".open-session")?.click();
      else if (value.action === "got_it") card?.querySelector(".acknowledge,[data-action-id=acknowledge]")?.click();
      else if (records.has(value.id)) {
        const record = records.get(value.id), job = record.request.source?.job_id;
        if (value.action === "dismiss") performAction(record.id, { op: "dismiss", id: record.id });
        else if (value.action === "ignore_agent") setAgentIgnored(record, true);
        else if (value.action === "unignore_agent") setAgentIgnored(record, false);
        else if (value.action === "toggle_job_success" && job) setJobSuccessIgnored(job, !ignoredJobs.includes(job), record);
      }
      return;
    }
    if (value.type === "resize_pointer") {
      if (!resizing?.native) return;
      moveResize({ pointerId: resizing.pointerId, screenX: resizing.x + value.dx, screenY: resizing.y + value.dy, nativeResize: true, preventDefault() {} });
      if (value.end) finishResize();
      return;
    }
    if (value.type === "pointer_focus") {
      nativePointer = value.active && Number.isFinite(value.x) && Number.isFinite(value.y) ? { x: value.x, y: value.y } : null;
      if (nativePointer) host.dataset.nativePointer = "true";
      setPointerFocus(Boolean(value.active)); syncNativePointerHover(); return;
    }
    if (value.type === "window_focus") {
      const wasHidden = paneFocusHidesBar();
      const lostFocus = nativeWindowFocus && !value.active;
      nativeWindowFocus = Boolean(value.active);
      watchMessagePane();
      if (barActions && lostFocus) closeBarActions(false);
      if (wasHidden !== paneFocusHidesBar()) { render(); startContext(); resumeTimer(); }
      refreshHints(); return;
    }
    if (value.type === "pane_focus") {
      if (value.revision !== paneWatchRevision || !watchedPane) return;
      messagePaneFocused = Boolean(value.active);
      if (!messagePaneFocused) showFocusedPane = false;
      render(); startContext(); resumeTimer(); return;
    }
    if (value.type === "hide") { hideBar(); return; }
    if (value.type === "bar_actions") { showBarActions(value.release_focus); return; }
    if (value.type === "silence" && !snapshot.remote) {
      toggleSilence(value.preset, host.querySelector(".notification-settings")); return;
    }
    if (value.type === "keyboard_focus") {
      if (!value.active) { hintInput = ""; return; }
      hiddenByUser = false; explicitOpen = true; native({ native: "presentation", active: true });
      if (host.classList.contains("pill") || host.classList.contains("empty") || !current && !queue && !settingsOpen && !todosOpen) {
        if (current) openRecord(current); else restoreBarView();
      }
      host.tabIndex = -1; host.focus({ preventScroll: true }); render(); return;
    }
    if (value.type === "keyboard_collapse") { if (barActions) closeBarActions(); else collapse(true); return; }
    if (value.type === "toggle_hints") {
      if (preview || snapshot.remote) return;
      call({ op: "save_settings", patch: { keyboard_hints: !snapshot.settings?.keyboard_hints } })
        .then(result => { snapshot.settings = result.settings; render(); }).catch(error => showError(error));
      return;
    }
    if (value.type === "shortcut_status") {
      const previous = shortcutError;
      shortcutError = value.error || "";
      if (settingsOpen && !shortcutError && previous) {
        const notice = host.querySelector(".settings-notice");
        if (notice?.textContent === previous) notice.textContent = "";
      }
      if (settingsOpen) render();
      return;
    }
    if (value.type === "todos") { todoData = value.todos; render(); return; }
    if (value.type === "response") {
      const promise = promises.get(String(value.token)); if (!promise) return;
      clearTimeout(promise.timer); promises.delete(String(value.token));
      if (value.error) promise.reject(new Error(value.error)); else promise.resolve(value.value); return;
    }
    if (barActions && ["open_record", "show", "latest", "settings"].includes(value.type)) closeBarActions();
    if (value.type === "open_record" && typeof value.id === "string") {
      showFocusedPane = messagePaneFocused;
      const version = ++reviewVersion;
      hiddenByUser = false; explicitOpen = true;
      const open = record => {
        if (reviewVersion !== version) return;
        const before = pendingRecords(true).length;
        records.set(record.id, record);
        if (pendingRecords(true).length > before) unseenPending = Math.max(0, unseenPending - 1);
        openRecord(record.id);
        if (value.popup && !defaultDetails(record) && record.request.template === "update" && !resizedSize && !record.request.media?.length) { expanded = false; render(); resumeTimer(); }
      };
      if (records.has(value.id)) open(records.get(value.id));
      else call({ op: "get", id: value.id }).then(open).catch(error => {
        if (reviewVersion !== version) return;
        showQueue(); queueError = String(error.message || error); render();
      });
      return;
    }
    if (value.type === "show" || value.type === "latest") {
      showFocusedPane = messagePaneFocused;
      resetHandledActions();
      hiddenByUser = false;
      explicitOpen = true; native({ native: "presentation", active: true });
      if (value.type === "latest") {
        if (pendingCount()) restoreBarView(); else openLatest();
      } else showQueue();
      return;
    }
    if (value.type === "settings") { openSettings(); return; }
    if (value.type !== "snapshot") return;
    if (value.ignored_agents) ignoredAgents = value.ignored_agents;
    if (value.ignored_jobs) { ignoredJobs = value.ignored_jobs; ignoredJobsLoaded = true; }
    if (value.remote && !ignoredJobsLoaded) {
      ignoredJobsLoaded = true;
      call({ op: "ignored_agents" }).then(result => { ignoredJobs = result.jobs || []; ignoredAgents = result.agents || []; render(); }).catch(() => { ignoredJobsLoaded = false; });
    }
    if (value.remote && window.nfnPaging?.deferSnapshot(value)) return;
    if (value.remote) for (const [id, log] of Object.entries(value.shell_cache || {})) {
      if (typeof log === "string" && !mobileShellCache.has(id)) mobileShellCache.set(id, log);
    }
    const previousCurrent = records.get(current);
    if (mobileHost()) {
      if (receivedMobileSnapshot && snapshot.visible && value.visible && (value.records || []).some(record =>
        !records.has(record.id) && pending(record) && !record.dismissed_at && !record.ignored)) mobileArrival++;
      receivedMobileSnapshot = true;
    }
    // Ending a silence brings back the bar it hid.
    if (snapshot.settings?.silence && !value.settings?.silence) hiddenByUser = false;
    snapshot = value; preview = Boolean(value.preview);
    if (value.todos) todoData = value.todos;
    const incoming = new Set();
    for (const record of value.records || []) { records.set(record.id, record); incoming.add(record.id); }
    const activeRecord = records.get(current), activeKey = activeRecord && threadKey(activeRecord);
    if (!mobileHost() && !expanded && !queue && !settingsOpen && !todosOpen && !menu && !shellReply && activeRecord && pending(activeRecord) && !activeRecord.dismissed_at && !activeRecord.ignored && activeKey && !actionsInProgress.has(current)) {
      const latest = pendingCards().find(item => threadKey(item) === activeKey);
      if (latest && latest.id !== current) {
        pauseTimer(); stopContext(); current = latest.id; queueReturnId = current; renderedId = null; menu = null;
        remaining = (value.settings?.preview_seconds || 8) * 1000;
      }
    }
    for (const [id, action] of actionsInProgress) {
      const record = records.get(id);
      if (!action.pending && (!incoming.has(id) || !pending(record) || record.dismissed_at)) actionsInProgress.delete(id);
    }
    for (const id of retryIds) {
      const record = records.get(id);
      const noLongerPending = !incoming.has(id) && (value.pending_count || 0) <= incoming.size;
      if (noLongerPending || (record && (!pending(record) || record.dismissed_at))) { retryIds.delete(id); actionErrors.delete(id); }
    }
    for (const id of records.keys()) if (id !== current && !incoming.has(id) && !selectedNotifications.has(id) && !actionsInProgress.has(id) && !retryIds.has(id)) records.delete(id);
    updateUnseenPending();
    pendingOffset = 50;
    if (!shellReply) advanceClosedSession(previousCurrent);
    if (current && !incoming.has(current) && !preview) {
      const id = current;
      call({ op: "get", id }).then(record => {
        const previous = records.get(id);
        records.set(id, record); updateUnseenPending(); advanceClosedSession(previous); render();
      }).catch(error => showError(error, id));
    }
    if (value.arrival && records.has(value.arrival)) hiddenByUser = false;
    if (!mobileHost() && value.arrival && records.has(value.arrival) && !actionsInProgress.has(value.arrival) && !current && !queue && !settingsOpen && !todosOpen && !bulkBusy) {
      clearTimeout(completionTimer); pauseTimer(); stopContext();
      const arrival = records.get(value.arrival), key = threadKey(arrival);
      current = (key && pendingCards().find(record => threadKey(record) === key)?.id) || value.arrival;
      queueReturnId = current; queue = false; history = false; details = defaultDetails(records.get(current)) || Boolean(resizedSize?.showDetails) || Boolean(mobileHost() && innerHeight > 480 && records.get(current)?.request.source?.pane_id); menu = null;
      if (defaultDetails(records.get(current))) expanded = true;
      remaining = (value.settings?.preview_seconds || 8) * 1000; renderedId = null;
    }
    render(); resumeTimer();
    if (value.arrival && records.has(value.arrival) && value.arrival !== lastArrivalId) {
      lastArrivalId = value.arrival; animateArrival();
    }
    if (value.visible) startContext();
  }
  let hintInput = "", hintTargets = [], hintLabels = [], shortcutError = "";
  const hintOverlay = el("div", "keyboard-hints");
  hintOverlay.setAttribute("aria-hidden", "true"); document.body.append(hintOverlay);
  function hasWindowFocus() { return nativeWindowFocus ?? document.hasFocus(); }
  let pointerInside = false;
  let nativePointer = null, nativeCursor = "default", nativeHovered = new Set(), nativeSettingHover = null;
  // WebKit suppresses CSS hover in non-key macOS windows. Share the native
  // pointer path used by the title bar while preserving passive keyboard focus.
  function syncNativePointerHover() {
    const target = nativePointer && hovering && !snapshot.remote && !preview ? document.elementFromPoint(nativePointer.x, nativePointer.y) : null;
    const next = new Set();
    if (target && host.contains(target)) for (let node = target; node; node = node.parentElement) {
      next.add(node); if (node === host) break;
    }
    if (!geometry.align_bottom && target?.closest(".resize-sw") && host.contains(target) && card?._detailsButton) next.add(card._detailsButton);
    for (const node of nativeHovered) if (!next.has(node)) node.removeAttribute("data-native-hover");
    for (const node of next) if (!nativeHovered.has(node)) node.setAttribute("data-native-hover", "");
    nativeHovered = next;
    const setting = target?.closest(".setting-with-help") ?? null;
    if (nativeSettingHover !== setting) nativeSettingHover?.removeAttribute("data-setting-pointer");
    nativeSettingHover = setting;
    if (setting) positionPointerTooltip(setting, nativePointer.x, nativePointer.y);
    let cursor = next.size ? getComputedStyle(target).cursor : "default";
    if (cursor === "auto" && target.closest('a[href]')) cursor = "pointer";
    if (cursor === "auto" && (target.closest('textarea,[contenteditable="true"]') || target instanceof HTMLInputElement && ["text", "search", "url", "email", "password", "number", "tel"].includes(target.type))) cursor = "text";
    if (cursor !== nativeCursor) { nativeCursor = cursor; native({ native: "cursor", value: cursor }); }
  }
  function setPointerFocus(active) {
    pointerInside = active;
    active = active || Boolean(resizing);
    const entered = active && !hovering;
    hovering = active;
    host.dataset.pointerActive = String(Boolean(active && !snapshot.remote && !preview));
    if (active) pauseTimer(); else resumeTimer();
    if (entered && snapshot.settings?.hover_expand && current && !expanded && !barActions) openRecord(current);
  }
  function syncFocusAppearance(active = hasWindowFocus()) {
    const desktop = String(!snapshot.remote && !preview), keyboardActive = String(desktop === "true" && active);
    if (host.dataset.desktop !== desktop) host.dataset.desktop = desktop;
    if (host.dataset.keyboardActive !== keyboardActive) host.dataset.keyboardActive = keyboardActive;
  }
  function fixedHint(node) {
    if (node.matches('.card [data-action-id="acknowledge"]')) return "Enter";
    if (node.matches('.open-session,.open-menu [aria-keyshortcuts="O"]')) return "O";
    if (node.matches(".details-toggle")) return "D";
    if (node.matches(".reply-toggle")) return "R";
    if (node.matches(".send")) return "Cmd+Enter";
    if (node.closest(".top")) {
      if (node.matches(".brand")) return "A";
      if (node.matches(".count,.bar-toggle")) return "S";
      if (node.matches(".previous")) return "H";
      if (node.matches(".next")) return "L";
      if (node.matches(".list-toggle")) return "G";
      if (node.matches(".todo-toggle")) return "Q";
    }
    if (node.dataset.history === "false") return "P";
    if (node.dataset.history === "true") return "T";
    if (node.dataset.ignored) return "I";
    if (node.dataset.settingsTab) return { appearance: "E", delivery: "T", shortcuts: "Y" }[node.dataset.settingsTab];
    if (node.matches(".queue-search input")) return "/";
    if (node.matches(".queue-check-mode")) return "V";
    if (node.matches(".dismiss-item")) return "D";
    if (node.matches('.queue-row input[type="checkbox"]')) return "Space";
    if (node.getAttribute("aria-label") === "Select all notifications") return "C";
    if (node.matches(".dismiss-selected")) return "X";
    return null;
  }
  function availableShortcutTarget(node) {
    if (node.disabled || node.closest('[hidden],[inert]') || node.getAttribute("aria-disabled") === "true") return false;
    const r = node.getBoundingClientRect(), style = getComputedStyle(node);
    if (!r.width || !r.height || style.visibility === "hidden" || style.display === "none") return false;
    const x = Math.max(0, r.left) + Math.min(r.width, innerWidth - Math.max(0, r.left)) / 2;
    const y = Math.max(0, r.top) + Math.min(r.height, innerHeight - Math.max(0, r.top)) / 2;
    const hit = document.elementFromPoint(x, y);
    return hit === node || node.contains(hit);
  }
  function refreshHints() {
    syncFocusAppearance();
    if (!snapshot.settings?.keyboard_hints || snapshot.remote || preview || barActions || !hasWindowFocus() || host.classList.contains("empty")) {
      hintOverlay.replaceChildren(); hintTargets = []; hintLabels = []; hintInput = ""; return;
    }
    const targets = [...host.querySelectorAll('button,input:not([type="hidden"]),textarea,select,summary,a[href],[role="button"]')].filter(node => {
      if (node.matches(".bar-toggle") && host.querySelector(".top button.count")) return false;
      const row = node.closest("[data-queue-record]");
      if (row && (row.dataset.selected !== "true" || node.matches(".queue-item"))) return false;
      return availableShortcutTarget(node);
    }).sort((a,b) => {
      const x = a.getBoundingClientRect(), y = b.getBoundingClientRect();
      return Math.abs(x.top-y.top) > 8 ? x.top-y.top : x.left-y.left;
    });
    if (targets.length !== hintTargets.length || targets.some((node,i) => node !== hintTargets[i])) {
      hintTargets = targets; hintInput = ""; hintOverlay.replaceChildren();
      const fixed = targets.map(fixedHint), dynamicCount = fixed.filter(label => !label).length;
      const alphabet = [..."BFMNUWZ"].filter(label => !fixed.includes(label)).join("");
      const length = Math.max(1, Math.ceil(Math.log(Math.max(1, dynamicCount))/Math.log(alphabet.length)));
      let ordinal = 0;
      hintLabels = targets.map((node, index) => {
        let label = fixed[index], value = ordinal;
        if (!label) {
          label = ""; ++ordinal;
          for (let i=0;i<length;i++) { label = alphabet[value % alphabet.length]+label; value = Math.floor(value/alphabet.length); }
        }
        const badge = el("span", "keyboard-hint", label); badge.dataset.target = node.getAttribute("aria-label") || node.textContent;
        hintOverlay.append(badge); return label;
      });
    }
    [...hintOverlay.children].forEach((badge,i) => {
      const r = hintTargets[i].getBoundingClientRect();
      badge.style.left = `${Math.min(innerWidth - 2, r.right - 2)}px`; badge.style.top = `${Math.max(5, r.top + 1)}px`;
      badge.hidden = !hintLabels[i].startsWith(hintInput);
    });
  }
  function handleHintKey(event) {
    if (!snapshot.settings?.keyboard_hints || snapshot.remote || preview || !hasWindowFocus()) return false;
    if (event.isComposing || event.target.closest?.('input:not([type="checkbox"]):not([type="radio"]),textarea,select,[contenteditable="true"]') || event.ctrlKey || event.metaKey || event.altKey) return false;
    if (event.key === "Escape" && hintInput) { hintInput = ""; event.preventDefault(); refreshHints(); return true; }
    if (event.key === "Backspace" && hintInput) { hintInput = hintInput.slice(0,-1); event.preventDefault(); refreshHints(); return true; }
    if (!/^[a-z]$/i.test(event.key)) return false;
    event.preventDefault(); if (event.repeat) return true;
    refreshHints(); const next = hintInput + event.key.toUpperCase();
    const index = hintLabels.findIndex(label => /^[A-Z]+$/.test(label) && label === next);
    if (index >= 0 && hintTargets[index]?.isConnected) {
      const target = hintTargets[index]; hintInput = "";
      if (target.matches('input:not([type="checkbox"]):not([type="radio"]),textarea,select')) { native({ native: "text_focus", active: true }); target.focus(); }
      else target.click();
    } else hintInput = hintLabels.some(label => /^[A-Z]+$/.test(label) && label.startsWith(next)) ? next : "";
    refreshHints(); return true;
  }
  function handleCardShortcut(event) {
    if (event.defaultPrevented || event.isComposing || snapshot.remote || preview || !hasWindowFocus()
      || !card || queue || settingsOpen || todosOpen || event.altKey) return false;
    const editing = event.target.closest?.('input,textarea,select,[contenteditable="true"]');
    const send = event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.shiftKey;
    if (!send && (editing || event.metaKey || event.ctrlKey)) return false;
    if (menu) {
      if (menu !== "open" || event.key.toLowerCase() !== "o") return false;
      const agent = host.querySelector('.open-menu [aria-keyshortcuts="O"]');
      if (!agent) return false;
      event.preventDefault(); hintInput = "";
      if (!event.repeat) agent.click();
      return true;
    }
    let selector;
    if (send) selector = ".send";
    else if (event.key === "Enter" && !event.shiftKey) {
      if (event.target.closest?.('button,a[href],summary,[role="button"]') && !event.target.matches('[data-action-id="acknowledge"]')) return false;
      selector = '[data-action-id="acknowledge"]';
    } else selector = { o: ".open-session", d: ".details-toggle", r: ".reply textarea,.reply-toggle" }[event.key.toLowerCase()];
    if (!selector) return false;
    const targets = [...card.querySelectorAll(selector)], target = targets.find(node => node.matches("textarea") && availableShortcutTarget(node)) || targets.find(availableShortcutTarget);
    if (!target) return false;
    event.preventDefault(); hintInput = "";
    if (!event.repeat) {
      if (target.matches("textarea")) { native({ native: "text_focus", active: true }); target.focus({ preventScroll: true }); }
      else target.click();
    }
    return true;
  }
  function handleNavigationKey(event) {
    if (event.defaultPrevented || event.isComposing || !hasWindowFocus() || event.metaKey || event.altKey || event.ctrlKey || settingsOpen || todosOpen || menu) return false;
    const list = queue && !ignoredOpen && host.querySelector(".queue");
    const editing = event.target.closest?.('input:not([type="checkbox"]):not([type="radio"]),textarea,select,[contenteditable="true"]');
    const searchInput = list && event.target === list._search;
    if (editing && !searchInput) return false;
    if (searchInput && event.key === "Escape") {
      event.preventDefault(); queueCount = ""; list._search.blur(); updateQueueCursor(list, true); return true;
    }
    if (editing && !["ArrowDown", "ArrowUp", "Enter"].includes(event.key)) return false;
    if (list) {
      const rows = [...list.querySelectorAll("[data-queue-record]")];
      const index = Math.max(0, rows.findIndex(row => row.dataset.queueRecord === queueCursor));
      if (!editing && event.key.toLowerCase() === "v" && !history) {
        event.preventDefault(); hintInput = ""; toggleCheckMode(); updateQueueCursor(list, true); return true;
      }
      if (!editing && event.key === " " && checkMode && !history) {
        event.preventDefault(); rows[index]?.querySelector('input[type="checkbox"]')?.click(); return true;
      }
      if (!editing && event.key.toLowerCase() === "d" && !history) {
        event.preventDefault(); rows[index]?.querySelector(".dismiss-item")?.click(); return true;
      }
      if (!editing && event.key === "Escape" && checkMode) {
        event.preventDefault(); toggleCheckMode(); return true;
      }
      if (!editing && /^\d$/.test(event.key)) {
        event.preventDefault(); queueCount = (queueCount + event.key).slice(0, 6); hintInput = ""; updateQueueCursor(list); return true;
      }
      if (!editing && event.key === "/") {
        event.preventDefault(); queueCount = ""; hintInput = "";
        native({ native: "text_focus", active: true }); list._search.focus(); list._search.select(); updateQueueCursor(list); return true;
      }
      if (event.key === "Escape" && (queueCount || queueQuery)) {
        event.preventDefault();
        if (queueCount) { queueCount = ""; updateQueueCursor(list); } else { queueQuery = ""; scheduleSearch(); }
        return true;
      }
      if (["j", "k", "J", "K", "ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        event.preventDefault(); hintInput = "";
        const step = ["j", "J", "ArrowDown"].includes(event.key) ? 1 : -1;
        const next = event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1 : index + step * Number(queueCount || 1);
        queueCursor = rows[Math.max(0, Math.min(rows.length - 1, next))]?.dataset.queueRecord || null;
        queueCount = ""; updateQueueCursor(list, true); return true;
      }
      if (event.key === "Enter" && (searchInput || event.target.closest?.(".queue-item") || event.target === host || event.target === document.body || event.target === document)) {
        event.preventDefault(); queueCount = ""; rows[index]?.querySelector(".queue-item").click(); return true;
      }
      queueCount = ""; updateQueueCursor(list);
    }
    if (!editing && current && !queue && ["h", "l", "H", "L"].includes(event.key)) {
      event.preventDefault(); hintInput = ""; navigate(event.key.toLowerCase() === "h" ? -1 : 1); return true;
    }
    return false;
  }
  window.addEventListener("blur", () => { syncFocusAppearance(nativeWindowFocus ?? false); hintInput = ""; hintOverlay.replaceChildren(); hintTargets = []; hintLabels = []; });
  window.addEventListener("focus", refreshHints);
  setInterval(refreshHints, 80);
  host.addEventListener("mouseenter", () => setPointerFocus(true));
  host.addEventListener("mouseleave", () => setPointerFocus(false));
  document.addEventListener("scroll", syncNativePointerHover, { capture: true, passive: true });
  document.addEventListener("pointerdown", event => { if (event.target.closest("input,textarea,select")) native({ native: "text_focus", active: true }); });
  document.addEventListener("focusin", event => { if (event.target.matches("input,textarea,select")) { focused = true; pauseTimer(); } });
  document.addEventListener("focusout", () => requestAnimationFrame(() => {
    focused = Boolean(document.activeElement?.matches("input,textarea,select"));
    if (!focused) { native({ native: "text_focus", active: false }); resumeTimer(); }
  }));
  document.addEventListener("keydown", event => {
    if (barActions) {
      if (event.key === "Escape") { event.preventDefault(); closeBarActions(); return; }
      if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
      const key = event.key.toUpperCase();
      const shortcuts = host.querySelectorAll(".bar-actions-view button[aria-keyshortcuts]:not([hidden])");
      const control = Array.from(shortcuts).find(button => button.getAttribute("aria-keyshortcuts") === key);
      if (control) {
        event.preventDefault();
        if (!event.repeat) control.click();
      }
      return;
    }
    if (handleCardShortcut(event)) return;
    if (handleNavigationKey(event)) return;
    if (handleHintKey(event)) return;
    if (event.key === "Escape") { event.preventDefault(); if (settingsOpen) closeSettings(); else if (menu) toggleMenu(menu); else collapse(); }
    if ((event.metaKey || event.ctrlKey) && event.shiftKey && ["[", "]", "{", "}"].includes(event.key)) {
      event.preventDefault(); navigate(event.key === "[" || event.key === "{" ? -1 : 1);
    }
  });
  window.addEventListener("message", event => { if (event.source === window.parent) receive(event.data || {}); });
  document.addEventListener("visibilitychange", () => { if (document.hidden) stopContext(); else startContext(); });
  window.nfn = { receive, collapse, pagePreview(step) {
    if (!snapshot.remote || !current || queue || menu || settingsOpen || todosOpen) return null;
    const items = navigationCards(), index = items.findIndex(record => record.id === current);
    if (items.length < 2 || index < 0) return null;
    if (!priorityCompletion(items) && unseenPending > 0 && (index + step >= items.length || index + step < 0)) return null;
    const record = navigationTarget(items, step);
    const node = createCard(record, true);
    const showDetails = record.details_available !== false && Boolean(details || snapshot.remote && record.request.source?.pane_id);
    syncCardDetails(record, node, showDetails);
    updateAutoYes(node);
    node.dataset.pageId = record.id;
    return { node, details: showDetails };
  }, outsideClick() {
    if (barActions) { closeBarActions(false); return; }
    const request = records.get(current)?.request;
    if (!expanded && request?.template === "update" && request.data?.event !== "agent_alert") collapse();
  }, setPlacement(value) {
    const next = typeof value === "string" ? { placement: value } : value;
    if (JSON.stringify(next) === JSON.stringify(geometry)) return;
    geometry = next; placement = next.placement;
    host.style.setProperty("--notch-overlap", `${placement === "notch" ? next.overlap || 38 : 0}px`);
    document.body.style.justifyContent = placement === "notch" ? "center" : next.align_left ? "flex-start" : "flex-end";
    document.body.classList.toggle("bar-bottom", Boolean(next.align_bottom));
    for (const [key, property] of [["overlap", "--notch-overlap"], ["notch_width", "--notch-width"], ["max_width", "--surface-max-width"], ["max_height", "--surface-max-height"], ["list_max_height", "--surface-list-max-height"], ["shadow_inset", "--surface-shadow-inset"], ["shadow_bottom", "--surface-shadow-bottom"]]) {
      if (Number.isFinite(next[key])) (key.startsWith("shadow_") ? document.body : host).style.setProperty(property, `${next[key]}px`);
    }
    render();
  } };
  host.className = "empty";
  native({ preview_ready: true });
})();
