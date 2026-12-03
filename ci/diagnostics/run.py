#!/usr/bin/env python3
"""The diagnostics, end to end, in the real bundle (macOS).

    export CEF_PATH=~/.local/share/cef-156
    cargo xtask bundle-mac --features test-hooks
    ci/diagnostics/run.sh [wedge] [panic] [block] [kill] [stall]     # no name: all five
    python3 -I ci/diagnostics/run.py --self-test                     # no launch, no bundle

Each launch is the browser on its own scratch data directory with one fault
induced by osmena's OSMENA_TEST_FAULT, `<name>[:<argument>]@<seconds after
start>`, comma separated (osmena-shell's diagnostics/faults.rs; a test-hooks
build only):

  wedge  a left press recorded in the pointer capture with no release, then
         `show` (the Diagnostics panel) and `save` (a requested report): the
         saved report lists the incident that healed the wedge, with its
         button, side and view (AC7.1)
  panic  a panic in the front profile's turn: a panic report, the profile
         reopened, the browser still running and a clean exit at --exit-after
         (AC7.2)
  block  the main thread blocked for 20 s: a hang report on disk before the
         block ends, with both samples by the exit (AC7.3)
  kill   SIGKILL: a post-mortem within 30 s, and the browser not started again
         (AC7.4)
  stall  the main thread blocked for 5 s: a stall incident with its length and
         phase and a sample of the threads, and no hang (AC3.3)

Exit status: 0 every check passed, 1 a check failed, 2 the run could not be
made (not macOS, no bundle, a bundle built without test-hooks, a bad name).
Each check prints PASS or FAIL; the last line is RESULT PASS or RESULT FAIL.
The logs and reports of the run are kept in DIAGNOSTICS_LOGS when it names a
directory, and nothing is removed then; a failed run without it keeps them
under ci/diagnostics/out/failed-<time>/. Nobody should type while it runs.

Every launch opens two start URLs: ci/smoke.html with a marker in its query,
and a data: page whose address carries a marker. The browser's run log and
every file of its diagnostics folder must hold neither marker nor the smoke
page's title, and must name each address reduced (the page without its query,
the data: page by its scheme), which proves the browser saw both. A launch
that ends by --exit-after also has, on stderr, the titles line naming the
smoke page's title. A saved report's tabs are recorded by id, address and
title length, never by a quoted title. The kill launch is judged the same way,
with its run log and its post-mortem.
"""

import glob
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BUNDLE = os.path.join(ROOT, "target", "release", "Nautilus.app")
APP = os.path.join(BUNDLE, "Contents", "MacOS", "Nautilus")
PAGE = "file://" + os.path.join(ROOT, "ci", "smoke.html")
# Every launch's start URLs. The first is the smoke page with a marker in its
# query: a page address whose query the run log must not keep (osmena's
# `page_address`). The second is a data: page with a marker in its address,
# which the run log names by its scheme alone. osmena opens each further URL
# in a tab of its own.
ADDRESS_MARKER = "nautilus-address-marker-7c2d"
DATA_MARKER = "nautilus-data-marker-7c2d"
PAGE_WITH_MARKER = PAGE + "?" + ADDRESS_MARKER + "=1"
DATA_PAGE = "data:text/html,<p>" + DATA_MARKER + "</p>"
# The smoke page's own title (ci/smoke.html). The browser's titles line on
# stderr quotes it; no file of a launch's diagnostics folder may hold it, since
# a tab's title is recorded as its length only (osmena's rule, 2026-12-03).
SMOKE_TITLE = "Nautilus smoke test"
# osmena's quit line of --exit-after, which logs the titles under the page-text
# target: shown on stderr at the default filter, never recorded.
TITLES_LINE = "--exit-after: the tabs' titles:"
# The brand's directory under --data-dir; the diagnostics live in its
# `diagnostics` directory (osmena-core profile.rs, `diagnostics_dir`).
BRAND_DIR = "Nautilus"
# The hooked code's log prefix (osmena-shell's diagnostics/faults.rs prints
# "TEST HOOK: ..."), which only a `test-hooks` build holds. The variable's name is
# NOT a marker: osmena's warn_of_faults_asked names OSMENA_TEST_FAULT in every build,
# so a plain bundle holds it too. Found in the binary by reading it, never by running it.
HOOK_MARKER = b"TEST HOOK"
# Text that fails any launch that ends by itself (as ci/side-panel/run.sh).
MARKERS = [
    "fatal runtime error",
    "already borrowed",
    "already mutably borrowed",
    "browser(s) still open at shutdown",
]
PANICKED = "panicked at"
TEST_HOOK = "TEST HOOK"
# What ci/smoke.html writes to its console, once with each of console.log,
# console.warn and console.error (the marker followed by the call's name). The
# browser writes each to stderr, and none may reach the run log or a report:
# a page's text is not for a file kept for five runs, whatever level the page
# gave it.
PAGE_MARKER = "nautilus page-console marker 4b1e7c"
PAGE_CALLS = ("log", "warn", "error")
# The text no run log and no report of a launch may hold: the console marker,
# the two address markers and the smoke page's title.
PAGES_MARKERS = (PAGE_MARKER, ADDRESS_MARKER, DATA_MARKER, SMOKE_TITLE)
# How long a launch may stay up after its --exit-after before it is killed,
# which fails it (as ci/side-panel/run.sh).
ALLOW = 120
# How long after a launch ends its exit watcher may take to end by itself
# before it is killed. A watcher that has written a post-mortem ends at once.
WATCHER_GRACE = 15

# Timing, in seconds. The watchdog's constants (osmena-shell
# diagnostics/watchdog.rs: TICK, STALL, HANG), the beat (one beat is out at a
# time and is sent on a tick, so a fault due at t runs by t + BEAT), and the
# confirming check of a capture (osmena-chrome routing.rs: CONFIRM_AFTER).
TICK = 1.0
BEAT = 1.0
HANG = 15.0
CONFIRM = 0.150

# The fault's due time for each launch that has one, in seconds of uptime.
WEDGE_DUE = 4.0
BLOCK_DUE = 4.0
BLOCK_LENGTH = 20.0
STALL_DUE = 8.0
STALL_LENGTH = 5.0

failures = 0


def check(name, ok, detail=""):
    global failures
    if not ok:
        failures += 1
    print(("PASS " if ok else "FAIL ") + name + (": " + detail if detail and not ok else ""), flush=True)
    return ok


def read(path):
    with open(path, "r", errors="replace") as text:
        return text.read()


# --- The pure parts: the grammar, the run log's lines, the reports' wording,
# and the timing arithmetic. The self-test feeds them sample text.

# osmena's OSMENA_TEST_FAULT items (faults.rs `parse`): `panic`, `wedge`,
# `show` and `save` take no argument; `block` takes its length in seconds.
FAULT_ITEM = re.compile(r"^(?:(panic|wedge|show|save)|block:(\d+(?:\.\d+)?))@(\d+(?:\.\d+)?)$")


def fault_spec_is_readable(spec):
    """Whether every item of `spec` is one osmena's parser reads."""
    items = [item.strip() for item in spec.split(",") if item.strip()]
    return bool(items) and all(FAULT_ITEM.match(item) for item in items)


# A run-log line is `<ms> <source> <text>`: the milliseconds in at least seven
# digits, the source padded to nine columns (osmena-core diagnostics.rs,
# `JournalLine::to_log_line`). A `#` line is not an event and does not match.
RUN_LINE = re.compile(r"^(\d{7,}) (\S+)\s+(.*)$")


def parse_run_line(line):
    """`(ms, source, text)` of a run-log event line, or None."""
    match = RUN_LINE.match(line)
    if match is None:
        return None
    return int(match.group(1)), match.group(2), match.group(3)


def incident_lines(run_log, slug):
    """The run log's journal lines of one incident kind: `<ms> incident  <slug>`
    followed by the summary, then ` (healed)` and ` -> <file name>` when they
    apply (osmena-shell diagnostics/mod.rs, `incident_text`)."""
    found = []
    for line in run_log.splitlines():
        parsed = parse_run_line(line)
        if parsed is None or parsed[1] != "incident":
            continue
        text = parsed[2]
        if text == slug or text.startswith(slug + " "):
            found.append(line)
    return found


def heal_cause(line):
    """How the system's button was found up, as a capture's heal says it
    (osmena-shell window.rs `reconcile_capture`): the first check that
    suspects the button, then its release at the confirming check, or on a
    beat when the beat is the later check. None when the line says neither."""
    match = re.search(r"after the system saw it go up \((on a beat|on the confirming check)\)", line)
    return match.group(1) if match else None


def names_the_wedge(line):
    """The button, the side and the view of the capture a wedge healed:
    `capture kept Left for the page after ...: released in view <n>`."""
    return (re.search(r"\bcapture kept Left for the page\b", line) is not None
            and re.search(r"\bview \d+\b", line) is not None)


STALL_SAID = re.compile(r"\bstall (\d+\.\d) s in ([^\s,]+)")


def stall_said(text):
    """`(length in seconds, phase)` of a stall incident's summary, or None
    (osmena-shell watchdog.rs, `stall_summary`)."""
    match = STALL_SAID.search(text)
    if match is None:
        return None
    return float(match.group(1)), match.group(2)


def reopened_line(run_log, name):
    """Whether the run log has the shell's line that a faulted profile was
    reopened: `profile "<name>" reopened`, source `shell` (shell.rs `open`)."""
    wanted = 'profile "%s" reopened' % name
    for line in run_log.splitlines():
        parsed = parse_run_line(line)
        if parsed is not None and parsed[1] == "shell" and parsed[2] == wanted:
            return True
    return False


def page_text_problems(run_log, stderr, reports):
    """What is wrong with a clean launch's page console text: each of the
    page's three lines (console.log, warn and error) must be on stderr, and
    the marker in no run log and no report (`reports`: name and text)."""
    problems = []
    for call in PAGE_CALLS:
        if "%s %s" % (PAGE_MARKER, call) not in stderr:
            problems.append(
                "the page's console.%s line is not on stderr: the page did not load, or its line is filtered" % call)
    if PAGE_MARKER in run_log:
        problems.append("the marker is in the run log")
    for name, text in reports:
        if PAGE_MARKER in text:
            problems.append("the marker is in %s" % name)
    return problems


def marker_leaks(run_log, reports):
    """The names of the run log and of each report that hold one of the pages'
    markers (`reports`: name and text)."""
    leaks = []
    if any(marker in run_log for marker in PAGES_MARKERS):
        leaks.append("the run log")
    for name, text in reports:
        if any(marker in text for marker in PAGES_MARKERS):
            leaks.append(name)
    return leaks


def address_problems(run_log, reports):
    """What is wrong with a launch's two start addresses. The run log names the
    smoke page reduced (`load started at file://…`, without its query) and the
    data: page by its scheme (`load started at data:`): each is the browser
    having loaded it. No marker is in the run log or any report."""
    problems = []
    if "load started at " + PAGE not in run_log:
        problems.append("the run log names no load of the smoke page, reduced to its path")
    if "load started at data:" not in run_log:
        problems.append("the run log names no load of the data: page, reduced to its scheme")
    leaks = marker_leaks(run_log, reports)
    if leaks:
        problems.append("a page's marker is in " + ", ".join(leaks))
    return problems


def ends_cleanly(run_log):
    """The run log's last line is the clean-exit mark."""
    lines = [line for line in run_log.splitlines() if line.strip()]
    return bool(lines) and lines[-1] == "# clean exit"


def bullets_naming(report, slug):
    """The bullets of a report's "Earlier in this run" that name an incident of
    one kind: `- <time>: `<slug>` <summary>...` (osmena-core diagnostics.rs)."""
    return [line for line in report.splitlines()
            if line.startswith("- ") and "`%s`" % slug in line]


def panic_report_problems(text):
    """What a panic report lacks: the stack of the thread that panicked, and the
    phase the main thread was in (osmena-shell diagnostics/mod.rs)."""
    wanted = ["Backtrace of thread", "Phase of the main thread"]
    return ["no %r" % part for part in wanted if part not in text]


def hang_report_problems(text):
    """What a hang report lacks: the phase the stall began in, and both samples'
    stacks (osmena-shell diagnostics/watchdog.rs)."""
    wanted = ["It was in the phase", "(sample 1)", "(sample 2)"]
    return ["no %r" % part for part in wanted if part not in text]


def post_mortem_problems(text, pid):
    """What a post-mortem lacks: the pid of the run that died, and the run log's
    tail (its journal and log lines), which the post-mortem quotes."""
    problems = []
    if re.search(r"\(pid %d\)" % pid, text) is None:
        problems.append("no pid %d" % pid)
    if re.search(r"^\d{7,} (shell|log|window:\d+)\s", text, re.M) is None:
        problems.append("no run-log tail line")
    return problems


def wedge_bound_ms():
    """The incident of the wedge is at most this many ms into the run. The fault
    runs at the first beat at or after WEDGE_DUE, so by WEDGE_DUE + BEAT. The
    capture's first check only suspects the button there, and the release comes
    at the confirming check CONFIRM later (its wake-up is `capture_deadline`).
    4.0 + 1.0 + 0.15 = 5.15 s; 0.85 s of slack for the wake-up and the journal
    gives 6.0 s."""
    return round((WEDGE_DUE + BEAT + CONFIRM + 0.85) * 1000)


def hang_first_seen_bound():
    """The hang report is written in this many seconds into the run. The block
    starts within BEAT of BLOCK_DUE. The judge has the beat out from a tick at
    most BEAT after that, and a tick finds HANG passed at most TICK later:
    4 + 1 + 15 + 1 = 21 s; 2 s of slack gives 23 s."""
    return BLOCK_DUE + BEAT + HANG + TICK + 2.0


def block_end_earliest():
    """The block cannot end before this many seconds into the run: BLOCK_DUE
    plus its length (it starts at BLOCK_DUE at the earliest)."""
    return BLOCK_DUE + BLOCK_LENGTH


def stall_length_bounds(length):
    """A stall's length, as the judge measures it from the beat that went
    unanswered: the block's length, to within two ticks (the look that posts
    the beat and the look that sees it answered)."""
    return length - 2 * TICK, length + 2 * TICK


# --- The launches.

def processes():
    """Every process as `(pid, state, command line)`, as ps lists it."""
    out = subprocess.run(["ps", "-axww", "-o", "pid=,stat=,command="],
                         capture_output=True, text=True, check=False).stdout
    rows = []
    for line in out.splitlines():
        match = re.match(r"^\s*(\d+)\s+(\S+)\s+(.*)$", line)
        if match:
            rows.append((int(match.group(1)), match.group(2), match.group(3)))
    return rows


def owned(data):
    """The live processes of this bundle whose command line carries `data`, a
    launch's own scratch data directory: the browser, its exit watcher and any
    helper that carries the directory. As `(pid, command line)`."""
    return [(pid, command) for pid, state, command in processes()
            if command.startswith(BUNDLE + "/") and data in command and not state.startswith("Z")]


class Launch:
    """One launch of the browser on its own scratch data directory."""

    def __init__(self, work, name, fault, exit_after):
        if fault is not None and not fault_spec_is_readable(fault):
            raise ValueError("%s: %r is not a fault osmena reads" % (name, fault))
        self.name = name
        self.exit_after = exit_after
        self.data = os.path.join(work, name)
        os.makedirs(self.data)
        self.log_path = os.path.join(work, name + ".log")
        env = dict(os.environ)
        # web_page_text is the engine's target for page console text
        # (PAGE_TEXT_TARGET in crates/nautilus-engine/src/lib.rs): named, so
        # the marker's presence on stderr does not depend on the global level.
        env["RUST_LOG"] = "info,nautilus_engine=debug,osmena_shell=debug,web_page_text=info"
        env.pop("OSMENA_TEST_FAULT", None)
        if fault:
            env["OSMENA_TEST_FAULT"] = fault
        self.out = open(self.log_path, "wb")
        # Taken just before the browser is started: `started` for how long the
        # launch has run, `wall_started` to compare with the times of the files.
        self.started = time.monotonic()
        self.wall_started = time.time()
        self.proc = subprocess.Popen(
            [APP, "--data-dir", self.data, "--profile", "diagnostics",
             "--exit-after", str(exit_after), PAGE_WITH_MARKER, DATA_PAGE],
            stdin=subprocess.DEVNULL, stdout=self.out, stderr=subprocess.STDOUT, env=env)
        print("--- %s: pid %d, fault %s, --exit-after %s" % (name, self.proc.pid, fault or "none", exit_after), flush=True)

    def since_start(self):
        return time.monotonic() - self.started

    def directory(self):
        path = os.path.join(self.data, BRAND_DIR, "diagnostics")
        return path if os.path.isdir(path) else None

    def files(self, pattern):
        directory = self.directory()
        return sorted(glob.glob(os.path.join(directory, pattern))) if directory else []

    def wait_for(self, pattern, limit):
        """The first file matching `pattern`, and when it was seen."""
        deadline = time.monotonic() + limit
        while time.monotonic() < deadline:
            found = self.files(pattern)
            if found:
                return found[0], self.since_start()
            time.sleep(0.25)
        return None, None

    def run_log_path(self):
        """This launch's run log: `run-<stamp>-<pid>.log`, named by its pid. Its
        second part, if any, is `run-<stamp>-<pid>-2.log`, which does not match."""
        found = self.files("run-*-%d.log" % self.proc.pid)
        return found[0] if found else None

    def run_log(self):
        path = self.run_log_path()
        return read(path) if path else ""

    def wait(self):
        """The exit status; None when the launch overran its limit and was killed,
        which fails it."""
        limit = max(1.0, self.exit_after + ALLOW - self.since_start())
        try:
            status = self.proc.wait(timeout=limit)
        except subprocess.TimeoutExpired:
            # Not reaped, so the pid is still the browser this launch started.
            self.proc.kill()
            self.proc.wait()
            status = None
        self.out.close()
        return status

    def log(self):
        with open(self.log_path, "r", errors="replace") as text:
            return text.read()

    def judge_common(self, status, panic_expected=False):
        check("%s: exit status 0" % self.name, status == 0,
              "killed as overrun" if status is None else "status %s" % status)
        log = self.log()
        check("%s: the browser's log is not empty" % self.name, bool(log.strip()))
        for marker in MARKERS:
            check("%s: the log has no %r" % (self.name, marker), marker not in log)
        if panic_expected:
            check("%s: stderr has the panic's own message" % self.name, PANICKED in log)
        else:
            check("%s: nothing panicked" % self.name, PANICKED not in log)
        check("%s: the fault was induced by a test hook" % self.name, TEST_HOOK in log,
              "no %r line in the browser's log" % TEST_HOOK)
        run_log = self.run_log()
        check("%s: a run log exists" % self.name, bool(run_log))
        check("%s: the run log ends with the clean-exit mark" % self.name, ends_cleanly(run_log))
        if ends_cleanly(run_log):
            self.judge_page_text(run_log)
        self.judge_addresses()
        check("%s: no post-mortem for a clean exit" % self.name,
              not self.files("run-*-post-mortem.md"))

    def report_paths(self):
        directory = self.directory()
        if not directory:
            return []
        return [p for p in sorted(glob.glob(os.path.join(directory, "*"))) if os.path.isfile(p)]

    def judge_page_text(self, run_log):
        """A launch that ended cleanly: the page's console marker is on stderr
        (so the page loaded and its line reached the browser) and in neither
        the run log nor any file of the diagnostics folder."""
        reports = [(os.path.basename(p), read(p)) for p in self.report_paths()]
        problems = page_text_problems(run_log, self.log(), reports)
        check("%s: a page's console text is on stderr, and in no run log or report" % self.name,
              not problems, "; ".join(problems))
        # --exit-after logs the tabs' titles under the page-text target: on
        # stderr, and not in the run log (judge_addresses checks that).
        problems = titles_line_problems(self.log())
        check("%s: stderr has the titles line, naming the smoke page's title" % self.name,
              not problems, "; ".join(problems))

    def judge_addresses(self):
        """Both start addresses were loaded, reduced in the run log, and neither
        page's marker is in the run log or in any file of the diagnostics folder."""
        problems = address_problems(self.run_log(), [(os.path.basename(p), read(p)) for p in self.report_paths()])
        check("%s: both start addresses are loaded and reduced, and no page's marker is kept" % self.name,
              not problems, "; ".join(problems))

    def reap(self):
        """Ends what this launch left running: its exit watcher, which ends by
        itself once the browser's pipe closes, and any other process that carries
        this launch's data directory. A process still up after WATCHER_GRACE is
        killed, by its pid, only if it is still this launch's."""
        deadline = time.monotonic() + WATCHER_GRACE
        left = owned(self.data)
        while left and time.monotonic() < deadline:
            time.sleep(0.25)
            left = owned(self.data)
        for pid, _command in left:
            # Confirmed again just before the signal: a pid that ended may be reused.
            if any(other == pid for other, _ in owned(self.data)):
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        check("%s: no process of the launch is left running" % self.name, not left,
              "; ".join(command for _, command in left))


# The snapshot's line for the data: tab, `tab <id> <address> (title: <n>
# characters)`: the address as `page_address` reduces it (for a data: address,
# its scheme alone), and the title as its length only.
DATA_TAB_LINE = re.compile(r'^\s*tab \d+ data: \(title: \d+ characters\)\s*$', re.MULTILINE)
# A tab line that quotes anything: a title's text, which no recorded line may hold.
QUOTED_TAB_LINE = re.compile(r'^\s*tab \d+ .*"', re.MULTILINE)
# The titles line on stderr, which names the smoke page's title in quotes.
TITLES_NAME_SMOKE = re.compile(re.escape(TITLES_LINE) + r'.*"' + re.escape(SMOKE_TITLE) + r'"')


def data_tab_problems(report):
    """What is wrong with a saved report's tabs: the data: tab must be recorded
    by its id, its address and its title's length, and no tab line may quote a
    title."""
    problems = []
    if not DATA_TAB_LINE.search(report):
        problems.append("no tab is recorded as the data: page with its title's length (tab <id> data: (title: <n> characters))")
    if QUOTED_TAB_LINE.search(report):
        problems.append("a tab line quotes a title")
    return problems


def titles_line_problems(stderr):
    """What is wrong with a clean launch's stderr for the titles line, or nothing:
    the line is there and names the smoke page's title."""
    if TITLES_NAME_SMOKE.search(stderr):
        return []
    return ["stderr has no titles line naming the smoke page"]


def wedge(work):
    launch = Launch(work, "wedge", "wedge@4,show@8,save@10", 18)
    status = launch.wait()
    launch.judge_common(status)
    launch.reap()
    incidents = incident_lines(launch.run_log(), "input-wedge")
    if check("wedge: the run log has an input-wedge incident", bool(incidents), "none recorded"):
        line = incidents[0]
        at_ms = parse_run_line(line)[0]
        bound = wedge_bound_ms()
        check("wedge: healed within %d ms of the run" % bound,
              at_ms <= bound, "at %d ms: %s" % (at_ms, line))
        check("wedge: the incident is marked healed", "(healed)" in line, line)
        check("wedge: the incident names the button, the side and the view", names_the_wedge(line), line)
        check("wedge: the incident names how the button was found (on a beat or the confirming check)",
              heal_cause(line) is not None, line)
    saved = launch.files("*-requested.md")
    if check("wedge: 'Save report' wrote a requested report", bool(saved)):
        listed = bullets_naming(read(saved[0]), "input-wedge")
        check("wedge: the saved report lists the incident that healed the wedge", bool(listed),
              "no bullet of 'Earlier in this run' names input-wedge")
        check("wedge: the listed incident has its button, side and view",
              any(names_the_wedge(line) for line in listed), "\n".join(listed))
        report = read(saved[0])
        problems = data_tab_problems(report)
        check("wedge: the saved report records the data: tab with a placeholder title and address data:",
              not problems, "; ".join(problems))


def panic(work):
    launch = Launch(work, "panic", "panic@4", 18)
    status = launch.wait()
    lived = launch.since_start()
    launch.judge_common(status, panic_expected=True)
    launch.reap()
    check("panic: the browser went on to its --exit-after", lived >= 17, "it lived %.1f s" % lived)
    reports = launch.files("*-panic.md")
    if check("panic: a panic report was written", bool(reports)):
        problems = panic_report_problems(read(reports[0]))
        check("panic: the report has the backtrace and the phase of the main thread", not problems,
              "; ".join(problems))
    run_log = launch.run_log()
    # The reopening is judged by the run log, never by the screen. The lines
    # that say anything about it are printed for the record.
    for line in run_log.splitlines():
        if "reopen" in line.lower():
            print("panic: " + line)
    check('panic: the run log says the profile "diagnostics" was reopened',
          reopened_line(run_log, "diagnostics"))


def block(work):
    launch = Launch(work, "block", "block:20@4", 36)
    report, _seen = launch.wait_for("*-hang.md", 30)
    status = launch.wait()
    launch.judge_common(status)
    launch.reap()
    hangs = incident_lines(launch.run_log(), "hang")
    if check("block: the run log has the hang's incident", bool(hangs), "none recorded"):
        at_ms = parse_run_line(hangs[0])[0]
        bound = int(hang_first_seen_bound() * 1000)
        ends = int(block_end_earliest() * 1000)
        check("block: the hang report is written before the block can end",
              at_ms <= bound and at_ms < ends,
              "at %d ms, bound %d ms, the block ends no earlier than %d ms" % (at_ms, bound, ends))
    check("block: a hang report is on disk", report is not None)
    if report:
        name = os.path.basename(report)[:-len(".md")]
        samples = launch.files(name + "-sample-*.txt")
        check("block: both samples are on disk by the exit",
              len(samples) == 2 and all(os.path.getsize(path) > 0 for path in samples),
              "%d sample file(s)" % len(samples))
        problems = hang_report_problems(read(report))
        check("block: the report has the phase and both samples' stacks", not problems, "; ".join(problems))


def kill(work):
    launch = Launch(work, "kill", None, 120)
    run_path, _ = launch.wait_for("run-*-%d.log" % launch.proc.pid, 30)
    if not check("kill: the browser started and has a run log", run_path is not None):
        launch.proc.kill()
        launch.wait()
        launch.reap()
        return
    time.sleep(6)
    os.kill(launch.proc.pid, signal.SIGKILL)
    killed = time.monotonic()
    status = launch.wait()
    check("kill: the browser ended by SIGKILL", status == -signal.SIGKILL, "status %s" % status)
    # The watcher waits up to CRASH_FILE_PATIENCE_SECS (10) for a crash file
    # that a kill never leaves, then writes; 30 s is the criterion's limit.
    post_mortem, _ = launch.wait_for("run-*-post-mortem.md", 30)
    took = time.monotonic() - killed
    if check("kill: a post-mortem was written within 30 s", post_mortem is not None):
        print("kill: the post-mortem appeared %.1f s after the kill" % took)
        problems = post_mortem_problems(read(post_mortem), launch.proc.pid)
        check("kill: the post-mortem names the run that died and carries its tail", not problems,
              "; ".join(problems))
    run_log = launch.run_log()
    launch.judge_addresses()
    check("kill: the run log has no clean-exit mark", "# clean exit" not in run_log)
    others = [path for path in launch.files("run-*.log")
              if not path.endswith("-%d.log" % launch.proc.pid)]
    check("kill: the browser was not started again", not others, "other run logs: " + " ".join(others))
    launch.reap()


def stall(work):
    launch = Launch(work, "stall", "block:5@8", 22)
    status = launch.wait()
    launch.judge_common(status)
    launch.reap()
    # Only a stall from the fault's due time on is the induced one: a slow
    # start can stall on its own before it.
    stalls = [line for line in incident_lines(launch.run_log(), "stall")
              if parse_run_line(line)[0] >= STALL_DUE * 1000]
    if check("stall: the run log has a stall incident after the fault was due", bool(stalls),
              "none at or after %d ms" % (STALL_DUE * 1000)):
        line = stalls[0]
        said = stall_said(line)
        if check("stall: the incident gives its length and its phase", said is not None, line):
            low, high = stall_length_bounds(STALL_LENGTH)
            check("stall: the length is the block's, to within two ticks",
                  low <= said[0] <= high, line)
    # The watchdog samples a stall at most once a minute, so a sample left by
    # a stall of the start-up is not the induced stall's: only a file written
    # after the fault was due counts.
    every = launch.files("stall-*-sample.txt")
    samples = [path for path in every if os.path.getmtime(path) >= launch.wall_started + STALL_DUE]
    check("stall: a sample of the threads was written after the fault was due",
          len(samples) >= 1 and all(os.path.getsize(path) > 0 for path in samples),
          "%d of %d sample file(s) written after the fault was due" % (len(samples), len(every)))
    check("stall: it was no hang", not launch.files("*-hang.md"))


MODES = {"wedge": wedge, "panic": panic, "block": block, "kill": kill, "stall": stall}


def holds_hook_marker(chunks):
    """Whether the bytes in `chunks` (an iterable of byte strings, read in order)
    hold HOOK_MARKER, which may straddle two chunks. Pure: nothing is read or run."""
    overlap = len(HOOK_MARKER) - 1
    tail = b""
    for chunk in chunks:
        window = tail + chunk
        if HOOK_MARKER in window:
            return True
        tail = window[-overlap:] if overlap else b""
    return False


def bundle_has_test_hooks(path):
    """Whether the binary carries osmena's test hook (HOOK_MARKER, a string only the
    hooked code holds). Read in chunks; nothing is run."""
    with open(path, "rb") as binary:
        return holds_hook_marker(iter(lambda: binary.read(1 << 20), b""))


def self_test():
    """The pure parts, on sample text in osmena's wording, and the timing. Starts
    nothing and needs no bundle."""
    sample_log = "\n".join([
        "# run 20261203-120420-96603",
        "# brand Nautilus | build local | engine Chromium 156 | system macos 15.5 aarch64 | pid 96603",
        "0000000 shell     Nautilus 0.1.0 started",
        "0004012 incident  input-wedge capture kept Left for the page after the system saw it go up (on the confirming check): released in view 3 (healed) -> 20261203-120416-input-wedge.md",
        "0008000 incident  stall 4.2 s in frame, sample: stall-20261203-120428-sample.txt",
        "0008403 log       DEBUG nautilus_engine::extensions::native extension manager shutting down",
        '0009000 shell     profile "diagnostics" reopened',
        "# clean exit",
    ]) + "\n"
    wedge_line = incident_lines(sample_log, "input-wedge")[0]
    stall_line = incident_lines(sample_log, "stall")[0]

    def expect(name, got, want):
        check("self-test: " + name, got == want, "got %r, want %r" % (got, want))

    # A plain build holds the variable's name (osmena's warn_of_faults_asked), so
    # the name is no marker; the hooked code holds TEST HOOK, which no plain build does.
    expect("a plain build's bytes, with the variable's name, hold no hook",
           holds_hook_marker([b"\x00\x7fELF", b"OSMENA_TEST_FAULT", b"\x00warn"]), False)
    expect("the hooked code's bytes hold the hook",
           holds_hook_marker([b"\x00\x7fELF", b"TEST HOOK: an induced fault", b"\x00"]), True)
    expect("the hook's marker straddling two chunks is found",
           holds_hook_marker([b"junk TEST", b" HOOK: x"]), True)
    expect("nothing holds no hook", holds_hook_marker([]), False)

    expect("the wedge's fault string is read", fault_spec_is_readable("wedge@4,show@8,save@10"), True)
    expect("the panic's is read", fault_spec_is_readable("panic@4"), True)
    expect("the block's is read", fault_spec_is_readable("block:20@4"), True)
    expect("the stall's is read", fault_spec_is_readable("block:5@8"), True)
    expect("an argument on panic is refused", fault_spec_is_readable("panic:1@4"), False)
    expect("a time missing is refused", fault_spec_is_readable("panic"), False)
    expect("a block without its length is refused", fault_spec_is_readable("block@4"), False)
    expect("a name osmena does not read is refused", fault_spec_is_readable("nap@2"), False)
    expect("an empty list is refused", fault_spec_is_readable(" , "), False)

    expect("the header is no event", parse_run_line("# run 20261203-120420-96603"), None)
    expect("the clean-exit mark is no event", parse_run_line("# clean exit"), None)
    expect("a shell line is read", parse_run_line("0000000 shell     Nautilus 0.1.0 started"),
           (0, "shell", "Nautilus 0.1.0 started"))
    expect("a log line is read with its level",
           parse_run_line("0008403 log       DEBUG nautilus_engine::extensions::native extension manager shutting down")[2],
           "DEBUG nautilus_engine::extensions::native extension manager shutting down")
    expect("the wedge's incident is found by its slug", len(incident_lines(sample_log, "input-wedge")), 1)
    expect("a slug is matched whole", incident_lines(sample_log, "input"), [])
    expect("the wedge line names the wedge", names_the_wedge(wedge_line), True)
    expect("a chrome release is not the page's", names_the_wedge(
        "0004012 incident  input-wedge capture kept Left for the chrome after the system saw it go up (on the confirming check): released in the chrome (healed)"), False)
    expect("the heal's cause on the confirming check", heal_cause(wedge_line), "on the confirming check")
    expect("the heal's cause on a beat", heal_cause(wedge_line.replace("on the confirming check", "on a beat")), "on a beat")
    expect("an unknown cause is not a heal's", heal_cause("x after the system saw it go up (later): y"), None)
    expect("the wedge bound is 6 s", wedge_bound_ms(), 6000)
    expect("a heal at 4.2 s is within the bound", 4200 <= wedge_bound_ms(), True)
    expect("a heal at 6.5 s is outside it", 6500 <= wedge_bound_ms(), False)
    expect("the stall's length and phase", stall_said(stall_line), (4.2, "frame"))
    expect("a stall with no length is not one", stall_said("stall in frame"), None)
    low, high = stall_length_bounds(STALL_LENGTH)
    expect("a stall of 4.1 s is the block's", low <= 4.1 <= high, True)
    expect("a stall of 1.0 s is not", low <= 1.0 <= high, False)
    expect("the hang is written before the block can end", hang_first_seen_bound() < block_end_earliest(), True)
    expect("the hang bound is 23 s", hang_first_seen_bound(), 23.0)

    report = "\n".join([
        "# Requested report: x", "", "- Kind: `requested`", "",
        "## Earlier in this run", "",
        "- 0:00:04.2: `input-wedge` capture kept Left for the page after the system saw it go up (on the confirming check): released in view 3 (healed), report `20261203-120416-input-wedge.md`",
        "",
    ])
    expect("the saved report's bullet names the wedge", any(names_the_wedge(line) for line in bullets_naming(report, "input-wedge")), True)
    expect("a bullet of another kind names no wedge", bullets_naming(report, "hang"), [])
    expect("the panic report has both parts", panic_report_problems(
        "Phase of the main thread: pump/apply\n### Backtrace of thread main\n"), [])
    expect("the panic report without a backtrace is refused", len(panic_report_problems("Phase of the main thread: x")), 1)
    expect("the hang report has its phase and both samples", hang_report_problems(
        "It was in the phase `frame` when the stall began\n### The main thread two seconds into the stall (sample 1)\n### The main thread at the hang (sample 2)\n"), [])
    expect("a hang report with one sample is refused", len(hang_report_problems(
        "It was in the phase `frame`\n(sample 1)\n")), 1)
    expect("the reopening is found in the shell's lines", reopened_line(sample_log, "diagnostics"), True)
    expect("another profile's reopening is not this one's", reopened_line(sample_log, "work"), False)
    expect("a clean exit ends the log", ends_cleanly(sample_log), True)
    marked = "0000000 shell x\n" + "".join(
        "%s %s (smoke.html:1)\n" % (PAGE_MARKER, call) for call in PAGE_CALLS)
    expect("a page's error line missing from stderr is a problem",
           len(page_text_problems(sample_log, marked.replace(PAGE_MARKER + " error", "x"), [])), 1)
    expect("a page's error line in the run log is a problem",
           len(page_text_problems(sample_log + PAGE_MARKER + " error\n", marked, [])), 1)
    expect("a data: tab recorded by its title's length is clean",
           data_tab_problems('  tab 2 data: (title: 47 characters)\n'), [])
    expect("a data: tab recorded with a quoted title is two problems: no length, and a quote",
           len(data_tab_problems('  tab 2 "(untitled)" data:\n')), 2)
    expect("a data: tab whose title is its content is a problem (quoted)",
           data_tab_problems('tab 2 "data:text/html,<p>x</p>" data:\n')[1:], ["a tab line quotes a title"])
    expect("a report with no data: tab is a problem",
           data_tab_problems('tab 1 file:///x/smoke.html (title: 19 characters)\n'),
           ["no tab is recorded as the data: page with its title's length (tab <id> data: (title: <n> characters))"])
    expect("a report whose smoke tab quotes its title is a problem",
           data_tab_problems('tab 1 file:///x/smoke.html (title: 19 characters)\n'
                             'tab 2 data: (title: 47 characters)\n'
                             'tab 3 "Nautilus smoke test" file:///x/smoke.html\n'),
           ["a tab line quotes a title"])
    expect("the titles line on stderr naming the smoke page is clean",
           titles_line_problems(
               "0000200 INFO  osmena_shell::shell --exit-after 18.0s: quitting with 2 tab(s)\n"
               "INFO  web_page_text --exit-after: the tabs' titles: \"Nautilus smoke test\", \"data:text/html,<p>x</p>\"\n"),
           [])
    expect("a launch whose stderr has no titles line is a problem",
           titles_line_problems("0000200 INFO  osmena_shell::shell --exit-after 18.0s: quitting\n"),
           ["stderr has no titles line naming the smoke page"])
    expect("a titles line that does not name the smoke page is a problem",
           titles_line_problems("INFO  web_page_text --exit-after: the tabs' titles: \"Other\"\n"),
           ["stderr has no titles line naming the smoke page"])
    expect("the smoke page's title in a run log is a leak",
           marker_leaks("0000300 shell x Nautilus smoke test\n", []), ["the run log"])
    expect("the smoke page's title in a post-mortem is a leak",
           marker_leaks(sample_log, [("post.md", "- Nautilus smoke test")]), ["post.md"])
    expect("the page's marker on stderr only is clean",
           page_text_problems(sample_log, marked, [("run-x.log", sample_log)]), [])
    expect("a page's marker in the run log is a problem",
           len(page_text_problems(sample_log + PAGE_MARKER + "\n", marked, [])), 1)
    expect("a page's marker in a report is a problem",
           page_text_problems(sample_log, marked, [("x-wedge.md", "- " + PAGE_MARKER)]),
           ["the marker is in x-wedge.md"])
    expect("a page that logged nothing is a problem for each of its three lines",
           len(page_text_problems(sample_log, "0000000 shell x\n", [])), len(PAGE_CALLS))
    expect("a post-mortem with no clean exit does not end cleanly",
           ends_cleanly("0000000 shell     x\n# post-mortem noted\n"), False)
    post = "The run `20261203-120420-96603` (pid 96603) ended without a clean exit.\n\n0000000 shell     Nautilus 0.1.0 started\n"
    expect("a post-mortem names its pid and its tail", post_mortem_problems(post, 96603), [])
    expect("a post-mortem for another pid is refused", post_mortem_problems(post, 1), ["no pid 1"])
    expect("the other pid's digits inside a longer number are not its pid",
           post_mortem_problems("(pid 96603)\n0000000 shell     x\n", 1), ["no pid 1"])
    loads = "\n".join([
        "0000100 log       DEBUG nautilus_engine::delegate tab 1: load started at " + PAGE,
        "0000101 log       DEBUG nautilus_engine::delegate tab 2: load started at data:",
    ]) + "\n"
    expect("both start addresses loaded, reduced, and no marker is clean",
           address_problems(sample_log + loads, [("run-x-post-mortem.md", "Earlier: nothing")]), [])
    expect("no load of either start address is two problems",
           len(address_problems(sample_log, [])), 2)
    expect("no load of the data page is a problem",
           len(address_problems(sample_log + loads.replace("data:", "x"), [])), 1)
    expect("no load of the smoke page is a problem",
           len(address_problems(sample_log + loads.replace("load started at " + PAGE, "x"), [])), 1)
    expect("the address marker in the run log is a problem",
           address_problems(sample_log + loads + ADDRESS_MARKER + "=1\n", []), ["a page's marker is in the run log"])
    expect("the data marker in a report is a problem",
           address_problems(sample_log + loads, [("run-x.md", DATA_MARKER)]), ["a page's marker is in run-x.md"])
    expect("the console marker in a kill's post-mortem is a leak",
           marker_leaks(sample_log, [("post.md", "- " + PAGE_MARKER)]), ["post.md"])
    expect("a log and reports with no page's marker leak nothing",
           marker_leaks(sample_log + loads, [("x.md", "x")]), [])
    print("RESULT %s" % ("PASS" if failures == 0 else "FAIL"))
    return 0 if failures == 0 else 1


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        return self_test()
    names = args or list(MODES)
    for name in names:
        if name not in MODES:
            print("usage: run.sh [%s]..." % "|".join(MODES), file=sys.stderr)
            return 2
    if sys.platform != "darwin":
        print("the scripted run is for macOS", file=sys.stderr)
        return 2
    if not os.access(APP, os.X_OK):
        print("no bundle: run cargo xtask bundle-mac --features test-hooks first", file=sys.stderr)
        return 2
    if not bundle_has_test_hooks(APP):
        print("the bundle has no test hooks: build it with cargo xtask bundle-mac --features test-hooks",
              file=sys.stderr)
        return 2

    keep = os.environ.get("DIAGNOSTICS_LOGS")
    if keep:
        os.makedirs(keep, exist_ok=True)
        # Made inside the kept directory, which nothing removes.
        work = os.path.realpath(tempfile.mkdtemp(prefix="run-", dir=keep))
    else:
        work = os.path.realpath(tempfile.mkdtemp(prefix="nautilus-diagnostics."))
    try:
        for name in names:
            MODES[name](work)
    finally:
        if keep:
            print("logs, data and reports kept in " + work)
        else:
            if failures:
                kept = os.path.join(ROOT, "ci", "diagnostics", "out", "failed-" + time.strftime("%Y%m%d-%H%M%S"))
                os.makedirs(kept, exist_ok=True)
                copy_diagnostics(work, kept)
                print("logs and reports kept in " + kept)
            shutil.rmtree(work, ignore_errors=True)
    print("RESULT %s" % ("PASS" if failures == 0 else "FAIL (%d)" % failures))
    return 0 if failures == 0 else 1


def copy_diagnostics(work, kept):
    """What the diagnostics wrote, not Chromium's profile: each launch's
    diagnostics directory and its browser log."""
    for entry in os.listdir(work):
        source = os.path.join(work, entry)
        if os.path.isdir(source):
            directory = os.path.join(source, BRAND_DIR, "diagnostics")
            if os.path.isdir(directory):
                shutil.copytree(directory, os.path.join(kept, entry + "-diagnostics"), dirs_exist_ok=True)
        elif os.path.isfile(source):
            shutil.copy(source, kept)


if __name__ == "__main__":
    sys.exit(main())
