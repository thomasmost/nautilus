#!/usr/bin/env python3
"""The memory and idle-CPU measurement of the real browser (macOS).

    export CEF_PATH=~/.local/share/cef-156
    cargo xtask bundle-mac --features test-hooks
    ci/memory/run.sh [live] [released] [minimised] [sleep]

Serves ci/memory/pages over http://127.0.0.1, launches the bundle on a
scratch --data-dir with TABS tabs (the last one shown), and prints each
process kind's footprint (macOS's `footprint`, never RSS) once the pages
have loaded and again after the hidden tabs have been hidden for a while,
then the browser process's CPU time over an idle minute, then the repaint
tally of that minute: the frames the browser drew while idle and the causes
osmena's log names for them (`osmena_shell::repaint`, debug, on stderr).
After the second reading it also notes (no check) the frames the engine let
go of and the textures the window let go of, from the run log and stderr.

With `released`, the launch's test hook switches the window through its
eight tabs once (`next@15,...,next@29`), the first footprint is read right
after and the second 35 s or more after the cycle's last switch. The run log
must hold every switch, and by the second reading its sums must be exactly
seven frames and seven textures (the tabs hidden by the cycle, not the one
on show). Release lines after that reading are printed as notes, not
counted.

With `minimised`, the launch first makes the same cycle, then minimises its
window through a test fault (`minimise@35,restore@129`). The idle minute
(IDLE_FROM to IDLE_FROM + IDLE, 64 to 124 s) starts after the last release's
scheduled time and its slack (64 s), and ends before the restore, so it is
inside the minimised stretch and clear of the releases. The checks read the
browser's CPU time over that minute and then judge the run log. By the end of
the stretch its sums must still be seven and seven. The checks judge the
minimise's own pair (`minimised_pair`): the first covered line whose uptime lies
in the minimised stretch, and the first uncovered line after it. The window said
it was covered inside that stretch, said it was uncovered at or after the
restore, drew no frame while covered, and drew again (a tally line after the
uncover). A covered and uncovered pair before the minimise, such as a start-up
cover, is printed as a note and is not judged.

With `sleep`, the launch sets the test hook's tab-sleep time
(OSMENA_TEST_TAB_SLEEP_SECS, SLEEP_SECS) and opens the tabs of SLEEP_TABS:
plain pages, a page playing a quiet tone, one playing it muted, one with a
tone loaded and never played, a form with a field changed, the same form
untouched, a focused field that keeps its default in step with its text (as
React does), a changed field in an open shadow root, a focused empty field,
five pages whose only signal is a `beforeunload` handler that objects (a
listener on the window, the window's property, the body's attribute, the
property of a same-origin frame's window, and a listener in such a frame),
one whose handlers do not object, a PDF, and the tab on show. The run log
must say, for each page, that it was put to sleep or that it stays awake for
its reason: SLEEPERS asleep, AWAKE awake for their reasons, GAPS (none now)
asleep and named as known gaps, the tab on show never named, and no page left
unanswered. The renderer processes must fall by one per tab put to sleep,
the sleepers and the gaps (a same-origin frame shares its tab's process). The
whole browser's footprint at both readings is printed, and the renderers'
fall, which is what the sleeps explain. The page script is checked where it
runs, in these pages, and what the pages logged about themselves is printed.

Exit status: 0 the run was made and judged good, 1 a check failed, 2 the
run could not be made (a bad mode, no bundle, an exception, or an
interrupt with Ctrl-C). When a mode ends by an exception or by Ctrl-C,
every launch the run made is killed, with what it left, before its
scratch directory is removed, and the status is 2. A SystemExit is not
caught: it keeps the status it was given, after the same cleanup. A run
ended by another signal (SIGTERM, SIGHUP, SIGKILL) cleans nothing up:
its scratch directory stays, and its browser ends by its own
`--exit-after` at the latest, sooner if the signal reached it too (it is
in the run's process group). Never judge it through a pipe.
`--self-test` runs the parsing and the page choice with no launch and no
bundle.
"""

import http.server
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import traceback

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BUNDLE = os.path.join(ROOT, "target", "release", "Nautilus.app")
APP = os.path.join(BUNDLE, "Contents", "MacOS", "Nautilus")
PAGES = os.path.join(ROOT, "ci", "memory", "pages")
OUT = os.path.join(ROOT, "ci", "memory", "out")
HOOK_MARKER = b"TEST HOOK"

TABS = 8          # live tabs; the last is the one shown
SETTLE = 15       # seconds for the pages to load before the first reading
HIDDEN_FOR = 40   # seconds after SETTLE before the second reading
IDLE = 60         # seconds of idle over which CPU time is read
ALLOW = 120       # seconds a launch may outlive its --exit-after
MINIMISE_AT = 35  # minimised mode: seconds after start the window is minimised (after the cycle)
CYCLE_STEP = 2      # released and minimised modes: seconds each tab is shown in the cycle
CYCLE_LAST = SETTLE + (TABS - 1) * CYCLE_STEP  # the cycle's last next-tab switch: 29 s
# The engine's FRAME_RELEASE_AFTER (delegate.rs): a hidden view's frame goes
# after this long.
RELEASE_WAIT = 30
# Seconds for the sweep and the beat after that wait, and a margin.
RELEASE_SLACK = 5
# minimised: the idle minute starts after the last release's scheduled time with
# its slack (64 s), and the window is restored after it, with the same slack
# (129 s).
IDLE_FROM = CYCLE_LAST + RELEASE_WAIT + RELEASE_SLACK
RESTORE_AT = IDLE_FROM + IDLE + RELEASE_SLACK
RELEASED_FIRST = CYCLE_LAST + 1       # released: the first reading, right after the cycle
RELEASED_SECOND = CYCLE_LAST + RELEASE_WAIT + 6  # released: the second, after the last release
RELEASE_EXPECTED = TABS - 1           # released: the tabs hidden by the cycle (the one on show is not)

# sleep: the test hook's tab-sleep time (OSMENA_TEST_TAB_SLEEP_SECS), the time a
# background tab waits.
SLEEP_SECS = 20
# The engine's bound on a page's answer (sleep.rs's SLEEP_WAIT, read from its
# source by --self-test).
SLEEP_WAIT = 2
# Seconds after the sleepers' answers are due, before the second reading.
SLEEP_SETTLE = 15
# The tabs the sleep mode opens, in strip order; the last is the tab on show.
# document.pdf is answered by the server (PDF above); the others are pages in
# ci/memory/pages.
SLEEP_TABS = ["plain-1.html", "plain-2.html", "plain-3.html", "audio.html", "muted.html",
              "paused.html", "edited.html", "untouched.html", "react.html", "shadow.html",
              "focused-empty.html", "unload-listener.html", "unload-property.html",
              "unload-attribute.html", "unload-frame.html", "unload-frame-property.html",
              "unload-quiet.html", "document.pdf", "shown.html"]
SHOWN = "shown.html"
# The frames a tab of the sleep mode holds, each a page of ci/memory/pages
# that its parent names in an <iframe src> of the same origin, so it is in its
# tab's renderer process and ends with it: a tab put to sleep ends one
# renderer, frames or none (`renderers_fell_by`).
FRAMES = {"unload-frame.html": ["unload-frame-child.html"],
          "unload-frame-property.html": ["unload-frame-property-child.html"]}
# The tabs that must fall asleep: the plain pages, the muted and the unplayed
# sound, the untouched form, the focused field that holds nothing, and the
# page whose `beforeunload` handlers do not object when asked.
SLEEPERS = ["plain-1.html", "plain-2.html", "plain-3.html", "muted.html", "paused.html",
            "untouched.html", "focused-empty.html", "unload-quiet.html"]
# The tabs that must stay awake, each with the reason core's SleepRefusal gives
# for it. A page that objects to the `beforeunload` the page script dispatches
# has an edit, so the pages whose handler objects give the edits' reason: a
# listener on the top window, the window's property, the body's attribute,
# and a listener and a property of a same-origin frame's window.
AWAKE = {
    "audio.html": "it is playing sound",
    "edited.html": "a form on it has unsaved edits",
    "react.html": "a form on it has unsaved edits",
    "shadow.html": "a form on it has unsaved edits",
    "unload-listener.html": "a form on it has unsaved edits",
    "unload-property.html": "a form on it has unsaved edits",
    "unload-attribute.html": "a form on it has unsaved edits",
    "unload-frame.html": "a form on it has unsaved edits",
    "unload-frame-property.html": "a form on it has unsaved edits",
    "document.pdf": "it shows a document, not a web page",
}
# The known gaps: tabs that ought to stay awake and are put to sleep, each
# with what the page script misses, judged as asleep so that the run says so
# in every report and fails the day the gap is closed (then the tab moves to
# AWAKE, and the documents change). None now: a listener in a same-origin
# frame was one until 2026-12-08, when the page script began to ask each
# window with a `beforeunload` of its own making, not to look for handlers.
GAPS = {}
# The pages whose only signal is a `beforeunload` handler, in strip order;
# QUIET_UNLOAD are those whose handlers do not object, which must sleep.
UNLOAD = ["unload-listener.html", "unload-property.html", "unload-attribute.html",
          "unload-frame.html", "unload-frame-property.html", "unload-quiet.html"]
QUIET_UNLOAD = ["unload-quiet.html"]

MODES = ["live", "released", "minimised", "sleep"]

failures = 0
LAUNCHES = []  # every Launch this run made, so an ending run can kill them


def check(name, ok, detail=""):
    global failures
    if not ok:
        failures += 1
    print(("PASS " if ok else "FAIL ") + name + (": " + detail if detail else ""), flush=True)
    return ok


# --- the pure parts (covered by --self-test) -------------------------------

FOOTPRINT_LINE = re.compile(r"\[(\d+)\].*Footprint:\s+([\d.]+)\s*(B|KB|MB|GB)\b")
UNITS = {"B": 1, "KB": 1 << 10, "MB": 1 << 20, "GB": 1 << 30}
# A real header line, from `/usr/bin/footprint $$` on the Mac (macOS 15.5).
SAMPLE_FOOTPRINT = "zsh [62270]: 64-bit    Footprint: 1936 KB (16384 bytes per page)\n"


def parse_footprints(text):
    """{pid: bytes} from the header lines of `footprint <pid>...`."""
    found = {}
    for line in text.splitlines():
        m = FOOTPRINT_LINE.search(line)
        if m:
            found[int(m.group(1))] = int(float(m.group(2)) * UNITS[m.group(3)])
    return found


def kind_of(command):
    """A process's kind from its command line; None for one not counted."""
    if "--diagnostics-watcher" in command:
        return None
    m = re.search(r"--type=([a-z-]+)", command)
    if not m:
        return "browser"
    kind = m.group(1)
    if kind == "gpu-process":
        return "gpu"
    if kind == "renderer":
        return "extension" if "--extension-process" in command else "renderer"
    return kind


def parse_cpu_time(text):
    """Seconds from ps's `time` column: [[dd-]hh:]mm:ss.ss."""
    text = text.strip()
    days = 0
    if "-" in text:
        d, text = text.split("-", 1)
        days = int(d)
    parts = [float(p) for p in text.split(":")]
    seconds = 0.0
    for part in parts:
        seconds = seconds * 60 + part
    return days * 86400 + seconds


def by_kind(processes, footprints):
    """{kind: (count, bytes)} over the processes that have a footprint."""
    totals = {}
    for pid, command in processes:
        kind = kind_of(command)
        if kind is None or pid not in footprints:
            continue
        count, size = totals.get(kind, (0, 0))
        totals[kind] = (count + 1, size + footprints[pid])
    return totals


def mb(size):
    return "%.1f MB" % (size / (1 << 20))


def page_for(path, pages):
    """The file to serve for a request path: the file its last component
    names, when that is a regular file directly inside `pages`; else
    page.html. The query and the fragment are dropped first; nothing is
    unquoted, so an encoded name is just a name that is not there."""
    name = path.split("?", 1)[0].split("#", 1)[0].rsplit("/", 1)[-1]
    fallback = os.path.join(pages, "page.html")
    if name in ("", ".", ".."):
        return fallback
    real_pages = os.path.realpath(pages)
    candidate = os.path.join(pages, name)
    if os.path.isfile(candidate) and os.path.realpath(candidate) == os.path.join(real_pages, name):
        return candidate
    return fallback


TALLY_LINE = re.compile(r"window \d+: (\d+) frames? since the last beat: (.*)$")
# A part of a tally line starts with a count: "N for <cause>", "N with no cause
# named", or "and N more". Splitting only before such a start lets a cause
# hold ", " (osmena writes the causes joined by ", " and does not escape them).
TALLY_PART_START = r"(?=\d+ for |\d+ with no cause named$|and \d+ more$)"
TALLY_FOR = re.compile(r"^(\d+) for (.+)$")
TALLY_UNNAMED = re.compile(r"^\d+ with no cause named$")
TALLY_MORE = re.compile(r"^and \d+ more$")


def tally_lines(text):
    """The repaint tally lines of a log's text, as they are."""
    return [line for line in text.splitlines() if TALLY_LINE.search(line)]


# A run log's file name: run-<stamp>-<pid>.log, and -2, -3 ... for its later
# parts (osmena's `run_log_name` and `Part` in osmena-shell's run_log.rs).
RUN_LOG_NAME = re.compile(r"^run-\d+-\d+-(\d+)(?:-(\d+))?\.log$")


def run_log_parts(names, pid):
    """The file names among `names` that are the run log of the browser
    with `pid`, in order: its first part, then -2, -3 and so on."""
    parts = []
    for name in names:
        m = RUN_LOG_NAME.match(name)
        if m and int(m.group(1)) == pid:
            parts.append((int(m.group(2) or 1), name))
    return [name for _, name in sorted(parts)]


def plural(count):
    """The ending that goes after a noun for `count` of it: "" for one."""
    return "" if count == 1 else "s"


def tally_of(lines):
    """(beats, frames, {cause: count}) over the repaint tally lines of
    `lines`. A beat is one tally line, and its frames are its leading count.
    A cause is named by what follows "N for " (so it may hold " for ");
    a line's "N with no cause named" counts under "(no cause named)"; its
    "and N more" names causes the line did not write, so it counts nothing.
    Each count is how many of the beat's frames the cause asked for: a frame
    asked for by two causes counts once under each, so the counts can add to
    more than the frames."""
    beats = frames = 0
    causes = {}
    for line in lines:
        m = TALLY_LINE.search(line)
        if not m:
            continue
        beats += 1
        frames += int(m.group(1))
        for part in re.split(r", " + TALLY_PART_START, m.group(2)):
            if TALLY_MORE.match(part):
                continue
            if TALLY_UNNAMED.match(part):
                name = "(no cause named)"
                count = int(part.split(" ", 1)[0])
            else:
                f = TALLY_FOR.match(part)
                name, count = (f.group(2), int(f.group(1))) if f else ("(unparsed) " + part, 1)
            causes[name] = causes.get(name, 0) + count
    return beats, frames, causes


# The frame release's two debug lines: the engine's count of the hidden views' frames it let
# go in a sweep (nautilus_engine::popup_pause; logged only when the count is not 0), and the
# window's count of the textures it let go, not drawn lately (osmena_shell::window; logged
# only when some were let go). Each line's count is the number after the colon.
FRAMES_RELEASED = re.compile(r"hidden views' frames released: (\d+)\b")
TEXTURES_LET_GO = re.compile(r"textures let go, not drawn lately: (\d+)\b")


def release_of(text, pattern):
    """(total, lines) for a log's text: the sum of the counts that `pattern` (one of the two
    above) reads off each line holding it, and those lines as they are, in order."""
    lines = [line for line in text.splitlines() if pattern.search(line)]
    total = sum(int(pattern.search(line).group(1)) for line in lines)
    return total, lines


def released_by(text, pattern, until_ms=None):
    """The sum of the counts `pattern` reads off the lines of `text`, as release_of sums them,
    but only the lines whose uptime is at most until_ms when a bound is given (a line without an
    uptime is then left out). With no bound, every line counts."""
    total = 0
    for line in text.splitlines():
        m = pattern.search(line)
        if not m:
            continue
        at = uptime_of(line)
        if until_ms is not None and (at is None or at > until_ms):
            continue
        total += int(m.group(1))
    return total


def late_release_lines(text, pattern, until_ms):
    """The lines of `text` that hold `pattern` and that `released_by` does not
    count at until_ms: a line without an uptime, or one after the bound."""
    return [line for line in text.splitlines()
            if pattern.search(line) and (uptime_of(line) is None or uptime_of(line) > until_ms)]


# The release cycle: next-tab switches the test hook makes in the first window (osmena's
# `TEST HOOK: switching the first window to its next tab`, a warning, so the run log has it).
SWITCH_LINE = "TEST HOOK: switching the first window to its next tab"


def cycle_fault(start, count, step):
    """The OSMENA_TEST_FAULT entries of a cycle of `count` next-tab switches, the first at `start`
    seconds and each later one `step` seconds after the one before."""
    return ",".join("next@%d" % (start + i * step) for i in range(count))


def switch_lines(text):
    """The lines of a log's text that record a next-tab switch, as they are."""
    return [line for line in text.splitlines() if SWITCH_LINE in line]


# The engine's line for a window whose views keep their pixels on the GPU
# (engine.rs, `open_host`; macOS): the shell then has no texture per tab, so
# it lets none go, and the engine's release is the only one.
ON_GPU_MARK = "a window's views keep their pixels on the GPU"


def release_problems(frames, textures, switches, switches_expected, hidden, on_gpu=False):
    """What is wrong with a release run's counts, as sentences; [] when nothing
    is. Every switch must be logged, and the frames and the textures let go must
    each be exactly one per hidden tab (a tab shown by the cycle keeps its frame
    and texture, so the count is not the total). With `on_gpu` (the log has
    ON_GPU_MARK) the window keeps no texture, and must let none go.

    The check is exact on purpose, so a working release can fail it in two ways:
    a tab whose first paint lands after its 2 s on show may have no frame when
    it is hidden, so the count can be 6; and a paint that arrives after a
    release refills the frame, which the next sweep releases again, so the count
    can be 8. Either one fails the check; a looser bound would hide them, so
    none is used."""
    problems = []
    if switches != switches_expected:
        problems.append("next-tab switches logged: %d, expected %d" % (switches, switches_expected))
    if frames != hidden:
        problems.append("frames let go: %d, hidden tabs: %d" % (frames, hidden))
    if on_gpu:
        if textures != 0:
            problems.append("textures let go: %d, by a window that keeps none" % textures)
    elif textures != hidden:
        problems.append("textures let go: %d, hidden tabs: %d" % (textures, hidden))
    return problems


# The journal lines osmena writes when a window is covered or minimised, and
# when it can be seen again (`BrowserWindow::turn_visibility`).
COVERED_MARK = "covered: drawing stopped"
UNCOVERED_MARK = "uncovered: drawing again"


UPTIME = re.compile(r"^(\d{7}) ")


def uptime_of(line):
    """The recorder's uptime in milliseconds that a run-log line starts with
    (osmena's `Recorder::uptime`, seven digits); None for a line without one."""
    m = UPTIME.match(line)
    return int(m.group(1)) if m else None


def minimised_pair(text, from_ms, to_ms):
    """The covered and uncovered pair of the minimise, from a run log's text.
    The chosen cover is the first line holding COVERED_MARK whose uptime is at
    least from_ms and less than to_ms; the uncover is the first line holding
    UNCOVERED_MARK after it. Lines without an uptime are ignored: none is the
    cover, and none is listed as earlier. Returns a dict:
      cover_line, uncover_line: the two lines, or None when there is no cover
        in the bounds, or no uncover after it (then the stretch is open);
      between, after: the text between the two lines and the text after the
        uncover (each one line per line, ending in a newline), or None when
        there is no uncover;
      earlier: the covered and uncovered lines before the chosen cover, in
        order, for a note; [] when there is no cover.
    The lines of the tally are counted in them by the caller."""
    lines = text.splitlines()
    cover = None
    for i, line in enumerate(lines):
        at = uptime_of(line)
        if COVERED_MARK in line and at is not None and from_ms <= at < to_ms:
            cover = i
            break
    if cover is None:
        return {"cover_line": None, "uncover_line": None, "between": None, "after": None, "earlier": []}
    earlier = [line for line in lines[:cover]
               if uptime_of(line) is not None and (COVERED_MARK in line or UNCOVERED_MARK in line)]
    uncover = next((j for j in range(cover + 1, len(lines)) if UNCOVERED_MARK in lines[j]), None)
    if uncover is None:
        return {"cover_line": lines[cover], "uncover_line": None, "between": None, "after": None,
                "earlier": earlier}
    return {
        "cover_line": lines[cover],
        "uncover_line": lines[uncover],
        "between": "".join(line + "\n" for line in lines[cover + 1:uncover]),
        "after": "".join(line + "\n" for line in lines[uncover + 1:]),
        "earlier": earlier,
    }


def woke_after_restore(uncover_line, to_ms):
    """True when the uncover line's uptime is at least to_ms (the restore): the window
    was seen again only once it was restored. A line without an uptime is not judged
    woken, so False."""
    at = uptime_of(uncover_line)
    return at is not None and at >= to_ms


# The sleep mode's judgement. osmena's shell writes one sentence per engine
# answer about a tab's sleep (`sleep_line`, osmena-shell's app.rs): "tab N
# (<address>) was put to sleep", or "tab N (<address>) stays awake: <reason>",
# where the reason is core's SleepRefusal::reason. The address is page_address:
# no query, no fragment, so it ends in "<file name>)".
ASLEEP_SENTENCE = "was put to sleep"
AWAKE_SENTENCE = "stays awake: "
NO_ANSWER = "stays awake: the page did not answer"
HOOK_SLEEP = "TEST HOOK: tabs sleep after"


def answers_about(text, name):
    """The lines of a run log's text that give the sleep answer about the page
    file `name`."""
    return [line for line in text.splitlines()
            if "/%s)" % name in line and (ASLEEP_SENTENCE in line or AWAKE_SENTENCE in line)]


def sleep_verdicts(text, hooked, asleep, awake, shown, gaps=None):
    """The sleep checks, judged on a run log's text: a list of (name, ok,
    detail). `hooked`: the test hook's line was printed. `asleep`: file names
    that must each be put to sleep (one such line, and no line that keeps them
    awake). `awake`: {file name: reason} that must each stay awake for that
    reason, and never be put to sleep. `shown`: the tab on show, which no line
    may name. `gaps`: {file name: what is missed}, known gaps, judged as
    `asleep` is under a name that says so. And no page may have failed to
    answer."""
    verdicts = [("sleep: the test hook was announced", hooked, "")]

    def put_to_sleep(name):
        lines = answers_about(text, name)
        ok = any(ASLEEP_SENTENCE in line for line in lines) and not any(
            AWAKE_SENTENCE in line for line in lines)
        return ok, "; ".join(lines) or "no line"

    for name in asleep:
        ok, detail = put_to_sleep(name)
        verdicts.append(("sleep: %s was put to sleep" % name, ok, detail))
    for name, missed in (gaps or {}).items():
        ok, detail = put_to_sleep(name)
        verdicts.append(("sleep: %s was put to sleep, a known gap (%s)" % (name, missed), ok,
                         detail))
    for name, why in awake.items():
        lines = answers_about(text, name)
        said = any("/%s) %s%s" % (name, AWAKE_SENTENCE, why) in line for line in lines)
        verdicts.append(("sleep: %s stays awake (%s)" % (name, why), said,
                         "; ".join(lines) or "no line"))
        slept = any(ASLEEP_SENTENCE in line for line in lines)
        verdicts.append(("sleep: %s was not put to sleep" % name, not slept,
                         "; ".join(lines) or "no line"))
    named = [line for line in text.splitlines() if "/%s)" % shown in line]
    verdicts.append(("sleep: the tab on show was never asked about", not named,
                     "; ".join(named)))
    stuck = [line for line in text.splitlines() if NO_ANSWER in line]
    verdicts.append(("sleep: no page failed to answer", not stuck, "; ".join(stuck)))
    return verdicts


def renderers_fell_by(first, after, sleepers):
    """(ok, detail): the renderer processes of the reading `after` are exactly
    `sleepers` fewer than those of the reading `first` (each {kind: (count,
    bytes)}, as `reading` returns): a sleeping tab's renderer has ended, and
    no other came or went. `sleepers` counts every tab put to sleep, the
    known gaps too. One per tab because a same-origin frame is in its tab's
    process (FRAMES); a tab with a cross-origin frame would end two."""
    before = first.get("renderer", (0, 0))[0]
    now = after.get("renderer", (0, 0))[0]
    return before - now == sleepers, "%d -> %d renderer processes, %d sleepers" % (
        before, now, sleepers)


def change(before, after):
    """A footprint's change between two readings, in words."""
    if after <= before:
        return "a fall of " + mb(before - after)
    return "a rise of " + mb(after - before)


def sleep_footprint_lines(first, after, at_first, at_after, sleepers):
    """The sleep mode's printed measurement, from two readings ({kind: (count,
    bytes)}) taken `at_first` and `at_after` seconds after the start. The
    whole browser is every process counted, so its change holds the GPU
    process's settling too; the renderers' change is what the sleeps explain,
    and the figure per tab is theirs divided by the sleepers."""
    whole = [sum(size for _, size in reading.values()) for reading in (first, after)]
    lines = ["-- the whole browser's footprint: %s at %d s, %s at %d s, %s" % (
        mb(whole[0]), at_first, mb(whole[1]), at_after, change(whole[0], whole[1]))]
    for kind in sorted(set(first) | set(after)):
        (n0, s0), (n1, s1) = first.get(kind, (0, 0)), after.get(kind, (0, 0))
        lines.append("   %-10s %s -> %s, %d -> %d process%s" % (
            kind, mb(s0), mb(s1), n0, n1, "" if n1 == 1 else "es"))
    (n0, s0), (n1, s1) = first.get("renderer", (0, 0)), after.get("renderer", (0, 0))
    lines.append("-- what the sleeps explain, the renderers: %d -> %d processes for %d "
                 "sleeping tabs, %s; that fall / %d sleepers: %s a tab" % (
                     n0, n1, sleepers, change(s0, s1), sleepers, mb((s0 - s1) / sleepers)))
    return lines


# What a page of the sleep mode says about itself on the console (stderr, under
# web_page_text): a note, never judged.
PAGE_NOTE = "memory run page: "


def page_notes(text):
    """The text of each line of the browser's stderr in which a page of the
    sleep mode said what it is, from PAGE_NOTE on."""
    return [line[line.index(PAGE_NOTE):] for line in text.splitlines() if PAGE_NOTE in line]


def self_test():
    assert parse_footprints(SAMPLE_FOOTPRINT) == {62270: 1936 << 10}, parse_footprints(SAMPLE_FOOTPRINT)
    assert parse_footprints("x [7]: 64-bit  Footprint: 1.5 GB (16384 bytes per page)") == {7: int(1.5 * (1 << 30))}
    assert parse_footprints("no such line") == {}
    assert kind_of("/A/Nautilus --data-dir /tmp/x") == "browser"
    assert kind_of("/A/Nautilus --diagnostics-watcher /tmp/run.log") is None
    assert kind_of("/A/Helper --type=gpu-process --user-data-dir=/tmp/x") == "gpu"
    assert kind_of("/A/Helper --type=renderer --user-data-dir=/tmp/x") == "renderer"
    assert kind_of("/A/Helper --type=renderer --extension-process") == "extension"
    assert kind_of("/A/Helper --type=utility --utility-sub-type=network") == "utility"
    assert parse_cpu_time("0:01.50") == 1.5
    assert parse_cpu_time("1:02:03.00") == 3723.0
    assert parse_cpu_time("2-00:00:01.00") == 2 * 86400 + 1
    procs = [(1, "/A/Nautilus"), (2, "/A/H --type=renderer"), (3, "/A/H --type=renderer"), (4, "/A/N --diagnostics-watcher")]
    assert by_kind(procs, {1: 10, 2: 5, 3: 7, 4: 99}) == {"browser": (1, 10), "renderer": (2, 12)}
    check_pages_on_disk()
    real_pages = os.path.realpath(PAGES)
    fallback = os.path.join(PAGES, "page.html")
    assert page_for("/page.html", PAGES) == os.path.join(PAGES, "page.html")
    assert page_for("/page.html?x=1#frag", PAGES) == os.path.join(PAGES, "page.html")
    assert page_for("/plain-3.html", PAGES) == fallback
    assert page_for("/../../page.html", PAGES) == os.path.join(PAGES, "page.html")
    assert page_for("/page.html/..", PAGES) == fallback
    for path in ["/../../etc/passwd", "/..", "/", "/%2e%2e/etc/passwd", "/plain-3.html?q=../x"]:
        served = os.path.realpath(page_for(path, PAGES))
        assert os.path.dirname(served) == real_pages, (path, served)
    # The repaint tally, in the form osmena writes (`RepaintTally::take_line`,
    # `BrowserWindow::beat`) behind the log's prefix, as a debug line of stderr.
    tally = [
        "[2026-12-04T10:00:00Z DEBUG osmena_shell::repaint] window 1: 3 frames since the last beat: 2 for chrome.rs:5353, 1 for FrameReady, 1 with no cause named",
        "DEBUG osmena_shell::repaint window 2: 1 frame since the last beat: 1 for input",
        "[2026-12-04T10:00:01Z INFO  osmena_shell::app] window 3: not a tally line",
        "[2026-12-04T10:00:02Z DEBUG osmena_shell::repaint] window 1: 9 frames since the last beat: 1 for a, 1 for b, 1 for c, 1 for d, 1 for e, 1 for f, and 3 more",
        "[2026-12-04T10:00:03Z DEBUG osmena_shell::repaint] window 1: 2 frames since the last beat: 2 for launch.rs:9 for pending",
        "[2026-12-04T10:00:04Z DEBUG osmena_shell::repaint] window 4: 2 frames since the last beat: 1 for a, b, 1 for c",
    ]
    assert tally_of([]) == (0, 0, {}), tally_of([])
    assert tally_of(tally) == (5, 17, {
        "chrome.rs:5353": 2, "FrameReady": 1, "(no cause named)": 1, "input": 1,
        "a": 1, "b": 1, "c": 2, "d": 1, "e": 1, "f": 1,
        "a, b": 1, "launch.rs:9 for pending": 2,
    }), tally_of(tally)
    assert tally_of(tally[2:3]) == (0, 0, {}), "a line without the tally's form is not counted"
    # A launch's run log is its first part, then -2, -3 ... (osmena's run_log.rs):
    # only the parts of the launch's own pid, in order, whatever else is there.
    assert run_log_parts([
        "run-20261204-101010-4242-2.log", "run-20261204-101010-4242.log",
        "run-20261204-101010-99.log", "x.log", "run-20261204-101010-4242-10.log",
        "run-20261204-101010-4242-9.log", "run-20261204-101010-4242-post-mortem.md",
    ], 4242) == [
        "run-20261204-101010-4242.log", "run-20261204-101010-4242-2.log",
        "run-20261204-101010-4242-9.log", "run-20261204-101010-4242-10.log",
    ], run_log_parts([], 4242)
    assert run_log_parts([], 4242) == []
    assert [plural(n) for n in (0, 1, 2)] == ["s", "", "s"]
    # The frame release's lines (`release_of`): the engine's count of hidden views' frames
    # let go (nautilus_engine::popup_pause, debug, only when it is not 0) and the window's
    # count of textures let go (osmena_shell::window, debug, only when it is not 0), in the
    # stderr form and the run log's form.
    released_text = (
        "[2026-12-04T10:00:20Z DEBUG nautilus_engine::popup_pause] hidden views' frames released: 7\n"
        "0020100 log       DEBUG nautilus_engine::popup_pause hidden views' frames released: 2\n"
        "0020200 log       DEBUG osmena_shell::repaint window 1: 1 frame since the last beat: 1 for a\n"
        "[2026-12-04T10:00:30Z DEBUG osmena_shell::window] window 1: textures let go, not drawn lately: 3\n"
        "0030100 log       DEBUG osmena_shell::window window 2: textures let go, not drawn lately: 1\n"
    )
    assert release_of(released_text, FRAMES_RELEASED) == (9, [
        "[2026-12-04T10:00:20Z DEBUG nautilus_engine::popup_pause] hidden views' frames released: 7",
        "0020100 log       DEBUG nautilus_engine::popup_pause hidden views' frames released: 2",
    ]), release_of(released_text, FRAMES_RELEASED)
    assert release_of(released_text, TEXTURES_LET_GO) == (4, [
        "[2026-12-04T10:00:30Z DEBUG osmena_shell::window] window 1: textures let go, not drawn lately: 3",
        "0030100 log       DEBUG osmena_shell::window window 2: textures let go, not drawn lately: 1",
    ]), release_of(released_text, TEXTURES_LET_GO)
    assert release_of("", FRAMES_RELEASED) == (0, [])
    assert release_of("hidden views' frames released: 12 and more\n", FRAMES_RELEASED)[0] == 12
    assert release_of("hidden views' frames released: x\n", FRAMES_RELEASED) == (0, [])
    # The release cycle's fault (`cycle_fault`): `count` next-tab switches, the first at `start`
    # seconds and then every `step`; and the switches the run log holds (`switch_lines`).
    assert cycle_fault(15, 3, 2) == "next@15,next@17,next@19", cycle_fault(15, 3, 2)
    assert cycle_fault(15, 1, 2) == "next@15" and cycle_fault(15, 0, 2) == ""
    switch = "TEST HOOK: switching the first window to its next tab"
    cycle_log = (
        "0015000 log WARN osmena_shell::app TEST HOOK: inducing NextTab in profile \"memory\"\n"
        "0015000 log WARN osmena_shell::app " + switch + "\n"
        "0017000 log WARN osmena_shell::app TEST HOOK: showing the Diagnostics panel\n"
        "0017000 log WARN osmena_shell::app " + switch + "\n"
    )
    assert len(switch_lines(cycle_log)) == 2 and all(switch in line for line in switch_lines(cycle_log))
    assert switch_lines("") == []
    # The sums by the end of a stretch (`released_by`): every line when no bound is given, else
    # the lines whose uptime is at most the bound; a line without an uptime is left out of a sum
    # that has a bound.
    sums = (
        "0016000 log DEBUG nautilus_engine::popup_pause hidden views' frames released: 2\n"
        "0030000 log DEBUG nautilus_engine::popup_pause hidden views' frames released: 5\n"
        "0031000 log DEBUG osmena_shell::window window 1: textures let go, not drawn lately: 1\n"
        "hidden views' frames released: 9\n"
    )
    assert released_by(sums, FRAMES_RELEASED) == 16
    assert released_by(sums, FRAMES_RELEASED, 29999) == 2
    assert released_by(sums, FRAMES_RELEASED, 30000) == 7, "the bound is included"
    assert released_by(sums, TEXTURES_LET_GO, 30000) == 0 and released_by(sums, TEXTURES_LET_GO) == 1
    # The late lines (`late_release_lines`): the lines holding a pattern that
    # `released_by` does not count at a bound (no uptime, or one after it).
    # Counted and late lines make all of them.
    texture_31000 = ("0031000 log DEBUG osmena_shell::window window 1: "
                     "textures let go, not drawn lately: 1")
    bare_frames = "hidden views' frames released: 9"
    assert late_release_lines(sums, FRAMES_RELEASED, 30000) == [bare_frames]
    assert late_release_lines(sums, TEXTURES_LET_GO, 30000) == [texture_31000]
    assert late_release_lines(sums, FRAMES_RELEASED, 30000) + late_release_lines(
        sums, TEXTURES_LET_GO, 30000) == [bare_frames, texture_31000]
    for pattern in (FRAMES_RELEASED, TEXTURES_LET_GO):
        holding = [line for line in sums.splitlines() if pattern.search(line)]
        late = late_release_lines(sums, pattern, 30000)
        counted = [line for line in holding if line not in late]
        assert sorted(counted + late) == sorted(holding), pattern.pattern
        assert all(uptime_of(line) is not None and uptime_of(line) <= 30000
                   for line in counted), pattern.pattern
    # The judgement of a release run's counts (`release_problems`): each named, none when right.
    assert release_problems(7, 7, 8, 8, 7) == []
    assert release_problems(8, 7, 8, 8, 7) == ["frames let go: 8, hidden tabs: 7"]
    assert release_problems(7, 0, 8, 8, 7, on_gpu=True) == []
    assert release_problems(7, 0, 8, 8, 7) == ["textures let go: 0, hidden tabs: 7"]
    assert release_problems(7, 7, 8, 8, 7, on_gpu=True) == [
        "textures let go: 7, by a window that keeps none"]
    assert release_problems(7, 6, 7, 8, 7) == [
        "next-tab switches logged: 7, expected 8", "textures let go: 6, hidden tabs: 7"]
    # The release wait is the engine's: RELEASE_WAIT must be the seconds of
    # delegate.rs's FRAME_RELEASE_AFTER, read from this repository's source.
    delegate = os.path.join(ROOT, "crates", "nautilus-engine", "src", "delegate.rs")
    try:
        with open(delegate, encoding="utf-8") as source_file:
            engine_source = source_file.read()
    except OSError as err:
        raise AssertionError("cannot read the engine's delegate.rs at %s: %s" % (delegate, err))
    engine_wait = re.search(
        r"FRAME_RELEASE_AFTER\s*:\s*Duration\s*=\s*Duration\s*::\s*from_secs\s*\(\s*(\d+)\s*\)",
        engine_source)
    assert engine_wait is not None, (
        "no FRAME_RELEASE_AFTER = Duration::from_secs(N) in %s" % delegate)
    assert int(engine_wait.group(1)) == RELEASE_WAIT, (
        "RELEASE_WAIT is %d but delegate.rs has %s seconds" % (RELEASE_WAIT, engine_wait.group(1)))
    # The cycle's timing: it ends before the minimise, and the first reading is
    # right after it. The second reading comes at or after the last release's
    # scheduled time (the last switch plus RELEASE_WAIT) plus RELEASE_SLACK, so
    # that release has had its sweep and its beat.
    assert CYCLE_LAST == 29 and RELEASED_FIRST == CYCLE_LAST + 1, (CYCLE_LAST, RELEASED_FIRST)
    assert CYCLE_LAST < MINIMISE_AT, (CYCLE_LAST, MINIMISE_AT)
    assert RELEASED_SECOND >= CYCLE_LAST + RELEASE_WAIT + RELEASE_SLACK, (
        RELEASED_SECOND, CYCLE_LAST, RELEASE_WAIT, RELEASE_SLACK)
    assert RELEASE_EXPECTED == TABS - 1 == 7
    assert cycle_fault(SETTLE, TABS, CYCLE_STEP).count("next@") == TABS
    # The minimise's own pair (`minimised_pair`): the first covered line whose uptime is in
    # [from, to), the first uncovered line after it. Earlier marks are a note, not judged.
    tally_before = "0016000 log DEBUG osmena_shell::repaint window 1: 3 frames since the last beat: 3 for launch.rs:9\n"
    cover_at = "0016194 window:1  covered: drawing stopped\n"
    tally_during = "0030000 log DEBUG osmena_shell::repaint window 1: 1 frame since the last beat: 1 for a\n"
    uncover_at = "0086913 window:1  uncovered: drawing again\n"
    tally_after = "0087000 log DEBUG osmena_shell::repaint window 1: 2 frames since the last beat: 2 for uncovered\n"
    alone = tally_before + cover_at + tally_during + uncover_at + tally_after
    r = minimised_pair(alone, 15000, 85000)
    assert uptime_of(r["cover_line"]) == 16194 and uptime_of(r["uncover_line"]) == 86913, r
    assert tally_lines(r["between"]) == [tally_during.rstrip("\n")], r["between"]
    assert tally_lines(r["after"]) == [tally_after.rstrip("\n")], r["after"]
    assert r["earlier"] == [], r["earlier"]
    # A start-up pair ahead of the minimise's: the minimise's pair is chosen, the start-up pair is
    # earlier, and a tally line between the start-up pair is not counted as drawn while covered.
    startup_cover = "0002000 window:1  covered: drawing stopped\n"
    startup_tally = "0003000 log DEBUG osmena_shell::repaint window 1: 4 frames since the last beat: 4 for startup\n"
    startup_uncover = "0004000 window:1  uncovered: drawing again\n"
    r = minimised_pair(startup_cover + startup_tally + startup_uncover + alone, 15000, 85000)
    assert uptime_of(r["cover_line"]) == 16194 and uptime_of(r["uncover_line"]) == 86913, r
    assert tally_lines(r["between"]) == [tally_during.rstrip("\n")], r["between"]
    assert r["earlier"] == [startup_cover.rstrip("\n"), startup_uncover.rstrip("\n")], r["earlier"]
    # The bounds: from is included, to is not.
    assert uptime_of(minimised_pair("0015000 window:1  covered: drawing stopped\n" + uncover_at, 15000, 85000)["cover_line"]) == 15000
    assert minimised_pair("0085000 window:1  covered: drawing stopped\n" + uncover_at, 15000, 85000)["cover_line"] is None
    # A covered line only before the bounds: none.
    before_only = "0004000 window:1  covered: drawing stopped\n0005000 window:1  uncovered: drawing again\n" + tally_after
    r = minimised_pair(before_only, 15000, 85000)
    assert r["cover_line"] is None and r["uncover_line"] is None and r["between"] is None and r["after"] is None, r
    assert r["earlier"] == [], r["earlier"]
    # A covered line in the bounds with no uncover after: the cover is found, the uncover is not.
    r = minimised_pair(cover_at + tally_during, 15000, 85000)
    assert uptime_of(r["cover_line"]) == 16194 and r["uncover_line"] is None, r
    assert r["between"] is None and r["after"] is None, r
    # Lines without uptimes are ignored: a covered line without one is never the cover, and
    # no line without one is listed as earlier.
    no_uptime = "window:1  covered: drawing stopped\nwindow:1  uncovered: drawing again\n"
    r = minimised_pair(no_uptime + cover_at + uncover_at, 15000, 85000)
    assert uptime_of(r["cover_line"]) == 16194 and r["earlier"] == [], r
    r = minimised_pair("window:1  covered: drawing stopped\n" + tally_during, 15000, 85000)
    assert r["cover_line"] is None, r
    # A run-log line starts with the recorder's uptime in milliseconds, seven digits.
    assert uptime_of("0016194 window:1  covered: drawing stopped") == 16194
    assert uptime_of("0086913 log       DEBUG osmena_shell::repaint window 1") == 86913
    assert uptime_of("no uptime here 0016194") is None
    # The uncover came at or after the restore (`woke_after_restore`): an uncover before the
    # restore is a window waking while minimised; a line without an uptime is not judged woken.
    restore_ms = 85000
    assert woke_after_restore("0086143 window:1  uncovered: drawing again", restore_ms) is True
    assert woke_after_restore("0085000 window:1  uncovered: drawing again", restore_ms) is True
    assert woke_after_restore("0040000 window:1  uncovered: drawing again", restore_ms) is False
    assert woke_after_restore("window:1  uncovered: drawing again", restore_ms) is False
    # The idle minute starts after the last release's scheduled time with its
    # slack: the last tab is hidden at CYCLE_LAST, its frame is scheduled
    # RELEASE_WAIT later, and RELEASE_SLACK covers the sweep and the beat. It
    # starts after the minimise and ends before the restore.
    assert IDLE_FROM == CYCLE_LAST + RELEASE_WAIT + RELEASE_SLACK, (IDLE_FROM, CYCLE_LAST)
    assert IDLE_FROM > CYCLE_LAST + RELEASE_WAIT, (IDLE_FROM, CYCLE_LAST, RELEASE_WAIT)
    assert MINIMISE_AT < IDLE_FROM, (MINIMISE_AT, IDLE_FROM)
    assert IDLE_FROM + IDLE < RESTORE_AT, (IDLE_FROM, IDLE, RESTORE_AT)
    assert RESTORE_AT == IDLE_FROM + IDLE + RELEASE_SLACK, (RESTORE_AT, IDLE_FROM, IDLE)
    sleep_self_test()
    print("self-test passed")
    return 0


def sleep_sample(sentences, extra=""):
    """A run log's text: one line per page in `sentences` ({file name: the
    answer's words}), the way osmena's shell writes them, and `extra` after
    them."""
    return "".join(
        "0021000 log INFO osmena_shell::app tab %d (http://127.0.0.1:9/%s) %s\n" % (number, name, words)
        for number, (name, words) in enumerate(sentences.items(), start=2)) + extra


def good_sleep_sentences():
    """Every sleeper and every known gap asleep, and every awake page awake
    for its reason."""
    sentences = {name: ASLEEP_SENTENCE for name in SLEEPERS + list(GAPS)}
    sentences.update({name: AWAKE_SENTENCE + why for name, why in AWAKE.items()})
    return sentences


def sleep_self_test():
    """The sleep mode's pages, its wait against the engine's, and its judge on
    sample logs."""
    for name in SLEEP_TABS:
        if name != "document.pdf":
            assert os.path.isfile(page_for("/" + name, PAGES)), name
        if name not in ("document.pdf", SHOWN) and not name.startswith("plain-"):
            assert os.path.isfile(os.path.join(PAGES, name)), name
    assert PDF.startswith(b"%PDF-") and PDF.rstrip().endswith(b"%%EOF"), PDF[:20]
    # Every tab is a sleeper, an awake page, a known gap or the tab on show,
    # exactly once, and the tab on show is the last.
    assert set(SLEEPERS) | set(AWAKE) | set(GAPS) | {SHOWN} == set(SLEEP_TABS), SLEEP_TABS
    assert not set(SLEEPERS) & set(AWAKE) and SHOWN not in SLEEPERS and SHOWN not in AWAKE
    assert not set(GAPS) & (set(SLEEPERS) | set(AWAKE) | {SHOWN}), GAPS
    assert len(set(SLEEP_TABS)) == len(SLEEP_TABS) == (
        len(SLEEPERS) + len(AWAKE) + len(GAPS) + 1), SLEEP_TABS
    assert len(set(SLEEPERS)) == len(SLEEPERS) and SLEEP_TABS[-1] == SHOWN, SLEEPERS
    # Each frame is a page on disk that its parent, a tab of the run, names by
    # a relative address (so the same origin, and the same renderer process),
    # and is no tab itself.
    for parent, frames in FRAMES.items():
        assert parent in SLEEP_TABS, parent
        with open(os.path.join(PAGES, parent), encoding="utf-8") as page:
            text = page.read()
        for frame in frames:
            assert frame not in SLEEP_TABS and os.path.isfile(os.path.join(PAGES, frame)), frame
            assert '<iframe src="%s">' % frame in text, (parent, frame)
    # The pages whose only signal is a `beforeunload` handler: each has one,
    # and nothing else that would keep it awake (no field, no media, no focus).
    # A frame's page has it in its frame and none in the top document.
    for name in UNLOAD + [frame for parent in UNLOAD for frame in FRAMES.get(parent, [])]:
        with open(os.path.join(PAGES, name), encoding="utf-8") as page:
            text = page.read()
        code = re.sub(r"<!--.*?-->", "", text, flags=re.S)
        for other in ("<input", "<textarea", "<select", "<audio", "<video", "focus(",
                      "contenteditable"):
            assert other not in code, (name, other)
        handler = re.search(r"addEventListener\('beforeunload'|onbeforeunload\s*=(?!=)", code)
        assert bool(handler) == (name not in FRAMES), name
    # Each page of its own says what it is in its title.
    for name in os.listdir(PAGES):
        if name.endswith(".html"):
            with open(os.path.join(PAGES, name), encoding="utf-8") as page:
                assert "<title>memory run" in page.read(), name
    # The sleep wait is the engine's: SLEEP_WAIT must be the seconds of
    # sleep.rs's SLEEP_WAIT.
    source = os.path.join(ROOT, "crates", "nautilus-engine", "src", "sleep.rs")
    try:
        with open(source, encoding="utf-8") as source_file:
            engine_source = source_file.read()
    except OSError as err:
        raise AssertionError("cannot read the engine's sleep.rs at %s: %s" % (source, err))
    engine_wait = re.search(
        r"SLEEP_WAIT\s*:\s*Duration\s*=\s*Duration\s*::\s*from_secs\s*\(\s*(\d+)\s*\)", engine_source)
    assert engine_wait is not None, "no SLEEP_WAIT = Duration::from_secs(N) in %s" % source
    assert int(engine_wait.group(1)) == SLEEP_WAIT, (
        "SLEEP_WAIT is %d but sleep.rs has %s seconds" % (SLEEP_WAIT, engine_wait.group(1)))
    # The first reading comes before any sleep is due, and the second after the
    # last one is.
    assert SLEEP_SETTLE and SETTLE < SLEEP_SECS, (SETTLE, SLEEP_SECS)

    def sleep_ok(text, hooked=True):
        return {name: ok for name, ok, _ in sleep_verdicts(
            text, hooked, SLEEPERS, AWAKE, SHOWN, GAPS)}

    good = sleep_sample(good_sleep_sentences())
    assert all(sleep_ok(good).values()), sleep_ok(good)
    assert sleep_ok(good, hooked=False)["sleep: the test hook was announced"] is False

    def changed(name=None, words=None, drop=False, extra=""):
        sentences = good_sleep_sentences()
        if drop:
            del sentences[name]
        elif words is not None:
            sentences[name] = words
        return sleep_sample(sentences, extra)

    # Each kind of check fails on its own sample, under its own name.
    failing = {
        "sleep: plain-2.html was put to sleep": changed("plain-2.html", drop=True),
        "sleep: muted.html was put to sleep": changed(
            "muted.html", AWAKE_SENTENCE + "it is playing sound"),
        "sleep: audio.html stays awake (it is playing sound)": changed(
            "audio.html", ASLEEP_SENTENCE),
        "sleep: audio.html was not put to sleep": changed("audio.html", ASLEEP_SENTENCE),
        "sleep: edited.html stays awake (a form on it has unsaved edits)": changed(
            "edited.html", AWAKE_SENTENCE + "it is in the middle of something"),
        "sleep: document.pdf stays awake (it shows a document, not a web page)": changed(
            "document.pdf", AWAKE_SENTENCE + "the page did not answer"),
        "sleep: react.html stays awake (a form on it has unsaved edits)": changed(
            "react.html", ASLEEP_SENTENCE),
        "sleep: shadow.html was not put to sleep": changed("shadow.html", ASLEEP_SENTENCE),
        "sleep: focused-empty.html was put to sleep": changed(
            "focused-empty.html", AWAKE_SENTENCE + "a form on it has unsaved edits"),
        "sleep: untouched.html was put to sleep": changed(
            "untouched.html", AWAKE_SENTENCE + "a form on it has unsaved edits"),
        # A page script blind to `beforeunload`: each such page is put to
        # sleep, and caught under both of its checks; one that did not answer,
        # or has no line, is caught by its reason.
        "sleep: unload-listener.html stays awake (a form on it has unsaved edits)": changed(
            "unload-listener.html", ASLEEP_SENTENCE),
        "sleep: unload-listener.html was not put to sleep": changed(
            "unload-listener.html", ASLEEP_SENTENCE),
        "sleep: unload-property.html was not put to sleep": changed(
            "unload-property.html", ASLEEP_SENTENCE),
        "sleep: unload-attribute.html stays awake (a form on it has unsaved edits)": changed(
            "unload-attribute.html", ASLEEP_SENTENCE),
        "sleep: unload-frame-property.html was not put to sleep": changed(
            "unload-frame-property.html", ASLEEP_SENTENCE),
        "sleep: unload-frame-property.html stays awake (a form on it has unsaved edits)": changed(
            "unload-frame-property.html", AWAKE_SENTENCE + "the page did not answer"),
        "sleep: unload-property.html stays awake (a form on it has unsaved edits)": changed(
            "unload-property.html", drop=True),
        # The frame's listener, once a known gap: put to sleep, it is caught.
        "sleep: unload-frame.html was not put to sleep": changed(
            "unload-frame.html", ASLEEP_SENTENCE),
        # A page script that takes a handler's presence for unsaved work
        # keeps the quiet page awake, and is caught.
        "sleep: unload-quiet.html was put to sleep": changed(
            "unload-quiet.html", AWAKE_SENTENCE + "a form on it has unsaved edits"),
        "sleep: the tab on show was never asked about": changed(
            extra="0021000 log INFO osmena_shell::app tab %d (http://127.0.0.1:9/%s) "
                  "was put to sleep\n" % (len(SLEEP_TABS), SHOWN)),
        "sleep: no page failed to answer": changed(
            "plain-1.html", AWAKE_SENTENCE + "the page did not answer"),
        "sleep: the test hook was announced": good,
    }
    for name, text in failing.items():
        hooked = name != "sleep: the test hook was announced"
        assert sleep_ok(text, hooked=hooked)[name] is False, name
    # A whole log from a page script blind to `beforeunload`: the five awake
    # pages that have only a handler are put to sleep, and exactly their ten
    # checks fail (the quiet page sleeps either way); the renderers then fall
    # by five more than the tabs meant to sleep.
    awake_unload = [name for name in UNLOAD if name in AWAKE]
    assert len(awake_unload) == 5 and set(UNLOAD) - set(awake_unload) == set(QUIET_UNLOAD), UNLOAD
    assert set(QUIET_UNLOAD) <= set(SLEEPERS), QUIET_UNLOAD
    blind_sentences = good_sleep_sentences()
    blind_sentences.update({name: ASLEEP_SENTENCE for name in awake_unload})
    blind = sleep_ok(sleep_sample(blind_sentences))
    expected = {"sleep: %s stays awake (%s)" % (name, AWAKE[name]) for name in awake_unload}
    expected |= {"sleep: %s was not put to sleep" % name for name in awake_unload}
    assert {name for name, ok in blind.items() if not ok} == expected, blind
    # A log with no answer at all: no sleeper is asleep, and no gap.
    silent = sleep_ok("")
    assert not any(silent["sleep: %s was put to sleep" % name] for name in SLEEPERS), silent
    assert not any(ok for name, ok in silent.items() if "a known gap" in name), silent

    # The renderers fall by exactly one per tab put to sleep, the gaps too:
    # one fewer, or one more, fails, and a reading with no renderer counts
    # none.
    sleepers = len(SLEEPERS) + len(GAPS)
    first = {"renderer": (sleepers + 6, 500 << 20), "gpu": (1, 200 << 20)}

    def renderers(count):
        return {"renderer": (count, 270 << 20), "gpu": (1, 140 << 20)}

    assert renderers_fell_by(first, renderers(6), sleepers) == (
        True, "%d -> 6 renderer processes, %d sleepers" % (sleepers + 6, sleepers))
    assert renderers_fell_by(first, renderers(7), sleepers)[0] is False
    assert renderers_fell_by(first, renderers(5), sleepers)[0] is False
    assert renderers_fell_by(first, {"gpu": (1, 0)}, sleepers)[0] is False
    # The four `beforeunload` pages put to sleep as well: four renderers too
    # many gone, which fails.
    assert renderers_fell_by(first, renderers(6 - len(awake_unload)), sleepers)[0] is False
    # The measurement's words: the whole browser at both readings, every kind,
    # then the renderers' fall and the figure per sleeping tab as theirs.
    lines = sleep_footprint_lines(
        {"renderer": (13, 512 << 20), "gpu": (1, 210 << 20), "browser": (1, 186 << 20)},
        {"renderer": (6, 274 << 20), "gpu": (1, 144 << 20), "browser": (1, 190 << 20)},
        15, 47, 7)
    assert lines == [
        "-- the whole browser's footprint: 908.0 MB at 15 s, 608.0 MB at 47 s, "
        "a fall of 300.0 MB",
        "   browser    186.0 MB -> 190.0 MB, 1 -> 1 process",
        "   gpu        210.0 MB -> 144.0 MB, 1 -> 1 process",
        "   renderer   512.0 MB -> 274.0 MB, 13 -> 6 processes",
        "-- what the sleeps explain, the renderers: 13 -> 6 processes for 7 sleeping "
        "tabs, a fall of 238.0 MB; that fall / 7 sleepers: 34.0 MB a tab",
    ], lines
    assert change(1 << 20, 3 << 20) == "a rise of 2.0 MB"
    # What the pages said: the text from the marker on, other lines left out.
    assert page_notes("x\n[INFO  web_page_text] memory run page: a.html: b (u:3)\ny\n") == [
        "memory run page: a.html: b (u:3)"]
    # A frame's note is its own line, named by the frame's page.
    frame_note = ("[INFO  web_page_text] memory run page: unload-frame-child.html at load: a "
                  "beforeunload listener added in a frame (u:11)")
    assert page_notes("[INFO  web_page_text] memory run page: unload-frame.html at load\n"
                      + frame_note + "\n") == [
        "memory run page: unload-frame.html at load", frame_note[frame_note.index(PAGE_NOTE):]]


def check_pages_on_disk():
    """page_for on a temporary directory of its own, with real files, a
    subdirectory and symlinks; no server is started. Removed at the end."""
    root = tempfile.mkdtemp(prefix="nautilus-memory-selftest.")
    try:
        pages = os.path.join(root, "pages")
        outside = os.path.join(root, "outside")
        os.makedirs(os.path.join(pages, "sub"))
        os.makedirs(outside)
        for path in [os.path.join(pages, "page.html"), os.path.join(pages, "a.html"),
                     os.path.join(pages, "sub", "b.html"), os.path.join(outside, "secret.html")]:
            with open(path, "w") as f:
                f.write(os.path.basename(path))
        os.symlink(os.path.join(outside, "secret.html"), os.path.join(pages, "out.html"))
        os.symlink(os.path.join(pages, "a.html"), os.path.join(pages, "in.html"))
        fallback = os.path.join(pages, "page.html")
        a = os.path.join(pages, "a.html")
        assert page_for("/a.html", pages) == a
        assert page_for("/a.html?x=1#f", pages) == a
        assert page_for("/sub", pages) == fallback
        assert page_for("/sub/", pages) == fallback
        assert page_for("/sub/b.html", pages) == fallback
        assert page_for("/out.html", pages) == fallback
        # A link inside the pages to a file inside them is refused too: the
        # file it reaches is not the one its name gives. page_for deliberately
        # answers page.html here, as for any name it will not serve.
        assert page_for("/in.html", pages) == fallback
        for path in ["/../../etc/passwd", "/..", "/", "", "/%2e%2e/etc/passwd", "/nosuch.html"]:
            assert page_for(path, pages) == fallback, path
    finally:
        shutil.rmtree(root, ignore_errors=True)


# --- the launch ------------------------------------------------------------

# A one-page PDF, small enough to write here; the viewer does not need a
# cross-reference table that is exact.
PDF = (b"%PDF-1.4\n"
       b"1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n"
       b"2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n"
       b"3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>endobj\n"
       b"trailer<</Root 1 0 R>>\n%%EOF\n")


class Quiet(http.server.SimpleHTTPRequestHandler):
    """Serves page.html for any /<name>.html, so each tab has its own address,
    and the PDF at /document.pdf."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=PAGES, **kwargs)

    def translate_path(self, path):
        return page_for(path, PAGES)

    def do_GET(self):
        if self.path.split("?", 1)[0] == "/document.pdf":
            self.send_response(200)
            self.send_header("Content-Type", "application/pdf")
            self.send_header("Content-Length", str(len(PDF)))
            self.end_headers()
            self.wfile.write(PDF)
            return
        super().do_GET()

    def log_message(self, *args):
        pass


def serve():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quiet)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def processes():
    out = subprocess.run(["ps", "-axww", "-o", "pid=,stat=,command="],
                         capture_output=True, text=True, check=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.split(None, 2)
        if len(parts) == 3:
            rows.append((int(parts[0]), parts[1], parts[2]))
    return rows


def ours(data):
    return [(pid, command) for pid, state, command in processes()
            if command.startswith(BUNDLE + "/") and data in command and not state.startswith("Z")]


def footprints(pids):
    if not pids:
        return {}
    out = subprocess.run(["/usr/bin/footprint"] + [str(p) for p in pids],
                         capture_output=True, text=True).stdout
    return parse_footprints(out)


def reading(data, label):
    procs = ours(data)
    totals = by_kind(procs, footprints([pid for pid, _ in procs]))
    print("-- footprint, %s" % label)
    for kind in sorted(totals):
        count, size = totals[kind]
        print("   %-10s %3d process%s %10s" % (kind, count, "" if count == 1 else "es", mb(size)))
    print("   %-10s %17s" % ("total", mb(sum(size for _, size in totals.values()))), flush=True)
    return totals


def cpu_seconds(pid):
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout
    return parse_cpu_time(out) if out.strip() else None


def bundle_has_test_hooks(path):
    tail = b""
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                return False
            if HOOK_MARKER in tail + chunk:
                return True
            tail = chunk[-len(HOOK_MARKER):]


class Launch:
    def __init__(self, scratch, name, urls, exit_after, env=None):
        self.data = os.path.join(scratch, name)
        os.makedirs(self.data)
        self.log = os.path.join(scratch, name + ".log")
        self.out = open(self.log, "wb")
        self.exit_after = exit_after
        full = dict(os.environ)
        full["RUST_LOG"] = "info,nautilus_engine=debug,osmena_shell=debug,osmena_shell::repaint=debug"
        full.update(env or {})
        self.proc = subprocess.Popen(
            [APP, "--data-dir", self.data, "--profile", "memory",
             "--exit-after", str(exit_after)] + urls,
            stdin=subprocess.DEVNULL, stdout=self.out, stderr=subprocess.STDOUT, env=full)
        self.started = time.monotonic()
        LAUNCHES.append(self)

    def until(self, seconds):
        """Sleep until `seconds` after the launch."""
        left = self.started + seconds - time.monotonic()
        if left > 0:
            time.sleep(left)

    def wait(self):
        try:
            status = self.proc.wait(timeout=max(0, self.started + self.exit_after + ALLOW - time.monotonic()))
        except subprocess.TimeoutExpired:
            self.proc.kill()
            status = None
        self.out.close()
        return status

    def text(self):
        with open(self.log, "r", errors="replace") as f:
            return f.read()

    def run_log(self):
        """The text of this launch's run log (every part, in order), or ''.
        It is in <data>/Nautilus/diagnostics/, named by the browser's pid."""
        folder = os.path.join(self.data, "Nautilus", "diagnostics")
        if not os.path.isdir(folder):
            return ""
        text = []
        for name in run_log_parts(os.listdir(folder), self.proc.pid):
            with open(os.path.join(folder, name), "r", errors="replace") as f:
                text.append(f.read())
        return "".join(text)


def judge_exit(launch, status, name):
    check(name + ": exit status 0", status == 0, "status %r" % (status,))
    check(name + ": no panic", "panicked at" not in launch.text())
    time.sleep(2)
    left = ours(launch.data)
    check(name + ": no process left", not left, "%d left" % len(left))
    for pid, _ in left:
        try:
            os.kill(pid, 9)
        except OSError:
            pass


def print_release_notes(launch):
    """Notes, not checks: what the engine said it let go of and what the window said it let go
    of, read from the run log (the recorder's copy, with each line's uptime) and from the
    browser's stderr. A tab that never painted has nothing to let go, so none is a result, not
    a failure."""
    for source, text in (("run log", launch.run_log()), ("stderr", launch.text())):
        total, lines = release_of(text, FRAMES_RELEASED)
        if lines:
            print("-- frames released by the engine (%s): %d in %d line%s" % (
                source, total, len(lines), plural(len(lines))), flush=True)
            for line in lines:
                print("   " + line.rstrip("\n"), flush=True)
        else:
            print("-- frames released by the engine (%s): none said" % source, flush=True)
        total, lines = release_of(text, TEXTURES_LET_GO)
        if lines:
            print("-- textures let go by the window (%s): %d in %d line%s" % (
                source, total, len(lines), plural(len(lines))), flush=True)
            for line in lines:
                print("   " + line.rstrip("\n"), flush=True)
        else:
            print("-- textures let go by the window (%s): none said" % source, flush=True)


def live(scratch, base):
    """TABS live tabs: footprints loaded and after HIDDEN_FOR, then idle CPU."""
    urls = ["%s/plain-%d.html" % (base, i) for i in range(1, TABS + 1)]
    exit_after = SETTLE + HIDDEN_FOR + IDLE + 10
    launch = Launch(scratch, "live", urls, exit_after)
    launch.until(SETTLE)
    first = reading(launch.data, "%d live tabs, %d s after start" % (TABS, SETTLE))
    renderers = first.get("renderer", (0, 0))[0]
    check("live: a renderer per tab", renderers >= TABS, "%d renderers for %d tabs" % (renderers, TABS))
    check("live: a browser process", first.get("browser", (0, 0))[0] == 1)
    check("live: a GPU process", first.get("gpu", (0, 0))[0] == 1)
    launch.until(SETTLE + HIDDEN_FOR)
    second = reading(launch.data, "the same, %d s later (%d tabs hidden all along)" % (HIDDEN_FOR, TABS - 1))
    hidden = TABS - 1
    for kind in ("browser", "gpu"):
        if kind in first and kind in second:
            print("   %s footprint / hidden tabs: %s -> %s" % (
                kind, mb(first[kind][1] / hidden), mb(second[kind][1] / hidden)))
    print_release_notes(launch)
    before = cpu_seconds(launch.proc.pid)
    # The tally lines the log holds before the idle minute: the start-up's.
    tallied = len(tally_lines(launch.text()))
    began = time.monotonic()
    launch.until(SETTLE + HIDDEN_FOR + IDLE)
    after = cpu_seconds(launch.proc.pid)
    took = time.monotonic() - began
    if check("live: the browser's CPU time was read", before is not None and after is not None):
        used = after - before
        print("-- idle CPU, browser process: %.2f s over %.0f s (%.1f%% of a core)" % (
            used, took, 100.0 * used / took), flush=True)
    # The log is still being written; what is there is read. The idle minute's
    # tally is the lines past those counted before it began.
    lines = tally_lines(launch.text())
    idle = lines[tallied:]
    check("live: the repaint tally was written", bool(lines),
          "%d tally line%s in the whole log" % (len(lines), plural(len(lines))))
    # The run log is written at the same tally, through the browser's logger
    # on request (RUST_LOG asks for the target): the tally must be there too.
    in_run_log = tally_lines(launch.run_log())
    check("live: the repaint tally is in the run log", bool(in_run_log),
          "%d tally line%s in the run log" % (len(in_run_log), plural(len(in_run_log))))
    if not idle:
        print("-- repaint tally: no frame was drawn in the idle minute", flush=True)
    else:
        beats, frames, causes = tally_of(idle)
        print("-- repaint tally, idle minute: %d beats drew a frame, %d frames in all" % (beats, frames))
        for name, count in sorted(causes.items(), key=lambda item: -item[1]):
            print("   %5d  %s" % (count, name))
        print("   the last %d of them, as the log has them:" % min(10, len(idle)), flush=True)
        for line in idle[-10:]:
            print("   " + line.rstrip("\n"), flush=True)
    status = launch.wait()
    judge_exit(launch, status, "live")


def released(scratch, base):
    """Every tab shown once, then the frames and textures let go. The test hook switches the
    window through its tabs once (CYCLE_STEP seconds on each, the last switch back to the tab the
    run started on), so each tab paints and the window draws it. The first footprint is read right
    after the cycle (the tab on show and seven just hidden) and the second RELEASED_SECOND - CYCLE_LAST
    seconds after its last switch, past the 30 s wait. The run log must hold every switch, and the
    frames and the textures let go by the second reading, exactly one each per hidden tab."""
    urls = ["%s/plain-%d.html" % (base, i) for i in range(1, TABS + 1)]
    exit_after = RELEASED_SECOND + 15
    launch = Launch(scratch, "released", urls, exit_after, env={
        "OSMENA_TEST_FAULT": cycle_fault(SETTLE, TABS, CYCLE_STEP)})
    launch.until(RELEASED_FIRST)
    first = reading(launch.data, "%d tabs, each shown once, %d s after start (%d hidden)" % (
        TABS, RELEASED_FIRST, RELEASE_EXPECTED))
    renderers = first.get("renderer", (0, 0))[0]
    check("released: a renderer per tab", renderers >= TABS, "%d renderers for %d tabs" % (renderers, TABS))
    check("released: a browser process", first.get("browser", (0, 0))[0] == 1)
    launch.until(RELEASED_SECOND)
    second = reading(launch.data, "the same, %d s after the cycle's last switch" % (RELEASED_SECOND - CYCLE_LAST))
    if "browser" in first and "browser" in second:
        before, after = first["browser"][1], second["browser"][1]
        check("released: the browser's footprint is lower at the second reading", after < before,
              "%s -> %s" % (mb(before), mb(after)))
        print("   browser fall: %s; divided by %d hidden tabs (an average of a difference, not a cost "
              "per tab): %s" % (mb(before - after), RELEASE_EXPECTED, mb((before - after) / RELEASE_EXPECTED)))
    status = launch.wait()
    judge_exit(launch, status, "released")
    log = launch.run_log()
    switches = switch_lines(log)
    print("-- next-tab switches, as the run log has them (%d):" % len(switches), flush=True)
    for line in switches:
        print("   " + line.rstrip("\n"), flush=True)
    # The sums stop at the second reading: a release after it (the browser's
    # exit, or a paint that refilled a frame) is a note, not a count.
    to_ms = RELEASED_SECOND * 1000
    late = (late_release_lines(log, FRAMES_RELEASED, to_ms)
            + late_release_lines(log, TEXTURES_LET_GO, to_ms))
    for pattern, name in ((FRAMES_RELEASED, "frames released by the engine"),
                          (TEXTURES_LET_GO, "textures let go by the window")):
        total, lines = release_of(log, pattern)
        print("-- %s (run log): %d in %d line%s" % (name, total, len(lines), plural(len(lines))), flush=True)
        for line in lines:
            mark = "   [after %d ms or no uptime: not counted]" % to_ms if line in late else ""
            print("   " + line.rstrip("\n") + mark, flush=True)
    if late:
        print(("-- note: %d release line%s after %d ms, or with no uptime, not counted "
               "(marked above)") % (len(late), plural(len(late)), to_ms), flush=True)
    frames_by_end = released_by(log, FRAMES_RELEASED, to_ms)
    textures_by_end = released_by(log, TEXTURES_LET_GO, to_ms)
    problems = release_problems(frames_by_end, textures_by_end, len(switches), TABS,
                                RELEASE_EXPECTED, on_gpu=ON_GPU_MARK in log)
    check("released: every switch was logged, and by the second reading the frames and textures let go "
          "are the hidden tabs, once each", not problems, "; ".join(problems) or
          "%d switches, %d frames, %d textures by %d ms" % (
              len(switches), frames_by_end, textures_by_end, to_ms))


def minimised(scratch, base):
    """A minimised window: its idle CPU over IDLE seconds, then that it said it
    was covered, drew no frame while covered, said it was uncovered at or after
    the restore, and drew again. The window is minimised and restored by test faults,
    after the same cycle as `released`, so every tab has painted before the minimise."""
    urls = ["%s/plain-%d.html" % (base, i) for i in range(1, TABS + 1)]
    restore_at = RESTORE_AT
    exit_after = restore_at + 15
    launch = Launch(scratch, "minimised", urls, exit_after, env={
        "OSMENA_TEST_FAULT": "%s,minimise@%d,restore@%d" % (
            cycle_fault(SETTLE, TABS, CYCLE_STEP), MINIMISE_AT, restore_at)})
    idle_from = IDLE_FROM
    launch.until(idle_from)
    before = cpu_seconds(launch.proc.pid)
    began = time.monotonic()
    launch.until(idle_from + IDLE)
    after = cpu_seconds(launch.proc.pid)
    took = time.monotonic() - began
    if check("minimised: the browser's CPU time was read", before is not None and after is not None):
        used = after - before
        print("-- idle CPU, browser process, window minimised: %.2f s over %.0f s (%.1f%% of a core)" % (
            used, took, 100.0 * used / took), flush=True)
    status = launch.wait()
    # The journal lines and the tally are in the run log (RUST_LOG asks for the tally).
    log = launch.run_log()
    from_ms, to_ms = MINIMISE_AT * 1000, restore_at * 1000
    pair = minimised_pair(log, from_ms, to_ms)
    stretch = "the minimised stretch is %d to %d ms (minimised at %d s, restored at %d s)" % (
        from_ms, to_ms, MINIMISE_AT, restore_at)
    if pair["cover_line"] is None:
        check("minimised: the window said it was covered inside the minimised stretch", False,
              "no covered line at an uptime in the stretch; " + stretch)
        marks = [line for line in log.splitlines() if COVERED_MARK in line or UNCOVERED_MARK in line]
        print("-- the log's covered and uncovered lines:", flush=True)
        for line in marks:
            print("   " + line.rstrip("\n"), flush=True)
    else:
        check("minimised: the window said it was covered inside the minimised stretch", True,
              "covered at %d ms; %s" % (uptime_of(pair["cover_line"]), stretch))
    check("minimised: the window said it was uncovered, after", pair["uncover_line"] is not None,
          "" if pair["uncover_line"] is not None else
          ("no uncovered line after the covered one" if pair["cover_line"] is not None else
           "no covered line to follow"))
    if pair["uncover_line"] is not None:
        at = uptime_of(pair["uncover_line"])
        woke = woke_after_restore(pair["uncover_line"], to_ms)
        check("minimised: the uncover came at or after the restore", woke,
              ("the uncover is at %d ms; %s" % (at, stretch)) if at is not None else
              "the uncover line has no uptime; " + stretch)
    if pair["earlier"]:
        print("-- note: %d covered or uncovered line%s came before the minimise (not judged):" % (
            len(pair["earlier"]), plural(len(pair["earlier"]))), flush=True)
        for line in pair["earlier"]:
            print("   " + line.rstrip("\n"), flush=True)
    for line in (pair["cover_line"], pair["uncover_line"]):
        if line is not None:
            print("   " + line.rstrip("\n"), flush=True)
    while_covered = tally_lines(pair["between"] or "")
    check("minimised: no frame was tallied while covered",
          pair["between"] is not None and not while_covered,
          "no uncover ends the covered stretch" if pair["between"] is None else
          "%d tally line%s while covered" % (len(while_covered), plural(len(while_covered))))
    drew = tally_lines(pair["after"] or "")
    named = sum("for uncovered" in line for line in drew)
    check("minimised: the window drew again after the uncover", bool(drew),
          "%d tally line%s after it, %d naming the uncover" % (len(drew), plural(len(drew)), named))
    for line in drew[:5]:
        print("   " + line.rstrip("\n"), flush=True)
    # By the end of the stretch: the covered tab on show kept its frame and texture, so the sums
    # are those of the hidden tabs alone.
    switches = switch_lines(log)
    frames_by_end = released_by(log, FRAMES_RELEASED, to_ms)
    textures_by_end = released_by(log, TEXTURES_LET_GO, to_ms)
    problems = release_problems(frames_by_end, textures_by_end, len(switches), TABS,
                                RELEASE_EXPECTED, on_gpu=ON_GPU_MARK in log)
    check("minimised: by the end of the stretch every switch was logged, and the frames and textures "
          "let go are the hidden tabs, once each (the covered tab on show kept both)", not problems,
          "; ".join(problems) or "%d switches, %d frames, %d textures by %d ms" % (
              len(switches), frames_by_end, textures_by_end, to_ms))
    judge_exit(launch, status, "minimised")


def sleep(scratch, base):
    """Background tabs fall asleep on the test hook's short time (SLEEP_SECS):
    the sleepers asleep, the awake pages awake for their reasons, the tab on
    show never asked, the renderers one fewer per sleeper, and the footprints.
    The first reading is before any sleep is due (SETTLE is under SLEEP_SECS);
    the second is after the sleepers' answers are due, the tabs being open
    within 10 s of the start."""
    urls = [base + "/" + name for name in SLEEP_TABS]
    second = SLEEP_SECS + 10 + SLEEP_WAIT + SLEEP_SETTLE
    launch = Launch(scratch, "sleep", urls, second + 15, env={
        "OSMENA_TEST_TAB_SLEEP_SECS": str(SLEEP_SECS),
        # The tone plays with no click, so the audio page is playing when it is
        # asked.
        "NAUTILUS_CHROMIUM_SWITCHES": "autoplay-policy=no-user-gesture-required",
    })
    launch.until(SETTLE)
    first = reading(launch.data, "%d tabs, %d s after start" % (len(SLEEP_TABS), SETTLE))
    launch.until(second)
    after = reading(launch.data, "the same, %d s after start (the sleepers asleep)" % second)
    status = launch.wait()
    log = launch.run_log()
    answers = [line for line in log.splitlines()
               if ASLEEP_SENTENCE in line or AWAKE_SENTENCE in line]
    print("-- sleep answers, as the run log has them (%d):" % len(answers), flush=True)
    for line in answers:
        print("   " + line.rstrip("\n"), flush=True)
    notes = page_notes(launch.text())
    print("-- what the pages said about themselves (%d):" % len(notes), flush=True)
    for note in notes:
        print("   " + note, flush=True)
    for name, ok, detail in sleep_verdicts(log, HOOK_SLEEP in launch.text(), SLEEPERS, AWAKE, SHOWN,
                                           GAPS):
        check(name, ok, detail)
    # The known gaps are put to sleep too: they count with the sleepers.
    asleep = len(SLEEPERS) + len(GAPS)
    for line in sleep_footprint_lines(first, after, SETTLE, second, asleep):
        print(line, flush=True)
    freed = sum(size for _, size in first.values()) - sum(size for _, size in after.values())
    check("sleep: memory was given back", freed > 0, mb(freed))
    ok, detail = renderers_fell_by(first, after, asleep)
    check("sleep: the renderers fell by one per tab put to sleep", ok,
          "%s (%d of them known gaps)" % (detail, len(GAPS)))
    judge_exit(launch, status, "sleep")


RUNS = {"live": live, "released": released, "minimised": minimised, "sleep": sleep}


def stop_launches():
    """Kill every launch this run made, and every process still under its
    data directory (SIGKILL), then close its log. Runs before the scratch
    directory is removed, whatever ended the run."""
    for launch in LAUNCHES:
        try:
            launch.proc.kill()
            launch.proc.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            pass
        try:
            left = ours(launch.data)
        except (OSError, subprocess.CalledProcessError):
            left = []
        for pid, _ in left:
            try:
                os.kill(pid, 9)
            except OSError:
                pass
        launch.out.close()


def main(argv):
    if "--self-test" in argv:
        return self_test()
    modes = argv or MODES
    for mode in modes:
        if mode not in RUNS:
            print("no such mode: %s (the modes: %s)" % (mode, " ".join(MODES)))
            return 2
    if sys.platform != "darwin":
        print("this run is for macOS")
        return 2
    if not os.access(APP, os.X_OK):
        print("no bundle: run cargo xtask bundle-mac --features test-hooks first")
        return 2
    if not bundle_has_test_hooks(APP):
        print("the bundle has no test hooks: run cargo xtask bundle-mac --features test-hooks")
        return 2
    if not os.access("/usr/bin/footprint", os.X_OK):
        print("no /usr/bin/footprint")
        return 2
    server = serve()
    base = "http://127.0.0.1:%d" % server.server_address[1]
    scratch = tempfile.mkdtemp(prefix="nautilus-memory.")
    could_not = None
    try:
        for mode in modes:
            print("== %s" % mode, flush=True)
            RUNS[mode](scratch, base)
    except BaseException as error:
        if isinstance(error, SystemExit):
            raise  # a deliberate exit keeps its own status; the finally still cleans up
        if isinstance(error, KeyboardInterrupt):
            could_not = "interrupted (Ctrl-C) before the run finished"
        else:
            traceback.print_exc()
            sys.stderr.flush()
            could_not = "%s: %s" % (type(error).__name__, error)
    finally:
        # The cleanup runs to its end: a second Ctrl-C must not stop it part
        # way. The process exits after it, so the handler is not put back.
        try:
            signal.signal(signal.SIGINT, signal.SIG_IGN)
        except (ValueError, OSError):
            pass  # not the main thread, where signals cannot be set
        stop_launches()
        if failures:
            try:
                kept = os.path.join(OUT, "failed-" + time.strftime("%Y%m%d-%H%M%S"))
                os.makedirs(kept, exist_ok=True)
                for name in os.listdir(scratch):
                    if name.endswith(".log"):
                        shutil.copy(os.path.join(scratch, name), kept)
                print("logs kept in " + kept)
            except OSError as error:
                print("the logs could not be kept: %s" % error)
        server.shutdown()
        shutil.rmtree(scratch, ignore_errors=True)
    if could_not is not None:
        print("the run could not be made: " + could_not, flush=True)
        return 2
    print("RESULT PASS" if not failures else "RESULT FAIL (%d)" % failures, flush=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
