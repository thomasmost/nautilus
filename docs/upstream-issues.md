# Upstream issues

Nautilus is a shell around CEF (Chromium), egui, and winit. Some things it
cannot do, or does badly, are upstream limits rather than Nautilus bugs.
This file tracks each one: what it is, which features depend on it, what
Nautilus does in the meantime, and what to do when it lands.

_State recorded as of 2026-10-19, against CEF 154.0.34 (`cef` crate
154.5.0), egui 0.34, winit 0.30._

## How to maintain this file

- Add an entry when a bug or a planned feature turns out to depend on an
  upstream change. Give it the next id in its group (`C` CEF and the `cef`
  crate, `E` egui and winit, `T` toolchain and packaging). Link the
  upstream issue if one exists; say "no upstream issue found" otherwise.
- On every CEF bump, re-check each `C` entry.
- `README.md` lists the user-visible limitations in one sentence each and
  points here for the detail.

## CEF and the `cef` crate

### C1: Sandbox needs CEF's bootstrap executable on Windows

CEF 128+ runs the sandboxed browser process from its own `bootstrap.exe`
(or `bootstrapc.exe`), which loads the application as a DLL exporting
`RunWinMain`; a plain executable cannot enable the sandbox. The `cef`
crate's `bundle-cef-app` tool and `sandbox` feature support that layout.
Nautilus starts with `no_sandbox` and a normal executable. **Blocks:** the
renderer sandbox (ROADMAP Phase 2). **Workaround:** none; site isolation
and separate renderer processes still apply.

### C2: Windowless browsers paint through system memory

The default off-screen path (`on_paint`) hands BGRA buffers that Nautilus
uploads to GL textures every frame. CEF's `shared_texture_enabled` path
(`on_accelerated_paint`) shares a D3D11 texture or, on macOS, an
`IOSurface` instead; the `cef` crate's `accelerated_osr` feature wraps it
for wgpu, but the callback and the surface are there without the feature.
**macOS (2026-12-10):** taken. `accel.rs` binds the surface in the
window's own GL context (`CGLTexImageIOSurface2D`) and copies it on the
GPU inside the callback, since the surface goes back to Chromium's pool
when the callback returns. **Windows:** still the software path; a D3D11
texture needs an interop layer to reach a GL context. **Blocks:** smooth
video and scrolling at 4K on Windows.

### C3: macOS needs an app bundle with helper apps

CEF on macOS loads `Chromium Embedded Framework.framework` from the bundle
and runs helper processes from per-kind helper apps; `cargo run` of a bare
binary cannot start. The `cef` crate's `bundle-cef-app` builds such a
bundle for its examples. **Blocks:** `cargo run` on macOS.
**Workaround (2026-10-20):** `cargo xtask bundle-mac` builds the bundle
(`xtask/src/bundle_mac.rs`); developing on macOS means rebuilding the
bundle and running the executable inside it.

### C5: the `cef` crate's clone of a lent string list is empty

A handler argument such as `on_favicon_urlchange`'s `icon_urls` is a
`CefStringList` wrapping the pointer CEF lent; `CefStringList::clone`
copies the opaque struct behind the pointer, and the copy has no handle,
so `list.clone().into_iter()` (the only iteration the crate offers, and
it consumes the list) yields nothing. `cef` 154.5.0; no upstream issue
found. **Blocks:** nothing now. **Workaround (2026-10-21):**
`strings_of` in `delegate.rs` reads such a list through
`cef::sys::cef_string_list_size` and `cef_string_list_value`. Favicons
never showed before it.

### C6: a fresh profile's first launch sometimes loads nothing on macOS Intel

On GitHub's `macos-15-intel` runner, the first launch of the bundle on
a profile that does not exist yet sometimes starts every navigation
and commits none: the tab reports `loading = true` and then no
`on_load_start`, title, or load end for as long as the browser runs
(120 s tried), the hidden `chrome://extensions` page never loads
either, and `--exit-after` still exits cleanly. A second launch of the
same profile loads within a second, every time so far. Seen in 9 of 17
fresh launches between 2026-10-23 and 2026-10-28, on the code of
2026-10-23 as much as on the current one, and with `--disable-gpu`
too, so it is not the runner's GPU-process crash loop (the runner has
no GPU; Chromium gives up on the GPU process after a few restarts and
renders in software either way). Not seen on the Apple silicon runner
or on Windows; no Intel Mac has been tried by hand. Unexplained:
Chromium logs nothing about it even at `verbose`. **Blocks:** nothing
known. **Workaround (2026-10-28):** the CI smoke test launches up to
three times on the same profile and warns when the title arrives only
on a later attempt. To dig further, run the bundle on the runner with
`RUST_LOG=nautilus_engine=debug`, `NAUTILUS_CEF_LOG=verbose` and
`NAUTILUS_CHROMIUM_SWITCHES` (see `CLAUDE.md`, Commands), and take a
`spindump` of the stalled browser process; one run with
`--disable-gpu` and one with `--enable-logging=stderr --v=1` ended in
a segmentation fault at shutdown (exit 139) after the stall, which a
plain run does not.

### C7: macOS offers a windowless browser's unhandled keys to the menu bar as synthetic events

For a key the renderer did not handle and the client's `OnKeyEvent`
left alone, `CefBrowserPlatformDelegateNativeMac::HandleKeyboardEvent`
calls `[[NSApp mainMenu] performKeyEquivalent:]` with the event's
`os_event`. For a windowless browser that is the `NSEvent` CEF made up
from the `CefKeyEvent` in `TranslateWebKeyEvent`, whose modifier flags
are only those the CEF flags map to: none for a plain letter. The
key-down of every letter typed into a page field is "unhandled" (the
text comes from the `CHAR` event), and AppKit's hidden items in every
Edit menu match such an event although their key equivalents need the
Globe key: "Emoji & Symbols" (fn-E) and "Start Dictation…" (fn-D) on
macOS 15. A hardware-shaped event (from a `CGEvent`, flags `0x100`)
does not match them. Typing opened the emoji palette and the dictation
prompt and swallowed that E or D. Found 2026-11-03 against CEF 154.0.34
(source at its commit) with an AppKit probe calling `performKeyEquivalent:`
on the events CEF builds, and reproduced in the bundle with keys sent to
the tab (the palette and dictation actions replaced by logging stubs);
no upstream issue found. Windowed browsers (the extension popups) pass
the real event and are not affected. **Blocks:** nothing now.
**Workaround (2026-11-03):** the tab's `on_key_event` answers every key
as handled on macOS (`mac_unhandled_key` in `delegate.rs`); the menu bar
already had the real event before the window saw the key.

### C8: on macOS a key event without characters is a modifier change

`TranslateWebKeyEvent` makes the `NSEvent` an `NSEventTypeFlagsChanged`
when both `character` and `unmodified_character` are 0, and keeps the
CEF event's type only for `CHAR`. Chromium's `ui::IsKeyUpEvent` reads a
flags change as a release only for the modifier keys (by their flags)
and as a press for every other key code, so a key-up sent without
characters for Backspace, Delete, an arrow, Escape, Page Up/Down or a
function key reached the page as a second key-down: one Backspace
deleted two characters. This is CEF's own convention (its `cefclient`
sends AppKit's characters for every key), not a bug, but nothing in the
API says so. **Workaround (2026-11-03):** `input::event_character`
gives every key but a modifier the character AppKit's event would carry
(`NSDeleteCharacter`, the `NS…FunctionKey` range), and osmena gives a
modifier key's own event its modifier flag (Shift's press carries
Shift, its release not), so the flags change reads the right way.

### C9: Blink cancels a drag whose `dragstart` handler hides the source from hit testing

A page that marks the dragged element on `dragstart` with
`pointer-events: none` (what most drag-and-drop code and libraries do,
alongside fading it) could not be dragged at all: the page saw
`dragstart` and then `dragend` a millisecond later, and no drag ever
reached the embedder. `MouseEventManager::TryStartDrag` dispatches
`dragstart` and then calls `DragController::StartDrag`, which, on the
legacy path, hit-tests the drag origin once more and returns false
unless the hit lands on the drag source; `pointer-events: none`
guarantees it does not, and `TryStartDrag` then dispatches `dragend`
itself and gives up. Nothing on the embedder's side is consulted, so
this is neither CEF's nor the windowless path's doing. Chromium's own
fix is the `GenerateDragOverlayBeforeDragStart` feature, which builds
the drag overlay before `dragstart` runs and skips the second hit test;
its comment in `runtime_enabled_features.json5` names this case. The
feature is `status: "stable"` in Chromium, so current Chrome handles
these pages, but it is not on in CEF 154's build.
**Workaround (2026-11-05):** `on_before_command_line_processing` appends
`--enable-blink-features=GenerateDragOverlayBeforeDragStart`. Verified
by driving a real drag of such an element: without the switch the drag
is cancelled at once, with it the drop zone gets `dragenter`, `drop`
and the source gets `dragend` with `dropEffect=move`. Remove the switch
on the CEF bump where the feature is on by default.

### C10: a media request left pending across a loss of focus fails when it is allowed

With a `CefPermissionHandler` that answers
`OnRequestMediaAccessPermission` later (returns true, keeps the
callback), calling `CefBrowserHost::SetFocus(false)` on the windowless
browser while the request waits makes the eventual
`Continue(requested_permissions)` fail: the page's `getUserMedia`
rejects with `AbortError: Failed due to shutdown` (Chromium's
`FAILED_DUE_TO_SHUTDOWN`, which `MediaStreamManager` reports when a
request is removed while its response is pending), also when focus
was given back before the answer. Seen on macOS (CEF 154) in all
seven runs with a scripted `set_focus(0)` 0.3 to 3 seconds into the
wait, and in one of two runs where the window really lost focus (the
other, blurred within a second of the request, was still granted
eight seconds later). Answers with no blur in the log succeeded after
waits of 0, 3 and 9 seconds, and a stream already granted survives
the blur. Each failing run logged `process_requirement.cc: Unable to
derive validation category for current process` from the browser
process within about a second of the blur; the line also appears at
other moments and may be unrelated. What removes the request was not
found, and nothing was reported upstream.
**Workaround (2026-11-17):** the question is a modal dialog of the
system's (osmena's `media_prompt`), answered inside the handler of the
event that reported the request, so the window's change of focus is
delivered after the answer. Do not turn the question into something
that stays open while events flow (a prompt in the chrome, an
asynchronous sheet) without settling this first.

### C11: `tabs.group` and `tabs.discard` on an Alloy-style tab crash the browser process

CEF resolves a windowless (Alloy-style) browser for the extension APIs
that take a tab id: one fallback in `ExtensionTabUtil::GetTabById`
finds it. Nothing else in Chromium knows such a browser: it is in no
`Browser` window and no `TabStripModel`. `chrome.tabs.group({tabIds})`
and `chrome.tabs.discard(tabId)` look the tab up, succeed, and then
reach for its tab strip; the browser process dies. Seen on CEF
154.0.34 (branch 8037), macOS, 2026-11-17: the test extension's last
record is the call, then the process is gone. CEF's maintainer has
said general tab API support for Alloy style is not planned. No
upstream issue found.
**Seen from an extension page (2026-11-18, macOS):** an
extension page opened as a tab gets its own Alloy tab id from
`chrome.tabs.getCurrent()`, and `chrome.tabs.group` on that id crashes the
browser process inside Chromium, after the page's other native calls return.
An id no tab has gets `No tab with id`, and a page with no script does not
crash. The crash is there with the bridge's code never called.
**Checked 2026-11-27 (real bundle, Chromium 156):** in both of the panel
suite's extension pages (`panel.html`, a window's panel, and `panel-tab.html`,
a tab's), four kinds of frame are extension contexts to Chromium (`getContexts`
lists them as `TAB` contexts of the extension): an `about:blank` frame with no
`src`, one with `src="about:blank"`, a `srcdoc` frame, and an `about:blank`
frame nested in the first. Each frame's `chrome` has no bridge and none of
`tabs`, `tabGroups`, `windows`, `sidePanel`, `commands` or `debugger`, so
`tabs.group` is not reachable from any of them. The same holds for the window
that `window.open('about:blank')` opens from the test extension's closer tab
(`closer.html`): no bridge and none of those namespaces; the window is closed
again. Not measured: a `window.open('about:blank')` from the panel pages, and a
frame inside a `srcdoc` frame. The panel suite checks the frames in
`frames_check` in `ci/side-panel/panel_checks.py`.

**Workaround:** a script ahead of each extension's service worker, and the
namespaces of each extension page, replace `chrome.tabs`, `tabGroups`,
`windows`, `commands` and `sidePanel`, on `chrome` and on `browser` (C19),
and answer from Nautilus's own model, so these calls never reach Chromium.
An extension page's namespaces are replaced at the first change to its
document, before its first script runs (`bridge/js/page_defer.js`). Since
2026-11-27 `tabs.group` and `tabs.ungroup` are answered: a tab group is one
of the browser's tab folders (`bridge/groups.rs`; `docs/bridge-protocol.md`,
"Messages Phase 7 adds"). `tabs.discard` asks the model to put the tab to
sleep, and Chromium's discard is never called. A context whose bridge cannot
be put in has the five namespaces refused rather than left Chromium's, and so
has any one of them whose install fails (`__nautilusRefuseNative`,
`bridge/js/refuse.js`).
**Blocks:** Chromium's own tab groups (their colours, `tabGroups.move`, a
group across windows); tab groups as folders do not need them.

### C12: the window and tab-strip APIs do not see Alloy-style tabs; `tabs.create` opens a Chromium window

`tabs.query`, `windows.getAll`, `windows.getCurrent` and
`tabGroups.query` list only the hidden management browser; no
`chrome.tabs` event fires for a Nautilus tab; a tab's `windowId` is -1
and its `index` -1. `tabs.get`, `scripting.executeScript`,
`tabs.sendMessage`, `tabs.update({url})`, `tabs.reload`,
`webNavigation` and `chrome.debugger` do work by tab id. The id is
Chromium's session id, different on every launch, and is not
`CefBrowser::GetIdentifier()`. `tabs.create` makes Chromium open a
Chrome-style window for about 100 ms before `StrayClient` moves its
URL into a Nautilus tab and closes it; the id it resolved with is dead
(`tabs.get` and `scripting.executeScript` on it hang or fail). No
upstream issue found; same cause as C11.
**Workaround:** the extension bridge (C11), with a tab-id table joined
from each tab's DevTools target id and `chrome.debugger.getTargets()`
called by a helper extension (`bridge/table.rs`). `chrome.tabs` and
`chrome.windows` are answered from the browser's own strip for every
bridged extension, in its service worker and its pages
(`docs/bridge-protocol.md`, "Messages Phase 5 adds"), and no bridged call
makes Chromium open a window.

### C13: `sidePanel.open` has nowhere to open

`sidePanel.setOptions` and `getOptions` store and return options.
`sidePanel.open({tabId})` rejects a Nautilus tab ("No tab with id") and
`open({windowId})` for the management window resolves and shows
nothing: the side panel is a feature of Chrome's browser window, and a
windowless tab has none. A call without a user gesture is refused
before either. No upstream issue found.
**Workaround (2026-11-27):** the bridge replaces `chrome.sidePanel`
whole and answers it from the engine (`bridge/side_panel.rs`,
`js/side_panel.js`), the panel is osmena's, docked in the browser
window, its page a windowless browser of Nautilus's own
(`TabHost::create_view`, `panel.rs`), and `runtime.getContexts` is
wrapped to report it as a `SIDE_PANEL` context. Chromium takes that
browser for a tab, so two things are put right by hand: the panel's
page is kept out of the tab-id table, and a message from it is given
without `sender.tab`. The same holds for every frame in that browser
(seen 2026-11-28, Chromium 156): a web page framed in the panel's page
that writes to the extension through `externally_connectable` has
`chrome.runtime.sendMessage` and `connect`, is delivered and answered,
and arrives in `runtime.onMessageExternal` with `sender.tab` naming the
panel (the panel page's address, `index` and `windowId` -1) beside the
frame's own `origin`, `url` and `frameId`. An extension that reads "no
tab" as "my own side panel" then answers its panel's frame as it
answers a tab, which is what kept the Claude extension's panel from
its handshake; the bridge takes the tab off that message too
(`js/runtime.js`, `docs/bridge-protocol.md`). A port's sender
(`onConnect`, `onConnectExternal`) is left as Chromium gives it.
A click on the action is decided by Nautilus, in
Chromium's order (the panel, then the popup, then `action.onClicked`).
If CEF ever
hosts extension side panels for Alloy browsers, the store and the
wrapper can go. **Blocks:** nothing while the bridge is in.

### C20: `sidePanel.open` cannot be held to a user gesture

Chromium rejects `chrome.sidePanel.open()` outside a user gesture
("`sidePanel.open()` may only be called in response to a user
gesture."). That is what an extension got from Chromium's own
`sidePanel` here whenever the bridge's was not in place (seen
2026-11-27, before the namespace was pinned: C19). A call the bridge
carries has no gesture the engine can see: a service worker has no
`navigator.userActivation`, and a click or a shortcut Nautilus delivers
to an extension (`action.onClicked`, `commands.onCommand`) is a message
to its worker, not an input event in one of its contexts. So Nautilus
does not ask for one (`docs/bridge-protocol.md`, "Messages Phase 6
adds": "No user gesture is asked for"), and an extension can open its
panel at any time, which Chrome would refuse. The same gap is why a
delivered click grants no `activeTab`. No upstream issue found: this is
the embedder's own delivery, not a fault of CEF's.
**Blocks:** matching Chrome's refusal. **Workaround:** none; the user
closes an unwanted panel with its close control, and switching the
extension off closes its panels.

### C14: CEF's external message pump is not asked for all of Chromium's work

With `external_message_pump` on, CEF asks for work through
`on_schedule_message_pump_work`, and the application's event loop
spins it when woken. CEF's header on `master` says the application must
also run the work unasked, about every 33 ms ("The application must also
schedule CefDoMessageLoopWork() calls when no callback is received",
`cef_browser_process_handler.h`); the 154 header does not say it.
The mechanism: CEF's `MessagePumpExternal::Run` stops after a 10 ms
slice with no callback, and Chromium's work deduplicator then takes a
`DoWork` to be pending and does not ask again. Related: CEF issue 2968
(the replace rule for delayed requests), and 4332 (a second starvation
in the same pump on macOS, fixed on master 2026-11-10).

Observed on macOS, CEF 154.0.34, with the window not in front (the
side-panel scripted run `ci/side-panel/run.sh pump`): extension calls
were not answered for seconds, and for the whole run in one case. With
the tick off, the instrumented build logged `no spin for 137354 ms; CEF
asked 0 time(s) since it ended; timer pending: false` and the latency
run did not finish (`task11/pump-tick0-run1`); a second tick-off run
failed the same way (`task12/tick0-control`). The replace rule with a
600000 ms interval, which leaves the timer pending and asks for nothing
sooner, also failed: two extension calls took 20005 and 20010 ms
(`task11/pump-tick600000-run1`). So a timer that CEF does not ask for,
at the interval the header names, is what cleared it.
**Workaround (2026-11-17):** the message pump runs CEF's work 30 times a
second when nothing else has asked, after every spin (`PumpScheduler`
in `engine.rs`: each delayed request is clamped to that interval, a
later request replaces the pending one, and the timer is armed after
every spin). Measured with `ci/side-panel/run.sh pump` (202 extension
calls each, the window unfocused): with the tick on, eight runs passed,
max 65 to 90 ms and p95 63 to 64 ms, and one failed (`task12/fix-run1`,
a hidden-tab stall); with it off, the two runs above failed. The
hidden-tab stall is a separate issue and is not upstream's: a tab behind
another is hidden, and a debugger's call to a hidden renderer waits for
the renderer's answer. Nautilus keeps a tab painted while an extension
debugs it: `bridge.js` (in a service worker) and `js/debugger.js` (in an
extension's page) report each `chrome.debugger` attach and detach,
and `bridge/debugger.rs` keeps the set. An earlier version keyed this on
CEF's DevTools-agent callback, which fires for the engine's own
`Target.getTargetInfo` probe at every tab's creation, so no tab was ever
hidden. The run that showed it logged, for each tab, `C1PROBE attached
TabId(1) hidden=false` and then `hide TabId(1) dev_tools_attached=true
was_hidden(1)=false` (2026-11-18, three tabs). No upstream report was
looked for. In a build with the `test-hooks` feature, `NAUTILUS_PUMP_TICK_MS=0`
switches the tick off to reproduce; `NAUTILUS_PUMP_LOG=1` reports a pump
that has not spun. The idle cost of the tick was about 0.5 % CPU and
416 wake-ups against 0.0 % and 201 without it (sampled in the session;
no log kept). Not tested: lost wakes in osmena's `WinitWaker::wake` and
App Nap, which the logs do not point to; no run was made with the
window focused. Re-check on a CEF bump whether the header still asks
for it.

### C21: a page's own permission control asks through a prompt that Alloy style ignores, and answering it traps

Chromium 156 has the `<usermedia>` and `<geolocation>` elements
(`HTMLUserMediaElement`, `HTMLGeolocationElement`). A click on one does
not call `getUserMedia`: it asks through Chromium's permission prompt
(`on_show_permission_prompt`), which reaches the embedder as
`CefPermissionHandler::OnShowPermissionPrompt`, not as
`OnRequestMediaAccessPermission`. This engine does not handle that
prompt, and Alloy-style CEF then ignores it, so the click did nothing
and, as far as was seen, the page is not told: Google Meet's "Use
microphone and camera" buttons, which are `<usermedia>` elements, did
nothing at all (seen 2026-12-03; the run log has the presses reaching
the page and no media request after them).

Handling the prompt was tried the same day: `on_show_permission_prompt`
reported the request to the model, and the user's Allow called the
prompt callback with `CEF_PERMISSION_RESULT_ACCEPT`. Chromium opened a
second prompt at once, and the process ended with a trap (exit 133, no
crash file of the system's) when the model's grant for the run accepted
that one too. This was on a locally built, ad hoc signed bundle; the cause
was not investigated further. So the elements are switched off
instead: `disable-blink-features=UserMediaElement,GeolocationElement`
(`DISABLED_BLINK_FEATURES` in `engine.rs`). With the elements off, a
site that checks for them is left with `getUserMedia`, which asks with
the dialog as before; not yet seen on Google Meet itself.
`navigator.geolocation` goes through the same prompt path and is
ignored, before and after.

No upstream issue found. **Blocks:** `<usermedia>` and `<geolocation>`,
which pages see as unknown elements. **Workaround:**
`DISABLED_BLINK_FEATURES` in `engine.rs`.

To re-check on a CEF bump: in a local build, remove both names from
`DISABLED_BLINK_FEATURES` and implement `on_show_permission_prompt` as
the trial did (report the request to the model; on Allow, continue the
callback with `CEF_PERMISSION_RESULT_ACCEPT`). Open a local page with
`<usermedia type="camera microphone">`, click it and allow. The bump has
fixed this if only one prompt is asked, the stream arrives, and the
browser goes on running. `NAUTILUS_CHROMIUM_SWITCHES` cannot do this: it
only adds names to a list switch and cannot take ours out of
`disable-blink-features`.

### C22: no way to give a new browser another browser's navigation entries

CEF can read a browser's navigation entries and cannot set them.
`CefBrowserHost::GetNavigationEntries` hands a snapshot of them to a
`CefNavigationEntryVisitor` (all of them, or the current one only), and
`GetVisibleNavigationEntry` returns the current one;
`CefNavigationEntry` has getters only (`GetURL`, `GetTitle`,
`HasPostData` and the rest). Nothing in the headers creates a browser
with a list of entries or adds an entry to one:
`CefBrowserHost::CreateBrowser` takes a URL, the browser settings, extra
information and a request context, and `CefBrowserSettings` has no field
for entries, so a browser starts with the one entry of the URL it is
created on. The `cef` crate's bindings say the same
(`ImplBrowserHost::navigation_entries` and `visible_navigation_entry`,
and no setter). Seen with CEF 156 (2026-12-04), from the headers
(`cef_browser.h`, `cef_navigation_entry.h`, `internal/cef_types.h`) and
the bindings of `cef` 156.7.0+156.0.31 for macOS arm64; nothing was run.
No upstream issue was looked for. **Blocks:** restoring a slept tab's
Back and Forward history (and a restored session's): a tab that was put
to sleep and woken has only the page it reloads. **Workaround:** none;
the loss is stated in the README's limitations, in the "Memory saved"
chip's popup ("Its Back history and anything typed in it were not
kept.") and in the note under the settings window's "Tab sleep" row ("It
reloads when shown and loses its Back history."). Re-check on a CEF bump
by looking for a call on `CefBrowserHost`, or a field of
`CefBrowserSettings`, that gives a browser its entries.

### C23: `getEventListeners` from the top document reports no listener of a frame's window

The DevTools console's Command Line API, in scope for a
`Runtime.evaluate` with `includeCommandLineAPI`, has
`getEventListeners`. Evaluated in a tab's top document,
`getEventListeners(window)` reports a `beforeunload` listener the page
added to its window; called with the window of a same-origin `<iframe>`
(reached through `window.frames`, its `document` readable), it reported
no `beforeunload` listener, though the frame's own script had added one,
while the same walk read that window's `onbeforeunload` property. Seen
with CEF 156 (2026-12-04) in `ci/memory/run.sh sleep`:
`unload-frame.html` (a listener in its frame) was put to sleep, and
`unload-frame-property.html` (the property in its frame) stayed awake.
The cause was not read from Chromium's source, and no upstream issue was
looked for. **Blocks:** nothing since 2026-12-08. It blocked seeing a
`beforeunload` listener inside a frame when the engine asks whether a
tab may sleep (`sleep_check.js`). **Workaround:** the check no longer
looks for handlers and no longer uses the Command Line API: it
dispatches a `beforeunload` event of its own making on each window it
can reach and reads whether a handler objected, which a frame's listener
answers like any other (`unload-frame.html` in `ci/memory/run.sh sleep`
stays awake). Kept for whoever reaches for `getEventListeners` again.

### C26: with shared textures, a GPU process that cannot start ends the browser

A windowless browser made with `shared_texture_enabled` has no software
fallback. Where the GPU process fails its initialisation, Chromium
launches it again in lesser modes; the last one exits at once
(`GPU process exited unexpectedly: exit_code=5`, three times) and the
browser process ends itself: `GPU process isn't usable. Goodbye.` (seen
2026-12-10, CEF 156: on CI's Intel macOS runner, and here with
`NAUTILUS_CHROMIUM_SWITCHES=use-angle=vulkan`). Without shared textures
the same failures leave the browser running. CEF reports nothing of the
GPU process's health; the launches are visible only through
`on_before_child_process_launch`. **Blocks:** choosing the paint path by
asking. **Workaround:** `gpu.rs`: shared textures only once the first GPU
process launched has painted a frame. Re-check on a CEF bump.

### C25: a windowless browser is given no pinch, and ignores a synthesised one

CEF has no call that hands a windowless browser a touchpad's pinch, and
`Input.synthesizePinchGesture` through DevTools answers with success and
changes nothing there, with a touch source or a mouse source, with or
without `--enable-pinch` (seen 2026-12-10, CEF 156, macOS; the page's
`visualViewport.scale` stayed 1). **Blocks:** Chromium's own pinch, which
runs on the compositor. **Workaround:** `pinch.rs`:
`Emulation.setPageScaleFactor` for the scale and a `scrollIntoView` on a
momentary element to put the pointer's point back, a round trip to the
page's main thread for each step, and an element added and removed that
a page's `MutationObserver` on the document can see. Re-check on a CEF
bump: a real gesture call would replace all of it.

### C24: the Payment Request sheet needs a Chrome window, which a windowless browser lacks

Chromium shows the Payment Request sheet only over the Chrome window that
holds the tab and only while that window is active. A windowless browser
is held by no Chrome window, so `PaymentRequest.show()` rejects at once
(within 10 ms, with a user gesture) with `AbortError`, "Cannot show
PaymentRequest UI in a preview page or a background tab". Before that,
`canMakePayment()` answers true for `https://google.com/pay`. Google Pay's
`pay.js` sees a Chrome user agent and `window.PaymentRequest`, takes that
path, and hands the rejection to the merchant as `CANCELED`, which is what
the user closing the sheet looks like, so the merchant's button did nothing.
Seen with CEF 156 on 2026-12-09 on a local page served from `localhost`.
The page loaded `pay.js` in its TEST environment and was driven through
the test control's `devtools` command (`Target.attachToTarget`, then
`Runtime.evaluate` with `userGesture`). The raw `show()` and
`loadPaymentData` both rejected that way. No upstream issue was looked for.

**Blocks:** the Payment Request API (`PaymentRequest`, and with it Secure
Payment Confirmation and payment handlers), which pages see as missing.
**Workaround:** `disable-features=WebPayments` (`DISABLED_FEATURES` in
`engine.rs`). With it, `window.PaymentRequest` is undefined, and `pay.js`
calls `window.open` on `pay.google.com/gp/p/ui/pay`. That opens as a tab
with its opener, and the run went on to Google's sign-in page there. A
payment was not completed: a scripted profile cannot sign in to Google.

To re-check on a CEF bump: run the same page with
`NAUTILUS_CHROMIUM_SWITCHES=enable-features=WebPayments` (an explicit
enable outranks the disable). The bump has fixed this if `show()` opens a
sheet rather than rejecting.

### C27: Chromium's passkey dialog asks the external pump for work hundreds of times a second

While the WebAuthn dialog ("Use a saved passkey for <site>", a native
Views window Chromium opens itself) is on screen,
`on_schedule_message_pump_work` is called with a delay of 0 about 200
times a second, against a handful a second otherwise, and every
`do_message_loop_work` then runs its full 10 ms slice. Seen with CEF 156
on 2026-12-10 on a local page calling `navigator.credentials.get` with a
user gesture (the test control's `devtools` command, as for C24), and in
the owner's browser on Schwab's passkey sign-in. Before osmena served a
wake once a pass of the event loop, each ask became a spin and winit's
macOS drain never returned to AppKit, so every window froze (stalls of 3
to 72 s and hangs "in pump/engine.spin" in the run log); with that rule
the browser stays usable and the main thread is busy for as long as the
dialog is up. Not looked into in Chromium's source: which of the dialog's
tasks asks. No upstream issue was looked for.

Beside it, and not a bug: in a bundle signed ad hoc, the passkeys of
iCloud Keychain and Touch ID are not offered. Chromium's FIDO log says
"Touch ID authenticator unavailable because keychain-access-group
entitlement is missing or incorrect": they need the
`keychain-access-groups` entitlement, which needs a signing identity from
Apple. A phone or security key through the dialog (hybrid needs Bluetooth,
and the bundle's `Info.plist` has no `NSBluetoothAlwaysUsageDescription`)
was not tried.

**Blocks:** nothing now; the main thread's time while the dialog is up.
**Workaround:** osmena's rule (its convention "An engine's wake is served
once a pass"). To re-check on a CEF bump: run the repro with
`NAUTILUS_PUMP_LOG=1` in a `test-hooks` bundle and read the rate of asks.

## egui and winit

### E1: IME is enabled only for egui's own text fields

egui-winit calls `set_ime_allowed(false)` whenever no egui widget has
keyboard focus, so winit sends no `Ime` events while the page has focus.
**Blocks:** composed input (CJK) in page text fields. **Workaround:** the
`Ime` arm in `BrowserWindow::handle_event` is ready; the engine side
(`ime_set_composition`, `ime_commit_text`) is implemented.

### E2: winit drops text inserted without a composition (emoji palette, dictation)

winit 0.30's macOS view turns `insertText:replacementRange:` into an
`Ime::Commit` only while it has marked text and IME is enabled
(`view.rs`, "Commit only if we have marked text"). The emoji palette
(Ctrl+Cmd+Space) and dictation insert their text that way, with no
composition before it, so what they insert is lost, in page fields
(where IME is off, E1) and in the address bar alike. **Blocks:**
inserting emoji from the palette and dictated text. **Workaround:**
none yet; the palette opens, and typing works. A fix needs either a
winit change or osmena taking over that method of winit's view.

### C15: a popup widget is never painted while two other windowless views are

With GPU compositing, each windowless view is read back through a
video capturer of its own (`CefVideoConsumerOSR`, made in
`CefRenderWidgetHostViewOSR::ShowWithVisibility`), and so is a popup
widget, the list of a `<select>`. While two tab views are visible
(not `WasHidden`: two windows, each showing a tab), a popup widget in
either gets `OnPopupShow(true)` and `OnPopupSize` and then no
`OnPaint(PET_POPUP)` at all, for as long as it is open;
`Invalidate(PET_POPUP)` only asks the same capturer for a frame and
changes nothing, and neither does lowering the other view's
`windowless_frame_rate`. With one visible view the widget paints,
with a second view hidden it paints, and with
`--disable-gpu-compositing` (frames through the software output
device, no capturer) it paints whatever is visible. The bridge's
hidden pages (16 by 16, one frame a second) count too, though not
one for one: a tab, the helper's page and a relay page, all visible,
still paint the widget, and the same three with a second window's
tab told it is hidden at `OnPopupShow` do not (2026-11-23, 4 opens of
4, where the same run without an extension painted every one). With
the pages told they are hidden as well, the widget paints, with two
windows and with three. So no count of visible views explains what
was measured; the only arrangement relied on is one visible view and
its widget. Nothing in CEF's two files is shared
between browsers, so the limit is expected to be in viz's capture;
it was not traced further. Seen with CEF 154 on Windows, on a local
page with one `<select>`, 2026-11-22; macOS was not tried and is
expected to be the same (the report of 2026-11-19 came from a Mac
with two profiles open). **Blocks:** every `<select>` (and any other
popup widget) whenever a second window is open. **Workaround:**
`popup_pause.rs`: from `on_popup_show(true)`, which comes before the
widget's capturer exists, to `on_popup_show(false)`, every other tab
view that is painting, in every window of every profile, is told it
is hidden (`was_hidden(1)`), and shown again after (`show_view`, see
C16). The bridge's hidden pages are told they are hidden when they
are made and never shown (`bridge/hidden_page.rs`, since 2026-11-23;
for one day before that they were paused with the tabs). The cost:
while a list is open the other windows keep their last frame, and
their pages see `visibilitychange`. A windowless browser added later
must be listed there (`track`) or be hidden for as long as it lives,
or it brings the fault back. **Still open (2026-11-23):** with four
windows, each showing a tab, and no extension, the list was announced
and never painted in 4 opens of 4 though the three other views were
paused; with three windows, with and without an extension, it painted
every time. Not traced.

### C16: a windowless view shown again after its surface was evicted never paints

While a windowless view is hidden (`WasHidden(true)`) Chromium may
evict its surface: `CefRenderWidgetHostViewOSR::is_evicted_` reads
true for it. It does so as soon as two other windowless views are
showing, whatever they are: two other windows' tabs, or one other
window's tab and the extension bridge's pages (16 by 16, never
looked at, but showing until they are told otherwise). Told it is
shown again (`WasHidden(false)`, `Invalidate`), the evicted view
gets no surface: the page reads `visibilityState` as `visible`, runs
its timers, and receives no animation frame, no paint and no input,
for as long as it lives. It is the same with
`--disable-gpu-compositing`, so it is not C15's capturer. `WasResized`
at that moment brings the view back, and so does a real change of
size, unless a resize reached the view while it was hidden: CEF
allows one resize in flight (`hold_resize_`) and ends it at the next
frame, a hidden view has no next frame, and from then on every
`WasResized` only sets `pending_resize_`. `NotifyScreenInfoChanged`
asks for the same synchronisation without that hold and brings the
view back in every case tried. Seen with CEF 154 on Windows,
2026-11-23: in the owner's browser (two profiles' windows and Proton
Pass in each; every tab of the second profile dead after its first
turn behind another tab, both of its views with `hold_resize_` and
`pending_resize_` set, read from a dump with CEF's symbols), and in
scripted runs where a page counts its own animation frames (three
windows without an extension; two windows with one). One window with
an extension never showed it, which is why it waited for the day
every profile came into one process. macOS was not tried. **Blocks:**
every tab switch once two other views are showing. **Workaround:**
`delegate::show_view`, the one way a view is told it is shown again
(`TabHost::show`, the end of a popup widget's pause, a debugger
attached to a hidden tab): `was_hidden(0)`, `notify_screen_info_changed`,
`invalidate`. And the bridge's pages are hidden from the start, so
they hold no surface against the tabs.

### C17: the global request context is the profile a Chrome-style window last used

CEF gives the global request context (a browser created with no
request context, when `cache_path` is the root) the profile
`ProfileManager::GetInitialProfileDir` names
(`ChromeBrowserContext::InitializeAsync`, `GetPrimaryUserProfile`),
and Chromium answers that with `profile.last_used` from `Local
State`, not with `Default`. Chromium sets that preference from its
own Chrome-style windows, and the extension manager's hidden window
is one in every profile. So once a profile other than the default one
had been open and was the last to have such a window, the next
launch's global context was that profile: the default profile's tabs,
extension manager and bridge ran in `profile-<name>/`, sharing its
cookies, storage and extensions with that profile's own windows, and
`Default/` was not opened at all. Seen with CEF 154 on Windows,
2026-11-23: the owner's Personal (default) and Work windows signed in
to the same Google account, `Default/` not written since the start
while `profile-work/` was, `profile.last_used` reading `profile-work`;
and in scripted runs on a scratch `--data-dir` (default, then work,
then default again: the third run wrote 49 files under
`profile-work/` and none under `Default/`). macOS was not tried; the
code is not per platform. **Blocks:** separate profiles, from the
second launch after another profile was open. **Workaround:**
`--profile-directory=Default` in `on_before_command_line_processing`,
which Chromium reads before the preference. Re-check on a CEF bump
with the three runs above.

### C18: a feature switch appended in `OnBeforeCommandLineProcessing` replaces CEF's own list

CEF's Chrome bootstrap puts features of its own in `disable-features`
before it calls the application's `on_before_command_line_processing`,
and `CefCommandLine::AppendSwitchWithValue` replaces a switch's value.
An embedder that appends `disable-features=<anything>` there, even a
name Chromium does not know, drops CEF's list, and the browser process
dies with an access violation inside `cef::initialize`. Seen with CEF
154 on Windows (2026-11-23: every run with
`NAUTILUS_CHROMIUM_SWITCHES=disable-features=...` exited 139 before a
page loaded; the segfault noted under C6's diagnosis runs may be the
same). Which of CEF's features is the fatal one was not looked for.
**Blocks:** nothing, with the workaround. **Workaround:**
`add_to_list_switch` in `engine.rs` reads the switch's value and
appends to it; the feature defaults (`DISABLED_FEATURES`) and the
environment hook's four list switches go through it. Never
`append_switch_with_value` on `enable-features`, `disable-features`
or the two `blink` lists. Re-check on a CEF bump by running with
`NAUTILUS_CHROMIUM_SWITCHES=disable-features=NoSuchFeature`.

### C19: a namespace the bridge pins stops Chromium's update of that context's APIs at the pin

The bridge replaces `chrome.tabs`, `chrome.windows`, `chrome.tabGroups`,
`chrome.commands` and `chrome.sidePanel` in every context of a bridged
extension, and the same names on `browser` (below), and makes each
property but `commands` non-configurable (`pin` in `bridge/js/core.js`,
for `define` and `js/side_panel.js`), because Chromium defines every
API on `chrome` again in each live context whenever the set of
extensions or an extension's permissions change, and a configurable
property would be Chromium's own once more. `commands` is replaced
another way, which costs nothing (below, "`commands` is not pinned").

**Read in Chromium's source** (tag `156.0.8078.100`, the milestone of
the `cef` pin; `extensions/renderer/native_extension_bindings_system.cc`,
`NativeExtensionBindingsSystem::UpdateBindingsForContext`, and
`extensions/renderer/feature_cache.cc`): for an extension context the
function walks `feature_cache_.GetAvailableFeatures(...)`, which
`FeatureCache` keeps sorted by feature name (`std::ranges::sort(
features.available_features, std::ranges::less{}, &Feature::name)`),
and for each calls `chrome->SetLazyDataProperty(...)`; at the first one
that fails it logs and **returns**:

```
if (!set_accessor(accessor_name)) {
  LOG(ERROR) << "Failed to create API on Chrome object.";
  return;
}
```

(line 769, the line the browser's log names). `SetLazyDataProperty`
fails on an own property that is not configurable. So in a context the
bridge has been put into, every later update redefines the APIs whose
names sort before the first pinned one and stops there: `sidePanel`
where the extension has that permission, else `tabGroups`, else `tabs`
(until 2026-11-27 `commands` was pinned too, and for every extension
that declares a command the update stopped there, after `action`,
`alarms`, `bookmarks`, ...).
The loop over the developer-mode-restricted features and the
`browser.devtools` accessor, both after it in the function, are not
reached either, nor is `browser`'s own property of the pinned name
(each API is set on `chrome` first, and the function returns there). What a context already had is untouched: the lazy
properties set when the context was created stay.

**Seen (2026-11-27, `panel.sh groups`, the bundle on CEF 156):** an API
that becomes available to a live context later (an optional permission
granted through `permissions.request`) appears on `chrome` in that
context only when its name sorts before the first pinned namespace;
one that sorts after it does not appear until the context is made again
(the worker restarts, the page reloads). The test extension
(`ci/side-panel/panel-ext`: `sidePanel`, `tabGroups`, a command, and
`"optional_permissions": ["cookies", "storage"]`, neither of which has a
permission warning, so Chromium asks the user nothing) asked for both.
From its worker the request was refused: `This function must be called
during a user gesture`. From one of its pages (`grant.html`, in a tab)
it was granted, in the handler of a click the worker sent that page
through the extension's own `chrome.debugger`
(`Input.dispatchMouseEvent`, which Chromium takes for a user's:
`event.isTrusted` was true). Afterwards `permissions.contains` answered
true for both, and in the live worker and in the live page
`chrome.cookies` was an object (`cookies` sorts after `commands` and
before `sidePanel`) and `chrome.storage` was `undefined` (`storage`
sorts after `sidePanel`). With `commands` pinned, as it was until that
day, `cookies` would have been cut off too. The log line itself is in
the scripted runs' browser logs
(`native_extension_bindings_system.cc:769`).

**`commands` is not pinned (2026-11-27).** `js/commands.js` calls the
core's `defineInPlace`: the property is left as Chromium made it, on
both globals, and Chromium's own `chrome.commands` object (which
`browser.commands` also is) has every member replaced in place, each
not configurable and not writable. On an update Chromium defines the
property again and goes on to the next name; the property then answers
the context's one cached object for the API (`BindingAccessor`, below),
which is that same object with the bridge's members in it. Seen in the
same run, in the test extension's worker: the property configurable on
`chrome` and on `browser` before and after a second extension was
installed mid-run, `browser.commands === chrome.commands`, the object
and its `getAll` and `onCommand` identical before and after,
`commands.getAll` answered by the bridge, and the declared command
delivered to `commands.onCommand` both before and after. Chromium's
object let every member be replaced: no fallback was taken. The
fallback is the pin (`defineInPlace` calls `install` when a member
cannot be replaced), because `onCommand` must be the bridge's or a
shortcut the browser took from the page reaches nobody. Only `commands`
is done this way: none of its own functions does harm if one were left,
which is not true of `tabs`, `windows`, `tabGroups` and `sidePanel`
(C11 to C13), whose replacement stays one pinned object.

**`browser` is bridged with `chrome` (read, seen, fixed 2026-11-27).**
The same function defines every API a second time on a global `browser`
object in an extension context, ungated (`if (extension &&
extension->is_extension()) { set_accessor_on_browser = true; }`; the
feature `kExtensionBrowserNamespaceOnWebPages` gates it only for web
pages), with the same `BindingAccessor`:

```
v8::Maybe<bool> browser_success = (*browser)->SetLazyDataProperty(
    v8_context, api_name, &BindingAccessor, api_name);
```

`BindingAccessor` answers `GetAPIHelper(context, api_name)`, the
context's one cached object for that API (`data->api_object`). So
`browser` is another object than `chrome`, and `browser.<name>` is the
object `chrome.<name>` is: until the bridge replaces the property on
`chrome`, after which `browser.<name>` was still Chromium's own. Seen
on 2026-11-27 in the bundle (CEF 156, `panel.sh panel` and `groups`
before the fix, the test extension's worker, both panel pages, and
again after a second extension was installed mid-run): `browser` is an
object and not `chrome`; `browser.tabs`, `windows`, `tabGroups`,
`commands` and `sidePanel` were not `chrome`'s, each a configurable,
writable data property; `browser.tabs.query({})` answered Chromium's one
tab (the hidden management browser, in a Chromium window id) where
`chrome.tabs.query({})` answered the strip's two. `browser.runtime` is
`chrome.runtime` (the same object: `getContexts`, `onMessage`,
`onConnect`, `sendMessage` and `connect` are the same), and
`browser.debugger` is `chrome.debugger`. This held on `main` since the
Chromium 156 bump, for `tabs` and `windows` too: an extension built on
a layer that prefers `globalThis.browser` reached C11, C12 and C13
through it.

The fix is in the one place a namespace is replaced (`pin` in
`bridge/js/core.js`, which `define` and the hand-written
`js/side_panel.js` both call): the replacement is defined on `chrome`
and the same object on `browser`, each property not configurable and
not writable; where a property cannot be redefined, the object it holds
has every member replaced in place. What the bridge wraps on Chromium's
own `runtime` and `debugger` objects it wraps on the object itself, so
it holds for `browser` because the object is one; a context where
`browser.runtime` or `browser.debugger` were another object is given
`chrome`'s, with a logged error (`same` in `core.js`; not seen). The
fail-closed path (`__nautilusRefuseNative` in `js/refuse.js`)
refuses both globals with one object, pinned. On an update the function
above sets `chrome` first and returns at the first pinned name, so it
never reaches `browser`'s property of that name; the scripted runs
assert `browser.<name> === chrome.<name>`, the pin, and a
`browser.tabs.query` answered from the strip, in the worker and a panel
page before and after a second extension is installed mid-run
(`panel.sh panel`), and in `phase5.py`'s worker and page. A content
script has `browser` and `chrome`, and neither has any of the five
namespaces (seen in the same run), so nothing is replaced there.

**Blocks:** an optional permission taking effect in a live bridged
context without a restart of that context, when its API's name sorts
after the extension's first pinned namespace: after `sidePanel` for an
extension with that permission (`storage`, `system.*`, `tabCapture`,
`topSites`, `tts`, `webNavigation`, `webRequest`, ...), after
`tabGroups` or `tabs` for the others (seen for `storage`).
**Workaround:** `commands` is out of the way (above). A different pin
was looked for in the source and there is none on `chrome` itself: only
a non-configurable own property makes `SetLazyDataProperty` leave a
property alone, and exactly that is the failure the function returns
on. The in-place replacement used for `commands` would lift the cut for
the other four as well, since Chromium's namespace objects accept
`Object.defineProperty` on their members (seen for `commands`); it is
not done for them, because a member of theirs that could not be
replaced would be a function of Chromium's left callable, and the
refusal would then have to pin after all. Re-check on a CEF bump: the
early `return`, the sort, that `chrome` is set before `browser`, that
the two share one object per API, and that the object survives a
redefinition of its property.

### C4: Chromium's extension dialogs crash a windowless browser

`chrome.webstorePrivate.beginInstallWithManifest3` (the store's "Add to
Chrome"), `chrome.management.uninstall`, and the enable prompts show
dialogs modal to the tab's native window (`ExtensionInstallPrompt` →
`constrained_window::CreateBrowserModalDialogViews` →
`GetModalDialogHost(parent)`); an off-screen browser has no native
window, the host lookup dereferences null, and the browser process
dies. Seen with CEF 154 on Windows (the user's crash of 2026-10-20,
resolved with CEF's release symbols). **Blocks:** Chromium's own install
and uninstall flows from store pages. **Workaround (2026-10-21):**
`store.rs` replaces those API methods in store pages' main frames with
ones that route the request to Nautilus's extension manager and answer
the page without a dialog.

## Toolchain and packaging

### T1: cargo-packager has no macOS helper-app support

cargo-packager builds a single-executable `.app`; CEF's layout (framework
in `Contents/Frameworks`, five helper apps) needs a custom step. **Blocks:**
the macOS `.dmg` through cargo-packager. **Workaround (2026-10-20):** the
bundle is laid out by `cargo xtask bundle-mac` without cargo-packager; a
`.dmg` would be `hdiutil` over that bundle.
