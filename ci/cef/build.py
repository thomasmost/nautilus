#!/usr/bin/env python3
"""Build CEF as ci/cef/pin.toml says, one step at a time.

  python3 -I ci/cef/build.py stage   --target T --work DIR --stop-at EPOCH
  python3 -I ci/cef/build.py sync    --target T --work DIR
  python3 -I ci/cef/build.py build   --target T --work DIR [--stop-at EPOCH]
  python3 -I ci/cef/build.py distrib --target T --work DIR
  python3 -I ci/cef/build.py verify  --target T --work DIR
  python3 -I ci/cef/build.py name    --target T          (the stock archive's name)
  python3 -I ci/cef/build.py tag                          (the CEF release's tag)
  python3 -I ci/cef/build.py --self-test

T is macos-arm64, macos-x64 or windows-x64. DIR is the build tree: a
short path with no spaces and about 150 GB free.

`stage` runs whatever comes next (sync, then build, then distrib and
verify) and stops the build cleanly at EPOCH (seconds), so a CI job can
save the tree and a later job go on. It appends `status=running` or
`status=done` to $GITHUB_OUTPUT when that is set.

Exit status: 0 done; 1 a step or a check failed; 2 the run could not be
made; 3 the time was spent with work left (`build` and `stage`).

What `verify` leaves in DIR/publish/ is what a release holds: the
archive under its plain name, the target's args.gn, and the ffmpeg
revision that was compiled.
"""

import collections
import hashlib
import io
import os
import pathlib
import re
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.parse
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
PIN_PATH = HERE / "pin.toml"
PATCH_DIR = HERE / "patches"
STOCK_CDN = "https://cef-builds.spotifycdn.com/"
AUTOMATE_URL = (
    "https://raw.githubusercontent.com/chromiumembedded/cef/{commit}/tools/automate/automate-git.py"
)

# What differs by target. `platform` is make_distrib.py's name for it;
# `cross` is the variable that lets a host generate the other CPU.
TARGETS = {
    "macos-arm64": {
        "platform": "macosarm64",
        "arch_flag": "--arm64-build",
        "out": "Release_GN_arm64",
        "cross": "CEF_ENABLE_ARM64",
        "ninja": ["cefclient"],
    },
    "macos-x64": {
        "platform": "macosx64",
        "arch_flag": "--x64-build",
        "out": "Release_GN_x64",
        "cross": "CEF_ENABLE_AMD64",
        "ninja": ["cefclient"],
    },
    "windows-x64": {
        "platform": "windows64",
        "arch_flag": "--x64-build",
        "out": "Release_GN_x64",
        "cross": "CEF_ENABLE_AMD64",
        "ninja": ["cefclient", "bootstrap", "bootstrapc"],
    },
}

# The parts of a distribution the Rust bindings were generated from or
# compile: they must be the stock distribution's, byte for byte.
SAME_AS_STOCK = ("include/", "libcef_dll/", "cmake/", "CMakeLists.txt")

# The build year. CEF's generators write datetime.now().year into the first
# line of the files they make, in one of the two shapes COPYRIGHT_LINE
# names, and into the one COPYRIGHT_YEAR line of YEAR_FILE. Those year
# fields are compared as "<year>" (normal_form), and only where
# tree_differences accepts them (years_pass); every other byte of every
# tracked file is compared exactly.
COPYRIGHT_LINE = re.compile(
    rb"// Copyright \(c\) ([0-9]{4}) (?:Marshall A\. Greenblatt\. All rights reserved\."
    rb"|The Chromium Embedded Framework Authors\. All rights)\r?"
)
YEAR_FILE = "include/cef_version.h"
YEAR_LINE = re.compile(rb"^(#define COPYRIGHT_YEAR )([0-9]+)(\r?)$", re.M)
# What a tracked file is compared by: its bytes (raw), the same bytes with
# its build-year fields as "<year>" (form), and those years (line1, define).
Tracked = collections.namedtuple("Tracked", "raw form line1 define")

# How long ninja's group may take to stop after SIGTERM before SIGKILL.
STOP_GRACE = 30

PIN_KEYS = {
    "cef_version": str,
    "cef_commit": str,
    "branch": int,
    "chromium": str,
    "automate_git_blob": str,
    "recipe": int,
    "gn_defines": str,
    "patches": list,
}


class Failed(Exception):
    """A step or a check failed; the message says what."""


# --- pure -------------------------------------------------------------


def parse_pin(text):
    pin = tomllib.loads(text)
    for key, kind in PIN_KEYS.items():
        if key not in pin:
            raise Failed(f"pin.toml has no {key}")
        if not isinstance(pin[key], kind) or isinstance(pin[key], bool):
            raise Failed(f"pin.toml: {key} must be {kind.__name__}")
    if not re.fullmatch(r"[0-9a-f]{40}", pin["cef_commit"]):
        raise Failed("pin.toml: cef_commit must be a full commit id")
    if not re.fullmatch(r"[0-9a-f]{40}", pin["automate_git_blob"]):
        raise Failed("pin.toml: automate_git_blob must be a full blob id")
    if pin["recipe"] < 1:
        raise Failed("pin.toml: recipe starts at 1")
    for patch in pin["patches"]:
        if not isinstance(patch, str) or "/" in patch or "\\" in patch or patch.startswith("."):
            raise Failed(f"pin.toml: a patch is a file name under ci/cef/patches: {patch!r}")
    return pin


def release_tag(pin):
    return f"cef-{pin['cef_version']}-r{pin['recipe']}"


def stock_archive_name(pin, target):
    return (
        f"cef_binary_{pin['cef_version']}+g{pin['cef_commit'][:7]}"
        f"+chromium-{pin['chromium']}_{TARGETS[target]['platform']}_minimal.tar.bz2"
    )


def plain_archive_name(target):
    return f"cef-{target}.tar.bz2"


def git_blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def gn_args(text):
    """args.gn as a dict of name -> value, quotes taken off."""
    args = {}
    for line in text.splitlines():
        line = line.split("#", 1)[0].strip()
        if "=" not in line:
            continue
        name, value = (part.strip() for part in line.split("=", 1))
        args[name] = value.strip('"')
    return args


def codec_args_problems(text):
    args = gn_args(text)
    problems = []
    if args.get("proprietary_codecs") != "true":
        problems.append("args.gn does not set proprietary_codecs = true")
    if args.get("ffmpeg_branding") != "Chrome":
        problems.append('args.gn does not set ffmpeg_branding = "Chrome"')
    if args.get("is_official_build") != "true":
        problems.append("args.gn does not set is_official_build = true")
    return problems


def decoder_problems(ninja_text):
    """Whether ffmpeg's ninja files compile the two decoders."""
    problems = []
    if "libavcodec/h264dec." not in ninja_text:
        problems.append("ffmpeg's ninja files do not compile libavcodec/h264dec.c")
    if not re.search(r"libavcodec/(aac/)?aacdec", ninja_text):
        problems.append("ffmpeg's ninja files do not compile the AAC decoder")
    return problems


def strip_top(member_name):
    """A tar member's path below the archive's one top directory."""
    parts = member_name.split("/", 1)
    return parts[1] if len(parts) == 2 else ""


def tracked(path):
    return any(path == prefix or path.startswith(prefix) for prefix in SAME_AS_STOCK)


def normal_form(path, data):
    """A tracked file's bytes with its build-year fields as "<year>", and the years found.

    The first line is replaced when it is one of CEF's copyright shapes, as
    a whole line (COPYRIGHT_LINE). YEAR_FILE's COPYRIGHT_YEAR line is
    replaced when the file has exactly one. Returns (bytes, the first line's
    year or None, the COPYRIGHT_YEAR or None). Nothing else is changed.
    """
    end = data.find(b"\n")
    first = data if end < 0 else data[:end]
    line1 = None
    match = COPYRIGHT_LINE.fullmatch(first)
    if match:
        line1 = match.group(1).decode("ascii")
        first = first[: match.start(1)] + b"<year>" + first[match.end(1) :]
    normal = first if end < 0 else first + data[end:]
    define = None
    if path == YEAR_FILE:
        found = list(YEAR_LINE.finditer(normal))
        if len(found) == 1:
            define = found[0].group(2).decode("ascii")
            normal = YEAR_LINE.sub(rb"\g<1><year>\g<3>", normal)
    return normal, line1, define


def tracked_record(path, data):
    normal, line1, define = normal_form(path, data)
    return Tracked(hashlib.sha256(data).hexdigest(), hashlib.sha256(normal).hexdigest(), line1, define)


def build_year_anchor(records):
    """The COPYRIGHT_YEAR that a tree's own version header names, or None."""
    header = records.get(YEAR_FILE)
    if header is None or header.define is None:
        return None
    return int(header.define)


def in_build_window(year, anchor):
    """Whether a tree's generators can have written this first-line year.

    That is the tree's own build year, or the year before or after it, for
    a build that crossed New Year between the version header's making and
    another file's, in either order. Any other year is a static copyright
    year of a file CEF did not write this build. A tree with no anchor (no
    version header, or not exactly one COPYRIGHT_YEAR in it) has no window.
    """
    return anchor is not None and int(year) in (anchor - 1, anchor, anchor + 1)


def years_pass(ours, theirs, ours_anchor, theirs_anchor):
    """Whether two records that differ only in their build-year fields may pass.

    The same fields must be present on both sides. A first-line year may
    differ only when each side's is in its tree's window; a COPYRIGHT_YEAR is
    the tree's own year by construction.
    """
    if (ours.line1 is None) != (theirs.line1 is None):
        return False
    if (ours.define is None) != (theirs.define is None):
        return False
    if ours.line1 is not None and ours.line1 != theirs.line1:
        return in_build_window(ours.line1, ours_anchor) and in_build_window(theirs.line1, theirs_anchor)
    return True


def years_of(record):
    return tuple(year for year in (record.line1, record.define) if year is not None)


def tree_differences(ours, stock, ours_anchor=None, stock_anchor=None):
    """(problems, excepted) for two dicts of path -> Tracked, over the tracked files.

    A file that differs in its raw bytes is accepted only when its normal
    forms are equal, so no byte other than a build-year field differs, and
    years_pass holds for its years. Such a file is in `excepted` as (path,
    our years, the stock's years). Every other difference is a problem.
    """
    problems, excepted = [], []
    for path in sorted(set(ours) | set(stock)):
        if path not in ours:
            problems.append(f"missing: {path}")
        elif path not in stock:
            problems.append(f"not in the stock distribution: {path}")
        elif ours[path].raw == stock[path].raw:
            continue
        elif ours[path].form == stock[path].form and years_pass(ours[path], stock[path], ours_anchor, stock_anchor):
            excepted.append((path, years_of(ours[path]), years_of(stock[path])))
        else:
            problems.append(f"differs from the stock distribution: {path}")
    return problems, excepted


def year_summary(excepted):
    """The one log line verify writes when the build-year exception was used, else None."""
    if not excepted:
        return None
    ours = sorted({year for _, years, _ in excepted for year in years})
    theirs = sorted({year for _, _, years in excepted for year in years})
    return (
        f"COPYRIGHT_YEAR exception used for {len(excepted)} file(s): ours {', '.join(ours)}, "
        f"stock {', '.join(theirs)}; compared without their build year"
    )


def sha1_problem(actual, sidecar):
    """None when the CDN's .sha1 text names the archive's SHA-1; else why not."""
    words = sidecar.split()
    if not words or not re.fullmatch(r"[0-9a-f]{40}", words[0].lower()):
        return "the .sha1 file names no SHA-1 digest"
    if words[0].lower() != actual:
        return f"has SHA-1 {actual}, but the CDN's .sha1 names {words[0].lower()}"
    return None


def top_directory_problem(member_names, archive_name):
    want = archive_name.removesuffix(".tar.bz2")
    tops = {name.split("/", 1)[0] for name in member_names}
    if tops != {want}:
        return f"the archive's top directory is {sorted(tops)}, not {want}"
    return None


def next_step(done):
    """What `stage` does next, given the steps already marked done."""
    for step in ("sync", "build", "distrib", "verify"):
        if step not in done:
            return step
    return None


def seconds_left(stop_at, now):
    return None if stop_at is None else max(0, int(stop_at - now))


# --- doing ------------------------------------------------------------


def log(message):
    print(f"[cef] {message}", flush=True)


def run(command, cwd=None, env=None):
    log("$ " + " ".join(shlex.quote(str(part)) for part in command))
    result = subprocess.run([str(part) for part in command], cwd=cwd, env=env)
    if result.returncode != 0:
        raise Failed(f"{command[0]} exited with {result.returncode}")


def load_pin():
    return parse_pin(PIN_PATH.read_text(encoding="utf-8"))


def state_dir(work):
    path = work / ".state"
    path.mkdir(parents=True, exist_ok=True)
    return path


def done_steps(work):
    return {path.name for path in state_dir(work).iterdir()}


def mark(work, step):
    (state_dir(work) / step).write_text(time.strftime("%Y-%m-%dT%H:%M:%SZ\n", time.gmtime()))


def build_env(pin, target, work):
    env = dict(os.environ)
    spec = TARGETS[target]
    env["GN_DEFINES"] = pin["gn_defines"]
    env["GN_OUT_CONFIGS"] = spec["out"]
    env[spec["cross"]] = "1"
    env["CEF_ARCHIVE_FORMAT"] = "tar.bz2"
    env["DEPOT_TOOLS_UPDATE"] = "0"
    if os.name == "nt":
        env["DEPOT_TOOLS_WIN_TOOLCHAIN"] = "0"
        env.setdefault("GYP_MSVS_VERSION", "2022")
    depot = str(work / "depot_tools")
    env["PATH"] = depot + os.pathsep + env.get("PATH", "")
    return env


def src(work):
    return work / "chromium" / "src"


def remove_tree(path):
    """rmtree that also clears the read-only files git leaves on Windows."""

    def clear(function, name, _):
        os.chmod(name, stat.S_IWRITE)
        function(name)

    if sys.version_info >= (3, 12):
        shutil.rmtree(path, onexc=clear)
    else:
        shutil.rmtree(path, onerror=clear)


def step_sync(pin, target, work):
    work.mkdir(parents=True, exist_ok=True)
    if "sync" not in done_steps(work) and (work / "chromium").exists():
        # automate-git skips its gclient sync and hooks when chromium/src
        # exists, so a tree a failed sync left half done would be built as
        # it is. A sync that is not marked done starts afresh.
        log(f"sync was not finished: removing {work / 'chromium'} so that automate-git syncs afresh")
        remove_tree(work / "chromium")
    url = AUTOMATE_URL.format(commit=pin["cef_commit"])
    log(f"fetching {url}")
    with urllib.request.urlopen(url, timeout=120) as response:
        script = response.read()
    blob = git_blob_id(script)
    if blob != pin["automate_git_blob"]:
        raise Failed(f"automate-git.py is blob {blob}, the pin says {pin['automate_git_blob']}")
    automate = work / "automate-git.py"
    automate.write_bytes(script)
    env = build_env(pin, target, work)
    run(
        [
            sys.executable,
            automate,
            f"--download-dir={work}",
            f"--branch={pin['branch']}",
            f"--checkout={pin['cef_commit']}",
            "--no-chromium-history",
            "--with-pgo-profiles",
            "--force-config",
            TARGETS[target]["arch_flag"],
            "--no-debug-build",
            "--no-build",
            "--no-distrib",
        ],
        env=env,
    )
    for patch in pin["patches"]:
        path = PATCH_DIR / patch
        if not path.is_file():
            raise Failed(f"no such patch: {path}")
        run(["git", "apply", "--check", path], cwd=src(work))
        run(["git", "apply", path], cwd=src(work))
        log(f"applied {patch}")
    # --no-build skipped CEF's own configure step: its patches, args.gn, gn gen.
    run([sys.executable, "tools/gclient_hook.py"], cwd=src(work) / "cef", env=env)
    revision = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=src(work) / "third_party" / "ffmpeg",
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    (work / "ffmpeg-revision.txt").write_text(revision + "\n")
    log(f"ffmpeg is at {revision}")
    # gn has generated the output directory by now (the build step needs its
    # args.gn), so the codec checks can run here instead of hours later.
    problems = codec_checks(target, work)
    for problem in problems:
        log(f"FAIL {problem}")
    if problems:
        raise Failed(f"{len(problems)} codec check(s) failed after the sync")
    log("the generated build files set both codecs and compile both decoders")


def ninja_path(work):
    name = "ninja.exe" if os.name == "nt" else "ninja"
    return src(work) / "third_party" / "ninja" / name


def signal_group(group, sig):
    try:
        os.killpg(group, sig)
    except ProcessLookupError:
        pass


def group_alive(group):
    """Whether any process is left in the group (ninja's children included)."""
    try:
        os.killpg(group, 0)
    except ProcessLookupError:
        return False
    return True


def stop_tree(process, grace=STOP_GRACE):
    """End ninja and every process it started, so the tree can be saved.

    The group (ninja was started in its own session, so its id is the
    group's) gets SIGTERM, then up to `grace` seconds to be gone, then
    SIGKILL. The leader alone is not enough: its children keep running.
    """
    if os.name == "nt":
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(process.pid)], check=False)
        try:
            process.wait(timeout=grace)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        return
    group = process.pid
    log(f"stopping ninja's process group {group}: SIGTERM, then SIGKILL after {grace} s")
    signal_group(group, signal.SIGTERM)
    deadline = time.monotonic() + grace
    while time.monotonic() < deadline and (process.poll() is None or group_alive(group)):
        time.sleep(0.1)
    if process.poll() is None or group_alive(group):
        log(f"process group {group} is still running after {grace} s: SIGKILL")
        signal_group(group, signal.SIGKILL)
    process.wait()


def step_build(pin, target, work, stop_at):
    """True when ninja finished; False when the time ran out first."""
    spec = TARGETS[target]
    out = src(work) / "out" / spec["out"]
    if not (out / "args.gn").is_file():
        raise Failed(f"{out} has no args.gn: sync did not finish")
    command = [str(ninja_path(work)), "-C", str(out), "-j", str(os.cpu_count() or 2), *spec["ninja"]]
    log("$ " + " ".join(command))
    kwargs = {"cwd": src(work), "env": build_env(pin, target, work)}
    if os.name == "nt":
        kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
    else:
        kwargs["start_new_session"] = True
    process = subprocess.Popen(command, **kwargs)
    while True:
        left = seconds_left(stop_at, time.time())
        try:
            code = process.wait(timeout=30 if left is None else min(30, max(1, left)))
        except subprocess.TimeoutExpired:
            if left == 0:
                log("the time for this stage is spent: stopping ninja")
                stop_tree(process)
                return False
            continue
        if code != 0:
            raise Failed(f"ninja exited with {code}")
        return True


def step_distrib(pin, target, work):
    spec = TARGETS[target]
    output = src(work) / "cef" / "binary_distrib"
    if output.exists():
        shutil.rmtree(output)
    run(
        [
            sys.executable,
            "make_distrib.py",
            f"--output-dir={output}",
            "--ninja-build",
            spec["arch_flag"],
            "--minimal",
            "--no-symbols",
            "--no-docs",
            "--allow-partial",
        ],
        cwd=src(work) / "cef" / "tools",
        env=build_env(pin, target, work),
    )


def tracked_hashes(archive):
    """(path -> Tracked for the tracked files, member names) of a distribution archive."""
    records, names = {}, []
    with tarfile.open(archive, "r:bz2") as tar:
        for member in tar:
            names.append(member.name)
            path = strip_top(member.name)
            if member.isfile() and tracked(path):
                records[path] = tracked_record(path, tar.extractfile(member).read())
    return records, names


def file_sha1(path):
    digest = hashlib.sha1()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def codec_checks(target, work):
    """Problems with the codecs, as the generated build files say: args.gn and ffmpeg's ninja files.

    Both exist once gn has generated the output directory, so this runs at
    the end of sync and again in verify.
    """
    out = src(work) / "out" / TARGETS[target]["out"]
    args_gn = out / "args.gn"
    if not args_gn.is_file():
        raise Failed(f"{args_gn} does not exist: gn has not generated the output directory")
    problems = codec_args_problems(args_gn.read_text(encoding="utf-8"))
    ffmpeg_obj = out / "obj" / "third_party" / "ffmpeg"
    ninja_text = "".join(p.read_text(encoding="utf-8", errors="replace") for p in ffmpeg_obj.glob("*.ninja"))
    if not ninja_text:
        problems.append(f"no ninja files under {ffmpeg_obj}")
    else:
        problems += decoder_problems(ninja_text)
    return problems


def step_verify(pin, target, work):
    name = stock_archive_name(pin, target)
    archive = src(work) / "cef" / "binary_distrib" / name
    if not archive.is_file():
        found = sorted(p.name for p in archive.parent.glob("*.tar.bz2"))
        raise Failed(f"make_distrib.py did not write {name}; it wrote {found}")
    problems = codec_checks(target, work)

    args_gn = src(work) / "out" / TARGETS[target]["out"] / "args.gn"
    stock = work / "stock" / name
    stock.parent.mkdir(parents=True, exist_ok=True)
    url = STOCK_CDN + urllib.parse.quote(name)
    if not stock.is_file():
        log(f"fetching the stock distribution {url}")
        urllib.request.urlretrieve(url, stock)
    # The archive is checked against the CDN's own digest before anything
    # is compared with it; a copy that does not match is removed.
    try:
        with urllib.request.urlopen(url + ".sha1", timeout=120) as response:
            sidecar = response.read().decode("utf-8", errors="replace")
    except OSError as error:
        raise Failed(f"could not fetch {url}.sha1: {error}") from error
    sha1_bad = sha1_problem(file_sha1(stock), sidecar)
    if sha1_bad:
        stock.unlink()
        raise Failed(f"the stock distribution {sha1_bad}; the copy is removed")
    log("the stock distribution's SHA-1 is the CDN's")
    ours, our_names = tracked_hashes(archive)
    theirs, _ = tracked_hashes(stock)
    top = top_directory_problem(our_names, name)
    if top:
        problems.append(top)
    if not theirs:
        problems.append("the stock distribution has none of the files to compare")
    differences, excepted = tree_differences(ours, theirs, build_year_anchor(ours), build_year_anchor(theirs))
    problems += differences
    note = year_summary(excepted)
    if note:
        log(note)

    for problem in problems:
        log(f"FAIL {problem}")
    if problems:
        raise Failed(f"{len(problems)} check(s) failed; nothing is published")
    log(f"PASS {name}: the stock name, {len(ours)} files as the stock distribution has them, both decoders compiled")

    publish = work / "publish"
    publish.mkdir(exist_ok=True)
    shutil.copyfile(archive, publish / plain_archive_name(target))
    shutil.copyfile(args_gn, publish / f"args-{target}.gn")
    shutil.copyfile(work / "ffmpeg-revision.txt", publish / f"ffmpeg-revision-{target}.txt")


def report(status):
    log(f"status={status}")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(f"status={status}\n")


def step_stage(pin, target, work, stop_at):
    while True:
        step = next_step(done_steps(work))
        if step is None:
            report("done")
            return 0
        log(f"next: {step}")
        if step == "sync":
            step_sync(pin, target, work)
        elif step == "build":
            if not step_build(pin, target, work, stop_at):
                report("running")
                return 3
        elif step == "distrib":
            step_distrib(pin, target, work)
        elif step == "verify":
            step_verify(pin, target, work)
        mark(work, step)
        # Whatever follows a finished step must fit: start nothing long late.
        left = seconds_left(stop_at, time.time())
        if left is not None and left < 15 * 60 and next_step(done_steps(work)) is not None:
            log("under fifteen minutes left: the next step waits for the next stage")
            report("running")
            return 3


# --- self-test --------------------------------------------------------

FAILS = 0


def check(name, ok, detail=""):
    global FAILS
    print(("PASS " if ok else "FAIL ") + name + (f": {detail}" if detail and not ok else ""))
    if not ok:
        FAILS += 1


GREENBLATT = b"// Copyright (c) %b Marshall A. Greenblatt. All rights reserved.\n"
CEF_AUTHORS = b"// Copyright (c) %b The Chromium Embedded Framework Authors. All rights\n// reserved.\n"


def header_file(year, extra=b"x"):
    """include/cef_version.h's shape: the Greenblatt copyright on line 1, then COPYRIGHT_YEAR."""
    return GREENBLATT % year + b"#define CEF_VERSION_MAJOR 156\n#define COPYRIGHT_YEAR " + year + b"\n" + extra + b"\n"


def judged(path, ours_data, stock_data, ours_year=b"2027", stock_year=b"2026"):
    """tree_differences of one file, each tree with its own version header for the year window."""
    ours = {YEAR_FILE: tracked_record(YEAR_FILE, header_file(ours_year)), path: tracked_record(path, ours_data)}
    stock = {YEAR_FILE: tracked_record(YEAR_FILE, header_file(stock_year)), path: tracked_record(path, stock_data)}
    return tree_differences(ours, stock, build_year_anchor(ours), build_year_anchor(stock))


def archive_of(path, members):
    with tarfile.open(path, "w:bz2") as tar:
        for member_name, data in members:
            info = tarfile.TarInfo(member_name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return path


def year_checks():
    """The build-year rule: the version header, a translator file, and what must still differ."""
    problems, excepted = judged(YEAR_FILE, header_file(b"2027"), header_file(b"2026"))
    check("the version header differing only in its years passes", problems == [], f"problems {problems}")
    check(
        "the version header's years are its first line's and COPYRIGHT_YEAR",
        [years for path, *years in excepted if path == YEAR_FILE] == [[("2027", "2027"), ("2026", "2026")]],
        f"excepted {excepted}",
    )
    check(
        "the version header with another line changed still differs",
        judged(YEAR_FILE, header_file(b"2027", b"changed"), header_file(b"2026"))[0] == [f"differs from the stock distribution: {YEAR_FILE}"],
        "not named",
    )
    check(
        "a translator's file differing only in its first line's year passes",
        judged("libcef_dll/cpptoc/x_cpptoc.cc", CEF_AUTHORS % b"2027" + b"body\n", CEF_AUTHORS % b"2026" + b"body\n")[0] == [],
        "named",
    )
    check(
        "a translator's file differing in its name, not its year, is named",
        judged("libcef_dll/x.cc", CEF_AUTHORS % b"2027" + b"b\n", GREENBLATT % b"2026" + b"b\n")[0]
        == ["differs from the stock distribution: libcef_dll/x.cc"],
        "not named",
    )
    check(
        "a copyright line that is not the first line, differing in its year, is named",
        judged("include/x.h", GREENBLATT % b"2026" + b"// Copyright (c) 2027 Marshall A. Greenblatt. All rights reserved.\n",
               GREENBLATT % b"2026" + b"// Copyright (c) 2026 Marshall A. Greenblatt. All rights reserved.\n")[0]
        == ["differs from the stock distribution: include/x.h"],
        "not named",
    )
    check(
        "a year in a file whose first line is no copyright shape is named",
        judged("include/x.h", b"// Notice 2027\nb\n", b"// Notice 2026\nb\n")[0] == ["differs from the stock distribution: include/x.h"],
        "not named",
    )
    check(
        "a first-line year outside the tree's window is compared as it is",
        judged("include/x.h", GREENBLATT % b"2009" + b"b\n", GREENBLATT % b"2026" + b"b\n")[0]
        == ["differs from the stock distribution: include/x.h"],
        "not named",
    )
    check(
        "a first-line year one after the tree's COPYRIGHT_YEAR passes",
        judged("libcef_dll/x.cc", CEF_AUTHORS % b"2028" + b"b\n", CEF_AUTHORS % b"2026" + b"b\n")[0] == [],
        "named",
    )
    check(
        "a first-line year two after the tree's COPYRIGHT_YEAR is named",
        judged("libcef_dll/x.cc", CEF_AUTHORS % b"2029" + b"b\n", CEF_AUTHORS % b"2026" + b"b\n")[0]
        == ["differs from the stock distribution: libcef_dll/x.cc"],
        "not named",
    )
    check(
        "a first line with the text <year> where the stock has a year is named",
        judged("include/x.h", GREENBLATT % b"<year>" + b"b\n", GREENBLATT % b"2026" + b"b\n")[0]
        == ["differs from the stock distribution: include/x.h"],
        "not named",
    )
    literal = {YEAR_FILE: tracked_record(YEAR_FILE, GREENBLATT % b"2026" + b"#define COPYRIGHT_YEAR <year>\nx\n")}
    plain = {YEAR_FILE: tracked_record(YEAR_FILE, GREENBLATT % b"2026" + b"#define COPYRIGHT_YEAR 2026\nx\n")}
    check(
        "a COPYRIGHT_YEAR with the text <year> where the stock has a year is named",
        tree_differences(literal, plain, build_year_anchor(literal), build_year_anchor(plain))[0]
        == [f"differs from the stock distribution: {YEAR_FILE}"],
        "not named",
    )
    two = header_file(b"2027", b"#define COPYRIGHT_YEAR 2027")
    ours = {YEAR_FILE: tracked_record(YEAR_FILE, two), "libcef_dll/x.cc": tracked_record("libcef_dll/x.cc", CEF_AUTHORS % b"2027" + b"b\n")}
    stock = {YEAR_FILE: tracked_record(YEAR_FILE, two), "libcef_dll/x.cc": tracked_record("libcef_dll/x.cc", CEF_AUTHORS % b"2026" + b"b\n")}
    check("a version header with two COPYRIGHT_YEAR lines gives its tree no anchor", build_year_anchor(ours) is None, "an anchor")
    check(
        "a first-line year that differs in a tree with no anchor is named",
        tree_differences(ours, stock, build_year_anchor(ours), build_year_anchor(stock))[0]
        == ["differs from the stock distribution: libcef_dll/x.cc"],
        "not named",
    )
    check(
        "a version header with two COPYRIGHT_YEAR lines is compared as it is",
        judged(YEAR_FILE, header_file(b"2027", b"#define COPYRIGHT_YEAR 2026\n"), header_file(b"2026", b"#define COPYRIGHT_YEAR 2026\n"))[0]
        == [f"differs from the stock distribution: {YEAR_FILE}"],
        "passed",
    )
    check(
        "the year's line end is kept",
        normal_form(YEAR_FILE, b"#define COPYRIGHT_YEAR 2026\r\n")[0] == b"#define COPYRIGHT_YEAR <year>\r\n",
        "the line end changed",
    )
    check(
        "an equal first-line year compares exactly and is not excepted",
        judged("include/x.h", GREENBLATT % b"2026" + b"b\n", GREENBLATT % b"2026" + b"b\n")[0] == []
        and not [path for path, *_ in judged("include/x.h", GREENBLATT % b"2026" + b"b\n", GREENBLATT % b"2026" + b"b\n")[1] if path == "include/x.h"],
        "excepted",
    )
    check(
        "the summary names the files and both years",
        year_summary([(YEAR_FILE, ("2027", "2027"), ("2026", "2026"))])
        == "COPYRIGHT_YEAR exception used for 1 file(s): ours 2027, stock 2026; compared without their build year",
        "wrong text",
    )
    check("no exception logs nothing", year_summary([]) is None, "a line")


def sha1_checks():
    """M5: the stock archive against the CDN's .sha1 text."""
    digest = "a" * 40
    check("a .sha1 naming the archive's digest passes", sha1_problem(digest, digest + "  cef.tar.bz2\n") is None, "refused")
    check("a .sha1 naming another digest fails", sha1_problem(digest, "b" * 40 + "  x\n") is not None, "passed")
    check("an empty .sha1 fails", sha1_problem(digest, "") is not None, "passed")
    check("a .sha1 with no digest in it fails", sha1_problem(digest, "<html>not found</html>") is not None, "passed")
    with tempfile.TemporaryDirectory() as tmp:
        path = pathlib.Path(tmp) / "archive"
        path.write_bytes(b"hello\n")
        check(
            "a file's SHA-1 is its content's",
            file_sha1(path) == hashlib.sha1(b"hello\n").hexdigest(),
            f"got {file_sha1(path)}",
        )


def archive_checks():
    """M9: tracked_hashes on a real two-member tar, and the year through it."""
    with tempfile.TemporaryDirectory() as tmp:
        ours = archive_of(
            pathlib.Path(tmp) / "ours.tar.bz2",
            [
                ("cef_x/include/cef_version.h", header_file(b"2027")),
                ("cef_x/include/a.h", b"a"),
                ("cef_x/Release/libcef.so", b"binary"),
            ],
        )
        stock = archive_of(
            pathlib.Path(tmp) / "stock.tar.bz2",
            [
                ("cef_x/include/cef_version.h", header_file(b"2026")),
                ("cef_x/include/a.h", b"a"),
                ("cef_x/Release/libcef.so", b"another binary"),
            ],
        )
        records, names = tracked_hashes(ours)
        check(
            "tracked_hashes keeps the tracked files by path below the top directory",
            sorted(records) == ["include/a.h", "include/cef_version.h"],
            f"got {sorted(records)}",
        )
        check(
            "tracked_hashes lists every member name",
            names == ["cef_x/include/cef_version.h", "cef_x/include/a.h", "cef_x/Release/libcef.so"],
            f"got {names}",
        )
        check(
            "tracked_hashes' digest of a tracked file is sha256 of its bytes",
            records["include/a.h"].raw == hashlib.sha256(b"a").hexdigest(),
            "differs",
        )
        check(
            "tracked_hashes reads the year of the version header",
            records[YEAR_FILE].define == "2027" and records[YEAR_FILE].line1 == "2027",
            f"got {records[YEAR_FILE]}",
        )
        theirs, _ = tracked_hashes(stock)
        problems, excepted = tree_differences(records, theirs, build_year_anchor(records), build_year_anchor(theirs))
        check(
            "two archives differing only in the year and in an untracked binary agree",
            problems == [] and [path for path, *_ in excepted] == [YEAR_FILE],
            f"problems {problems}, excepted {excepted}",
        )


def stopping_checks():
    """M6: a fake ninja with a child that sleeps; the group is stopped, and a leader that ignores SIGTERM is killed."""
    if os.name == "nt":
        return

    def gone(pid, wait=5.0):
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            state = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
            if not state or state.startswith("Z"):
                return True
            time.sleep(0.1)
        return False

    with tempfile.TemporaryDirectory() as tmp:
        cases = (
            ("respects-term", "sleep 300 & echo $! > {pid}; wait", -signal.SIGTERM),
            ("ignores-term", "trap '' TERM; sleep 300 & echo $! > {pid}; wait", -signal.SIGKILL),
        )
        for name, script, want_code in cases:
            pidfile = pathlib.Path(tmp) / f"{name}.pid"
            process = subprocess.Popen(["sh", "-c", script.format(pid=pidfile)], start_new_session=True)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and not (pidfile.exists() and pidfile.read_text().strip()):
                time.sleep(0.05)
            child = int(pidfile.read_text())
            started = time.monotonic()
            saved = sys.stdout
            sys.stdout = io.StringIO()
            try:
                stop_tree(process, grace=2)
            finally:
                sys.stdout = saved
            elapsed = time.monotonic() - started
            check(f"{name}: the child of the fake ninja is gone", gone(child), f"pid {child} is still running")
            check(f"{name}: the leader ends with {want_code}", process.returncode == want_code, f"got {process.returncode}")
            if name == "ignores-term":
                check(f"{name}: the group is killed after the grace (about 2 s)", elapsed >= 1.5, f"took {elapsed:.1f} s")
            else:
                check(f"{name}: the group ends at once, not after the grace", elapsed < 2, f"took {elapsed:.1f} s")


def stage_checks():
    """M9: step_stage's marks, the spent budget and the fifteen minutes, with fake steps."""
    names = ("step_sync", "step_build", "step_distrib", "step_verify")
    saved = {name: globals()[name] for name in names}
    calls = []

    def fake(name, result=None):
        def stand_in(*args):
            calls.append(name)
            return result

        return stand_in

    def run_stage(fakes, done=(), stop_at=None):
        import contextlib

        work = pathlib.Path(tempfile.mkdtemp(prefix="cef-stage-"))
        try:
            for step in done:
                mark(work, step)
            calls.clear()
            globals().update(fakes)
            output = os.environ.pop("GITHUB_OUTPUT", None)
            buffer = io.StringIO()
            try:
                with contextlib.redirect_stdout(buffer):
                    result = step_stage(load_pin(), "macos-arm64", work, stop_at)
            finally:
                globals().update(saved)
                if output is not None:
                    os.environ["GITHUB_OUTPUT"] = output
            marks = sorted(p.name for p in state_dir(work).iterdir())
            return result, list(calls), marks, buffer.getvalue()
        finally:
            shutil.rmtree(work, ignore_errors=True)

    everything = {
        "step_sync": fake("sync"),
        "step_build": fake("build", True),
        "step_distrib": fake("distrib"),
        "step_verify": fake("verify"),
    }
    result, ran, marks, out = run_stage(everything)
    check(
        "a fresh stage runs each step in order, marks each, and is done",
        result == 0 and ran == ["sync", "build", "distrib", "verify"]
        and marks == ["build", "distrib", "sync", "verify"] and "status=done" in out,
        f"result {result}, ran {ran}, marks {marks}",
    )
    result, ran, marks, out = run_stage(everything, done=("sync",))
    check(
        "a step marked done is skipped",
        result == 0 and ran == ["build", "distrib", "verify"],
        f"result {result}, ran {ran}",
    )
    spent = dict(everything, step_build=fake("build", False))
    result, ran, marks, out = run_stage(spent, stop_at=time.time() + 3600)
    check(
        "a spent budget ends the stage with exit 3 and status running, without marking build",
        result == 3 and ran == ["sync", "build"] and marks == ["sync"] and "status=running" in out,
        f"result {result}, ran {ran}, marks {marks}",
    )
    result, ran, marks, out = run_stage(everything, stop_at=time.time() + 600)
    check(
        "under fifteen minutes left after a step, the next one waits for the next stage",
        result == 3 and ran == ["sync"] and marks == ["sync"] and "status=running" in out,
        f"result {result}, ran {ran}, marks {marks}",
    )


def more_checks():
    year_checks()
    sha1_checks()
    archive_checks()
    stopping_checks()
    stage_checks()


def self_test():
    def expect(name, got, want):
        check(name, got == want, f"got {got!r}, wanted {want!r}")

    sample = PIN_PATH.read_text(encoding="utf-8")
    pin = parse_pin(sample)
    expect("the pin's release is named by version and recipe", release_tag(pin), f"cef-{pin['cef_version']}-r{pin['recipe']}")
    made_up = dict(pin, cef_version="156.0.31", cef_commit="e603d97" + "0" * 33, chromium="156.0.8078.100")
    expect(
        "a macOS arm64 archive has the stock distribution's name",
        stock_archive_name(made_up, "macos-arm64"),
        "cef_binary_156.0.31+ge603d97+chromium-156.0.8078.100_macosarm64_minimal.tar.bz2",
    )
    expect(
        "a Windows archive has the stock distribution's name",
        stock_archive_name(made_up, "windows-x64"),
        "cef_binary_156.0.31+ge603d97+chromium-156.0.8078.100_windows64_minimal.tar.bz2",
    )
    expect("an Intel macOS archive is macosx64", TARGETS["macos-x64"]["platform"], "macosx64")
    expect("a release holds archives under plain names", plain_archive_name("macos-x64"), "cef-macos-x64.tar.bz2")

    def refused(text):
        try:
            parse_pin(text)
        except Failed:
            return True
        return False

    expect("a pin without a recipe is refused", refused(sample.replace("recipe = ", "# recipe = ")), True)
    expect("a short commit is refused", refused(sample.replace(pin["cef_commit"], pin["cef_commit"][:7])), True)
    expect("a patch outside the patches folder is refused", refused(sample.replace("patches = []", 'patches = ["../x.patch"]')), True)
    expect("a named patch is accepted", refused(sample.replace("patches = []", 'patches = ["lto.patch"]')), False)

    expect("git's id of an empty blob", git_blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")
    expect("git's id of a small blob", git_blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a")

    good = 'is_official_build = true\nproprietary_codecs = true\nffmpeg_branding = "Chrome"\nsymbol_level = 0\n'
    expect("args.gn with both codec arguments passes", codec_args_problems(good), [])
    expect("the stock arguments are caught", len(codec_args_problems("is_official_build = true\n")), 2)
    expect(
        "Chromium branding is not Chrome branding",
        codec_args_problems(good.replace('"Chrome"', '"Chromium"')),
        ['args.gn does not set ffmpeg_branding = "Chrome"'],
    )
    expect("a commented argument does not count", len(codec_args_problems(good.replace("proprietary_codecs", "# proprietary_codecs"))), 1)

    expect("both decoders in the ninja files pass", decoder_problems("build obj/x: cc ../../third_party/ffmpeg/libavcodec/h264dec.c\nbuild obj/y: cc ../../third_party/ffmpeg/libavcodec/aac/aacdec.c\n"), [])
    expect("the AAC decoder at its older path passes", decoder_problems("libavcodec/h264dec.c libavcodec/aacdec.c"), [])
    expect("a build without them is caught twice", len(decoder_problems("libavcodec/vp9.c libavcodec/opus.c")), 2)
    expect("the H.264 parser alone is not the decoder", len(decoder_problems("libavcodec/h264_parser.c libavcodec/aacdec.c")), 1)

    expect("a member's path is below the top directory", strip_top("cef_binary_x/include/cef_app.h"), "include/cef_app.h")
    expect("the top directory itself has no path", strip_top("cef_binary_x"), "")
    expect("headers are compared", tracked("include/cef_app.h"), True)
    expect("the wrapper's sources are compared", tracked("libcef_dll/wrapper/x.cc"), True)
    expect("the top CMakeLists is compared", tracked("CMakeLists.txt"), True)
    expect("the binary is not (it is what differs)", tracked("Release/libcef.dll"), False)
    expect("a look-alike folder is not", tracked("include_extra/x.h"), False)
    def records(files):
        return {path: tracked_record(path, data) for path, data in files.items()}

    expect("equal trees have no differences", tree_differences(records({"include/a.h": b"1"}), records({"include/a.h": b"1"})), ([], []))
    expect(
        "a changed, a missing and an extra file are each named",
        tree_differences(
            records({"include/a.h": b"1", "include/c.h": b"3"}),
            records({"include/a.h": b"2", "include/b.h": b"2"}),
        )[0],
        [
            "differs from the stock distribution: include/a.h",
            "missing: include/b.h",
            "not in the stock distribution: include/c.h",
        ],
    )
    expect("the top directory is the archive's name", top_directory_problem(["cef_x/a", "cef_x/b"], "cef_x.tar.bz2"), None)
    expect("another top directory is a problem", top_directory_problem(["other/a"], "cef_x.tar.bz2") is not None, True)

    expect("a fresh tree syncs first", next_step(set()), "sync")
    expect("then builds", next_step({"sync"}), "build")
    expect("then packs", next_step({"sync", "build"}), "distrib")
    expect("then verifies", next_step({"sync", "build", "distrib"}), "verify")
    expect("then has nothing left", next_step({"sync", "build", "distrib", "verify"}), None)
    expect("no deadline is no limit", seconds_left(None, 100.0), None)
    expect("time left counts down", seconds_left(160.0, 100.0), 60)
    expect("a passed deadline is zero, not negative", seconds_left(100.0, 160.0), 0)

    more_checks()

    print("RESULT " + ("PASS" if FAILS == 0 else f"FAIL ({FAILS})"))
    return 0 if FAILS == 0 else 1


# --- command line -----------------------------------------------------


def option(args, name):
    if name not in args:
        return None
    index = args.index(name)
    if index + 1 >= len(args):
        raise SystemExit(usage())
    value = args[index + 1]
    del args[index : index + 2]
    return value


def usage():
    print(__doc__.split("\n\nT is")[0], file=sys.stderr)
    return 2


def main(argv):
    args = list(argv)
    if args == ["--self-test"]:
        return self_test()
    if not args:
        return usage()
    step = args.pop(0)
    target = option(args, "--target")
    work = option(args, "--work")
    stop_at = option(args, "--stop-at")
    if args:
        return usage()
    try:
        pin = load_pin()
        if step == "tag":
            print(release_tag(pin))
            return 0
        if target not in TARGETS:
            print(f"no such target: {target} (one of {', '.join(TARGETS)})", file=sys.stderr)
            return 2
        if step == "name":
            print(stock_archive_name(pin, target))
            return 0
        if work is None or step not in ("stage", "sync", "build", "distrib", "verify"):
            return usage()
        work = pathlib.Path(work).resolve()
        if " " in str(work):
            print(f"the build tree's path has a space in it: {work}", file=sys.stderr)
            return 2
        stop = float(stop_at) if stop_at is not None else None
        if step == "stage":
            if stop is None:
                return usage()
            return step_stage(pin, target, work, stop)
        if step == "sync":
            step_sync(pin, target, work)
        elif step == "build":
            if not step_build(pin, target, work, stop):
                return 3
        elif step == "distrib":
            step_distrib(pin, target, work)
        elif step == "verify":
            step_verify(pin, target, work)
        mark(work, step)
        return 0
    except Failed as failure:
        print(f"[cef] FAILED: {failure}", file=sys.stderr, flush=True)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
