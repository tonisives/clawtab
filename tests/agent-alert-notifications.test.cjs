const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('../desktop/node_modules/typescript');

function load(file, modules = {}) {
  const source = ts.transpileModule(fs.readFileSync(path.join(__dirname, '..', file), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports = {};
  vm.runInNewContext(source, { exports, require: name => {
    assert.ok(name in modules, `Unexpected import: ${name}`);
    return modules[name];
  }, console: { log() {}, warn() {} } });
  return exports;
}

const element = (type, props) => ({ type, props });
function nodes(tree) {
  if (!tree || typeof tree !== 'object') return [];
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  return [tree, ...nodes(tree.props?.children)];
}

test('notification cards use live alerts, preserve machine identity, and clear on recovery', () => {
  const alert = load('shared/src/util/alert.ts');
  const { AgentAlertCards } = load('shared/src/components/AgentAlertCards.tsx', {
    'react/jsx-runtime': { jsx: element, jsxs: element },
    'react-native': { StyleSheet: { create: styles => styles }, Pressable: 'Pressable', View: 'View', Text: 'Text' },
    '../util/alert': alert,
    '../util/format': { processDisplayTitle: p => p.display_name, shortenPath: value => value },
    '../theme/colors': { colors: {} },
    '../theme/spacing': { radius: {}, spacing: {} },
  });
  const first = { pane_id: 'machine-a::%1', display_name: 'Build', cwd: '/repo', _agent_alert: 'Selected model is at capacity. Please try a different model.' };
  const second = { pane_id: 'machine-b::%1', display_name: 'Review', cwd: '/repo', _agent_state: 'working' };
  let opened;
  const render = () => nodes(AgentAlertCards({ processes: [first, second], onOpen: p => { opened = p.pane_id; } }));
  const card = render();
  assert.equal(card.filter(node => node.type === 'Pressable').length, 1);
  assert.ok(card.some(node => node.props.children === first._agent_alert));
  assert.ok(card.some(node => node.props.children === '!'));
  card.find(node => node.type === 'Pressable').props.onPress();
  assert.equal(opened, 'machine-a::%1');
  first._agent_alert = undefined;
  assert.equal(render().filter(node => node.type === 'Pressable').length, 0);
});

test('mobile notification count includes alerts even when auto-yes hides questions', () => {
  const countModules = {
    './useDemoMode': { useDemoMode: () => false },
    '../demo/messages': { useDemoMessages: select => select({ records: [] }) },
    '@clawtab/shared': { messagePending: record => record.status === 'pending' },
    '../store/messages': { useMessageStore: select => select({ records: [] }), uncoveredAlerts: (_, processes) => processes, questionMessage: () => null },
    '../store/notifications': { useNotificationStore: select => select({ questions: [] }) },
    '../store/jobs': { useJobsStore: select => select({ detectedProcesses: [{ _agent_alert: 'Capacity error' }, {}] }) },
  };
  const { NotificationsMenuButton } = load('remote/src/components/NotificationsMenuButton.tsx', {
    'react/jsx-runtime': { jsx: element, jsxs: element },
    'react-native': { Platform: { OS: 'web' }, StyleSheet: { create: styles => styles }, Pressable: 'Pressable', View: 'View', Text: 'Text' },
    '@expo/vector-icons': { Ionicons: 'Ionicons' },
    'expo-glass-effect': {},
    'expo-router': { useRouter: () => ({}), usePathname: () => '/' },
    '@clawtab/shared': { colors: {}, messagePending: record => record.status === 'pending', useMachines: () => ({ connected: true }) },
    '../store/auth': { useAuthStore: select => select({ isAuthenticated: true, loading: false }) },
    '../hooks/usePendingMessageCount': load('remote/src/hooks/usePendingMessageCount.ts', countModules),
    '../hooks/useResponsive': { useResponsive: () => ({ isSplitView: false }) },
    '../hooks/useDemoMode': { useDemoMode: () => false },
  });
  const button = nodes(NotificationsMenuButton({ countOnly: true, hideWhenEmpty: true })).find(node => node.type === 'Pressable');
  assert.ok(button);
  assert.equal(button.props.accessibilityLabel, '1 pending notification');
});

function pushHarness() {
  let lastResponse = null, listener;
  const routes = [], answers = [], injected = [], dismissed = [];
  const onState = new Set(), cleanups = [];
  let stack, rejectPush = false;
  const router = {
    push(path) {
      if (rejectPush) {
        rejectPush = false;
        throw new Error('Navigator unmounted');
      }
      routes.push(path);
    },
  };
  const navigation = {
    isReady: () => !!stack,
    getRootState: () => ({ key: 'root', index: 0, routes: [{ name: '__root', state: stack }] }),
    addListener(event, handler) {
      assert.equal(event, 'state');
      onState.add(handler);
      return () => onState.delete(handler);
    },
  };
  // A push queues an intent. Only a later state change commits the destination.
  function commit(screen = '(tabs)', routeNames = ['(tabs)', 'index', 'notifications', 'process/[pane_id]', 'job/[name]']) {
    stack = screen && { key: 'app', stale: false, index: 0, routeNames, routes: [typeof screen === 'string' ? { name: screen } : screen] };
    for (const handler of onState) handler();
  }
  commit();
  const state = { answerQuestion: id => answers.push(id), injectFromNotification: value => injected.push(value) };
  const store = Object.assign(select => select(state), { getState: () => state });
  const hook = load('remote/src/hooks/useNotifications.ts', {
    react: { useRef: value => ({ current: value }), useEffect: effect => cleanups.push(effect()) },
    'react-native': { Platform: { OS: 'ios' } },
    'expo-notifications': {
      DEFAULT_ACTION_IDENTIFIER: 'default',
      dismissNotificationAsync: async id => { dismissed.push(id); },
      getLastNotificationResponseAsync: () => Promise.resolve(lastResponse),
      addNotificationResponseReceivedListener: callback => { listener = callback; return { remove() { listener = null; } }; },
    },
    'expo-router': { useRouter: () => router, useNavigationContainerRef: () => navigation },
    '../store/notifications': { useNotificationStore: store },
    '../lib/wsRuntime': {}, '../lib/pendingAnswers': {}, '../api/client': {}, '../lib/messageActions': {},
    '../lib/messageNotificationRoute': load('remote/src/lib/messageNotificationRoute.ts', {
      './messageRoutes': load('remote/src/lib/messageRoutes.ts'),
    }),
  });
  return {
    hook, routes, answers, injected, dismissed, commit,
    rejectNextPush: () => { rejectPush = true; },
    unmount: () => cleanups.splice(0).forEach(cleanup => cleanup?.()),
    respond: response => listener(response), setLast: response => { lastResponse = response; },
  };
}

const push = (identifier, data) => ({ actionIdentifier: 'default', notification: { request: {
  identifier, content: { data: { clawtab: data }, body: 'Selected model is at capacity.' }, trigger: null,
} } });

test('alert pushes open the originating machine session without creating or answering a question', async () => {
  const harness = pushHarness();
  harness.hook.useNotifications('user-a');
  const response = push('alert-1', { event: 'agent_alert', pane_id: 'machine-a::%1' });
  harness.respond(response);
  harness.respond(response);
  await Promise.resolve();
  assert.deepEqual(harness.routes, ['/process/machine-a::_pct_1?source=notifications']);
  assert.deepEqual(harness.answers, []);
  assert.deepEqual(harness.injected, []);
});

test('cold-start alert pushes retain the session target until the router is ready', async () => {
  const harness = pushHarness();
  harness.setLast(push('alert-2', { event: 'agent_alert', pane_id: 'machine-b::%2' }));
  harness.hook.handleColdStartAnswer();
  await Promise.resolve();
  assert.deepEqual(harness.routes, []);
  harness.hook.useNotifications('user-a');
  await Promise.resolve();
  assert.deepEqual(harness.routes, ['/process/machine-b::_pct_2?source=notifications']);
  assert.deepEqual(harness.answers, []);
  assert.deepEqual(harness.injected, []);
});

test('message body taps open the exact review and do not duplicate warm navigation', async () => {
  const harness = pushHarness();
  harness.hook.useNotifications('user-a');
  const response = push('message-warm', { event: 'message', machine_id: 'mac-b', message_id: 'review#8' });
  await harness.respond(response);
  await harness.respond(response);
  assert.deepEqual(harness.routes, ['/notifications/message/review%238?machine=mac-b']);
  assert.deepEqual(harness.answers, []);
});

test('cold-start message selection survives router initialization and getLast replay', async () => {
  const harness = pushHarness();
  harness.setLast(push('message-cold', { event: 'message', machine_id: 'mac-a', message_id: 'review-1' }));
  harness.hook.handleColdStartAnswer();
  await Promise.resolve();
  harness.hook.useNotifications('user-a');
  await Promise.resolve();
  assert.deepEqual(harness.routes, ['/notifications/message/review-1?machine=mac-a']);
});

const messageTap = push('tap', { event: 'message', machine_id: 'mac-a', message_id: 'review-1' });
const messagePath = '/notifications/message/review-1?machine=mac-a';
const messageScreen = {
  name: 'notifications',
  state: { index: 0, routeNames: ['index', 'message/[id]'], routes: [{ name: 'message/[id]', params: { id: 'review-1', machine: 'mac-a' } }] },
};

test('cold tap waits for the index redirect and registration of the protected notification route', async () => {
  const app = pushHarness();
  app.commit('index');
  app.setLast(messageTap);
  app.hook.handleColdStartAnswer();
  await Promise.resolve();
  app.hook.useNotifications('user-a');
  await Promise.resolve();
  assert.deepEqual(app.routes, []);
  app.commit('(tabs)', ['(tabs)', 'index']);
  assert.deepEqual(app.routes, []);
  app.commit();
  assert.deepEqual(app.routes, [messagePath]);
  app.respond(messageTap);
  app.commit(messageScreen);
  app.commit();
  app.respond(messageTap);
  assert.deepEqual(app.routes, [messagePath]);
});

test('warm tap during navigator replacement is delivered once when the destination returns', async () => {
  const app = pushHarness();
  app.hook.useNotifications('user-a');
  app.commit(null);
  app.respond(messageTap);
  app.commit({ name: 'notifications', state: { index: 0, routeNames: ['index'], routes: [{ name: 'index' }] } });
  app.respond(messageTap);
  assert.deepEqual(app.routes, []);
  app.commit({ name: 'notifications', state: { ...messageScreen.state, routes: [{ name: 'index' }] } });
  assert.deepEqual(app.routes, [messagePath]);
  app.commit(messageScreen);
  app.commit();
  app.respond(messageTap);
  assert.deepEqual(app.routes, [messagePath]);
});

test('a failed push stays pending until a later navigator state can accept it', () => {
  const app = pushHarness();
  app.hook.useNotifications('user-a');
  app.rejectNextPush();
  app.respond(messageTap);
  assert.deepEqual(app.routes, []);
  app.commit();
  app.commit();
  app.commit(messageScreen);
  app.respond(messageTap);
  assert.deepEqual(app.routes, [messagePath]);
});

test('an uncommitted tap survives a navigator remount even when getLast is empty', async () => {
  const app = pushHarness();
  app.hook.useNotifications('user-a');
  app.respond(messageTap);
  assert.deepEqual(app.routes, [messagePath]);
  app.unmount();
  app.hook.useNotifications('user-a');
  await Promise.resolve();
  assert.deepEqual(app.routes, [messagePath, messagePath]);
  app.commit(messageScreen);
  app.unmount();
  app.commit();
  app.hook.useNotifications('user-a');
  assert.equal(app.routes.length, 2);
});

test('a late cold-start read cannot resurrect a tap already delivered by the listener', async () => {
  const app = pushHarness();
  let resolve;
  app.setLast(new Promise(done => { resolve = done; }));
  app.hook.handleColdStartAnswer();
  app.setLast(null);
  app.hook.useNotifications('user-a');
  app.respond(messageTap);
  app.commit(messageScreen);
  resolve(messageTap);
  await Promise.resolve();
  app.unmount();
  app.commit();
  app.hook.useNotifications('user-a');
  assert.deepEqual(app.routes, [messagePath]);
});

test('only the focused message on the correct machine releases the next tap', () => {
  const app = pushHarness();
  app.hook.useNotifications('user-a');
  app.respond(messageTap);
  const next = push('job', { job_id: 'deploy', run_id: '7' });
  app.respond(next);
  app.commit({ name: 'notifications', state: { ...messageScreen.state, routes: [
    { name: 'message/[id]', params: { machine: 'other', id: 'review-1' } },
    messageScreen.state.routes[0],
  ] } });
  assert.deepEqual(app.routes, [messagePath]);
  app.commit(messageScreen);
  assert.deepEqual(app.routes, [messagePath, '/job/deploy?run_id=7']);
  app.commit({ name: 'job/[name]', params: { name: 'deploy', run_id: '7' } });
  app.unmount();
  app.commit();
  app.hook.useNotifications('user-a');
  app.respond(next);
  assert.equal(app.routes.length, 2);
});

test('all queued taps stay with the account that received them', () => {
  const app = pushHarness();
  app.commit('index');
  app.hook.useNotifications('user-a');
  app.respond(messageTap);
  app.respond(push('job', { job_id: 'deploy' }));
  app.unmount();
  app.commit();
  app.hook.useNotifications('user-b');
  app.respond(messageTap);
  assert.deepEqual(app.routes, []);
});

test('native question actions update once without waiting for or opening a screen', async () => {
  const app = pushHarness();
  const response = { ...push('action', { pane_id: '%1', question_id: 'question' }), actionIdentifier: '1' };
  app.setLast(response);
  app.hook.handleColdStartAnswer();
  await Promise.resolve();
  assert.deepEqual(app.answers, ['question']);
  app.hook.useNotifications('user-a');
  app.respond(response);
  await Promise.resolve();
  assert.deepEqual(app.routes, []);
  assert.equal(app.injected.length, 1);
  assert.deepEqual(app.answers, ['question']);
  assert.deepEqual(app.dismissed, ['action']);
});
