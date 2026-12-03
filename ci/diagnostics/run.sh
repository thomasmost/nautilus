#!/bin/sh
# The scripted run of the diagnostics: five launches of the bundle built
# with `cargo xtask bundle-mac --features test-hooks`, each with a fault
# induced, judged by the files it leaves. macOS. Judge it by its exit
# status, never through a pipe: 0 passed, 1 failed, 2 could not start.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
exec python3 -I "$here/run.py" "$@"
