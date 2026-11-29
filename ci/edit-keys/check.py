#!/usr/bin/env python3
"""The menu bar's editing commands, as a page gets them (macOS).

    export CEF_PATH=~/.local/share/cef-156
    cargo xtask bundle-mac --features test-hooks
    python3 -I ci/edit-keys/check.py

On macOS the menu bar takes Cmd+Z, Shift+Cmd+Z, Cmd+X, Cmd+C, Cmd+V,
Opt+Shift+Cmd+V (Paste and Match Style) and Cmd+A before the window sees
the key, and the shell hands the engine a page command
(`TabHost::page_command`). A plain Shift+Cmd+V is no key equivalent of the
menu bar's: it reaches the page as the key it is, like any other, and is
not what this checks. Nobody can press a key
here, and no key or pointer event of the system's is made: the test
control's `page_command` (NAUTILUS_TEST_CONTROL, `{"page_command": "undo"}`)
enters the engine where the menu bar's pick does, for the window's active tab,
and `view_focus` says what the shell says when the window has the keyboard,
which a launch that is not the frontmost application never hears.

The browser is started by ci/side-panel/run.sh serve on a scratch data
directory, with no extension, on ci/edit-keys/page.html, which this script
serves from 127.0.0.1 (a port the system picks) with a frame of its own
site and a frame of another (the same server as `localhost`, which
Chromium gives a renderer process of its own). Each document asks this
script for its steps and answers with what its fields saw. Checked:

  plain    a field of the main frame: one undo per command, and the page
           sees the key go down and up, once each (Cmd+Z, then
           Shift+Cmd+Z for the redo); select all, and cut, copy, paste
           and paste as plain text (Opt+Shift+Cmd+V) as one event each
           (the page cancels them: the clipboard is not touched); delete,
           which has no key.
  own      a field that takes Cmd+Z itself: its handler runs once and
           Chromium's own undo does not.
  same     a field in a frame of the page's site: the command reaches it.
  cross    a field in a frame of another site, in another process: the
           command reaches it.
  unfocused  the view told it has no keyboard: the command is carried out
           on the focused frame all the same, with no key.
  the log  the engine's line for a command sent as its key
           (`sent as its key`, a debug line; run.sh serve turns it on)
           is there once per such command and no more: a key Chromium
           offered the menu bar again would come back as a second
           command.

Not checked here: a command from the page's context menu (it needs a
pointer), a side panel's view (the control names tabs only), and the real
key through the real menu bar.

Prints PASS or FAIL per check and exits 1 on any FAIL, 2 when the run could
not be made. Judge it by its exit status, never through a pipe. The browser
ends by itself (--exit-after SECS, default 70); the launch is judged by
run.sh serve as every launch is.
"""
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUN_SH = HERE.parent / "side-panel" / "run.sh"
SECS = int(os.environ.get("SECS", "70"))
# How long a command is given to take effect before the page is asked, and
# how long after that it is asked again: a second undo that came late (the
# key's own command and then the engine's) shows as a difference.
SETTLE = 1.2
AGAIN = 1.0
TEXT = "one two three"


class Steps:
    """The step the page is to do next, and its answers."""

    def __init__(self):
        self.lock = threading.Condition()
        self.step = None
        self.answers = {}
        self.next_id = 0
        self.seen = set()

    def current(self, who):
        with self.lock:
            self.seen.add(who)
            self.lock.notify_all()
            return self.step

    def answer(self, body):
        with self.lock:
            self.answers[body.get("id")] = body.get("result")
            self.lock.notify_all()

    def wait_for_documents(self, timeout):
        with self.lock:
            return self.lock.wait_for(lambda: self.seen >= set(OWNER.values()), timeout)

    def ask(self, to, timeout=10, **step):
        """Have the document `to` do a step, and return its answer."""
        with self.lock:
            self.next_id += 1
            step["id"] = self.next_id
            step["to"] = to
            self.step = step
            if not self.lock.wait_for(lambda: step["id"] in self.answers, timeout):
                raise RuntimeError("the page did not answer %r in %d s" % (step, timeout))
            return self.answers[step["id"]]


STEPS = Steps()
# The document each field is in.
OWNER = {"plain": "page", "own": "page", "same-field": "same", "cross-field": "cross"}
# The other site's address, once the server has its port.
CROSS = [""]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, body, kind):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path, _, query = self.path.partition("?")
        asked = dict(pair.split("=", 1) for pair in query.split("&") if "=" in pair)
        if path == "/step":
            self.send(json.dumps(STEPS.current(asked.get("who"))).encode(), "application/json")
        elif path == "/page.html":
            text = (HERE / "page.html").read_text().replace("CROSS", CROSS[0])
            self.send(text.encode(), "text/html; charset=utf-8")
        elif path == "/frame.html" and asked.get("who") in ("same", "cross"):
            text = (HERE / "frame.html").read_text().replace("WHO", asked["who"])
            self.send(text.encode(), "text/html; charset=utf-8")
        elif path == "/fields.js":
            self.send((HERE / "fields.js").read_bytes(), "text/javascript; charset=utf-8")
        else:
            self.send_error(404)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length) or b"{}")
        if self.path == "/done":
            STEPS.answer(body)
        self.send(b"{}", "application/json")


class Run:
    def __init__(self):
        self.failed = 0
        self.commands = 0
        # The commands sent that the engine is to send on as a key.
        self.keyed = 0
        self.control = Path(tempfile.mkdtemp(prefix="nautilus-edit-keys-ctl-"))
        os.chmod(self.control, 0o700)
        self.log = Path(tempfile.mkdtemp(prefix="nautilus-edit-keys-log-")) / "browser.log"

    def check(self, name, ok, detail=None):
        print(("PASS " if ok else "FAIL ") + name, flush=True)
        if not ok:
            self.failed += 1
            if detail is not None:
                print("     " + detail, flush=True)

    def command(self, body):
        """Write the next cmd-N.json whole, and wait for the engine's line."""
        self.commands += 1
        tmp = self.control / ("cmd-%d.json.tmp" % self.commands)
        tmp.write_text(json.dumps(body))
        tmp.rename(self.control / ("cmd-%d.json" % self.commands))
        marker = "TEST HOOK: command %d:" % self.commands
        deadline = time.time() + 10
        while time.time() < deadline:
            for line in self.log.read_text(errors="replace").splitlines():
                if marker in line:
                    return line[line.index(marker):]
            time.sleep(0.05)
        raise RuntimeError("the engine did not carry out %r in 10 s" % (body,))

    def setup(self, field, select=False):
        """Give `field` its text and the focus: of the page for a frame's
        field first, which only the page can give its frame."""
        owner = OWNER[field]
        if owner != "page":
            STEPS.ask("page", do="focus_frame", frame=owner)
        STEPS.ask(owner, do="setup", field=field, select=select)

    def send(self, command, keyed=True, focused=True):
        """Send a page command; `keyed` when the engine is to send the
        view its key (a command with a key, a view with the keyboard)."""
        if keyed:
            self.keyed += 1
        # The window can lose the keyboard at any moment of a run (the
        # person at the machine clicks elsewhere), and the shell then tells
        # the view so. `focused` is said to the view in the same turn of the
        # engine as the command, so nothing comes between the two.
        line = self.command({"page_command": command, "focused": focused})
        if "carried out" not in line or "not carried out" in line:
            raise RuntimeError("the control did not carry the command out: " + line)

    def read(self, field):
        return STEPS.ask(OWNER[field], do="state")["fields"][field]

    def after(self, field, command, select=False, keyed=True):
        """Set `field` up, send `command`, and read its document twice."""
        self.setup(field, select)
        self.send(command, keyed)
        time.sleep(SETTLE)
        first = STEPS.ask(OWNER[field], do="state")
        time.sleep(AGAIN)
        second = STEPS.ask(OWNER[field], do="state")
        self.check("%s, %s: nothing more happened in the second after" % (field, command),
                   first["fields"] == second["fields"],
                   "then %s, later %s" % (json.dumps(first["fields"][field]), json.dumps(second["fields"][field])))
        return second["fields"][field]

    def expect(self, name, got, **want):
        seen = {key: got[key] for key in want}
        self.check(name, seen == want, "wanted %s, got %s" % (json.dumps(want), json.dumps(seen)))

    def first_command(self, body):
        """The launch's first control command. The engine has no window's
        active tab until the shell has described a strip, which a launch can
        do after the control's first command is read: that one outcome, "no
        tab: no strip described yet", is retried, every 0.25 s for 15 s, and
        then the run fails. Any other outcome, and any later command, is taken
        as the engine said it."""
        deadline = time.time() + 15
        line = self.command(body)
        while "no strip described yet" in line and time.time() < deadline:
            time.sleep(0.25)
            line = self.command(body)
        if "no strip described yet" in line:
            raise RuntimeError("the shell described no strip in 15 s; the control had no tab: " + line)
        return line

    def checks(self):
        focus = self.first_command({"view_focus": True})
        print("NOTE " + focus, flush=True)
        first = STEPS.ask("page", do="state")
        print("NOTE document.hasFocus() with the view focused: %s" % first["hasFocus"], flush=True)

        got = self.after("plain", "undo")
        self.expect("plain, undo: one step is undone, once", got, value="one two", undos=1)
        self.expect("plain, undo: the page sees Cmd+Z go down and up, once each", got,
                    keydowns=["meta+z"], keyups=["meta+z"])

        got = self.after("own", "undo")
        self.expect("own, undo: the page's handler runs once, and the key comes up once", got,
                    own=1, keydowns=["meta+z"], keyups=["meta+z"])
        self.expect("own, undo: Chromium's undo is left out", got, value=TEXT, undos=0)

        for field, where in [("same-field", "same"), ("cross-field", "cross")]:
            got = self.after(field, "undo")
            self.expect("%s, undo: the frame's field is undone, once" % where, got, value="one two", undos=1)
            self.expect("%s, undo: the frame sees Cmd+Z go down and up, once each" % where, got,
                        keydowns=["meta+z"], keyups=["meta+z"])
            # A redo of the undo just made in the frame: no setup in between.
            self.send("redo")
            time.sleep(SETTLE + AGAIN)
            self.expect("%s, redo: the step comes back, once, and the frame sees Shift+Cmd+Z" % where,
                        self.read(field), value=TEXT, redos=1, keydowns=["meta+z", "meta+shift+z"],
                        keyups=["meta+z", "meta+shift+z"])

        got = self.after("plain", "select_all")
        self.expect("plain, select all: everything is selected, the page sees Cmd+A down and up", got,
                    selection=[0, len(TEXT)], keydowns=["meta+a"], keyups=["meta+a"])

        for command, event, key in [
            ("copy", "copy", "meta+c"),
            ("cut", "cut", "meta+x"),
            ("paste", "paste", "meta+v"),
            # The menu bar's Paste and Match Style is Opt+Shift+Cmd+V.
            ("paste_as_plain_text", "paste", "meta+alt+shift+v"),
        ]:
            got = self.after("plain", command, select=True)
            self.expect("plain, %s: one %s event, the page sees %s down and up, once each" % (command, event, key),
                        got, **{event: 1, "keydowns": [key], "keyups": [key], "codes": ["Key" + key[-1].upper()],
                                "value": TEXT})

        got = self.after("plain", "delete", select=True, keyed=False)
        self.expect("plain, delete: the selection goes, with no key", got, value="", keydowns=[], keyups=[])

        # The view without the keyboard: no key can land, so the command
        # is carried out on the focused frame directly.
        for field, where in [("plain", "the page"), ("cross-field", "the other site's frame")]:
            self.setup(field)
            print("NOTE " + self.command({"view_focus": False}), flush=True)
            self.send("undo", keyed=False, focused=False)
            time.sleep(SETTLE + AGAIN)
            self.expect("unfocused, undo in %s: one step is undone, once, with no key" % where,
                        self.read(field), value="one two", undos=1, keydowns=[], keyups=[])
            print("NOTE " + self.command({"view_focus": True}), flush=True)


def main():
    if not RUN_SH.exists():
        print("no %s" % RUN_SH, file=sys.stderr)
        return 2
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]
    CROSS[0] = "http://localhost:%d" % port
    run = Run()
    env = dict(os.environ, CONTROL=str(run.control), LOAD="0", SECS=str(SECS), PROFILE="edit-keys",
               URLS="http://127.0.0.1:%d/page.html" % port)
    env.pop("DATA_DIR", None)
    with open(run.log, "wb") as log:
        proc = subprocess.Popen([str(RUN_SH), "serve"], env=env, stdout=log, stderr=subprocess.STDOUT)
    started = time.time()
    broken = None
    try:
        if not STEPS.wait_for_documents(30):
            raise RuntimeError("the page and its two frames did not all load in 30 s: %s" % sorted(STEPS.seen))
        run.checks()
    except RuntimeError as error:
        broken = str(error)
    took = time.time() - started
    # The browser ends by itself at --exit-after; run.sh serve judges it.
    try:
        status = proc.wait(timeout=SECS + 150)
    except subprocess.TimeoutExpired:
        status = None
    server.shutdown()
    text = run.log.read_text(errors="replace")
    if broken:
        print("FAIL the run: " + broken, flush=True)
        run.failed += 1
    # A key the engine sent that came back as a second command (Chromium
    # offering it to the menu bar, C7) would be sent as a key again.
    sent = sum(1 for line in text.splitlines() if "sent as its key" in line)
    if not broken:
        run.check("the log: %d commands were sent as their keys, once each" % run.keyed, sent == run.keyed,
                  "%d lines say `sent as its key`" % sent)
    run.check("the checks ended before the browser did (%d s of %d)" % (took, SECS), took < SECS)
    run.check("the launch passed (run.sh serve exited %s)" % status, status == 0,
              "; ".join(line for line in text.splitlines() if "FAIL serve:" in line))
    print("the browser's log: %s" % run.log, flush=True)
    print("RESULT %s" % ("FAIL (%d)" % run.failed if run.failed else "PASS"), flush=True)
    return 1 if run.failed else 0


if __name__ == "__main__":
    sys.exit(main())
