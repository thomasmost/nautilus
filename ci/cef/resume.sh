#!/usr/bin/env bash
# Decide what stage 1 of a CEF chain carries over from the run it resumes
# (cef.yml's resume_run_id), and write the choice to $GITHUB_OUTPUT:
#
#   status=done   the run finished this target: its archive is downloaded
#                 to $WORK/publish, and the stage does no build
#   kind=tree     the run saved a tree of this target: the newest one is
#                 downloaded to $PARTS, and the stage restores it
#   (neither)     the run left nothing unexpired for this target: the chain
#                 starts afresh, with a ::warning:: that says so
#
# Refused (::error::, exit 1) unless the run is cef.yml's run in this
# repository, and was built from this checkout's recipe: build.py's
# recipe-id of the run's commit must equal this checkout's. A resume never
# starts afresh silently. The run's own files are read through the API at
# the run's commit; the only other call is `gh run download`.
#
# Environment: RESUME (the run id, digits only), TARGET, REPO (owner/name),
# WORK, PARTS, GITHUB_OUTPUT. PYTHON names the Python to run build.py with
# (python by default). Trials, with a fake gh first on PATH:
# ci/cef/resume-test.sh.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python}
: "${RESUME:?RESUME is not set}" "${TARGET:?TARGET is not set}" "${REPO:?REPO is not set}"
: "${WORK:?WORK is not set}" "${PARTS:?PARTS is not set}" "${GITHUB_OUTPUT:?GITHUB_OUTPUT is not set}"

# Passed in, never written into the script: the input is text.
if [[ ! $RESUME =~ ^[0-9]+$ ]]; then
  echo "::error::resume_run_id must be a run id (digits only), not '$RESUME'"
  exit 1
fi

run="repos/$REPO/actions/runs/$RESUME"
path=$(gh api "$run" --jq '.path // ""') || { echo "::error::run $RESUME could not be read"; exit 1; }
full=$(gh api "$run" --jq '.head_repository.full_name // ""') || { echo "::error::run $RESUME could not be read"; exit 1; }
sha=$(gh api "$run" --jq '.head_sha // ""') || { echo "::error::run $RESUME could not be read"; exit 1; }
if [ "$path" != ".github/workflows/cef.yml" ]; then
  echo "::error::run $RESUME ran $path, not .github/workflows/cef.yml: only a CEF run resumes"
  exit 1
fi
if [ "$full" != "$REPO" ]; then
  echo "::error::run $RESUME ran in $full, not in $REPO"
  exit 1
fi
if [[ ! $sha =~ ^[0-9a-f]{40}$ ]]; then
  echo "::error::run $RESUME names no commit (head_sha is '$sha')"
  exit 1
fi

# The recipe: the run's pin and the patches it lists, read at its commit,
# and this checkout's, compared by build.py's digest.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# build.py's lines are LF, but a Python that writes CR LF (Windows text
# mode) would leave a CR in each captured line: every line read here has
# its CRs taken off.
mine=$("$python" -I "$here/build.py" recipe-id) || { echo "::error::this checkout's recipe has no digest"; exit 1; }
mine=${mine//$'\r'/}
theirs_dir=$tmp/recipe
mkdir -p "$theirs_dir/patches"
raw() {
  gh api -H 'Accept: application/vnd.github.raw' "repos/$REPO/contents/$1?ref=$sha"
}
if ! raw ci/cef/pin.toml > "$theirs_dir/pin.toml"; then
  echo "::error::run $RESUME's commit $sha has no readable ci/cef/pin.toml"
  exit 1
fi
if ! patches=$("$python" -I "$here/build.py" patch-names --pin "$theirs_dir/pin.toml"); then
  echo "::error::run $RESUME's ci/cef/pin.toml is not a pin this checkout reads"
  exit 1
fi
patches=${patches//$'\r'/}
while IFS= read -r patch; do
  [ -n "$patch" ] || continue
  if [[ ! $patch =~ ^[A-Za-z0-9._-]+$ ]]; then
    echo "::error::run $RESUME's pin lists a patch with an odd name: '$patch'"
    exit 1
  fi
  if ! raw "ci/cef/patches/$patch" > "$theirs_dir/patches/$patch"; then
    echo "::error::run $RESUME's commit $sha lists patch $patch, which the commit does not have"
    exit 1
  fi
done <<< "$patches"
theirs=$("$python" -I "$here/build.py" recipe-id --pin "$theirs_dir/pin.toml") \
  || { echo "::error::run $RESUME's recipe has no digest"; exit 1; }
theirs=${theirs//$'\r'/}
if [ "$theirs" != "$mine" ]; then
  echo "::error::run $RESUME (commit $sha) was built from recipe $theirs; this commit's recipe is $mine. A resume must be of the same recipe. To start afresh, run cef.yml without resume_run_id"
  exit 1
fi
echo "run $RESUME (commit $sha) was built from this commit's recipe, $mine"

# What the run left, unexpired: the archive, else the newest tree of this target.
names=$(gh api "repos/$REPO/actions/runs/$RESUME/artifacts" --paginate \
  --jq '.artifacts[] | select(.expired == false) | .name') \
  || { echo "::error::the artifacts of run $RESUME could not be listed"; exit 1; }
if grep -q -x -F "cef-archive-$TARGET" <<< "$names"; then
  echo "run $RESUME finished $TARGET: taking its archive"
  mkdir -p "$WORK/publish"
  gh run download "$RESUME" --repo "$REPO" --name "cef-archive-$TARGET" --dir "$WORK/publish"
  ls -l "$WORK/publish"
  echo "status=done" >> "$GITHUB_OUTPUT"
  exit 0
fi
# The stage number is the name's last field, whatever the target's hyphens:
# the newest is the largest number.
tree=$(awk -v p="cef-tree-$TARGET-" \
  'index($0, p) == 1 && substr($0, length(p) + 1) ~ /^[0-9]+$/ { print substr($0, length(p) + 1) "\t" $0 }' \
  <<< "$names" | sort -n -k1,1 | tail -1 | cut -f2- || true)
if [ -n "$tree" ]; then
  echo "resuming from $tree of run $RESUME"
  mkdir -p "$PARTS"
  gh run download "$RESUME" --repo "$REPO" --name "$tree" --dir "$PARTS"
  echo "kind=tree" >> "$GITHUB_OUTPUT"
else
  echo "::warning::run $RESUME left nothing unexpired for $TARGET: starting afresh"
fi
