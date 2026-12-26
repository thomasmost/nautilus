#!/usr/bin/env bash
# The release notes of the CEF release, as Markdown on stdout.
#
#   ci/cef/release-notes.sh <dir>
#
# <dir> is the release's files (release-files.sh has added pin.toml to it):
# pin.toml and ffmpeg-revision-<target>.txt for each target. Each revision
# is a link to its commit in Chromium's third_party/ffmpeg, one or several.
# The CEF and Chromium versions are read by build.py's parser of the pin.
# Exits 1 when a revision is not a commit id, or the pin is not usable (a
# version is missing, empty or not a version); nothing is printed then.
set -euo pipefail

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: $0 <dir>" >&2
  exit 2
fi
dir=$1
here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python3}
errfile=$(mktemp)
trap 'rm -f "$errfile"' EXIT
# Each read gives build.py's own reason when it fails (its first line, without
# the "[cef] FAILED: " prefix): a missing or mistyped key fails the first
# read, whichever field it is; a value that is not a version fails the read
# of its own field.
pin_unusable() {
  local reason
  reason=$(sed 's/^\[cef\] FAILED: //' "$errfile" | head -n 1)
  echo "::error::the release's pin.toml is not usable: $reason" >&2
  exit 1
}
cef=$("$python" -I "$here/build.py" pin-value cef_version --pin "$dir/pin.toml" 2> "$errfile") || pin_unusable
chromium=$("$python" -I "$here/build.py" pin-value chromium --pin "$dir/pin.toml" 2> "$errfile") || pin_unusable

links=""
count=0
while IFS= read -r rev; do
  if [[ ! $rev =~ ^[0-9a-f]{40}$ ]]; then
    echo "not a commit id in the FFmpeg revision files: '$rev'" >&2
    exit 1
  fi
  link="[$rev](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev)"
  if [ "$count" -eq 0 ]; then
    links=$link
  else
    links="$links, $link"
  fi
  count=$((count + 1))
done < <(awk '{ sub(/\r$/, ""); print }' "$dir"/ffmpeg-revision-*.txt | sort -u)
# (awk: a revision file written on Windows ends its line with CR LF, and a
# file with no final newline is still a line of its own.)
if [ "$count" -eq 0 ]; then
  echo "no FFmpeg revision in $dir" >&2
  exit 1
fi
noun=revision
if [ "$count" -gt 1 ]; then
  noun=revisions
fi

cat <<EOF
CEF $cef (Chromium $chromium), built from source by this repository's CEF workflow with the stock distribution's arguments plus \`proprietary_codecs=true ffmpeg_branding=Chrome\`: H.264 video and AAC audio. Nautilus's stable channel is built against it.

Each archive is a minimal CEF distribution under a plain name; its stock name is the one \`ci/cef/build.py name --target <target>\` prints. \`args-<target>.gn\` are the build arguments, \`pin.toml\` the recipe's input, \`SHA256SUMS\` the sums of all of them.

FFmpeg is compiled in, under the LGPL 2.1 or later, from Chromium's \`third_party/ffmpeg\` at $noun $links. Third-party notices are \`CREDITS.html\` in each archive; CEF's licence is \`LICENSE.txt\` there. H.264 and AAC are covered by patents; whoever distributes a build is responsible for the licences.
EOF
