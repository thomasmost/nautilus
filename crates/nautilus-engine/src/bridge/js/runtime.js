// chrome.runtime.onMessage and onMessageExternal, wrapped so that sender.tab
// carries the strip's fields (index, windowId, groupId, active, highlighted,
// selected, pinned) before the extension's listeners see it. Chromium knows
// none of them for these tabs. One listener per event is registered with
// Chromium, and it runs the extension's listeners itself, as Chromium would:
// the first response wins; a listener that returns true or a promise keeps the
// channel open. For onMessage the wrapper is synchronous, so it returns exactly
// what Chromium needs: true only when a listener of this context kept the
// channel open, and false otherwise, which lets Chromium close a channel that
// no listener of this context holds. An external message the wrapper holds
// (below) is the one case where it keeps the channel open itself.
// A message from a side panel's page is given without sender.tab (`panels`),
// and so is an external message from a web page framed in that page, which is
// held here for the engine's word when this context does not know its
// sender's tab id (`holdFor`).
(function (root) {
  'use strict';
  var bridge = root.__nautilusBridge;
  var runtime = root.chrome && root.chrome.runtime;
  if (!bridge || !runtime || !runtime.onMessage || bridge.installed.indexOf('runtime.onMessage') !== -1) { return; }
  // A held external message waits for the engine's answer about its sender's
  // tab id at most HOLD_MS. The answer comes after a worker's identity hello
  // (bridge.js sends it at once, its sessions afterwards) and after the relay
  // listens (bridge.js RECEIVER_WAIT_MS, 3 s at most), so the worst case is that
  // wait plus the hello's own bound (HELLO_MS in bridge.js) as a margin. A
  // message delivered at the bound is delivered as Chromium gave it, with the
  // panel's tab if it is one, and logged.
  var RECEIVER_WAIT_MS = 3000;
  var HELLO_MS = 2000;
  var HOLD_MS = RECEIVER_WAIT_MS + HELLO_MS;
  // A worker holds every message whose tab it cannot place; an extension page
  // only until its own panels are known (below), since a page cannot tell its
  // own answer's sender from a panel's before that.
  var isWorker = !!root.__nautilusTransport;

  // The strip's fields by tab id, as the engine last reported them. A message
  // is delivered at once, so the fields come from here; a tab this context does
  // not hold yet carries Chromium's own fields for its first message, and the
  // engine's strip is fetched after each message, for the next one.
  var FIELDS = ['index', 'windowId', 'groupId', 'active', 'highlighted', 'selected', 'pinned'];
  var strips = Object.create(null);

  function remember(tab) {
    if (!tab || typeof tab.id !== 'number') { return; }
    var strip = {};
    FIELDS.forEach(function (field) { if (field in tab) { strip[field] = tab[field]; } });
    strips[tab.id] = strip;
  }

  // The Chromium tab ids of this extension's open side panels. Chromium
  // takes a panel's windowless browser for a tab and names it as sender.tab;
  // in Chrome a side panel's sender has no tab, and an extension tells its
  // panel from its content scripts by that. The ids are the engine's to say
  // (a panel's page reports its own, `PanelIds` in bridge/table.rs): asked
  // for when this context starts, told again when a panel's id is learnt
  // (`bridge.panels`, every id each time), and marked in the answer about
  // the strip of an id this context was not told. Never guessed from an id
  // being unknown here: a context that just started knows no tab at all.
  // Only an extension that can have a side panel asks.
  var panels = Object.create(null);
  // Whether this context has been told its panels: its question has been
  // answered (or could not be, which is taken for the answer), or the engine
  // has told it one since.
  var panelsKnown = false;
  function learnPanels(ids) {
    panels = Object.create(null);
    (Array.isArray(ids) ? ids : []).forEach(function (id) { panels[id] = true; });
    panelsKnown = true;
  }
  if (root.chrome.sidePanel) {
    bridge.call('bridge', 'panels', []).then(function (ids) {
      // Added to what was told meanwhile, not put in its place.
      (Array.isArray(ids) ? ids : []).forEach(function (id) { panels[id] = true; });
      panelsKnown = true;
    }, function () { panelsKnown = true; });
    bridge.tap('bridge.panels', learnPanels);
  }

  function fetchStrip(id) {
    bridge.call('tabs', 'stripOf', [id]).then(function (strip) {
      learn(id, strip);
    }, function () {});
  }

  // The engine's answer about a tab id: the mark of a panel, the tab's strip,
  // or nothing.
  function learn(id, answer) {
    if (answer && answer.panel === true) { panels[id] = true; return; }
    if (answer) { remember(Object.assign({ id: id }, answer)); }
  }

  // `sender` without its tab: the property is deleted, or where Chromium's
  // object does not let go of it, a copy without it is given.
  function withoutTab(sender) {
    try { delete sender.tab; } catch (e) { /* not configurable */ }
    if (!('tab' in sender)) { return sender; }
    var copy = {};
    Object.keys(sender).forEach(function (key) { if (key !== 'tab') { copy[key] = sender[key]; } });
    return copy;
  }

  // A worker lists the tabs now, so the tabs that exist when it starts carry
  // their fields from their first message, and it follows the tabs the engine
  // opens, renames and closes after that, so a tab opened later (an extension
  // page among them) carries its fields from its first message too. The engine
  // sends tabs.onCreated when the tab is published, with its Chromium id once
  // the table knows it, which is before the tab's page can send. (A page's
  // calls wait for its own tab to be reported, so a page does none of this.)
  if (root.__nautilusTransport) {
    bridge.call('tabs', 'query', [{}]).then(function (tabs) {
      (Array.isArray(tabs) ? tabs : []).forEach(remember);
    }, function () {});
    bridge.tap('tabs.onCreated', remember);
    bridge.tap('tabs.onReplaced', function (added, removed) {
      if (strips[removed]) { strips[added] = strips[removed]; delete strips[removed]; }
      fetchStrip(added);
    });
    bridge.tap('tabs.onRemoved', function (id) { delete strips[id]; });
  }

  // One of Chromium's message events, wrapped: `name` is the property of
  // chrome.runtime; `hold` says whether a message whose sender's tab id this
  // context knows nothing of waits for the engine's answer about it.
  function wrap(name, hold) {
    var nativeEvent = runtime[name];
    var listeners = [];
    // The messages of this event held for each tab id, in arrival order, while
    // the engine has not answered about that id. A message for a held id joins
    // the queue, so one tab's messages reach the listeners in the order sent.
    var queues = Object.create(null);

    // Delivers to this context's listeners; returns whether one kept the
    // channel open (returned true or a promise).
    function deliver(message, sender, sendResponse) {
      var open = false;
      var done = false;
      function respond(value) {
        if (!done) { done = true; sendResponse(value); }
      }
      listeners.slice().forEach(function (fn) {
        var result;
        try { result = fn(message, sender, respond); } catch (e) { console.error(e); return; }
        if (result === true) {
          open = true;
        } else if (result && typeof result.then === 'function') {
          open = true;
          result.then(respond, function (e) { console.error(e); respond(); });
        }
      });
      return open;
    }

    // Delivers one held message, once the engine has answered about its tab
    // (`answer`), or at the bound (`answer` null and `timedOut`). The panel's
    // mark takes sender.tab off; a strip is laid over the tab; nothing leaves
    // the tab as Chromium gave it. A worker whose listeners keep no channel
    // answers with nothing, which closes the channel the wrapper kept open;
    // an extension page does not answer (nothing of it may compete with
    // another context's answer), and the channel stays open until its page
    // goes (README, Known limitations).
    function settle(id, answer, timedOut) {
      var queue = queues[id];
      if (!queue) { return; }
      delete queues[id];
      if (timedOut) {
        console.error('nautilus-bridge: a held external message was delivered at its bound (' + HOLD_MS + ' ms) before the engine answered about tab ' + id + '; it carries the sender\'s tab as Chromium gave it');
      }
      queue.forEach(function (item) {
        var to = item.sender;
        if (answer && answer.panel === true) { to = withoutTab(item.sender); }
        else if (answer && strips[id]) { Object.assign(item.sender.tab, strips[id]); }
        var answered = false;
        var open = deliver(item.message, to, function (value) { answered = true; item.sendResponse(value); });
        if (isWorker && !open && !answered) { item.sendResponse(); }
      });
    }

    // An external message from a tab id this context has no word on. Its
    // sender is a web page (or another extension's content script), which
    // the bridge is not in, so nothing holds the message at the sending end
    // as page_report.js holds a panel page's own: a web page framed in a
    // side panel can write before this context is told the panel's id, and
    // always does when its message is what starts a stopped worker. So the
    // message waits here, the channel kept open, for the engine's answer
    // about the id (`stripOf`), under HOLD_MS, and is then delivered.
    function holdFor(id, message, sender, sendResponse) {
      queues[id] = [{ message: message, sender: sender, sendResponse: sendResponse }];
      var timer = setTimeout(function () { settle(id, null, true); }, HOLD_MS);
      bridge.call('tabs', 'stripOf', [id]).then(function (answer) {
        clearTimeout(timer);
        learn(id, answer);
        settle(id, answer, false);
      }, function () {
        clearTimeout(timer);
        settle(id, null, false);
      });
      return true;
    }

    function onNative(message, sender, sendResponse) {
      var tab = sender && sender.tab;
      if (!tab || typeof tab.id !== 'number') {
        return deliver(message, sender, sendResponse);
      }
      var id = tab.id;
      if (queues[id]) {
        queues[id].push({ message: message, sender: sender, sendResponse: sendResponse });
        return true;
      }
      if (panels[id]) {
        return deliver(message, withoutTab(sender), sendResponse);
      }
      var strip = strips[id];
      // A page knows its panels once it has been told them: from then on a
      // tab it does not know is no panel, and goes at once.
      if (!strip && hold && (isWorker || !panelsKnown)) { return holdFor(id, message, sender, sendResponse); }
      if (strip) { Object.assign(tab, strip); }
      fetchStrip(id);
      return deliver(message, sender, sendResponse);
    }

    var wrapper = {
      addListener: function (fn) {
        if (typeof fn !== 'function' || listeners.indexOf(fn) !== -1) { return; }
        listeners.push(fn);
        if (listeners.length === 1) { nativeEvent.addListener(onNative); }
      },
      removeListener: function (fn) {
        var at = listeners.indexOf(fn);
        if (at === -1) { return; }
        listeners.splice(at, 1);
        if (listeners.length === 0) { nativeEvent.removeListener(onNative); }
      },
      hasListener: function (fn) { return listeners.indexOf(fn) !== -1; },
      hasListeners: function () { return listeners.length > 0; }
    };
    try {
      Object.defineProperty(runtime, name, { value: wrapper, enumerable: true, configurable: true });
      bridge.installed.push('runtime.' + name);
    } catch (e) {
      console.error('nautilus-bridge: cannot wrap runtime.' + name + ': ' + e);
    }
  }

  wrap('onMessage', false);
  // Only an extension that can have a side panel holds: without one every
  // sender's tab is a tab, delivered at once as onMessage delivers it.
  if (runtime.onMessageExternal && typeof runtime.onMessageExternal.addListener === 'function') {
    wrap('onMessageExternal', !!root.chrome.sidePanel);
  }
})(self);
