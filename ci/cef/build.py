#!/usr/bin/env python3
"""Build CEF as ci/cef/pin.toml says, one step at a time.

  python3 -I ci/cef/build.py stage   --target T --work DIR --stop-at EPOCH
  python3 -I ci/cef/build.py sync    --target T --work DIR
  python3 -I ci/cef/build.py build   --target T --work DIR [--stop-at EPOCH]
  python3 -I ci/cef/build.py distrib --target T --work DIR
  python3 -I ci/cef/build.py verify  --target T --work DIR
  python3 -I ci/cef/build.py name    --target T          (the stock archive's name)
  python3 -I ci/cef/build.py tag                          (the CEF release's tag)
  python3 -I ci/cef/build.py recipe-id [--pin PATH]       (the digest of what the pin builds)
  python3 -I ci/cef/build.py patch-names [--pin PATH]     (the patches the pin lists, one a line)
  python3 -I ci/cef/build.py pin-value KEY [--pin PATH]   (cef_version or chromium: the release notes' field)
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

import contextlib
import datetime
import hashlib
import io
import json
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
import types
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

# Microsoft's installers of the Windows SDKs Chromium has asked for.
SDK_INSTALLERS = {
    "10.0.28000.0": "https://go.microsoft.com/fwlink/?linkid=2382519",
    "10.0.26100.0": "https://go.microsoft.com/fwlink/?linkid=2382321",
}
WINDOWS_KITS = pathlib.Path(r"C:\Program Files (x86)\Windows Kits\10")

# The parts of a distribution the Rust bindings were generated from or
# compile: they must be the stock distribution's, byte for byte.
SAME_AS_STOCK = ("include/", "libcef_dll/", "cmake/", "CMakeLists.txt")

# CEF writes the build's year into the first line of the files it generates
# and into COPYRIGHT_YEAR of YEAR_FILE. Verify compares every tracked file
# byte for byte, so a build made in a year other than the stock archive's
# cannot pass (year_problem). The pin's stock_year names that year.
YEAR_FILE = "include/cef_version.h"
# sync warns when fewer days than this are left in the year (new_year_warning).
NEW_YEAR_DAYS = 3

# How long ninja's group may take to stop after SIGTERM before SIGKILL.
STOP_GRACE = 30

PIN_KEYS = {
    "cef_version": str,
    "cef_commit": str,
    "branch": int,
    "stock_year": int,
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


# The pin's fields that decide what is built: every field of PIN_KEYS but
# the patches, which join the digest by their names and their bytes.
RECIPE_FIELDS = tuple(key for key in PIN_KEYS if key != "patches")


def recipe_id(pin, patches):
    """The digest of what a pin builds (cef.yml's resume checks it, resume.sh).

    pin is a parsed pin; patches maps each name the pin lists to its bytes.
    Comments and whitespace of pin.toml do not reach it, nor does the order
    of the pin's keys; the order of its patches does, since they apply in it.
    """
    fields = {key: pin[key] for key in RECIPE_FIELDS}
    fields["patches"] = [
        {"name": name, "sha256": hashlib.sha256(patches[name]).hexdigest()} for name in pin["patches"]
    ]
    canonical = json.dumps(fields, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(canonical.encode("ascii")).hexdigest()


def read_patches(pin, directory):
    """The bytes of each patch the pin lists, from directory; Failed when one is not there."""
    patches = {}
    for name in pin["patches"]:
        path = directory / name
        if not path.is_file():
            raise Failed(f"no such patch: {path} (the pin lists {name})")
        patches[name] = path.read_bytes()
    return patches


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


def header_year_problem(header, stock_year):
    """None when the stock distribution's version header names stock_year exactly once; else why not."""
    if header is None:
        return f"the stock distribution has no {YEAR_FILE}"
    lines = re.findall(rb"^#define COPYRIGHT_YEAR\b.*$", header, re.M)
    if len(lines) != 1:
        return f"the stock distribution's {YEAR_FILE} has {len(lines)} COPYRIGHT_YEAR lines, not one"
    found = re.fullmatch(rb"#define COPYRIGHT_YEAR ([0-9]+)\r?", lines[0])
    if not found:
        return f"the stock distribution's COPYRIGHT_YEAR is not a year in digits: {lines[0]!r}"
    year = int(found.group(1))
    if year != stock_year:
        return (
            f"the stock distribution's COPYRIGHT_YEAR is {year}, but pin.toml's stock_year "
            f"is {stock_year}: set stock_year to {year}"
        )
    return None


def year_problem(stock_year, now_year):
    """None when a build may run in now_year, else why not.

    CEF writes the build's year into the files it generates, so a build made
    in any year other than the stock archive's cannot match it byte for byte.
    """
    if now_year == stock_year:
        return None
    if now_year > stock_year:
        when = f"it is now {now_year}"
    else:
        when = f"the clock says {now_year}, before that year"
    return (
        f"this CEF's stock archive was built in {stock_year} and {when}: CEF "
        "writes the build's year into its generated files, so verify cannot "
        "pass. Bump the CEF pin to a version built this year (ci/cef/README.md, "
        "'The build year')."
    )


def new_year_warning(day):
    """A warning when fewer than NEW_YEAR_DAYS days of day's year are left, day included; else None."""
    left = (datetime.date(day.year, 12, 31) - day).days + 1
    if left >= NEW_YEAR_DAYS:
        return None
    return (
        f"only {left} day(s) of {day.year} left: a chain still running at New Year "
        "stops at its next step and cannot be resumed"
    )


def tree_differences(ours, stock):
    """The problems of two dicts of path -> sha256, over the tracked files."""
    problems = []
    for path in sorted(set(ours) | set(stock)):
        if path not in ours:
            problems.append(f"missing: {path}")
        elif path not in stock:
            problems.append(f"not in the stock distribution: {path}")
        elif ours[path] != stock[path]:
            problems.append(f"differs from the stock distribution: {path}")
    return problems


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


def sdk_version(toolchain_text):
    """The Windows SDK that build/vs_toolchain.py names, or None."""
    found = re.search(r"^SDK_VERSION = '([^']+)'", toolchain_text, re.MULTILINE)
    return found.group(1) if found else None


# --- doing ------------------------------------------------------------


def log(message):
    print(f"[cef] {message}", flush=True)


def emit(line):
    """Print a line a shell captures (recipe-id, patch-names, tag, name): LF on every platform.

    On Windows a text stdout writes each newline as CR LF, and Git Bash's
    $(...) and read keep the CR, so every such line would carry one. The
    line goes to the byte stream instead, which is never translated.
    """
    sys.stdout.flush()
    sys.stdout.buffer.write((line + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


def run(command, cwd=None, env=None):
    log("$ " + " ".join(shlex.quote(str(part)) for part in command))
    result = subprocess.run([str(part) for part in command], cwd=cwd, env=env)
    if result.returncode != 0:
        raise Failed(f"{command[0]} exited with {result.returncode}")


def refuse_other_year(pin):
    """Raise Failed unless this run's year is the one the stock archive was built in."""
    problem = year_problem(pin["stock_year"], datetime.datetime.now().year)
    if problem:
        raise Failed(problem)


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


def build_env(pin, target, work, depot_tools_ready=True):
    """The environment of a command of the build.

    depot_tools is not to update itself under a command of ours, except
    under automate-git (depot_tools_ready=False): that script runs
    update_depot_tools first, which is also what sets up depot_tools' own
    Python, checks out the depot_tools its CEF version names, and only then
    turns the updates off itself. With them off from the start, nothing is
    set up, and gn then stops with "python3_bin_reldir.txt not found".

    TARGET is taken out: the workflow names the chain's target in it, and
    Chromium's run_bindgen.py refuses to run with a TARGET in its
    environment ("saw TARGET in environment, remove to avoid bindgen
    failures").
    """
    env = dict(os.environ)
    env.pop("TARGET", None)
    spec = TARGETS[target]
    env["GN_DEFINES"] = pin["gn_defines"]
    env["GN_OUT_CONFIGS"] = spec["out"]
    env[spec["cross"]] = "1"
    env["CEF_ARCHIVE_FORMAT"] = "tar.bz2"
    if depot_tools_ready:
        env["DEPOT_TOOLS_UPDATE"] = "0"
    else:
        env.pop("DEPOT_TOOLS_UPDATE", None)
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


def ensure_windows_sdk(work):
    """Install the Windows SDK Chromium names, with its debugging tools.

    The runner image carries an older one, and every stage is a new
    runner, so this runs in each; it does nothing when the SDK is there.
    """
    if os.name != "nt":
        return
    text = (src(work) / "build" / "vs_toolchain.py").read_text(encoding="utf-8")
    version = sdk_version(text)
    if version is None:
        raise Failed("build/vs_toolchain.py names no SDK_VERSION")
    libraries = WINDOWS_KITS / "Lib" / version / "um" / "x64"
    debugger = WINDOWS_KITS / "Debuggers" / "x64" / "dbghelp.dll"
    if libraries.is_dir() and debugger.is_file():
        log(f"Windows SDK {version} and its debugging tools: present")
        return
    url = SDK_INSTALLERS.get(version)
    if url is None:
        raise Failed(f"Chromium wants Windows SDK {version}: add its installer to SDK_INSTALLERS")
    installer = work / "winsdksetup.exe"
    log(f"installing Windows SDK {version} from {url}")
    urllib.request.urlretrieve(url, installer)
    run([installer, "/features", "+", "/quiet", "/norestart", "/ceip", "off"])
    if not libraries.is_dir() or not debugger.is_file():
        raise Failed(f"Windows SDK {version} did not install its x64 libraries and debugging tools")


def step_sync(pin, target, work):
    refuse_other_year(pin)
    warning = new_year_warning(datetime.date.today())
    if warning:
        log(f"WARNING {warning}")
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
        env=build_env(pin, target, work, depot_tools_ready=False),
    )
    env = build_env(pin, target, work)
    for patch in pin["patches"]:
        path = PATCH_DIR / patch
        if not path.is_file():
            raise Failed(f"no such patch: {path}")
        run(["git", "apply", "--check", path], cwd=src(work))
        run(["git", "apply", path], cwd=src(work))
        log(f"applied {patch}")
    ensure_windows_sdk(work)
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
        # Git Bash's kill does not reach ninja's compilers: they would go on
        # writing to the tree while it is packed.
        for image in ("ninja.exe", "clang-cl.exe", "lld-link.exe"):
            subprocess.run(["taskkill", "/F", "/IM", image], check=False, capture_output=True)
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
    refuse_other_year(pin)
    ensure_windows_sdk(work)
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
    refuse_other_year(pin)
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
    """(path -> sha256 of the tracked files, member names) of a distribution archive."""
    hashes, names = {}, []
    with tarfile.open(archive, "r:bz2") as tar:
        for member in tar:
            names.append(member.name)
            path = strip_top(member.name)
            if member.isfile() and tracked(path):
                hashes[path] = hashlib.sha256(tar.extractfile(member).read()).hexdigest()
    return hashes, names


def archive_member(archive, path):
    """The bytes of the archive's regular file at path below its top directory, or None."""
    with tarfile.open(archive, "r:bz2") as tar:
        for member in tar:
            if member.isfile() and strip_top(member.name) == path:
                return tar.extractfile(member).read()
    return None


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
    refuse_other_year(pin)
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
    year = header_year_problem(archive_member(stock, YEAR_FILE), pin["stock_year"])
    if year:
        problems.append(year)
    ours, our_names = tracked_hashes(archive)
    theirs, _ = tracked_hashes(stock)
    top = top_directory_problem(our_names, name)
    if top:
        problems.append(top)
    if not theirs:
        problems.append("the stock distribution has none of the files to compare")
    problems += tree_differences(ours, theirs)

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
        # LF on every platform: the runner reads this file, not a shell.
        with open(output, "a", encoding="utf-8", newline="\n") as handle:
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


SAMPLE_PIN = """\
# A pin of the self-test's own, fixed: the checks never read the live pin.
cef_version = "156.0.31"
cef_commit = "e603d97dd5cb8b0e37d8f1daa2bc5c7eab1aa7a5"
branch = 8078
chromium = "156.0.8078.100"
stock_year = 2026
automate_git_blob = "9c0a6695396ae8397a17c4a406ae8f9becf1fa29"
recipe = {recipe}
gn_defines = "is_official_build=true proprietary_codecs=true ffmpeg_branding=Chrome symbol_level=0"
patches = [{patches}]
"""


def sample_pin(recipe=1, patches=()):
    """The text of a complete pin of the self-test's own, listing the patches given."""
    return SAMPLE_PIN.format(recipe=recipe, patches=", ".join(f'"{name}"' for name in patches))


def header_file(year, extra=b"x"):
    """include/cef_version.h's shape: the Greenblatt copyright on line 1, then COPYRIGHT_YEAR."""
    return GREENBLATT % year + b"#define CEF_VERSION_MAJOR 156\n#define COPYRIGHT_YEAR " + year + b"\n" + extra + b"\n"


def archive_of(path, members):
    with tarfile.open(path, "w:bz2") as tar:
        for member_name, data in members:
            info = tarfile.TarInfo(member_name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return path


def year_checks():
    """The build year: a refusal in any other year, the warning's threshold, and the stock header's year."""
    check("a build in the stock archive's year may run", year_problem(2026, 2026) is None, "refused")
    later = year_problem(2026, 2027)
    check(
        "a build in a later year is refused, naming both years",
        later is not None and "2026" in later and "2027" in later and "Bump" in later,
        f"got {later!r}",
    )
    earlier = year_problem(2026, 2025)
    check(
        "a build in an earlier year is refused, naming both years",
        earlier is not None and "2026" in earlier and "2025" in earlier,
        f"got {earlier!r}",
    )
    check("no warning with three days of the year left", new_year_warning(datetime.date(2026, 12, 29)) is None, "warned")
    check("no warning in the middle of the year", new_year_warning(datetime.date(2026, 6, 1)) is None, "warned")
    warning = new_year_warning(datetime.date(2026, 12, 30))
    check("a warning with fewer than three days left names the year", warning is not None and "2026" in warning, f"got {warning!r}")
    check("the last day warns too", new_year_warning(datetime.date(2026, 12, 31)) is not None, "no warning")
    check("a stock header naming the pinned year passes", header_year_problem(header_file(b"2026"), 2026) is None, "refused")
    check(
        "a stock header with CRLF line ends passes",
        header_year_problem(header_file(b"2026").replace(b"\n", b"\r\n"), 2026) is None,
        "refused",
    )
    check("a stock header naming another year is refused", header_year_problem(header_file(b"2027"), 2026) is not None, "passed")
    check(
        "a stock header with no COPYRIGHT_YEAR is refused",
        header_year_problem(b"#define CEF_VERSION_MAJOR 156\n", 2026) is not None,
        "passed",
    )
    check(
        "a stock header with two COPYRIGHT_YEAR lines is refused",
        header_year_problem(header_file(b"2026", b"#define COPYRIGHT_YEAR 2026"), 2026) is not None,
        "passed",
    )
    check(
        "a COPYRIGHT_YEAR that is not digits is refused",
        header_year_problem(b"#define COPYRIGHT_YEAR <year>\n", 2026) is not None,
        "passed",
    )
    check(
        "a longer name is not COPYRIGHT_YEAR",
        header_year_problem(b"#define COPYRIGHT_YEARS 2027\n" + header_file(b"2026"), 2026) is None,
        "refused",
    )
    check("a missing stock header is refused", header_year_problem(None, 2026) is not None, "passed")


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
    """tracked_hashes on a real two-member tar: what it keeps, and a strict comparison through it."""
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
        hashes, names = tracked_hashes(ours)
        check(
            "tracked_hashes keeps the tracked files by path below the top directory",
            sorted(hashes) == ["include/a.h", "include/cef_version.h"],
            f"got {sorted(hashes)}",
        )
        check(
            "tracked_hashes lists every member name",
            names == ["cef_x/include/cef_version.h", "cef_x/include/a.h", "cef_x/Release/libcef.so"],
            f"got {names}",
        )
        check(
            "tracked_hashes' digest of a tracked file is sha256 of its bytes",
            hashes["include/a.h"] == hashlib.sha256(b"a").hexdigest(),
            "differs",
        )
        check(
            "archive_member reads a tracked file back",
            archive_member(ours, YEAR_FILE) == header_file(b"2027"),
            "differs",
        )
        check(
            "archive_member is None for a file the archive lacks",
            archive_member(ours, "include/none.h") is None,
            "found one",
        )
        theirs, _ = tracked_hashes(stock)
        problems = tree_differences(hashes, theirs)
        check(
            "a version header differing in its year is named, and an untracked binary is not",
            problems == [f"differs from the stock distribution: {YEAR_FILE}"],
            f"got {problems}",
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
                    result = step_stage(parse_pin(sample_pin()), "macos-arm64", work, stop_at)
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


class WentOn(Exception):
    """A step under refusal_checks reached for a command, the network or a file."""


def refusal_checks():
    """Each step refuses a pin of another year, before it does any work.

    The steps are the real ones, so everything they could do work with is
    replaced for the length of the check: a step that got past the refusal
    raises WentOn at its first command, fetch, copy or removal, and does
    nothing.
    """

    def went_on(*args, **kwargs):
        raise WentOn("the step went on to work")

    held = (
        (subprocess, "run"),
        (subprocess, "Popen"),
        (urllib.request, "urlopen"),
        (urllib.request, "urlretrieve"),
        (shutil, "rmtree"),
        (shutil, "copyfile"),
    )
    pin = dict(parse_pin(sample_pin(patches=["lto.patch"])), stock_year=1999)
    steps = (
        ("sync", lambda work: step_sync(pin, "macos-arm64", work)),
        ("build", lambda work: step_build(pin, "macos-arm64", work, time.monotonic() + 60)),
        ("distrib", lambda work: step_distrib(pin, "macos-arm64", work)),
        ("verify", lambda work: step_verify(pin, "macos-arm64", work)),
    )
    for name, step in steps:
        tmp = pathlib.Path(tempfile.mkdtemp())
        work = tmp / "work"
        kept = [(module, attribute, getattr(module, attribute)) for module, attribute in held]
        said = None
        try:
            for module, attribute in held:
                setattr(module, attribute, went_on)
            step(work)
        except Failed as failed:
            said = str(failed)
        except Exception as other:
            said = f"not a refusal: {other!r}"
        finally:
            for module, attribute, original in kept:
                setattr(module, attribute, original)
        check(
            f"{name} refuses a pin whose stock archive is of another year, before any work",
            said is not None and "1999" in said and "not a refusal" not in said and not work.exists(),
            f"said {said!r}, work exists {work.exists()}",
        )
        shutil.rmtree(tmp, ignore_errors=True)


def env_checks():
    """What a command of the build is run with."""
    pin = parse_pin(sample_pin())
    work = pathlib.Path("work")
    kept = os.environ.get("DEPOT_TOOLS_UPDATE")
    kept_target = os.environ.get("TARGET")
    os.environ["DEPOT_TOOLS_UPDATE"] = "0"
    os.environ["TARGET"] = "macos-arm64"
    try:
        first = build_env(pin, "macos-arm64", work, depot_tools_ready=False)
        later = build_env(pin, "macos-arm64", work)
    finally:
        if kept is None:
            del os.environ["DEPOT_TOOLS_UPDATE"]
        else:
            os.environ["DEPOT_TOOLS_UPDATE"] = kept
        if kept_target is None:
            del os.environ["TARGET"]
        else:
            os.environ["TARGET"] = kept_target
    check(
        "no command of the build is given the workflow's TARGET, which Chromium's bindgen step refuses",
        "TARGET" not in first and "TARGET" not in later,
        f"TARGET={first.get('TARGET')!r} and {later.get('TARGET')!r}",
    )
    check(
        "automate-git is run with depot_tools free to set itself up, whatever the caller's environment says",
        "DEPOT_TOOLS_UPDATE" not in first,
        f"DEPOT_TOOLS_UPDATE={first.get('DEPOT_TOOLS_UPDATE')!r}",
    )
    check(
        "every later command is run with depot_tools' updates off",
        later.get("DEPOT_TOOLS_UPDATE") == "0",
        f"DEPOT_TOOLS_UPDATE={later.get('DEPOT_TOOLS_UPDATE')!r}",
    )
    check(
        "depot_tools is first on the PATH of both",
        all(env["PATH"].split(os.pathsep)[0] == str(work / "depot_tools") for env in (first, later)),
        "it is not",
    )


def sync_run(pin, patch_dir):
    """step_sync with its commands, fetches and copies replaced: (calls as (command, env), error or None).

    The real step runs; what it could start, fetch, copy or remove is
    replaced for the length of the check (a call not faked raises WentOn),
    and the codec checks, which need a generated tree, pass. The patches
    are read from patch_dir.
    """
    script = b"# a stand-in for automate-git.py\n"
    pin = dict(pin, stock_year=datetime.datetime.now().year, automate_git_blob=git_blob_id(script))
    calls = []

    def fake_run(command, **kwargs):
        calls.append((list(command), kwargs.get("env")))
        return types.SimpleNamespace(returncode=0, stdout="0123456789abcdef0123456789abcdef01234567\n")

    class Body:
        def __enter__(self):
            return self

        def __exit__(self, *exc):
            return False

        def read(self):
            return script

    def fetch(url, timeout=None):
        if not url.endswith("/automate-git.py"):
            raise WentOn(f"the step fetched {url}")
        return Body()

    def went_on(*args, **kwargs):
        raise WentOn("the step went on to work")

    held = {
        (subprocess, "run"): fake_run,
        (subprocess, "Popen"): went_on,
        (urllib.request, "urlopen"): fetch,
        (urllib.request, "urlretrieve"): went_on,
        (shutil, "rmtree"): went_on,
        (shutil, "copyfile"): went_on,
    }
    kept = [(module, attribute, getattr(module, attribute)) for module, attribute in held]
    saved_codec = globals()["codec_checks"]
    saved_patches = globals()["PATCH_DIR"]
    saved_update = os.environ.get("DEPOT_TOOLS_UPDATE")
    error = None
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "work"
        try:
            for (module, attribute), stand_in in held.items():
                setattr(module, attribute, stand_in)
            globals()["codec_checks"] = lambda target, where: []
            globals()["PATCH_DIR"] = patch_dir
            os.environ["DEPOT_TOOLS_UPDATE"] = "0"
            with contextlib.redirect_stdout(io.StringIO()):
                step_sync(pin, "macos-arm64", work)
        except Exception as other:
            error = repr(other)
        finally:
            for module, attribute, original in kept:
                setattr(module, attribute, original)
            globals()["codec_checks"] = saved_codec
            globals()["PATCH_DIR"] = saved_patches
            if saved_update is None:
                os.environ.pop("DEPOT_TOOLS_UPDATE", None)
            else:
                os.environ["DEPOT_TOOLS_UPDATE"] = saved_update
    return calls, error


def sync_checks():
    """step_sync runs automate-git with depot_tools free to set itself up, and each later command that is given an environment with its updates off.

    The regression this holds is 58e1a65's: automate-git was run with the
    updates off. The commands that carry no environment (git apply) are
    not held to it; the gclient_hook call, which is depot_tools' Python, is.
    Both a pin that lists no patch and one that lists a patch are run.
    """
    with tempfile.TemporaryDirectory() as tmp:
        none = pathlib.Path(tmp) / "none"
        listed = pathlib.Path(tmp) / "listed"
        none.mkdir()
        listed.mkdir()
        (listed / "lto.patch").write_bytes(b"a patch\n")
        cases = (
            ("no patch", sample_pin(), none, []),
            ("a listed patch", sample_pin(patches=["lto.patch"]), listed, [listed / "lto.patch"]),
        )
        for label, text, patch_dir, patches in cases:
            calls, error = sync_run(parse_pin(text), patch_dir)
            check(f"{label}: step_sync runs to its end with the fakes", error is None, error or "")
            automate = [i for i, (command, _) in enumerate(calls) if any(str(part).endswith("automate-git.py") for part in command)]
            check(f"{label}: step_sync runs automate-git", bool(automate), f"calls: {[command[:2] for command, _ in calls]}")
            if not automate:
                continue
            first = calls[automate[0]][1] or {}
            check(
                f"{label}: automate-git's environment has no DEPOT_TOOLS_UPDATE, so it sets depot_tools up",
                "DEPOT_TOOLS_UPDATE" not in first,
                f"DEPOT_TOOLS_UPDATE={first.get('DEPOT_TOOLS_UPDATE')!r}",
            )
            after = calls[automate[0] + 1 :]
            gclient = [env for command, env in after if any(str(part).endswith("gclient_hook.py") for part in command)]
            check(
                f"{label}: the gclient_hook call after automate-git runs with DEPOT_TOOLS_UPDATE=0",
                len(gclient) == 1 and (gclient[0] or {}).get("DEPOT_TOOLS_UPDATE") == "0",
                f"got {[(env or {}).get('DEPOT_TOOLS_UPDATE') for env in gclient]!r}",
            )
            given = [env for _, env in after if env is not None]
            check(
                f"{label}: every later call that is given an environment runs with DEPOT_TOOLS_UPDATE=0",
                bool(given) and all(env.get("DEPOT_TOOLS_UPDATE") == "0" for env in given),
                f"got {[env.get('DEPOT_TOOLS_UPDATE') for env in given]!r}",
            )
            applied = [[str(part) for part in command[1:]] for command, _ in after if command[:2] == ["git", "apply"]]
            wanted = [] if not patches else [["apply", "--check", str(patches[0])], ["apply", str(patches[0])]]
            check(f"{label}: each listed patch is checked, then applied", applied == wanted, f"got {applied}")


def recipe_checks():
    """The recipe digest: comments and whitespace do not change it; each field, a patch's name or bytes, does."""
    sample = sample_pin()
    pin = parse_pin(sample)
    base = recipe_id(pin, {})
    reworded = (
        "# a note added in another commit\n"
        + sample.replace("recipe = 1", "recipe   =   1   # the same recipe")
        .replace('cef_version = "156.0.31"', 'cef_version    =    "156.0.31"')
        + "\n\n# a trailing note\n\n"
    )
    check("the same pin with other comments and whitespace has the same id", recipe_id(parse_pin(reworded), {}) == base)
    # The fields come from the pin's own keys, not from RECIPE_FIELDS, which
    # is the list under test: a field added to the pin and left out of the
    # digest (or dropped from RECIPE_FIELDS) fails here.
    fields = [key for key in PIN_KEYS if key != "patches"]
    check("the recipe's fields are every pin key but the patches", set(RECIPE_FIELDS) == set(fields), f"got {sorted(RECIPE_FIELDS)}")
    for key in fields:
        value = pin[key]
        changed = dict(pin, **{key: value + 1 if isinstance(value, int) else value + "x"})
        check(f"changing {key} changes the id", recipe_id(changed, {}) != base, "the id did not change")
    listed = parse_pin(sample_pin(patches=["lto.patch"]))
    one = recipe_id(listed, {"lto.patch": b"a patch\n"})
    check("a listed patch changes the id", one != base, "the id did not change")
    # Same length as b"a patch\n": a digest of the length alone would pass it.
    check(
        "a patch edited in place, to the same length, changes the id",
        recipe_id(listed, {"lto.patch": b"A patch\n"}) != one,
        "the id did not change",
    )
    renamed = dict(listed, patches=["other.patch"])
    check("a patch renamed changes the id", recipe_id(renamed, {"other.patch": b"a patch\n"}) != one, "the id did not change")
    with tempfile.TemporaryDirectory() as tmp:
        folder = pathlib.Path(tmp)
        (folder / "patches").mkdir()
        (folder / "patches" / "lto.patch").write_bytes(b"a patch\n")
        check(
            "read_patches reads the listed patch from the folder it is given",
            recipe_id(listed, read_patches(listed, folder / "patches")) == one,
            "differs",
        )
        pin_file = folder / "pin.toml"
        pin_file.write_text(sample_pin(patches=["lto.patch"]), encoding="utf-8")
        code, got = windows_stdout(lambda: main(["recipe-id", "--pin", str(pin_file)]))
        check(
            "recipe-id --pin prints the digest of that pin and its patches, with LF only",
            code == 0 and got == (one + "\n").encode(),
            f"code {code}, got {got!r}",
        )
        (folder / "patches" / "lto.patch").unlink()
        with contextlib.redirect_stderr(io.StringIO()):
            code, got = windows_stdout(lambda: main(["recipe-id", "--pin", str(pin_file)]))
        check("a listed patch with no file is an error, and no digest is printed", code == 1 and got == b"", f"code {code}, got {got!r}")
        code, got = windows_stdout(lambda: main(["patch-names", "--pin", str(pin_file)]))
        check("patch-names prints the listed patch, with LF only", code == 0 and got == b"lto.patch\n", f"got {got!r}")


def windows_stdout(call):
    """Run call with stdout as Windows' text mode writes it (each newline as CR LF): (call's result, the bytes written)."""
    raw = io.BytesIO()
    text = io.TextIOWrapper(raw, encoding="utf-8", newline="\r\n", write_through=True)
    saved = sys.stdout
    sys.stdout = text
    try:
        result = call()
    finally:
        sys.stdout = saved
    text.flush()
    return result, raw.getvalue()


def output_checks():
    """What a shell captures is LF on every platform: emit, the subcommands that print for one, and GITHUB_OUTPUT."""
    _, got = windows_stdout(lambda: print("a line"))
    check("the simulation of Windows' text stdout writes CR LF (so the rows below can fail)", got == b"a line\r\n", f"got {got!r}")
    _, got = windows_stdout(lambda: emit("a line"))
    check("emit writes its line with LF only", got == b"a line\n", f"got {got!r}")
    code, got = windows_stdout(lambda: main(["tag"]))
    check(
        "tag prints the release tag with LF only",
        code == 0 and got == (release_tag(load_pin()) + "\n").encode(),
        f"code {code}, got {got!r}",
    )
    code, got = windows_stdout(lambda: main(["name", "--target", "macos-arm64"]))
    check(
        "name prints the stock archive's name with LF only",
        code == 0 and got == (stock_archive_name(load_pin(), "macos-arm64") + "\n").encode(),
        f"code {code}, got {got!r}",
    )
    with tempfile.TemporaryDirectory() as tmp:
        output = pathlib.Path(tmp) / "output"
        saved = os.environ.get("GITHUB_OUTPUT")
        os.environ["GITHUB_OUTPUT"] = str(output)
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                report("done")
        finally:
            if saved is None:
                os.environ.pop("GITHUB_OUTPUT", None)
            else:
                os.environ["GITHUB_OUTPUT"] = saved
        check("report writes status to GITHUB_OUTPUT with LF only", output.read_bytes() == b"status=done\n", f"got {output.read_bytes()!r}")
    with tempfile.TemporaryDirectory() as tmp:
        folder = pathlib.Path(tmp)
        good = folder / "good.toml"
        good.write_text(sample_pin(), encoding="utf-8")
        code, got = windows_stdout(lambda: main(["pin-value", "chromium", "--pin", str(good)]))
        check("pin-value prints a field of the pin, with LF only", code == 0 and got == b"156.0.8078.100\n", f"code {code}, got {got!r}")
        spaced = folder / "spaced.toml"
        spaced.write_text(sample_pin().replace("cef_version = ", "cef_version    =    "), encoding="utf-8")
        code, got = windows_stdout(lambda: main(["pin-value", "cef_version", "--pin", str(spaced)]))
        check("a respaced pin gives the same field", code == 0 and got == b"156.0.31\n", f"code {code}, got {got!r}")
        empty = folder / "empty.toml"
        empty.write_text(sample_pin().replace('cef_version = "156.0.31"', 'cef_version = ""'), encoding="utf-8")
        with contextlib.redirect_stderr(io.StringIO()):
            code, got = windows_stdout(lambda: main(["pin-value", "cef_version", "--pin", str(empty)]))
        check("an empty cef_version is refused, and nothing is printed", code == 1 and got == b"", f"code {code}, got {got!r}")
        missing = folder / "missing.toml"
        missing.write_text(sample_pin().replace('chromium = "156.0.8078.100"\n', ""), encoding="utf-8")
        with contextlib.redirect_stderr(io.StringIO()):
            code, got = windows_stdout(lambda: main(["pin-value", "chromium", "--pin", str(missing)]))
        check("a pin with no chromium is refused, and nothing is printed", code == 1 and got == b"", f"code {code}, got {got!r}")
        with contextlib.redirect_stderr(io.StringIO()):
            code, got = windows_stdout(lambda: main(["pin-value", "gn_defines", "--pin", str(good)]))
        check("pin-value reads only the release's fields", code == 2 and got == b"", f"code {code}, got {got!r}")
        sample_values = {"cef_version": "156.0.31", "chromium": "156.0.8078.100"}
        for key, value in (("cef_version", "156.0.31 beta"), ("chromium", "x")):
            odd = folder / f"odd-{key}-{value.replace(' ', '_')}.toml"
            odd.write_text(sample_pin().replace(f'{key} = "{sample_values[key]}"', f'{key} = "{value}"'), encoding="utf-8")
            with contextlib.redirect_stderr(io.StringIO()):
                code, got = windows_stdout(lambda: main(["pin-value", key, "--pin", str(odd)]))
            check(f"a {key} that is {value!r}, not a version, is refused, and nothing is printed", code == 1 and got == b"", f"code {code}, got {got!r}")


def more_checks():
    year_checks()
    env_checks()
    sync_checks()
    recipe_checks()
    output_checks()
    refusal_checks()
    sha1_checks()
    archive_checks()
    stopping_checks()
    stage_checks()


def self_test():
    def expect(name, got, want):
        check(name, got == want, f"got {got!r}, wanted {want!r}")

    sample = sample_pin()
    pin = parse_pin(sample)
    live = load_pin()
    expect("the live pin parses", release_tag(live), f"cef-{live['cef_version']}-r{live['recipe']}")
    expect("the pin's release is named by version and recipe", release_tag(parse_pin(sample_pin(recipe=3))), "cef-156.0.31-r3")
    expect("a pin lists the patches it is given, in order", parse_pin(sample_pin(patches=["a.patch", "b.patch"]))["patches"], ["a.patch", "b.patch"])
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
    expect("a patch outside the patches folder is refused", refused(sample_pin(patches=["../x.patch"])), True)
    expect("a named patch is accepted", refused(sample_pin(patches=["lto.patch"])), False)
    expect("a pin without a stock year is refused", refused(sample.replace("stock_year = ", "# stock_year = ")), True)
    expect("a stock year that is text is refused", refused(sample.replace("stock_year = 2026", 'stock_year = "2026"')), True)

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
    def digests(files):
        return {path: hashlib.sha256(data).hexdigest() for path, data in files.items()}

    expect("equal trees have no differences", tree_differences(digests({"include/a.h": b"1"}), digests({"include/a.h": b"1"})), [])
    expect(
        "a changed, a missing and an extra file are each named",
        tree_differences(
            digests({"include/a.h": b"1", "include/c.h": b"3"}),
            digests({"include/a.h": b"2", "include/b.h": b"2"}),
        ),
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

    toolchain = "# Copyright\nSDK_VERSION = '10.0.28000.0'\nMSVS_VERSIONS = {}\n"
    expect("the Windows SDK Chromium wants is read from its toolchain script", sdk_version(toolchain), "10.0.28000.0")
    expect("a toolchain script that names no SDK gives none", sdk_version("TOOLCHAIN = 1\n"), None)
    expect("a commented line names no SDK", sdk_version("# SDK_VERSION = '10.0.1.0'\n"), None)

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


def pin_command(step, args):
    """recipe-id and patch-names: read the pin at --pin (else this checkout's), its patches beside it."""
    pin_path = pathlib.Path(option(args, "--pin") or PIN_PATH)
    if args:
        return usage()
    try:
        pin = parse_pin(pin_path.read_text(encoding="utf-8"))
        if step == "patch-names":
            for name in pin["patches"]:
                emit(name)
        else:
            emit(recipe_id(pin, read_patches(pin, pin_path.parent / "patches")))
        return 0
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(f"[cef] FAILED: {pin_path}: {error}", file=sys.stderr, flush=True)
        return 1
    except Failed as failure:
        print(f"[cef] FAILED: {failure}", file=sys.stderr, flush=True)
        return 1


# The text fields a release's notes print, and the form each must have.
RELEASE_FIELDS = {"cef_version": r"[0-9]+(\.[0-9]+)+", "chromium": r"[0-9]+(\.[0-9]+)+"}


def pin_value(args):
    """pin-value KEY [--pin PATH]: a text field of the pin, one line, read by the same parser as the digest.

    Fails, with no line printed, when the field is not in the form RELEASE_FIELDS
    gives it (empty, for one): the release notes must not print a blank.
    """
    if not args or args[0] not in RELEASE_FIELDS:
        return usage()
    key = args.pop(0)
    pin_path = pathlib.Path(option(args, "--pin") or PIN_PATH)
    if args:
        return usage()
    try:
        value = parse_pin(pin_path.read_text(encoding="utf-8"))[key]
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(f"[cef] FAILED: {pin_path}: {error}", file=sys.stderr, flush=True)
        return 1
    except Failed as failure:
        print(f"[cef] FAILED: {failure}", file=sys.stderr, flush=True)
        return 1
    if not re.fullmatch(RELEASE_FIELDS[key], value):
        print(f"[cef] FAILED: {pin_path}: {key} is {value!r}, not a version", file=sys.stderr, flush=True)
        return 1
    emit(value)
    return 0


def main(argv):
    args = list(argv)
    if args == ["--self-test"]:
        return self_test()
    if not args:
        return usage()
    step = args.pop(0)
    if step in ("recipe-id", "patch-names"):
        return pin_command(step, args)
    if step == "pin-value":
        return pin_value(args)
    target = option(args, "--target")
    work = option(args, "--work")
    stop_at = option(args, "--stop-at")
    if args:
        return usage()
    try:
        pin = load_pin()
        if step == "tag":
            emit(release_tag(pin))
            return 0
        if target not in TARGETS:
            print(f"no such target: {target} (one of {', '.join(TARGETS)})", file=sys.stderr)
            return 2
        if step == "name":
            emit(stock_archive_name(pin, target))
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
