const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('../desktop/node_modules/typescript');

let harness = (entry, extras = {}) => {
  let states = [], cursor = 0;
  let react = {
    useState: (initial) => {
      let index = cursor++;
      if (!(index in states)) states[index] = typeof initial === 'function' ? initial() : initial;
      return [states[index], (value) => { states[index] = typeof value === 'function' ? value(states[index]) : value; }];
    },
    useRef: (initial) => react.useState({ current: initial })[0],
    useCallback: (callback) => callback,
    useMemo: (callback) => callback(),
    useEffect: () => {},
    createContext: (value) => ({ value }),
    useContext: (context) => context.value,
  };
  let element = (type, props) => ({ type, props });
  let modules = {
    react,
    "./JobKindIcon": { JobKindIcon: "JobKindIcon" },
    'react/jsx-runtime': { jsx: element, jsxs: element, Fragment: 'Fragment' },
    'react-native': { Platform: { OS: 'ios' }, StyleSheet: { create: (value) => value }, useWindowDimensions: () => ({ width: 390, height: 844 }), ...Object.fromEntries(['ActivityIndicator', 'AnimatedView', 'SafeAreaView', 'View', 'Text', 'ScrollView', 'TouchableOpacity', 'Pressable', 'Modal', 'TextInput'].map((name) => [name, name])) },
    ...extras,
  };
  let cache = {};
  let load = (file) => {
    if (cache[file]) return cache[file];
    let exports = {};
    cache[file] = exports;
    let source = ts.transpileModule(fs.readFileSync(file, 'utf8'), { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }).outputText;
    vm.runInNewContext(source, { exports, require: (name) => {
      if (name in modules) return modules[name];
      let next = path.resolve(path.dirname(file), name);
      return load(fs.existsSync(next + '.tsx') ? next + '.tsx' : next + '.ts');
    }, setTimeout, clearTimeout, setInterval, clearInterval, console, Error, AbortController, fetch: async () => { throw new Error("Offline fixture"); } });
    return exports;
  };
  let exports = load(path.resolve(__dirname, entry));
  return { exports, load, render: (fn, props) => { cursor = 0; return fn(props); } };
};
let find = (node, predicate) => {
  if (!node) return undefined;
  if (Array.isArray(node)) return node.map((item) => find(item, predicate)).find(Boolean);
  if (predicate(node)) return node;
  return find(node.props?.children, predicate);
};
let selector = (tree) => find(tree, (node) => node.props?.machinePicker);
let machineMock = (state) => ({ '../machines/client': {
  useMachines: () => state, selectMachine: (id) => { state.selected = id; },
  checkAgentCapacity: async () => {},
  machineHostRequest: async (_machine, request) => ({ path: request.path === '~' ? '/home/user' : request.path }),
} });
let targetPicker = (picker) => find(picker.props.machinePicker, (node) => typeof node.props?.onSelect === 'function');

test('mobile defaults to an online owned machine and uses its enabled models', async () => {
  let state = { selected: null, machines: [{ id: 'a', name: 'Desktop A', owned: true, online: true }], snapshots: { a: { settings_response: { enabled_models: { claude: ['opus'], codex: [], opencode: [], antigravity: [] } } } } };
  let launched;
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let picker = selector(view.render(view.exports.GroupAgentRow, { onRunAgent: (...args) => { launched = { target: state.selected, args }; } }));
  assert.equal(targetPicker(picker).props.target, 'a');
  assert.ok(picker.props.modelOptions.some((model) => model.modelId === 'opus'));
  assert.ok(picker.props.modelOptions.every((model) => model.provider === 'claude'));
  await picker.props.onChange({ provider: 'claude', modelId: 'opus', effort: 'high' });
  assert.equal(launched.target, 'a');
  assert.deepEqual(launched.args, ['', 'claude', 'opus', 'high', '/home/user', '~']);
});

test('target changes refresh models and launch errors are visible', async () => {
  let state = { selected: 'a', machines: ['a', 'b'].map((id) => ({ id, name: id, owned: true, online: true })), snapshots: { b: { settings_response: { enabled_models: { claude: [], codex: ['gpt-test'], opencode: [], antigravity: [] } } } } };
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let props = { onRunAgent: async () => { throw new Error('Working directory missing'); } };
  let picker = selector(view.render(view.exports.GroupAgentRow, props));
  assert.equal(picker.props.modelOptions.length, 0);
  targetPicker(picker).props.onSelect('b');
  picker = selector(view.render(view.exports.GroupAgentRow, props));
  assert.ok(picker.props.modelOptions.some((model) => model.modelId === 'gpt-test'));
  await picker.props.onChange({ provider: 'codex', modelId: 'gpt-test', effort: 'high' });
  assert.ok(find(view.render(view.exports.GroupAgentRow, props), (node) => node.props?.message === 'Working directory missing'));
});

test('desktop defaults locally without a relay connection', async () => {
  let state = { selected: null, machines: [], snapshots: {} }, called = false;
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let picker = selector(view.render(view.exports.GroupAgentRow, { localMachineId: null, localHostRequest: async () => ({ path: '/home/user' }), modelOptions: [{ provider: 'codex', modelId: 'local-model' }], onRunAgent: () => { called = true; } }));
  assert.equal(targetPicker(picker).props.localMachineId, null);
  assert.equal(picker.props.modelOptions[0].modelId, 'local-model');
  await picker.props.onChange({ provider: 'shell', modelId: null, effort: null });
  assert.equal(called, true);
});

test('native model selection keeps the popup open for effort selection', () => {
  let chosen;
  let view = harness('../shared/src/components/AgentSelector.tsx');
  let props = { modelOptions: [{ provider: 'codex', modelId: 'gpt-test', label: 'Test model' }], onChange: (selection) => { chosen = selection; } };
  let render = () => view.render(view.exports.AgentSelector, props);
  find(render(), (node) => node.type === 'TouchableOpacity').props.onPress({});
  let popup = find(render(), (node) => Array.isArray(node.props?.items));
  let model = popup.props.items[0];
  assert.equal(model.keepOpen, true);
  model.onPress();
  popup = find(render(), (node) => Array.isArray(node.props?.items));
  assert.equal(typeof popup.props.onBack, 'function');
  assert.equal(popup.props.items.some((item) => item.label === 'Back to models'), false);
  let high = popup.props.items.find((item) => item.label.toLowerCase() === 'high');
  assert.ok(high);
  high.onPress();
  assert.equal(chosen.modelId, 'gpt-test');
  assert.equal(chosen.effort, 'high');
  assert.equal(find(render(), (node) => Array.isArray(node.props?.items)), undefined);
});


test('configured account models stay the same across desktop and remote targets', async () => {
  let state = { selected: 'a', machines: ['a', 'b'].map((id) => ({ id, name: id, owned: true, online: true })),
    agentModels: { enabled_models: { codex: ['my-custom-model'], claude: [], opencode: [], antigravity: [] } }, snapshots: {} };
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let launched;
  let props = { localMachineId: 'a', modelOptions: [{ provider: 'codex', modelId: 'old-default' }], onRunAgent: (...args) => { launched = args; } };
  let render = () => selector(view.render(view.exports.GroupAgentRow, props));
  let firstModels = Array.from(render().props.modelOptions, (option) => option.modelId);
  assert.ok(firstModels.includes('my-custom-model'));
  assert.equal(firstModels.includes('old-default'), false);
  targetPicker(render()).props.onSelect('b');
  assert.deepEqual(Array.from(render().props.modelOptions, (option) => option.modelId), firstModels);
  await render().props.onChange({ provider: 'codex', modelId: 'my-custom-model', effort: 'high' });
  assert.equal(launched[2], 'my-custom-model');
});

test('machine choices remain in the footer through model and effort selection', () => {
  let view = harness('../shared/src/components/AgentSelector.tsx');
  let footer = { type: 'MachineTargetPicker' };
  let props = { modelOptions: [{ provider: 'codex', modelId: 'custom', label: 'Custom' }], machinePicker: footer, onChange: () => {} };
  let render = () => view.render(view.exports.AgentSelector, props);
  find(render(), (node) => node.type === 'TouchableOpacity').props.onPress({});
  let popup = find(render(), (node) => Array.isArray(node.props?.items));
  assert.equal(popup.props.footer, footer);
  assert.equal(popup.props.items.length, 1);
  popup.props.items[0].onPress();
  assert.equal(find(render(), (node) => Array.isArray(node.props?.items)).props.footer, footer);
});


test('saved groups launch on their own machine even when another target is selected', async () => {
  let state = { selected: 'desktop', machines: [{ id: 'remote', name: 'Remote', owned: true, online: true }], snapshots: {} };
  let launched;
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let props = { targetMachineId: 'remote', onRunAgent: () => { launched = state.selected; } };
  let picker = selector(view.render(view.exports.GroupAgentRow, props));
  await picker.props.onChange({ provider: 'shell', modelId: null, effort: null });
  assert.equal(launched, 'remote');
  state.machines[0].online = false;
  launched = null;
  picker = selector(view.render(view.exports.GroupAgentRow, props));
  await picker.props.onChange({ provider: 'shell', modelId: null, effort: null });
  assert.equal(launched, null);
  assert.ok(find(view.render(view.exports.GroupAgentRow, props), (node) => node.props?.message === 'Choose an online machine.'));
});

let groupA = { id: 'group-a', name: 'Project', machine_id: 'remote', work_dir: '/home/user/project' };
let derivedGroups = (overrides = {}, grouping = {}, query = '') => {
  let view = harness('../shared/src/components/JobListView/useJobListDerivedItems.ts', {
    '../../machines/client': { splitResource: () => null },
  });
  return view.exports.useJobListDerivedItems({
    data: { jobs: [], statuses: {}, detectedProcesses: [], shellPanes: [], savedGroups: [groupA], ...overrides },
    grouping: { collapsedGroups: new Set(), listMode: 'tabs', ...grouping },
    ordering: { sortMode: 'name', jobOrder: {}, processOrder: {} },
    filters: { query }, agent: { onRunAgent: () => {} },
  });
};

test('an empty saved group renders its name and machine-bound agent control', () => {
  let { items } = derivedGroups();
  assert.equal(items[0].displayGroup, 'Project');
  assert.equal(items[0].group, 'saved:group-a');
  assert.equal(items[1].kind, 'group-agent');
  assert.equal(items[1].machineId, 'remote');
  assert.equal(items[1].workDir, groupA.work_dir);
});

test('identical paths on different machines keep agents in separate groups', () => {
  let processes = ['remote', 'desktop'].map((machine_id) => ({ pane_id: machine_id, machine_id, cwd: groupA.work_dir + '/', provider: 'codex' }));
  let { items } = derivedGroups({ detectedProcesses: processes });
  let group = items.findIndex((item) => item.kind === 'header' && item.group === 'saved:group-a');
  assert.equal(items[group + 1].process.pane_id, 'remote');
  assert.equal(items[group + 2].kind, 'group-agent');
  assert.equal(items.filter((item) => item.kind === 'process').length, 2);
  assert.equal(items.find((item) => item.kind === 'process' && item.process.pane_id === 'desktop').process.machine_id, 'desktop');
});

test('Home combines machines and orders agents by latest activity above project groups', () => {
  let homeGroups = ['desktop', 'remote'].map((machine_id) => ({
    id: `home-${machine_id}`, name: 'Home', machine_id, work_dir: `/${machine_id}/home`,
  }));
  let processes = [
    { pane_id: 'local-older', machine_id: 'desktop', cwd: '/desktop/home', provider: 'codex', _last_activity: 10 },
    { pane_id: 'remote-newest', machine_id: 'remote', cwd: '/remote/home', provider: 'codex', _last_activity: 30 },
    { pane_id: 'local-newer', machine_id: 'desktop', cwd: '/desktop/home', provider: 'codex', _last_activity: 20 },
  ];
  let { items } = derivedGroups({ savedGroups: [{ ...groupA, name: 'A Project' }, ...homeGroups], detectedProcesses: processes });
  assert.equal(items[0].displayGroup, 'Home');
  assert.equal(items.filter((item) => item.kind === 'header' && item.displayGroup === 'Home').length, 1);
  assert.deepEqual(Array.from(items.filter((item) => item.kind === 'process'), (item) => item.process.pane_id),
    ['remote-newest', 'local-newer', 'local-older']);
  let add = items.find((item) => item.kind === 'group-agent');
  assert.equal(add.workDir, '~');
  assert.equal(add.machineId, undefined);
  assert.equal(derivedGroups({ savedGroups: homeGroups, detectedProcesses: processes },
    { collapsedGroups: new Set(['__home']) }).items.length, 1);
});

test('saved groups respect collapse, hide, search, and latest mode', () => {
  let processes = [{ pane_id: 'p', machine_id: 'remote', cwd: groupA.work_dir, provider: 'codex', first_query: 'fix regression' }];
  assert.equal(derivedGroups({}, { collapsedGroups: new Set(['saved:group-a']) }).items.length, 1);
  assert.equal(derivedGroups({}, { hiddenGroups: new Set(['saved:group-a']), hiddenSectionCollapsed: true }).items[0].kind, 'hidden-section');
  assert.equal(derivedGroups({}, {}, 'missing').items.length, 0);
  assert.equal(derivedGroups({}, {}, 'project').items[0].displayGroup, 'Project');
  assert.equal(derivedGroups({ detectedProcesses: processes }, {}, 'regression').items[1].process.pane_id, 'p');
  assert.equal(derivedGroups({ detectedProcesses: processes }, { listMode: 'latest' }).items[0].process.pane_id, 'p');
});

let createGroupHarness = (fail = false) => {
  let saved = [], requests = [], listMode;
  let state = { selected: 'desktop', jobGroups: {}, machines: [{ id: 'desktop', online: false, owned: true }, { id: 'remote', online: true, owned: true }], snapshots: {} };
  let view = harness('../shared/src/components/JobListView/AddGroup.tsx', {
    '../../machines/client': { useMachines: () => state, newOperationId: () => 'new-group',
      machineHostRequest: async (machine, request) => { requests.push({ machine, request }); if (fail) throw new Error('Folder does not exist'); return { path: '/home/remote/project/' }; },
      saveAccountPreferences: async (api, body) => { saved.push(body); return api('POST', '/account/preferences', body); },
    },
    '../../machines/TargetPicker': { MachineTargetPicker: 'MachineTargetPicker' },
  });
  let hook = { groupPreferencesApi: async () => ({}), setSearchQuery: () => {}, onListModeChange: (value) => { listMode = value; }, collapsedGroups: new Set() };
  let render = () => view.render(view.exports.AddGroup, { hook });
  find(render(), (node) => node.props?.label === 'Add group / machine').props.onPress();
  find(render(), (node) => node.props?.accessibilityLabel === 'Group name').props.onChangeText('Project');
  find(render(), (node) => node.props?.accessibilityLabel === 'Group folder').props.onChangeText('~/project');
  let create = () => find(render(), (node) => node.props?.label === 'Create group').props.onPress();
  return { render, create, state, saved, requests, listMode: () => listMode };
};

test('creating a group resolves the folder on an online remote while desktop is offline', async () => {
  let view = createGroupHarness();
  await view.create();
  assert.equal(view.requests[0].machine, 'remote');
  assert.equal(view.requests[0].request.path, '~/project');
  assert.equal(view.saved[0].job_group.machine_id, 'remote');
  assert.equal(view.saved[0].job_group.work_dir, '/home/remote/project');
  assert.equal(view.listMode(), 'tabs');
});

test('invalid remote folders do not save a group and leave the error visible', async () => {
  let view = createGroupHarness(true);
  await view.create();
  assert.equal(view.saved.length, 0);
  assert.ok(find(view.render(), (node) => node.props?.children === 'Folder does not exist'));
});


test('detected models remain configurable without changing an explicit selection', () => {
  let { exports: models } = harness('../shared/src/util/agentModels.ts');
  let catalog = { codex: [['gpt-6.1-sol', 'GPT-6.1 Sol'], ['gpt-6-astra', 'GPT-6 Astra'], ['codex-high', 'Old display label']] };
  let enabled = { codex: ['gpt-6-astra', 'custom-model'], claude: [] };
  let options = models.buildModelOptions(['codex', 'claude'], enabled, catalog);
  assert.deepEqual(Array.from(options, (option) => option.modelId), ['gpt-6-astra', 'custom-model']);
  assert.equal(models.hostModelCatalog({ detected_models: catalog }).codex.find(([id]) => id === 'gpt-6.1-sol')[1], 'GPT-6.1 Sol');
  options = models.buildModelOptions(['codex', 'claude'], enabled, catalog, { codex: ['gpt-6.1-sol'] });
  assert.deepEqual(Array.from(options, (option) => option.modelId), ['gpt-6-astra', 'custom-model']);
  assert.equal(models.buildModelOptions(['codex'], { codex: [] }, catalog).length, 0);
});

test('OpenCode defaults are limited while explicit selections are preserved', () => {
  let { exports: models } = harness('../shared/src/util/agentModels.ts');
  let catalog = { opencode: [['provider/new', 'New'], ['provider/selected', 'Selected']] };
  assert.equal(models.buildModelOptions(['opencode'], {}, catalog).length, 2);
  assert.deepEqual(Array.from(models.buildModelOptions(['opencode'], { opencode: ['provider/selected'] }, catalog), (option) => option.modelId), ['provider/selected']);
});

test('remote plus menus refresh their target catalog and carry an inline editor', async () => {
  let state = { selected: 'a', machines: [{ id: 'a', online: true, owned: true }], snapshots: { a: { settings_response: { enabled_models: { claude: [], opencode: [], antigravity: [] }, detected_models: { codex: [['gpt-6.1-sol', 'GPT-6.1 Sol']] } } } } };
  let requests = [], launched = false;
  let mock = machineMock(state);
  mock['../machines/client'].machineRequest = async (target, message) => requests.push({ target, message });
  let view = harness('../shared/src/components/GroupAgentRow.tsx', mock);
  let props = { modelOptions: [{ provider: 'codex', modelId: 'gpt-old', label: 'Old' }], onRunAgent: () => { launched = true; } };
  let picker = selector(view.render(view.exports.GroupAgentRow, props));
  assert.ok(picker.props.modelOptions.some((model) => model.modelId === 'gpt-6.1-sol'));
  await picker.props.onOpen();
  assert.equal(requests[0].target, 'a');
  assert.equal(requests[0].message.type, 'get_settings');
  assert.equal(picker.props.modelEditor.props.machineId, 'a');
  assert.equal(picker.props.modelEditor.props.compact, true);
  assert.equal(launched, false);
});

test('Edit models stays in the plus popup and returns to model choices without launching', () => {
  let selected = false;
  let view = harness('../shared/src/components/AgentSelector.tsx');
  let editor = { type: 'ModelManager' }, footer = { type: 'MachineTargetPicker' };
  let props = { mode: 'plus', modelOptions: [], modelEditor: editor, machinePicker: footer, onChange: () => { selected = true; } };
  let render = () => view.render(view.exports.AgentSelector, props);
  find(render(), (node) => node.type === 'TouchableOpacity').props.onPress({});
  let popup = find(render(), (node) => Array.isArray(node.props?.items));
  assert.equal(popup.props.items.some((item) => item.label === 'Edit models'), false);
  assert.equal(popup.props.headerAction.props.accessibilityLabel, 'Edit models');
  popup.props.headerAction.props.onPress();
  popup = find(render(), (node) => Array.isArray(node.props?.items));
  assert.equal(popup.props.title, 'Edit models');
  assert.equal(popup.props.content, editor);
  assert.equal(popup.props.footer, undefined);
  assert.equal(selected, false);
  popup.props.onBack();
  popup = find(render(), (node) => Array.isArray(node.props?.items));
  assert.equal(popup.props.title, 'Add agent');
  assert.equal(popup.props.content, undefined);
  assert.equal(popup.props.footer, footer);
  assert.equal(popup.props.headerAction.props.accessibilityLabel, 'Edit models');
});

test('older hosts get three current defaults while explicit old choices remain pinned', () => {
  let { exports: models } = harness('../shared/src/util/agentModels.ts');
  let catalog = models.hostModelCatalog({ detected_models: {} });
  assert.deepEqual(Array.from(models.buildModelOptions(['codex'], {}, catalog), (option) => option.modelId), ['gpt-6.1-sol', 'gpt-6.1-terra', 'gpt-6-luna']);
  assert.deepEqual(Array.from(models.buildModelOptions(['codex'], { codex: ['gpt-5.6-sol'] }, catalog), (option) => option.modelId), ['gpt-5.6-sol']);
  assert.equal(models.buildModelOptions(['codex'], {}, catalog, { codex: ['gpt-6.1-sol'] }).some((option) => option.modelId === 'gpt-6.1-sol'), false);
  assert.equal(models.buildModelOptions(['codex'], { codex: [] }).length, 0);
});

test('a remote plus menu includes current defaults before host detection loads', () => {
  let state = { selected: 'a', machines: [{ id: 'a', online: true, owned: true }], snapshots: { a: { settings_response: { enabled_models: { claude: [], opencode: [], antigravity: [] } } } } };
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let picker = selector(view.render(view.exports.GroupAgentRow, { onRunAgent: () => {} }));
  assert.deepEqual(Array.from(picker.props.modelOptions, (option) => option.modelId), ['gpt-6.1-sol', 'gpt-6.1-terra', 'gpt-6-luna']);
});

let managerFixture = () => {
  let state = { selected: 'a', machines: [{ id: 'a', online: true, owned: true }],
    agentModels: { enabled_models: { codex: ['gpt-old', 'gpt-6.1-sol'], claude: ['claude-custom'] }, default_provider: 'codex', default_model: 'gpt-6.1-sol' },
    snapshots: { a: { settings_response: { detected_models: { codex: [['gpt-6.1-sol', 'GPT-6.1 Sol'], ['gpt-old', 'Old']] } } } } };
  let saves = [], refreshes = [], fail = false;
  let view = harness('../shared/src/machines/Models.tsx', { './client': {
    useMachines: () => state,
    machineErrorMessage: (error) => error.message,
    saveAgentModelPreferences: async (preferences) => {
      if (fail) throw new Error('Network unavailable');
      saves.push(preferences); state.agentModels = preferences;
    },
    machineRequest: async (target, message) => refreshes.push({ target, message }),
  } });
  let render = () => view.render(view.exports.ModelManager, { machineId: 'a' });
  let row = (id) => find(render(), (node) => node.props?.id === id && typeof node.props?.onToggle === 'function');
  return { state, saves, refreshes, render, row, fail: () => { fail = true; } };
};

test('model removal survives catalog refresh, clears its default, and can be reversed', async () => {
  let manager = managerFixture();
  assert.equal(manager.row('gpt-6.1-sol').props.enabled, true);
  manager.row('gpt-6.1-sol').props.onToggle('gpt-6.1-sol', false);
  await new Promise(setImmediate);
  assert.equal(manager.state.agentModels.default_model, null);
  assert.deepEqual(Array.from(manager.state.agentModels.disabled_models.codex), ['gpt-6.1-sol']);
  assert.deepEqual(Array.from(manager.state.agentModels.enabled_models.claude), ['claude-custom']);
  find(manager.render(), (node) => node.type === 'Pressable' && node.props?.children?.props?.children === 'Refresh detected models').props.onPress();
  await new Promise(setImmediate);
  assert.equal(manager.refreshes[0].target, 'a');
  assert.equal(manager.refreshes[0].message.refresh_models, true);
  assert.equal(manager.row('gpt-6.1-sol').props.enabled, false);
  manager.row('gpt-6.1-sol').props.onToggle('gpt-6.1-sol', true);
  await new Promise(setImmediate);
  assert.equal(manager.row('gpt-6.1-sol').props.enabled, true);
  assert.equal(manager.state.agentModels.disabled_models.codex.length, 0);
});

test('custom additions are trimmed and deduplicated, and defaults can be changed', async () => {
  let manager = managerFixture();
  find(manager.render(), (node) => node.props?.accessibilityLabel === 'Custom model identifier').props.onChangeText('  custom/new-model  ');
  find(manager.render(), (node) => node.props?.accessibilityLabel === 'Add custom model').props.onPress();
  await new Promise(setImmediate);
  assert.equal(manager.row('custom/new-model').props.enabled, true);
  manager.row('custom/new-model').props.onDefault('custom/new-model');
  await new Promise(setImmediate);
  assert.equal(manager.state.agentModels.default_model, 'custom/new-model');
  find(manager.render(), (node) => node.props?.accessibilityLabel === 'Custom model identifier').props.onChangeText('custom/new-model');
  find(manager.render(), (node) => node.props?.accessibilityLabel === 'Add custom model').props.onPress();
  await new Promise(setImmediate);
  assert.equal(manager.state.agentModels.enabled_models.codex.filter((id) => id === 'custom/new-model').length, 1);
});

test('failed saves keep the confirmed model selection and surface an error', async () => {
  let manager = managerFixture();
  manager.fail();
  manager.row('gpt-6.1-sol').props.onToggle('gpt-6.1-sol', false);
  await new Promise(setImmediate);
  assert.equal(manager.row('gpt-6.1-sol').props.enabled, true);
  assert.ok(find(manager.render(), (node) => node.props?.children === 'Network unavailable'));
});


test('picker labels distinguish releases of the same model family', () => {
  let { exports: labels } = harness('../shared/src/util/agent.ts');
  assert.equal(labels.modelPickerLabel('gpt-6.1-sol', 'GPT-6.1 Sol'), 'sol 6.1');
  assert.equal(labels.modelPickerLabel('gpt-6-sol', 'GPT-6 Sol'), 'sol 6');
});

for (let workDir of [undefined, '/home/user/project']) {
  test(`plus launch uses ${workDir ?? 'home'} without a folder input`, async () => {
    let state = { selected: 'a', machines: [{ id: 'a', owned: true, online: true }], snapshots: {} };
    let launched;
    let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
    let picker = selector(view.render(view.exports.GroupAgentRow, { workDir, sourceMachineId: 'a', targetMachineId: workDir ? 'a' : undefined, onRunAgent: (...args) => { launched = args; } }));
    assert.equal(find(picker.props.machinePicker, (node) => node.type === 'TextInput'), undefined);
    await picker.props.onChange({ provider: 'shell', modelId: null, effort: null });
    assert.equal(launched[4], workDir ?? '/home/user');
    assert.equal(launched[5], workDir ?? '~');
  });
}


for (let style of ['slug', 'display']) {
  test(`Gemini ${style} variants appear once and effort selects the exact host model`, () => {
    let view = harness('../shared/src/components/AgentSelector.tsx');
    let chosen;
    let id = (effort) => style === 'slug' ? `gemini-3.5-flash-${effort}` : `Gemini 3.5 Flash (${effort[0].toUpperCase()}${effort.slice(1)})`;
    let modelOptions = ['high', 'medium', 'low'].map((effort) => ({ provider: 'antigravity', modelId: id(effort), label: `Gemini 3.5 Flash (${effort})` }));
    let props = { mode: 'plus', modelOptions, onChange: (value) => { chosen = value; } };
    let render = () => view.render(view.exports.AgentSelector, props);
    for (let effort of ['low', 'medium', 'high']) {
      find(render(), (node) => node.type === 'TouchableOpacity').props.onPress({});
      let popup = find(render(), (node) => Array.isArray(node.props?.items));
      assert.equal(popup.props.items.length, 1);
      assert.equal(/low|medium|high/i.test(popup.props.items[0].label), false);
      popup.props.items[0].onPress();
      popup = find(render(), (node) => Array.isArray(node.props?.items));
      assert.deepEqual(Array.from(popup.props.items, (item) => item.label.toLowerCase()), ['low', 'medium', 'high']);
      popup.props.items.find((item) => item.label.toLowerCase() === effort).onPress();
      assert.equal(chosen.modelId, id(effort));
      assert.equal(chosen.effort, effort);
    }
  });
}

test('model order remains the same across reversed machine catalogs', () => {
  let { buildModelOptions } = harness('../shared/src/util/agentModels.ts').exports;
  let catalog = { codex: [['future-model-2', 'Two'], ['gpt-6.1-sol', 'Sol'], ['future-model-3', 'Three']], claude: [['opus', 'Opus']] };
  let reversed = Object.fromEntries(Object.entries(catalog).map(([provider, models]) => [provider, [...models].reverse()]));
  let first = buildModelOptions(['claude', 'codex'], {}, catalog);
  let second = buildModelOptions(['codex', 'claude'], {}, reversed);
  assert.deepEqual(Array.from(first, (model) => model.modelId), Array.from(second, (model) => model.modelId));
});

test('removing the grouped Gemini model excludes every detected effort', async () => {
  let detected = ['high', 'medium', 'low'].map((effort) => [`gemini-3.5-flash-${effort}`, `Gemini 3.5 Flash (${effort})`]);
  let state = { selected: 'a', machines: [{ id: 'a', online: true, owned: true }], snapshots: { a: { settings_response: { detected_models: { antigravity: detected } } } }, agentModels: { enabled_models: { antigravity: detected.map(([id]) => id) }, default_provider: 'antigravity', default_model: 'gemini-3.5-flash-high' } };
  let saved;
  let view = harness('../shared/src/machines/Models.tsx', { './client': { useMachines: () => state, saveAgentModelPreferences: async (value) => { saved = value; state.agentModels = value; }, machineErrorMessage: (error) => error.message } });
  let render = () => view.render(view.exports.ModelManager, { compact: true });
  find(render(), (node) => node.props?.accessibilityRole === 'tab' && node.props?.children?.props?.children === 'Antigravity').props.onPress();
  let row = find(render(), (node) => node.props?.onToggle);
  assert.equal(row.props.id, 'gemini-3.5-flash-medium');
  row.props.onToggle(row.props.id, false);
  await new Promise(setImmediate);
  assert.equal(saved.enabled_models.antigravity.length, 0);
  assert.ok(saved.disabled_models.antigravity.includes('gemini-3.5-flash'));
  assert.equal(saved.default_model, null);
  row = find(render(), (node) => node.props?.onToggle);
  assert.equal(row.props.enabled, false);
  row.props.onToggle(row.props.id, true);
  await new Promise(setImmediate);
  assert.equal(saved.enabled_models.antigravity.length, 3);
  assert.equal(saved.disabled_models.antigravity.length, 0);
});


test('agent launch shows a spinner through folder validation and startup and prevents double launches', async () => {
  let state = { selected: 'a', machines: [{ id: 'a', owned: true, online: true }], snapshots: {} };
  let resolveFolder, resolveLaunch, calls = 0;
  let mocks = machineMock(state);
  mocks['../machines/client'].machineHostRequest = () => new Promise((resolve) => { resolveFolder = resolve; });
  let view = harness('../shared/src/components/GroupAgentRow.tsx', mocks);
  let props = { mode: 'start', onRunAgent: () => { calls++; return new Promise((resolve) => { resolveLaunch = resolve; }); } };
  let render = () => view.render(view.exports.GroupAgentRow, props);
  let selection = { provider: 'shell', modelId: null, effort: null };
  let launch = selector(render()).props.onChange(selection);
  assert.ok(find(render(), (node) => node.type === 'ActivityIndicator'));
  assert.equal(selector(render()).props.disabled, true);
  await selector(render()).props.onChange(selection);
  resolveFolder({ path: '/home/user' });
  await new Promise(setImmediate);
  assert.equal(calls, 1);
  assert.ok(find(render(), (node) => node.type === 'ActivityIndicator'));
  resolveLaunch();
  await launch;
  assert.equal(find(render(), (node) => node.type === 'ActivityIndicator'), undefined);
  assert.equal(selector(render()).props.disabled, false);
});

test('the add agent sheet animates its panel separately from its stationary backdrop', () => {
  let view = harness('../shared/src/components/PopupMenu.tsx', {
    'react-native': {
      Platform: { OS: 'ios' }, StyleSheet: { create: (value) => value, absoluteFill: { position: 'absolute' } },
      Animated: { Value: function() { this.interpolate = (value) => value; }, View: 'AnimatedView' },
      useWindowDimensions: () => ({ width: 390, height: 844 }),
      ...Object.fromEntries(['View', 'Text', 'ScrollView', 'TouchableOpacity', 'Pressable', 'Modal', 'SafeAreaView'].map((name) => [name, name])),
    },
  });
  let tree = view.render(view.exports.PopupMenu, { presentation: 'bottom-sheet', items: [], onClose: () => {} });
  assert.equal(tree.type, 'Modal');
  assert.equal(tree.props.animationType, 'none');
  let backdrop = find(tree, (node) => node.type === 'AnimatedView' && node.props.pointerEvents === 'none');
  assert.equal(backdrop.props.style.at(-1).transform, undefined);
  let sheet = find(tree, (node) => node.type === 'AnimatedView' && node !== backdrop);
  assert.equal(sheet.props.style.at(-1).transform[0].translateY.outputRange[1], 0);
});

test('saved group Tabs and Jobs segments keep the group and launch control visible', () => {
  let processes = [{ pane_id: 'p', machine_id: 'remote', cwd: groupA.work_dir, provider: 'codex' }];
  let tabs = derivedGroups({ detectedProcesses: processes });
  assert.equal(tabs.items[0].tabsToggle.tabCount, 1);
  assert.equal(tabs.items[0].tabsToggle.view, 'tabs');
  let jobs = derivedGroups({ detectedProcesses: processes }, { groupTabView: { 'saved:group-a': 'jobs' } });
  assert.equal(jobs.items[0].tabsToggle.view, 'jobs');
  assert.equal(jobs.items[0].tabsToggle.jobCount, 0);
  assert.ok(jobs.items.some((item) => item.kind === 'group-agent'));
  assert.ok(!jobs.items.some((item) => item.kind === 'process'));
});


test('Hermes choices follow host detection and explicit configuration', () => {
  let { exports: models } = harness('../shared/src/util/agentModels.ts');
  assert.equal(models.buildModelOptions(['hermes'], {}).length, 0);
  let detected = models.buildModelOptions(['hermes'], {}, { hermes: [['provider/model', 'Configured model']] });
  assert.equal(detected[0].modelId, 'provider/model');
  assert.equal(detected[0].label, 'Configured model');
  let defaults = models.buildModelOptions(['hermes'], {}, { hermes: [] });
  assert.equal(defaults[0].modelId, null);
  assert.equal(defaults[0].provider, 'hermes');
  assert.equal(models.buildModelOptions(['hermes'], { hermes: [] }, { hermes: [['provider/model', 'Configured model']] }).length, 0);
});

test('Hermes approval buttons show labels and keep exact remote answer values', () => {
  let sent;
  let options = [{ number: 'hermes-option:2', label: 'Allow this session' }];
  let view = harness('../shared/src/components/JobDetailView/Options.tsx', { '../components/JobKindIcon': { kindForJob: () => 'hermes' } });
  let tree = view.render(view.exports.OptionButtons, { options, onSend: (value) => { sent = value; } });
  assert.ok(find(tree, (node) => node.props?.children === 'Allow this session'));
  find(tree, (node) => typeof node.props?.onPress === 'function').props.onPress();
  assert.equal(sent, 'hermes-option:2');
});

test('Hermes quick approval excludes clarification and permanent permission', () => {
  let { exports: jobs } = harness('../shared/src/util/jobs.ts', { '../components/JobKindIcon': { kindForJob: () => 'hermes' } });
  let q = { input_mode: 'command', options: [
    { number: 'hermes-option:1', label: 'Allow once' },
    { number: 'hermes-option:2', label: 'Allow for this session' },
    { number: 'hermes-option:3', label: 'Always allow' },
  ] };
  assert.equal(jobs.findYesOption(q), 'hermes-option:2');
  assert.equal(jobs.findYesOption({ ...q, options: [q.options[2]] }), null);
  assert.equal(jobs.findYesOption({ ...q, options: [{ number: 'hermes-option:1', label: 'Blue' }, { number: 'hermes-option:3', label: 'Type something' }] }), null);
  assert.equal(jobs.questionOptionLabel({ number: '/approve request-1 once', label: 'Allow once' }), 'Allow once');
});


test('a full hosted machine blocks the picker and launch and shows a dismissible alert', async () => {
  let state = { selected: 'hosted', machines: [{ id: 'hosted', online: true, owned: true, hosted: {} }], snapshots: {} };
  let mock = machineMock(state), requests = 0, launches = 0;
  mock['../machines/client'].checkAgentCapacity = async () => { throw new Error('Both agent slots are in use. Stop an agent to add another.'); };
  mock['../machines/client'].machineRequest = async () => { requests++; };
  let view = harness('../shared/src/components/GroupAgentRow.tsx', mock);
  let props = { onRunAgent: () => { launches++; } };
  let render = () => view.render(view.exports.GroupAgentRow, props);
  let picker = selector(render());
  assert.equal(await picker.props.onOpen(), false);
  assert.equal(requests, 0);
  let alert = find(render(), node => node.props?.message?.startsWith('Both agent slots'));
  assert.ok(alert);
  alert.props.onClose();
  assert.equal(find(render(), node => node.props?.message), undefined);
  await picker.props.onChange({ provider: 'codex', modelId: 'gpt-6.1-sol', effort: 'medium' });
  assert.equal(launches, 0);
  assert.ok(find(render(), node => node.props?.message?.startsWith('Both agent slots')));
});

test('current Claude releases join a stale detected catalog and respect removals', () => {
  let { exports: models } = harness('../shared/src/util/agentModels.ts');
  let detected = { claude: [['claude-opus-5', 'Claude Opus 5']] };
  let options = models.buildModelOptions(['claude'], {}, detected);
  for (let id of ['claude-fable-5-1', 'claude-opus-5-5', 'claude-sonnet-5-5']) {
    assert.ok(options.some(option => option.modelId === id), id);
  }
  options = models.buildModelOptions(['claude'], { claude: ['claude-opus-5'] }, detected, { claude: ['claude-opus-5-5'] });
  assert.equal(options.some(option => option.modelId === 'claude-opus-5-5'), false);
  assert.equal(models.buildModelOptions(['claude'], { claude: [] }, detected).length, 0);
});


test('daily recommendations change unconfigured menus while retaining every configurable model', () => {
  let view = harness('../shared/src/util/agentModels.ts');
  let store = view.load(path.resolve(__dirname, '../shared/src/util/modelCatalog.ts'));
  let providers = {};
  for (let provider of ['codex', 'claude', 'opencode', 'antigravity', 'hermes']) {
    let ids = provider === 'codex' ? ['gpt-7-sol', 'gpt-7-terra', 'gpt-7-luna', 'gpt-6-astra'] : [provider + '-model'];
    providers[provider] = { models: ids.map((id) => [id, id]), recommended: provider === 'hermes' ? [] : ids.slice(0, 3), updated_at: '2026-11-08T00:00:00Z' };
  }
  let catalog = { version: 1, updated_at: '2026-11-08T00:00:00Z', providers };
  assert.equal(store.installModelCatalog(catalog), true);
  let detected = view.exports.hostModelCatalog();
  assert.equal(detected.codex.length, 4);
  assert.deepEqual(Array.from(view.exports.buildModelOptions(['codex'], {}, detected), (option) => option.modelId), ['gpt-7-sol', 'gpt-7-terra', 'gpt-7-luna']);
  assert.deepEqual(Array.from(view.exports.buildModelOptions(['codex'], { codex: ['custom', 'gpt-6-astra'] }, detected), (option) => option.modelId).sort(), ['custom', 'gpt-6-astra']);
  assert.equal(view.exports.buildModelOptions(['codex'], { codex: [] }, detected).length, 0);
  assert.equal(view.exports.buildModelOptions(['codex'], {}, detected, { codex: ['gpt-7-sol'] }).some((option) => option.modelId === 'gpt-7-sol'), false);
  assert.equal(store.installModelCatalog({ ...catalog, updated_at: '2026-11-01T00:00:00Z' }), false);
  assert.equal(store.installModelCatalog({ ...catalog, providers: { ...providers, codex: { ...providers.codex, recommended: ['unknown-id'] } } }), false);
  assert.equal(store.getModelCatalog(), catalog);
});

test('returning to daily recommendations clears only that provider selection and its pinned default', async () => {
  let manager = managerFixture();
  find(manager.render(), (node) => node.type === 'Pressable' && node.props?.children?.props?.children === 'Use recommended models').props.onPress();
  await new Promise(setImmediate);
  assert.equal(manager.state.agentModels.enabled_models.codex, undefined);
  assert.equal(manager.state.agentModels.default_model, null);
  assert.deepEqual(Array.from(manager.state.agentModels.enabled_models.claude), ['claude-custom']);
  assert.equal(manager.row('gpt-6.1-sol').props.enabled, true);
  assert.equal(manager.row('gpt-6.1-terra').props.enabled, true);
  assert.equal(manager.row('gpt-6-luna').props.enabled, true);
});

test('a picked folder becomes the default for later agents on that machine', async () => {
  let state = { selected: 'a', jobGroups: { g: { machine_id: 'a', work_dir: '/Users/me/group' } }, machines: ['a', 'b'].map((id) => ({ id, name: id, owned: true, online: true })),
    snapshots: { a: { detected_processes: { processes: [{ cwd: '/Users/me/old', last_user_message_at: 1 }, { cwd: '/Users/me/new', last_user_message_at: 2 }] } } } };
  let choice = { current: {}, recent: {}, onChange: (machine, path) => { choice.current[machine] = path; choice.recent[machine] = [path, ...(choice.recent[machine] ?? [])]; } };
  let launched;
  let view = harness('../shared/src/components/GroupAgentRow.tsx', machineMock(state));
  let props = { mode: 'start', workDir: '~', folderChoice: choice, onRunAgent: (...args) => { launched = args; } };
  let picker = () => selector(view.render(view.exports.GroupAgentRow, props));
  let launch = () => picker().props.onChange({ provider: 'shell', modelId: null, effort: null });
  let chips = picker().props.folder.picker(() => {});
  assert.deepEqual(Array.from(chips.props.options), ['~', '/Users/me/new', '/Users/me/old', '/Users/me/group']);
  chips.props.onSelect('/Users/me/new');
  await launch();
  assert.equal(launched[4], '/Users/me/new');
  let done = false;
  await picker().props.folder.editor(() => { done = true; }).props.onSave('/Users/me/typed');
  await launch();
  assert.equal(launched[4], '/Users/me/typed');
  state.selected = 'b';
  await launch();
  assert.equal(launched[5], '~', 'folders belong to one machine');
});

test('the folder editor opens from the add agent footer and returns to the models', () => {
  let view = harness('../shared/src/components/AgentSelector.tsx');
  let edit, done;
  let props = { mode: 'start', modelOptions: [{ provider: 'codex', modelId: 'custom', label: 'Custom' }], machinePicker: 'machines',
    folder: { picker: (open) => { edit = open; return 'chips'; }, editor: (close) => { done = close; return 'form'; } }, onChange: () => {} };
  let render = () => find(view.render(view.exports.AgentSelector, props), (node) => Array.isArray(node.props?.items));
  find(view.render(view.exports.AgentSelector, props), (node) => node.props?.label).props.onPress();
  return new Promise(setImmediate).then(() => {
    render(); edit();
    let popup = render();
    assert.equal(popup.props.title, 'Agent folder');
    assert.equal(popup.props.content, 'form');
    done();
    assert.equal(render().props.title, 'Add agent');
  });
});
