#!/usr/bin/env bash
# Check and complete the files of a CEF release.
#
#   ci/cef/release-files.sh <dir>
#
# <dir> holds what the three chains uploaded (per target: the archive
# under its plain name, args-<target>.gn, ffmpeg-revision-<target>.txt).
# Fails, naming what is missing, unless all three targets are whole;
# then adds the pin and SHA256SUMS over everything. Prints the files'
# names, one a line.
set -euo pipefail

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: $0 <dir>" >&2
  exit 2
fi
dir=$1
here=$(cd "$(dirname "$0")" && pwd)

missing=0
for target in macos-arm64 macos-x64 windows-x64; do
  for file in "cef-$target.tar.bz2" "args-$target.gn" "ffmpeg-revision-$target.txt"; do
    if [ ! -s "$dir/$file" ]; then
      echo "::error::$file is not there: the $target chain did not finish" >&2
      missing=1
    fi
  done
done
[ "$missing" -eq 0 ] || exit 1

cp "$here/pin.toml" "$dir/pin.toml"
cd "$dir"
rm -f SHA256SUMS
if command -v sha256sum > /dev/null 2>&1; then
  sha256sum cef-*.tar.bz2 args-*.gn ffmpeg-revision-*.txt pin.toml > SHA256SUMS
else
  shasum -a 256 cef-*.tar.bz2 args-*.gn ffmpeg-revision-*.txt pin.toml > SHA256SUMS
fi
ls
