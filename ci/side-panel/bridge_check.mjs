// A check of the bridge scripts against a stand-in for Chromium's chrome
// object. CI runs it in the check job; on a development machine with Node:
//   node ci/side-panel/bridge_check.mjs
// It proves what the Rust tests cannot: that the scripts parse, that a
// replaced namespace has no function of Chromium's left in it, both
// calling styles, runtime.lastError, forwards, and events.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const dir = fileURLToPath(new URL('../../crates/nautilus-engine/src/bridge/js/', import.meta.url));
const read = (name) => readFileSync(dir + name, 'utf8');

function nativeEvent() {
  const fns = [];
  return {
    addListener: (fn) => fns.push(fn),
    removeListener: (fn) => fns.splice(fns.indexOf(fn), 1),
    hasListener: (fn) => fns.includes(fn),
    hasListeners: () => fns.length > 0,
    fire: (...args) => fns.map((fn) => fn(...args)),
    count: () => fns.length,
  };
}

const RELAY_CONTEXT = { contextType: 'TAB', documentUrl: 'chrome-extension://x/nautilus-bridge/relay.html', tabId: 5, incognito: false };

// `browser`: the second global Chromium 156 gives an extension context
// beside `chrome` (NativeExtensionBindingsSystem::UpdateBindingsForContext
// sets each API on both). 'alias': its namespaces are the objects `chrome`
// has before the bridge runs, as Chromium's are (one cached object per API
// and context). 'separate': objects of its own, whose functions record
// themselves as `browser.<name>.<function>`. `pinnedBrowser`: its
// properties cannot be redefined.
// The namespaces as the engine composes them (`namespaces_script` in
// bridge/mod.rs, whose `NAMESPACES` is this list): each script in a guard of
// its own, with what its failure refuses (null: every replaced namespace;
// false: nothing).
const NAMESPACES = [['core.js', null], ['tabs.js', 'tabs'], ['windows.js', 'windows'], ['runtime.js', false], ['tab_groups.js', 'tabGroups'], ['commands.js', 'commands'], ['debugger.js', false], ['side_panel.js', 'sidePanel']];
function guarded(script, refuses) {
  const refusal = refuses === false ? '' : ` if (typeof self.__nautilusRefuseNative === 'function') { self.__nautilusRefuseNative(${refuses === null ? '' : `['${refuses}']`}); }`;
  return `try {\n${script}\n} catch (e) { console.error('nautilus-bridge: ' + e);${refusal} }`;
}
const namespacesScript = () => NAMESPACES.map(([file, refuses]) => guarded(read(file), refuses)).join('\n');

// `frozen`: a namespace whose property `chrome` does not let go of and whose
// object is frozen. `sealed`: a namespace whose object is frozen under a
// property that can be redefined. `stuck`: [namespace, member], the same property holding
// an object one member of which cannot be replaced. `throwing`: a namespace
// whose property throws when read.
function world({ viaPage, prime = null, sidePanel = true, pinned = false, commands = true, tabGroups = true, contexts = null, panels = null, browser = null, pinnedBrowser = false, runtimeApart = false, debuggerApi = false, frozen = null, sealed = null, stuck = null, throwing = null, clock = null, panelsPending = false }) {
  const reached = []; // Chromium functions that were really called
  const calls = []; // what the engine was asked
  const answers = new Map(); // "ns.method" -> (args) => value | throws
  let handler = null;
  const filters = []; // the filters Chromium's own getContexts was given
  const messages = nativeEvent(); // Chromium's runtime.onMessage
  const externals = nativeEvent(); // Chromium's runtime.onMessageExternal
  const runtime = {
    onMessage: messages,
    onMessageExternal: externals,
    id: 'x',
    // Chromium's own answer: `contexts` when a test gives them (Chromium
    // applies the filter itself; this stand-in records it and does not).
    getContexts: (filter) => {
      reached.push('runtime.getContexts');
      filters.push(JSON.parse(JSON.stringify(filter)));
      return Promise.resolve(JSON.parse(JSON.stringify(contexts || [{ contextType: 'BACKGROUND', tabId: -1 }])));
    },
  };
  const chromium = (name, result) => (...args) => {
    reached.push(name);
    const callback = args.pop();
    callback(result(args));
  };
  const chrome = {
    runtime,
    tabs: {
      TAB_ID_NONE: -1,
      query: chromium('tabs.query', () => []),
      get: chromium('tabs.get', ([id]) => ({ id, index: -1, windowId: -1, active: false, url: 'https://x.example/' })),
      update: chromium('tabs.update', ([id]) => ({ id, index: -1, windowId: -1 })),
      group: chromium('tabs.group', () => 1),
      discard: chromium('tabs.discard', () => undefined),
      create: chromium('tabs.create', () => ({})),
      createSplit: chromium('tabs.createSplit', () => 1),
      sendMessage: (...args) => { reached.push('tabs.sendMessage'); return Promise.resolve(args); },
      connect: () => { reached.push('tabs.connect'); return { name: 'port' }; },
      onCreated: nativeEvent(),
      onZoomChange: nativeEvent(),
      onSelectionChanged: nativeEvent(),
    },
    windows: {
      WINDOW_ID_CURRENT: -2,
      getAll: chromium('windows.getAll', () => []),
      create: chromium('windows.create', () => ({})),
      onFocusChanged: nativeEvent(),
    },
    // Chromium's own sidePanel, none of which may be reached, with one
    // function the bridge does not name.
    sidePanel: {
      open: chromium('sidePanel.open', () => undefined),
      getOptions: chromium('sidePanel.getOptions', () => ({})),
      frobnicate: chromium('sidePanel.frobnicate', () => undefined),
      onOpened: nativeEvent(),
    },
  };
  if (!sidePanel) { delete chrome.sidePanel; }
  // Chromium's own chrome.debugger, in both calling styles. `debuggerState.fail`
  // makes the next call fail as Chromium fails one (a rejection, or
  // runtime.lastError in the callback).
  const debuggerState = { fail: null };
  if (debuggerApi) {
    const own = (name) => (...args) => {
      reached.push(name);
      const callback = typeof args[args.length - 1] === 'function' ? args.pop() : null;
      const fail = debuggerState.fail;
      debuggerState.fail = null;
      if (callback) {
        if (fail) { runtime.lastError = { message: fail }; }
        try { callback(); } finally { delete runtime.lastError; }
        return undefined;
      }
      return fail ? Promise.reject(new Error(fail)) : Promise.resolve();
    };
    chrome.debugger = { attach: own('debugger.attach'), detach: own('debugger.detach'), sendCommand: own('debugger.sendCommand'), onDetach: nativeEvent() };
  }
  if (tabGroups) {
    // Chromium's own tabGroups, none of which may be reached, with its
    // constants and one function the bridge does not name.
    chrome.tabGroups = {
      TAB_GROUP_ID_NONE: -1,
      Color: { GREY: 'grey', BLUE: 'blue', ORANGE: 'orange' },
      get: chromium('tabGroups.get', () => ({})),
      query: chromium('tabGroups.query', () => []),
      update: chromium('tabGroups.update', () => ({})),
      move: chromium('tabGroups.move', () => ({})),
      frobnicate: chromium('tabGroups.frobnicate', () => undefined),
      onCreated: nativeEvent(),
      onUpdated: nativeEvent(),
      onMoved: nativeEvent(),
      onRemoved: nativeEvent(),
      onFrobnicated: nativeEvent(),
    };
    chrome.tabs.ungroup = chromium('tabs.ungroup', () => undefined);
  }
  if (commands) {
    // Chromium's own commands, none of which may be reached, with one
    // function the bridge does not name.
    chrome.commands = {
      getAll: chromium('commands.getAll', () => []),
      frobnicate: chromium('commands.frobnicate', () => undefined),
      onCommand: nativeEvent(),
    };
  }
  if (pinned) {
    // A namespace property Chromium does not let go of.
    Object.defineProperty(chrome, 'sidePanel', { value: chrome.sidePanel, configurable: false, writable: false, enumerable: true });
  }
  let twin = null;
  if (browser) {
    twin = {};
    for (const name of Object.keys(chrome)) {
      if (name === 'runtime' && runtimeApart) { twin.runtime = { onMessage: nativeEvent(), id: 'x', getContexts: () => { reached.push('browser.runtime.getContexts'); return Promise.resolve([]); } }; continue; }
      if (browser === 'alias' || name === 'runtime') { twin[name] = chrome[name]; continue; }
      const own = {};
      for (const key of Object.keys(chrome[name])) {
        const value = chrome[name][key];
        if (typeof value === 'function') {
          own[key] = (...args) => {
            reached.push(`browser.${name}.${key}`);
            const callback = typeof args[args.length - 1] === 'function' ? args.pop() : null;
            if (callback) { callback(); return undefined; }
            return Promise.resolve();
          };
        } else if (value && typeof value.addListener === 'function') {
          own[key] = nativeEvent();
        } else {
          own[key] = value;
        }
      }
      twin[name] = own;
    }
    if (pinnedBrowser) {
      for (const name of Object.keys(twin)) {
        if (name !== 'runtime') Object.defineProperty(twin, name, { value: twin[name], configurable: false, writable: false, enumerable: true });
      }
    }
  }
  if (frozen) {
    Object.defineProperty(chrome, frozen, { value: Object.freeze(chrome[frozen]), configurable: false, writable: false, enumerable: true });
  }
  if (sealed) { Object.freeze(chrome[sealed]); }
  // Chromium's own commands object, as it is before the bridge runs.
  const ownCommands = chrome.commands;
  if (stuck) {
    const [name, member] = stuck;
    Object.defineProperty(chrome[name], member, { value: chrome[name][member], configurable: false, writable: false, enumerable: true });
    Object.defineProperty(chrome, name, { value: chrome[name], configurable: false, writable: false, enumerable: true });
  }
  if (throwing) {
    Object.defineProperty(chrome, throwing, { get() { throw new Error('this property cannot be read'); }, configurable: true, enumerable: true });
  }
  const engine = (ns, method, args) => {
    // Through JSON, as on the wire (and so the arrays are this realm's).
    calls.push(JSON.parse(JSON.stringify([ns, method, args])));
    const answer = answers.get(ns + '.' + method);
    try { return Promise.resolve(answer ? answer(args) : null); } catch (e) { return Promise.reject(e); }
  };
  const sandbox = { chrome, console: { error: (...a) => sandbox.errors.push(a.join(' ')), log() {} }, errors: [], Promise, Map, JSON, Object, Array, Error, String, setTimeout: clock ? clock.setTimeout : setTimeout, clearTimeout: clock ? clock.clearTimeout : clearTimeout };
  sandbox.self = sandbox;
  if (twin) { sandbox.browser = twin; }
  vm.createContext(sandbox);
  // Chromium's own functions of the namespaces the bridge replaces, as they
  // are before it runs.
  const natives = [];
  for (const holder of [chrome, twin]) {
    for (const name of ['tabs', 'windows', 'tabGroups', 'commands', 'sidePanel']) {
      let own = null;
      try { own = holder && holder[name]; } catch { /* a property that throws when read */ }
      for (const key of own ? Object.keys(own) : []) {
        if (typeof own[key] === 'function') natives.push(own[key]);
      }
    }
  }
  // The refusal is the first script of every bridged context.
  vm.runInContext(read('refuse.js'), sandbox);
  if (prime) { answers.set('tabs.query', () => prime); }
  // The Chromium tab ids of the extension's open side panels, as the engine
  // answers a context that asks when it starts.
  if (panels) { answers.set('bridge.panels', () => panels); }
  // The engine's answer to that question, held until the check gives it.
  let tellPanels = null;
  if (panelsPending) { answers.set('bridge.panels', () => new Promise((resolve) => { tellPanels = resolve; })); }
  if (viaPage) {
    // The page lane: the native function and the delivery function.
    sandbox.__nautilusBridgeSend = (text) => {
      const m = JSON.parse(text);
      engine(m.ns, m.method, m.args).then(
        (ok) => sandbox.__nautilusBridgeDeliver(JSON.stringify({ id: m.id, ok })),
        (e) => sandbox.__nautilusBridgeDeliver(JSON.stringify({ id: m.id, error: e.message })),
      );
    };
    vm.runInContext(read('page_transport.js'), sandbox);
    handler = (name, args) => sandbox.__nautilusBridgeDeliver(JSON.stringify({ event: name, args }));
  } else {
    sandbox.__bridgeCall = engine;
    sandbox.__bridgeOnEvent = (h) => { handler = h; };
    // The worker's marker (bridge.js): the worker primes its tab cache.
    sandbox.__nautilusTransport = { protocol: 1, portHidden: true };
  }
  vm.runInContext(namespacesScript(), sandbox);
  return { chrome, natives, ownCommands, reached, calls, answers, messages, externals, filters, debuggerState, errors: sandbox.errors, emit: (name, args) => handler(name, args), sandbox, pendingPanels: { tell: (ids) => tellPanels(ids) } };
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
// An 'eventually' wait: polls until `test` holds, for up to 5 s (Windows timers
// are coarse; no assertion here depends on how fast the poll runs).
async function until(test, secs = 5) {
  const end = Date.now() + secs * 1000;
  while (!test() && Date.now() < end) { await wait(5); }
  return test();
}
// A clock the check moves by hand: the timers a script sets in the sandbox
// run when `advance` passes their time, never on a real timer.
function fakeClock() {
  let now = 0;
  let next = 1;
  let timers = [];
  const scheduled = [];
  return {
    setTimeout(fn, ms = 0) {
      const timer = { id: next++, at: now + ms, fn };
      timers.push(timer);
      scheduled.push(ms);
      return timer.id;
    },
    clearTimeout(id) { timers = timers.filter((timer) => timer.id !== id); },
    advance(ms) {
      const end = now + ms;
      for (;;) {
        timers.sort((a, b) => a.at - b.at || a.id - b.id);
        const timer = timers[0];
        if (!timer || timer.at > end) { break; }
        timers.shift();
        now = timer.at;
        timer.fn();
      }
      now = end;
    },
    pending: () => timers.length,
    scheduled,
  };
}

for (const viaPage of [false, true]) {
  const w = world({ viaPage });
  const { chrome } = w;

  // Nothing of Chromium's is left in a replaced namespace but the two
  // functions that are meant to be.
  w.answers.set('tabs.query', () => [{ id: 7, index: 0 }]);
  assert.deepEqual(await chrome.tabs.query({}), [{ id: 7, index: 0 }]);
  await assert.rejects(chrome.tabs.createSplit([1, 2]), /tabs\.createSplit is not supported\./);
  // The engine's rejection of a group call is the promise's.
  w.answers.set('tabs.group', () => { throw new Error('No tab with id: 7.'); });
  await assert.rejects(chrome.tabs.group({ tabIds: [7] }), /No tab with id: 7\./);
  assert.equal(await chrome.tabs.discard(7), undefined);
  await chrome.tabs.create({ url: 'https://x.example/' });
  await chrome.windows.create({});
  await chrome.windows.getAll();
  assert.deepEqual(w.reached, [], 'a bridged call reached Chromium');
  assert.equal(chrome.tabs.connect(7).name, 'port');
  await chrome.tabs.sendMessage(7, 'hi');
  assert.deepEqual(w.reached, ['tabs.connect', 'tabs.sendMessage']);
  assert.equal(chrome.tabs.TAB_ID_NONE, -1);
  assert.equal(chrome.windows.WINDOW_ID_CURRENT, -2);
  assert.equal(typeof chrome.tabs.executeScript, 'undefined');
  // Chromium cannot put its own namespace back.
  assert.throws(() => Object.defineProperty(chrome, 'tabs', { value: {} }));

  // Arguments: the callback is taken off, trailing undefineds dropped.
  w.calls.length = 0;
  await chrome.tabs.reload(undefined, undefined);
  await chrome.tabs.update(7, { active: true });
  assert.deepEqual(w.calls, [['tabs', 'reload', []], ['tabs', 'update', [7, { active: true }]]]);

  // A forward calls Chromium's function and lays the strip over it.
  w.reached.length = 0;
  w.answers.set('tabs.get', () => ({ __forward: { method: 'get', args: [7], strip: { 7: { index: 3, windowId: 1, active: true } } } }));
  assert.deepEqual(await chrome.tabs.get(7), { id: 7, index: 3, windowId: 1, active: true, url: 'https://x.example/' });
  assert.deepEqual(w.reached, ['tabs.get']);

  // A forward names a method the engine never forwards: it is refused, and
  // Chromium's function of that name is not called.
  w.reached.length = 0;
  w.answers.set('tabs.get', () => ({ __forward: { method: 'group', args: [7], strip: {} } }));
  await assert.rejects(chrome.tabs.get(7), /tabs\.group is not supported\./);
  assert.deepEqual(w.reached, [], 'a forward the engine never makes reached Chromium');

  // The callback style, with runtime.lastError on failure.
  const got = await new Promise((resolve) => chrome.tabs.query({}, resolve));
  assert.deepEqual(got, [{ id: 7, index: 0 }]);
  w.answers.set('tabs.remove', () => { throw new Error('No tab with id: 9.'); });
  const seen = await new Promise((resolve) => chrome.tabs.remove(9, () => resolve(chrome.runtime.lastError && chrome.runtime.lastError.message)));
  assert.equal(seen, 'No tab with id: 9.');
  assert.equal('lastError' in chrome.runtime, false);
  await new Promise((resolve) => chrome.tabs.remove(9, resolve));
  assert.ok(w.errors.some((e) => e.includes('Unchecked runtime.lastError: No tab with id: 9.')));
  await assert.rejects(chrome.tabs.remove(9), /No tab with id: 9\./);

  // Events: announced once, delivered to listeners, filters honoured.
  w.calls.length = 0;
  const created = [];
  const listener = (tab) => created.push(tab.id);
  chrome.tabs.onCreated.addListener(listener);
  chrome.tabs.onCreated.addListener(listener);
  chrome.tabs.onCreated.addListener((tab) => created.push('second ' + tab.id));
  await tick();
  assert.deepEqual(w.calls, [['bridge', 'listen', ['tabs.onCreated']]]);
  w.emit('tabs.onCreated', [{ id: 11 }]);
  w.emit('tabs.onRemoved', [11, {}]);
  assert.deepEqual(created, [11, 'second 11']);
  assert.ok(chrome.tabs.onCreated.hasListener(listener));
  chrome.tabs.onCreated.removeListener(listener);
  assert.equal(chrome.tabs.onCreated.hasListener(listener), false);
  const focus = [];
  chrome.windows.onFocusChanged.addListener((id) => focus.push(id));
  chrome.windows.onFocusChanged.addListener((id) => focus.push('never ' + id), { windowTypes: ['popup'] });
  w.emit('windows.onFocusChanged', [-1]);
  assert.deepEqual(focus, [-1]);
  // Chromium's own events the bridge does not fire exist and stay quiet.
  chrome.tabs.onSelectionChanged.addListener(() => assert.fail('never fires'));
  assert.equal(typeof chrome.tabs.onZoomChange.fire, 'function');

  // chrome.sidePanel is replaced whole: its members are the engine's and
  // nothing of Chromium's is left in it.
  const sp = chrome.sidePanel;
  assert.ok(Object.isFrozen(sp));
  assert.deepEqual(
    Object.keys(sp).sort(),
    ['Side', 'close', 'getLayout', 'getOptions', 'getPanelBehavior', 'onClosed', 'onOpened', 'open', 'setOptions', 'setPanelBehavior']
  );
  for (const name of ['open', 'close', 'getOptions', 'setOptions', 'getPanelBehavior', 'setPanelBehavior', 'getLayout']) {
    assert.equal(typeof sp[name], 'function', name);
  }
  assert.equal(sp.Side.RIGHT, 'right');
  // Chromium cannot put its own back. When the set of extensions changes
  // it defines every API on `chrome` again, in every live context
  // (NativeExtensionBindingsSystem::UpdateBindingsForContext, a lazy data
  // property per API): a replaced namespace must refuse that, or the
  // extension is left with Chromium's own from then on.
  for (const name of ['sidePanel', 'tabs', 'windows']) {
    const ours = chrome[name];
    assert.throws(
      () => Object.defineProperty(chrome, name, { value: { chromium: true }, writable: true, enumerable: true, configurable: true }),
      TypeError,
      `Chromium could put its own chrome.${name} back`
    );
    assert.equal(chrome[name], ours, name);
  }
  // Every function asks the engine, and none reaches Chromium.
  w.calls.length = 0;
  w.reached.length = 0;
  w.answers.set('sidePanel.getOptions', () => ({ enabled: true, path: 'panel.html' }));
  w.answers.set('sidePanel.getLayout', () => ({ side: 'right' }));
  assert.equal((await sp.getOptions({ tabId: 7 })).path, 'panel.html');
  assert.equal(await sp.setOptions({ path: 'p.html', enabled: true, tabId: undefined }), undefined);
  assert.equal(await sp.setPanelBehavior({ openPanelOnActionClick: true }), undefined);
  await sp.getPanelBehavior();
  assert.equal((await sp.getLayout()).side, 'right');
  assert.equal(await sp.open({ windowId: 1 }), undefined);
  assert.equal(await sp.close({ tabId: 7 }), undefined);
  assert.deepEqual(w.calls, [
    ['sidePanel', 'getOptions', [{ tabId: 7 }]],
    ['sidePanel', 'setOptions', [{ path: 'p.html', enabled: true }]],
    ['sidePanel', 'setPanelBehavior', [{ openPanelOnActionClick: true }]],
    ['sidePanel', 'getPanelBehavior', []],
    ['sidePanel', 'getLayout', []],
    ['sidePanel', 'open', [{ windowId: 1 }]],
    ['sidePanel', 'close', [{ tabId: 7 }]],
  ]);
  assert.deepEqual(w.reached, [], 'a sidePanel call reached Chromium');
  // The engine's rejection is the promise's; a bad argument never leaves.
  w.answers.set('sidePanel.open', () => { throw new Error('No active side panel for tabId: 7'); });
  await assert.rejects(sp.open({ tabId: 7 }), /No active side panel for tabId: 7/);
  w.calls.length = 0;
  await assert.rejects(sp.open({ bogus: 1 }), /Error in invocation of sidePanel\.open: Unexpected property: 'bogus'\./);
  await assert.rejects(sp.open(), /sidePanel\.open: No matching signature\./);
  await assert.rejects(sp.setOptions({ enabled: 'yes' }), /Error at property 'enabled': Invalid type\./);
  assert.deepEqual(w.calls, []);
  // The callback style.
  w.answers.set('sidePanel.open', () => null);
  assert.equal(await new Promise((resolve) => sp.getLayout((layout) => resolve(layout.side))), 'right');
  // The two events are the core's: the first listener is announced, the
  // core's one handler dispatches them, and the tabs' events still arrive.
  w.calls.length = 0;
  const panels = [];
  sp.onOpened.addListener((info) => panels.push('opened ' + info.path));
  sp.onOpened.addListener((info) => panels.push('again ' + info.path));
  await tick();
  assert.deepEqual(w.calls, [['bridge', 'listen', ['sidePanel.onOpened']]]);
  w.emit('sidePanel.onOpened', [{ windowId: 1, path: 'panel.html' }]);
  w.emit('sidePanel.onClosed', [{ windowId: 1, path: 'panel.html' }]);
  assert.deepEqual(panels, ['opened panel.html', 'again panel.html']);
  sp.onClosed.addListener((info) => panels.push('closed ' + info.path));
  await tick();
  assert.deepEqual(w.calls[1], ['bridge', 'listen', ['sidePanel.onClosed']]);
  w.emit('sidePanel.onClosed', [{ windowId: 1, path: 'panel.html' }]);
  assert.equal(panels[2], 'closed panel.html');
  w.emit('tabs.onCreated', [{ id: 12 }]);
  assert.deepEqual(created.slice(-1), ['second 12'], 'the side panel script took the event handler');

  // runtime.getContexts: the engine is asked for its open panels at the
  // moment of the call, before Chromium is asked for every context; then
  // the engine gets the filter with Chromium's answer and with the panels
  // it named, so the answer is of the moment the call was made.
  w.calls.length = 0;
  w.reached.length = 0;
  w.answers.set('runtime.openPanels', () => [{ view: 20, page: 'panel.html', windowId: 1 }]);
  w.answers.set('runtime.getContexts', ([filter, originals, panels]) => originals.concat(panels.map((p) => ({ contextType: 'SIDE_PANEL', windowId: p.windowId }))));
  const asking = chrome.runtime.getContexts({ contextTypes: ['SIDE_PANEL'] });
  assert.deepEqual(w.calls, [['runtime', 'openPanels', []]], 'the engine was not asked for its panels as getContexts was called');
  const contexts = await asking;
  assert.deepEqual(contexts.map((c) => c.contextType), ['BACKGROUND', 'SIDE_PANEL']);
  assert.deepEqual(w.reached, ['runtime.getContexts']);
  assert.deepEqual(w.calls, [
    ['runtime', 'openPanels', []],
    ['runtime', 'getContexts', [{ contextTypes: ['SIDE_PANEL'] }, [{ contextType: 'BACKGROUND', tabId: -1 }], [{ view: 20, page: 'panel.html', windowId: 1 }]]],
  ]);
  assert.throws(() => chrome.runtime.getContexts('all'), /runtime\.getContexts: No matching signature\./);
  w.reached.length = 0;
  // An extension asks for its contexts, opens its panel, and then reads the
  // answer to learn whether a panel was open: the answer must not show the
  // panel it opened after it asked. The engine stand-in here opens the panel
  // between the two requests, and answers the second as the engine does:
  // from the panels the first one named, or, for a script that names none,
  // from the panels open when the second arrives.
  {
    const e = world({ viaPage });
    const open = [];
    e.answers.set('runtime.openPanels', () => open.slice());
    e.answers.set('sidePanel.open', () => { open.push({ view: 20, page: 'panel.html', windowId: 1 }); return null; });
    e.answers.set('runtime.getContexts', ([filter, originals, panels]) =>
      originals.concat((Array.isArray(panels) ? panels : open).map((p) => ({ contextType: 'SIDE_PANEL', windowId: p.windowId }))));
    const asked = e.chrome.runtime.getContexts({});
    const opening = e.chrome.sidePanel.open({ windowId: 1 });
    assert.deepEqual((await asked).map((c) => c.contextType), ['BACKGROUND'], 'getContexts shows a panel opened after it was called');
    await opening;
    // Asked again, it shows the panel.
    assert.deepEqual((await e.chrome.runtime.getContexts({})).map((c) => c.contextType), ['BACKGROUND', 'SIDE_PANEL']);
    // An engine that refuses the first question is not asked the second:
    // the answer is Chromium's own.
    e.answers.set('runtime.openPanels', () => { throw new Error('the extension is not bridged.'); });
    e.calls.length = 0;
    assert.deepEqual((await e.chrome.runtime.getContexts({})).map((c) => c.contextType), ['BACKGROUND']);
    assert.deepEqual(e.calls.map(([ns, method]) => method), ['openPanels']);
  }

  // Tab groups: what an extension calls when it opens its side panel, with
  // its argument shapes. Every call asks the engine and none reaches
  // Chromium, whose tabs.group ends the browser process on these tabs.
  w.calls.length = 0;
  w.reached.length = 0;
  const grey = { id: 7, collapsed: false, color: 'grey', title: 'Claude', windowId: 1, shared: false };
  w.answers.set('tabs.group', () => 7);
  w.answers.set('tabs.ungroup', () => null);
  w.answers.set('tabGroups.update', () => grey);
  w.answers.set('tabGroups.get', () => grey);
  w.answers.set('tabGroups.query', () => [grey]);
  w.answers.set('tabGroups.move', () => { throw new Error('tabGroups.move is not supported.'); });
  assert.equal(await chrome.tabs.group({ tabIds: [7], createProperties: { windowId: 1 } }), 7);
  assert.deepEqual(await chrome.tabGroups.update(7, { title: 'Claude', color: chrome.tabGroups.Color.ORANGE, collapsed: false }), grey);
  assert.deepEqual(await chrome.tabGroups.get(7), grey);
  assert.deepEqual(await chrome.tabGroups.query({}), [grey]);
  assert.equal(await chrome.tabs.group({ tabIds: 7, groupId: 7 }), 7);
  assert.equal(await chrome.tabs.ungroup([7]), undefined);
  assert.deepEqual(await new Promise((resolve) => chrome.tabGroups.get(7, resolve)), grey);
  await assert.rejects(chrome.tabGroups.move(7, { index: 0 }), /tabGroups\.move is not supported\./);
  await assert.rejects(chrome.tabGroups.frobnicate(), /tabGroups\.frobnicate is not supported\./);
  assert.deepEqual(w.calls, [
    ['tabs', 'group', [{ tabIds: [7], createProperties: { windowId: 1 } }]],
    ['tabGroups', 'update', [7, { title: 'Claude', color: 'orange', collapsed: false }]],
    ['tabGroups', 'get', [7]],
    ['tabGroups', 'query', [{}]],
    ['tabs', 'group', [{ tabIds: 7, groupId: 7 }]],
    ['tabs', 'ungroup', [[7]]],
    ['tabGroups', 'get', [7]],
    ['tabGroups', 'move', [7, { index: 0 }]],
  ]);
  assert.deepEqual(w.reached, [], 'a tab group call reached Chromium');
  // The constants an extension reads are Chromium's, copied.
  assert.equal(chrome.tabGroups.TAB_GROUP_ID_NONE, -1);
  assert.equal(chrome.tabGroups.Color.ORANGE, 'orange');
  assert.equal(chrome.tabGroups.Color.GREY, 'grey');
  // The group events are the engine's; one Chromium has and the engine
  // does not fire exists and stays quiet.
  w.calls.length = 0;
  const groups = [];
  chrome.tabGroups.onCreated.addListener((group) => groups.push('created ' + group.id));
  chrome.tabGroups.onUpdated.addListener((group) => groups.push('updated ' + group.title));
  chrome.tabGroups.onRemoved.addListener((group) => groups.push('removed ' + group.id));
  chrome.tabGroups.onMoved.addListener(() => assert.fail('never fires'));
  chrome.tabGroups.onFrobnicated.addListener(() => assert.fail('never fires'));
  await tick();
  assert.deepEqual(w.calls, [
    ['bridge', 'listen', ['tabGroups.onCreated']],
    ['bridge', 'listen', ['tabGroups.onUpdated']],
    ['bridge', 'listen', ['tabGroups.onRemoved']],
    ['bridge', 'listen', ['tabGroups.onMoved']],
  ]);
  w.emit('tabGroups.onCreated', [grey]);
  w.emit('tabGroups.onUpdated', [grey]);
  w.emit('tabGroups.onRemoved', [grey]);
  assert.deepEqual(groups, ['created 7', 'updated Claude', 'removed 7']);
  assert.throws(() => Object.defineProperty(chrome, 'tabGroups', { value: { chromium: true }, writable: true, enumerable: true, configurable: true }), TypeError);
  // An extension without the "tabGroups" permission has no chrome.tabGroups,
  // and its tabs.group is the engine's all the same.
  {
    const bare = world({ viaPage, tabGroups: false });
    assert.equal(bare.chrome.tabGroups, undefined);
    bare.answers.set('tabs.group', () => 9);
    assert.equal(await bare.chrome.tabs.group({ tabIds: [7] }), 9);
    assert.deepEqual(bare.reached, []);
  }

  // chrome.commands is replaced whole: getAll is the engine's, and
  // onCommand is announced once and fired by the engine with the command
  // and the tab.
  w.calls.length = 0;
  w.reached.length = 0;
  w.answers.set('commands.getAll', () => [{ name: 'toggle-side-panel', description: 'Toggle', shortcut: '\u2318E' }]);
  assert.deepEqual(await chrome.commands.getAll(), [{ name: 'toggle-side-panel', description: 'Toggle', shortcut: '\u2318E' }]);
  assert.equal((await new Promise((resolve) => chrome.commands.getAll(resolve))).length, 1);
  await assert.rejects(chrome.commands.frobnicate(), /commands\.frobnicate is not supported\./);
  const pressed = [];
  chrome.commands.onCommand.addListener((command, tab) => pressed.push([command, tab && tab.id]));
  chrome.commands.onCommand.addListener((command) => pressed.push('second ' + command));
  await tick();
  assert.deepEqual(w.calls, [['commands', 'getAll', []], ['commands', 'getAll', []], ['bridge', 'listen', ['commands.onCommand']]]);
  w.emit('commands.onCommand', ['toggle-side-panel', { id: 7, index: 0, windowId: 1 }]);
  assert.deepEqual(pressed, [['toggle-side-panel', 7], 'second toggle-side-panel']);
  assert.deepEqual(w.reached, [], 'a commands call reached Chromium');
  // commands is not pinned (docs/upstream-issues.md, C19): the property is
  // left as Chromium made it, and the object is Chromium's own with its
  // members replaced in place. So Chromium's update of the context's APIs,
  // which walks them by name and stops at the first one it cannot define,
  // does not stop at `commands`: it defines the property again, answering
  // the context's one cached object, and the members are still the bridge's.
  assert.equal(chrome.commands, w.ownCommands, 'chrome.commands is not Chromium\'s own object');
  assert.equal(Object.getOwnPropertyDescriptor(chrome, 'commands').configurable, true, 'chrome.commands is pinned');
  assert.ok(w.sandbox.__nautilusBridge.installed.includes('commands'));
  Object.defineProperty(chrome, 'commands', { value: w.ownCommands, writable: true, enumerable: true, configurable: true });
  w.calls.length = 0;
  assert.equal((await chrome.commands.getAll()).length, 1);
  assert.deepEqual(w.calls, [['commands', 'getAll', []]]);
  w.emit('commands.onCommand', ['toggle-side-panel', { id: 9, index: 0, windowId: 1 }]);
  assert.deepEqual(pressed.slice(-2), [['toggle-side-panel', 9], 'second toggle-side-panel'], 'onCommand is not the bridge\'s after an update');
  assert.deepEqual(w.reached, [], 'a commands call reached Chromium after an update');
  // No member can be put back.
  for (const key of ['getAll', 'frobnicate', 'onCommand']) {
    assert.throws(() => Object.defineProperty(chrome.commands, key, { value: () => {}, writable: true, enumerable: true, configurable: true }), TypeError, key);
  }
  // Where Chromium's object does not let its members go (frozen), the
  // replacement is pinned as the other namespaces are, so that onCommand is
  // the bridge's either way: a shortcut the browser took from the page must
  // reach a listener.
  {
    const s = world({ viaPage, sealed: 'commands', browser: 'alias' });
    const heard = [];
    s.sandbox.chrome.commands.onCommand.addListener((command) => heard.push(command));
    await tick();
    assert.ok(s.calls.some(([ns, method, args]) => ns === 'bridge' && method === 'listen' && args[0] === 'commands.onCommand'));
    s.emit('commands.onCommand', ['probe', { id: 1 }]);
    assert.deepEqual(heard, ['probe']);
    await s.sandbox.browser.commands.getAll();
    assert.deepEqual(s.reached, []);
    assert.equal(s.sandbox.browser.commands, s.sandbox.chrome.commands);
    assert.equal(Object.getOwnPropertyDescriptor(s.sandbox.chrome, 'commands').configurable, false);
  }
  // An extension that declares no commands has no chrome.commands.
  assert.equal(world({ viaPage, commands: false }).chrome.commands, undefined);

  // An extension without the "sidePanel" permission has no chrome.sidePanel.
  assert.equal(world({ viaPage, sidePanel: false }).chrome.sidePanel, undefined);
  // Nor anything else of the side panel's: nothing named sidePanel is
  // installed, and runtime.getContexts is Chromium's own answer, asked with
  // the caller's filter, less the bridge's relay page. The engine is never
  // asked, so the call costs what it cost before the bridge.
  {
    const all = [{ contextType: 'BACKGROUND', tabId: -1, incognito: false }, RELAY_CONTEXT, { contextType: 'OFFSCREEN_DOCUMENT', documentUrl: 'chrome-extension://x/offscreen.html', tabId: -1, incognito: false }];
    const bare = world({ viaPage, sidePanel: false, contexts: all });
    assert.equal(bare.sandbox.__nautilusBridge.installed.indexOf('sidePanel'), -1, 'sidePanel is announced without the permission');
    bare.answers.set('runtime.getContexts', () => assert.fail('the engine was asked'));
    bare.calls.length = 0;
    const got = await bare.chrome.runtime.getContexts({ contextTypes: ['OFFSCREEN_DOCUMENT'] });
    assert.deepEqual(bare.filters, [{ contextTypes: ['OFFSCREEN_DOCUMENT'] }], 'Chromium was not given the caller\'s filter');
    assert.deepEqual(got.map((c) => c.contextType), ['BACKGROUND', 'OFFSCREEN_DOCUMENT'], 'the relay page is left out, and nothing else');
    assert.equal((await new Promise((resolve) => bare.chrome.runtime.getContexts({}, resolve))).length, 2);
    assert.ok(!bare.calls.some(([ns, method]) => ns === 'runtime' || ns === 'sidePanel'), 'getContexts called the bridge without the permission');
  }
  // With the permission the engine is asked, and an engine that rejects, or
  // does not answer within a short bound, is not waited for: the answer is
  // then Chromium's own, less the relay page, with the filter applied here.
  {
    const all = [{ contextType: 'BACKGROUND', tabId: -1, incognito: false }, RELAY_CONTEXT, { contextType: 'OFFSCREEN_DOCUMENT', documentUrl: 'chrome-extension://x/offscreen.html', tabId: -1, incognito: false }, { contextType: 'TAB', documentUrl: 'chrome-extension://x/page.html', tabId: 8, incognito: false }];
    const refused = world({ viaPage, contexts: all });
    refused.answers.set('runtime.getContexts', () => { throw new Error('the extension is not bridged.'); });
    assert.deepEqual((await refused.chrome.runtime.getContexts({})).map((c) => c.contextType), ['BACKGROUND', 'OFFSCREEN_DOCUMENT', 'TAB']);
    assert.deepEqual((await refused.chrome.runtime.getContexts({ contextTypes: ['TAB'] })).map((c) => c.documentUrl), ['chrome-extension://x/page.html']);
    assert.deepEqual(await refused.chrome.runtime.getContexts({ tabIds: [8], incognito: true }), []);
    assert.deepEqual((await refused.chrome.runtime.getContexts({ documentUrls: ['chrome-extension://x/offscreen.html'], incognito: false })).length, 1);
    const silent = world({ viaPage, contexts: all });
    silent.answers.set('runtime.getContexts', () => new Promise(() => {}));
    const started = Date.now();
    const late = await silent.chrome.runtime.getContexts({ contextTypes: ['OFFSCREEN_DOCUMENT'] });
    assert.ok(Date.now() - started < 2000, 'getContexts waited for an engine that does not answer');
    assert.deepEqual(late.map((c) => c.documentUrl), ['chrome-extension://x/offscreen.html']);
    assert.ok(silent.calls.some(([ns, method]) => ns === 'runtime' && method === 'getContexts'), 'the engine was not asked');
  }
  // Where Chromium does not let go of the property, its own object is
  // filled with the engine's members, and what the bridge does not name rejects.
  {
    const p = world({ viaPage, pinned: true });
    p.answers.set('sidePanel.getLayout', () => ({ side: 'right' }));
    assert.equal((await p.chrome.sidePanel.getLayout()).side, 'right');
    await p.chrome.sidePanel.open({ windowId: 1 });
    await assert.rejects(p.chrome.sidePanel.frobnicate(), /sidePanel\.frobnicate is not supported\./);
    assert.deepEqual(p.reached, [], 'a pinned sidePanel reached Chromium');
    assert.throws(() => { 'use strict'; p.chrome.sidePanel.open = () => {}; });
  }

  // runtime.onMessage: a message from a tab is delivered at once, synchronously.
  // The strip's fields come from this context's cache: a message from a tab the
  // cache does not hold carries the tab as Chromium gave it, and asks the engine
  // for the tab's strip; the next message from that tab carries the strip's fields.
  w.answers.set('tabs.stripOf', ([id]) => (id === 7 ? { index: 3, windowId: 1, groupId: -1, active: true } : null));
  const senders = [];
  chrome.runtime.onMessage.addListener((message, sender, respond) => { senders.push(sender.tab && sender.tab.windowId); if (message === 'ask') { respond('answer'); } });
  assert.equal(w.messages.count(), 1);
  const responses = [];
  // A listener that answers at once does not keep the channel open.
  assert.deepEqual(w.messages.fire('ask', { tab: { id: 7, windowId: -1 } }, (v) => responses.push(v)), [false]);
  assert.deepEqual(senders, [-1], 'a tab the cache does not hold is given as Chromium gave it');
  assert.deepEqual(responses, ['answer']);
  await tick(); await tick();
  assert.deepEqual(w.messages.fire('ask', { tab: { id: 7, windowId: -1 } }, (v) => responses.push(v)), [false]);
  assert.deepEqual(senders, [-1, 1], 'the next message from the tab carries its strip');
  assert.deepEqual(responses, ['answer', 'answer']);
  // Nobody here answers: the channel is not held (it closes as Chromium closes
  // it), so this context cannot send the sender an undefined that beats an
  // answer from another context (a popup, an offscreen document) that comes later.
  assert.deepEqual(w.messages.fire('other', { tab: { id: 8, windowId: -1 } }, (v) => responses.push(['closed', v])), [false], 'a silent listener held the channel open');
  await tick(); await tick();
  assert.deepEqual(responses, ['answer', 'answer'], 'a silent listener answered the sender');
  // No tab: straight through, synchronously.
  assert.deepEqual(w.messages.fire('ask', {}, (v) => responses.push(v)), [false]);
  assert.equal(responses[2], 'answer');
  // A worker's cache is primed from the tabs it lists: a tab it lists carries
  // its strip from its first message.
  const primed = world({ viaPage: false, prime: [{ id: 9, index: 2, windowId: 4, groupId: -1, active: false, highlighted: false, selected: false, pinned: false }] });
  const primedSenders = [];
  primed.chrome.runtime.onMessage.addListener((message, sender) => { primedSenders.push([sender.tab.index, sender.tab.windowId]); });
  await tick(); await tick();
  primed.messages.fire('hello', { tab: { id: 9, windowId: -1, index: -1 } }, () => {});
  assert.deepEqual(primedSenders, [[2, 4]], 'a primed tab was not given its strip');
  // A tab opened after the prime is learnt from the engine's tabs.onCreated,
  // so its first message carries its strip too; onReplaced moves the entry to
  // the tab's new id, and onRemoved lets it go. The worker listens for these
  // itself, unseen by the extension's own listeners.
  assert.equal(primed.chrome.tabs.onCreated.hasListeners(), false, 'the cache\'s listener is visible to the extension');
  assert.ok(primed.calls.some(([ns, method, args]) => ns === 'bridge' && method === 'listen' && args[0] === 'tabs.onCreated'), 'the worker does not ask for tabs.onCreated');
  primed.emit('tabs.onCreated', [{ id: 11, index: 5, windowId: 4, groupId: -1, active: true, highlighted: true, selected: true, pinned: false }]);
  primed.messages.fire('hello', { tab: { id: 11, windowId: -1, index: -1 } }, () => {});
  assert.deepEqual(primedSenders.at(-1), [5, 4], 'a tab created after the prime was not given its strip on its first message');
  primed.emit('tabs.onCreated', [{ id: 12, index: 6, windowId: 4 }]);
  primed.emit('tabs.onReplaced', [2000000012, 12]);
  primed.messages.fire('hello', { tab: { id: 2000000012, windowId: -1, index: -1 } }, () => {});
  assert.deepEqual(primedSenders.at(-1), [6, 4], 'a replaced tab lost its strip');
  primed.emit('tabs.onRemoved', [11, { windowId: 4, isWindowClosing: false }]);
  primed.messages.fire('hello', { tab: { id: 11, windowId: -1, index: -1 } }, () => {});
  assert.deepEqual(primedSenders.at(-1), [-1, -1], 'a removed tab kept its strip');
  // A page does not listen for them (its calls wait for its own report).
  const paged = world({ viaPage: true });
  paged.chrome.runtime.onMessage.addListener(() => {});
  await tick();
  assert.ok(!paged.calls.some(([ns, method, args]) => ns === 'bridge' && method === 'listen' && String(args[0]).indexOf('tabs.') === 0), 'a page asked for tab events for its cache');
  // A side panel's page is no tab. Chromium takes the panel's browser for a
  // tab and names it as sender.tab; the engine tells this context the ids
  // of its extension's panels (asked at the start, told when one opens, and
  // marked in the answer about an id it was not told), and a message from
  // one arrives without a tab, as in Chrome. Nothing is guessed from an id
  // being unknown: a content script's tab keeps its sender.tab whether or
  // not this context has learnt its strip yet.
  {
    const s = world({ viaPage, panels: [50] });
    s.answers.set('tabs.stripOf', ([id]) => (id === 7 ? { index: 3, windowId: 1, groupId: -1, active: true } : id === 52 ? { panel: true } : null));
    const seen = [];
    s.chrome.runtime.onMessage.addListener((message, sender) => { seen.push('tab' in sender ? Object.assign({}, sender.tab) : 'none'); });
    assert.ok(s.calls.some(([ns, method]) => ns === 'bridge' && method === 'panels'), 'the context did not ask for the panels\' ids');
    assert.ok(s.calls.some(([ns, method, args]) => ns === 'bridge' && method === 'listen' && args[0] === 'bridge.panels'), 'the context does not listen for the panels\' ids');
    await tick(); await tick();
    const from = (id) => s.messages.fire('hi', { id: 'x', url: 'chrome-extension://x/panel.html', tab: { id, index: -1, windowId: -1 } }, () => {});
    from(50);
    assert.equal(seen.at(-1), 'none', 'a panel\'s message arrived with a sender.tab');
    // A content script's tab the cache has not learnt: it has its tab, as
    // Chromium gave it; and with the strip's fields from the next message.
    from(7);
    assert.deepEqual(seen.at(-1), { id: 7, index: -1, windowId: -1 }, 'a tab the cache does not hold lost its sender.tab');
    await tick(); await tick();
    from(7);
    assert.deepEqual(seen.at(-1), { id: 7, index: 3, windowId: 1, groupId: -1, active: true }, 'a content script\'s tab lost its strip');
    // A tab the engine knows nothing of keeps its tab, however often it writes.
    from(8); await tick(); await tick(); from(8);
    assert.deepEqual(seen.at(-1), { id: 8, index: -1, windowId: -1 });
    // A panel that opens later: the engine says so (every id, each time).
    from(51);
    assert.equal(seen.at(-1).id, 51, 'an id nobody named was taken for a panel');
    s.emit('bridge.panels', [[50, 51]]);
    from(51);
    assert.equal(seen.at(-1), 'none', 'a panel the engine named kept its sender.tab');
    from(50);
    assert.equal(seen.at(-1), 'none');
    // A panel this context was never told of: its first message has the
    // tab (the race that remains), the answer about its strip marks it,
    // and the next message has none.
    from(52);
    assert.equal(seen.at(-1).id, 52);
    await tick(); await tick();
    from(52);
    assert.equal(seen.at(-1), 'none', 'the mark in the strip\'s answer was not taken');
    // Where the sender's tab cannot be deleted, the listener gets a copy without it.
    const stuck = { id: 'x', url: 'chrome-extension://x/panel.html' };
    Object.defineProperty(stuck, 'tab', { value: { id: 50 }, enumerable: true, configurable: false });
    s.messages.fire('hi', stuck, () => {});
    assert.equal(seen.at(-1), 'none', 'a sender whose tab cannot be deleted kept it');
    // An extension without a side panel asks nothing of this.
    const bare = world({ viaPage, sidePanel: false });
    bare.chrome.runtime.onMessage.addListener(() => {});
    await tick();
    assert.ok(!bare.calls.some(([ns, method, args]) => ns === 'bridge' && (method === 'panels' || (method === 'listen' && args[0] === 'bridge.panels'))), 'an extension without a side panel asked for panel ids');
  }
  // runtime.onMessageExternal: a message from a web page (the manifest's
  // externally_connectable) or from another extension. A web page framed in
  // a side panel's page is in the panel's browser, so Chromium names the
  // panel as its sender.tab; in Chrome such a sender has no tab, and an
  // extension tells its own panel's frame from a tab by exactly that. The
  // sending end is a web page, which the bridge is not in and cannot hold,
  // so the receiving end decides. A worker holds a message whose tab id it
  // cannot place until the engine has answered about that id, for HOLD_MS at
  // most, and the messages of one tab are delivered in the order they came.
  // An extension page holds only until it has been told its panels: from then
  // on a tab it does not know is no panel, and its message goes at once. The
  // time is the test's own (fakeClock): nothing here waits on a real timer.
  {
    // runtime.js: RECEIVER_WAIT_MS (3 s) and HELLO_MS (2 s).
    const HOLD_MS = 3000 + 2000;
    const clock = fakeClock();
    const s = world({ viaPage, panels: [50], clock, prime: viaPage ? null : [{ id: 9, index: 2, windowId: 4, groupId: -1, active: false, highlighted: false, selected: false, pinned: false }] });
    const never = new Promise(() => {});
    let release54 = null;
    s.answers.set('tabs.stripOf', ([id]) => (id === 7 ? { index: 3, windowId: 1, groupId: -1, active: true } : id === 52 || id === 53 ? { panel: true } : id === 60 ? never : id === 54 ? new Promise((resolve) => { release54 = resolve; }) : null));
    const seen = [];
    // The 'later' listener answers when the check says so: its answer is
    // released by the check, after the message is seen delivered.
    let answerLater = null;
    const listener = (message, sender, respond) => {
      seen.push([message, 'tab' in sender ? Object.assign({}, sender.tab) : 'none', sender.origin]);
      if (message === 'ask') { respond('answer'); }
      if (message === 'later') { answerLater = () => respond('late answer'); return true; }
      return undefined;
    };
    const external = s.chrome.runtime.onMessageExternal;
    assert.notEqual(external, s.externals, 'runtime.onMessageExternal is Chromium\'s own event');
    assert.equal(s.externals.count(), 0, 'Chromium was given a listener before the extension added one');
    external.addListener(listener);
    external.addListener(listener);
    assert.equal(s.externals.count(), 1, 'one listener of the bridge\'s is registered with Chromium');
    assert.ok(external.hasListener(listener) && external.hasListeners());
    assert.ok(s.sandbox.__nautilusBridge.installed.includes('runtime.onMessageExternal'));
    await tick(); await tick();
    const answers = [];
    const from = (id, message = 'ask') => s.externals.fire(message, id === null ? { origin: 'https://web.example' } : { origin: 'https://web.example', url: 'https://web.example/framed', frameId: 8, tab: { id, index: -1, windowId: -1 } }, (v) => answers.push([message, v]));
    // A panel this context was told of: at once, without a tab.
    assert.deepEqual(from(50), [false], 'a known panel\'s external message was held');
    assert.deepEqual(seen.at(-1), ['ask', 'none', 'https://web.example'], 'a web page framed in a known panel arrived with a sender.tab');
    assert.deepEqual(answers.at(-1), ['ask', 'answer']);
    // No tab at all (another extension's worker): straight through.
    assert.deepEqual(from(null), [false]);
    assert.deepEqual(seen.at(-1), ['ask', 'none', 'https://web.example']);
    // A tab this context has learnt the strip of: at once, with the strip.
    if (!viaPage) {
      assert.deepEqual(from(9), [false]);
      assert.deepEqual(seen.at(-1)[1], { id: 9, index: 2, windowId: 4, groupId: -1, active: false, highlighted: false, selected: false, pinned: false });
    }
    if (!viaPage) {
      // A worker: a panel it was not told of is held, the channel kept, and
      // delivered without a tab once the engine has marked the id.
      const before = seen.length;
      const told = answers.length;
      assert.deepEqual(from(52), [true], 'an unknown sender tab was not held with the channel open');
      assert.equal(seen.length, before, 'an unknown sender tab was delivered before the engine answered');
      await tick(); await tick(); await tick();
      assert.deepEqual(seen.slice(before), [['ask', 'none', 'https://web.example']], 'the first external message from a panel the worker had not been told of arrived with a sender.tab');
      assert.deepEqual(answers.slice(told), [['ask', 'answer']], 'the held message\'s answer did not reach the sender exactly once');
      assert.deepEqual(from(52), [false]);
      assert.equal(seen.at(-1)[1], 'none');
      // A listener that answers later keeps the channel through the hold, and
      // nothing is sent in its place meanwhile. The message is seen delivered
      // before the check releases its answer.
      const mark = answers.length;
      assert.deepEqual(from(53, 'later'), [true]);
      await tick(); await tick(); await tick();
      assert.equal(seen.at(-1)[0], 'later', 'the later message was not delivered by the time the check looks');
      assert.equal(seen.at(-1)[1], 'none');
      assert.equal(answers.length, mark, 'a held message whose listener keeps the channel was answered early');
      answerLater();
      assert.deepEqual(answers.slice(mark), [['later', 'late answer']]);
      // A tab this context has not learnt: held, then delivered with its tab
      // and the strip's fields, from its first message.
      assert.deepEqual(from(7), [true]);
      await tick(); await tick(); await tick();
      assert.deepEqual(seen.at(-1)[1], { id: 7, index: 3, windowId: 1, groupId: -1, active: true }, 'a tab\'s first external message lacks its strip');
      assert.deepEqual(from(7), [false], 'a tab the context has learnt was held again');
      // Messages of one tab keep their order while the first is held: the
      // second waits behind it, and both arrive in the order sent, with the
      // strip the engine gave.
      const order = seen.length;
      assert.deepEqual(from(54, 'first'), [true]);
      assert.deepEqual(from(54, 'second'), [true], 'a message behind a held one for the same tab was not held');
      assert.equal(seen.length, order, 'a message for a tab with a held message was delivered ahead of it');
      release54({ index: 4, windowId: 1, groupId: -1, active: false });
      await tick(); await tick(); await tick();
      assert.deepEqual(seen.slice(order).map((entry) => entry[0]), ['first', 'second'], 'the messages of one tab were not delivered in the order sent');
      assert.deepEqual(seen.at(-1)[1], { id: 54, index: 4, windowId: 1, groupId: -1, active: false });
      // A tab the engine knows nothing of: held, then delivered as Chromium
      // gave it. Nobody answers 'quiet': the channel this worker held open is
      // closed with one empty answer, since nothing else would close it.
      const quiet = answers.length;
      assert.deepEqual(from(8, 'quiet'), [true]);
      await tick(); await tick(); await tick();
      assert.deepEqual(seen.at(-1), ['quiet', { id: 8, index: -1, windowId: -1 }, 'https://web.example']);
      assert.deepEqual(answers.slice(quiet), [['quiet', undefined]], 'a held message nobody answers left its channel open');
    } else {
      // An extension page told its panels: an unknown tab is no panel, so
      // its message goes at once, with its tab as Chromium gave it, and a
      // listener that keeps no channel keeps none.
      assert.deepEqual(from(52), [false], 'a page held a message from a tab it had been told is no panel');
      assert.deepEqual(seen.at(-1)[1], { id: 52, index: -1, windowId: -1 });
      assert.deepEqual(from(53, 'later'), [true]);
      assert.equal(seen.at(-1)[0], 'later');
      answerLater();
      assert.deepEqual(answers.at(-1), ['later', 'late answer']);
      const pageQuiet = answers.length;
      assert.deepEqual(from(8, 'quiet'), [false], 'a page kept the channel of a message no listener of it keeps');
      assert.deepEqual(answers.slice(pageQuiet), [], 'a page answered a message on another context\'s behalf');
    }
    // A worker's bound: a message whose engine never answers is delivered
    // at the bound, as Chromium gave it, and that is logged. Nothing before.
    if (!viaPage) {
      const waited = seen.length;
      const errors = s.errors.length;
      assert.deepEqual(from(60), [true]);
      clock.advance(HOLD_MS - 1); await tick(); await tick();
      assert.equal(seen.length, waited, 'the hold let go before its bound');
      clock.advance(1); await tick(); await tick();
      assert.deepEqual(seen.slice(waited), [['ask', { id: 60, index: -1, windowId: -1 }, 'https://web.example']], 'a message held for an engine that never answers was not delivered at the bound');
      assert.ok(s.errors.slice(errors).some((line) => line.includes('held external message was delivered at its bound')), 'the delivery at the bound was not logged');
    }
    // An extension page told its panels holds nothing: the bound is for the
    // page only before it has been told, which the next case checks.
    if (viaPage) {
      // A page not yet told its panels holds a message until it is told, and
      // answers nothing of its own while it holds it (another context's
      // answer must reach the sender).
      const w = world({ viaPage, clock, panelsPending: true });
      w.answers.set('tabs.stripOf', () => null);
      const told = [];
      w.chrome.runtime.onMessageExternal.addListener((message, sender) => { told.push([message, 'tab' in sender]); });
      await tick();
      assert.deepEqual(w.externals.fire('ask', { origin: 'https://web.example', tab: { id: 52, index: -1, windowId: -1 } }, () => {}), [true], 'a page not yet told its panels did not hold a tab it does not know');
      assert.equal(told.length, 0, 'a page not yet told its panels delivered a message it had not been told of');
      w.pendingPanels.tell([]);
      await tick(); await tick(); await tick();
      assert.deepEqual(told, [['ask', true]], 'the held message was not delivered once the page was told its panels');
    }
    // removeListener lets go of Chromium's event.
    external.removeListener(listener);
    assert.equal(s.externals.count(), 0, 'removeListener left a listener with Chromium');
    assert.equal(external.hasListeners(), false);
    // An extension that cannot have a side panel holds nothing: its senders
    // are tabs, delivered at once as onMessage delivers them, for a worker and
    // for a page alike.
    const bare = world({ viaPage, sidePanel: false });
    bare.answers.set('tabs.stripOf', ([id]) => (id === 7 ? { index: 3, windowId: 1 } : null));
    const plain = [];
    bare.chrome.runtime.onMessageExternal.addListener((message, sender, respond) => { plain.push(sender.tab && sender.tab.windowId); respond('answer'); });
    await tick(); await tick();
    assert.deepEqual(bare.externals.fire('ask', { tab: { id: 7, windowId: -1 } }, () => {}), [false], 'an extension without a side panel held an external message');
    assert.deepEqual(plain, [-1]);
    await tick(); await tick();
    bare.externals.fire('ask', { tab: { id: 7, windowId: -1 } }, () => {});
    assert.deepEqual(plain, [-1, 1], 'the next external message from the tab lacks its strip');
  }
  // An asynchronous listener keeps the channel.
  chrome.runtime.onMessage.addListener((message) => (message === 'later' ? Promise.resolve('promised') : undefined));
  assert.deepEqual(w.messages.fire('later', {}, (v) => responses.push(v)), [true]);
  await tick();
  assert.equal(responses.at(-1), 'promised');
}
// `browser`, the second global of an extension context in Chromium 156:
// every namespace the bridge replaces on `chrome` is the same object on
// `browser`, pinned the same way, so no call through `browser` reaches
// Chromium's own tabs, windows, tabGroups, commands or sidePanel.
const REPLACED = ['tabs', 'windows', 'tabGroups', 'commands', 'sidePanel'];
for (const viaPage of [false, true]) {
  for (const kind of ['alias', 'separate']) {
    const w = world({ viaPage, browser: kind });
    const { chrome } = w;
    const browser = w.sandbox.browser;
    const where = `${viaPage ? 'page' : 'worker'}, ${kind}`;
    for (const name of REPLACED) {
      assert.equal(browser[name], chrome[name], `browser.${name} is not chrome.${name} (${where})`);
      const d = Object.getOwnPropertyDescriptor(browser, name);
      if (name === 'commands') {
        // Not pinned on either global: Chromium's own object, one for
        // both, with its members replaced.
        assert.equal(browser.commands, w.ownCommands, `browser.commands is not Chromium's own object (${where})`);
        assert.equal(d.configurable, true, `browser.commands is pinned (${where})`);
        assert.equal(Object.getOwnPropertyDescriptor(chrome, 'commands').configurable, true, `chrome.commands is pinned (${where})`);
        continue;
      }
      assert.deepEqual([d.configurable, d.writable, d.enumerable], [false, false, true], `browser.${name} is not pinned (${where})`);
      // Chromium cannot put its own back on `browser` either.
      assert.throws(
        () => Object.defineProperty(browser, name, { value: { chromium: true }, writable: true, enumerable: true, configurable: true }),
        TypeError,
        `Chromium could put its own browser.${name} back (${where})`
      );
      assert.equal(browser[name], chrome[name]);
    }
    // What the bridge wraps of runtime is wrapped for both.
    assert.equal(browser.runtime, chrome.runtime);
    assert.equal(browser.runtime.getContexts, chrome.runtime.getContexts);
    assert.equal(browser.runtime.onMessage, chrome.runtime.onMessage);
    assert.equal(browser.runtime.onMessageExternal, chrome.runtime.onMessageExternal);
    assert.notEqual(chrome.runtime.onMessageExternal, w.externals, `runtime.onMessageExternal is not wrapped (${where})`);
    // A call through `browser` is the engine's to answer.
    await tick();
    w.calls.length = 0;
    w.reached.length = 0;
    w.answers.set('tabs.query', () => [{ id: 7, index: 0 }]);
    assert.deepEqual(await browser.tabs.query({}), [{ id: 7, index: 0 }]);
    assert.deepEqual(w.calls, [['tabs', 'query', [{}]]]);
    w.answers.set('tabs.group', () => 3);
    assert.equal(await browser.tabs.group({ tabIds: [7] }), 3);
    await browser.tabs.create({ url: 'https://x.example/' });
    await browser.tabs.discard(7);
    await browser.windows.create({});
    await browser.windows.getAll();
    await browser.tabGroups.query({});
    await browser.tabGroups.update(1, { title: 'x' });
    await browser.commands.getAll();
    await browser.sidePanel.open({ windowId: 1 });
    await browser.sidePanel.getOptions({});
    await assert.rejects(browser.tabs.createSplit([1, 2]), /tabs\.createSplit is not supported\./);
    await assert.rejects(browser.tabGroups.frobnicate(), /tabGroups\.frobnicate is not supported\./);
    await assert.rejects(browser.commands.frobnicate(), /commands\.frobnicate is not supported\./);
    assert.equal(browser.sidePanel.frobnicate, undefined);
    assert.deepEqual(w.reached, [], `a call through browser reached Chromium (${where})`);
    // An event's listener added through `browser` is the engine's to call.
    const created = [];
    browser.tabs.onCreated.addListener((tab) => created.push(tab.id));
    w.emit('tabs.onCreated', [{ id: 12 }]);
    assert.deepEqual(created, [12]);
  }

  // A `browser` whose properties cannot be redefined keeps its own objects,
  // with every member replaced: nothing of Chromium's stays callable.
  for (const kind of ['alias', 'separate']) {
    const w = world({ viaPage, browser: kind, pinnedBrowser: true });
    const browser = w.sandbox.browser;
    await tick();
    w.calls.length = 0;
    w.reached.length = 0;
    w.answers.set('tabs.query', () => [{ id: 7, index: 0 }]);
    assert.deepEqual(await browser.tabs.query({}), [{ id: 7, index: 0 }]);
    assert.deepEqual(w.calls, [['tabs', 'query', [{}]]]);
    await browser.tabs.group({ tabIds: [7] });
    await browser.tabs.create({});
    await browser.windows.create({});
    await browser.tabGroups.update(1, { title: 'x' });
    await browser.commands.getAll();
    await browser.sidePanel.open({ windowId: 1 });
    await assert.rejects(Promise.resolve().then(() => browser.tabs.createSplit([1, 2])), /tabs\.createSplit is not supported\./);
    await assert.rejects(Promise.resolve().then(() => browser.sidePanel.frobnicate()), /sidePanel\.frobnicate is not supported\./);
    await assert.rejects(Promise.resolve().then(() => browser.tabGroups.frobnicate()), /tabGroups\.frobnicate is not supported\./);
    assert.deepEqual(w.reached, [], `a pinned browser's call reached Chromium (${viaPage ? 'page' : 'worker'}, ${kind})`);
    for (const name of REPLACED) {
      for (const key of Object.keys(browser[name])) {
        const d = Object.getOwnPropertyDescriptor(browser[name], key);
        if (typeof d.value === 'function') assert.equal(d.configurable, false, `browser.${name}.${key} could be put back`);
      }
    }
  }

  // An extension without a namespace gains none on `browser` either.
  {
    const bare = world({ viaPage, browser: 'alias', tabGroups: false, commands: false, sidePanel: false });
    for (const name of ['tabGroups', 'commands', 'sidePanel']) {
      assert.equal(bare.sandbox.browser[name], undefined, name);
      assert.equal(bare.chrome[name], undefined, name);
    }
    assert.equal(bare.sandbox.browser.tabs, bare.chrome.tabs);
  }

  // A context with no `browser` gains none.
  {
    const plain = world({ viaPage });
    assert.equal('browser' in plain.sandbox, false);
    assert.equal(plain.sandbox.browser, undefined);
  }

  // A `browser.runtime` that is another object than `chrome.runtime` (not
  // what Chromium 156 gives) is made the same one, so the bridge's
  // getContexts and onMessage are the only ones; and a `browser.debugger`
  // likewise, so the wrapped attach and detach are.
  {
    const w = world({ viaPage, browser: 'alias', runtimeApart: true });
    assert.equal(w.sandbox.browser.runtime, w.chrome.runtime);
    assert.ok(w.errors.some((e) => e.includes('browser.runtime is not chrome.runtime')));
    const d = world({ viaPage, browser: 'separate', debuggerApi: true });
    assert.equal(d.sandbox.browser.debugger, d.chrome.debugger);
    assert.equal(d.sandbox.browser.debugger.attach, d.chrome.debugger.attach);
    assert.ok(d.errors.some((e) => e.includes('browser.debugger is not chrome.debugger')));
  }
}
// One namespace whose install fails does not leave the others Chromium's
// (the reviewer's setup: `chrome.tabGroups` a property that cannot be
// redefined, holding a frozen object). The namespaces before and after it
// are the bridge's on both globals, and the one that failed is refused on
// both: no function of Chromium's own tabGroups, commands or sidePanel is
// callable through `chrome` or through `browser`.
const REFUSED = /is not supported in this (page|worker)\./;
for (const viaPage of [false, true]) {
  const where = viaPage ? 'page' : 'worker';
  {
    const w = world({ viaPage, browser: 'alias', frozen: 'tabGroups' });
    await tick();
    w.calls.length = 0;
    w.reached.length = 0;
    w.answers.set('tabs.query', () => [{ id: 7 }]);
    for (const api of [w.sandbox.chrome, w.sandbox.browser]) {
      assert.deepEqual(await api.tabs.query({}), [{ id: 7 }]);
      for (const call of [
        () => api.tabGroups.update(1, { title: 'x' }),
        () => api.tabGroups.get(1),
        () => api.tabGroups.query({}),
        () => api.tabGroups.move(1, { index: 0 }),
        () => api.tabGroups.frobnicate(),
      ]) {
        await assert.rejects(Promise.resolve().then(call), REFUSED, `a tabGroups whose install failed is not refused (${where})`);
      }
      // A refused namespace's events take listeners and never fire, so the
      // extension's first evaluation does not throw on them.
      api.tabGroups.onCreated.addListener(() => assert.fail('never fires'));
      assert.equal(api.tabGroups.onCreated.hasListeners(), false);
      await api.tabs.group({ tabIds: [7] });
      await api.windows.getAll();
      await api.commands.getAll();
      await assert.rejects(Promise.resolve().then(() => api.commands.frobnicate()), /commands\.frobnicate is not supported\./);
      api.commands.onCommand.addListener(() => {});
      await api.sidePanel.open({ windowId: 1 });
      assert.equal(api.sidePanel.frobnicate, undefined);
    }
    assert.deepEqual(w.reached, [], `a namespace after the one that failed is Chromium's (${where})`);
    for (const method of ['getAll']) assert.ok(w.calls.some(([ns, m]) => ns === 'commands' && m === method), 'commands is not the bridge\'s');
    assert.ok(w.calls.some(([ns, m]) => ns === 'sidePanel' && m === 'open'), 'sidePanel is not the bridge\'s');
    for (const name of ['tabs', 'windows', 'commands', 'sidePanel']) {
      assert.equal(w.sandbox.browser[name], w.sandbox.chrome[name], name);
    }
    assert.ok(w.errors.some((e) => e.includes('tabGroups')), 'the failed install is not logged');
    assert.equal(w.sandbox.__nautilusBridge.installed.includes('tabGroups'), false);
  }
  {
    // An object left half replaced: one member cannot be replaced, the
    // others were. Nothing of Chromium's stays callable in it.
    const w = world({ viaPage, browser: 'alias', stuck: ['tabGroups', 'update'] });
    await tick();
    w.reached.length = 0;
    for (const api of [w.sandbox.chrome, w.sandbox.browser]) {
      for (const call of [
        () => api.tabGroups.update(1, { title: 'x' }),
        () => api.tabGroups.get(1),
        () => api.tabGroups.query({}),
        () => api.tabGroups.move(1, { index: 0 }),
        () => api.tabGroups.frobnicate(),
      ]) {
        await assert.rejects(Promise.resolve().then(call), REFUSED, `a half-replaced tabGroups is not refused (${where})`);
      }
      await api.commands.getAll();
      await api.sidePanel.open({ windowId: 1 });
    }
    assert.deepEqual(w.reached, [], `a half-replaced namespace left a function of Chromium's callable (${where})`);
  }
  {
    // A namespace script that throws outside `pin` (the property throws when
    // read): that namespace is refused and the ones after it are installed.
    const w = world({ viaPage, browser: 'alias', throwing: 'commands' });
    await tick();
    w.calls.length = 0;
    w.reached.length = 0;
    for (const api of [w.sandbox.chrome, w.sandbox.browser]) {
      await assert.rejects(Promise.resolve().then(() => api.commands.getAll()), REFUSED, `a commands whose script threw is not refused (${where})`);
      await api.tabGroups.query({});
      await api.sidePanel.open({ windowId: 1 });
    }
    assert.deepEqual(w.reached, [], `a namespace after a script that threw is Chromium's (${where})`);
    assert.ok(w.calls.some(([ns, m]) => ns === 'sidePanel' && m === 'open'));
  }
}
// Nothing of Chromium's own tabs, windows, tabGroups, commands or sidePanel
// can be had through `__nautilusBridge`, which every script of a bridged
// context can read: Chromium's bound tabs.group ends the browser process.
// Every value reachable from it through own properties (objects, functions
// and their properties, prototypes included) is looked at: none is one of
// Chromium's functions, and none of the functions found inside it reaches
// Chromium when called.
function reachableFrom(start, depth) {
  const found = [];
  const seen = new Set();
  const walk = (value, path, left) => {
    if (!value || (typeof value !== 'object' && typeof value !== 'function') || seen.has(value)) return;
    seen.add(value);
    found.push({ path, value });
    if (left === 0) return;
    for (const key of Reflect.ownKeys(value)) {
      let member;
      try { member = value[key]; } catch { continue; }
      walk(member, `${path}.${String(key)}`, left - 1);
    }
  };
  walk(start, '__nautilusBridge', depth);
  return found;
}
for (const viaPage of [false, true]) {
  for (const twin of [null, 'alias', 'separate']) {
    const where = `${viaPage ? 'page' : 'worker'}, ${twin || 'no browser'}`;
    const w = world({ viaPage, browser: twin, debuggerApi: true });
    await tick();
    const bridge = w.sandbox.__nautilusBridge;
    assert.ok(bridge, 'the bridge is not there');
    assert.ok(w.natives.length > 20, 'the stand-in has no functions to look for');
    const found = reachableFrom(bridge, 5);
    for (const { path, value } of found) {
      assert.ok(!w.natives.includes(value), `${path} is a function of Chromium's (${where})`);
    }
    assert.equal(found.some(({ path }) => /\.native(\.|$)/.test(path)), false, `Chromium's namespaces are reachable (${where})`);
    // A bound copy is not the function itself: every function inside an
    // object of the bridge's is called, and none reaches Chromium. (The
    // bridge's own top-level functions are left out here; `define` is
    // tried below.)
    w.reached.length = 0;
    for (const { path, value } of found) {
      if (typeof value !== 'function' || path.split('.').length < 3 || path.includes('.prototype')) continue;
      try { await Promise.resolve(value(() => {})).catch(() => {}); } catch { /* it threw: it was called */ }
    }
    assert.deepEqual(w.reached, [], `a function inside __nautilusBridge reached Chromium (${where})`);
    // `define`, called again by an extension with every function named
    // as Chromium's own: what it finds to bind is the bridge's.
    const everything = { direct: ['group', 'ungroup', 'query', 'create', 'update', 'get', 'getAll', 'move', 'open', 'getOptions', 'frobnicate', 'createSplit'] };
    for (const name of ['tabs', 'windows', 'tabGroups', 'commands', 'sidePanel']) {
      try { if (typeof bridge.define === 'function') bridge.define(name, everything); } catch { /* refused */ }
      try { if (typeof bridge.defineInPlace === 'function') bridge.defineInPlace(name, everything); } catch { /* refused */ }
      try { if (typeof bridge.pin === 'function') bridge.pin(name, {}); } catch { /* refused */ }
    }
    for (const api of [w.sandbox.chrome, w.sandbox.browser].filter(Boolean)) {
      for (const name of ['tabs', 'windows', 'tabGroups', 'commands', 'sidePanel']) {
        for (const key of Object.keys(api[name] || {})) {
          if (typeof api[name][key] !== 'function' || ['sendMessage', 'connect'].includes(key)) continue;
          try { await Promise.resolve(api[name][key]({})).catch(() => {}); } catch { /* it threw */ }
        }
      }
    }
    assert.deepEqual(w.reached, [], `a namespace defined again reached Chromium (${where})`);
  }
}
{
  // The one function of Chromium's the page's report needs (its own tab)
  // is handed over once: page_report.js takes it, and nothing is left on
  // the bridge's object afterwards.
  const p = pageContext({});
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 433, windowId: 1 });
  p.mutate();
  await tick(); await tick();
  assert.deepEqual(p.reports, [{ tab: 433 }]);
  const found = reachableFrom(p.sandbox.__nautilusBridge, 5);
  assert.equal(found.some(({ path }) => /native|takeCurrentTab/.test(path)), false, 'the page\'s bridge still hands out a function of Chromium\'s');
  for (const { path, value } of found) {
    if (typeof value !== 'function' || path.includes('.prototype') || /\.(define|pin|call|tap)$/.test(path)) continue;
    try { await Promise.resolve(value()).catch(() => {}); } catch { /* it threw */ }
  }
  assert.deepEqual(p.reached, [], 'a function of the page\'s bridge reached Chromium');
}
// chrome.debugger in an extension page (debugger.js): an attach and a
// detach are reported to the engine after Chromium made them, the caller's
// own call resolves only once the engine has answered (it has shown the tab
// by then), and a report never fails the call. In a worker the transport
// has made the same wrap, and this script does nothing.
for (const twin of [null, 'alias']) {
  const w = world({ viaPage: true, debuggerApi: true, browser: twin });
  const api = w.chrome.debugger;
  assert.ok(w.sandbox.__nautilusBridge.installed.includes('debugger.reports'));
  if (twin) {
    // `browser.debugger` is the same object, so the wrap is its too.
    assert.equal(w.sandbox.browser.debugger, api);
    assert.equal(w.sandbox.browser.debugger.attach, api.attach);
  }
  await tick();
  w.calls.length = 0;
  w.reached.length = 0;
  // The promise style, by tab id: the engine's answer is waited for.
  let shown = false;
  w.answers.set('debugger.attached', () => new Promise((resolve) => setTimeout(() => { shown = true; resolve(null); }, 20)));
  await api.attach({ tabId: 7 }, '1.3');
  assert.equal(shown, true, 'attach resolved before the engine had shown the tab');
  assert.deepEqual(w.reached, ['debugger.attach']);
  assert.deepEqual(w.calls, [['debugger', 'attached', [7]]]);
  // The callback style, by target id.
  w.calls.length = 0;
  shown = false;
  await new Promise((resolve) => api.attach({ targetId: 'T1' }, '1.3', resolve));
  assert.equal(shown, true);
  assert.deepEqual(w.calls, [['debugger', 'attached', [{ targetId: 'T1' }]]]);
  // A detach, both styles.
  w.calls.length = 0;
  await api.detach({ tabId: 7 });
  await new Promise((resolve) => api.detach({ targetId: 'T1' }, resolve));
  assert.deepEqual(w.calls, [['debugger', 'detached', [7]], ['debugger', 'detached', [{ targetId: 'T1' }]]]);
  // A call Chromium refuses is not reported, in either style.
  w.calls.length = 0;
  w.debuggerState.fail = 'Another debugger is already attached to the tab with id: 7.';
  await assert.rejects(api.attach({ tabId: 7 }, '1.3'), /Another debugger/);
  w.debuggerState.fail = 'Another debugger is already attached to the tab with id: 7.';
  const seen = await new Promise((resolve) => api.attach({ tabId: 7 }, '1.3', () => resolve(w.chrome.runtime.lastError && w.chrome.runtime.lastError.message)));
  assert.match(seen, /Another debugger/);
  assert.deepEqual(w.calls, []);
  // A target that is no tab and no DevTools target is not reported.
  await api.attach({ extensionId: 'x' }, '1.3');
  assert.deepEqual(w.calls, []);
  // A report the engine refuses does not fail the page's own call.
  w.answers.set('debugger.attached', () => { throw new Error('the extension is not bridged.'); });
  await api.attach({ tabId: 8 }, '1.3');
  assert.deepEqual(w.calls, [['debugger', 'attached', [8]]]);
  // A detach Chromium makes itself (the tab closed) is reported.
  w.calls.length = 0;
  api.onDetach.fire({ tabId: 8 }, 'target_closed');
  await tick();
  assert.deepEqual(w.calls, [['debugger', 'detached', [8]]]);
  // sendCommand is Chromium's own, untouched.
  w.reached.length = 0;
  await api.sendCommand({ tabId: 8 }, 'Runtime.evaluate', {});
  assert.deepEqual(w.reached, ['debugger.sendCommand']);
  // The bridge's own onDetach listener is not the extension's to see: an
  // extension that asks whether anybody listens is told of its own
  // listeners only, as with the transport's onConnect listener.
  assert.equal(api.onDetach.count(), 1, 'the bridge does not listen for detaches');
  assert.equal(api.onDetach.hasListeners(), false, 'the bridge\'s onDetach listener shows in hasListeners()');
  const mine = [];
  const listener = (source, reason) => mine.push([source.tabId, reason]);
  assert.equal(api.onDetach.hasListener(listener), false);
  api.onDetach.addListener(listener);
  assert.equal(api.onDetach.hasListeners(), true);
  assert.equal(api.onDetach.hasListener(listener), true);
  w.calls.length = 0;
  api.onDetach.fire({ tabId: 9 }, 'canceled_by_user');
  await tick();
  assert.deepEqual(mine, [[9, 'canceled_by_user']], 'the extension\'s listener was not called');
  assert.deepEqual(w.calls, [['debugger', 'detached', [9]]], 'the bridge stopped reporting detaches');
  api.onDetach.removeListener(listener);
  assert.equal(api.onDetach.hasListeners(), false, 'hasListeners() counts the bridge\'s listener once the extension\'s is gone');
  assert.equal(api.onDetach.hasListener(listener), false);
  assert.equal(api.onDetach.count(), 1, 'removing the extension\'s listener removed the bridge\'s');
}
{
  // The worker's transport listens for detaches too (bridge.js), and hides
  // its listener the same way.
  const w = workerWorld();
  w.pages.push(listeningRelay(w.served));
  const onDetach = nativeEvent();
  const own = () => Promise.resolve();
  const sandbox = { chrome: { runtime: w.runtime, debugger: { attach: own, detach: own, onDetach } }, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout, clearTimeout };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  assert.equal(onDetach.count(), 1, 'the worker\'s transport does not listen for detaches');
  assert.equal(onDetach.hasListeners(), false, 'the transport\'s onDetach listener shows in hasListeners()');
  const listener = () => {};
  onDetach.addListener(listener);
  assert.equal(onDetach.hasListeners(), true);
  assert.equal(onDetach.hasListener(listener), true);
  onDetach.removeListener(listener);
  assert.equal(onDetach.hasListeners(), false);
  assert.equal(onDetach.count(), 1);
  // A detach Chromium makes is still reported by the transport, and an
  // attach and a detach the extension makes are reported under the names
  // the engine takes them by (`Bridge::worker_call`).
  onDetach.fire({ tabId: 9 }, 'target_closed');
  await until(() => w.served.length === 1);
  assert.deepEqual(w.served, ['debugger.detached']);
  await sandbox.chrome.debugger.attach({ tabId: 7 }, '1.3');
  await sandbox.chrome.debugger.detach({ tabId: 7 });
  assert.deepEqual(w.served, ['debugger.detached', 'debugger.attached', 'debugger.detached']);
}
{
  // A worker: bridge.js has wrapped chrome.debugger over its own port, and
  // this script leaves it alone.
  const w = world({ viaPage: false, debuggerApi: true });
  await tick();
  w.calls.length = 0;
  assert.equal(w.sandbox.__nautilusBridge.installed.includes('debugger.reports'), false);
  await w.chrome.debugger.attach({ tabId: 7 }, '1.3');
  assert.deepEqual(w.calls, []);
  // A page of an extension without the debugger permission gains nothing.
  const bare = world({ viaPage: true });
  assert.equal(bare.chrome.debugger, undefined);
  assert.equal(bare.sandbox.__nautilusBridge.installed.includes('debugger.reports'), false);
}
// An extension page's context, as pages.rs composes it: the transport when
// the context is created, the namespaces (page_defer.js around them) at the
// first change of the document. Chromium's `chrome` appears between the two,
// as the render process measures it, so it is set at the change. The
// observer is a stand-in that delivers only while it is connected.
function pageContext({ bindingsAtChange = true, hasDocument = true, answers = true, browser = false, sidePanel = false, clock = null }) {
  const observers = [];
  const messages = []; // what Chromium's own runtime.sendMessage was given
  const rawMessages = []; // the same, unchanged (undefined kept, the callback left out)
  const messageState = { fail: null };
  const errors = [];
  const sent = [];
  const reports = []; // the tab ids the page reported
  const events = []; // 'report' and 'call', in the order they reached the browser
  const reached = []; // Chromium's own functions that were really called
  const chrome = {
    runtime: {
      id: 'abcdefghijklmnopabcdefghijklmnop',
      onConnect: nativeEvent(),
      onMessage: nativeEvent(),
      // Chromium's own, in both calling styles: it answers with what it was
      // sent, or fails as Chromium fails a message (`messageState.fail`).
      sendMessage(...args) {
        const callback = typeof args[args.length - 1] === 'function' ? args.pop() : null;
        messages.push(JSON.parse(JSON.stringify(args)));
        rawMessages.push(args.slice());
        const fail = messageState.fail;
        messageState.fail = null;
        if (callback) {
          if (fail) chrome.runtime.lastError = { message: fail };
          try { callback(fail ? undefined : { heard: args[0] }); } finally { delete chrome.runtime.lastError; }
          return undefined;
        }
        return fail ? Promise.reject(new Error(fail)) : Promise.resolve({ heard: args[0] });
      },
      connect() { return { name: '', onMessage: nativeEvent(), onDisconnect: nativeEvent(), postMessage() {} }; },
    },
    tabs: {
      TAB_ID_NONE: -1,
      query(...args) {
        reached.push('tabs.query');
        const callback = typeof args[args.length - 1] === 'function' ? args.pop() : null;
        if (callback) callback([]);
        return Promise.resolve([]);
      },
      sendMessage() {},
      connect() {},
      onCreated: nativeEvent(),
    },
    windows: { WINDOW_ID_CURRENT: -2 },
  };
  if (sidePanel) chrome.sidePanel = { open() {}, onOpened: nativeEvent() };
  const nativeSendMessage = chrome.runtime.sendMessage;
  const sandbox = {
    console: { error: (...a) => errors.push(a.map(String).join(' ')), log() {} },
    Promise, Map, Set, JSON, Object, Array, Error, String, Math, Date, setTimeout: clock ? clock.setTimeout : setTimeout, clearTimeout: clock ? clock.clearTimeout : clearTimeout,
    // The browser answers each call (an empty answer) unless `answers` is false,
    // so a call nobody waits for is never refused by its bound.
    __nautilusBridgeSend: (text) => {
      const message = JSON.parse(text);
      sent.push(message);
      events.push('call');
      if (answers) { setTimeout(() => sandbox.__nautilusBridgeDeliver(JSON.stringify({ id: message.id, ok: [] })), 0); }
    },
    __nautilusBridgeReport: (text) => { reports.push(JSON.parse(text)); events.push('report'); },
  };
  sandbox.self = sandbox;
  if (hasDocument) sandbox.document = {};
  sandbox.MutationObserver = class {
    constructor(callback) { this.callback = callback; this.connected = true; observers.push(this); }
    observe(target, options) { this.target = target; this.options = options; }
    disconnect() { this.connected = false; }
  };
  vm.createContext(sandbox);
  vm.runInContext(read('refuse.js'), sandbox);
  vm.runInContext(read('page_transport.js'), sandbox);
  vm.runInContext(
    `(function (root, install) {\n${read('page_defer.js')}\n})(self, function () {\n${namespacesScript()}\n${guarded(read('page_report.js'), false)}\n});`,
    sandbox,
  );
  const mutate = () => {
    if (bindingsAtChange) sandbox.chrome = chrome;
    // Chromium defines `browser` with `chrome`, over the same objects.
    if (bindingsAtChange && browser) sandbox.browser = Object.assign({}, chrome);
    for (const observer of observers) {
      if (observer.connected) observer.callback([{ type: 'childList' }]);
    }
  };
  // The engine's word to this page, as the page lane delivers an event.
  const tell = (event, args) => sandbox.__nautilusBridgeDeliver(JSON.stringify({ event, args }));
  // The page's own events: `pagehide` (the page goes away), delivered as a
  // browser would deliver it.
  const listeners = {};
  sandbox.addEventListener = (type, listener) => { (listeners[type] = listeners[type] || []).push(listener); };
  const fire = (type) => { for (const listener of listeners[type] || []) listener({ type }); };
  return { sandbox, observers, errors, sent, reports, events, reached, chrome, mutate, messages, rawMessages, messageState, nativeSendMessage, tell, fire };
}

{
  // Before the first change: no namespace is replaced and nothing is asked.
  const p = pageContext({});
  assert.equal(p.sandbox.__nautilusBridge, undefined);
  assert.equal(p.observers.length, 1);
  assert.equal(p.observers[0].target, p.sandbox.document);
  // Copied out of the sandbox's realm first, so the prototypes compare equal.
  assert.deepEqual(JSON.parse(JSON.stringify(p.observers[0].options)), { childList: true, subtree: true });
  assert.deepEqual(p.errors, []);
  // The first change: the namespaces are replaced, and the page's own
  // calls go to the engine, not to Chromium.
  p.mutate();
  assert.equal(p.observers[0].connected, false);
  assert.ok(p.sandbox.__nautilusBridge, 'the namespaces are installed at the first change');
  assert.deepEqual(p.errors, []);
  p.sandbox.chrome.tabs.query({});
  assert.deepEqual(p.reached, []);
  assert.deepEqual(p.sent.map((m) => [m.ns, m.method]), [['tabs', 'query']]);
  // A later change installs nothing again: the observer is gone, and a
  // second install would have failed on the replaced namespaces.
  p.mutate();
  assert.deepEqual(p.errors, []);
  assert.equal(p.sent.length, 1);
}
{
  // A page with `browser`: after the first change its namespaces are the
  // bridge's, the same objects as chrome's, and its calls the engine's.
  const p = pageContext({ browser: true });
  p.mutate();
  assert.deepEqual(p.errors, []);
  assert.equal(p.sandbox.browser.tabs, p.sandbox.chrome.tabs);
  assert.equal(p.sandbox.browser.windows, p.sandbox.chrome.windows);
  p.sandbox.browser.tabs.query({});
  assert.deepEqual(p.reached, []);
  assert.deepEqual(p.sent.map((m) => [m.ns, m.method]), [['tabs', 'query']]);
}
{
  // No chrome at the first change: the existing message, once, and no
  // namespace replaced (the page's calls stay refused, not native).
  const p = pageContext({ bindingsAtChange: false });
  p.mutate();
  p.mutate();
  assert.deepEqual(p.errors, ['nautilus-bridge: no transport or no chrome in this context']);
  assert.equal(p.sandbox.__nautilusBridge, undefined);
}
{
  // No document at creation: an error, and nothing waits for it.
  const p = pageContext({ hasDocument: false });
  assert.deepEqual(p.errors, ['nautilus-bridge: no document to wait for in this context']);
  assert.equal(p.observers.length, 0);
  p.mutate();
  assert.equal(p.sandbox.__nautilusBridge, undefined);
}
// The worker's runtime port (bridge.js) against a model of Chromium's ports: a
// port whose other end has no listener is closed at once with "Receiving end
// does not exist" (nothing on that end ever sees a message), and a port to a
// listening page delivers both ways. The worker's own first port is opened
// when no page listens yet, as a worker started before the relay page does.

function portEnd(name) {
  const end = {
    name,
    onMessage: nativeEvent(),
    onDisconnect: nativeEvent(),
    peer: null,
    closed: false,
    postMessage(message) {
      if (end.closed) { throw new Error('Attempting to use a disconnected port object'); }
      const copy = JSON.parse(JSON.stringify(message));
      setTimeout(() => end.peer.receive(copy), 0);
    },
    receive(message) { if (!end.closed) { end.onMessage.fire(message); } },
    disconnect() {
      if (end.closed) { return; }
      end.closed = true;
      end.onDisconnect.fire();
      if (end.peer && !end.peer.closed) { end.peer.disconnect(); }
    },
  };
  return end;
}

function workerWorld() {
  const pages = []; // the onConnect listeners of the extension's pages
  const served = []; // the methods each page was asked
  let lastError;
  const runtime = {
    id: 'x',
    getURL: (path) => `chrome-extension://x/${path}`,
    onConnect: nativeEvent(),
    get lastError() { return lastError; },
    connect({ name }) {
      const worker = portEnd(name);
      const page = portEnd(name);
      worker.peer = page;
      page.peer = worker;
      if (pages.length === 0) {
        setTimeout(() => {
          lastError = { message: 'Could not establish connection. Receiving end does not exist.' };
          worker.disconnect();
          lastError = undefined;
        }, 0);
      } else {
        pages.forEach((listen) => listen(page));
      }
      return worker;
    },
  };
  return { runtime, pages, served };
}

function listeningRelay(served) {
  return (port) => {
    port.onMessage.addListener((message) => {
      if (!message.call) { return; }
      served.push(message.call.method);
      port.postMessage({ reply: { id: message.call.id, instance: message.call.instance, result: 'answer to ' + message.call.method } });
    });
  };
}

function loadWorker(runtime) {
  const sandbox = { chrome: { runtime }, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout, clearTimeout };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  return sandbox;
}

{
  // The worker's identity hello goes out before the debugger's probes have
  // answered, and a call is answered while they have not: the sessions follow
  // in a second hello, once the probes have answered (bridge.js). A debugger
  // that answers late holds neither the first call nor an external message.
  const w = workerWorld();
  const hellos = [];
  let answerTargets = null;
  w.pages.push((port) => {
    port.onMessage.addListener((message) => {
      if (message.hello) { hellos.push(message.hello); return; }
      if (!message.call) { return; }
      port.postMessage({ reply: { id: message.call.id, instance: message.call.instance, result: 'answer to ' + message.call.method } });
    });
  });
  const sandbox = {
    chrome: {
      runtime: w.runtime,
      debugger: {
        getTargets: () => new Promise((resolve) => { answerTargets = resolve; }),
        sendCommand: () => Promise.resolve({}),
        attach: () => Promise.resolve(),
        detach: () => Promise.resolve(),
        onDetach: nativeEvent(),
      },
    },
    console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout, clearTimeout,
  };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  assert.equal(await sandbox.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query', 'a call waited for the debugger\'s probes');
  assert.equal(typeof answerTargets, 'function', 'the probes were not asked');
  assert.equal(hellos.length, 1, 'the identity hello was not sent before the probes answered');
  assert.deepEqual(Object.keys(hellos[0]), ['instance'], 'the first hello carries sessions the probes have not given');
  answerTargets([{ tabId: 9 }]);
  for (let i = 0; i < 200 && hellos.length < 2; i++) { await tick(); }
  assert.equal(hellos.length, 2, 'the sessions were never sent');
  assert.deepEqual(hellos[1].sessions, [{ tab: 9, state: 'attached' }]);
  assert.equal(hellos[1].instance, hellos[0].instance, 'the two hellos name different instances');
}
{
  // A debugger report waits for the sessions hello (bridge.js), so the engine
  // reads the sessions before any report that follows them. Tab 9 is probed
  // not-attached; tab 10's probe is still running when the extension attaches
  // and then detaches tab 9. The sessions hello names 9 not-attached and must
  // be posted before both reports. Every gate here is a promise the check
  // releases, or the fake clock, which is never advanced: no real-timer
  // assertion decides an order.
  const w = workerWorld();
  const clock = fakeClock();
  const log = [];
  const sessionsSent = [];
  w.pages.push((port) => {
    port.onMessage.addListener((message) => {
      if (message.hello) {
        log.push(message.hello.sessions ? 'sessions' : 'identity');
        if (message.hello.sessions) { sessionsSent.push(message.hello.sessions); }
        return;
      }
      if (!message.call) { return; }
      log.push(message.call.method + ' ' + JSON.stringify(message.call.args));
      port.postMessage({ reply: { id: message.call.id, instance: message.call.instance, result: 'answer to ' + message.call.method } });
    });
  });
  let answerTargets = null;
  const probes = new Map();
  const sandbox = {
    chrome: {
      runtime: w.runtime,
      debugger: {
        getTargets: () => new Promise((resolve) => { answerTargets = resolve; }),
        sendCommand: (debuggee) => new Promise((resolve, reject) => {
          if (debuggee.tabId === 9) { reject(new Error('Debugger is not attached to the tab with id: 9.')); }
          else { probes.set(debuggee.tabId, resolve); }
        }),
        attach: () => Promise.resolve(),
        detach: () => Promise.resolve(),
        onDetach: nativeEvent(),
      },
    },
    console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout,
  };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  // An ordinary call is answered while the probes still run.
  assert.equal(await sandbox.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  for (let i = 0; i < 200 && typeof answerTargets !== 'function'; i++) { await tick(); }
  answerTargets([{ tabId: 9 }, { tabId: 10 }]);
  for (let i = 0; i < 200 && !probes.has(10); i++) { await tick(); }
  assert.ok(probes.has(10), 'tab 10 was not probed');
  // Attach, then detach, tab 9 while tab 10's probe runs. Neither report may
  // be sent before the sessions hello.
  const attached = sandbox.chrome.debugger.attach({ tabId: 9 });
  const detached = sandbox.chrome.debugger.detach({ tabId: 9 });
  for (let i = 0; i < 50; i++) { await tick(); }
  assert.deepEqual(log.filter((line) => line.startsWith('debugger.')), [], 'a debugger report was sent before the sessions hello');
  assert.deepEqual(log.filter((line) => line === 'sessions'), [], 'the sessions hello was sent before tab 10 was probed');
  probes.get(10)({});
  for (let i = 0; i < 200 && log.filter((line) => line.startsWith('debugger.')).length < 2; i++) { await tick(); }
  await attached;
  await detached;
  assert.deepEqual(
    log.filter((line) => line === 'sessions' || line.startsWith('debugger.')),
    ['sessions', 'debugger.attached [9]', 'debugger.detached [9]'],
    'a debugger report was not sent after the sessions hello'
  );
  assert.deepEqual(sessionsSent, [[{ tab: 9, state: 'not-attached' }, { tab: 10, state: 'attached' }]]);
}
{
  // Each sessions hello carries a sequence number that rises within one worker
  // instance (bridge.js), so the engine can tell a fresh sessions hello from a
  // replay of a cached one (js/relay.js `identify`). After the port is replaced
  // the instance is the same, and its next sessions hello is numbered after the
  // first. Nothing here waits on a real timer: the probes answer at once.
  const w = workerWorld();
  const clock = fakeClock();
  const sessionsHellos = [];
  const ports = [];
  const connect = w.runtime.connect;
  w.runtime.connect = (info) => { const port = connect(info); ports.push(port); return port; };
  w.pages.push((port) => {
    port.onMessage.addListener((message) => {
      if (message.hello) { if (message.hello.sessions) { sessionsHellos.push(message.hello); } return; }
      if (!message.call) { return; }
      port.postMessage({ reply: { id: message.call.id, instance: message.call.instance, result: 'answer to ' + message.call.method } });
    });
  });
  const sandbox = {
    chrome: {
      runtime: w.runtime,
      debugger: {
        getTargets: () => Promise.resolve([]),
        sendCommand: () => Promise.resolve({}),
        attach: () => Promise.resolve(),
        detach: () => Promise.resolve(),
        onDetach: nativeEvent(),
      },
    },
    console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout,
  };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  assert.equal(await sandbox.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  for (let i = 0; i < 200 && sessionsHellos.length < 1; i++) { await tick(); }
  assert.equal(sessionsHellos.length, 1, 'the first sessions hello was not sent');
  assert.ok(Number.isInteger(sessionsHellos[0].seq) && sessionsHellos[0].seq >= 1, 'a sessions hello carries no sequence number');
  // The port goes; the next call opens a new one, whose sessions hello follows.
  ports[0].disconnect();
  assert.equal(await sandbox.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  for (let i = 0; i < 200 && sessionsHellos.length < 2; i++) { await tick(); }
  assert.equal(sessionsHellos.length, 2, 'the sessions hello of the new port was not sent');
  assert.equal(sessionsHellos[1].instance, sessionsHellos[0].instance, 'the port change changed the worker instance');
  assert.ok(sessionsHellos[1].seq > sessionsHellos[0].seq, 'a later sessions hello of the instance is not numbered after an earlier one');
}
{
  // A call made before any relay listens waits for one, and each call is
  // answered once by the relay that listens.
  const w = workerWorld();
  const worker = loadWorker(w.runtime);
  const outcome = (p) => p.then((value) => value, (e) => 'rejected: ' + e.message);
  const first = outcome(worker.__bridgeCall('tabs', 'query', [{}]));
  const second = outcome(worker.__bridgeCall('tabs', 'get', [7]));
  await wait(20);
  w.pages.push(listeningRelay(w.served));
  assert.equal(await first, 'answer to tabs.query');
  assert.equal(await second, 'answer to tabs.get');
  assert.deepEqual(w.served.slice().sort(), ['tabs.get', 'tabs.query']);
}
{
  // A call with no relay at all fails with an error within the bridge's
  // bound, and the relay never sees it.
  const w = workerWorld();
  const worker = loadWorker(w.runtime);
  const started = Date.now();
  await assert.rejects(worker.__bridgeCall('tabs', 'query', [{}]), /found no listener/);
  assert.ok(Date.now() - started < 10000, 'the failure is bounded');
  assert.deepEqual(w.served, []);
}
{
  // A relay that listens from the start answers a call as before.
  const w = workerWorld();
  w.pages.push(listeningRelay(w.served));
  const worker = loadWorker(w.runtime);
  assert.equal(await worker.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  assert.deepEqual(w.served, ['tabs.query']);
}
{
  // The action click (bridge.js): the listener's tab is Chromium's own
  // object with the strip's fields laid over it, so its windowId and index
  // are the browser's, which an extension passes on to sidePanel.open and
  // tabs.group. A click that came without a strip asks the engine for it.
  const w = workerWorld();
  const clicked = [];
  const asked = [];
  const sandbox = {
    // Chromium's own tabs.get, which the transport takes for itself when it
    // loads, before the namespaces replace chrome.tabs: no window, no index.
    chrome: { runtime: w.runtime, action: { onClicked: { dispatch: (tab) => clicked.push(JSON.parse(JSON.stringify(tab))) } }, tabs: { get: (id, callback) => {
      asked.push(id);
      callback({ id, index: -1, windowId: -1, active: false, highlighted: false, selected: false, pinned: false, groupId: -1, url: 'https://x.example/', title: 'X' });
    } } },
    console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Date, setTimeout, clearTimeout,
  };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('bridge.js'), sandbox);
  // The namespaces then replace chrome.tabs, and the click still reaches
  // Chromium's own function.
  sandbox.chrome.tabs = { get: () => assert.fail('the click asked the replaced tabs.get') };
  // The relay page's end of the port, connected to the worker.
  const worker = portEnd('nautilus-bridge-1');
  const relay = portEnd('nautilus-bridge-1');
  worker.peer = relay;
  relay.peer = worker;
  worker.sender = { id: 'x', url: 'chrome-extension://x/nautilus-bridge/relay.html' };
  const done = [];
  const calls = [];
  relay.onMessage.addListener((message) => {
    if (message.done) done.push(message.done);
    if (message.call) {
      calls.push([message.call.method, message.call.args]);
      const result = message.call.method === 'tabs.stripOf' ? { index: 0, windowId: 3, groupId: -1, active: false, highlighted: false, selected: false, pinned: false } : null;
      relay.postMessage({ reply: { id: message.call.id, instance: message.call.instance, result } });
    }
  });
  w.runtime.onConnect.fire(worker);
  const strip = { index: 2, windowId: 1, groupId: 5, active: true, highlighted: true, selected: true, pinned: false };
  relay.postMessage({ deliver: { id: 1, event: 'action.onClicked', tabId: 433, strip } });
  await until(() => done.length === 1);
  assert.deepEqual(asked, [433]);
  assert.deepEqual(clicked, [{ id: 433, index: 2, windowId: 1, active: true, highlighted: true, selected: true, pinned: false, groupId: 5, url: 'https://x.example/', title: 'X' }]);
  assert.deepEqual(done, [{ id: 1, ok: true }]);
  assert.deepEqual(calls, [], 'a click with its strip asked the engine');
  // Without a strip (a tab the published strip did not hold when the click
  // was sent): the worker asks the engine for it before the dispatch.
  relay.postMessage({ deliver: { id: 2, event: 'action.onClicked', tabId: 434 } });
  // The dispatch follows the engine's answer, which is a turn after the
  // call is seen: wait for the click itself, not for the question.
  await until(() => clicked.length === 2);
  assert.deepEqual(calls, [['tabs.stripOf', [434]]]);
  assert.equal(clicked.length, 2);
  assert.deepEqual([clicked[1].id, clicked[1].windowId, clicked[1].index], [434, 3, 0]);
}
{
  // A page's tab is reported before any of its calls, and the calls wait for
  // the report: the browser handles the report first, so a call is answered
  // with the Chromium id the report named.
  const p = pageContext({});
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 433, windowId: 1 });
  p.mutate();
  p.chrome.tabs.query({});
  p.chrome.tabs.get(433);
  assert.deepEqual(p.sent, [], 'a call went before the report');
  await tick(); await tick();
  assert.deepEqual(p.reports, [{ tab: 433 }]);
  assert.deepEqual(p.events, ['report', 'call', 'call']);
  assert.deepEqual(p.sent.map((m) => [m.ns, m.method]), [['tabs', 'query'], ['tabs', 'get']]);
  // A later call goes at once: the gate is open.
  p.chrome.tabs.query({});
  assert.equal(p.sent.length, 3);
}
{
  // A page that is no tab (no tab id from Chromium) reports nothing and its
  // calls go at once.
  const p = pageContext({});
  p.chrome.tabs.getCurrent = () => Promise.resolve(undefined);
  p.mutate();
  p.chrome.tabs.query({});
  await tick(); await tick();
  assert.deepEqual(p.reports, []);
  assert.equal(p.sent.length, 1);
}
{
  // Chromium's answer that fails, or never comes: the report is given up
  // after a bound, and the calls then go (a call is never held for good).
  const failed = pageContext({});
  failed.chrome.tabs.getCurrent = () => Promise.reject(new Error('no'));
  failed.mutate();
  failed.chrome.tabs.query({});
  await tick(); await tick();
  assert.equal(failed.sent.length, 1);
  const clock = fakeClock();
  const silent = pageContext({ clock, });
  silent.chrome.tabs.getCurrent = () => new Promise(() => {});
  silent.mutate();
  silent.chrome.tabs.query({});
  clock.advance(999); await tick(); await tick();
  assert.equal(silent.sent.length, 0, 'the bound has not passed');
  clock.advance(1); await tick(); await tick();
  assert.equal(silent.sent.length, 1, 'the bound passed, and the call went');
  assert.deepEqual(silent.reports, []);
}
{
  // The worker adopts its bridge port only from this extension's relay page. A
  // port named the same from a content script (it has a tab) is never adopted,
  // and no call goes out on it.
  const w = workerWorld();
  const worker = loadWorker(w.runtime);
  const forged = portEnd('nautilus-bridge-1');
  forged.sender = { id: 'x', tab: { id: 3 }, url: 'https://web.example/' };
  const forgedSent = [];
  forged.postMessage = (message) => { forgedSent.push(message); };
  w.runtime.onConnect.fire(forged);
  w.pages.push(listeningRelay(w.served));
  assert.equal(await worker.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  assert.deepEqual(forgedSent, [], 'a call went out on a content script port');
  assert.deepEqual(w.served, ['tabs.query']);
}
{
  // A port from the relay page is adopted, and the worker's call travels on it.
  const w = workerWorld();
  const worker = loadWorker(w.runtime);
  const relayed = portEnd('nautilus-bridge-1');
  // The relay page is hosted in a tab (the engine's hidden browser): it has a sender tab.
  relayed.sender = { id: 'x', tab: { id: 9 }, url: 'chrome-extension://x/nautilus-bridge/relay.html' };
  const relayEnd = portEnd('nautilus-bridge-1');
  relayed.peer = relayEnd;
  relayEnd.peer = relayed;
  listeningRelay(w.served)(relayEnd);
  w.runtime.onConnect.fire(relayed);
  assert.equal(await worker.__bridgeCall('tabs', 'query', [{}]), 'answer to tabs.query');
  assert.deepEqual(w.served, ['tabs.query']);
}
{
  // The relay adopts its worker's port: a port from a content script (with a
  // tab), or from another extension, is ignored, and what it sends never
  // reaches the relay's calls.
  // The rewritten manifest names the loader as the service worker.
  const runtime = {
    id: 'x', lastError: undefined, onConnect: nativeEvent(),
    connect: () => { throw new Error('connect is not expected'); },
    getManifest: () => ({ background: { service_worker: 'background/nautilus-loader.js' } }),
    getURL: (path) => 'chrome-extension://x/' + path,
  };
  const sandbox = { chrome: { runtime }, console: { error() {}, log() {} }, Promise, Map, JSON, Object, Array, Error, String, setTimeout, clearTimeout };
  sandbox.self = sandbox;
  sandbox.window = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('relay.js'), sandbox);
  const forgedFrom = (sender) => {
    const port = portEnd('nautilus-bridge-1');
    port.sender = sender;
    port.peer = portEnd('nautilus-bridge-1');
    port.peer.peer = port;
    return port;
  };
  const content = forgedFrom({ id: 'x', tab: { id: 3 }, url: 'https://web.example/' });
  runtime.onConnect.fire(content);
  content.peer.postMessage({ call: { id: 1, method: 'group', args: [] } });
  const other = forgedFrom({ id: 'y' });
  runtime.onConnect.fire(other);
  other.peer.postMessage({ call: { id: 2, method: 'query', args: [] } });
  // Another page of this extension (a popup, the options page) and another
  // script of it are not the worker: their ports are refused too.
  for (const url of ['chrome-extension://x/popup.html', 'chrome-extension://x/options.html', 'chrome-extension://x/background/other.js']) {
    const page = forgedFrom({ id: 'x', url });
    runtime.onConnect.fire(page);
    page.peer.postMessage({ call: { id: 4, method: 'query', args: [] } });
  }
  // The worker's own port (from this extension, no tab) is adopted. The
  // refused ports' calls are not queued ahead of it: the first call the relay
  // holds is the worker's (a refused port's call would come first).
  const worker = forgedFrom({ id: 'x', url: 'chrome-extension://x/background/nautilus-loader.js' });
  runtime.onConnect.fire(worker);
  worker.peer.postMessage({ call: { id: 3, method: 'query', args: [] } });
  assert.equal(JSON.stringify(await sandbox.nautilusRelay.next()), JSON.stringify([{ call: { id: 3, method: 'query', args: [] } }]));
}
{
  // A page's call that the browser never answers is refused after the same
  // bound a worker's call has (the call never hangs).
  const p = pageContext({ answers: false });
  const started = Date.now();
  const silent = p.sandbox.__bridgeCall('tabs', 'query', []).then(() => 'answered', (e) => e.message);
  const outcome = await Promise.race([silent, wait(11000).then(() => 'hung')]);
  assert.equal(outcome, 'Nautilus: query was not answered.');
  assert.ok(Date.now() - started >= 9000, 'the bound is the worker\'s, about ten seconds');
}
{
  // Fail closed: a context whose bridge cannot be put in (no transport for
  // core.js, or no document for the deferred install) keeps no callable native
  // tabs or windows: a native tabs.group reaches Chromium and traps it.
  const reached = [];
  const nativeFn = (name) => () => { reached.push(name); };
  const chrome = { tabs: { group: nativeFn('tabs.group'), TAB_ID_NONE: -1 }, windows: { create: nativeFn('windows.create') } };
  const sandbox = { chrome, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Proxy };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  // The page's transport runs first in every extension page (page_script).
  vm.runInContext(read('refuse.js'), sandbox);
  vm.runInContext(read('page_transport.js'), sandbox);
  vm.runInContext(read('core.js'), sandbox);
  await assert.rejects(Promise.resolve().then(() => chrome.tabs.group({ tabIds: [1] })));
  assert.deepEqual(reached, [], 'core.js left a native tabs.group callable');
}
{
  const reached = [];
  const nativeFn = (name) => () => { reached.push(name); };
  const chrome = { tabs: { group: nativeFn('tabs.group') }, windows: { create: nativeFn('windows.create') } };
  const sandbox = { chrome, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Proxy };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('refuse.js'), sandbox);
  vm.runInContext(read('page_transport.js'), sandbox);
  vm.runInContext(`(function (root, install) {\n${read('page_defer.js')}\n})(self, function () { throw new Error('install ran'); });`, sandbox);
  await assert.rejects(Promise.resolve().then(() => chrome.tabs.group({ tabIds: [1] })));
  await assert.rejects(Promise.resolve().then(() => chrome.windows.create({})));
  assert.deepEqual(reached, [], 'a context with no document left native tabs callable');
}
{
  // A page whose bridge functions could not be bound (no `__nautilusBridgeSend`):
  // the transport defines the refusal and returns, and the refusal, called once,
  // leaves no native tabs or windows callable.
  const reached = [];
  const nativeFn = (name) => () => { reached.push(name); };
  const chrome = { tabs: { group: nativeFn('tabs.group') }, windows: { create: nativeFn('windows.create') } };
  const sandbox = { chrome, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Proxy };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('refuse.js'), sandbox);
  vm.runInContext(read('page_transport.js'), sandbox);
  vm.runInContext('self.__nautilusRefuseNative();', sandbox);
  await assert.rejects(Promise.resolve().then(() => chrome.tabs.group({ tabIds: [1] })));
  await assert.rejects(Promise.resolve().then(() => chrome.windows.create({})));
  assert.deepEqual(reached, [], 'the refusal left a native tabs or windows call callable');
  assert.equal(sandbox.__bridgeCall, undefined, 'the transport answered without a send');
  // An extension without tabGroups or commands gains neither by the refusal.
  assert.equal(chrome.tabGroups, undefined);
  assert.equal(chrome.commands, undefined);
}
{
  // The same page with tabGroups and commands: the refusal covers them, so
  // no native group or command function stays callable either.
  const reached = [];
  const nativeFn = (name) => () => { reached.push(name); };
  const chrome = {
    tabs: { group: nativeFn('tabs.group'), ungroup: nativeFn('tabs.ungroup') },
    windows: { create: nativeFn('windows.create') },
    tabGroups: { update: nativeFn('tabGroups.update'), get: nativeFn('tabGroups.get'), move: nativeFn('tabGroups.move') },
    commands: { getAll: nativeFn('commands.getAll') },
  };
  const sandbox = { chrome, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Proxy };
  sandbox.self = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('refuse.js'), sandbox);
  vm.runInContext(read('page_transport.js'), sandbox);
  // core.js finds no transport and calls the refusal itself.
  vm.runInContext(read('core.js'), sandbox);
  for (const call of [
    () => chrome.tabs.group({ tabIds: [1] }),
    () => chrome.tabs.ungroup([1]),
    () => chrome.tabGroups.update(1, { title: 'x' }),
    () => chrome.tabGroups.get(1),
    () => chrome.tabGroups.move(1, { index: 0 }),
    () => chrome.commands.getAll(),
  ]) {
    await assert.rejects(Promise.resolve().then(call), /is not supported in this page\./);
  }
  assert.deepEqual(reached, [], 'the refusal left a native group or command call callable');
}
{
  // The refusal covers `browser` too, whether its namespaces are chrome's
  // objects or its own, and sidePanel with the rest; what is refused cannot
  // be put back.
  for (const separate of [false, true]) {
    for (const how of ['core', 'defer', 'transport']) {
      const reached = [];
      const nativeFn = (name) => () => { reached.push(name); };
      const make = (prefix) => ({
        tabs: { group: nativeFn(prefix + 'tabs.group'), create: nativeFn(prefix + 'tabs.create') },
        windows: { create: nativeFn(prefix + 'windows.create') },
        tabGroups: { update: nativeFn(prefix + 'tabGroups.update') },
        commands: { getAll: nativeFn(prefix + 'commands.getAll') },
        sidePanel: { open: nativeFn(prefix + 'sidePanel.open') },
      });
      const chrome = make('');
      const browser = separate ? make('browser.') : Object.assign({}, chrome);
      const sandbox = { chrome, browser, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, Proxy };
      sandbox.self = sandbox;
      vm.createContext(sandbox);
      vm.runInContext(read('refuse.js'), sandbox);
      vm.runInContext(read('page_transport.js'), sandbox);
      if (how === 'core') vm.runInContext(read('core.js'), sandbox);
      if (how === 'defer') vm.runInContext(`(function (root, install) {\n${read('page_defer.js')}\n})(self, function () { throw new Error('install ran'); });`, sandbox);
      if (how === 'transport') vm.runInContext('self.__nautilusRefuseNative();', sandbox);
      for (const api of [chrome, browser]) {
        for (const call of [
          () => api.tabs.group({ tabIds: [1] }),
          () => api.tabs.create({}),
          () => api.windows.create({}),
          () => api.tabGroups.update(1, {}),
          () => api.commands.getAll(),
          () => api.sidePanel.open({ windowId: 1 }),
        ]) {
          await assert.rejects(Promise.resolve().then(call), /is not supported in this page\./);
        }
      }
      assert.deepEqual(reached, [], `the refusal left a native call callable (${how}, ${separate ? 'separate' : 'alias'})`);
      for (const name of ['tabs', 'windows', 'tabGroups', 'commands', 'sidePanel']) {
        assert.equal(browser[name], chrome[name], name);
        for (const api of [chrome, browser]) {
          assert.throws(() => Object.defineProperty(api, name, { value: {}, writable: true, enumerable: true, configurable: true }), TypeError);
        }
      }
    }
  }
  // A page with only `browser` refused, and one with neither: no throw.
  const only = { browser: { tabs: { group() { throw new Error('native'); } } }, console: { error() {}, log() {} }, Promise, Object, Error, String, Proxy };
  only.self = only;
  vm.createContext(only);
  vm.runInContext(read('refuse.js'), only);
  vm.runInContext(read('page_transport.js'), only);
  vm.runInContext('self.__nautilusRefuseNative();', only);
  await assert.rejects(Promise.resolve().then(() => only.browser.tabs.group({})), /is not supported in this page\./);
}
// A side panel's first message, sent as its page loads. Chromium names the
// panel's browser as sender.tab, and the contexts that receive the message
// take it off only once the engine has told them the panel's id; the page's
// own message goes straight through Chromium and would get there first. So
// a page of an extension with a side panel holds runtime.sendMessage: until
// the engine has answered the page's report (is this page a panel's?), and
// in a panel's page until the engine says the id has been told, or a second
// has passed. Then the message is sent as it was given, and its answer is
// the caller's as Chromium gave it.
{
  // A panel's page: nothing is sent before the engine's word.
  const clock = fakeClock();
  const p = pageContext({ clock,  sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50, windowId: -1 });
  p.mutate();
  const runtime = p.sandbox.chrome.runtime;
  const first = runtime.sendMessage({ whoami: 'panel.html' });
  const called = [];
  assert.equal(runtime.sendMessage({ n: 2 }, { includeTlsChannelId: false }, (answer) => called.push([answer, runtime.lastError])), undefined);
  assert.ok(first && typeof first.then === 'function', 'a held message without a callback is no promise');
  await tick(); await tick();
  assert.deepEqual(p.reports, [{ tab: 50 }]);
  assert.deepEqual(p.messages, [], 'a message left before the engine answered the report');
  p.tell('bridge.reported', [{ panel: true }]);
  await tick(); await tick();
  assert.deepEqual(p.messages, [], 'a panel\'s message left before the engine said its id was told');
  clock.advance(100); await tick(); await tick();
  assert.deepEqual(p.messages, []);
  p.tell('bridge.told', []);
  // In the order they were made, with the arguments they were given.
  assert.deepEqual(p.messages, [[{ whoami: 'panel.html' }], [{ n: 2 }, { includeTlsChannelId: false }]]);
  assert.deepEqual(await first, { heard: { whoami: 'panel.html' } }, 'the promise is not Chromium\'s answer');
  assert.deepEqual(called, [[{ heard: { n: 2 } }, undefined]], 'the callback did not get Chromium\'s answer');
  // From then on the function is Chromium's own again, identically.
  assert.equal(runtime.sendMessage, p.nativeSendMessage, 'the hold is still in place after the engine\'s word');
  assert.deepEqual(await runtime.sendMessage('later'), { heard: 'later' });
  assert.deepEqual(p.errors, []);
}
{
  // A library wraps runtime.sendMessage while the hold is in place (the
  // page's own load does this): the engine's word must not discard the
  // wrapper. The hold passes straight through for good, and the wrapper's
  // calls reach Chromium through it.
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50, windowId: -1 });
  p.mutate();
  const runtime = p.sandbox.chrome.runtime;
  const orig = runtime.sendMessage;
  const seen = [];
  const wrapper = (...a) => { seen.push(a[0]); return orig(...a); };
  runtime.sendMessage = wrapper;
  const first = runtime.sendMessage({ n: 1 });
  await tick(); await tick();
  p.tell('bridge.reported', [{ panel: true }]);
  p.tell('bridge.told', []);
  assert.deepEqual(p.messages, [[{ n: 1 }]], 'the held message did not go with the engine\'s word');
  assert.deepEqual(await first, { heard: { n: 1 } });
  assert.equal(runtime.sendMessage, wrapper, 'the page\'s wrapper was discarded by the hold\'s end');
  assert.deepEqual(await runtime.sendMessage({ n: 2 }), { heard: { n: 2 } });
  assert.deepEqual(seen, [{ n: 1 }, { n: 2 }], 'the wrapper did not see the calls');
  assert.deepEqual(p.messages, [[{ n: 1 }], [{ n: 2 }]]);
  assert.deepEqual(p.errors, []);
}
{
  // A failure is the caller's as Chromium gave it: a rejection, or
  // runtime.lastError inside the callback.
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const runtime = p.sandbox.chrome.runtime;
  const rejected = runtime.sendMessage('one').then(() => 'resolved', (e) => e.message);
  const seen = new Promise((resolve) => runtime.sendMessage('two', () => resolve(runtime.lastError && runtime.lastError.message)));
  await tick(); await tick();
  p.tell('bridge.reported', [{ panel: true }]);
  p.messageState.fail = 'Could not establish connection. Receiving end does not exist.';
  p.tell('bridge.told', []);
  assert.equal(await rejected, 'Could not establish connection. Receiving end does not exist.');
  assert.equal(await seen, undefined, 'only the first was made to fail');
  assert.equal('lastError' in runtime, false);
  const again = pageContext({ sidePanel: true });
  again.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  again.mutate();
  const failed = new Promise((resolve) => again.sandbox.chrome.runtime.sendMessage('x', () => resolve(again.sandbox.chrome.runtime.lastError && again.sandbox.chrome.runtime.lastError.message)));
  await tick(); await tick();
  again.messageState.fail = 'The message port closed before a response was received.';
  again.tell('bridge.reported', [{ panel: true }]);
  again.tell('bridge.told', []);
  assert.equal(await failed, 'The message port closed before a response was received.');
}
{
  // The engine never says the id was told: the message goes after a second.
  const clock = fakeClock();
  const p = pageContext({ clock,  sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const sent = p.sandbox.chrome.runtime.sendMessage('first');
  await tick(); await tick();
  p.tell('bridge.reported', [{ panel: true }]);
  clock.advance(700); await tick(); await tick();
  assert.deepEqual(p.messages, [], 'the engine was not given its second');
  clock.advance(500); await tick(); await tick();
  assert.deepEqual(p.messages, [['first']], 'a message the engine never released stayed held');
  assert.deepEqual(await sent, { heard: 'first' });
  // A word that comes late changes nothing.
  p.tell('bridge.told', []);
  assert.deepEqual(p.messages, [['first']]);
}
{
  // A page that is no panel's (a page in a tab): its message goes when the
  // engine has answered the report, with no wait for anything else, and the
  // function is Chromium's own again.
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 433, windowId: 1 });
  p.mutate();
  const sent = p.sandbox.chrome.runtime.sendMessage('from a tab');
  await tick(); await tick();
  assert.deepEqual(p.messages, []);
  p.tell('bridge.reported', [{ panel: false }]);
  assert.deepEqual(p.messages, [['from a tab']], 'a page that is no panel\'s was held after the engine\'s answer');
  assert.deepEqual(await sent, { heard: 'from a tab' });
  assert.equal(p.sandbox.chrome.runtime.sendMessage, p.nativeSendMessage);
  // A page that is no tab at all (a popup): there is no report to answer,
  // and its message goes as soon as Chromium has said so.
  const popup = pageContext({ sidePanel: true });
  popup.chrome.tabs.getCurrent = () => Promise.resolve(undefined);
  popup.mutate();
  popup.sandbox.chrome.runtime.sendMessage('from a popup');
  await tick(); await tick();
  assert.deepEqual(popup.messages, [['from a popup']], 'a page with no tab was held');
  assert.equal(popup.sandbox.chrome.runtime.sendMessage, popup.nativeSendMessage);
  // An engine that never answers the report: the message goes at the
  // report's own bound.
  const clock = fakeClock();
  const silent = pageContext({ clock,  sidePanel: true });
  silent.chrome.tabs.getCurrent = () => Promise.resolve({ id: 433 });
  silent.mutate();
  silent.sandbox.chrome.runtime.sendMessage('unanswered');
  clock.advance(600); await tick(); await tick();
  assert.deepEqual(silent.messages, []);
  clock.advance(600); await tick(); await tick();
  assert.deepEqual(silent.messages, [['unanswered']], 'a message waited for an answer past the report\'s bound');
}
{
  // An extension without a side panel has no panel's page: its
  // runtime.sendMessage is Chromium's own function from the start, and is
  // never held.
  const p = pageContext({});
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 433 });
  p.mutate();
  assert.equal(p.sandbox.chrome.runtime.sendMessage, p.nativeSendMessage, 'sendMessage was replaced in an extension without a side panel');
  p.sandbox.chrome.runtime.sendMessage('at once');
  assert.deepEqual(p.messages, [['at once']]);
  // `browser.runtime` is `chrome.runtime`, so the hold is its too.
  const b = pageContext({ sidePanel: true, browser: true });
  b.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  b.mutate();
  assert.equal(b.sandbox.browser.runtime.sendMessage, b.sandbox.chrome.runtime.sendMessage);
  b.sandbox.browser.runtime.sendMessage('through browser');
  await tick(); await tick();
  assert.deepEqual(b.messages, []);
  b.tell('bridge.reported', [{ panel: true }]);
  b.tell('bridge.told', []);
  assert.deepEqual(b.messages, [['through browser']]);
}
{
  // The page goes away during the hold (a panel that sends and then closes
  // itself): the messages it holds go at its pagehide, not lost with it.
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const sent = p.sandbox.chrome.runtime.sendMessage('last words');
  await tick(); await tick();
  p.tell('bridge.reported', [{ panel: true }]);
  assert.deepEqual(p.messages, [], 'the message left before the engine said its id was told');
  p.fire('pagehide');
  assert.deepEqual(p.messages, [['last words']], 'a held message was lost when the page went away');
  assert.deepEqual(await sent, { heard: 'last words' });
  p.tell('bridge.told', []);
  assert.deepEqual(p.messages, [['last words']]);
}
{
  // The page's own window.close() asks the engine to close it: a held message
  // goes before the engine is asked, so it is not lost with the page.
  const p = pageContext({ sidePanel: true });
  p.sandbox.window = p.sandbox;
  p.sandbox.top = p.sandbox;
  p.sandbox.close = () => {};
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const sent = p.sandbox.chrome.runtime.sendMessage('before close');
  await tick(); await tick();
  p.tell('bridge.reported', [{ panel: true }]);
  p.sandbox.window.close();
  assert.deepEqual(p.messages, [['before close']], 'a held message was not sent before the close was asked');
  assert.deepEqual(await sent, { heard: 'before close' });
  assert.ok(p.sent.some((m) => m.ns === 'sidePanel' && m.method === 'closeSelf'), 'the close was not asked of the engine');
}
{
  // While held, a call Chromium refuses by its argument shapes throws at once,
  // as Chromium does (probed in Chromium 156, after the hold, synchronously:
  // "No matching signature", or for a lone function "Could not serialize
  // message."), and is not held. Each shape below was measured refused by the
  // live probe (ci/side-panel/panel-ext/frames-probe.js, `shapes`).
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const runtime = p.sandbox.chrome.runtime;
  const signature = 'Error in invocation of runtime.sendMessage(optional string extensionId, any message, optional object options, optional function callback): No matching signature.';
  const serialize = 'Error in invocation of runtime.sendMessage(optional string extensionId, any message, optional object options, optional function callback): Could not serialize message.';
  const id = 'abcdefghijklmnopabcdefghijklmnop';
  const fn = () => {};
  const refused = [
    [[], signature], [[fn], serialize],
    [[42, 'x'], signature], [[{}, 'x'], signature], [[true, 'x'], signature], [[['a'], 'x'], signature], [[fn, 'x'], signature], [[{}, 42], signature],
    [[id, 'x', 'nope'], signature], [[id, 'x', 42], signature], [[id, 'x', true], signature],
    [[42, 'x', {}], signature], [[{}, 'x', {}], signature], [[true, 'x', {}], signature], [[fn, 'x', {}], signature],
    [[null, 'x', 42], signature], [[undefined, 'x', 'nope'], signature],
    [[id, 'x', {}, 'extra'], signature], [[id, 'x', 42, null], signature], [[id, 'x', 42, fn], signature],
    [[id, 'x', null, fn, 'extra'], signature], [[id, 'x', {}, null, null], signature],
    [[{ type: 'probe' }, {}, null, null], signature],
  ];
  for (const [args, text] of refused) {
    assert.throws(() => runtime.sendMessage(...args), (e) => e.name === 'TypeError' && e.message === text, JSON.stringify(args.map(String)));
  }
  assert.deepEqual(p.messages, [], 'a call Chromium refuses was held');
  const ok = runtime.sendMessage('fine');
  p.tell('bridge.reported', [{ panel: false }]);
  assert.deepEqual(p.messages, [['fine']]);
  assert.deepEqual(await ok, { heard: 'fine' });
}
{
  // Chromium accepts each of these shapes (the live probe measured them as
  // accepted, with null and undefined in each optional position). While the
  // page holds, each is held without a throw, and is sent later with the
  // arguments it was given (the trailing callback is Chromium's, and is not
  // among them), in the order it was made.
  const p = pageContext({ sidePanel: true });
  p.chrome.tabs.getCurrent = () => Promise.resolve({ id: 50 });
  p.mutate();
  const runtime = p.sandbox.chrome.runtime;
  const id = p.chrome.runtime.id;
  const msg = { type: 'probe' };
  const fn = () => {};
  // A message that is not a string is never the first argument of three, so
  // those forms are not here: they are refused (above).
  const accepted = [
    [msg], [msg, fn], [msg, {}], [msg, null], [msg, undefined], [msg, {}, fn], [msg, null, fn],
    [id, msg], [id, msg, fn], [id, msg, {}], [id, msg, null], [id, msg, undefined],
    [id, msg, {}, fn], [id, msg, {}, null], [id, msg, {}, undefined], [id, msg, null, null],
    [null, msg], [undefined, msg], [null, msg, {}], [undefined, msg, undefined, fn], [null, msg, null, null],
  ];
  const results = accepted.map((args) => {
    try { return runtime.sendMessage(...args); } catch (e) { return e; }
  });
  results.forEach((result, i) => {
    assert.ok(!(result instanceof Error), `a shape Chromium accepts threw while held: ${JSON.stringify(accepted[i].map(String))}`);
  });
  assert.deepEqual(p.messages, [], 'a shape was sent before the engine answered');
  p.tell('bridge.reported', [{ panel: false }]);
  const sent = accepted.map((args) => args.filter((a) => typeof a !== 'function'));
  assert.deepEqual(p.rawMessages, sent, 'a held shape was not sent with its arguments, in order');
  assert.deepEqual(p.errors, []);
}
// window.close() in an extension page. An extension with the "sidePanel"
// permission asks the engine first, for at most half a second: a side
// panel's page is closed by the model (the engine answers nothing), any
// other page closes itself (false, a rejection, or no answer in the bound).
// An extension without the permission keeps Chromium's own function.
function closer({ permission, answer, clock = null }) {
  const state = { closed: 0, asked: [] };
  const nativeClose = () => { state.closed += 1; };
  const chrome = { runtime: { id: 'x' } };
  if (permission) { chrome.sidePanel = { open() {} }; }
  const sandbox = { chrome, console: { error() {}, log() {} }, close: nativeClose, setTimeout: clock ? clock.setTimeout : setTimeout, clearTimeout: clock ? clock.clearTimeout : clearTimeout, Promise, Object, Error };
  sandbox.self = sandbox;
  sandbox.window = sandbox;
  sandbox.top = sandbox;
  sandbox.__bridgeCall = (ns, method, args) => {
    state.asked.push([ns, method]);
    try { return Promise.resolve(answer(args)); } catch (e) { return Promise.reject(e); }
  };
  sandbox.__bridgeOnEvent = () => {};
  vm.createContext(sandbox);
  vm.runInContext(read('core.js'), sandbox);
  vm.runInContext(read('side_panel.js'), sandbox);
  return { state, sandbox, nativeClose };
}
for (const [answer, closes] of [[() => null, 0], [() => false, 1], [() => { throw new Error('the extension is not bridged.'); }, 1]]) {
  const clock = fakeClock();
  const c = closer({ clock,  permission: true, answer });
  vm.runInContext('window.close()', c.sandbox);
  await tick(); await tick();
  assert.deepEqual(c.state.asked, [['sidePanel', 'closeSelf']]);
  assert.equal(c.state.closed, closes);
  // The bound passing changes nothing once the engine has answered.
  clock.advance(700); await tick(); await tick();
  assert.equal(c.state.closed, closes, 'the page was closed again, or after the model took the close');
}
{
  // An engine that never answers: the page closes itself within the bound.
  const clock = fakeClock();
  const c = closer({ clock,  permission: true, answer: () => new Promise(() => {}) });
  vm.runInContext('window.close()', c.sandbox);
  clock.advance(100); await tick(); await tick();
  assert.equal(c.state.closed, 0, 'the engine was not given its half second');
  clock.advance(700); await tick(); await tick();
  assert.equal(c.state.closed, 1, 'a page whose close the engine never answers stayed open');
}
{
  // No permission: window.close is Chromium's own function, identically,
  // and nothing of the bridge is asked when it is called.
  const c = closer({ permission: false, answer: () => assert.fail('the engine was asked') });
  assert.equal(c.sandbox.close, c.nativeClose, 'window.close was replaced for an extension without a side panel');
  vm.runInContext('window.close()', c.sandbox);
  assert.equal(c.state.closed, 1);
  assert.deepEqual(c.state.asked, []);
  assert.equal(c.sandbox.__nautilusBridge.installed.indexOf('sidePanel'), -1);
}
// side_panel.js inside its guard, as the engine composes it. Its getContexts
// wrapping and its window.close wrapping come after the pin, so a failure of
// either one must not refuse the namespace, which is pinned already: each is
// logged and skipped, and the other still goes in.
function sidePanelInGuard({ getContextsLocked = false, closeLocked = false }) {
  const refusals = [];
  const logged = [];
  const nativeGetContexts = () => Promise.resolve([]);
  const nativeClose = () => {};
  const runtime = { id: 'x', getContexts: nativeGetContexts };
  if (getContextsLocked) {
    Object.defineProperty(runtime, 'getContexts', { value: nativeGetContexts, writable: false, configurable: false, enumerable: true });
  }
  const chrome = { runtime, sidePanel: { open() {} } };
  const sandbox = {
    chrome,
    console: { error: (...a) => logged.push(a.map(String).join(' ')), log() {} },
    setTimeout, clearTimeout, Promise, Object, Error,
    __bridgeCall: () => Promise.resolve(null),
    __bridgeOnEvent: () => {},
    __nautilusRefuseNative: (names) => refusals.push(names === undefined ? null : names),
  };
  sandbox.self = sandbox;
  sandbox.window = sandbox;
  sandbox.top = sandbox;
  Object.defineProperty(sandbox, 'close', { value: nativeClose, writable: !closeLocked, configurable: !closeLocked, enumerable: true });
  vm.createContext(sandbox);
  vm.runInContext(read('core.js'), sandbox);
  vm.runInContext(guarded(read('side_panel.js'), 'sidePanel'), sandbox);
  return { refusals, logged, sandbox, runtime, nativeGetContexts, nativeClose, chrome };
}
{
  // getContexts cannot be wrapped: logged, nothing refused, the pin stays and
  // window.close is still wrapped.
  const s = sidePanelInGuard({ getContextsLocked: true });
  assert.deepEqual(s.refusals, [], 'a failed getContexts wrapping refused the sidePanel namespace');
  assert.ok(s.logged.some((line) => line.includes('nautilus-bridge:')), 'the failed wrapping was not logged');
  assert.ok(s.sandbox.__nautilusBridge.installed.includes('sidePanel'), 'sidePanel was not pinned');
  assert.equal(s.runtime.getContexts, s.nativeGetContexts, 'a locked getContexts was replaced');
  assert.notEqual(s.sandbox.close, s.nativeClose, 'window.close was not wrapped after the getContexts failure');
}
{
  // window.close cannot be wrapped: logged, nothing refused, the pin stays
  // and getContexts is still wrapped.
  const s = sidePanelInGuard({ closeLocked: true });
  assert.deepEqual(s.refusals, [], 'a failed window.close wrapping refused the sidePanel namespace');
  assert.ok(s.logged.some((line) => line.includes('nautilus-bridge:')), 'the failed wrapping was not logged');
  assert.ok(s.sandbox.__nautilusBridge.installed.includes('sidePanel'), 'sidePanel was not pinned');
  assert.equal(s.sandbox.close, s.nativeClose);
  assert.notEqual(s.runtime.getContexts, s.nativeGetContexts, 'getContexts was not wrapped after the window.close failure');
}

{
  // The helper page's script: the engine evaluates nautilusHelper.targets(),
  // which asks chrome.debugger for the targets and keeps the fields the engine
  // joins on (the Rust side's old text check, now behaviour).
  const calls = [];
  const chromeHelper = { debugger: { getTargets: () => { calls.push('getTargets'); return Promise.resolve([{ id: 't1', tabId: 9, type: 'page', url: 'https://web.example/', title: 'x', extra: 1 }]); } } };
  const sandbox = { chrome: chromeHelper, console: { error() {}, log() {} }, Promise, Object, Array, JSON, Error, String };
  sandbox.self = sandbox;
  sandbox.window = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(read('helper/helper.js'), sandbox);
  assert.deepEqual(JSON.parse(JSON.stringify(await sandbox.nautilusHelper.targets())), [{ id: 't1', tabId: 9, type: 'page', url: 'https://web.example/', title: 'x' }]);
  assert.deepEqual(calls, ['getTargets']);
}
{
  // The pages' HTML: each page loads the script the engine calls there, and
  // the script is there to load (a page that names a missing script is a
  // page that never answers).
  const pages = [['relay.html', 'nautilusRelay'], ['helper/helper.html', 'nautilusHelper']];
  for (const [page, global] of pages) {
    const html = read(page);
    const match = html.match(/<script src="([^"]+)"><\/script>/);
    assert.ok(match, `${page} loads no script`);
    const script = read(page.includes('/') ? page.slice(0, page.lastIndexOf('/') + 1) + match[1] : match[1]);
    const sandbox = { chrome: { runtime: { onConnect: { addListener() {} }, onMessage: { addListener() {} }, connect() { return { onMessage: { addListener() {} }, onDisconnect: { addListener() {} }, postMessage() {} }; } }, debugger: { getTargets: () => Promise.resolve([]) } }, console: { error() {}, log() {} }, Promise, Map, Set, JSON, Object, Array, Error, String, setTimeout, clearTimeout };
    sandbox.self = sandbox;
    sandbox.window = sandbox;
    vm.createContext(sandbox);
    vm.runInContext(script, sandbox);
    assert.equal(typeof sandbox[global], 'object', `${page}'s script does not define ${global}`);
  }
}
console.log('bridge scripts: ok');
