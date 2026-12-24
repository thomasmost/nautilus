#!/usr/bin/env bash
# Trials of ci/cef/resume.sh, the choice a stage makes from the run it
# resumes. Every case runs the real script with a fake gh first on PATH:
# it answers from fixture files in a scratch directory, logs its arguments,
# refuses every write, and never runs the real gh. The recipe checks use the
# real build.py and pin.toml of this checkout.
#
#   bash ci/cef/resume-test.sh          (PYTHON names the Python; python3 by default)
#
# Exit 0 when every row passes; prints one PASS or FAIL line a row.
# Needs bash, jq (for the fake gh's --jq) and Python 3.11 or later.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python3}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
fakebin=$root/bin
mkdir -p "$fakebin"

cat > "$fakebin/gh" <<'FAKE'
#!/usr/bin/env bash
# A fake gh: answers from $FAKE_GH_DIR, logs its arguments to $FAKE_GH_LOG,
# and refuses any method but GET and any command it has no answer for.
set -u
printf '%s\n' "$*" >> "$FAKE_GH_LOG"
dir=$FAKE_GH_DIR
if [ "${1:-}" = run ]; then
  [ "${2:-}" = download ] || { echo "fake gh: no such run command: $*" >&2; exit 98; }
  id=$3
  shift 3
  name=""
  into=""
  while [ $# -gt 0 ]; do
    case $1 in
      --name) name=$2; shift 2 ;;
      --dir) into=$2; shift 2 ;;
      --repo) shift 2 ;;
      *) echo "fake gh: unexpected $1" >&2; exit 97 ;;
    esac
  done
  mkdir -p "$into"
  echo "fake $name of run $id" > "$into/$name.bin"
  exit 0
fi
[ "${1:-}" = api ] || { echo "fake gh: no such command: $*" >&2; exit 98; }
shift
endpoint=""
jq=""
method=GET
while [ $# -gt 0 ]; do
  case $1 in
    -X) method=$2; shift 2 ;;
    -H) shift 2 ;;
    --jq) jq=$2; shift 2 ;;
    --paginate) shift ;;
    -*) echo "fake gh: unexpected flag $1" >&2; exit 97 ;;
    *) endpoint=$1; shift ;;
  esac
done
if [ "$method" != GET ]; then echo "fake gh: refusing a $method" >&2; exit 99; fi
case $endpoint in
  repos/*/actions/runs/*/artifacts) file=$dir/artifacts.json ;;
  repos/*/actions/runs/*) file=$dir/run.json ;;
  repos/*/contents/*)
    path=${endpoint#*/contents/}
    path=${path%%\?ref=*}
    sha=${endpoint##*\?ref=}
    file=$dir/contents/$sha/$path
    ;;
  *) echo "fake gh: no fixture for $endpoint" >&2; exit 96 ;;
esac
if [ ! -f "$file" ]; then echo "HTTP 404: Not Found ($endpoint)" >&2; exit 1; fi
if [ -n "$jq" ]; then jq -r "$jq" < "$file"; else cat "$file"; fi
FAKE
chmod +x "$fakebin/gh"

fails=0
check() {
  if [ "$2" = true ]; then
    echo "PASS $1"
  else
    echo "FAIL $1: ${3:-}"
    fails=$((fails + 1))
  fi
}

# The commit of run 51649356415, the chain built from before this change.
real_sha=58e1a655cc100c561fbd02f4c8f2e5e2a060351c
repo=thomasmost/nautilus
mine=$("$python" -I "$here/build.py" recipe-id)

# A case's fixtures: a run object, the artifacts it left, and the commit's pin.
run_object() {  # dir, path, full name, sha
  mkdir -p "$1"
  printf '{"path":"%s","head_sha":"%s","head_repository":{"full_name":"%s"}}\n' "$2" "$4" "$3" > "$1/run.json"
}
artifacts() {  # dir, then name or name:expired ...
  local dir=$1 items="" sep="" entry name flag
  shift
  for entry in "$@"; do
    name=${entry%%:*}
    flag=false
    if [ "$entry" != "$name" ]; then flag=true; fi
    items="$items$sep{\"name\":\"$name\",\"expired\":$flag}"
    sep=","
  done
  mkdir -p "$dir"
  printf '{"artifacts":[%s]}\n' "$items" > "$dir/artifacts.json"
}
commit_file() {  # dir, sha, path inside the commit, source file
  mkdir -p "$(dirname "$1/contents/$2/$3")"
  cp "$4" "$1/contents/$2/$3"
}

# run_case NAME: runs resume.sh for RESUME and TARGET over the fixtures in
# $root/NAME; sets code, output, log (the fake's arguments) and outdir.
run_case() {
  local dir=$root/$1
  mkdir -p "$dir"
  log=$dir/gh.log
  outdir=$dir/out
  : > "$log"
  : > "$outdir" 2>/dev/null || true
  set +e
  output=$(env -i PATH="$fakebin:$PATH" FAKE_GH_DIR="$dir" FAKE_GH_LOG="$log" \
    GITHUB_OUTPUT="$outdir" REPO="$repo" RESUME="$RESUME" TARGET="$TARGET" \
    WORK="$dir/work" PARTS="$dir/parts" PYTHON="$python" \
    bash "$here/resume.sh" 2>&1)
  code=$?
  set -e
}
downloads() { grep '^run download' "$log" || true; }
outputs() { cat "$outdir"; }

TARGET=macos-arm64

# 1. A run id with a letter is refused before any call.
RESUME=12a
run_case digits
check "a non-digit run id is refused before any call" \
  "$([ "$code" -eq 1 ] && grep -q 'digits only' <<< "$output" && [ ! -s "$log" ] && echo true || echo false)" \
  "code $code, output $output"

# 2. A run of another workflow is refused. 51649356415 is the chain run that
# was built from 58e1a65 (its head_sha); the fixtures keep its shape.
RESUME=51649356415
run_object "$root/path" .github/workflows/ci.yml "$repo" "$real_sha"
artifacts "$root/path" cef-archive-macos-arm64
run_case path
check "a run of another workflow file is refused" \
  "$([ "$code" -eq 1 ] && grep -q 'ran .github/workflows/ci.yml, not' <<< "$output" && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 3. A run in another repository is refused.
run_object "$root/repo" .github/workflows/cef.yml someone/nautilus "$real_sha"
artifacts "$root/repo" cef-archive-macos-arm64
run_case repo
check "a run in another repository is refused" \
  "$([ "$code" -eq 1 ] && grep -q 'ran in someone/nautilus' <<< "$output" && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 4. A run of another recipe is refused, naming both ids; nothing is taken.
run_object "$root/recipe" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/recipe" cef-archive-macos-arm64 cef-tree-macos-arm64-3
sed 's/^recipe = 1$/recipe = 2/' "$here/pin.toml" > "$root/recipe-pin.toml"
commit_file "$root/recipe" "$real_sha" ci/cef/pin.toml "$root/recipe-pin.toml"
theirs=$("$python" -I "$here/build.py" recipe-id --pin "$root/recipe-pin.toml")
run_case recipe
check "a run of another recipe is refused, and both ids are named" \
  "$([ "$code" -eq 1 ] && grep -q "$theirs" <<< "$output" && grep -q "$mine" <<< "$output" && grep -q 'must be of the same recipe' <<< "$output" && [ -z "$(downloads)" ] && [ ! -s "$outdir" ] && echo true || echo false)" \
  "code $code, output $output"

# 5. The same recipe, with other comments and whitespace, is taken: the archive.
run_object "$root/archive" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/archive" cef-archive-macos-x64 cef-archive-macos-arm64
{
  echo "# a note added by a later commit"
  sed 's/^# Files under/# Reworded in a later commit: Files under/; s/^recipe = 1$/recipe   =   1   # the same/' "$here/pin.toml"
  echo
  echo "# a trailing note"
} > "$root/archive-pin.toml"
commit_file "$root/archive" "$real_sha" ci/cef/pin.toml "$root/archive-pin.toml"
run_case archive
check "the same recipe is taken, and the finished archive is downloaded" \
  "$([ "$code" -eq 0 ] && grep -q '^status=done$' "$outdir" && grep -q -- '--name cef-archive-macos-arm64' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, outputs $(outputs), downloads $(downloads)"

# 6. Trees 2, 9 and 10 of this target, and another target's: the newest, 10.
run_object "$root/trees" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/trees" cef-tree-macos-arm64-2 cef-tree-macos-arm64-9 cef-tree-macos-arm64-10 cef-tree-macos-x64-11
commit_file "$root/trees" "$real_sha" ci/cef/pin.toml "$here/pin.toml"
run_case trees
check "the newest saved tree of the target is taken (10, not 9 or 2)" \
  "$([ "$code" -eq 0 ] && grep -q '^kind=tree$' "$outdir" && grep -q -- '--name cef-tree-macos-arm64-10 ' <<< "$(downloads)" && [ "$(downloads | wc -l | tr -d ' ')" -eq 1 ] && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 7. Only other targets' artifacts: nothing is taken, and the chain starts afresh.
run_object "$root/others" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/others" cef-archive-macos-x64 cef-tree-windows-x64-4 cef-tree-macos-x64-7
commit_file "$root/others" "$real_sha" ci/cef/pin.toml "$here/pin.toml"
run_case others
check "other targets' artifacts are ignored: the chain starts afresh" \
  "$([ "$code" -eq 0 ] && grep -q 'starting afresh' <<< "$output" && [ ! -s "$outdir" ] && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 8. Expired artifacts are ignored: an expired archive and the expired tree 5 are not taken; tree 4 is.
run_object "$root/expired" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/expired" cef-archive-macos-arm64:expired cef-tree-macos-arm64-5:expired cef-tree-macos-arm64-4
commit_file "$root/expired" "$real_sha" ci/cef/pin.toml "$here/pin.toml"
run_case expired
check "expired artifacts are ignored: tree 4 is taken, not the expired archive or tree 5" \
  "$([ "$code" -eq 0 ] && grep -q '^kind=tree$' "$outdir" && grep -q -- '--name cef-tree-macos-arm64-4 ' <<< "$(downloads)" && ! grep -q 'cef-archive' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 9. Nothing left, the recipe the same: the chain starts afresh.
run_object "$root/nothing" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/nothing"
commit_file "$root/nothing" "$real_sha" ci/cef/pin.toml "$here/pin.toml"
run_case nothing
check "nothing left for the target: the chain starts afresh" \
  "$([ "$code" -eq 0 ] && grep -q 'starting afresh' <<< "$output" && [ ! -s "$outdir" ] && echo true || echo false)" \
  "code $code, output $output"

# 10. A commit with no pin is refused.
run_object "$root/nopin" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/nopin" cef-archive-macos-arm64
run_case nopin
check "a run whose commit has no pin is refused" \
  "$([ "$code" -eq 1 ] && grep -q 'no readable ci/cef/pin.toml' <<< "$output" && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 11. A pin that lists a patch the commit does not have is refused.
run_object "$root/patch" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/patch" cef-archive-macos-arm64
sed 's/^patches = \[\]$/patches = ["lto.patch"]/' "$here/pin.toml" > "$root/patch-pin.toml"
commit_file "$root/patch" "$real_sha" ci/cef/pin.toml "$root/patch-pin.toml"
run_case patch
check "a listed patch the commit lacks is refused" \
  "$([ "$code" -eq 1 ] && grep -q 'lists patch lto.patch, which the commit does not have' <<< "$output" && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 12. Every call the script made was a read, except gh run download.
run_case nothing
check "the calls are reads, and run download is the only other" \
  "$([ "$(grep -c -v -E '^(api |run download )' "$log" || true)" -eq 0 ] && echo true || echo false)" \
  "unexpected calls in $log"

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
