# The CEF build for the stable channel

This directory builds the Chromium Embedded Framework that the stable
channel's Nautilus is built against: CEF 156.0.31 with H.264 and AAC, for
macOS arm64, macOS x64 and Windows x64, on free runners. `pin.toml` is the
one input (the version, the commit, the Chromium tag, the blob id of CEF's
`automate-git.py`, the GN arguments and any patches); `build.py` does the
work in steps (`sync`, `headers`, `build`, `distrib`, `verify`);
`.github/workflows/cef-stage.yml` runs one stage of it on a runner, and
`.github/workflows/cef.yml` chains the stages. `cef.yml` starts in two
ways: on a push to `main` that changes `ci/cef/pin.toml` or a file under
`ci/cef/patches/`, and by hand (`workflow_dispatch`). What a run publishes
is set out in "Starting a run and the release" below. The design is
`docs/design-plans/2026-12-23-stable-channel.md`.

## Running a step by hand

Run from the repository root. `DIR` is the build tree: a short path with
no spaces and about 150 GB free. `T` is `macos-arm64`, `macos-x64` or
`windows-x64`.

```
  python3 -I ci/cef/build.py stage   --target T --work DIR --stop-at EPOCH
  python3 -I ci/cef/build.py sync    --target T --work DIR
  python3 -I ci/cef/build.py headers --target T --work DIR
  python3 -I ci/cef/build.py build   --target T --work DIR [--stop-at EPOCH]
  python3 -I ci/cef/build.py distrib --target T --work DIR
  python3 -I ci/cef/build.py verify  --target T --work DIR
  python3 -I ci/cef/build.py name    --target T          (the stock archive's name)
  python3 -I ci/cef/build.py tag                          (the CEF release's tag)
  python3 -I ci/cef/build.py recipe-id [--pin PATH]       (the digest of what the pin builds)
  python3 -I ci/cef/build.py patch-names [--pin PATH]     (the patches the pin lists, one a line)
  python3 -I ci/cef/build.py pin-value KEY [--pin PATH]   (cef_version or chromium: the release notes' field)
  python3 -I ci/cef/build.py --self-test
```

`stage` runs whatever comes next (sync, then headers, then build, then
distrib and verify) and stops the build cleanly at EPOCH (seconds), so a CI job can
save the tree and a later job go on. When `$GITHUB_OUTPUT` is set, `stage`
also appends `status=running` or `status=done` to it. Exit status: 0 done;
1 a step or a check failed; 2 the run could not be made; 3 the time was
spent with work left (`build` and `stage`).

The self-test runs the pure functions on sample data, the build year,
the `.sha1` comparison, a real two-member tar, the stop of a fake ninja
and `stage`'s marks with fake steps. It needs no build and no network:

```
python3 -I ci/cef/build.py --self-test
```

It prints one `PASS` or `FAIL` line per check and then `RESULT PASS` or
`RESULT FAIL (n)`.

`recipe-id`, `patch-names` and `pin-value` read `ci/cef/pin.toml`, or the
file given by `--pin`, and print to standard output. `recipe-id` reads the
patches the pin lists from the `patches` directory beside the pin, and
prints the digest the resume checks compare. `pin-value` takes `cef_version`
or `chromium` and fails, printing nothing, when that field is not a version.

`verify` leaves in `DIR/publish/` what a release holds: the archive under
its plain name (`cef-<target>.tar.bz2`), the target's `args.gn`
(`args-<target>.gn`) and the ffmpeg revision that was compiled
(`ffmpeg-revision-<target>.txt`).

## What the steps check

- **sync** runs automate-git, applies the patches, runs CEF's configure step
  (which generates the output directory) and then the codec checks: `args.gn`
  sets `proprietary_codecs`, `ffmpeg_branding` and `is_official_build`, and
  ffmpeg's ninja files compile the H.264 and AAC decoders. A failure there
  stops the chain at sync, not hours later at verify.
- A sync that did not finish starts afresh. automate-git skips its gclient
  sync when `DIR/chromium/src` exists, so `sync` removes `DIR/chromium` first,
  with a log line, unless `sync` is marked done.
- **headers** generates CEF's headers again with the Python the stock
  builders used (on macOS `/usr/bin/python3`; elsewhere the one running
  `build.py`), copies the stock header's two "last updated" dates into
  `src/cef/cef_api_untracked.json`, and compares the tree's headers with
  the stock archive's (`distrib` formats the files later, so bytes cannot
  be compared yet). Blank lines, `#include` lines and the white space of
  code lines are left out; a comment keeps its words, its runs of white
  space counting as one space. So a PASS does not cover an `#include` line
  added, removed or renamed, nor white space inside code: verify, byte for
  byte, is what catches those. A file under `include/capi/` that differs fails the
  step, with its difference printed. One that is missing from the tree also
  fails the step, and is named, with no difference; any other file that
  differs is a warning, and a stock file the tree lacks is logged as skipped
  (the build and distrib write those). The generator's
  path and its `--version` are logged before it runs. A tree restored from
  before this step existed has its build, distrib and verify marks removed,
  so they run again.
- **verify** repeats the codec checks, fetches the stock archive if it is not
  there, and checks its SHA-1 against the CDN's `.sha1` file (the same URL
  with `.sha1` added); a copy that does not match is removed and verify
  fails. The stock archive's `include/cef_version.h` must have exactly one
  `COPYRIGHT_YEAR` line, and it must name the year `stock_year` in
  `pin.toml` says. Then every file under `include/`, `libcef_dll/`, `cmake/`
  and the top `CMakeLists.txt` is compared by hash with the stock archive's,
  byte for byte. Only the build's year is excepted ("The build year", below):
  a file that differs in any other byte fails.
  A failure prints the first ten differing files (a diff, or the sizes of a
  file over 256 KiB); if that cannot be printed the reason is logged, and the
  failure stands.
- The build's budget: when the time is spent, ninja's whole process group gets
  SIGTERM, has 30 seconds to stop, and is then killed with SIGKILL.

## The build year

CEF writes the year of the build into the copyright on the first line of
about 490 generated files, under `include/` and `libcef_dll/`, and into
`COPYRIGHT_YEAR` in `include/cef_version.h`. The year says when a build was
made, not what was built, so `headers` and `verify` read our file's year as
the stock archive's (`at_stock_year` in `build.py`) and compare everything
else byte for byte. Until January 2027 the year was compared too, and no
build could pass in a later year than its stock archive's.

The exception is narrow. It covers the two forms of first line that CEF's
generator writes (`tools/cef_parser.py`) and the one `#define` in
`include/cef_version.h`, and only a year after `stock_year` and not after the
clock's. Any other copyright line, a year anywhere else in a file, and any
other year are differences. `verify` logs how many files carried another year.

`stock_year` in `ci/cef/pin.toml` is the year the stock archive was built in:
`verify` checks it against the archive's `COPYRIGHT_YEAR`. Every step refuses
to run when the clock is before it. A chain may cross New Year.

## Building locally against a custom CEF

With a green `cef.yml` run, its archive can be used by this Mac's
Nautilus in place of the stock CEF. Run `name` from the repository root,
before changing directory:

```bash
run=<the cef.yml run id>
name=$(python3 -I ci/cef/build.py name --target macos-arm64)
mkdir -p ~/.local/share/cef-custom && cd ~/.local/share/cef-custom
gh run download "$run" --repo thomasmost/nautilus --name cef-archive-macos-arm64 --dir download
mv download/cef-macos-arm64.tar.bz2 "$name"
~/.local/share/export-cef-156/bin/export-cef-dir --force --archive "$name" ~/.local/share/cef-156-codecs
export CEF_PATH=~/.local/share/cef-156-codecs
```

Two facts make this work. `export-cef-dir --archive` requires the stock
file name: the archive's one top directory is that name without
`.tar.bz2`, and the tool reads the version from the name. `cef-dll-sys`
accepts a `CEF_PATH` whose `archive.json` names a CEF version not newer
than the crate's; a directory it rejects makes it download the stock
build silently. The local proof is this check, which must print `0`: a
directory named for a CEF 156 release under `CEF_PATH` would make
`cef-dll-sys` download the stock build, so none may be there.

```bash
ls "$CEF_PATH" | grep -c '^156\.'
```

If the count is not 0, or the build downloaded CEF anyway, the reason is in
`target/release/build/cef-dll-sys-*/output` in the Nautilus checkout.

## The stage contract

`cef.yml` declares eight stages for each target (`macos-arm64-1` to
`macos-arm64-8`, and the same for `macos-x64` and `windows-x64`); each
runs only if the one before reported `running`.
Each stage runs `build.py stage` inside a budget of 300 minutes from the
job's start (`BUDGET_MINUTES` in `cef-stage.yml`; the job's limit is 355
minutes). A stage ends in one of three outcomes:

- **running**: the time was spent (`build.py` exit 3). The stage saves its
  tree as the artifact `cef-tree-<target>-<stage>` (kept 7 days), drops the
  tree of the stage before (already restored), and the next stage restores
  that tree and goes on.
- **done**: `build.py stage` finished and `verify` passed, and the stage
  reports `done`. The stage then uploads the archive directory as
  `cef-archive-<target>` (kept 14 days) and drops the tree of the stage
  before; the chain ends there. A failed upload fails the stage's job, and
  the verdict counts it as failed.
- **failed**: `build.py` exited with anything but 0 or 3. The stage saves
  its tree as `cef-tree-<target>-<stage>` (kept 7 days), reports `failed`,
  and fails. It does not drop the tree of the stage before, and later
  stages do not run.

A job that fails after its status was written is red for the verdict,
whatever the status says: the archive upload and the tree save run after
the status, and a failure in either fails the job. The stage after it does
not run.

A stage whose tree could not be deleted from the artifacts of the stage
before does not fail for it: the old artifact expires after its seven days.

`cef.yml` ends with a `verdict` job, which runs however the chain ended. A
gate that did not pass is red, since no stage ran. When the gate found
nothing to do, the whole run is green and no target is judged. Otherwise,
for each target the run asked for, it is green when a stage reported `done`
and that stage's job succeeded, its archive uploaded. A `done` means
`build.py stage` finished and `verify` passed; the stage then uploads the
archive. A target the run did not ask for (`only`) is not judged, and the
run is green when every target it asked for is. A chain whose eighth stage
(`macos-arm64-8`, `macos-x64-8` or `windows-x64-8`) ends `running` is red,
and its log has the command that goes on from that run's saved tree. A
failed or cancelled stage is red too; the verdict's log names the resume
command, and a stage that reported `failed` names it in its own log as
well. A target none of whose stages reported a state is red: there is no
archive.

A stage whose runner was lost, or that was cancelled, saves nothing new:
the steps after the loss or the cancel do not run, and what the chain saved
before it is still there, so resume with the command the verdict's log
names (this run first, then the runs it was resumed from).

To run one target's chain alone (its retry, without the other two), start
`cef.yml` with `only` set to that target (`macos-arm64`, `macos-x64` or
`windows-x64`; the default `all` runs the three):

```
gh workflow run cef.yml --ref <branch> -f only=macos-arm64
```

Runs of different targets from one branch go side by side; two runs of the
same choice queue. Only a run of all three targets, on `main`, publishes, so
a single-target run makes no release; its archive stays among the run's
artifacts.

To resume a failed or cancelled run without rebuilding what it finished,
start `cef.yml` with the failed run's id as `resume_run_id`. It takes a list
of run ids, separated by commas or spaces, the first preferred:

```
gh workflow run cef.yml --ref <branch> -f resume_run_id=<run id>[,<run id>...]
```

`resume_run_id` must be run ids, digits only; anything else, or any listed
run that is not a `cef.yml` run of this repository built from this recipe,
refuses the whole resume with a message naming that run. For each target,
stage 1 takes the first listed run that holds its unexpired
`cef-archive-<target>` (finished), else the first listed run that holds an
unexpired `cef-tree-<target>-*` (its newest, the highest stage number) and
restores it before building; with neither, the chain starts afresh with a
warning. The log says which run was taken and why. A failed stage's log
names the command to resume with: this run first, then the runs it was
itself resumed from. Its files come from the branch the run was started on,
so a fix pushed to the branch is what the resumed stage runs.

## Starting a run and the release

A run starts on a push to `main` that changes `ci/cef/pin.toml` or a file
under `ci/cef/patches/`, or by hand. Its first job checks that the user who
started it is a repository admin, and stops the run when they are not: a
CEF build takes most of a day of runner time.

The gate then reads the release the pin names. The release's tag is
`cef-<cef_version>-r<recipe>`; for this pin that is `cef-156.0.31-r1`,
which `python3 -I ci/cef/build.py tag` prints. The publish job creates the
release titled "CEF <tag> (H.264 and AAC)". When that release already
holds `cef-macos-arm64.tar.bz2`, `cef-macos-x64.tar.bz2`,
`cef-windows-x64.tar.bz2` and `SHA256SUMS`, the gate skips every chain,
and nothing else in the run builds or publishes.
The `force` input of a manual run, false by default, builds it again
regardless.

When the gate lets the run go on, a run on `main` makes the tag, at the
commit it runs, unless the tag already exists. A run from any other branch
makes no tag. It is a rehearsal: it builds and verifies, and it publishes
nothing.

Only a run of all three targets on `main` publishes. When every chain has
ended, and the run was not cancelled, the `publish` job uploads the three
archives with their `args-<target>.gn` and `ffmpeg-revision-<target>.txt`
files, `pin.toml` and `SHA256SUMS`. A release that does not exist yet is
created as a pre-release, never marked latest. One that exists keeps its
tag, has those files replaced and its notes rewritten. If a file is
missing, the job fails and names it.

## What the first builds showed

The first chain to finish was `macos-arm64`, on 24 and 25 December 2026
(UTC), over four runs from the branch `stable-channel`. Its figures come
first; `windows-x64` and `macos-x64`, which finished on 26 December, and
the publishing follow under their own headings.

**The runner.** `macos-26` (image `macos-26-arm64`, version
20261215.0569.1), Xcode 26.6 (`/Applications/Xcode_26.6.app`). Free disk
on `/` was 96 GiB before the cleanup and 183 GiB after it. The fullest
point seen was at the end of stage 1, after packing: 191 GiB used of 320,
107 GiB free.

**The stages.** The build is 59,101 ninja steps with `-j 3`.

| Stage | Started | Restore | Build | Steps done | Pack and upload | Tree saved |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 24 Dec 19:09 | none; sync 13 min | 19:22 to 00:04 | 27,446 | 16 min | 11.4 GB, 11 parts |
| 2 | 25 Dec 00:35 | 17 min | 00:52 to 05:31 | 12,641 | 11 min | 11.8 GB, 12 parts |
| 3 | 25 Dec 05:51 | 18 min | 06:08 to 10:47 | 18,737 | 28 min | 12.3 GB, 12 parts |
| 4 | 25 Dec 11:40 | 14 min | 11:54 to 12:09 | the last 276 | 18 min | 13.1 GB, 13 parts |

Stage 4 went on to `distrib` (2 minutes) and `verify` (1 minute), which
failed on four headers (below). The run that passed restored stage 4's
tree, ran `headers`, rebuilt 719 steps in 38 minutes, the first 7 minutes
and 18 seconds of it before ninja's first step, packaged and verified, 66
minutes in all. So a chain with no failure is four stages, about 17 hours.

**The link.** The framework's ThinLTO link fitted in the runner's memory
at the first try (about 15 minutes; 7.5 minutes the second time, in the
rebuild). The log shows ninja's step names, not the link's command line,
so the LTO level (`--lto-O`) was not read.

**The result.** `verify` printed `PASS …: the stock name, 702 files as
the stock distribution has them, both decoders compiled`. The archive is
135.6 MB. ffmpeg was compiled at
`9db86ce5b5b454dfc96c435f9f0723012980c37f`. On this Mac, a bundle built
against the archive played `ci/codec-smoke.html` with hardware decoding
off: `"codec smoke: PASS frames=20 audio=8172"`.

**The stock binary.** On 2026-12-27, a bundle built against the stock CEF
binary on this Mac (Apple silicon), whose framework is the stock one (UUID
4C4C4467, not the 4C4C44F5 of the custom build in `cef-156-codecs`), played
the same page and printed
`"codec smoke: FAIL the clip did not load or decode (media error 4)"`.

**What the loop fixed**, a sentence each:

- depot_tools: the runner's own checkout is used and added to `PATH`
  before automate-git, which otherwise stops at its update.
- A macOS job that GitHub cannot give a runner is cancelled after 15
  minutes in the queue ("The job was not acquired by Runner of type
  hosted even after multiple attempts"). In a run of three targets this
  killed a chain that cannot be started again until the whole run ends,
  so a run can now be of one target (`only`), and a resume takes a list
  of runs.
- Chromium's `run_bindgen.py` refuses to run with `TARGET` in the
  environment, which the stage workflow sets; `build.py` takes it out
  of every command's environment (seen on Windows at step 415).
- CEF's translator wraps comments with Python's `textwrap`, and Python
  3.9 breaks one over-long word in three `include/capi/` headers where
  Python 3.10 and later break at its hyphen. The stock macOS archives
  have the 3.9 wrapping, so on macOS the headers are generated with
  Apple's `/usr/bin/python3` (3.9.6); the stock Windows archive has the
  newer wrapping.
- `include/cef_api_versions.h` carries two "last updated" dates, stamped
  with the day of the first configure. The `headers` step copies the
  stock header's dates into `cef_api_untracked.json` before the build,
  so the header is the stock one byte for byte and `verify` excepts
  nothing.
- These differences were found only at `verify`, a day in. The `headers`
  step now compares the generated headers with the stock archive before
  the build (688 of 689 the same; the one warned file,
  `include/base/internal/cef_net_error_list.h`, is replaced by
  `distrib`), and `verify` prints the difference of each file it fails.

### `windows-x64`

**The runner.** `windows-2025` (image `windows-2025-vs2026`, version
20261213.340.1), Visual Studio 2026 Enterprise (`C:\Program Files\Microsoft
Visual Studio\18\Enterprise`, `GYP_MSVS_VERSION` 2026), Python 3.12.10,
and the Windows SDK 10.0.28000.0, which `build.py` installs because
Chromium names it and the image does not have it. `C:` had 28 GB free
before the cleanup and 56 GB after it; the tree is on `D:`, 116 GB free of
150 at the start and 111 GB at the end of stage 1's build.

**The stages.** 59,608 ninja steps with `-j 4`, in run 51820056229, whose
first stage restored the tree an earlier run (51778815188) had saved.

| Stage | Started | Steps done | Tree saved |
| --- | --- | --- | --- |
| 1 | 25 Dec 17:13 | to step 26,325 of 59,608 | 11.2 GB, 11 parts |
| 2 | 25 Dec 22:40 | 12,141 of the 33,284 left | 11.5 GB, 11 parts |
| 3 | 26 Dec 04:08 | the last 21,144, then `distrib` and `verify`, done 08:45 | none: done |

So a chain with no failure is three stages, about 15.5 hours. The early
check in `headers` printed `PASS the files before the build: compared 691,
same 690, warned 1, skipped 9`, and the untracked API versions took the
stock header's date, November 18, 2026.

**The result.** `verify` printed `PASS …windows64_minimal.tar.bz2: the
stock name, 704 files as the stock distribution has them, both decoders
compiled`. The archive is 176.0 MB, ffmpeg at the same revision as the
other two. The stable run 52085364669 played `ci/codec-smoke.html` against
it, on Mesa's software OpenGL (the runner has no graphics card), and printed
`"codec smoke: PASS frames=20 audio=8172"`.

### `macos-x64`

**The runner.** The same `macos-26` Apple silicon runner as `macos-arm64`
(image version 20261215.0569.1, Xcode 26.6): Intel is cross-built. Free
disk was 96 GiB before the cleanup, 183 GiB after it, and 105 GiB at the
end of stage 1.

**The stages.** 95,295 ninja steps with `-j 3`: a cross build compiles
some targets for the runner as well (`clang_arm64`,
`clang_arm64_v8_x64`), so it is 1.6 times the arm64 build.

| Run and stage | Started | Steps done | Tree saved |
| --- | --- | --- | --- |
| 51823186270, 1 | 25 Dec 17:39 | 44,501 of 95,295 | 11.8 GB, 12 parts |
| 51823186270, 2 | | none: no runner was given | none |
| 51862148395, 1 | 25 Dec 23:10 | 15,928 of the 50,793 left | 12.3 GB, 12 parts |
| 51862148395, 2 | 26 Dec 04:25 | 20,641 of 34,865 | 12.8 GB, 13 parts |
| 51862148395, 3 | 26 Dec 09:41 | 13,948 of 14,224 | 13.2 GB, 13 parts |
| 51862148395, 4 | 26 Dec 15:00 | the last 276, `distrib`, `verify`, done 15:43 | none: done |

So a chain with no failure is five stages, about 22 hours. Stage 3 spent
its last 35 minutes in the framework's link and did not finish it; stage 4
linked it again in about 21 minutes. A stage that ends inside
the link loses that link, which the budget does not foresee. The early
check printed `PASS the files before the build: compared 689, same 688,
warned 1, skipped 9`, with the stock date November 17, 2026.

**The result.** `verify` printed `PASS …macosx64_minimal.tar.bz2: the
stock name, 702 files as the stock distribution has them, both decoders
compiled`. The archive is 142.3 MB. The stable run 52085364669 played
`ci/codec-smoke.html` against it and printed
`"codec smoke: PASS frames=20 audio=8172"`.

### Publishing

The release `cef-156.0.31-r1` was published on 26 December 2026 by run
51990611458 on `main`, which built nothing: it was started with
`resume_run_id=51823183520,51820056229,51862148395`: the `macos-arm64`
run that passed `verify` (51823183520, the one that restored stage 4's
tree, above), and 51820056229 and 51862148395 above. Each chain's
first stage carried that run's archive over. A run with no inputs after
it stopped at the gate (run 52007291083): "the release cef-156.0.31-r1
already holds all three archives: nothing to do (force builds it
again)".

What publishing fixed, a sentence each:

- `ffmpeg-revision-windows-x64.txt` ended its line with CR LF, and
  `release-notes.sh` refused the revision as "not a commit id".
  `build.py` now writes the file as bytes, and the script reads CR LF and
  a file with no final newline as one revision. The file in
  `cef-156.0.31-r1` is the carried-over one and still ends CR LF;
  `release-notes.sh` reads it.
- A stage that only carries an archive over still runs on its target's
  runner, so a macOS carry-over can be dropped for want of a runner as a
  build stage can: `macos-x64-1` was, in attempts 1 to 4 of run
  51990611458, and the fourth `gh run rerun <run id> --failed` got it a
  runner (attempt 5).
- A push to `main` that changes `ci/cef/pin.toml`, even only a comment in
  it, starts a full build; the one that push started was cancelled by
  hand before the publishing run.
