#!/usr/bin/env python3
"""The memory and idle-CPU measurement of the real browser (macOS).

    export CEF_PATH=~/.local/share/cef-156
    cargo xtask bundle-mac --features test-hooks
    ci/memory/run.sh [live]

Serves ci/memory/pages over http://127.0.0.1, launches the bundle on a
scratch --data-dir with TABS tabs (the last one shown), and prints each
process kind's footprint (macOS's `footprint`, never RSS) once the pages
have loaded and again after the hidden tabs have been hidden for a while,
then the browser process's CPU time over an idle minute.

Exit status: 0 the run was made and judged good, 1 a check failed, 2 the
run could not be made. Never judge it through a pipe. `--self-test` runs
the parsing with no launch and no bundle.
"""

import http.server
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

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

MODES = ["live"]

failures = 0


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
    print("self-test passed")
    return 0


# --- the launch ------------------------------------------------------------

class Quiet(http.server.SimpleHTTPRequestHandler):
    """Serves page.html for any /<name>.html, so each tab has its own address."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=PAGES, **kwargs)

    def translate_path(self, path):
        name = path.split("?", 1)[0].lstrip("/")
        if os.path.exists(os.path.join(PAGES, name)):
            return os.path.join(PAGES, name)
        return os.path.join(PAGES, "page.html")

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
        full["RUST_LOG"] = "info,nautilus_engine=debug,osmena_shell=debug"
        full.update(env or {})
        self.proc = subprocess.Popen(
            [APP, "--data-dir", self.data, "--profile", "memory",
             "--exit-after", str(exit_after)] + urls,
            stdin=subprocess.DEVNULL, stdout=self.out, stderr=subprocess.STDOUT, env=full)
        self.started = time.monotonic()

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
        """The text of this launch's run log, or ''."""
        folder = os.path.join(self.data, "Nautilus", "diagnostics")
        if not os.path.isdir(folder):
            return ""
        logs = sorted(n for n in os.listdir(folder) if n.startswith("run-") and n.endswith(".log"))
        if not logs:
            return ""
        with open(os.path.join(folder, logs[-1]), "r", errors="replace") as f:
            return f.read()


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
            print("   %s per hidden tab: %s -> %s" % (
                kind, mb(first[kind][1] / hidden), mb(second[kind][1] / hidden)))
    before = cpu_seconds(launch.proc.pid)
    began = time.monotonic()
    launch.until(SETTLE + HIDDEN_FOR + IDLE)
    after = cpu_seconds(launch.proc.pid)
    took = time.monotonic() - began
    if check("live: the browser's CPU time was read", before is not None and after is not None):
        used = after - before
        print("-- idle CPU, browser process: %.2f s over %.0f s (%.1f%% of a core)" % (
            used, took, 100.0 * used / took), flush=True)
    status = launch.wait()
    judge_exit(launch, status, "live")


RUNS = {"live": live}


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
    try:
        for mode in modes:
            print("== %s" % mode, flush=True)
            RUNS[mode](scratch, base)
        if failures:
            kept = os.path.join(OUT, "failed-" + time.strftime("%Y%m%d-%H%M%S"))
            os.makedirs(kept, exist_ok=True)
            for name in os.listdir(scratch):
                if name.endswith(".log"):
                    shutil.copy(os.path.join(scratch, name), kept)
            print("logs kept in " + kept)
    finally:
        server.shutdown()
        shutil.rmtree(scratch, ignore_errors=True)
    print("RESULT PASS" if not failures else "RESULT FAIL (%d)" % failures, flush=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
