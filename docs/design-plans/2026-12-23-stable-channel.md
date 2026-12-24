# Stable Channel Design

## Summary

Nautilus gets two release channels. **Stable** is built weekly (and when a
repository admin asks) against a CEF that this repository builds from
source with H.264 and AAC, and is what the update check follows by
default. **Developer** is what exists today: every green push to `main`,
built against the stock CEF binary, so day-to-day work stays fast.

The expensive part, a from-source CEF build of 17 to 22 hours per target
on GitHub's free runners, is kept apart from the release. CEF is rebuilt
only when its pin or its build recipe changes, by a workflow of chained,
resumable jobs that publishes the three archives as a release of this
repository. The weekly stable release then only downloads those archives,
builds Nautilus against them, proves that H.264 and AAC really play, and
publishes. osmena learns that a brand may announce builds on more than one
channel, keeps one channel choice for the whole browser, and never
installs an older build than the one running.

## Definition of Done

Confirmed by the owner on 2026-12-23.

1. **A CEF source-build workflow in Nautilus.** It builds CEF at the
   pinned version (currently 156.0.31) as an official PGO/ThinLTO build
   with `proprietary_codecs=true ffmpeg_branding=Chrome`, for macOS arm64,
   macOS Intel (cross-built) and Windows x64, on free GitHub runners using
   resumable chained jobs. It runs when the CEF pin or build recipe
   changes and on a manual run restricted to a repository admin (with a
   force-rebuild option). It publishes the three archives as a release in
   the Nautilus repository, after checking that the archive names and
   headers match the stock distribution and that the codecs were compiled
   in.
2. **A stable release workflow.** Weekly on a schedule, plus an
   admin-only manual run, it builds `main` against the custom CEF and
   publishes a stable release. It fails if the custom CEF is missing
   rather than falling back to stock, and a smoke test must actually play
   H.264 video and AAC audio with hardware decoding off before anything
   is published.
3. **The developer channel.** Every green push to `main` keeps building
   against stock CEF as today, published as a pre-release with its own
   fixed manifest URL.
4. **Channels in osmena.** A browser-wide update channel setting (Stable
   by default, or Developer) in the settings window; the update check
   follows the chosen channel; a build never downgrades; browsers already
   installed move to stable on their own at the first stable release.
5. **A slot for optimisation patches.** The CEF recipe can carry optional
   build patches, with none applied at first, so Thorium's `-O3` and
   link-time settings can be tried later and kept only if measured.
6. **Documents.** README, CHANGELOG and CLAUDE.md/AGENTS.md updated in
   both repositories, including the ffmpeg LGPL notice and the removal of
   the "No H.264 or AAC" limitation for stable builds.

**Out of scope:** a beta channel, paid or self-hosted runners, applying
Thorium's flags, AVX2, channels for Paladin (it keeps its single
channel), and code signing.

## Glossary

- **Channel**: a stream of builds a browser can follow. `Stable` or
  `Developer`.
- **Stock CEF**: the binary distribution from `cef-builds.spotifycdn.com`
  that `cef-dll-sys` downloads. An official PGO/ThinLTO build without
  H.264 or AAC.
- **Custom CEF**: the same CEF commit built here with the two codec
  arguments. Same headers and API hash, so the `cef` crate cannot tell
  them apart.
- **CEF pin**: `ci/cef/pin.toml`, naming the CEF version, commit, branch
  and Chromium tag, the GN arguments, the patches and a recipe revision.
- **Recipe revision**: a number in the pin, raised when the arguments or
  patches change without the CEF version changing. Version plus revision
  name a CEF release (`cef-156.0.31-r1`).
- **Stage**: one job of the chained CEF build. It restores the build
  tree, runs ninja until its time budget is spent, and saves the tree for
  the next stage.
- **Build number**: `github.run_number` of the CI workflow, stamped into
  the binary (`OSMENA_BUILD_NUMBER`). One sequence for both channels.

## Architecture

### Channels and build numbers

Both channels are built by the one CI workflow, so they share its run
number. A push builds the developer channel; `schedule` and
`workflow_dispatch` build stable. A stable build therefore always has a
higher number than every developer build that existed when it started,
and the existing rule "install only a manifest whose build is newer"
needs no change to be safe across channels:

- On stable, toggling to Developer: the newest developer build is newer
  or it is not; if it is, it installs.
- On a developer build, toggling to Stable: nothing installs until a
  stable build with a higher number exists, which the next weekly run or
  a manual run produces. No downgrade ever happens, which matters because
  Chromium does not promise to read a profile written by a newer version.

The concurrency group gains the event name, so a push to `main` cannot
cancel a stable run in flight.

### Where the manifests live

- **Stable:** `releases/latest/download/latest.toml`, the URL every
  installed build already checks. Stable releases are tagged
  `stable-<n>` and are the only ones marked "latest".
- **Developer:** `releases/download/channel-developer/latest.toml`. The
  release `channel-developer` is a permanent pre-release holding only
  that file, replaced on every developer build. The build's own assets
  stay in its `build-<n>` release, now a pre-release.

Migration needs no step by hand. Until the first `stable-*` release
exists, the release job keeps marking developer builds "latest", so
installed browsers go on updating as they do now. From the first stable
release on, an installed browser of any age sees it at the old URL, and
it has a higher number, so it installs. That build knows about channels
and defaults to Stable.

### osmena: the vocabulary and the setting

- `osmena_core::update`: `Channel { Stable, Developer }` with a stable
  name for files (`stable`, `developer`) and a label. `UpdateSource`
  gains `developer_manifest_url: Option<&'static str>`; `manifest_url`
  stays and means stable. `Manifest` gains an optional `channel`
  (defaulted, so old manifests parse), carried into `AvailableUpdate` for
  the log and for dropping a late report.
- `Brand::channel: Option<Channel>`, stamped at compile time from
  `OSMENA_BUILD_CHANNEL` like the build number. It is for display and the
  run log only; no decision reads it. `describe_build` becomes "Nautilus
  0.1.0 (build 131, stable)".
- The choice is the browser's, not a profile's. Every open profile shares
  one updater and one update status, so a per-profile channel would have
  two profiles pulling the browser two ways. It is kept in
  `update.toml` in the brand's data directory, beside
  `open-profiles.toml`, read by the shell at start.
  `Browser::update_channel` carries it into each model the way
  `Browser::update` carries the status. The user's action is
  `Command::SetUpdateChannel`; `dispatch` sets the model and answers
  `EngineAction::SetUpdateChannel`; the profile asks the process with a
  `Request`, and `Shell::after_turn` writes the file, tells the updater,
  copies the choice into every profile and starts a check.
- `Updater` holds the brand's source and is told the channel per check.
  On a change of channel a `Ready` or `Downloading` status is dropped
  back to `Idle`, and a report that names another channel than the
  current one is ignored.
- The settings window's Updates section gains a "Channel" row with the
  two choices, drawn only when the brand names a developer manifest
  (Paladin does not, and shows nothing new). Under it, one line when the
  running build is newer than the chosen channel's newest: "This
  developer build is newer than the latest stable release. It moves to
  stable at the next one."

`UpdateSource` and `Brand` gain fields, so every brand literal changes;
Paladin sets `developer_manifest_url: None` and
`channel: None` when its pin next moves.

### The CEF pin and the build recipe

`ci/cef/pin.toml` is the one input of the CEF build:

```toml
cef_version = "156.0.31"
cef_commit = "e603d97dd5cb8b0e37d8f1daa2bc5c7eab1aa7a5"
branch = 8078
chromium = "156.0.8078.100"
automate_git_blob = "9c0a6695396ae8397a17c4a406ae8f9becf1fa29"
recipe = 1
gn_defines = "is_official_build=true proprietary_codecs=true ffmpeg_branding=Chrome symbol_level=0"
patches = []
```

A test in `xtask` fails when `cef_version` disagrees with the `cef`
crate's version in `Cargo.lock`, so a CEF bump cannot merge without the
pin, and a pin change is what starts a CEF build.

`ci/cef/build.py` (Python, since depot_tools needs it and it runs on
both systems) does the work, with one subcommand per step so a stage can
stop between them and each can be run by hand:

- `sync`: fetch `automate-git.py` at the pinned commit, check its blob
  hash, and run it with `--no-build --no-distrib --no-chromium-history
  --with-pgo-profiles --force-config` and the target's architecture flag;
  then apply `patches`.
- `build`: `ninja` for the one Release out directory
  (`GN_OUT_CONFIGS`), stopped cleanly when the stage's time budget is
  spent. Intel macOS is `CEF_ENABLE_AMD64=1 --x64-build` on the arm64
  runner.
- `distrib`: `make_distrib.py --minimal --no-docs --allow-partial` with
  `CEF_ARCHIVE_FORMAT=tar.bz2`, the only format `download-cef` 3.0.1
  reads.
- `verify`: the checks under "What proves a CEF build" below.

### The chained CEF workflow

`.github/workflows/cef.yml` runs on a push to `main` that touches
`ci/cef/**` and on `workflow_dispatch` (inputs: `force`, and
`resume_run_id`). Its first job decides whether there is anything to do
(the release `cef-<version>-r<recipe>` already holds all three archives
and `force` is unset: stop) and, for a manual run, refuses an actor whose
permission on the repository is not `admin`.

Each target is a chain of pre-declared stage jobs joined by `needs`,
calling one reusable workflow (`cef-stage.yml`). A stage:

1. frees disk (simulators, extra Xcodes, Android SDK, .NET; on Windows
   picks the roomier drive and a short path);
2. restores the previous stage's tree from its artifact (zstd, in 1 GB
   parts), or from `resume_run_id`'s for a rerun after a broken chain;
3. runs the next `build.py` step with a five-hour budget;
4. saves the tree, or, when `verify` passed, uploads the archive and
   reports `done`, which later stages read and skip on.

Eight stages are declared per target; four are expected to be used. The
last job publishes: it creates the release `cef-<version>-r<recipe>` with
the three archives under plain names (`cef-macos-arm64.tar.bz2`, and so
on, since a `+` in a release asset's name does not survive), a
`SHA256SUMS`, each target's `args.gn`, and the pin.

### What proves a CEF build

Before an archive is published, `verify` requires all of:

- the archive's own name equals the stock one for that target, so the
  `cef` crate's version check passes;
- `include/`, `libcef_dll/`, `cmake/` and `CMakeLists.txt` are identical
  to the stock minimal archive's, since cef-rs ships bindings generated
  from the stock headers;
- `args.gn` holds both codec arguments, and ffmpeg's ninja files compile
  `libavcodec/h264dec.c` and the AAC decoder.

### The stable release

In `ci.yml`, a `schedule` (weekly, at an off-minute) or
`workflow_dispatch` run is a stable run. A first job refuses a manual run
from a non-admin, and ends a scheduled run early when `main` has not
moved since the last stable release. Then the existing `check` job runs
as it does for a push, and `package` differs in four places:

- It downloads the CEF release for the pin, checks `SHA256SUMS`, renames
  each archive to its stock name and unpacks it with `export-cef-dir
  --archive` into `CEF_PATH`. No release for the pin is an error that
  names the missing tag.
- It sets `CEF_DOWNLOAD_URL` to an address that cannot answer, because
  `cef-dll-sys` otherwise downloads stock CEF without a word when
  `CEF_PATH` fails its check. After the build it compares the packaged
  framework's (or `libcef.dll`'s) hash with the custom archive's.
- It stamps `OSMENA_BUILD_CHANNEL=stable`.
- It runs the codec smoke test: the bundle opens `ci/codec-smoke.html`
  with accelerated video decode switched off, the page plays a small
  H.264/AAC file checked in beside it and puts the outcome in its title,
  and the job reads the title from the log as the existing smoke test
  does. Software decode is the point: it is what the stock build lacks,
  and it does not depend on the runner's hardware.

`release` then tags `stable-<n>`, writes the manifest with
`channel = "stable"` and marks the release "latest". For a push it tags
`build-<n>` as a pre-release (or "latest" while no stable release
exists) and replaces `latest.toml` on `channel-developer`.

### Optimisation patches

`patches` in the pin lists files under `ci/cef/patches/`, applied to the
Chromium tree after `sync`. It is empty at first. A change there raises
`recipe`, which builds a new CEF release beside the old one; the stable
run uses whichever the pin on `main` names, so a patched CEF that
measures no better is dropped by reverting the pin. The first candidate
worth measuring is not Thorium's: CEF's library target appears not to
opt in to `thinlto_optimize_max`, as Chrome's own binaries do, which
would mean it links at LTO level 0. That is to be confirmed on a real
link line from the first build's log before anything is tried.

## Existing Patterns

- **The model carries what the shell knows** (`Browser::update`,
  `Browser::profiles`, `Browser::default_browser`): the channel goes the
  same way, and the settings window draws from the model.
- **Every user action is a `Command`**, and what the process must do for
  a profile is a `Request` carried out in `Shell::after_turn`.
- **Branding is injected**: the developer manifest's URL is the brand's;
  osmena names no repository.
- **A build-time stamp read with `option_env!`**: `OSMENA_BUILD_CHANNEL`
  beside `OSMENA_BUILD_NUMBER`.
- **The smoke test reads a page's title from the log** with
  `--exit-after`; the codec test is a second page for the same
  mechanism.
- **`CEF_PATH`** already takes a distribution from anywhere;
  `find_framework` in `bundle_mac.rs` already resolves it.
- **Shipping order**: osmena first, its CI on both systems, then the
  browser's pins.

## Implementation Phases

### Phase 1: Channels in osmena's model and updater

`Channel`, the two new fields, `Manifest::channel`, `Brand::channel`,
`Browser::update_channel`, `Command::SetUpdateChannel`,
`EngineAction::SetUpdateChannel`, the `Request`, `update.toml`, and
`Updater` told the channel per check. Tests in core (parsing, the
defaulted field, dispatch) and the shell (the file, a late report from
the other channel dropped). Done when the workspace's tests and both
clippy runs are clean.

### Phase 2: The settings row

The Channel row and its line, drawn only for a brand with a developer
manifest; the pure helpers tested, and `sheet_of_the_general_section`'s
sibling for the Updates section drawn for the eye. osmena's README,
CHANGELOG and CLAUDE.md. Push, and wait for its CI.

### Phase 3: Nautilus on two channels, developer only

Move the pins; the brand's developer URL and channel stamp;
`update-manifest.sh` takes a channel; the release job's tags,
pre-release flag, the "latest while no stable exists" rule and the
`channel-developer` release; the concurrency group. Done when a push
produces a developer build that an installed browser still updates to.

### Phase 4: The CEF recipe, run by hand for one target

`pin.toml`, the `xtask` test against `Cargo.lock`, `build.py` with its
four steps, and `cef-stage.yml` and `cef.yml` for macOS arm64 alone.
Done when a manual run publishes one archive that passes `verify`, and
a local bundle built against it plays an H.264/AAC file. This phase
finds out what the free runner really allows (disk, memory at the
ThinLTO link, the number of stages), and the later phases take their
numbers from it.

### Phase 5: All three targets

Intel macOS cross-built, Windows x64, the publishing job, `force` and
`resume_run_id`, the admin check. Done when `cef-156.0.31-r1` holds
three verified archives.

### Phase 6: The stable release

The stable path of `ci.yml`: the gate, the CEF download with no
fallback, the hash comparison, the channel stamp, `codec-smoke.html`
and its media file, the `stable-<n>` release. Done when a manual run
publishes a stable release and the owner's installed browser updates to
it and plays the Drive preview that started this.

### Phase 7: Documents and the hand checks

README (the limitation removed for stable, "Releases and updates"
rewritten for two channels, how to bump CEF, the codec and LGPL
notice with the ffmpeg source revision and `args.gn`), CHANGELOG,
CLAUDE.md and AGENTS.md, the root index. A checklist for the owner:
toggle to Developer and back, the line under the row, a second profile
showing the same choice.

## Additional Considerations

- **The chain is the fragile part.** A lost runner or a runner image
  that changes mid-chain breaks it; `resume_run_id` is why a break costs
  one stage and not a day. Artifacts of a finished chain are deleted;
  those of a broken one are kept seven days.
- **Runner images move.** Free disk on the Windows and macOS runners has
  changed without notice before, and CEF's and Chromium's documents
  disagree on the Xcode and Visual Studio versions for this branch.
  Phase 4 settles the macOS side; Phase 5 the Windows side.
- **Intel macOS ends.** GitHub retires its Intel runners in fall 2027.
  CEF is cross-built from the start; the Nautilus binary and its smoke
  test still use the Intel runner until then.
- **CEF 156.0.34 and later ship as `.tar.xz`**, which `download-cef`
  3.0.1 cannot read. The custom build always writes `.tar.bz2`; the
  stock path needs a newer `cef` crate, as it would anyway.
- **A CEF bump takes a day before stable can follow.** The developer
  channel moves at once; a stable run in between fails on the missing
  release, by design, and says which tag it wants.
- **Scheduled workflows stop** after sixty days without activity in a
  public repository; the README says how to switch one back on.
- **Patents.** Stable builds are public releases with ffmpeg's H.264 and
  AAC decoders, the owner's decision of 2026-12-23 with the research in
  hand: the pools make no exception for free software, comparable
  projects ship the same arguments, and no enforcement against a free
  distributor was found. To be looked at again if the project gains
  revenue, an organisation or a large audience. The switch also turns on
  OpenH264 encoding, H.264 and H.265 in WebRTC, and HEVC through the
  system's decoders.
- **No symbols for the custom CEF** (`symbol_level=0`), so a crash
  inside Chromium on stable is not symbolised. The stock build's symbols
  do not match.
- **Not measured here:** any speed difference between stock and custom
  CEF. The arguments are the stock ones plus codecs, so none is
  expected.
