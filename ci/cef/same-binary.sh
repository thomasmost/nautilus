#!/usr/bin/env bash
# Is the CEF binary in a package the one in a CEF archive?
#
#   ci/cef/same-binary.sh <archive.tar.bz2> <packaged binary>
#
# <packaged binary> is libcef.dll, or the framework's binary inside
# the macOS bundle. cef-dll-sys downloads the stock CEF without a word
# when it rejects CEF_PATH, and a build against it looks the same from
# outside: this is what tells them apart.
#
# A DLL is compared by SHA-256. The macOS bundle is signed, which
# rewrites the framework's binary, so that one is compared by its
# Mach-O UUID, the linker's id of what it linked, which signing keeps.
# Exit status: 0 the same, 1 not, 2 bad usage.
set -euo pipefail

if [ "$#" -ne 2 ] || [ ! -f "$1" ] || [ ! -f "$2" ]; then
  echo "usage: $0 <archive.tar.bz2> <packaged binary>" >&2
  exit 2
fi
archive=$1
packaged=$2
top=$(basename "$archive" .tar.bz2)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$packaged" in
  *.dll)
    member="$top/Release/libcef.dll"
    id() {
      if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
    }
    kind="SHA-256"
    ;;
  *)
    member="$top/Release/Chromium Embedded Framework.framework/Chromium Embedded Framework"
    # Every slice's UUID with its architecture, sorted: a universal binary
    # has one a slice, and a file dwarfdump does not read has none (an
    # empty id, which is refused below, not a failed script).
    id() { dwarfdump --uuid "$1" 2> /dev/null | awk '/^UUID: / { print $2, $3 }' | sort | paste -sd ' ' - || true; }
    kind="Mach-O UUID"
    ;;
esac

if ! tar -xjOf "$archive" "$member" > "$tmp/archived"; then
  echo "::error::$(basename "$archive") has no $member"
  exit 1
fi
theirs=$(id "$tmp/archived")
ours=$(id "$packaged")
echo "$kind of the archive's binary:  $theirs"
echo "$kind of the packaged binary:   $ours"
if [ -z "$theirs" ] || [ -z "$ours" ]; then
  echo "::error::no $kind to compare: the archive's binary or the packaged file has none"
  exit 1
fi
if [ "$theirs" != "$ours" ]; then
  echo "::error::the packaged CEF is not the one in $(basename "$archive")"
  exit 1
fi
echo "the packaged CEF is the archive's"
