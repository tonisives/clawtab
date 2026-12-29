const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const ts = require('../desktop/node_modules/typescript');
let load = (timers = {}) => {
  let sockets = [];
  class Socket {
    static OPEN = 1;
    static CONNECTING = 0;
    readyState = 1;
    sent = [];
    constructor(url) { this.url = url; sockets.push(this); }
    close() { this.readyState = 3; this.onclose?.(); }
    send(text) { this.sent.push(JSON.parse(text)); }
    receive(value) { this.onmessage?.({ data: JSON.stringify(value) }); }
  }
  let exports = {};
  let source = ts.transpileModule(fs.readFileSync(require.resolve('../shared/src/machines/client.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
  vm.runInNewContext(source, { exports, require: () => ({ useSyncExternalStore: () => {} }), WebSocket: Socket, setTimeout, clearTimeout, setInterval, clearInterval, queueMicrotask, Error, ...timers });
  return { client: exports, sockets };
};
let a = 'aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa', b = 'bbbbbbbb-bbbb-4bbb-bbbb-bbbbbbbbbbbb';
test('account models load without an online desktop and clear after logout', async () => {
  let { client, sockets } = load();
  let preferences = { agent_models: { enabled_models: { codex: ['custom'] }, default_provider: 'codex' }, machine_appearance: { [a]: { icon: 'server', color: '#34b3a0' } } };
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture', async () => preferences);
  await new Promise(setImmediate);
  sockets[0].onopen();
  await new Promise(setImmediate);
  assert.equal(client.machineState().agentModels.enabled_models.codex[0], 'custom');
  assert.equal(client.machineState().machineAppearance[a].icon, 'server');
  stop();
  assert.equal(client.machineState().agentModels, null);
  assert.equal(Object.keys(client.machineState().machineAppearance).length, 0);
});
test('an earlier preference fetch cannot undo a save or repopulate a signed out account', async () => {
  let { client, sockets } = load();
  let resolveFetch;
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture', () => new Promise((resolve) => { resolveFetch = resolve; }));
  await new Promise(setImmediate); sockets[0].onopen();
  let newer = { agent_models: { enabled_models: { codex: ['new'] } } };
  await client.saveAccountPreferences(async () => newer, {});
  resolveFetch({ agent_models: { enabled_models: { codex: ['old'] } } });
  await new Promise(setImmediate);
  assert.equal(client.machineState().agentModels.enabled_models.codex[0], 'new');
  let resolveSave;
  let saving = client.saveAccountPreferences(() => new Promise((resolve) => { resolveSave = resolve; }), {});
  stop(); resolveSave(newer); await saving;
  assert.equal(client.machineState().agentModels, null);
});
test('resource identities and nested statuses stay separate across identical host pane IDs', () => {
  let { client } = load();
  let message = { type: 'status_update', name: 'job', status: { pane_id: '%1', run_id: 'run' } };
  let first = client.scopedMessage(a, message), second = client.scopedMessage(b, message);
  assert.notEqual(first.status.pane_id, second.status.pane_id);
  assert.equal(first.status.run_id, a + '::run');
  assert.equal(client.resourceLabel(first.name), 'job');
  assert.equal(message.status.pane_id, '%1');
});
test('already-versioned websocket URLs remain versioned once; launch target is explicit', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate);
  let ws = sockets[0];
  assert.equal(ws.url, 'ws://localhost/v2/ws?token=fixture&managed_sessions=1&process_updates=1&message_updates=1');
  ws.onopen(); ws.receive({ type: 'machines', connection_id: 'connection', machines: [{ id: a, online: false, owned: true }, { id: b, online: false, owned: true }] });
  assert.equal(client.machineState().selected, null);
  let replies = [];
  client.onMachineEvent((machine, message) => replies.push(message));
  client.sendResource({ type: 'run_agent', id: 'untargeted', prompt: 'fixture' });
  await new Promise(setImmediate);
  assert.equal(ws.sent.length, 0);
  assert.equal(client.machineState().error, null);
  assert.equal(replies[0].id, 'untargeted');
  assert.equal(replies[0].success, false);
  assert.match(replies[0].error, /Select a machine/);
  stop();
});
test('logout rejects pending mutations and clears cached machine contents', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate); let ws = sockets[0]; ws.onopen();
  ws.receive({ type: 'machines', connection_id: 'connection', machines: [{ id: a, online: true, owned: true }] });
  let promise = client.machineRequest(a, { type: 'run_agent', prompt: 'fixture' });
  let rejected = assert.rejects(promise, /Disconnected/);
  stop(); await rejected;
  assert.equal(client.machineState().machines.length, 0);
  assert.equal(Object.keys(client.machineState().snapshots).length, 0);
});

test('a host reconnect between roster polls refreshes machine snapshots', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  await new Promise(setImmediate); let ws = sockets[0]; ws.onopen();
  let roster = (generation) => ({ type: 'machines', connection_id: 'viewer', machines: [{ id: a, online: true, owned: true, connection_id: generation }] });
  ws.receive(roster('first')); ws.sent.length = 0;
  ws.receive(roster('second'));
  assert.ok(ws.sent.some((message) => message.message?.type === 'detect_processes'));
});

test('failed credentials back off instead of repeatedly refreshing an expired login', async (t) => {
  let queued = [];
  let { client, sockets } = load({
    setTimeout: (callback, delay) => { queued.push({ callback, delay }); return queued.length; },
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
  });
  let stop = client.connectMachines(async () => { throw new Error('Sign in again'); });
  t.after(stop);
  let delays = [];
  for (let attempt = 0; attempt < 7; attempt++) {
    await new Promise(setImmediate);
    let timer = queued.shift();
    delays.push(timer.delay);
    if (attempt < 6) await timer.callback();
  }
  assert.deepEqual(delays, [1000, 2000, 4000, 8000, 16000, 30000, 30000]);
  assert.equal(sockets.length, 0);
});

test('Tauri string errors remain visible and manual retry reconnects immediately', async (t) => {
  let cleared = [];
  let { client, sockets } = load({
    setTimeout: () => 17,
    clearTimeout: (timer) => cleared.push(timer),
    setInterval: () => 1,
    clearInterval: () => {},
  });
  let signedIn = false;
  let stop = client.connectMachines(async () => {
    if (!signedIn) throw 'Account session expired';
    return 'ws://localhost/v2/ws?token=fixture';
  });
  t.after(stop);
  await new Promise(setImmediate);
  assert.equal(client.machineState().error, 'Account session expired');
  signedIn = true;
  client.retryMachines();
  await new Promise(setImmediate);
  assert.ok(cleared.includes(17));
  assert.equal(sockets.length, 1);
  sockets[0].onopen();
  assert.equal(client.machineState().connected, true);
  assert.equal(client.machineState().error, null);
  client.retryMachines();
  await new Promise(setImmediate);
  assert.equal(sockets.length, 1);
});

test('a stopped account lookup cannot overwrite a newer connection error', async (t) => {
  let { client } = load();
  let rejectLookup;
  client.connectMachines(() => new Promise((_, reject) => { rejectLookup = reject; }));
  let stop = client.connectMachines(async () => { throw 'Current account error'; });
  t.after(stop);
  await new Promise(setImmediate);
  rejectLookup('Stale account error');
  await new Promise(setImmediate);
  assert.equal(client.machineState().error, 'Current account error');
});

test('untargeted subscriptions do not notify global machine subscribers', () => {
  let { client } = load();
  let calls = 0;
  let unsubscribe = client.subscribeMachines(() => {
    calls++;
    if (calls > 3) throw new Error('Recursive machine update');
    client.sendResource({ type: 'subscribe_pty', pane_id: '%1' });
  });
  client.sendResource({ type: 'subscribe_pty', pane_id: '%1' });
  unsubscribe();
  assert.equal(calls, 0);
});

let fakeClock = () => {
  let time = 0;
  let timers = new Set();
  let intervals = new Set();
  return {
    timers,
    intervals,
    advance: (ms) => { time += ms; },
    tools: {
      Date: { now: () => time },
      setTimeout: (callback, delay) => { let timer = { callback, delay }; timers.add(timer); return timer; },
      clearTimeout: (timer) => timers.delete(timer),
      setInterval: (callback) => { intervals.add(callback); return callback; },
      clearInterval: (callback) => intervals.delete(callback),
    },
  };
};

test('resume replaces a silent socket without waiting for its close event', async (t) => {
  let clock = fakeClock();
  let { client, sockets } = load(clock.tools);
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate);
  let first = sockets[0]; first.onopen();
  first.receive({ type: 'machines', connection_id: 'first', machines: [] });
  let lateOpen = first.onopen;
  first.close = () => {};
  client.reconnectMachines();
  assert.equal(client.machineState().connected, false);
  await new Promise(setImmediate);
  assert.equal(sockets.length, 2);
  lateOpen();
  assert.equal(client.machineState().connected, false);
  sockets[1].onopen();
  assert.equal(client.machineState().connected, true);
  assert.equal(clock.timers.size, 1);
});

test('a stalled handshake retries even when close does not emit an event', async (t) => {
  let clock = fakeClock();
  let { client, sockets } = load(clock.tools);
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate);
  sockets[0].readyState = 0;
  sockets[0].close = () => {};
  [...clock.timers][0].callback();
  let retry = [...clock.timers].find((timer) => timer.delay === 1000);
  assert.ok(retry);
  await retry.callback();
  assert.equal(sockets.length, 2);
});

test('an open socket with no relay traffic is retired and retried', async (t) => {
  let clock = fakeClock();
  let { client, sockets } = load(clock.tools);
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate);
  sockets[0].onopen();
  sockets[0].receive({ type: 'machines', connection_id: 'viewer', machines: [] });
  sockets[0].close = () => {};
  clock.advance(31_000);
  [...clock.intervals][0]();
  assert.equal(client.machineState().connected, false);
  await [...clock.timers].find((timer) => timer.delay === 1000).callback();
  assert.equal(sockets.length, 2);
});

test('cleanup from an old session cannot disconnect the current session', async (t) => {
  let { client, sockets } = load();
  let oldStop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  await new Promise(setImmediate);
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture');
  t.after(stop);
  await new Promise(setImmediate);
  sockets[1].onopen();
  oldStop();
  assert.equal(client.machineState().connected, true);
  assert.equal(sockets[1].readyState, 1);
});

test('mobile subscription replay records the connection before synchronous error notifications', () => {
  let notify, cleanup, replayCount = 0;
  let noop = () => {};
  let state = { connected: true, selected: null, snapshots: {}, machines: [{ id: a, online: true }] };
  let store = Object.assign(() => true, {
    setState: noop,
    getInitialState: () => ({}),
    getState: () => new Proxy({}, { get: () => noop }),
  });
  let modules = {
    '../lib/messageActions': { loadMessageActions: async () => {}, flushMessageActions: async () => {}, resetMessageActions: noop },
    react: { useEffect: (effect) => { cleanup = effect(); }, useCallback: (callback) => callback },
    'react-native': { AppState: { addEventListener: () => ({ remove: noop }) }, Platform: { OS: 'ios' } },
    '@clawtab/shared': {
      useModelCatalog: () => null,
      machineState: () => state, machineProcesses: () => [],
      resolveEnabledModels: (enabled) => enabled,
      hostModelCatalog: (settings) => settings?.detected_models ?? {},
      machineJobs: () => ({ jobs: [], statuses: {} }),
      subscribeMachines: (callback) => { notify = callback; return noop; },
      onMachineEvent: () => noop, connectMachines: () => noop,
    },
    '../store/jobs': { useJobsStore: { ...store, setState: noop } },
    '../lib/notifications': { getPushToken: async () => null },
    '../lib/terminalCache': { terminalCache: { clear: noop, delete: noop } },
    './usePty': { replayActivePtySubscriptions: () => {
      if (++replayCount > 3) throw new Error('Recursive subscription replay');
      notify();
    } },
  };
  let exports = {};
  let source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/hooks/useWebSocket.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
  vm.runInNewContext(source, { exports, require: (name) => modules[name] ?? new Proxy({}, { get: (_, key) => String(key).startsWith('use') ? store : noop }) });
  exports.useWebSocket();
  notify();
  assert.equal(replayCount, 1);
  cleanup();
});


test('saved groups load without a desktop and are cleared on account logout', async () => {
  let { client, sockets } = load();
  let group = { id: 'group', name: 'Project', machine_id: b, work_dir: '/home/user/project' };
  let preferences = { job_groups: { group } };
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture', async () => preferences);
  await new Promise(setImmediate);
  sockets[0].onopen();
  await new Promise(setImmediate);
  assert.equal(client.machineState().jobGroups.group.machine_id, b);
  await client.saveAccountPreferences(async () => ({ job_groups: { group, other: { ...group, id: 'other', work_dir: '/other' } } }), { job_group: group });
  assert.equal(Object.keys(client.machineState().jobGroups).length, 2);
  stop();
  assert.equal(Object.keys(client.machineState().jobGroups).length, 0);
});

for (let platform of ['web', 'ios']) {
  test(`${platform} foreground preserves pending actions while recovering suspended native connections`, () => {
    let onStateChange, cleanup, reconnects = 0, replays = 0, releases = 0;
    let noop = () => {};
    let state = { connected: true, controllers: {} };
    let store = Object.assign(() => true, { setState: noop, getInitialState: () => ({}), getState: () => new Proxy({}, { get: () => noop }) });
    let modules = {
      '../lib/messageActions': { loadMessageActions: async () => {}, flushMessageActions: async () => {}, resetMessageActions: noop },
      react: { useEffect: (effect) => { cleanup = effect(); }, useCallback: (callback) => callback },
      'react-native': { AppState: { currentState: 'active', addEventListener: (_, callback) => { onStateChange = callback; return { remove: noop }; } }, Platform: { OS: platform } },
      '@clawtab/shared': {
      useModelCatalog: () => null,
        machineState: () => state, subscribeMachines: () => noop, onMachineEvent: () => noop,
        connectMachines: () => noop, reconnectMachines: () => { reconnects++; },
      },
      '../lib/notifications': { getPushToken: async () => null },
      '../lib/terminalCache': { terminalCache: { clear: noop } },
      './usePty': { releaseActivePtySubscriptions: () => { releases++; }, replayActivePtySubscriptions: () => { replays++; } },
    };
    let exports = {};
    let source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/hooks/useWebSocket.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
    vm.runInNewContext(source, { exports, require: (name) => modules[name] ?? new Proxy({}, { get: (_, key) => String(key).startsWith('use') ? store : noop }) });
    exports.useWebSocket();
    // A permission alert must preserve even an offline demo list.
    for (const connected of [true, false]) {
      state.connected = connected;
      onStateChange('inactive');
      onStateChange('active');
      assert.equal(reconnects, 0);
      assert.equal(replays, 0);
      assert.equal(releases, 0);
    }
    state.connected = true;
    onStateChange('background');
    onStateChange('active');
    assert.equal(reconnects, platform === 'web' ? 0 : 1);
    assert.equal(replays, platform === 'web' ? 1 : 0);
    state.connected = false;
    onStateChange('background');
    onStateChange('active');
    assert.equal(reconnects, platform === 'web' ? 1 : 2);
    cleanup();
  });
}

test('settings reports the named machine status when another host is online', () => {
  let notify, cleanup, replayCount = 0, wsState;
  let noop = () => {};
  let state = { connected: true, selected: a, snapshots: {}, machines: [{ id: a, name: 'tonis', online: false, owned: true }, { id: b, name: 'Other host', online: true, owned: true }] };
  let store = Object.assign(() => true, {
    setState: (value) => { wsState = value; },
    getInitialState: () => ({}),
    getState: () => new Proxy({}, { get: () => noop }),
  });
  let modules = {
    '../lib/messageActions': { loadMessageActions: async () => {}, flushMessageActions: async () => {}, resetMessageActions: noop },
    react: { useEffect: (effect) => { cleanup = effect(); }, useCallback: (callback) => callback },
    'react-native': { AppState: { addEventListener: () => ({ remove: noop }) }, Platform: { OS: 'ios' } },
    '@clawtab/shared': {
      useModelCatalog: () => null,
      machineState: () => state, machineProcesses: () => [],
      resolveEnabledModels: (enabled) => enabled,
      hostModelCatalog: (settings) => settings?.detected_models ?? {},
      machineJobs: () => ({ jobs: [], statuses: {} }),
      subscribeMachines: (callback) => { notify = callback; return noop; },
      onMachineEvent: () => noop, connectMachines: () => noop,
    },
    '../store/jobs': { useJobsStore: { ...store, setState: noop } },
    '../lib/notifications': { getPushToken: async () => null },
    '../lib/terminalCache': { terminalCache: { clear: noop, delete: noop } },
    './usePty': { replayActivePtySubscriptions: () => {
      if (++replayCount > 3) throw new Error('Recursive subscription replay');
      notify();
    } },
  };
  let exports = {};
  let source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/hooks/useWebSocket.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
  vm.runInNewContext(source, { exports, require: (name) => modules[name] ?? new Proxy({}, { get: (_, key) => String(key).startsWith('use') ? store : noop }) });
  exports.useWebSocket();
  notify();
  assert.equal(wsState.desktopDeviceName, 'tonis');
  assert.equal(wsState.desktopOnline, false);
  state.machines[0].online = true;
  notify();
  assert.equal(wsState.desktopOnline, true);
  state.machines[0].online = false;
  state.selected = null;
  notify();
  assert.equal(wsState.desktopDeviceName, 'Other host');
  assert.equal(wsState.desktopOnline, true);
  cleanup();
});


test('pane loading follows its host rather than another selected online machine', () => {
  let state = { connected: true, selected: b, machines: [{ id: a, owned: true, online: false }, { id: b, owned: true, online: true }] };
  let exports = {};
  let source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/hooks/useMachineStatus.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
  vm.runInNewContext(source, { exports, require: () => ({ useMachines: () => state, splitResource: (key) => key.includes('::') ? { machine: key.split('::')[0] } : null }) });
  assert.equal(exports.useMachineStatus(a + '::%1').online, false);
  assert.equal(exports.useMachineStatus(b + '::%1').online, true);
  state.machines[0].online = true;
  assert.equal(exports.useMachineStatus(a + '::%1').online, true);
  state.machines[0].online = false;
  assert.equal(exports.useMachineStatus(a + '::%1').online, false);
  assert.equal(exports.useMachineStatus('%1').online, true);
  state.connected = false;
  assert.equal(exports.useMachineStatus(b + '::%1').connected, false);
});

test('included machines get one persistent Home group regardless of roster and preferences arrival order', async (t) => {
  for (let rosterFirst of [true, false]) {
    let { client, sockets } = load();
    let preferences = { job_groups: {} }, writes = [];
    let resolveFetch;
    let first = true;
    let api = async (method, path, body) => {
      if (method === 'POST') {
        writes.push(body.job_group);
        preferences = { job_groups: { ...preferences.job_groups, [body.job_group.id]: body.job_group } };
      } else if (first && rosterFirst) {
        first = false;
        await new Promise(resolve => { resolveFetch = resolve; });
      }
      return preferences;
    };
    let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture', api);
    t.after(stop);
    await new Promise(setImmediate); let ws = sockets[0]; ws.onopen();
    if (!rosterFirst) await new Promise(setImmediate);
    let roster = { type: 'machines', machines: [{ id: a, online: false, owned: true, hosted: { state: 'ready' } }, { id: b, owned: true, online: false }] };
    ws.receive(roster);
    resolveFetch?.();
    await new Promise(setImmediate);
    assert.equal(writes.length, 1);
    assert.equal(writes[0].id, a);
    assert.equal(writes[0].name, 'Home');
    assert.equal(writes[0].work_dir, '/home/clawtab');
    ws.receive(roster); await new Promise(setImmediate);
    assert.equal(writes.length, 1);
    assert.equal(client.machineState().jobGroups[a].name, 'Home');
    stop();
  }
});

test('Home initialization preserves an existing group for the included folder', async (t) => {
  let { client, sockets } = load();
  let group = { id: b, name: 'My workspace', machine_id: a, work_dir: '/home/clawtab/' };
  let writes = 0;
  let stop = client.connectMachines(async () => 'ws://localhost/ws?token=fixture', async (method) => {
    if (method === 'POST') writes++;
    return { job_groups: { [b]: group } };
  });
  t.after(stop);
  await new Promise(setImmediate); let ws = sockets[0]; ws.onopen();
  ws.receive({ type: 'machines', machines: [{ id: a, owned: true, online: false, hosted: {} }] });
  await new Promise(setImmediate);
  assert.equal(writes, 0);
  assert.equal(client.machineState().jobGroups[b].name, 'My workspace');
});

const roster = (generation, online = true) => ({ type: 'machines', connection_id: generation, machines: [{ id: a, online, owned: true }] });
const manualTimers = () => {
  let next = 0; const queue = new Map();
  return { queue, run: delay => { for (const [id, item] of [...queue]) if (item.delay === delay) { queue.delete(id); item.callback(); } },
    globals: { setTimeout: (callback, delay) => { queue.set(++next, { callback, delay }); return next; }, clearTimeout: id => queue.delete(id), setInterval: () => 1, clearInterval: () => {} } };
};

test('returning to the app keeps machines online and holds commands until the new roster', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  await new Promise(setImmediate); sockets[0].onopen(); sockets[0].receive(roster('first'));
  client.reconnectMachines();
  await new Promise(setImmediate);
  assert.equal(client.machineState().reconnecting, true);
  assert.equal(client.machineState().machines[0].online, true);
  assert.equal(client.machineState().error, null);
  let reply = client.machineHostRequest(a, { action: 'message', command: { op: 'pane_context' } });
  let settled = false; reply.finally(() => { settled = true; }).catch(() => {});
  let ws = sockets.at(-1);
  assert.notEqual(ws, sockets[0]);
  ws.onopen(); await new Promise(setImmediate);
  assert.equal(settled, false, 'the shell waits instead of reporting an offline machine');
  ws.receive(roster('second')); await new Promise(setImmediate);
  assert.equal(client.machineState().reconnecting, false);
  assert.ok(ws.sent.some(message => JSON.stringify(message).includes('pane_context')));
  stop(); await assert.rejects(reply);
});

test('a relay that stays unreachable marks machines offline after the grace period', async (t) => {
  let timers = manualTimers(), { client, sockets } = load(timers.globals);
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  await new Promise(setImmediate); sockets[0].onopen(); sockets[0].receive(roster('first'));
  sockets[0].close();
  assert.equal(client.machineState().machines[0].online, true);
  timers.run(10_000);
  assert.equal(client.machineState().machines[0].online, false);
  assert.ok(client.machineState().error);
});

test('saved machines appear before the relay answers and never replace live ones', async (t) => {
  let { client, sockets } = load();
  let cached = { machines: roster('saved').machines, snapshots: { [a]: { jobs_changed: { jobs: [] } } } };
  client.hydrateMachines(cached);
  assert.equal(client.machineState().machines.length, 0, 'a signed-out client ignores saved machines');
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  client.hydrateMachines(cached);
  assert.equal(client.machineState().machines[0].id, a);
  assert.equal(client.machineState().reconnecting, true);
  await new Promise(setImmediate); sockets[0].onopen();
  sockets[0].receive({ type: 'machines', connection_id: 'live', machines: [{ id: b, online: true, owned: true }] });
  client.hydrateMachines(cached);
  assert.deepEqual(Array.from(client.machineState().machines, machine => machine.id), [b]);
});

test('saved machines leave terminal output out', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  await new Promise(setImmediate); sockets[0].onopen(); sockets[0].receive(roster('first'));
  sockets[0].receive({ type: 'machine_event', machine_id: a, message: { type: 'detected_processes', processes: [{ pane_id: '%1', log_lines: 'private output' }] } });
  assert.equal(client.machineCache().snapshots[a].detected_processes.processes[0].pane_id, '%1');
  assert.equal(JSON.stringify(client.machineCache()).includes('private output'), false);
});

test('resent snapshots with the same content do not notify the app', async (t) => {
  let { client, sockets } = load();
  let stop = client.connectMachines(async () => 'ws://localhost/v2/ws?token=fixture'); t.after(stop);
  await new Promise(setImmediate); let ws = sockets[0]; ws.onopen();
  ws.receive({ type: 'machines', connection_id: 'viewer', machines: [{ id: a, online: true, owned: true }] });
  let notified = 0, events = 0;
  client.subscribeMachines(() => { notified++; });
  client.onMachineEvent(() => { events++; });
  let activity = (working) => ({ type: 'machine_event', machine_id: a, message: { type: 'agent_activity', activity: [{ pane_id: '%1', working, asking: false }] } });
  for (let i = 0; i < 5; i++) ws.receive(activity(true));
  await new Promise(setImmediate);
  assert.equal(notified, 1);
  assert.equal(events, 5);
  ws.receive(activity(false));
  let jobs = { jobs: [{ slug: 'one' }], statuses: {} };
  ws.receive({ type: 'machine_event', machine_id: a, message: { type: 'jobs_list', id: 'first', ...jobs } });
  ws.receive({ type: 'machine_event', machine_id: a, message: { type: 'jobs_changed', ...jobs } });
  await new Promise(setImmediate);
  assert.equal(notified, 3);
  assert.equal(client.machineState().snapshots[a].agent_activity.activity[0].working, false);
});

test('a change to agent activity leaves the job list and saved messages alone', () => {
  let notify, calls = [];
  let noop = () => {};
  let spy = (extra = {}) => ({ setState: noop, getInitialState: () => ({}), getState: () => new Proxy(extra, { get: (target, key) => target[key] ?? ((...args) => { calls.push(key); }) }) });
  let store = (extra) => Object.assign(() => true, spy(extra));
  let state = { connected: true, connectionId: 'viewer', selected: null, filter: null, agentModels: null, machines: [{ id: a, online: true }],
    snapshots: { [a]: { jobs_changed: { jobs: [] }, detected_processes: { processes: [] }, messages_changed: { records: [] }, agent_activity: { activity: [] } } } };
  let modules = {
    react: { useEffect: (effect) => effect(), useCallback: (callback) => callback },
    'react-native': { AppState: { addEventListener: () => ({ remove: noop }) }, Platform: { OS: 'ios' } },
    '@clawtab/shared': { useModelCatalog: () => null, machineState: () => state, machineProcesses: () => [], machineJobs: () => ({ jobs: [], statuses: {} }),
      scopedMessage: (_machine, message) => message, resolveEnabledModels: (enabled) => enabled, hostModelCatalog: () => ({}),
      subscribeMachines: (callback) => { notify = callback; return noop; }, onMachineEvent: () => noop, connectMachines: () => noop },
    '../store/jobs': { useJobsStore: store({ jobs: [], detectedProcesses: [], loaded: false }) },
    '../lib/messageActions': { loadMessageActions: async () => {}, flushMessageActions: async () => {} },
    '../lib/notifications': { getPushToken: async () => null },
    '../lib/terminalCache': { terminalCache: { clear: noop, delete: noop } },
  };
  let exports = {};
  let source = ts.transpileModule(fs.readFileSync(require.resolve('../remote/src/hooks/useWebSocket.ts'), 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } }).outputText;
  vm.runInNewContext(source, { exports, require: (name) => modules[name] ?? new Proxy({}, { get: (_, key) => String(key).startsWith('use') ? store() : noop }) });
  exports.useWebSocket();
  notify();
  assert.ok(calls.includes('setJobs') && calls.includes('setRecords'));
  calls.length = 0;
  state = { ...state, snapshots: { [a]: { ...state.snapshots[a], agent_activity: { activity: [{ pane_id: '%1', working: true }] } } } };
  notify();
  assert.deepEqual(calls.filter((call) => /^(set|apply)/.test(call)), ['setAgentActivity']);
  calls.length = 0;
  state = { ...state, machines: [...state.machines] };
  notify();
  assert.deepEqual(calls.filter((call) => /^(set|apply)/.test(call)), ['setDetectedProcesses', 'setQuestionPanes', 'setQuestions']);
});
