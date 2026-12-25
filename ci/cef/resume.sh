#!/usr/bin/env bash
# Decide what stage 1 of a CEF chain carries over from the runs it resumes
# (cef.yml's resume_run_id: run ids separated by commas and/or spaces, the
# order given being the preference), and write the choice to $GITHUB_OUTPUT:
#
#   status=done   the first listed run that holds this target's unexpired
#                 archive is downloaded to $WORK/publish, and the stage does
#                 no build
#   kind=tree     else the first listed run that holds an unexpired tree of
#                 this target: its newest is downloaded to $PARTS, and the
#                 stage restores it
#   (neither)     no listed run left anything unexpired for this target: the
#                 chain starts afresh, with a ::warning:: that names them all
#
# Refused (::error::, exit 1) when a listed run is not cef.yml's run in this
# repository, or was built from a recipe other than this checkout's: build.py's
# recipe-id of the run's commit must equal this checkout's. Every listed run is
# checked before any is chosen, so one bad id refuses the whole resume; a
# resume never starts afresh silently. The runs' own files are read through the
# API at each run's commit; the only other call is `gh run download`.
#
# Environment: RESUME (the run ids), TARGET, REPO (owner/name), WORK, PARTS,
# GITHUB_OUTPUT. PYTHON names the Python to run build.py with (python by
# default). Trials, with a fake gh first on PATH: ci/cef/resume-test.sh.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python}
: "${RESUME:?RESUME is not set}" "${TARGET:?TARGET is not set}" "${REPO:?REPO is not set}"
: "${WORK:?WORK is not set}" "${PARTS:?PARTS is not set}" "${GITHUB_OUTPUT:?GITHUB_OUTPUT is not set}"

# The ids, in the order given, joined by commas. Passed in, never written into
# the script: the input is text.
ids=$(sed 's/[, ][, ]*/,/g; s/^,//; s/,$//' <<< "$RESUME")
if [ -z "$ids" ]; then
  echo "::error::resume_run_id names no run: give run ids (digits only), separated by commas or spaces"
  exit 1
fi
bad=$(tr ',' '\n' <<< "$ids" | grep -v -x -E '[0-9]+' | paste -sd ' ' - || true)
if [ -n "$bad" ]; then
  echo "::error::resume_run_id must be run ids (digits only, separated by commas or spaces), not '$bad' in '$RESUME'"
  exit 1
fi
count=$(tr ',' '\n' <<< "$ids" | wc -l | tr -d ' ')

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# build.py's lines are LF, but a Python that writes CR LF (Windows text mode) would
# leave a CR in each captured line: every line read here has its CRs taken off.
mine=$("$python" -I "$here/build.py" recipe-id) || { echo "::error::this checkout's recipe has no digest"; exit 1; }
mine=${mine//$'\r'/}

# Every listed run is validated, and its unexpired artifacts are listed to a
# file of its own, before any is chosen.
while IFS= read -r run_id; do
  run="repos/$REPO/actions/runs/$run_id"
  path=$(gh api "$run" --jq '.path // ""') || { echo "::error::run $run_id could not be read"; exit 1; }
  full=$(gh api "$run" --jq '.head_repository.full_name // ""') || { echo "::error::run $run_id could not be read"; exit 1; }
  sha=$(gh api "$run" --jq '.head_sha // ""') || { echo "::error::run $run_id could not be read"; exit 1; }
  if [ "$path" != ".github/workflows/cef.yml" ]; then
    echo "::error::run $run_id ran $path, not .github/workflows/cef.yml: only a CEF run resumes"
    exit 1
  fi
  if [ "$full" != "$REPO" ]; then
    echo "::error::run $run_id ran in $full, not in $REPO"
    exit 1
  fi
  if [[ ! $sha =~ ^[0-9a-f]{40}$ ]]; then
    echo "::error::run $run_id names no commit (head_sha is '$sha')"
    exit 1
  fi

  # The recipe: the run's pin and the patches it lists, read at its commit,
  # and this checkout's, compared by build.py's digest.
  theirs_dir=$tmp/recipe-$run_id
  mkdir -p "$theirs_dir/patches"
  raw() {
    gh api -H 'Accept: application/vnd.github.raw' "repos/$REPO/contents/$1?ref=$sha"
  }
  if ! raw ci/cef/pin.toml > "$theirs_dir/pin.toml"; then
    echo "::error::run $run_id's commit $sha has no readable ci/cef/pin.toml"
    exit 1
  fi
  if ! patches=$("$python" -I "$here/build.py" patch-names --pin "$theirs_dir/pin.toml"); then
    echo "::error::run $run_id's ci/cef/pin.toml is not a pin this checkout reads"
    exit 1
  fi
  patches=${patches//$'\r'/}
  while IFS= read -r patch; do
    [ -n "$patch" ] || continue
    if [[ ! $patch =~ ^[A-Za-z0-9._-]+$ ]]; then
      echo "::error::run $run_id's pin lists a patch with an odd name: '$patch'"
      exit 1
    fi
    if ! raw "ci/cef/patches/$patch" > "$theirs_dir/patches/$patch"; then
      echo "::error::run $run_id's commit $sha lists patch $patch, which the commit does not have"
      exit 1
    fi
  done <<< "$patches"
  theirs=$("$python" -I "$here/build.py" recipe-id --pin "$theirs_dir/pin.toml") \
    || { echo "::error::run $run_id's recipe has no digest"; exit 1; }
  theirs=${theirs//$'\r'/}
  if [ "$theirs" != "$mine" ]; then
    echo "::error::run $run_id (commit $sha) was built from recipe $theirs; this commit's recipe is $mine. A resume must be of the same recipe. To start afresh, run cef.yml without resume_run_id"
    exit 1
  fi
  echo "run $run_id (commit $sha) was built from this commit's recipe, $mine"

  names=$(gh api "repos/$REPO/actions/runs/$run_id/artifacts" --paginate \
    --jq '.artifacts[] | select(.expired == false) | .name') \
    || { echo "::error::the artifacts of run $run_id could not be listed"; exit 1; }
  printf '%s\n' "$names" > "$tmp/names-$run_id"
done < <(tr ',' '\n' <<< "$ids")

# The first listed run with this target's archive, else the first listed run
# with a tree of it. The stage number is the name's last field, whatever the
# target's hyphens: the newest tree is the one with the largest number.
winner=""
kind=""
while IFS= read -r run_id; do
  if grep -q -x -F "cef-archive-$TARGET" "$tmp/names-$run_id"; then
    winner=$run_id
    kind=archive
    break
  fi
done < <(tr ',' '\n' <<< "$ids")
if [ -z "$winner" ]; then
  while IFS= read -r run_id; do
    tree=$(awk -v p="cef-tree-$TARGET-" \
      'index($0, p) == 1 && substr($0, length(p) + 1) ~ /^[0-9]+$/ { print substr($0, length(p) + 1) "\t" $0 }' \
      "$tmp/names-$run_id" | sort -n -k1,1 | tail -1 | cut -f2- || true)
    if [ -n "$tree" ]; then
      winner=$run_id
      kind=tree
      break
    fi
  done < <(tr ',' '\n' <<< "$ids")
fi

case $kind in
  archive)
    echo "run $winner finished $TARGET: taking its archive, the first listed run that holds one (runs in order: $ids)"
    mkdir -p "$WORK/publish"
    gh run download "$winner" --repo "$REPO" --name "cef-archive-$TARGET" --dir "$WORK/publish"
    ls -l "$WORK/publish"
    echo "status=done" >> "$GITHUB_OUTPUT"
    ;;
  tree)
    echo "resuming from $tree of run $winner: no listed run holds the archive of $TARGET, and this is the first listed run with a tree of it (runs in order: $ids)"
    mkdir -p "$PARTS"
    gh run download "$winner" --repo "$REPO" --name "$tree" --dir "$PARTS"
    echo "kind=tree" >> "$GITHUB_OUTPUT"
    ;;
  *)
    if [ "$count" -eq 1 ]; then
      echo "::warning::run $ids left nothing unexpired for $TARGET: starting afresh"
    else
      echo "::warning::runs $ids (in that order) left nothing unexpired for $TARGET: starting afresh"
    fi
    ;;
esac
