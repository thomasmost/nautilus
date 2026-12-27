#!/usr/bin/env bash
# The two decisions of ci.yml's Release step on the stable branch, from the
# release tags of the repository and this run's number:
#
#   latest     true unless a stable release with a higher number exists: a
#              rerun of an older run must not take "latest" back.
#   previous   the newest stable release with a lower number than this run's,
#              where the notes of this run start; empty when there is none.
#
# Usage, with the tags on standard input, one a line:
#
#   printf '%s\n' "$tags" | bash ci/stable-latest.sh "$RUN_NUMBER"
#
# It prints `latest=true|false` and `previous=<tag>` (the tag empty for none)
# and exits 0. A tag that is not `stable-` and digits is ignored, and so is
# any other release. The run number must be digits, else the script exits 1.
# ci/stable-latest-test.sh holds its rows.
set -eo pipefail

run=${1:-}
if ! [[ "$run" =~ ^[0-9]+$ ]]; then
  echo "stable-latest.sh: the run number is not digits: '$run'" >&2
  exit 1
fi

newest=-1
previous_tag=""
previous=-1
while IFS= read -r tag || [ -n "$tag" ]; do
  [[ "$tag" =~ ^stable-([0-9]+)$ ]] || continue
  n=$((10#${BASH_REMATCH[1]}))
  if [ "$n" -gt "$newest" ]; then
    newest=$n
  fi
  if [ "$n" -lt "$run" ] && [ "$n" -gt "$previous" ]; then
    previous=$n
    previous_tag=$tag
  fi
done

latest=true
if [ "$newest" -gt "$run" ]; then
  latest=false
fi
printf 'latest=%s\nprevious=%s\n' "$latest" "$previous_tag"
