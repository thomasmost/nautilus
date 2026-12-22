#!/usr/bin/env python3
"""Downloads and the tabs they start from, in the real browser (macOS).

    export CEF_PATH=~/.local/share/cef-156
    cargo xtask bundle-mac --features test-hooks
    python3 -I ci/downloads/run.py [blank] [background] [page] [script] [kept]

Serves a page and a slow file (7 s) over http://127.0.0.1 and launches the
bundle, once per mode and all at once, on a scratch --data-dir whose
settings send downloads to a scratch directory:

- `blank`: a click on a link to the file with `target=_blank`. The tab it
  opens must go by itself, and the download go on.
- `background`: a Cmd-click on a link to the file: the same.
- `page`: a second page starts the download, then objects to being left
  (`beforeunload`), and its tab is closed as its x closes it.
- `script`: a second page starts the download and is closed by the page
  that opened it (`window.close()`).
- `kept`: the control: the page downloads the file and stays open.

In each, the file must arrive whole, the profile's `downloads.toml` must say
it is complete, and one tab must be left. In all but `kept` the tab must be
gone while the file is coming, and its browser go once it has come.
KEEP_LOGS=<directory> keeps each launch's log there.

Exit status: 0 good, 1 a check failed, 2 the run could not be made.
"""

import concurrent.futures
import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
APP = os.path.join(ROOT, "target", "release", "Nautilus.app", "Contents", "MacOS", "Nautilus")

CHUNK = 64 * 1024
CHUNKS = 70        # 4.5 MB
PAUSE = 0.1        # 7 s in all
EXIT_AFTER = 20
GRACE = 8          # seconds a launch may outlive that: a quit prompt holds it open
WHOLE = CHUNK * CHUNKS
MODES = ["blank", "background", "page", "script", "kept"]

FIRST = "<title>first</title><a id=blank target=_blank href='/slow.bin?blank'>file</a> " \
        "<a id=background href='/slow.bin?background'>file</a>"
SECOND = "<title>second</title>second"
# From here on the page objects to being left, which must stop nothing: the
# x closes a tab without asking.
OBJECT = "onbeforeunload = e => { e.preventDefault(); return 'x'; }; 0"

failures = 0


# The engine's line for a closed tab whose browser stays (`close_view`).
STAYS = "its browser stays until its download ends"


def check(name, ok, detail=""):
    global failures
    failures += not ok
    print(("PASS " if ok else "FAIL ") + name + (": " + detail if detail else ""), flush=True)


class Handler(http.server.BaseHTTPRequestHandler):
    sent = {}

    def log_message(self, *args):
        pass

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/slow.bin":
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="slow.bin"')
            self.send_header("Content-Length", str(CHUNK * CHUNKS))
            self.end_headers()
            Handler.sent[query] = 0
            try:
                for _ in range(CHUNKS):
                    self.wfile.write(b"x" * CHUNK)
                    self.wfile.flush()
                    Handler.sent[query] += CHUNK
                    time.sleep(PAUSE)
            except OSError as e:
                print("-- server: %s cut off after %d bytes (%s)" % (query, Handler.sent[query], e), flush=True)
            return
        body = {"/first.html": FIRST, "/second.html": SECOND}.get(path)
        self.send_response(200 if body else 404)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write((body or "").encode())


def until(what, ready, timeout=8):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        found = ready()
        if found:
            return found
        time.sleep(0.05)
    raise RuntimeError("%s: not within %d s" % (what, timeout))


class Control:
    """The test control's command directory (NAUTILUS_TEST_CONTROL)."""

    def __init__(self, folder):
        self.folder = folder
        self.sent = 0
        os.makedirs(folder, mode=0o700)

    def send(self, command):
        self.sent += 1
        path = os.path.join(self.folder, "cmd-%d.json" % self.sent)
        with open(path + ".tmp", "w") as f:
            json.dump(command, f)
        os.rename(path + ".tmp", path)
        return 9000 + self.sent

    def ask(self, method, session=None, **params):
        message = {"method": method, "params": params}
        if session:
            message["sessionId"] = session
        wanted = self.send({"devtools": message})

        def answer():
            try:
                with open(os.path.join(self.folder, "devtools.log")) as f:
                    lines = f.read().splitlines()
            except OSError:
                return None
            for line in lines:
                try:
                    found = json.loads(line)
                except ValueError:
                    continue
                if found.get("id") == wanted:
                    return found
            return None

        found = until(method, answer)
        if "result" not in found:
            raise RuntimeError("%s: %r" % (method, found))
        return found["result"]

    def page(self, end):
        """A session on the page whose address ends in `end`."""
        def target():
            for t in self.ask("Target.getTargets")["targetInfos"]:
                if t["type"] == "page" and t["url"].endswith(end):
                    return t["targetId"]
            return None
        return self.ask("Target.attachToTarget", targetId=until(end, target), flatten=True)["sessionId"]

    def do(self, session, script):
        """Run `script` in the page as if the user had just clicked."""
        self.ask("Runtime.evaluate", session, expression=script, userGesture=True)


def act(mode, control):
    first = control.page("/first.html")
    time.sleep(1)
    if mode == "blank":
        control.do(first, "blank.click(); 0")
    elif mode == "background":
        control.do(first, "background.dispatchEvent(new MouseEvent('click', "
                          "{bubbles: true, cancelable: true, metaKey: true})); 0")
    elif mode == "kept":
        control.do(first, "location.href = '/slow.bin?kept'; 0")
    else:
        control.do(first, "window.second = window.open('/second.html'); 0")
        second = control.page("/second.html")
        control.do(second, "location.href = '/slow.bin?%s'; 0" % mode)
        until("the download", lambda: Handler.sent.get(mode, 0) > 10 * CHUNK)
        if mode == "page":
            control.do(second, OBJECT)
            control.send({"close_tab": True})
        else:
            control.do(first, "second.close(); 0")


def run(mode, port, scratch):
    data = os.path.join(scratch, mode)
    saved = os.path.join(scratch, mode + "-saved")
    profile = os.path.join(data, "Nautilus", "profiles", "downloads")
    os.makedirs(profile)
    os.makedirs(saved)
    with open(os.path.join(profile, "settings.toml"), "w") as f:
        f.write('[downloads]\ndirectory = "%s"\nask_where_to_save = false\n' % saved)
    log = os.path.join(scratch, mode + ".log")
    control = Control(os.path.join(scratch, mode + "-control"))
    env = dict(os.environ, NAUTILUS_TEST_CONTROL=control.folder,
               RUST_LOG="info,nautilus_engine=debug,osmena_shell=debug,osmena_shell::repaint=info")

    def text():
        with open(log, errors="replace") as f:
            return f.read()

    trouble = None
    gone_early = False
    with open(log, "wb") as out:
        proc = subprocess.Popen(
            [APP, "--data-dir", data, "--profile", "downloads", "--exit-after", str(EXIT_AFTER),
             "http://127.0.0.1:%d/first.html" % port],
            stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, env=env)
        try:
            try:
                # DevTools messages go through the extension manager's page.
                until("the manager", lambda: "extension manager List answered" in text(), 10)
                act(mode, control)
                if mode != "kept":
                    until("the tab closing", lambda: STAYS in text(), 4)
                    gone_early = Handler.sent.get(mode, 0) < WHOLE
            except RuntimeError as e:
                trouble = str(e)
            status = proc.wait(timeout=EXIT_AFTER + GRACE)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            status = "still running (does it think a download is going?)"
        except BaseException:
            proc.kill()
            raise
    said = text()
    files = {n: os.path.getsize(os.path.join(saved, n)) for n in os.listdir(saved)}
    toml = os.path.join(profile, "downloads.toml")
    listed = ""
    if os.path.exists(toml):
        with open(toml) as f:
            listed = f.read()
    keep = os.environ.get("KEEP_LOGS")
    if keep:
        shutil.copy(log, keep)
    check(mode + ": the steps were made", trouble is None, trouble or "")
    check(mode + ": exit status 0", status == 0, repr(status))
    check(mode + ": no panic", "panicked at" not in said)
    check(mode + ": the server sent it all", Handler.sent.get(mode) == WHOLE, repr(Handler.sent.get(mode)))
    check(mode + ": the file is whole", files == {"slow.bin": WHOLE}, repr(files))
    check(mode + ": the list says complete", 'state = "complete"' in listed)
    check(mode + ": one tab is left", "quitting with 1 tab(s)" in said)
    if mode != "kept":
        check(mode + ": the tab closed while the file was coming", gone_early)
        after = said.partition(STAYS)[2].partition("--exit-after")[0]
        check(mode + ": its browser went once the file had come", "browser closed" in after)


def main():
    modes = sys.argv[1:] or MODES
    if any(m not in MODES for m in modes) or not os.path.exists(APP):
        print("usage: run.py [%s], with the bundle built" % "|".join(MODES))
        return 2
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    scratch = os.path.realpath(tempfile.mkdtemp(prefix="nautilus-downloads-"))
    try:
        # Apart from each other (a data directory each), so all at once.
        with concurrent.futures.ThreadPoolExecutor(len(modes)) as pool:
            port = server.server_address[1]
            for made in [pool.submit(run, mode, port, scratch) for mode in modes]:
                made.result()
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
