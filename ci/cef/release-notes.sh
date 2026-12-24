#!/usr/bin/env bash
# The release notes of the CEF release, as Markdown on stdout.
#
#   ci/cef/release-notes.sh <dir>
#
# <dir> is the release's files (release-files.sh has added pin.toml to it):
# pin.toml and ffmpeg-revision-<target>.txt for each target. Each revision
# is a link to its commit in Chromium's third_party/ffmpeg, one or several.
# The CEF and Chromium versions are read by build.py's parser of the pin.
# Exits 1 when a revision is not a commit id, or a version is missing or empty.
set -euo pipefail

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: $0 <dir>" >&2
  exit 2
fi
dir=$1
here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python3}
cef=$("$python" -I "$here/build.py" pin-value cef_version --pin "$dir/pin.toml") \
  || { echo "::error::the release's pin.toml has no usable cef_version" >&2; exit 1; }
chromium=$("$python" -I "$here/build.py" pin-value chromium --pin "$dir/pin.toml") \
  || { echo "::error::the release's pin.toml has no usable chromium" >&2; exit 1; }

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
done < <(sort -u "$dir"/ffmpeg-revision-*.txt)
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
