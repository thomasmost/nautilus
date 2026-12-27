#!/usr/bin/env bash
# Trials of ci/stable-latest.sh, the decision of ci.yml's Release step on the
# stable branch: whether this run's release is marked "latest", and which
# stable release its notes start from. Each row feeds the release tags as
# `gh release list` names them (newest first, other kinds among them) and a
# run number, and checks the two lines the script prints.
#
#   bash ci/stable-latest-test.sh
#
# Exit 0 when every row passes. Needs bash only.
set -eo pipefail

here=$(cd "$(dirname "$0")" && pwd)
fails=0
rows=0

# row NAME TAGS RUN WANT_LATEST WANT_PREVIOUS: TAGS is printf %b text, one
# tag a line; WANT_PREVIOUS is empty for none.
row() {
  local name=$1 tags=$2 run=$3 want_latest=$4 want_previous=$5 got expected
  rows=$((rows + 1))
  if ! got=$(printf '%b' "$tags" | bash "$here/stable-latest.sh" "$run" 2>&1); then
    echo "FAIL $name: the script exited non-zero: $got"
    fails=$((fails + 1))
    return
  fi
  expected=$(printf 'latest=%s\nprevious=%s' "$want_latest" "$want_previous")
  if [ "$got" = "$expected" ]; then
    echo "PASS $name"
  else
    echo "FAIL $name: want $(tr '\n' ' ' <<< "$expected"), got $(tr '\n' ' ' <<< "$got")"
    fails=$((fails + 1))
  fi
}

# An older rerun does not take "latest"; its notes start from the newest
# stable release below it.
row "an older rerun is not latest, and its notes start below it" \
  'stable-137\nstable-130\nbuild-140\nchannel-developer\n' 135 false stable-130
# A rerun of the newest stable run re-creates its release and keeps "latest".
row "the same number is latest, and its notes start below itself" \
  'stable-137\nstable-130\nbuild-140\nchannel-developer\n' 137 true stable-130
# A newer run is latest, and its notes start from the newest stable release.
row "a newer run is latest, and its notes start from the newest" \
  'stable-137\nstable-130\nbuild-140\nchannel-developer\n' 140 true stable-137
# No stable release yet: the first stable run is latest, with no start tag.
row "no stable release yet: latest, with no start tag" \
  'build-100\nchannel-developer\n' 100 true ''
row "no releases at all: latest, with no start tag" '' 7 true ''
# A malformed stable tag is ignored: it is neither the newest nor a start.
row "a malformed tag beside the newest is ignored (newer run)" \
  'stable-abc\nstable-9x\nstable-137.1\nstable-\nstable-137\n' 138 true stable-137
row "a malformed tag is not the newest (older run)" \
  'stable-abc\nstable-9x\nstable-137.1\nstable-\nstable-137\n' 136 false ''
# The newest is the highest number, not the last name in the text order.
row "the newest is 137 by number, not 99 by text" 'stable-99\nstable-137\n' 120 false stable-99
# A rerun of the oldest stable run: no stable release below it.
row "a rerun below every stable release has no start tag" 'stable-130\nstable-137\n' 100 false ''
# The last line counts without a final newline: printf '%b' sends none here.
row "the last tag counts without a final newline" 'stable-130\nstable-200' 150 false stable-130
# A tag that only ends in stable-N is not a stable tag.
row "a tag that only ends in stable-N is ignored" 'xstable-200\nstable-137\n' 138 true stable-137

if [ "$fails" -eq 0 ]; then
  echo "RESULT PASS ($rows rows)"
  exit 0
fi
echo "RESULT FAIL ($fails of $rows rows)"
exit 1
