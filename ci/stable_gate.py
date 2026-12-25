#!/usr/bin/env python3
"""Decide what a run of ci.yml is, and whether it goes on.

  python3 -I ci/stable_gate.py --event E --permission P --latest-tag T
                               --latest-commit C --head H
  python3 -I ci/stable_gate.py --self-test

E is the event's name. P is the actor's permission on the repository
(asked for a manual run only). T and C are the tag and commit of the
newest `stable-*` release among the releases that are not pre-releases
(asked for a scheduled run only; empty when there is none). H is the
commit the run is for. decide() reads a T that is not a `stable-*` tag
as no stable release; ci.yml never passes one.

Prints `channel=` and `go=` lines for $GITHUB_OUTPUT, and the reason on
stderr. Exit status: 0 decided (go or not); 1 refused; 2 bad usage.

A push or a pull request is a developer run. A scheduled or a manual
run is a stable run: a manual one only from a repository admin, and a
scheduled one only when main has moved since the last stable release.
"""

import sys


class Refused(Exception):
    pass


def decide(event, permission, latest_tag, latest_commit, head):
    """(channel, go, reason)."""
    if event in ("push", "pull_request"):
        return "developer", True, f"a {event} is a developer run"
    if event == "workflow_dispatch":
        if permission != "admin":
            raise Refused(
                f"a stable release is started by a repository admin; this actor has {permission or 'no'} permission"
            )
        return "stable", True, "a manual run by an admin is a stable run"
    if event == "schedule":
        if latest_tag.startswith("stable-") and latest_commit and latest_commit == head:
            return "stable", False, f"main has not moved since {latest_tag}: nothing to release"
        if latest_tag.startswith("stable-"):
            return "stable", True, f"main has moved since {latest_tag}"
        return "stable", True, "there is no stable release yet"
    raise ValueError(f"no rule for the event {event!r}")


FAILS = 0


def check(name, ok, detail=""):
    global FAILS
    print(("PASS " if ok else "FAIL ") + name + (f": {detail}" if detail and not ok else ""))
    if not ok:
        FAILS += 1


def self_test():
    def expect(name, got, want):
        check(name, got == want, f"got {got!r}, wanted {want!r}")

    def refused(*args):
        try:
            decide(*args)
        except Refused:
            return True
        return False

    expect("a push is a developer run", decide("push", "", "", "", "h")[:2], ("developer", True))
    expect("a pull request is a developer run", decide("pull_request", "", "", "", "h")[:2], ("developer", True))
    expect("a push asks nobody's permission", decide("push", "read", "stable-9", "h", "h")[:2], ("developer", True))
    expect("an admin's manual run is a stable run", decide("workflow_dispatch", "admin", "", "", "h")[:2], ("stable", True))
    expect("a writer's manual run is refused", refused("workflow_dispatch", "write", "", "", "h"), True)
    expect("a manual run with no answer about the actor is refused", refused("workflow_dispatch", "", "", "", "h"), True)
    expect(
        "an admin releases again even when main has not moved",
        decide("workflow_dispatch", "admin", "stable-9", "h", "h")[:2],
        ("stable", True),
    )
    expect("the first scheduled run goes on", decide("schedule", "", "", "", "h")[:2], ("stable", True))
    expect(
        "a scheduled run after developer builds only goes on",
        decide("schedule", "", "build-140", "h", "h")[:2],
        ("stable", True),
    )
    expect(
        "a scheduled run ends early when main has not moved",
        decide("schedule", "", "stable-141", "abc", "abc")[:2],
        ("stable", False),
    )
    expect(
        "a scheduled run goes on when main has moved",
        decide("schedule", "", "stable-141", "abc", "def")[:2],
        ("stable", True),
    )
    expect(
        "a stable tag whose commit could not be read does not stop a run",
        decide("schedule", "", "stable-141", "", "def")[:2],
        ("stable", True),
    )
    try:
        decide("release", "", "", "", "h")
        check("an event with no rule is an error", False, "it was decided")
    except ValueError:
        check("an event with no rule is an error", True)
    print("RESULT " + ("PASS" if FAILS == 0 else f"FAIL ({FAILS})"))
    return 0 if FAILS == 0 else 1


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    names = ("--event", "--permission", "--latest-tag", "--latest-commit", "--head")
    values = {}
    args = list(argv)
    while args:
        name = args.pop(0)
        if name not in names or not args:
            print(__doc__.split("\n\nE is")[0], file=sys.stderr)
            return 2
        values[name] = args.pop(0)
    if set(values) != set(names):
        print(__doc__.split("\n\nE is")[0], file=sys.stderr)
        return 2
    try:
        channel, go, reason = decide(*(values[name] for name in names))
    except Refused as refusal:
        # stderr: the workflow sends stdout to $GITHUB_OUTPUT.
        print(f"::error::{refusal}", file=sys.stderr)
        return 1
    except ValueError as error:
        print(str(error), file=sys.stderr)
        return 2
    print(reason, file=sys.stderr)
    print(f"channel={channel}")
    print(f"go={'true' if go else 'false'}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
