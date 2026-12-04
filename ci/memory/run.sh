#!/bin/sh
# The memory and idle-CPU measurement of the real browser: see run.py.
# Judged by its exit status, never through a pipe.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
exec python3 -I "$here/run.py" "$@"
