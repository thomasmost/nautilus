# Nautilus

A desktop web browser for macOS and Windows, written in Rust. Pages render
through Chromium, embedded with the Chromium Embedded Framework (CEF); the
window chrome (tab strip, address bar, settings) is drawn with egui. There
is no HTML in the chrome. Nautilus is the Chromium sibling of
[Paladin](https://github.com/thomasmost/paladin), which runs the same
chrome and model on the Servo engine: both are built on
[osmena](https://github.com/thomasmost/osmena), the shared shell, and
this repository holds only what is Chromium's.

## Features

- **The Launch Panel.** Ctrl+T (Cmd+T on macOS) and "+" open a panel
  over the window instead of a blank tab: a search-or-address field
  with the history and bookmark matches dropping down under it, and
  tiles beneath: the Google Drive files you opened last (after
  "Connect Google Drive"; only in builds made with a Google client id,
  see Local development), today's weather where you are (the panel asks
  the system for your location, which is what asks you about it; you
  can name a place on the tile instead), Ask Claude and Ask ChatGPT
  fields that open the question in a new tab, and the five sites you visit most. The gear opens the
  Launch Settings in the panel: the search engine (Google, DuckDuckGo,
  Bing, Brave, Kagi or custom), the question templates, the weather
  location and units, the Google account, and the tiles themselves,
  dragged to reorder or closed to remove. All of it is osmena's; the
  Google client id is this build's.
- **Chromium under the hood.** Pages render through Chromium (CEF 156),
  with its site isolation, sandboxless for now (see Known limitations). The
  chrome is drawn with egui; menus are the system's own popup menus.
- **Crashes stay in their tab.** Each page runs in one of Chromium's
  renderer processes. A renderer that crashes shows an error panel in that
  tab with the reason; every other tab keeps working.
- **Multi-select tabs.** Cmd/Ctrl-click and Shift-click select several
  tabs, then drag them together along the strip, onto another window's
  strip, or off the strip for a window of their own, or right-click to
  close them all, move them to a window, or open them in another
  profile. A folder is dragged by its chip the same way (osmena's README
  has the rules and the limits).
- **Profiles.** Each profile has its own settings, cookies, and local
  storage, and a name, a colour and an avatar. The avatar at the
  toolbar's end opens the Profiles menu (also in the macOS menu bar),
  shaped like Chromium's: Edit… customises the current profile, the
  other profiles sit under "Other Nautilus Profiles" and open in a
  window of their own (every profile's windows belong to the one
  Nautilus: one Dock icon, one menu bar that follows the profile in
  front, and Cmd+` goes through all of them), Add Nautilus Profile…
  makes one (name it, pick
  its theme colour and an avatar from the sea-creature or the assorted
  palette, choose whether to share the default profile's bookmarks and
  whether to copy the default profile's extensions; history is never
  shared), Open Guest Profile opens a throwaway "Guest" window whose
  profile is deleted when it closes, and Manage Profiles… lists every
  profile to open, edit or delete. Closing a profile's last window
  closes that profile and leaves the others; Quit quits them all, and
  the next start opens the profile that was in front (and the others
  that were open, when they bring their windows back). `--profile
  <dir>` picks one on the command line, and a tab can be handed to
  another profile from its context menu. Starting Nautilus while it
  runs opens a window (or the named profile, or the addresses) in the
  running one.
- **Your colour.** The profile dialog and the settings window offer a row
  of swatches that tint the tab strip and toolbar per profile.
- **Sleek by default.** No system title bar: the tab strip is the title
  bar, with the window controls at its end. "Use the system title bar and
  borders" in Settings brings the frame back.
- **Chrome extensions.** Install from the Chrome Web Store (click
  "Add to Chrome" on an extension's page, pick "Install the extension
  on this page" from the puzzle-piece menu, or paste its URL or id into
  Settings) or load
  an unpacked directory; pin them to the toolbar, where their popups
  open under the button; switch them off or remove them in Settings.
  An extension's side panel (`chrome.sidePanel`) opens docked at the
  right of the window under a header with its name and a close
  control, from the extension itself, its toolbar button or its
  keyboard shortcut; a toolbar button without a popup clicks through
  to the extension; a shortcut an extension declares works unless a
  Nautilus shortcut has the keys, and Settings lists them, each with
  a checkbox that switches it off and leaves its keys to the page.
  Extensions see Nautilus's own tabs and windows, and a tab group an
  extension makes is a tab folder in the strip. The panel, the folders, the
  keymap and the Settings list are osmena's (its README has that
  behaviour); here the panel's page is one more off-screen Chromium
  browser and `chrome.tabs`, `windows`, `tabGroups`, `sidePanel` and
  `commands` are answered by the extension bridge
  (`docs/bridge-protocol.md`).
- **Session restore.** "Continue where you left off" brings the windows
  and tabs back where they were (tabs load when first shown, after a
  look at each in turn, half a second apart, for its title and
  favicon); after a crash a bar offers the last session; the update's
  restart restores it too.
- **Downloads.** Files go to the Downloads folder (or the one Settings
  names) under their names; a button at the toolbar's right end fills a
  ring as they arrive and opens a list (Ctrl+J) with pause, resume,
  cancel, open, show in folder, retry and clear; quitting mid-download
  asks first. A download goes on when its tab is closed, and a tab opened
  only for a file closes itself.
- **Page zoom.** Ctrl and + or − (or the wheel) zoom the page through
  Chromium's steps; every tab on the site follows and the site remembers
  its level; a chip beside the address bar shows it; Ctrl+0 resets.
- **Blocked sites.** A per-profile list of websites the browser refuses
  to show, by registrable domain; a tab's menu blocks a site behind a
  confirmation, the settings window lists and unblocks them. Chromium's
  before-browse hook cancels links, scripts and redirects to a blocked
  site before any request; the shell stops typed addresses. The tab
  shows a block page instead (osmena).
- **Find in page.** Ctrl+F opens a bar at the top right of the page;
  Chromium highlights every match as you type and scrolls to the active
  one, with the count beside the field; Enter and F3 step forward,
  Shift+Enter back, "Aa" matches case, Escape closes.
- **Bookmarks.** The star beside the address bar (or Ctrl+D) bookmarks
  the page and opens a popover to name it, pick its group, or remove it;
  the bookmarks bar (Ctrl+Shift+B) shows the "Bookmarks bar" group as
  chips with favicons and the other groups as drop-downs; the Bookmarks
  menu imports and exports an HTML bookmarks file; bookmarks appear
  among the address bar's suggestions with a star.
- **Tab folders and bookmark groups.** Fold a selection of tabs behind
  one chip in the strip, with a name and an icon of your choosing, open
  a new tab straight into a folder from its chip's menu, or bookmark a
  selection as a named group to reopen from the menu.
- **Chromium's right-click menu.** Open a link in a new tab or window,
  save or copy it, copy or save an image, loop a video, copy, paste, or
  search selected text, print, view the source, or inspect an element in
  Chromium's developer tools; Ctrl-click and middle-click open links in
  background tabs, Shift-click in a new window.
- **Search from the address bar.** Text that is not a URL is searched,
  with Google unless Settings names another engine.
- **Your default browser (macOS).** The bundle declares itself a web
  browser, so System Settings lists it under "Default web browser"; while
  it is not the default a bar under the toolbar offers to make it so
  (Make default, Don't ask again, Not now), and Settings has the same
  button. Links clicked in other apps, and pages opened with Nautilus
  from the Finder, open as tabs.
- **Keyboard first.** Every control is a command with Chromium's shortcut
  (Cmd for Ctrl on macOS), chords work even while the address bar has
  focus, and Settings remaps them the way a game's controls screen does:
  a primary and a secondary slot per action, click and press. A page's
  own shortcut comes first (Cmd+F in a document editor is the editor's
  find), except for the keys that open, close and switch tabs and
  windows or quit; osmena's README has the rule.
- **Engine-agnostic design.** Only one crate imports CEF, and it implements
  osmena's `Engine` trait; the model and the UI are osmena's, shared with
  Paladin and unit-tested without an engine.

## Stack

| Layer     | Choice                                                            |
| --------- | ----------------------------------------------------------------- |
| Language  | Rust 1.97.1 (pinned in `rust-toolchain.toml`), edition 2024       |
| Engine    | Chromium 156 through CEF (the `cef` crate 156.7): the stock binary for developer builds, CEF 156.0.31 built in `ci/cef/` with H.264 and AAC for stable; confined to `crates/nautilus-engine` |
| Shell     | [osmena](https://github.com/thomasmost/osmena): the model, the egui 0.34 chrome on winit 0.30, the settings window, pinned by git revision |
| Chrome GL | osmena's glutin surface (Chromium paints off screen, so the chrome owns the GL context) |
| Pages     | CEF off-screen rendering. On macOS each tab's frame is a shared texture of Chromium's GPU process, copied on the GPU into a texture of the window's own (`accel.rs`); on Windows each tab paints BGRA frames that osmena draws as a texture |
| Packaging | `cargo xtask bundle-mac` for the macOS `.app` (CI zips it), cargo-packager's NSIS installer on Windows |
| CI        | GitHub Actions on macOS and Windows runners                       |

## Workspace layout

```
crates/
  nautilus-engine/  CEF glue: osmena's Engine and TabHost over CEF, handlers -> events, frames
  nautilus/         The binary: the Brand, Chromium's process preamble, the command line, packaging metadata
ci/                 CI scripts and pages, and the CEF build (`cef/`)
xtask/              `cargo xtask icons` (osmena's icon task for logo.svg -> icns/ico/png)
assets/
  logo.svg          The shell logo (pure vector)
  icons/            Generated from logo.svg; committed
docs/
  design-plans/     Approved designs
  upstream-issues.md
```

## Local development

The Launch Panel's Drive tile needs a Google OAuth client id at build
time: set `NAUTILUS_GOOGLE_CLIENT_ID` in the environment to the id of a Google Cloud
"Desktop app" client (it is not a secret) and build; CI reads the
repository variable of the same name. Without it the build has no
Drive tile and nothing else changes.

The model, chrome, and winit application come from the osmena crates,
pinned by git revision in the workspace `Cargo.toml`. To change them
alongside Nautilus, check osmena out next to this repository and patch the
source to it in `~/.cargo/config.toml` (osmena's README has the table);
then bump the `rev`s here once the change is pushed.

Prerequisites: a Rust toolchain via `rustup` (the pinned version installs on
first `cargo` run), and the tools that build CEF's C++ wrapper library:
CMake and Ninja on `PATH`, plus a C++ toolchain (Xcode Command Line Tools
on macOS; Visual Studio 2022 Build Tools with the "Desktop development with
C++" workload on Windows). No Python, LLVM, or GStreamer.

The `cef-dll-sys` crate's build script downloads the CEF binary distribution
(about 420 MB on Windows) into its `OUT_DIR` unless `CEF_PATH` points at a
shared copy, which survives `cargo clean` and is reused by every checkout.
To set one up once:

```sh
cargo install export-cef-dir --version 156.7.0 --locked
export-cef-dir --force ~/.local/share/cef        # downloads and unpacks
export CEF_PATH=~/.local/share/cef               # add to your shell profile
```

To build against the CEF of the stable channel instead (H.264 and AAC,
built from `ci/cef/`), download its archive from the release
`cef-156.0.31-r1`, the one this tree's pin names (`python3 -I
ci/cef/build.py tag` prints the tag), rename it to the stock name, and
export it. Run the first command from the repository root, before
changing directory:

```bash
name=$(python3 -I ci/cef/build.py name --target macos-arm64)
mkdir -p ~/.local/share/cef-custom && cd ~/.local/share/cef-custom
gh release download cef-156.0.31-r1 --repo thomasmost/nautilus \
  --pattern cef-macos-arm64.tar.bz2 --dir download
mv download/cef-macos-arm64.tar.bz2 "$name"
export-cef-dir --force --archive "$name" \
  ~/.local/share/cef-156-codecs
export CEF_PATH=~/.local/share/cef-156-codecs
ls "$CEF_PATH" | grep -c '^156\.'
```

The last command must print 0: a directory named for a CEF 156 release
under `CEF_PATH` would make `cef-dll-sys` download the stock build. The
rename is needed because `export-cef-dir --archive` reads the version
from the stock file name. The other two archives are
`cef-macos-x64.tar.bz2` and `cef-windows-x64.tar.bz2`, with `--target`
set to match.

On Windows the build copies the CEF runtime files (`libcef.dll`, the
`.pak` resources, `locales/`, and the rest) next to the binaries in
`target/<profile>/`, so `cargo run` works from the tree.

On macOS Chromium runs only from an app bundle (the framework and its
helper apps have to sit at fixed places around the executable), so
`cargo run` cannot start it there. Build the bundle instead and run it:

```sh
cargo xtask bundle-mac            # builds the release binaries first
open target/release/Nautilus.app  # or, with arguments:
target/release/Nautilus.app/Contents/MacOS/Nautilus --profile dev https://example.com
```

1. **Build and run:** `cargo run` (Windows) or the bundle (macOS, above)
   opens a window at the homepage. Pass URLs to open them as tabs, or
   `--profile <name>` to use another profile.
2. **Icons:** edit `assets/logo.svg`, run `cargo xtask icons`, and commit
   the regenerated files in `assets/icons/`. CI fails if they are stale.

> The first build compiles CEF's `libcef_dll_wrapper` with CMake (a minute
> or two) and then Nautilus's own crates. Incremental builds take seconds.

Profiles live in `~/Library/Application Support/Nautilus/profiles/<name>/`
on macOS and `%APPDATA%\Nautilus\profiles\<name>\` on Windows, holding
`settings.toml` (homepage, new-tab URL, chrome colour) and a `chromium/`
directory. One Chromium runs every profile, and it keeps them all under
one directory, the default profile's `chromium/`: the default profile's
cookies, storage and cache are that directory's `Default/`, and another
profile's are `profiles/default/chromium/profile-<name>/`. A profile's
own `chromium/` holds its extensions (`chromium/extensions/`). A build
from before this (one Nautilus process per profile) kept each profile's
Chromium data in its own `chromium/Default/`; it is moved to its new
place the first time the profile opens, which on Windows signs the
profile out of websites once (Chromium encrypts cookies with a key kept
beside its root directory, and the profile changes roots). One Nautilus
runs per data directory: the hidden `--data-dir <dir>` keeps profiles
under `<dir>` instead, for a second Nautilus beside the first.

## Tests

- `cargo test --workspace` — unit tests in `nautilus-engine` (frame
  composition, key mapping, the facts a view reports, and a test that
  reads the sources and fails on a CEF handler method outside the guard;
  nothing starts Chromium). The model, chrome,
  and routing tests live in osmena.
- `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all --check` — what CI runs.
- `python3 -I ci/cef/build.py --self-test` — the CEF build's pure steps on
  sample data: the build year, the `.sha1` comparison, a real two-member
  tar, the stop of a fake ninja, and `stage`'s marks with fake steps. It
  needs no build and no network, and prints `PASS` or `FAIL` for each
  check, then `RESULT PASS` or `RESULT FAIL (n)`. CI runs it in the `gate`
  job of every run.
- `bash ci/stable-latest-test.sh` — the trial of `ci/stable-latest.sh`, which
  decides whether a stable release is marked "latest" and where its notes
  start. Each of its 11 rows feeds release tags, one a line as the Release
  step reads them, and a run number, and checks the two lines the script
  prints. The rows cover an older rerun, a newer run, no stable release
  yet, malformed tags, the order of the numbers, and a last tag with no
  final newline. It needs no network and prints `RESULT PASS (11 rows)` or
  `RESULT FAIL (n of 11 rows)`. CI runs it in the `gate` job of every run.
- `cargo test -p xtask` — two tests in `xtask/src/cef_pin.rs` hold the
  `cef_version` of `ci/cef/pin.toml` to the `cef` crate's version in
  `Cargo.lock`. A CEF bump fails them until the pin and the lock agree.
- The codec test, `ci/codec-smoke.html`, which every stable build runs on
  each of its three targets. The page plays `codec-smoke.mp4`, two seconds
  of H.264 video and AAC audio, and sets its title to
  `codec smoke: PASS frames=N audio=M` only when frames and audio bytes
  were decoded. Its `FAIL` titles say why: the clip did not load or
  decode, `play()` was refused, it played with nothing decoded, or nothing
  happened for 15 s. A build against the stock CEF binary ends in `FAIL`,
  having neither decoder. CI sets `disable-accelerated-video-decode` in
  `NAUTILUS_CHROMIUM_SWITCHES`, so the software decoders are what is
  tested, and it launches up to three times. To run it by hand against a
  bundle, from the repository root:

  ```bash
  NAUTILUS_CHROMIUM_SWITCHES="disable-accelerated-video-decode,\
autoplay-policy=no-user-gesture-required" \
    target/release/Nautilus.app/Contents/MacOS/Nautilus \
    --data-dir "$(mktemp -d)" --exit-after 30 \
    "file://$PWD/ci/codec-smoke.html" 2>&1 \
    | grep -o '"codec smoke: [^"]*"'
  ```

  Its title is the quoted text after `codec smoke:` in the browser's log
  (`grep -o '"codec smoke: [^"]*"'`).
- `ci/side-panel/run.sh spike` (macOS, needs the bundle built with
  `cargo xtask bundle-mac --features test-hooks`) — the scripted
  run of the extension bridge: installs a test extension through the
  bridge's rewrite on a throwaway profile, restarts, and checks the
  bridge in its worker, an action click (sent through the test control,
  not the toolbar's button) delivered once to a stopped worker,
  `chrome.tabs.query` and the ids it returns, and that no extension call
  takes a second with the window unfocused. `pump` runs the last part
  alone. `reload` (I10) makes the worker attach a debugger to the background
  tab and reload the extension; `zombie` does the same with the extension
  list held during the reload, so that only the worker-target check can see
  it; `stop` stops the worker over DevTools while it holds that debugger and
  checks that nothing starts it for 90 s; `idle` holds a debugger until the
  worker is idle (or stops it when it does not idle within 120 s) and checks
  the same; `broken` (I11, I14) replaces the stored relay page with one that
  has no relay, closes the relay, and checks that the give-up keeps a
  debugged tab shown. Judge each by its exit status,
  not through a pipe: a browser launch that exits non-zero or by a signal,
  is still up 120 s after its `--exit-after`, or logs a panic, a fatal
  runtime error, a RefCell borrowed twice ("already borrowed" or "already
  mutably borrowed"), or browsers still open at shutdown fails the run.
- `python3 ci/side-panel/phase5.py` (macOS, needs the same bundle, about
  five minutes; judge it by its exit status, not through a pipe) — the
  scripted run of `chrome.tabs` and `chrome.windows` over the bridge. Its
  test extension (`ci/side-panel/ext/phase5.js`) listens for the tab and
  window events and runs the `main` suite (the query, the create, activate,
  move, id-addressed calls, the failed-closed methods, the events, an
  extension page opened as a tab, `windows.create`) and the `restore` suite
  (a deferred tab's first show). The owner's own Nautilus may run beside it:
  its windows are not counted. **Status:** on 2026-11-19, on the review-1 build
  (`31a7dd7`), three passes of `phase5.py` each exit 0 with 72 checks passing
  and none failing, and every regression mode exits 0 (`spike` 54 checks,
  `pump` 7, `reload` 7, `zombie` 21, `stop` 17, `idle` 9, `broken` 14, none
  failing). The browser no longer traps, the extension page is bridged and its
  calls are held for their tab and extension, the restored worker's first call
  is sent again once a relay listens, and an extension page reports its own tab
  id, so `sender.tab` carries the strip's fields. The relay page's port is
  adopted although the engine hosts that page in a tab. The status is described
  in `docs/bridge-protocol.md`, "The scripted run (phase5.py)".
- `ci/side-panel/panel.sh panel|groups|behavior|sample-global
  <dir>|sample-site <dir>` (macOS, needs the same bundle; judge each by
  its exit status, not through a pipe) — the side panel, tab groups and
  commands in the real window. `panel_checks.py` starts the browser
  through `run.sh serve` on a scratch data directory, with no DevTools
  port, loads its own test extension (`ci/side-panel/panel-ext`)
  through the test control, and reads what the extension's worker and
  pages report to its local server; it prints PASS or FAIL per check
  and captures the launched browser's window into
  `ci/side-panel/out/shots-<mode>/`, to be looked at. Every launch is
  judged as `run.sh` judges one (exit status, crash and leak markers).
  `panel` (about 170 s, then `HOLD` seconds, default 180, with the
  window panel left open for the steps by hand) checks
  `chrome.sidePanel` for a window and for a tab, its rejections,
  `getContexts`, the page's and the panel's widths, a tab's panel
  showing only with its tab, that the message a panel's page sends as
  it loads reaches the worker without `sender.tab`, `setOptions` and
  `window.close()` closing a panel, the action's click through the
  test control, a second window's panel, `browser.*` against
  `chrome.*`, a second extension (`ci/side-panel/popup-ext`) installed
  mid-run, a debugger attached from the panel's page to a background
  tab, and that it outlives that page when the panel is closed under
  it. It also reads the frames of both extension pages (the window's
  and the tab's) and of the closer tab: an `about:blank` frame with no
  `src`, one with `src="about:blank"`, a `srcdoc` frame and a blank
  frame inside a blank one, and the window its `window.open('about:blank')`
  opens; none may have the bridge or a bridged namespace. And it judges
  `runtime.sendMessage`'s argument shapes, after the hold (what Chromium
  does) and during it (what the bridge's hold does): Chromium accepts
  each valid shape, refuses each refused one, and the hold does the same.
  And a web page reaches the extension by external message
  (`externally_connectable`): `ci/side-panel/external.html`, which the
  harness serves at `http://127.0.0.1:47616`, runs in a frame of the
  panel's page with the sandbox attribute a real extension gives such a
  frame, at every load of that page, and once as a tab. Both must have
  `chrome.runtime.sendMessage` and `connect`, be answered as they load
  and later, and get an echo over a port; the framed one asks the
  panel's page for the tab beside it (`chrome.tabs.get`); the worker
  must see the framed page without `sender.tab` from its first message
  on, and the tab's with its `sender.tab` and the strip's `index` and
  `windowId`.
  `groups` checks `tabs.group`, `tabGroups.update`, `get`, `query`
  and `tabs.ungroup` with the calls an extension makes as it opens its
  panel, each read straight after the call before it, the group
  events' order, a declared command and `_execute_action` through the
  control's `extension_command`, that `chrome.commands` is Chromium's
  own object with the bridge's members and not pinned, before and
  after a second extension is installed mid-run, and what an optional
  permission granted to the running extension gives its live worker
  (C19). `behavior` launches twice on one kept data
  directory: the first sets `setPanelBehavior` and reads
  `side-panel-behavior.json`, the second calls nothing and a click
  must still open the panel. `sample-global` and `sample-site` take
  the directory of the side panel cookbook of that name from a
  checkout of GoogleChrome/chrome-extensions-samples
  (`functional-samples/cookbook.sidepanel-global` and
  `cookbook.sidepanel-site-specific`; run at its commit `7314683`),
  copy it with a probe added to its page, and click its action three
  times; `sample-site` needs `www.google.com` to load. **Status:** at commit `8801e91` (the code the final runs of
  2026-11-28 measured; the docs after it change no code): `phase5.py` 76
  checks, `run.sh spike` 54, `pump` 7, `reload` 7, `zombie` 21, `stop` 17,
  `idle` 9 (six runs, 9 each) and `broken` 14, all passing with every launch
  exiting 0; `groups` 59 and `behavior` 23, all passing. `panel` is NOT green
  on this commit: of five runs, three passed (173 checks each) and two failed
  (one check in one run; eleven in the other, from a first click that went to
  the worker and not to the panel, and the cold-start checks after it). Not
  explained yet; the status section of 2026-11-28 (the final round) has the
  signatures. The earlier counts of 2026-11-27 (`panel` 127) are superseded;
  the two samples last ran earlier that day, before the groups and
  commands work, with 11 and 22. Not in CI.
  No run presses a key or moves the pointer: the toolbar's button, a
  shortcut's keys and everything inside a panel are checklist item 25.
- `python3 -I ci/edit-keys/check.py` (macOS, needs the same bundle,
  about a minute and a half; judge it by its exit status, not through a
  pipe) — the menu bar's editing commands as a page gets them. It
  serves a page with a plain field, a field that takes Cmd+Z itself,
  a frame of the page's site and a frame of another site, starts the
  browser on it through `run.sh serve` with no extension, and sends
  each command through the test control's `page_command`, which enters
  the engine where the menu bar's pick does. Checked: one undo per
  command and the key seen going down and up once each by the page, in
  the main frame and in both frames, with the redo after it; the field
  with its own undo has its handler run once and Chromium's undo not
  at all; select all;
  cut, copy, paste and paste as plain text (Opt+Shift+Cmd+V, the menu
  bar's chord) as one event each (the page cancels them, so the
  clipboard is neither read nor written); delete, which has no key; a
  view told it has no keyboard, where the command is carried out with
  no key; and that the engine's log has one `sent as its key` line per
  command sent as a key, no more. No key is pressed and no pointer
  moved: the real key through the real menu bar, a choice from the
  page's context menu and a side panel's field are checklist items 7
  and 25. **Status:** on 2026-11-28, 31 checks passed and none failed;
  on the build before the fix 12 of the 30 it then had failed (no
  field saw a key, and the field with its own undo got Chromium's). Not in CI.
- `ci/diagnostics/run.sh [wedge] [panic] [block] [kill] [stall]` (macOS,
  the bundle built with `--features test-hooks`; judged by its exit
  status, never through a pipe; no name runs all five) — the diagnostics
  in the real browser. Five launches on scratch data directories, each
  with a fault induced through osmena's `OSMENA_TEST_FAULT`: a pointer
  press with no release, after which the Diagnostics panel is opened and
  a report saved, which must list the incident that healed it; a panic in
  a profile's turn (osmena's boundary, not inside a CEF handler), which
  must leave a report and a browser that goes on to its `--exit-after`; a
  main thread blocked for 20 s, which must have a hang report on disk
  before the block ends and both samples in it by the exit; a `kill -9`,
  which must leave a post-mortem within 30 s without the browser being
  started again; and a main thread blocked for 5 s, which must be
  recorded as a stall with its length, its phase and a sample of the
  threads, and as no hang. Exit status 0 when every check passes, 1 when
  one fails, 2 when the run could not be made. Not in CI.
  `DIAGNOSTICS_LOGS=<dir>`
  keeps the logs and the reports in `<dir>`; a failed run keeps them under
  `ci/diagnostics/out/failed-<time>/`. `python3 -I ci/diagnostics/run.py
  --self-test` checks the run's own judging on sample text, with no launch
  and no bundle. Run it after any change to a CEF handler, to `guard.rs`,
  or to the osmena revision. A page's console messages are logged under
  the target `web_page_text`, not the engine's own. They show on stderr
  under the default filter (`info`); `RUST_LOG=warn` hides them, and
  `RUST_LOG=web_page_text=debug` adds the debug ones. A page's warnings and
  errors are logged at info with "warning: " or "error: " before them,
  because osmena's recorder keeps every warning and error whatever its
  target. The run log (`diagnostics/run-*.log`) and the reports hold no page
  console message, no value a page or an extension sent, and no address
  beyond a location's reduced form (a `data:`, `mailto:` or other
  non-location address by its scheme alone). Each clean launch checks that
  the three lines `ci/smoke.html` writes with `console.log`, `console.warn`
  and `console.error` are on stderr and that their marker is in no run log
  or report. Every launch also opens `ci/smoke.html` with a marker in its
  query and a `data:` page with a marker in its address: its run log names
  both loads reduced, and no marker is in its run log or in any file of its
  diagnostics folder, the kill launch's included, and the smoke page's own
  title is in no file of it either. A launch that ends by `--exit-after`
  logs the tabs' titles on a second line under `web_page_text`, which must
  name the smoke page's title on stderr (osmena's quit line records each tab
  by its id, address and title's length only). A saved report lists the
  `data:` tab by its length and quotes no title.
- `ci/memory/run.sh [live] [released] [minimised] [sleep]` (macOS, the
  bundle built with `--features test-hooks`; judged by its exit status,
  never through a pipe; no name runs every mode) — the browser's memory
  and idle CPU, measured. It serves `ci/memory/pages` over
  `http://127.0.0.1`, starts the bundle on a scratch data directory with
  eight tabs (the last one shown), and prints each process kind's
  footprint from macOS's `footprint` (the browser, the GPU process, the
  renderers, the utilities; never RSS, which leaves out compressed and
  graphics memory). With `live`, that is 15 s after the start and again
  40 s later, then the browser process's CPU time over an idle minute,
  then the repaint tally of that minute: the frames the browser drew
  while idle and the causes osmena's log names for them (the lines of
  `osmena_shell::repaint`, read from the browser's output). It checks
  that the tally reached the run log, and after the second reading it
  notes the frames the engine let go and the textures the window let go,
  in both logs. It also prints, for the browser process and for the GPU
  process, each one's whole footprint divided over the seven hidden tabs
  (`footprint / hidden tabs`). That quotient is not a cost per tab: it
  includes the process's fixed cost. It bounds only the average that
  releasing all seven hidden tabs could free per tab from that one
  process, and it says nothing of the renderers. `--self-test` runs its
  parsing (the tally's included) and its page choice with no launch.
  `released` shows every tab once: a cycle of eight next-tab switches of
  the test hook, two seconds apart from 15 s after the start, the last
  of them back on the tab the run started on. It prints the footprints
  at 30 s, right after the cycle, and at 65 s, 36 s after its last
  switch, then checks the run log: every switch is logged, and by 65 s
  the frames and the textures let go are seven each, one per hidden tab
  (on macOS, where a view's pixels are kept on the GPU, seven frames and
  no texture). A release line after 65 s is noted and not counted. `minimised` makes
  the same cycle, minimises the window with a test fault at 35 s and
  restores it at 129 s, and reads the browser's CPU time over an idle
  minute from 64 s to 124 s: after the last release's scheduled time (59
  s, with 5 s of slack), and before the restore. It then checks the run
  log: the window said it was covered inside the minimised stretch, drew
  no frame while covered, said it was uncovered at or after the restore,
  and drew again. By the end of the stretch (129 s) every switch is
  logged, and the frames and textures let go are seven each, so the
  covered tab on show kept both. A covered and uncovered pair before the
  minimise, such as a start-up cover, is printed as a note and is not
  judged. **Baseline** (2026-12-04, before tab sleeping, Apple silicon,
  macOS 15.5, CEF 156, a 1024x768-point window (the shell's default)).
  The first reading, 15 s after the start: browser 179.0 MB, GPU 186.0
  MB, renderers 448.0 MB in 10 processes, utilities 47.0 MB in 2
  processes, total 860.0 MB. The second reading, 40 s later: browser
  181.0 MB, GPU 186.0 MB, renderers 446.0 MB, utilities 47.0 MB, total
  860.0 MB. The browser process's footprint divided over the seven
  hidden tabs was 25.6 MB at the first reading and 25.9 MB at the
  second; the GPU process's was 26.6 MB at both. Idle CPU, browser
  process: 2.8% of a core (1.64 s over 58 s), and 0.8% in the run just
  before it (0.47 s over 59 s), so a difference under about 2 points
  between runs may be noise; these are two samples, not a spread.
  **After the redraw changes** (2026-12-04, osmena `1e8d267`, the same 8
  tabs and window as the baseline; the changes are the spinner, the
  hidden views' paints, the context made current only when it is not,
  and the menu bar built on a change). The first run's footprints were
  browser 180.0 MB, GPU 185.0 MB, renderers 452.0 MB in 10 processes,
  utilities 46.0 MB in 2 processes, total 863.0 MB at the first reading
  (15 s after the start), and browser 258.0 MB, GPU 185.0 MB, renderers
  422.0 MB, utilities 46.0 MB, total 911.0 MB at the second, 40 s later;
  the browser process's footprint divided over the seven hidden tabs was
  25.7 MB at the first reading and 36.9 MB at the second. The browser's
  rise of 78.0 MB between those readings is unexplained: it came in the
  run whose idle minute drew the 43 frames below, and neither the second
  run (192.0 to 194.0 MB) nor the baseline (179.0 to 181.0 MB, as the
  Baseline paragraph states) showed it. The second run's footprints were
  browser 194.0 MB, GPU 186.0 MB, renderers 428.0 MB in 10 processes,
  utilities 48.0 MB in 2 processes, total 856.0 MB at the second
  reading, 40 s after the first (the first reading, 15 s after the
  start, was 879.0 MB in total, browser 192.0 MB). No change in memory
  is claimed from these two runs. Idle CPU, browser process: 0.9% of a
  core (0.50 s over 58 s) in the second run, and 1.0% (0.58 s over 58 s)
  in the first run just before it. The baseline's two samples are 2.8%
  (1.64 s over 58 s) and 0.8% (0.47 s over 59 s). The first run lies
  inside that range, 0.2 points above the lower sample and 1.8 points
  below the higher; the second lies inside it, 0.1 points above the
  lower and 1.9 points below the higher. Every difference is under the
  baseline's noise rule of about 2 points, so these runs show no
  improvement in idle CPU, and cannot show a change smaller than about 2
  points in either direction. The idle minute drew frames in the first
  run: 3 beats drew 43 frames, 27 with no cause named, 14 for the
  repaint request at `egui-0.34.3/src/context.rs:525` and 2 for "engine:
  page painted". The second run drew none (0 frames in the idle minute,
  to about a second at each edge). The tally names the 14 frames only by
  egui's own source line, not by a `chrome.rs` or `launch.rs` line or an
  engine event, so the caller is not identified; whether the spinner is
  that caller is not established, and the 27 unnamed frames are not
  identified. The tally is written on request: a one-off launch with
  `RUST_LOG=info` had none in its browser log or its run log, and the
  two full runs had theirs in both (the first 5 lines in the whole log,
  3 of them in the idle minute; the second 3 lines, all before it). **A
  minimised window** (2026-12-04, osmena `e126bfa`). The browser
  process's idle CPU with its window minimised was 0.54 s over 60 s
  (0.9%) and 0.51 s over 60 s (0.9%) in two earlier runs made while the
  check was being written, whose output was not kept, and 0.66 s over 60
  s (1.1%) and 0.58 s over 60 s (1.0%) in the two final runs, which had
  the same timeline. The checks rest on the two final runs, whose output
  was kept. In each of them the window said it was covered inside the
  minimised stretch (minimised at 15 s, restored at 85 s): at 15.9 s and
  at 16.1 s. Each had 0 tally lines while covered. The window said it
  was uncovered at 86.1 s and at 86.5 s, and each drew again, with one
  tally line after the uncover, which names `uncovered` among its
  causes. This session's one `live` run, window in sight, read 0.51 s
  over 58 s (0.9%). The minimised figures (1.1%, 1.0%, 0.9% and 0.9%)
  differ from it by 0.2, 0.1, 0.0 and 0.0 points; from the after-redraw
  figures (1.0% and 0.9%) by 0.2 points at most; from the baseline's
  2.8% by 1.7 to 1.9 points; and from the baseline's 0.8% by 0.1 to 0.3
  points. The baseline's own two samples (2.8% and 0.8%) differ by 2.0
  points. None differs by more than the noise rule's about 2 points, so
  no improvement is claimed. The differences from the baseline's 2.8%
  may be noise too, so no improvement over the baseline is claimed
  either. Unexpected: an earlier minimised run this session, before the
  check that the covered line lies in the minimised stretch was added,
  read 0.80 s over 60 s (1.3%). Its first covered and uncovered lines
  came before the minimise at 15 s (its tally lines after that uncover
  were at 12.4 s to 24.4 s), so it did not judge the minimise's stretch;
  its log went with its scratch directory and the cause is not
  established. The script now judges the minimise's own pair, the first
  covered line in the minimised stretch and the first uncovered line
  after it, and prints an earlier covered or uncovered pair as a note
  without failing on it. **After the frame release** (2026-12-04, osmena
  `885fc96`, nautilus `77425c2`, the same 8 tabs and window as the
  baseline). A view hidden for 30 s lets its frame go, and the window
  lets a texture go when it has not been drawn for 30 s. This run cannot
  show the texture release: the seven hidden tabs were never shown, so
  the window never drew them and holds no texture for them, and it
  logged none let go in either run. The engine's release could apply
  only to a hidden tab whose frame was painted at all first, and neither
  log says one was released. Run one, the first reading 15 s after the
  start and the second 40 s later: browser 179.0 MB, GPU 190.0 MB,
  renderers 450.0 MB in 10 processes, utilities 48.0 MB in 2 processes,
  total 867.0 MB; then browser 193.0 MB, GPU 187.0 MB, renderers 433.0
  MB in 10 processes, utilities 48.0 MB in 2 processes, total 861.0 MB.
  Its printed quotients were
  `browser footprint / hidden tabs: 25.6 MB -> 27.6 MB` and
  `gpu footprint / hidden tabs: 27.1 MB -> 26.7 MB`. Run two: browser
  180.0 MB, GPU 185.0 MB, renderers 453.0 MB in 10 processes, utilities
  47.0 MB in 2 processes, total 865.0 MB; then browser 181.0 MB, GPU
  185.0 MB, renderers 445.0 MB in 10 processes, utilities 47.0 MB in 2
  processes, total 858.0 MB. Its printed quotients were
  `browser footprint / hidden tabs: 25.7 MB -> 25.9 MB` and
  `gpu footprint / hidden tabs: 26.4 MB -> 26.4 MB`. Neither run's log
  has a `hidden views' frames released` line from the engine or a
  `textures let go, not drawn lately` line from the window, so neither
  gives a release time or a count. The browser's footprint rose by 14.0
  MB in run one (179.0 to 193.0 MB), an average of 2.0 MB per hidden tab
  of that difference, and by 1.0 MB in run two (180.0 to 181.0 MB), an
  average of 0.1 MB per hidden tab; the baseline rose 2.0 MB (179.0 to
  181.0 MB). The runs disagree, so no fall is claimed. Run one's rise is
  unexplained, as the 78.0 MB rise after the redraw changes was, and run
  two sits within the baseline's. The idle minute of run one drew no
  frame; that of run two drew 33 frames in 3 beats (22 with no cause
  named, 11 for `egui-0.34.3/src/context.rs:525`). Idle CPU, browser
  process: 1.4% (0.80 s over 59 s) and 0.9% (0.52 s over 59 s). One
  frame's size is not given: the window's scale factor is not in these
  runs. Not measured here: the texture release; the white moment of a
  tab shown again, which is left to the hand checklist; and the
  minimised window's active tab keeping its pixels. One `minimised` run
  after the change passed its checks; its figures are not recorded here.
  **The release, with every tab shown first** (2026-12-04, osmena
  `7382d19`, nautilus `626968b`, the same 8 tabs and window as the
  baseline). The measured code is nautilus `626968b`, the commit after
  `33d5dfc` that fixes the memory run's script and the release tests,
  with osmena `7382d19`. The bundle was rebuilt from a clean tree at
  that commit, with `--features test-hooks`, and the osmena crates were
  recompiled from the local checkout. Two `released` runs and one
  `minimised` run were made from it, all through `ci/memory/run.sh`, and
  all passed: exit 0 and RESULT PASS, with eight switches, and seven
  frames and seven textures let go by the second reading. Three earlier
  runs of the same modes, made from a working tree and not from a named
  commit, also passed: two `released` runs with browser falls of 216.0
  MB (405.0 to 189.0 MB) and 166.0 MB (354.0 to 188.0 MB) and one
  `minimised`. Run A and run B, each row at 30 s and then at 65 s. Run
  A: browser 403.0 MB and 189.0 MB, GPU 551.0 MB and 420.0 MB, renderers
  455.0 MB and 431.0 MB in 10 processes at both readings, utilities 47.0
  MB and 49.0 MB in 2 processes, total 1456.0 MB and 1089.0 MB. Run B:
  browser 353.0 MB and 194.0 MB, GPU 450.0 MB and 423.0 MB, renderers
  455.0 MB and 455.0 MB in 10 processes, utilities 45.0 MB and 45.0 MB
  in 2 processes, total 1303.0 MB and 1117.0 MB. The falls from the
  first reading to the second, each divided by seven (an average of a
  difference over the seven hidden tabs, not a cost per tab). Run A:
  browser 214.0 MB, 30.6 MB divided by seven; GPU 131.0 MB, 18.7 MB;
  renderers 24.0 MB, 3.4 MB; utilities a rise of 2.0 MB, -0.3 MB; total
  367.0 MB, 52.4 MB. Run B: browser 159.0 MB, 22.7 MB; GPU 27.0 MB, 3.9
  MB; renderers and utilities none, 0.0 MB; total 186.0 MB, 26.6 MB. The
  release lines, with each line's uptime in milliseconds as the log has
  it. Run A: the switches at 0015461 to 0029530; the frames let go at
  0048384 to 0059613 (7 lines); the textures let go at 0046610 to
  0058681 (7 lines). Run B: the switches at 0015453 to 0029566; the
  frames at 0047473 to 0059746 (7 lines); the textures at 0046673 to
  0058743 (7 lines). No release line came after 65000 ms in either run,
  so each sum is the whole run's. **What the falls show.** The two falls
  differ by 55.0 MB (214.0 and 159.0). That is the first readings' gap
  of 50.0 MB (403.0 and 353.0) plus the second readings' gap of 5.0 MB
  the other way (189.0 and 194.0). The fall is not claimed as the
  release's size, for two reasons. The first reading falls in the
  transient right after the cycle of switches, so the fall may include
  settling that the release did not cause. And the first readings of two
  runs of the same mode differed: by 51.0 MB in the earlier pair (405.0
  and 354.0), and by 50.0 MB in this pair. The second readings were 1.0
  MB apart in the earlier pair and 5.0 MB apart here. What both runs
  show, and no more: in each, the browser's footprint was lower at the
  second reading than at the first, the log holds seven frames and seven
  textures let go by 65 s, one per hidden tab, and eight switches.
  Neither run shows the release's size. From these runs it is inferred
  that the seven hidden tabs of the live runs were hidden before they
  first painted, so each held no frame and no texture (the record above
  says only that they were never shown and that the window held no
  texture for them), and that the Baseline's browser footprint never
  included frames for them. That is an inference, not an observation. No
  release line appeared in either live run, though seven tabs had been
  hidden for more than 30 s; the code releases any non-empty frame; and
  in the runs that show each tab first, these two, seven frames and
  seven textures go. The Baseline predates the release code, so for it
  the inference rests only on its having the same tabs and window as the
  live runs. **A minimised window, after the cycle.** The `minimised`
  run, made after the same cycle: the window was minimised at 35 s and
  restored at 129 s, and the idle minute ran from 64 s to 124 s. The
  last release is due from 59 s (the cycle's last switch, scheduled at
  29 s, plus the 30 s wait; the last release lines came at 59.6 s and
  59.7 s in runs A and B), and the minute starts 5 s after that, slack
  for the switch's own delay (the last switches of runs A and B were
  logged at 29.5 s and 29.6 s) and the once-a-second sweep. The minute
  ended before the restore. The window said it was covered at 36130 ms
  and uncovered at 130426 ms, 1.4 s after the restore. No tally line
  came while covered. One came after the uncover: 3 frames in one beat,
  2 for engine: page painted, 1 for uncovered, and 1 for
  `egui-0.34.3/src/context.rs:525`. By 129000 ms the log held eight
  switches, seven frames and seven textures let go. Idle CPU, browser
  process: 0.46 s over 60 s (0.8% of a core). This run's timings differ
  from the "A minimised window" record's (minimised at 15 s, restored at
  85 s), whose words stand as they are. The claims that this minute
  holds no release work, and that the earlier minute did overlap the
  releases, rest on the `released` runs' timings, in which frames and
  textures were let go between about 46.6 s and 59.7 s. This run's own
  release times are not printed, because `minimised` prints only its
  sums by the end of the stretch. The minute from 64 s to 124 s is
  scheduled after those releases, and the earlier run's minute, from 40
  s to 100 s, was scheduled across them. So its reading is not
  comparable with the earlier minimised reading of 1.0% (0.62 s over 60
  s). **The exact check, and what is not measured.** The check is exact
  on purpose, so a working release can fail it in two ways: a tab whose
  first paint lands after its 2 s on show may have no frame when it is
  hidden, so the count can be 6; and a paint that arrives after a
  release refills the frame, which the next sweep releases again, so the
  count can be 8. Either one fails the check; a looser bound would hide
  them, so none is used. It has passed 6 of 6 runs made: the three
  earlier runs and the three of this record. Not measured here: the
  white moment of a tab shown again, which is left to the hand
  checklist; Windows and X11; a window covered by another window instead
  of minimised; a tab already hidden behind another and then covered,
  which no run exercises; and one frame's size, so no arithmetic for one
  frame is given. **Tab sleeping.** `sleep` sets the test hook
  `OSMENA_TEST_TAB_SLEEP_SECS=20`, the time a background tab waits, and
  opens 19 tabs: three plain pages; a page playing a quiet tone, one
  playing it muted, and one with the tone loaded and not playing; a form
  with a field changed, and the same kinds of control untouched,
  including the controls whose value the browser makes itself (a range
  or a colour with no value, a date or a number that is not one) and
  selects whose default is not their first option; a field holding typed
  text with the keyboard, on a page that rewrites the field's default as
  it changes (React's way); a changed field inside an open shadow root;
  an empty field with the keyboard; five pages whose only sign of
  unsaved work is a `beforeunload` handler that objects when asked (a
  listener on the window, the window's `onbeforeunload` property, the
  body's `onbeforeunload` attribute, the property of a same-origin
  frame's window, and a listener added inside such a frame); a page
  whose `beforeunload` handlers, a listener and the property, do not
  object, as a site's are while nothing is unsaved; a PDF the server
  writes; and the tab on show. It reads the footprints 15 s and 47 s
  after the start. It checks from the run log that the eight sleepers
  (the three plain pages, the muted and the unplayed tone, the untouched
  form, the empty field and the page whose handlers do not object) were
  put to sleep; that ten stay awake for their reasons: the playing tone
  because it is playing sound; the changed form, the typed field, the
  shadow root's field and the five `beforeunload` pages whose handler
  objects because a form on it has unsaved edits, osmena's words, which
  stand for a page that objects to a `beforeunload` too; and the PDF
  because it shows a document, not a web page; that the tab on show is
  never asked about; that every page answered; and that the renderer
  processes fell by exactly one per tab put to sleep (a same-origin
  frame is in its tab's process). `GAPS` in `run.py`, the known gaps
  judged as asleep, is empty since 2026-12-08: the frame's listener was
  one until the page script began to ask each window. This is where the
  page script (`sleep_check.js`) is checked: in the pages it runs in.
  `--self-test` also runs the judging of the `released`, `minimised` and
  `sleep` runs on sample text, and checks that a log from a page script
  blind to `beforeunload` fails exactly the ten checks of the five pages
  it should keep awake, and that one from a script that takes a
  handler's presence for unsaved work fails the quiet page's check.
  **The tab sleeping record.** 2026-12-04, osmena `d8530b3`. The whole
  browser's footprint was 1139.0 MB at 15 s and 790.0 MB at 47 s, a fall
  of 349.0 MB, which includes the GPU process settling (244.0 MB ->
  165.0 MB). The renderers' footprint, the change the sleeps explain,
  went from 610.0 MB in 16 processes to 339.0 MB in 9, a fall of 271.0
  MB; that fall divided by the seven sleepers is 38.7 MB a tab. **The
  final run.** 2026-12-04, osmena `d8530b3`, nautilus `d56894d`: all
  four modes in one `ci/memory/run.sh`, exit 0, RESULT PASS, 51 checks.
  `live`: total 858.0 MB at 15 s and 828.0 MB 40 s later, browser 181.0
  MB and 183.0 MB, GPU 178.0 MB and 175.0 MB; idle CPU, browser process,
  0.43 s over 58 s (0.7% of a core), and no frame drawn in the idle
  minute. `released`: browser 353.0 MB -> 188.0 MB, with 8 switches, 7
  frames and 7 textures let go. `minimised`: idle CPU 0.43 s over 60 s
  (0.7%); the window said it was covered at 36179 ms and uncovered at
  129683 ms, and no tally line came while covered. `sleep`: the whole
  browser 1121.0 MB -> 790.0 MB, a fall of 331.0 MB (GPU 232.0 MB ->
  154.0 MB); the renderers 606.0 MB in 16 processes -> 339.0 MB in 9, a
  fall of 267.0 MB, 38.1 MB a tab over the seven sleepers. These are
  this run's figures; the tab sleeping record above is an earlier run's
  and stands as it was measured. This is one run of each mode. Both idle
  CPU readings (0.7%) are 0.1 points under the Baseline's lower sample
  (0.8%) and 2.1 points under its higher one (2.8%), about the 2.0
  points by which the Baseline's own two samples differ; by the
  Baseline's noise rule of about 2 points, no improvement in idle CPU is
  claimed from them. **After the final review's fixes.** 2026-12-04,
  osmena `d8530b3`, nautilus `6efaf74`, which follows the final review's
  fix of the engine, `216a6b6` (a `beforeunload` handler keeps a tab
  awake, a page's yes is checked against a fresh reading, a popup stays
  awake while its opener is open), and adds the five `beforeunload`
  pages: all four modes in one `ci/memory/run.sh`, exit 0, RESULT PASS,
  60 checks. `live`: total 887.0 MB at 15 s and 855.0 MB 40 s later,
  browser 184.0 MB and 185.0 MB, GPU 188.0 MB and 188.0 MB; idle CPU,
  browser process, 0.48 s over 58 s (0.8% of a core), and no frame drawn
  in the idle minute. `released`: browser 353.0 MB -> 204.0 MB, with 8
  switches, 7 frames and 7 textures let go. `minimised`: idle CPU 0.50 s
  over 60 s (0.8%); the window said it was covered at 36118 ms and
  uncovered at 129585 ms, and no tally line came while covered. `sleep`,
  18 tabs: 8 put to sleep at about 20 s, the seven sleepers and the
  known gap, and the other nine stayed awake at every ask, each with its
  reason; the whole browser 1360.0 MB -> 977.0 MB, a fall of 383.0 MB
  (GPU 292.0 MB -> 202.0 MB); the renderers 763.0 MB in 21 processes ->
  468.0 MB in 13, a fall of 295.0 MB, 36.9 MB a tab over the eight put
  to sleep, the gap among them. These `sleep` figures are of 18 tabs,
  not the 13 of the records above, so they do not compare with them.
  Both idle CPU readings (0.8%) equal the Baseline's lower sample; no
  change in idle CPU is claimed from them. The checks can fail: the same
  `sleep` mode on a bundle whose page script was made blind to
  `beforeunload` for the trial gave RESULT FAIL (9), 25 checks passed
  and 9 failed, the two checks of each of the four `beforeunload` pages
  it should keep awake, which were put to sleep, and the renderers'
  count (21 -> 9 processes for 8 meant to sleep); the `sleep` mode alone
  with the script as committed gave RESULT PASS and 34 checks before
  that trial and again after it. **After the page is asked.**
  2026-12-08, osmena `d8530b3`: the page script no longer takes a
  `beforeunload` handler's presence for unsaved work (in the owner's
  browser, build 112, Gmail and a GitHub page were asked 83 times in 53
  hours and stayed awake every time for "a form on it has unsaved
  edits", the two of them the only loaded background tabs); it
  dispatches a `beforeunload` of its own making on the top window and on
  each same-origin frame's window and keeps the tab awake only when a
  handler objects. `ci/memory/run.sh sleep`, 19 tabs: exit 0, RESULT
  PASS, 36 checks; 8 put to sleep at about 20 s, the page whose handlers
  do not object among them (its notes show both handlers asked), and the
  other ten awake at every ask, the frame's listener among them, which
  closes the known gap; the whole browser 1378.0 MB -> 1014.0 MB, a fall
  of 364.0 MB; the renderers 785.0 MB in 22 processes -> 495.0 MB in 14,
  a fall of 290.0 MB, 36.2 MB a tab over the eight. The other three
  modes were not run again. **Shared textures.** 2026-12-10, on osmena's
  `render-perf` branch, the same Mac on a display at one pixel per point
  (the records above were made at two, so their megabytes do not compare
  with these): on macOS a view's frame arrives as a shared texture and
  the window keeps no texture of its own, so `released` and `minimised`
  expect seven frames let go by the engine and none by the window (the
  run log's line `a window's views keep their pixels on the GPU` tells
  the judge which). `ci/memory/run.sh live released minimised`: exit 0,
  RESULT PASS, 26 checks; `live` total 690.0 MB then 677.0 MB, browser
  110.0 MB and 112.0 MB, idle CPU 0.46 s over 58 s (0.8% of a core);
  `released` browser 180.0 MB -> 110.0 MB, 8 switches, 7 frames, 0
  textures; `minimised` idle CPU 0.43 s over 60 s (0.7%). `released`
  alone on the two paths, same bundle: `NAUTILUS_PAINT=memory` browser
  164.0 MB -> 118.0 MB, GPU process 159.0 MB -> 145.0 MB; shared textures
  browser 135.0 MB -> 112.0 MB, GPU process 153.0 MB -> 149.0 MB. At
  1024 by 688 pixels a frame is 2.8 MB, and no saving of memory is
  claimed from these. What changed is the cost of a frame: on a page
  whose every pixel changes every frame, the main thread spent 372 of
  about 2940 one-millisecond samples copying and uploading the frame on
  the memory path, and 105 copying it on the GPU and drawing it on the
  shared path; the browser process's CPU time over the same ten seconds
  was 2.60 s and 1.94 s. The run needs its window in view: a launch
  that comes up behind another application's window is covered from the
  start, shows no tab of the cycle, and fails the release check with one
  frame let go; run it again. Not in CI.
- **`NAUTILUS_TEST_CONTROL` is for scripted runs only.** It makes the
  browser read commands from the named directory: `load` an unpacked
  extension, `click` an action (which opens or closes a side panel
  where the toolbar's button would, and never opens a popup),
  `extension_command` (an extension's shortcut as if pressed for the
  focused tab), `page_command` (an editing command of the Edit menu,
  as if picked from the menu bar for the focused tab), `pinch` (a
  touchpad's pinch on the focused tab's view: `factor`, and the pointer
  as fractions `x` and `y` of the view), `view_focus`
  (tell the focused tab's view it has the keyboard, or has not), send
  a raw DevTools message on the
  management browser's browser-wide channel (its answers go to
  `devtools.log`, which records that browser's DevTools traffic), and
  `table`. The hook exists only in a build with the `test-hooks` cargo
  feature (`cargo xtask bundle-mac --features test-hooks`; no packaged
  build has it, nor `NAUTILUS_TEST_PAGE_SCRIPT`, `NAUTILUS_PUMP_LOG` or
  `NAUTILUS_PUMP_TICK_MS`) and is powerful while
  set, so use it only on a directory only you can write (on Unix the
  engine refuses one owned by another user or writable by its group or
  others, with a warning, and the hook stays off). On Windows the
  directory must lie inside your profile folder (`%USERPROFILE%`; `%TEMP%`
  is normally inside it): the path is canonicalised and compared by name, part by
  part and case-insensitively, so `C:\Users\you2` is not inside
  `C:\Users\you`; a directory elsewhere, or one that cannot be found, is
  refused the same way. Never set it on a browser you use.

## Manual checklist

Run with `cargo run` after any change to the chrome, input handling, or
engine glue. Each item must pass.

1. **Launch.** A window opens with one tab at the homepage and the page
   renders. There is no system title bar: the tab strip ends in the
   minimize, maximize, and close controls, the toolbar in the profile
   avatar and the ☰ menu, and the taskbar shows the shell logo with the
   title Nautilus. Dragging the strip's
   empty space moves the window, double-clicking it maximizes, and the
   pointer becomes a resize arrow at every edge and corner.
2. **Address bar.** Type `example.com` and press Enter: the page loads, the
   tab title becomes "Example Domain", and the address bar shows
   `https://example.com/`. Typing `localhost:8080` targets `http://`.
   Type `rust programming language` and press Enter: a Google search for
   it loads. Settings has Search engine and Search URL fields; change
   the URL to `https://duckduckgo.com/?q={query}` and the next search
   goes there.
3. **History.** Navigate to a second page, then use Back and Forward: the
   buttons enable and disable with the history and the pages change. Reload
   reloads the current page; while a page loads, a Stop button appears
   beside it and stops the load.
4. **Tabs.** "+" or Cmd+T (Ctrl+T on Windows) opens a new tab right of
   the current one, activates it, and puts the keyboard focus in the address bar with its text
   selected, so typing a URL and pressing Enter loads it in the new tab;
   clicking a tab title switches tabs and the address bar follows; "×" and
   middle-click close a tab and the neighbour to the right becomes active;
   closing the last tab closes the window and the process exits.
   **Selection.** With three tabs open, Cmd-click (Ctrl-click on Windows)
   the first: it gets a tinted fill while the third stays active; Shift-click
   the first from the third selects all three; a plain click leaves only
   the clicked tab selected. Right-click a selected tab: the menu offers
   "Close 3 tabs", "Close other tabs" (disabled when all are selected),
   "Move 3 tabs to new window" (same), "Move 3 tabs to window" (disabled
   with one window), and "Open 3 tabs in profile" (disabled with no other
   profile directory). Right-click an unselected tab: it becomes the active
   and only selected tab and the menu says "Close tab". Open a second window
   with Cmd+N, select two tabs in the first, and drag one of them onto the
   second window's strip between two tabs: both land there (reloaded, with
   the previously active one active) and leave the first; dropped on its
   page they go to the end. Drag a tab from its middle along the strip: it
   reorders and the window does not move (on macOS the window moves by the
   grip right of the "+"). Drag a tab down off the strip and let go: it
   opens in a new window under the pointer. Drag a folder's chip: the
   folder moves whole. Escape mid-drag puts everything back. "Open tab in profile" opens that profile's window (or a tab
   in it, if it is open) with the tab's URL and closes the tab here. Both this menu and the "☰"
   menu are the system's own popup menus.
5. **Crashed tab.** Open `chrome://crash` in a tab: the tab's error panel
   says the renderer process crashed, the other tabs keep working, and the
   terminal shows `tab crashed: ...`; Back, Forward, and Reload clear the
   panel.
6. **Resize and HiDPI.** Resize the window: the page follows within a frame
   and stays aligned under the toolbar. Drag the window to a display with a
   different scale factor: text stays sharp and clicks land where expected.
7. **Input.** Scrolling with the wheel or trackpad over the page scrolls it;
   clicking a text field on a page and typing enters text; double-click
   selects a word; typing in the address bar does not reach the page.
   Hovering a link shows its URL in the status overlay at the bottom left
   and the pointer becomes a hand; over text it becomes an I-beam. A
   `<select>` opens its list over the page and picks on click, also
   while a second window is open (Ctrl+N first, then try again), and
   with an extension installed and a second window open. With a
   second profile's window open and an extension installed, switch
   between two tabs of one window a few times, resizing the window
   once in between: each tab paints, follows the new size and takes
   clicks every time it comes forward.
   **Drag and drop.** On a page with draggable elements and a drop
   zone (any HTML5 drag-and-drop demo), press on an element and drag:
   an image of it follows the pointer, the zone reacts as the pointer
   crosses it (its `dragenter`/`dragover` styling), the pointer shows
   no-drop elsewhere, and releasing over the zone drops it there;
   releasing over the toolbar or outside the window, or pressing
   Escape mid-drag, cancels the drag and the element returns to
   normal, hovering as before. Selected text dragged into a text
   field on the same page lands there.
   **Page menu.** Right-click a link: a native menu at the pointer offers
   Open link in new tab, Open link in new window, Save link as…, Copy
   link address, and Inspect. "Open link in new tab" adds a tab right
   after this one without leaving this one; "Copy link address" then
   Ctrl+V in the address bar pastes the URL. Right-click an image: Open
   image in new tab, Save image as…, Copy image, Copy image address.
   Right-click a text field: Undo, Redo, Cut, Copy, Paste, Paste as
   plain text, Delete, Select all, with their shortcuts, and the
   spelling suggestions for a misspelled word. On macOS, Cmd+Z,
   Shift+Cmd+Z, Cmd+X, Cmd+C, Cmd+V, Opt+Shift+Cmd+V, and Cmd+A pressed
   in the field do what those entries do, once each (the menu bar's
   Edit menu takes the key and Nautilus sends it on to the page), also
   in a field inside a frame; Shift+Cmd+V, which is no shortcut of the
   menu's and reaches the page as an ordinary key, pastes as plain
   text too; and in an editor with an undo of its own
   (a claude.ai chat box, a Google Docs document) Cmd+Z and
   Shift+Cmd+Z undo and redo as that editor means them, not a
   character at a time underneath it. Select some text and
   right-click it: Copy, Search Google for "…", Print…. Right-click
   empty page: Back, Forward, Reload (with their shortcuts), Save as…,
   Print…, View page source, Inspect. "Save link as…" opens the system's
   Save As dialog and, once saved, the status overlay reads "Saved
   <name>". "View page source" opens a `view-source:` tab. "Inspect"
   opens Chromium's developer tools in a window of their own, on the
   element; closing the tab closes them.
8. **Page-opened tabs.** Middle-click or Ctrl-click a link: a new tab
   opens at the URL right after the current one, which stays active
   (Ctrl+Shift-click activates the new tab). Shift-click a link: it
   opens in a new window. Let a page call `window.open`: a new tab opens
   at the URL in the same window and becomes active, and the two pages
   can reach each other (`window.open` returns the window, the new page
   has `window.opener`). Sign in to a site with its "Sign in with
   Google" button: one sign-in tab opens, and when it is done it closes
   and the site is signed in.
9. **Windows and menu.** Cmd+N (Ctrl+N on Windows), or New window chosen
   with the mouse from the "☰" menu, opens a second window; each window's
   tabs, address bar, and page are independent, and closing one leaves the
   other working.
10. **Shortcuts.** With Cmd on macOS or Ctrl on Windows: T new tab, W close
   tab (also Ctrl+F4 on Windows), Shift+T reopens the last closed tab where it was,
   Shift+W close window, N new window, L focus the address bar with its
   text selected (also Alt+D on Windows), R reload (also F5 on Windows),
   period Stop, Shift+] and Shift+[ on macOS or Tab and
   Shift+Tab and PgDn/PgUp everywhere next and previous tab (wrapping),
   1 to 8 the tab at that position and 9 the last tab, comma opens
   settings, Q quits. Back and forward are Cmd+[ and Cmd+] on macOS and
   Alt+Left and Alt+Right on Windows; the homepage is Cmd+Shift+H or
   Alt+Home; F11 (Ctrl+Cmd+F on macOS) shows the page alone and again
   brings the chrome back. A chord held down fires once, and none of its
   key strokes reach the page. Shortcuts also work while the address bar
   has focus.
11. **Settings.** Settings (Cmd+, or chosen with the mouse from the menu)
    opens a window with Homepage, New tab URL, a row of chrome colour
    swatches, the "Use the system title bar and borders" checkbox, the
    restore checkbox, and the Keyboard shortcuts table. Edits are saved when a field loses
    focus or the window closes; relaunching opens the new homepage. Click a
    swatch: every browser window's tab strip takes that colour at once.
    **Title bar.** Tick "Use the system title bar and borders": every open
    window gets the system frame at once on Windows (on macOS, the next
    window opened); untick it and the strip is the title bar again.
    **Shortcuts.** Click the primary slot of New tab: it reads "Press
    keys…"; press Ctrl+Y (Cmd+Y): the slot shows it, `keymap.toml` in the
    profile directory holds `new-tab = ["Ctrl+KeyY"]` (Meta on macOS), and
    Ctrl+Y opens a tab while Ctrl+T no longer does. Give Reload's secondary
    slot Ctrl+Y: New tab loses it and a note under the table says so.
    Right-click a slot to clear it; "Reset to defaults" puts everything
    back and the file lists the defaults.
12. **Extensions.** The toolbar ends in a puzzle piece. Open
    <https://chromewebstore.google.com/detail/ublock-origin-lite/ddkjiahejlhfcafbddmgiahcphecmpfh>,
    click the puzzle piece: "Install the extension on this page" is
    enabled; pick it (or, when the store shows its "Add to Chrome"
    button, click that: the page says the install was cancelled, and
    the install still happens). Within a few seconds the puzzle menu lists uBlock
    Origin Lite; Settings (Ctrl+,) lists it under Extensions with
    Enabled ticked, and the profile has
    `chromium/extensions/ddkjiahejlhfcafbddmgiahcphecmpfh/manifest.json`
    with a `key` field. Tick "In toolbar": its icon appears beside the
    address bar (and the menu's "Pin to toolbar" submenu shows it
    checked). Click the icon: the extension's popup opens under it, sized
    to its content; Escape closes it, as does a click back into the
    window; clicking the icon again while it is open closes it. Untick
    Enabled: the icon goes; tick it again: it is back. "Load unpacked…"
    opens a folder dialog; cancelling it is not an error. Remove: the
    extension leaves the list, the menu, and the directory. Relaunch:
    installed extensions are still there, and no Chromium window appears
    (the management page runs in a window that is never shown).
13. **Folders and bookmarks.** Open three tabs. Right-click the second:
    the menu has "Close all selected (1)" (disabled with one selected),
    "Move tab to folder…", and "Bookmark all selected (1)…". Pick "Move
    tab to folder…": a prompt over the page offers "Folder A"; Enter.
    The strip shows a chip "▸ Folder A (1)" in the tab's place; click
    it: a list drops down with the tab, and clicking the tab there
    activates it. Right-click the chip: Expand, Rename…, Ungroup, Close
    folder (1 tab). Expand: the tab appears after the chip, which reads
    "▾ Folder A". Ctrl-click the other two tabs, right-click one, "Move
    2 tabs to folder…", pick Folder A from the existing-folder choice:
    the folder holds three tabs, together. "Bookmark all selected…" on a
    selection asks for a group name; type Work, Enter: the profile has
    `bookmarks.toml` with the pages, and ☰ → Bookmarks → Work lists
    them with "Open all (n)", which opens each in a new tab. Folders are
    gone after a relaunch; bookmarks stay. On a page, press Ctrl+D (Cmd+D
    on macOS): the star beside the address bar fills and a popover
    "Bookmark added" opens under it with the title and the group
    "Bookmarks bar"; Enter closes it and the page is in ☰ → Bookmarks →
    Bookmarks bar. Ctrl+Shift+B shows the bar under the toolbar with the
    page as a chip (its favicon once the site reported one); clicking the
    chip loads the page, right-clicking it offers Open in new tab, Open in
    new window, Copy link address, Edit… and Delete. Click the star
    again: the popover reads "Edit bookmark"; pick "New group…", type
    Reading, Done: the chip moves out of the bar and a "Reading ▾" chip
    at the bar's right end lists it with Open all, Rename group… and
    Delete group. Typing part of the page's title in the address bar
    offers it with a star before any history match.
14. **Profiles.** Click the avatar at the toolbar's right end (the
    profile's initial on its colour): the menu lists the current profile
    (checked) with "Edit…", the other profiles, "Add Profile…" and a
    "Delete Profile" submenu. "Edit…" opens "Customize your profile"
    over the page with the name selected, the colour swatches and the
    avatars (the initial, then the "Sea creatures" and "Assorted"
    palettes); type Alice, click the plum swatch and the whale, tick
    "Share bookmarks with the Default profile" and Save: the chrome
    turns plum, the toolbar shows the whale, the window title ends in
    "– Alice", the menu reads "Alice", and `settings.toml` has
    `[profile]` with the name, `avatar = "whale"` and `share_bookmarks
    = true`. "Add Profile…", type Work Stuff and tick "Copy extensions from the Default profile", Add: a second window
    opens for the new profile (its own colour and avatar, title "– Work
    Stuff"), and `profiles/work-stuff/settings.toml` exists. On macOS
    the Dock still shows one Nautilus, Cmd+` moves between the two
    profiles' windows, the menu bar's Profiles menu checks whichever
    is in front, and Activity Monitor lists one Nautilus. Close the new
    profile's window: the first stays; open the profile again from the
    menu: its window comes back. With both open, Cmd+Q closes both and
    the next start brings back the one that was in front. From the
    first window, Delete Profile → Work Stuff asks "Delete “Work
    Stuff” and everything it holds?"; with the second window still
    open, Delete reports in the status area that the profile is open in
    another window; close it and delete again: the directory is gone
    and the menu no longer lists it. Edit… → "Delete profile…" on a
    non-default profile closes its windows and removes it; when it was
    the only profile open, the Default profile opens in its place.
15. **Find in page.** On example.com press Ctrl+F: a pill opens at the
    page's top right with the keyboard in its field. Type `domain`: the
    page highlights both matches, the first in orange, and the bar reads
    "1 of 2". Enter: "2 of 2" and the second match is orange; Shift+Enter
    goes back. Type `xyz` after it: "No matches" and the arrows disable.
    Escape closes the bar and the highlights go. Ctrl+F again reopens it
    with the previous text selected.
16. **Page zoom.** On example.com press Ctrl and = twice: the page grows
    and a "125%" chip appears beside the address bar; Ctrl and the wheel
    over the page step it; the chip's click offers −, + and Reset. Open
    example.com in a second tab: it opens at 125%. Ctrl+0: both tabs
    return to 100% and the chip goes; `zoom.toml` in the profile has no
    entry for the site.
17. **Blocked sites.** On example.com, right-click the tab and pick
    "Block on this profile": the dialog names example.com and warns that
    only the settings window unblocks; Block turns the page into the
    profile colour's gradient with one of three lines and "example.com
    is blocked on this profile" beneath; the address bar still reads
    `https://example.com/`. Reload changes the line. Back goes to the
    page before. Type `example.com/other` and press Enter: the block
    page at once, and with `RUST_LOG=info,nautilus_engine=debug` the only
    `load started` for the tab after it is `at about:blank`. On another
    site, click a link to example.com: the block page, with `blocked
    navigation to https://example.com/` in the log, then one `load
    started at about:blank` and none naming example.com (with
    `NAUTILUS_CEF_LOG=verbose`, no request to it either). Open the
    settings window: "Blocked sites" lists `example.com`; Remove brings
    the tab back to example.com without asking, and `blocked.toml` in
    the profile is empty. `view-source:` of an unblocked page opens in a
    new tab.
18. **Downloads.** Load a release asset's address (a `latest.toml` from
    the Releases page): the file lands in the Downloads folder and a
    downloads button appears at the toolbar's right end. Ctrl+J opens
    the list with the file and its size; Open starts the default
    program, Show in folder selects it in Explorer, × forgets it. Load
    a large file: the ring on the button fills as it arrives, the row
    shows received of total and the speed, Pause and Resume work, and
    Cmd+Q asks before quitting; Cancel leaves a row with Retry. Click a
    link that opens a file in a new tab: the tab goes by itself, the page
    is shown again and the ring fills. Close the tab a download came from:
    the ring goes on. On a Mac, `python3 -I ci/downloads/run.py` checks both
    on a bundle built with `--features test-hooks`. By hand only: the same
    link with "ask where to save" on, where the tab goes once the place is
    chosen or the dialog cancelled.
19. **Session restore.** Turn on "Continue where you left off" in
    Settings, open a second tab, move the window, quit. Launch again:
    the window is where it was with both tabs, the one that was active
    loaded and the other faint; click the faint tab and it loads. Kill
    the process (Task Manager) and launch: a bar under the toolbar
    offers the last session; Restore brings the tabs back and the
    home-page window goes; Dismiss leaves the home page.
20. **Typing (macOS).** In a page's text field (a login form's email
    field), type a word with E and D in it, then press Backspace once:
    every letter appears, one character goes, and neither the emoji
    palette nor the dictation prompt opens. Left and Right move the
    caret one place per press. Ctrl+Cmd+Space opens the palette (what it
    inserts is still lost, E2 in `docs/upstream-issues.md`).
21. **Default browser (macOS).** On a profile where Nautilus is not the
    default, a bar under the toolbar says so; "Make default" brings the
    system's question, and choosing Nautilus there makes the bar go and
    Settings → Default browser read "Nautilus is your default browser."
    System Settings → Desktop & Dock → Default web browser lists
    Nautilus. With it the default, a link clicked in Mail or Notes opens
    as a tab and brings the window forward; with Nautilus not running it
    starts and shows only that link. "Open With → Nautilus" on an
    `.html` file in the Finder opens it. "Don't ask again" keeps the bar
    away after a restart; the Settings checkbox brings it back.
22. **Dock icon (macOS).** While running, the Dock shows the same icon
    as the Finder: a white rounded square on Apple's grid, as large as
    its neighbours, with no black outline.
23. **Microphone.** On a page that calls `getUserMedia({audio: true})`
    (any web softphone, or a voice recorder page), a dialog of the
    system's asks "Allow <site> to use your microphone?". Block: the
    page reports that permission was denied, and asking again shows
    the dialog again. Allow: the page gets sound, and asking again in
    the same run shows no dialog. After a restart it asks once more.
    Google Meet's "Use microphone and camera" button shows the same
    dialog and the preview gets video; this has not yet been run by hand.
24. **Clean exit.** Closing the last window and Cmd+Q both exit with code 0,
    and no `nautilus` process is left behind (Task Manager / `ps`).
25. **Extension side panel.** The two extensions to try are Claude
    (<https://chromewebstore.google.com/detail/claude/fcoeoabgfenejglbffodgkkbkcdhcgfn>)
    and Raindrop.io, installed from the store as in item 12 and pinned.
    Click Claude's toolbar button: a panel opens at the right of the
    window under a header reading "Claude" with a close control, the
    page is narrower beside it, and a folder named "Claude" appears in
    the strip around the tab. Move the pointer over the panel's
    buttons and links: each lights under the pointer where it is
    drawn, and a click lands on what is under it. Click in a text
    field of the panel and type: the text goes into the panel, not the
    page; a click in the page gives typing back to the page. With the
    keyboard in the panel, Cmd+L (Ctrl+L on Windows) still focuses the
    address bar and Cmd+T opens the Launch Panel. Click the header's
    close control: the panel goes and the page takes the full width
    again. Cmd+E (Ctrl+E on Windows), Claude's own shortcut, opens the
    panel, and pressed again closes it (signed in to claude.ai; on its
    sign-in screen the second press does nothing); Settings lists the
    shortcut under Extensions. Signed in, the panel shows claude.ai's
    own page with its message box, not a card reading "Can't reach
    Claude in Chrome" (that card means the page's question to the
    extension was answered as a tab's is). Switch to another tab: Claude's panel
    belongs to its tab and is not shown; switch back and it is.
    Open Raindrop.io's panel (its toolbar button, or the shortcut
    Settings lists for it): it opens under a header reading
    "Raindrop.io" and its page renders. If that panel is the window's
    it stays beside every tab, except that Claude's tab shows Claude's
    panel while Claude's is open, and the window's is back on the next
    tab. Full screen
    (F11, Ctrl+Cmd+F on macOS) shows the page alone; leaving it brings
    the panel back. Click the toolbar button of an extension that has
    a popup (item 12) while a panel is open: the popup opens and
    closes as before. Quit with a panel open: a clean exit (item 24),
    and after a restart no panel is open.

26. **A page's shortcuts.** On a page that ignores Cmd+F, Cmd+F opens
    the find bar. In a Google Docs document, Cmd+F opens the document's
    own find and not the find bar; a second Cmd+F opens the find bar.
    Cmd+T, Cmd+W and Cmd+Q there still do what they do everywhere. With
    the address bar focused over the document, Cmd+F opens the find
    bar at once.

27. **Diagnostics panel.** With a page focused, Shift+Opt+Cmd+D
    (Ctrl+Shift+Alt+D on Windows) opens the Diagnostics panel over the
    window; the same chord and Escape close it. With no pointer: Up,
    Down, Home, End, Page Up and Page Down move through it, Enter runs
    the focused row's action, folds or unfolds a heading, or shows an
    incident's report, S saves a report, C copies it, O opens the
    reports folder and R resets input. The saved report lists this
    window's tabs by id and address, each with its title's length (no
    title text), and what the engine says of each view (its size, focus,
    "renderer answers: yes").

28. **A page that stops answering.** In a page's console (Inspect),
    run `while(true){}`. When Chromium reports that the page has not
    answered, a "not responding" bar shows over that tab with Wait and
    Stop; the other tabs and the chrome answer as before. Wait takes the
    bar away, and Chromium asks again if the page still does not answer;
    Stop ends the page, and the crash panel with Reload follows. A report
    of kind `tab-unresponsive` is in the reports folder
    (`~/Library/Application Support/Nautilus/diagnostics/` on macOS).

29. **Reports after a death.** Force quit the browser (Opt+Cmd+Esc).
    Within half a minute, without starting it again,
    `~/Library/Application Support/Nautilus/diagnostics/` has a
    `run-…-post-mortem.md` for that run. Start it again: no second
    post-mortem is written, and the panel lists the first among its
    incidents.

30. **A tab left behind goes to sleep and wakes.** Set "Tab sleep" to 5
    minutes in Settings (the default is 15), which makes this item and
    items 31 to 34 quick to try. Open an article in a second tab, scroll
    down, switch to the first tab and leave the browser alone for six
    minutes. The second tab is drawn faint, with its title and icon.
    Click it: the page loads again from its top, a "Memory saved" chip
    stands just right of the star, and Back is greyed out. Click the
    chip: its popup says "This tab was put to sleep in the background,
    and has been reloaded. The time set in Settings is 5 minutes.", says
    that its Back history and anything typed in it were not kept, and
    its "Tab sleep settings…" button opens Settings. Once the page has
    loaded, follow a link: the chip is gone. Wake another tab the same
    way and switch away from it and back: its chip is gone too.

31. **A playing video stays awake.** Play a video with its sound on (not
    muted, its volume not at zero), switch to another tab and wait six
    minutes: the video goes on playing, and its tab is not faint. Switch
    back, pause it, switch away again and wait six minutes: now it
    sleeps.

32. **A half-filled form stays awake.** Type into a text field of a page
    without submitting it, and leave the text there. Switch to another
    tab and wait six minutes: the tab is not faint, and the text is
    still there. Then do the same in a document editor that warns you
    before you leave it with unsaved changes, clicking outside the text
    before you switch so that it no longer has the keyboard: that tab is
    not faint either.

33. **A tab with DevTools stays awake.** Open Inspect on a tab, switch
    to another tab and wait six minutes: the tab is not faint, and its
    developer tools are still open.

34. **A tab on a call stays awake.** With a page using the microphone
    (the recording mark shows on its tab), switch to another tab and
    wait six minutes: the mark is still there, and the tab is not faint.

35. **A covered window stops drawing and comes back.** Start the browser
    with `RUST_LOG=osmena_shell::repaint=debug`, with no other Nautilus
    open (a start is otherwise handed to the one open). Cover its window
    completely with another application's window for a minute, then
    uncover it: the page is there at once, never white (the active tab
    of a covered window keeps its pixels). In the newest `run-….log` of
    the diagnostics folder, `covered: drawing stopped` is followed by no
    `frames since the last beat` line until `uncovered: drawing again`.
    Minimise the window to the Dock and restore it: the same.

36. **A tab hidden for a minute repaints, and an idle browser is idle.**
    Switch to a tab that has been behind another for a minute or more:
    say how long it is white before its page shows. Then, started as in
    item 35, leave the browser untouched for a minute on a still page:
    the run log's `frames since the last beat` lines for that minute
    should be absent or name a cause; write down what they name.

37. **A link for another application.** Open a Zoom meeting's link
    (`https://<x>.zoom.us/j/<n>?pwd=…`) with Zoom installed: a dialog of
    the system's asks "Open Zoom?" and names the site. Open: Zoom
    starts on the meeting. The page's "Launch Meeting" button then opens
    Zoom again with no dialog. Cancel instead: nothing opens, and the
    button does nothing until the tab goes to another address. A
    `mailto:` link asks to open Mail (or the mail application set).

38. **The Channel row.** Settings, Updates. The Version row reads "Nautilus
    0.1.0 (build 137, stable)" at the first stable release, and at a later
    one the same form with that release's version and build number. The
    Channel row reads Stable, with "A tested build, about once a week."
    under it.

39. **To Developer.** Choose Developer. Within about a minute the status
    line reads "Downloading Nautilus", then the build's version and
    number and a percentage, and the "Restart to update" pill appears, if
    a developer build newer than this stable build exists. Otherwise the
    status line reads "Nautilus is up to date." and no pill appears.
    Restart when the pill is there. The Version row then reads "Nautilus
    0.1.0 (build N, developer)", with N greater than the stable build's
    number.

40. **Back to Stable, and the line under the row.** Choose Stable. The
    status reads "Nautilus is up to date." If the browser runs a developer
    build newer than the latest stable release, a line under the Channel
    row reads "This developer build is newer than what the stable channel
    offers. It moves to stable at the next stable release." Where the
    browser runs the latest stable release, that line is not shown. No
    download starts, and nothing is installed.

41. **One choice for the browser.** With a second profile open (Profiles
    menu), open its Settings: its Channel row shows the same choice. Change
    it there; the first profile's Settings shows the change without being
    reopened.

42. **The choice survives a restart.** Quit and start again: the row is as
    it was left.

43. **H.264 and AAC.** On a stable build, open the Google Drive preview of
    an MP4 (the page that started this work): it plays, with sound. On a
    developer build the same page shows its missing-codec message.

44. **The next stable release.** After the next weekly run (or a manual
    one), a browser on Stable that runs a developer build older than the
    new stable release shows the "Restart to update" pill and, restarted,
    its Version row reads "Nautilus 0.1.0 (build N, stable)", with N the
    new release's build number.

Items 27 to 44 have not yet been run by hand.

## Packaging

### macOS

```sh
cargo xtask bundle-mac
```

builds the release binaries (`nautilus` and `nautilus-helper`), lays out
`target/release/Nautilus.app` the way CEF needs it (`Chromium Embedded
Framework.framework` under `Contents/Frameworks`, copied from the CEF
distribution at `CEF_PATH`, and the five helper apps beside it, `Nautilus
Helper`, `… (GPU)`, `… (Renderer)`, `… (Plugin)`, `… (Alerts)`, each a
copy of `nautilus-helper`), writes the property lists (the browser's
claims the `http` and `https` schemes and HTML pages, which is what
makes macOS offer it as a default browser), and signs the
bundle ad hoc (Apple silicon runs no unsigned code; there is no
Developer ID yet). CI builds it on every push to `main` for both Mac
architectures, on an Apple silicon runner and on an Intel one (CEF
ships a distribution for each, and the cef crate picks the one for
the build's target), starts each once on its runner as a smoke test
(a local page with `--exit-after`: the browser must exit cleanly and
must have read the page's title, which proves the helper processes
ran from the bundle; a launch that exits cleanly without the title is
tried again on the same profile, up to three times, because the first
launch of a fresh profile sometimes stalls on the Intel runner, C6 in
`docs/upstream-issues.md`), and uploads the workflow artifacts
`nautilus-macos-15` (Apple silicon) and `nautilus-macos-15-intel`
(Intel), each with `Nautilus-macos-<arch>.zip` (`arm64` or `x86_64`),
`Nautilus-<arch>.dSYM.zip` (the symbols, for crash logs) and the
smoke test's logs. A stable build is also run on `ci/codec-smoke.html`
and must play its clip (see Tests). The Intel bundle also runs on Apple
silicon under
Rosetta, which is how to try it without an Intel Mac; the Apple
silicon bundle does not run on an Intel Mac. A bundle downloaded from
CI carries the quarantine attribute and,
being signed ad hoc, is refused as "damaged" when opened; clear the
attribute first:

```sh
xattr -dr com.apple.quarantine Nautilus.app
```

There is no `.dmg` yet, and no universal bundle: the CEF framework is
a few hundred megabytes per architecture, so the two bundles stay
separate.

GitHub retires its Intel macOS runners together with the macOS 15
image, expected in fall 2027. Revisit the Intel build in 2027: keep
it only if Intel Macs still matter then, and otherwise drop the
`macos-15-intel` entries from `.github/workflows/ci.yml` and this
section.

### Windows

`cargo install cargo-packager --version 0.11.8 --locked` once, then:

```bash
cargo build --release -p nautilus
cargo packager --release -p nautilus
```

`cargo packager` also runs `cargo build --release -p nautilus` itself (its
`before-packaging-command`), so the bundle always matches the current
source. The installer picks up `libcef.dll` and the other CEF runtime files
that the build copied into `target/release/` (the `resources` globs in
`crates/nautilus/Cargo.toml`). Output lands in `target/release/` as
`nautilus_<version>_x64-setup.exe` (NSIS, per-user install), unsigned. CI
builds it on every push to `main` and uploads it as the workflow artifact
`nautilus-windows-2025`, together with `nautilus.pdb` (the release profile
keeps line tables) so a crash in an installed build can be symbolized.

A stable build's package job then starts `target/release/nautilus.exe` on
`ci/codec-smoke.html`, which must play an H.264 and AAC clip. GitHub's
Windows runner has no graphics card and offers OpenGL 1.1; the browser's
window asks for OpenGL 3.3, and its chrome (egui_glow) will not start
below 2.0, so the job first puts Mesa's software OpenGL (`opengl32.dll`
and `libgallium_wgl.dll` of mesa-dist-win 26.3.3, held to a SHA-256)
beside the binary and runs the test with `GALLIUM_DRIVER=llvmpipe`. The
two files arrive after `cargo packager` has made the installer, and the
step after the test removes them (a file still in use is left, with a
warning, for nothing after it takes it): they are for the test only, and
no installer holds them.

### Releases and updates

There are two channels. Both are GitHub releases
(<https://github.com/thomasmost/nautilus/releases>), made by the
`release` job of `ci.yml` from the package job's artifacts: the Windows
installer, both macOS bundles as zips, the symbol files, and
`latest.toml`, the update manifest (`ci/update-manifest.sh` writes it;
the format is osmena-core's `update::Manifest`).

*Stable* is built weekly, by the workflow's `schedule` (Tuesdays at
07:23 UTC), and when a repository admin runs the workflow by hand. It is
built against the CEF this repository builds, with H.264 and AAC (see
"Building CEF" below). Its release is tagged `stable-N`, where N is the
run number, and it is the only kind marked "latest". Its manifest is
`releases/latest/download/latest.toml`, the URL in
`crates/nautilus/src/brand.rs`.

*Developer* is built on every green push to `main`, against the stock
CEF binary. Its release is tagged `build-N`; once a stable release exists
it is made as a pre-release (`ci.yml`, the `release` job; first seen with
`build-138`, which left `stable-137` marked "latest"). Its manifest is also
written to `releases/download/channel-developer/latest.toml`:
the permanent pre-release `channel-developer` holds that file and
nothing else.

Both channels take their numbers from `github.run_number` of `ci.yml`,
one sequence. The browser installs only a build with a higher number, so
it never goes back to an older Chromium, whichever way the channel is
switched. A developer build told to follow Stable waits for the next
stable release.

The browser updates itself from its channel (osmena's flow, see its
README). The package job sets `OSMENA_BUILD_NUMBER` to the run number,
which the brand reads at compile time, so a running build knows whether a
release is newer. It checks 15 seconds after it starts and every six
hours, downloads a newer build into `Nautilus/updates/` under its config
directory, verifies it, and shows a green "Restart to update" pill in the
toolbar (also "Restart to update Nautilus" in the ☰ menu and the
application menu on macOS, and in Settings, whose Updates section has the
"Check for updates and download them in the background" switch, "Check
now" and the release notes). Settings, Updates also has the Channel row:
Stable by default, and the same choice in every profile, kept in
`update.toml` in Nautilus's data directory, beside `profiles/`. osmena's
README, "Updates", has the rest. The restart runs the installer silently
on Windows (it closes every other Nautilus window, other profiles
included, and installs over the previous location) or swaps the bundle
on macOS, and starts the same profile again. A build made outside CI
has no build number and never updates itself; "Check for updates…" is
disabled in it.

A stable run that finds no CEF release for its pin fails in its gate
job, names the release it wants (`cef-156.0.31-r1` for this tree), and
never falls back to the stock CEF. After a CEF bump the developer channel
moves at once. The CEF build takes about 22 hours (the slowest of the three
chains in the first build); the first stable run after the release holds
its three archives, weekly or started by an admin, is built against it.

A scheduled run ends early when `main` has not moved since the last stable
release. The decision is tested by `ci/stable_gate.py --self-test`; no
scheduled run has ended early yet. The trigger first fired on 29 December
2026, at 15:52 UTC and not 07:23: GitHub starts a scheduled run when it has
room, which can be hours late.

GitHub switches a scheduled workflow off after sixty days without
activity in a public repository. To switch `ci.yml` back on, use the
repository's Actions tab, the workflow, and "Enable workflow", or run
`gh workflow enable ci.yml`.

A rerun of a workflow run replaces that run's release. A rerun of an older
stable run does not take "latest": while a newer `stable-N` release exists,
its release is not marked "latest", and its notes start from the newest
stable release below its own number. The decision is `ci/stable-latest.sh`,
tested by `bash ci/stable-latest-test.sh`; no stable run has used it yet.

### Building CEF

The stable channel is built against a CEF that this repository builds from
Chromium's source, in `ci/cef/`. Its one input is `ci/cef/pin.toml`:

- `cef_version` and `cef_commit`: the CEF version, and the full commit of
  CEF it is built from.
- `branch` and `chromium`: CEF's release branch, and the Chromium tag
  that commit builds.
- `stock_year`: the year the stock archive of that version was built in.
  The build's generated files carry the year of the build; `verify` reads a
  later year there as this one.
- `automate_git_blob`: the git blob id of CEF's `automate-git.py`,
  checked before it runs.
- `recipe`: raised when the arguments or the patches change while the
  version stays. The version and the recipe name the release.
- `gn_defines`: the stock distribution's arguments, plus
  `proprietary_codecs=true`, `ffmpeg_branding=Chrome` and
  `symbol_level=0` (no symbols).
- `patches`: files under `ci/cef/patches/`, applied after the sync. None
  is used.

A push to `main` that changes `ci/cef/pin.toml` or a file under
`ci/cef/patches/` starts `cef.yml`, and so does a manual run by a
repository admin, which takes the `force`, `only` and `resume_run_id`
inputs. A run from any other branch is a rehearsal: it builds and
verifies, and publishes nothing. A run does nothing when the release for
its pin already holds the three archives, unless `force` is set.

Each target is a chain of stages, one runner job each. Stage 1 syncs the
source (automate-git, the patches, CEF's configure step and the codec
checks), then `headers`, `build`, `distrib` and `verify` run in order.
`build.py stage` has a budget of 300 minutes. A stage that runs out of
time saves its build tree for the next stage, which restores it and goes
on. A stage that finishes and verifies uploads the archive and ends the
chain. A stage whose build fails saves its tree and fails. Up to eight
stages are declared for each target.

`verify` must pass before an archive is published. It checks the archive
under its stock name; the stock archive's SHA-1 against the `.sha1` file
beside it on the CDN; the copyright year in `include/cef_version.h`
against `stock_year`; that every file under `include/`, `libcef_dll/`,
`cmake/` and the top `CMakeLists.txt` is byte for byte the stock file, but
for the build's year in the generated ones;
and that both codec decoders are compiled.

Only a run of all three targets on `main` publishes. The release is
tagged `cef-156.0.31-r1` (the CEF version, then `-r`, then the recipe),
is created as a pre-release, never marked latest, and holds:

- `cef-macos-arm64.tar.bz2`, `cef-macos-x64.tar.bz2` and
  `cef-windows-x64.tar.bz2`, the archives under their plain names;
- `args-macos-arm64.gn`, `args-macos-x64.gn` and `args-windows-x64.gn`,
  each target's arguments;
- `ffmpeg-revision-macos-arm64.txt`, `ffmpeg-revision-macos-x64.txt` and
  `ffmpeg-revision-windows-x64.txt`;
- `pin.toml` and `SHA256SUMS`.

What the first builds measured (on 24 to 26 December 2026, from the
`stable-channel` branch):

- Stages used: four for `macos-arm64`, five for `macos-x64` and three for
  `windows-x64`, when no stage fails.
- Wall time, from the first stage's start to the last stage's end: about
  17 hours for `macos-arm64`, about 22 hours for `macos-x64` and about
  15.5 hours for `windows-x64`. The `macos-x64` figure took in a run that
  a resume continued.
- Runners: both macOS targets on `macos-26` (image `macos-26-arm64`,
  version 20261215.0569.1) with Xcode 26.6; Windows on `windows-2025`
  (image `windows-2025-vs2026`, version 20261213.340.1) with Visual
  Studio 2026 Enterprise.
- Archives: 135.6 MB for `macos-arm64`, 142.3 MB for `macos-x64` and
  176.0 MB for `windows-x64`.

A chain that stops, fails or is cancelled is resumed without rebuilding
what it finished: start `cef.yml` on a branch with `resume_run_id` set to
the failed run's id, or a list of ids separated by commas, the first
preferred. For each target, the first stage restores the first listed
run's finished archive or, failing that, its newest saved tree, and the
log says which it took. The `only` input (`macos-arm64`, `macos-x64` or
`windows-x64`) starts one target's chain alone. A single-target run
publishes nothing.

**Bumping CEF.**

1. Bump the `cef` crate pin in the workspace `Cargo.toml` and
   `INFO.version` (the existing convention).
2. Set `cef_version`, `cef_commit`, `branch`, `chromium`, `stock_year` and
   `automate_git_blob` in `ci/cef/pin.toml`, and `recipe = 1`. `cargo test
   -p xtask` fails until the pin's version is the lock's.
3. Push. The developer build follows at once, and `cef.yml` starts on its
   own.
4. When the release for the new pin holds its three archives, the next
   stable run uses it.
5. Re-check every `C` entry of `docs/upstream-issues.md` (the existing
   rule).

**Trying a build patch.** Add the file under `ci/cef/patches/`, list it
in `patches` in the pin, and raise `recipe`. The new CEF release is built
beside the old one, which stays. To drop the patch, revert the pin. No
patch is applied today, and a patch is kept only with a measurement that
shows it helps.

### Windows prerequisites

- Visual Studio 2022 Build Tools with the "Desktop development with C++"
  workload (MSVC v143 and a Windows 10/11 SDK).
- CMake and Ninja on `PATH` (`winget install Kitware.CMake Ninja-build.Ninja`).
- Rust via https://win.rustup.rs/; the pinned toolchain installs on first use.
- The Microsoft Visual C++ Redistributable, which the installer does not
  bundle: https://aka.ms/vs/17/release/vc_redist.x64.exe.

### Known limitations

- **What the run log holds.** The run log and the reports hold no text a page
  or an extension wrote, no request or event of theirs, and no address beyond
  its location without query or fragment. No title text is recorded anywhere
  in the diagnostics files: the engine's lines and osmena's snapshot, run log
  and reports hold a tab's title as its length in characters (`tab <id>
  <address> (title: <n> characters)`). The text goes under `web_page_text`: in
  the engine's own title line at debug, and in osmena's quit titles line at
  info, which stderr shows and the recorder never takes. That holds from osmena
  `a98be7b` on; the pins are past it. A source rule
  (`crates/nautilus-engine/src/log_rule.rs`) checks the engine's log lines
  when the tests run. It cannot see a value named to hide what it holds, a
  value bound before its log line unless its name says what it is, or a
  format built by a macro, so each new log line still needs reading by a
  person.
  The download and copy-image lines are not exercised by the scripted launches.
- **Diagnostics.** A panic in a CEF handler in the browser process is
  contained, and the view's state is left as it was when the handler
  failed, until its tab is reloaded. The status area says the page may
  need a reload and to see the diagnostics folder for a report; a report
  exists for the first panic at a place in a run (the recorder writes one
  per place, per run). A second panic at the same place adds no report, a
  panic in a renderer process writes none (no recorder runs there), and
  when the recorder could not write a report none is written. A handler in a renderer process (the store's
  shim, an extension page's bridge) is contained without a report. A side
  panel's page that stops answering gets no bar, and Chromium goes on
  waiting. A drag session's and a media request's release at a renderer's
  end are not covered by a unit test (they hold CEF objects). Windows has
  no hang stacks and no pointer probes (osmena's limits), and nothing of
  the diagnostics was built or run there.
- **Tab sleeping.** A tab is put to sleep only when it has been behind another
  for the time set in Settings, or when an extension calls
  `chrome.tabs.discard`, which asks under the same rules (nothing while "Tab
  sleep" is Off) and resolves `undefined` at once, where Chrome resolves the
  discarded tab; never because memory is short. There is no list of sites that
  never sleep and no menu entry that puts a tab to sleep. A woken tab loads its
  address afresh: it loses its Back and Forward history, its scroll position
  and anything typed that the check below did not see, and a page reached by a
  form post is loaded again as a plain request. CEF has no way to give a new
  browser the old one's history (C22 in `docs/upstream-issues.md`). The check a
  tab's page answers before it sleeps
  (`crates/nautilus-engine/src/sleep_check.js`) does not see everything, so a
  tab may sleep with something to lose: sound that no audio or video element in
  the page plays (an `Audio` object never put in the page, Web Audio), since
  the engine has no way to ask whether a tab is audible (CEF 156 has none
  without taking the sound over, `CefAudioHandler`); fields and media inside an
  `<iframe>` or a closed shadow root; a field of a page that rewrites the
  field's default as you type (React does), once the field has lost the
  keyboard; a `contenteditable` that does not have the keyboard; a
  `beforeunload` handler in a frame of another origin; and unsaved work a page
  guards with no `beforeunload` handler, or with one it adds only as you leave.
  A page that would warn you before you leave it with unsaved changes stays
  awake: the check sends the page, and each frame of its own origin, a
  `beforeunload` event of its own making, as a close would, and the tab stays
  awake when a handler objects (cancels the event or gives it a return value);
  the run log gives the reason as "a form on it has unsaved edits", osmena's
  words. A page that keeps such a handler and does not object, as many sites do
  while nothing is unsaved, sleeps. The cost: the page's `beforeunload`
  handlers run each time the tab is asked and nothing else keeps it awake
  (every 15 minutes or so for a page that objects), though the page is not
  leaving, so a page that does work in that handler (ends a connection, sends
  its statistics) does it then; and a handler that objects only to an event the
  browser itself made (`isTrusted`) is not heard. Sound keeps a tab awake only
  if it is playing when the tab is asked; Chrome counts sound in the last
  minute too. A page using the microphone or the camera stays awake; the engine
  is told of those two only, so a connection to any other device, USB or
  Bluetooth, would not keep a tab awake, and screen sharing is refused (the
  entry on the microphone below). A PDF never sleeps, nor does a page that is
  not `http` or `https`, the browser's own pages among them. Some tabs stay
  awake though nothing would be lost: one with a field a script or autofill
  filled; one with a field that has the keyboard and holds text nobody typed;
  one whose page opened a tab or popup, by script or by a link with a target,
  for as long as that is open (the engine cannot tell whether the new page kept
  its `window.opener`); one that is such a tab or popup itself, for as long as
  the tab that opened it is open, since it would come back without its
  `window.opener` (the run log says "a window it opened is still open",
  osmena's words for the other case); one with a download it started still
  going or paused, since Chromium ends a download with the browser it came
  from; and one whose page does not answer the check within two seconds.
- **A hidden tab's pixels.** A tab behind another for 30 s lets its pixels go,
  in the engine and in the window, and is white when shown again until its page
  paints (how long is for checklist item 36 to say). The active tab of a
  covered or minimised window keeps its pixels. The side panel of such a window
  lets its own go after the same 30 s, and is white at the uncover until it
  paints. On Windows a window covered by others is not known to be covered
  (winit reports no occlusion there), so only a minimised one stops drawing;
  nothing of this was run on Windows.

- A side panel's page holds `runtime.sendMessage` for its first messages
  (the hold in `docs/bridge-protocol.md`). A call whose argument shape
  Chromium refuses throws at once, as Chromium's TypeError does: the refused
  shapes are the ones measured in Chromium 156 (`refusal` in
  `js/page_report.js`). Any other argument error comes after the hold: a
  promise rejects with it, and a callback form logs it to the console, not
  as a throw. A message flushed when the page goes away (`pagehide`, or the
  page's own `window.close()`) before the worker has been told the panel's
  id arrives WITH `sender.tab` naming the panel, not without it; that is
  accepted so the message is not lost.

- A page may use the microphone and the camera after you allow it, for
  that run only: there is no list of allowed sites and nothing is
  remembered after a quit. Screen sharing (`getDisplayMedia`) and the
  other permission prompts (notifications, location) are refused. On
  macOS the system asks for the microphone once more itself, per
  build, since the bundle is signed ad hoc.

- A page's own permission controls (`<usermedia>`, `<geolocation>`) are
  switched off; a site gets the microphone and the camera through
  `getUserMedia` only (C21 in `docs/upstream-issues.md`).

- The Payment Request API is switched off: Chromium's payment sheet
  cannot be shown in a windowless tab. Google Pay opens its own window
  as a tab instead, and other pages see no `PaymentRequest` (C24 in
  `docs/upstream-issues.md`).

- With four windows open a `<select>`'s list does not appear (three
  are fine); C15 in `docs/upstream-issues.md` has what is known.

Upstream causes and the features they block are tracked in
`docs/upstream-issues.md`.

- **No renderer sandbox.** CEF's sandbox on Windows requires the browser to
  be started through CEF's `bootstrap.exe` with the browser built as a DLL,
  and on macOS a signed helper layout; Nautilus starts CEF with
  `no_sandbox` until that is built (roadmap). Site isolation and separate
  renderer processes still apply.
- **Chromium is a milestone behind.** CEF 156 is Chromium 156, the
  newest the `cef` crate has; Chromium's stable channel is at 158.
  Every milestone carries security fixes, so move the pin (see
  `CLAUDE.md`, "The CEF binary distribution") when the crate has the
  next one.
- **Chromium still talks to Google at start.** With a page that asks
  for nothing, a start makes one request of its own: the component
  updater (`update.googleapis.com`, kept on purpose: it brings the
  certificate revocation sets). The AI Mode eligibility check is
  switched off (`DISABLED_FEATURES` in `engine.rs`).
- On Windows, page frames go through system memory (CEF's software
  off-screen path). On macOS they are shared textures
  (`on_accelerated_paint`), and three things about that are not yet seen:
  a display at two pixels per point (the Mac it was made on ran at one),
  the drag image a page shows while it drags (drawn by a small shader no
  scripted run exercises), and a real Mac whose GPU Chromium refuses to
  composite on (only a forced failure and CI's Intel runner were seen).
  A window takes the shared path only once the GPU process has painted a
  frame in this run or an earlier one (`gpu.rs`, the file `gpu-proven`
  in the default profile's `chromium/`), so a first launch, and every
  scripted launch on a scratch data directory, paints through memory.
  `NAUTILUS_PAINT=memory` in the environment keeps a launch on the
  memory path, and `NAUTILUS_PAINT=gpu` puts it on the shared path
  unproven.
- A popup is always a tab: the size and position a page gives
  `window.open` are ignored.
- No IME composition for page text fields yet: egui-winit only enables IME
  for its own fields. The emoji palette (Ctrl+Cmd+Space) and dictation
  open, but winit drops the text they insert (E2 in
  `docs/upstream-issues.md`).
- The default-browser offer and the links other apps hand over are
  macOS only; on Windows the installer does not register Nautilus as a
  browser yet.
- macOS 26 masks app icons made with Icon Composer (an `.icon` compiled
  into `Assets.car` by Xcode 26's `actool`, which CI's runners do not
  have); Nautilus ships an `.icns` drawn on Apple's grid
  (`assets/logo-macos.svg`), which macOS 15 and earlier show as is and
  macOS 26 may show inside its own tile.
- A download in progress is cancelled when the browser exits (the list
  marks it interrupted, with Retry).
- A drag that starts in a page stays within it: no system drag
  starts, so nothing can be dragged out of a page (to another tab,
  window, or application), and such a drag released anywhere but over
  its own page is cancelled. Files dragged in from another application
  are dropped on the page; text, links and images dragged in from
  another application are not. The pointer during such a drag is
  followed on macOS only.
- Without the system title bar, Windows 11's snap-layouts flyout on the
  maximize control is not available (snap by dragging still is), and the
  frameless window has not been tried on macOS.
- macOS has had one run by hand (2026-10-20: launch, a page, the
  extension manager starting and shutting down); the rest of the manual
  checklist is untried there (see the handoff in `CLAUDE.md`).
- On GitHub's Intel macOS runner, the first launch of a fresh profile
  sometimes never loads a page; a second launch does (C6 in
  `docs/upstream-issues.md`). Not seen on Apple silicon, and no Intel
  Mac has been tried by hand.
- Extensions: an action popup on macOS is a borderless child window of
  the browser window (`popup.rs`); it was built from the Windows
  behaviour and not yet clicked by hand.
  Extensions see Nautilus's tabs and windows through a bridge that
  replaces `chrome.tabs` and `chrome.windows`: pinning, muting state,
  window bounds and focus changes asked for by an extension are not
  carried out, `windows.create` always opens an ordinary window, and a
  tab cannot be moved between windows (side panels, tab groups and
  shortcuts have the next bullet). A page's address and title are
  given only to an
  extension whose manifest has the `tabs` permission or a matching host
  permission (`activeTab` and optional permissions are not counted; in
  Manifest V3 a host pattern counts only under `host_permissions`). A host
  pattern never grants a file page; an extension with the `tabs` permission is
  given a file tab's address and title, as in Chrome.
  `captureVisibleTab` captures only a web page (`http`, `https`, `ftp`,
  `data`) or the extension's own pages.
  An unpacked extension runs from a copy in the profile; load the
  folder again to pick up edits. An unpacked extension that an earlier build
  loaded from your own folder moves into such a copy, which takes the original's
  on or off state. One without a `key` gets a new id: the original stays in
  the list, switched off, and must be removed by hand (Chromium refuses the
  engine's removal, which needs a user gesture); its stored data stays with its
  old id. An extension whose bridge cannot be put in is switched off, with a
  message.
  A click on an action with no popup reaches the extension's worker
  through the bridge. An extension with a service worker has the worker
  bridged (store installs, "Load unpacked…" and the test control alike), and
  every enabled extension's pages (popup, options page, a page shown as a tab)
  are bridged on their own lane, with or without a worker, so a page's
  `chrome.tabs` calls are answered like a worker's. An extension page's
  `iframe`s have no `chrome.tabs`. The relay page and the helper's pages are
  not bridged, and neither is Chromium's own PDF viewer, which is an
  extension page too and keeps Chromium's `chrome.tabs`. A tab an extension is
  debugging is kept painted, whether the debugger was attached from the
  extension's worker or from one of its pages, and counts as visible to its
  own page meanwhile; a background tab nothing
  reported as debugged is hidden, so DevTools ("Inspect") on a background
  tab is slow until it is shown. A debugged tab is hidden again when its
  extension is reloaded and the browser sees its session end (measured
  with the test extension, `run.sh reload`, and with the extension's list
  held, `run.sh zombie`, where the worker target shows the reload); a
  bridge page that will not load is given up after five openings: its
  extension's clicks are refused until the extension changes, and its
  debuggers are kept (the browser forgets a debugger only on the worker's
  own word, or when the extension is off or its tab closes). A page's
  report of a debugger on a tab the browser cannot name yet is dropped, not
  kept for later. A debugger attached from a page stays on its tab when
  that page closes, as in Chrome, and the tab stays painted until the
  extension detaches. A symlink in an
  unpacked extension is not copied: it is skipped with a warning that
  names it, and a worker entry that is a link or missing fails the load.
  Dot-files and dot-directories (`.git`, `.DS_Store`) are not copied
  either; a worker entry under one fails the load with a message saying so.
  The bridge builds on Windows but has not run there; the test control's
  Unix owner-and-mode rule and its Windows profile-folder rule are not run
  there either.
  The Web Store
  may show "Switch to Chrome" instead of an install button (install
  through the puzzle menu or Settings then); when it shows "Add to
  Chrome", the button installs through Nautilus but the page reports
  the install as cancelled. Store extensions do not update themselves.
  Themes and apps are not listed. Chromium records an install, switch, or
  removal in its preferences up to ten seconds later, so closing the
  browser within that time keeps the process alive, windowless, until
  it has.
- Extension side panels, tab groups and shortcuts, where they differ
  from Chrome or stop short. Chromium's own side panel, tab groups and
  commands know nothing of Nautilus's windowless tabs (C11 to C13 in
  `docs/upstream-issues.md`), so Nautilus answers `chrome.sidePanel`,
  `chrome.tabGroups` and `chrome.commands` itself, on `chrome` and on
  `browser`, and a function it does not know rejects as unsupported
  rather than reaching Chromium.
  - `sidePanel.open` needs no user gesture: an extension can open its
    panel at any time, which Chrome refuses (C20). A click or a
    shortcut Nautilus delivers grants no `activeTab` either.
  - The panel is 360 points wide, at the right, and cannot be resized
    or moved; it is not drawn in full screen or in a window too narrow
    for it and the page (it is back when there is room).
  - A panel has no context menu, takes no text from an input method
    (as pages take none), and cannot use the microphone or the camera;
    a window it opens becomes a tab without an opener.
  - A tab's `setOptions({tabId, enabled: false})` cannot hide the
    window's panel on that tab alone.
  - An extension that lists `sidePanel` only under
    `optional_permissions` cannot use a side panel, even after the
    permission is granted: Nautilus reads the permission from the
    manifest's `permissions` alone, shows no panel for such an
    extension and opens none on a click of its button.
  - A panel is not restored after a restart, and a panel's page loads
    again each time the panel is opened. Options set with `setOptions`
    last for the run; only `setPanelBehavior` is kept.
  - A message from a panel's page has no `sender.tab`, as in Chrome;
    the first one a panel sends as it loads is held in the page until
    the extension's worker knows the panel (two seconds at the very
    most). The first message a just-started worker or popup receives
    from a panel that was already open can still carry one (with
    `index` and `windowId` -1), and a port from a panel
    (`runtime.connect`, `runtime.onConnect`) keeps the `sender.tab`
    Chromium gives it.
  - A message a web page sends the extension from a frame in its
    panel (`externally_connectable`, `runtime.onMessageExternal`) has
    no `sender.tab` either, from the first one. Where the extension
    has not been told who the sender is (its worker was just started,
    by that message perhaps), the message waits for the browser's
    answer, for 5 seconds at the very most (then it is delivered with its
    tab and a console error says so); if no listener then answers it
    or keeps it open, a worker answers with nothing (no `runtime.lastError`,
    which Chrome sets for a message nobody answers), and an extension page
    keeps its channel open, so another context's answer still reaches the
    sender. Messages from one tab are held in order. An external port
    (`runtime.onConnectExternal`) keeps the `sender.tab` Chromium
    gives it, and so does a message from a page framed in another
    extension's panel.
  - Every tab group is grey: a folder has no colour, and a colour
    passed to `tabGroups.update` is ignored. `tabGroups.move` is
    refused and `tabGroups.onMoved` never fires. Tabs are grouped
    within their own window only: `tabs.group` with tabs of two
    windows, or into a group or a window that is not the tabs' own,
    is refused (`Tabs can only be grouped within their own window.`),
    where Chrome moves the tabs to the group's window.
  - `commands.getAll` reports the shortcut a command declares even
    when a Nautilus shortcut has the keys and the command can never
    fire, or the shortcut is switched off in Settings (Settings shows
    which are not active or off). An extension's shortcut can be
    switched off but not assigned or changed. A command declared
    `"global"` is an ordinary shortcut of the window, with whatever
    keys it suggests (Chrome gives a global command only Ctrl+Shift
    and a digit, Command+Shift on macOS, and none to a toolbar
    button's command).
  - What an extension sets on its toolbar button is not shown: the
    badge and its colours, a title, an icon set at run time.
    `chrome.action` is Chromium's own and Nautilus draws the button
    from the manifest. `action.getUserSettings` is Chromium's answer
    too, which knows nothing of the pins here (read in the code, not
    seen to matter).
  - An optional permission granted while an extension runs
    (`permissions.request`) gives its API to the extension's running
    worker and pages only when the API's name sorts before `sidePanel`
    (for an extension with the side panel permission; else before
    `tabGroups`, else before `tabs`): `cookies`, `downloads`,
    `notifications` and `scripting` arrive, `storage` and
    `webNavigation` only when the worker or page starts again (C19;
    seen for `cookies` and `storage`).
  - An event for an extension's worker (a command among them) that is
    queued while the worker is being replaced is dropped; a click is
    not.
  - Not run on Windows. On macOS nothing here has been done with a
    real pointer or key by the project's own runs (checklist item 25).
- **H.264 and AAC are in stable builds only.** Stable builds play them,
  with ffmpeg's software decoders and the system's where Chromium uses
  them. Developer builds are built against the stock CEF binary and do
  not, so a page that serves only H.264 shows its "missing codecs"
  message there. VP8, VP9, AV1, Opus and Vorbis play in both. The switch
  to Stable is in Settings, Updates. Of what `proprietary_codecs` turned
  on, only H.264 video and AAC audio playback were seen to work, in CI on
  all three targets, with hardware decoding switched off. H.264 encoding
  (OpenH264), H.264 and H.265 in WebRTC, and HEVC through the system's
  decoders were not tried. The owner has not yet confirmed a Google Drive
  preview of an MP4.
- **A crash inside Chromium on a stable build is not symbolised.** The
  custom CEF is built with `symbol_level=0`, and the stock build's
  symbols do not match it. Nautilus's own symbol files (the dSYM and the
  `nautilus.pdb`) ship as before.
- **Intel Macs.** GitHub retires its Intel runners in the autumn of 2027.
  CEF is already cross-built from the arm64 runner; the Nautilus binary
  and its smoke test are not.
- **Patents.** Stable builds are public releases with ffmpeg's H.264 and
  AAC decoders, the owner's decision of 2026-12-23 with the research in
  hand: the pools make no exception for free software, comparable
  projects ship the same arguments, and no enforcement against a free
  distributor was found. To be looked at again if the project gains
  revenue, an organisation or a large audience.
- The macOS menu bar (osmena's: Nautilus, File, Edit, View, History,
  Bookmarks, Profiles, Tab, Window) has not yet been tried on a Mac by
  hand; nor has the Profiles menu there, which since 2026-10-26 lists
  the profiles by name with Edit…, Add Profile… and Delete Profile. Its Edit entries reach the page as CEF frame commands, the way
  the page context menu's do.
- Restore previous windows on launch is stored in `settings.toml` but not yet
  acted on.
- No history UI or sync.
- Thorium (a Chromium fork with compiler and feature patches) publishes no
  CEF distribution. Stable builds use a CEF that Nautilus builds itself
  (`ci/cef/`, see "Building CEF"), without Thorium's compiler flags. The
  recipe has a slot for build patches (`patches` in the pin), and none is
  used. See `docs/design-plans/2026-10-19-nautilus-chromium-browser.md`.
- Typing `chrome://extensions` into a `view-source:` tab did not
  navigate in a debug run. The likely cause is Chromium or CEF refusing
  a WebUI navigation out of a view-source tab, not Nautilus's hook,
  which logs every cancel and logged none. It was not tried on a normal
  tab.

## Licences and notices

Stable builds contain FFmpeg, built by Chromium's build with
`ffmpeg_branding=Chrome`, under the LGPL 2.1 or later. The FFmpeg source
is the revision that Chromium 156.0.8078.100 pins,
`9db86ce5b5b454dfc96c435f9f0723012980c37f`; the files
`ffmpeg-revision-macos-arm64.txt`, `ffmpeg-revision-macos-x64.txt` and
`ffmpeg-revision-windows-x64.txt` in the `cef-156.0.31-r1` release record
it, and all three are the same. The source is at
`https://chromium.googlesource.com/chromium/third_party/ffmpeg`.

The build arguments are the three `args-*.gn` files attached to that
release. The recipe is `ci/cef/` in this repository. Together with the
FFmpeg source they are what is needed to rebuild the library.

CEF's `LICENSE.txt` and Chromium's credits, `CREDITS.html`, are in each
CEF archive attached to the release, as the release notes say. The
packaged application does not carry either file. The macOS bundle copies
the CEF framework and the helper apps, and the Windows installer takes the
runtime files that the `resources` globs in `crates/nautilus/Cargo.toml`
match, which name neither file. So the notices are in the release and not
in the package; a Todo item tracks shipping them.

## Todo

- [ ] macOS `.dmg`, and a Developer ID signature in place of the ad-hoc one
- [ ] Renderer sandbox (`bootstrap.exe` on Windows, helper layout on macOS)
- [x] Accelerated off-screen rendering (shared textures) on macOS
- [ ] Accelerated off-screen rendering on Windows (a D3D11 shared texture, which a GL context cannot take without an interop layer)
- [ ] IME composition for page text fields, and text from the emoji
      palette and dictation (E2)
- [ ] Register as a browser on Windows (the installer's `Capabilities`
      keys) and offer to become the default there
- [ ] An Icon Composer icon for macOS 26
- [ ] A history page
- [ ] Assigning and changing an extension's keyboard shortcut, and
      `commands.getAll` telling an extension which of its shortcuts
      the keymap leaves it
- [ ] An extension's badge, title and icon on its toolbar button
- [ ] The extension side panel's checklist item (25) on Windows
- [ ] Ship CEF's `LICENSE.txt` and `CREDITS.html` in the macOS bundle and
      the Windows installer (they are in the release only)
- [ ] Confirm a Google Drive preview of an MP4 plays on a stable build
      (the owner's check)
- [ ] Try H.264 encoding, H.264 and H.265 in WebRTC, and HEVC on a stable
      build, and say which work
- [ ] Symbols for Chromium in a stable build (`symbol_level=0` today)
- [ ] Measure the custom CEF's speed against the stock binary
- [ ] See the first scheduled stable run fire (it has not yet)
- [ ] Decide the Intel macOS build before GitHub retires its runners
