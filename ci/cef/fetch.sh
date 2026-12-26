#!/usr/bin/env bash
# Put the CEF this repository built where the build looks for CEF.
#
#   ci/cef/fetch.sh <release tag> <target> <CEF_PATH>
#
# Downloads cef-<target>.tar.bz2 and SHA256SUMS from the release,
# checks the archive against the sums, gives it back its stock name
# (export-cef-dir and the cef crate's version check both read the
# name), and unpacks it into <CEF_PATH> with export-cef-dir. A relative
# <CEF_PATH> is resolved against the working directory first, since
# export-cef-dir needs an absolute destination. Prints the archive's
# path on its last line, for ci/cef/same-binary.sh.
#
# There is no fallback: a missing release or asset is an error that
# names the tag. Needs gh (GH_TOKEN in CI), cargo and Python 3.11 or later.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 <release tag> <target> <CEF_PATH>" >&2
  exit 2
fi
tag=$1
target=$2
out=$3
# export-cef-dir canonicalizes the destination's parent, so it must be absolute:
# a relative <CEF_PATH> is made absolute from this directory (its parent created
# first). An absolute path is used as given. `pwd -P` gives the physical path on
# macOS, where /var is a link to /private/var. On Git Bash `pwd` gives the
# /d/a/... form, which MSYS converts for a native exe (the Windows run is not
# verified here).
case $out in
  /* | [A-Za-z]:[\\/]*) ;;
  *)
    mkdir -p "$(dirname -- "$out")"
    out=$(cd "$(dirname -- "$out")" && pwd -P)/$(basename -- "$out") ;;
esac
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

# The work directory is in TMPDIR (a template names it, since mktemp -d with
# none ignores TMPDIR on macOS). The archive's path printed on success lives
# in it, so the directory is removed on every failure and kept on success,
# where the trap is disarmed before the last line.
work=$(mktemp -d "${TMPDIR:-/tmp}/cef-fetch.XXXXXX")
trap 'rm -rf "$work"' EXIT
# gh's own output goes to stderr: stdout carries the archive's path and nothing else.
if ! gh release download "$tag" --dir "$work" --pattern "cef-$target.tar.bz2" --pattern SHA256SUMS >&2; then
  echo "::error::the CEF release $tag, or its cef-$target.tar.bz2, is not there. It is built by the CEF workflow (cef.yml) from ci/cef/pin.toml; a stable build waits for it." >&2
  exit 1
fi
for asset in "cef-$target.tar.bz2" SHA256SUMS; do
  if [ ! -f "$work/$asset" ]; then
    echo "::error::the CEF release $tag holds no $asset. It is built by the CEF workflow (cef.yml) from ci/cef/pin.toml; a stable build waits for it." >&2
    exit 1
  fi
done

sum() {
  if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}
want=$(awk -v name="cef-$target.tar.bz2" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")
got=$(sum "$work/cef-$target.tar.bz2")
if [ -z "$want" ] || [ "$want" != "$got" ]; then
  echo "::error::cef-$target.tar.bz2 of $tag is $got; SHA256SUMS says '${want}'" >&2
  exit 1
fi
echo "cef-$target.tar.bz2 matches SHA256SUMS ($got)" >&2

# Windows runners have python, and a python3 that may be a stub: take
# the first that really is Python 3.11 or later.
python=""
for candidate in python3 python; do
  if "$candidate" -c 'import tomllib' > /dev/null 2>&1; then
    python=$candidate
    break
  fi
done
if [ -z "$python" ]; then
  echo "::error::no Python 3.11 or later on the PATH" >&2
  exit 1
fi
name=$("$python" -I "$here/build.py" name --target "$target")
mv "$work/cef-$target.tar.bz2" "$work/$name"

# export-cef-dir is versioned with the cef crate: install the lock's.
version=$(awk '/^name = "cef"$/ { getline; gsub(/version = |"/, ""); sub(/\+.*/, ""); print; exit }' "$root/Cargo.lock")
cargo install export-cef-dir --version "$version" --locked --root "$work/tools" >&2
rm -rf "$out"
"$work/tools/bin/export-cef-dir" --force --archive "$work/$name" "$out" >&2

if ! grep -q -F "\"$name\"" "$out/archive.json"; then
  echo "::error::$out/archive.json does not name $name" >&2
  cat "$out/archive.json" >&2
  exit 1
fi
echo "CEF $tag for $target is in $out" >&2
trap - EXIT
echo "$work/$name"
