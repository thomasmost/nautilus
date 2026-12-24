#!/usr/bin/env bash
# Trials of ci/cef/resume.sh, the choice a stage makes from the run it
# resumes. Every case runs the real script with a fake gh first on PATH:
# it answers from fixture files in a scratch directory, logs its arguments,
# refuses every write, and never runs the real gh.
#
# Each case's checkout is a scratch copy of this directory's build.py and
# resume.sh, beside a pin and patches of the test's own (pin_text, checkout),
# so the trials never read the live pin: whatever it lists, they pass.
#
#   bash ci/cef/resume-test.sh          (PYTHON names the Python; python3 by default)
#
# Exit 0 when every row passes; prints one PASS or FAIL line a row.
# Needs bash, jq (for the fake gh's --jq) and Python 3.11 or later.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python3}
interp=$python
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

# pin_text RECIPE [PATCH ...]: a complete pin of the test's own, listing the patches.
pin_text() {
  local recipe=$1 list="" sep="" name
  shift
  for name in "$@"; do
    list="$list$sep\"$name\""
    sep=", "
  done
  cat <<PIN
cef_version = "156.0.31"
cef_commit = "e603d97dd5cb8b0e37d8f1daa2bc5c7eab1aa7a5"
branch = 8078
chromium = "156.0.8078.100"
stock_year = 2026
automate_git_blob = "9c0a6695396ae8397a17c4a406ae8f9becf1fa29"
recipe = $recipe
gn_defines = "is_official_build=true proprietary_codecs=true ffmpeg_branding=Chrome symbol_level=0"
patches = [$list]
PIN
}

# checkout NAME RECIPE [PATCH ...]: a checkout of the case, $root/NAME/ci/cef,
# with this directory's build.py and resume.sh, the pin_text pin, and each
# patch it lists (its bytes: "the patch NAME"). Sets cef to that directory.
checkout() {
  local name=$1 recipe=$2 patch
  shift 2
  cef=$root/$name/ci/cef
  mkdir -p "$cef/patches"
  cp "$here/build.py" "$here/resume.sh" "$cef/"
  pin_text "$recipe" "$@" > "$cef/pin.toml"
  for patch in "$@"; do
    printf 'the patch %s\n' "$patch" > "$cef/patches/$patch"
  done
}

# A case's fixtures: a run object, the artifacts it left, and the commit's files.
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

# run_case NAME: runs resume.sh of cef for RESUME and TARGET over the fixtures
# in $root/NAME; PYTHON is interp. Sets code, output, log (the fake's
# arguments) and outdir.
run_case() {
  local dir=$root/$1
  mkdir -p "$dir"
  log=$dir/gh.log
  outdir=$dir/out
  : > "$log"
  : > "$outdir"
  set +e
  output=$(env -i PATH="$fakebin:$PATH" FAKE_GH_DIR="$dir" FAKE_GH_LOG="$log" \
    GITHUB_OUTPUT="$outdir" REPO="$repo" RESUME="$RESUME" TARGET="$TARGET" \
    WORK="$dir/work" PARTS="$dir/parts" PYTHON="$interp" REAL_PY="$python" \
    bash "$cef/resume.sh" 2>&1)
  code=$?
  set -e
}
downloads() { grep '^run download' "$log" || true; }
outputs() { cat "$outdir"; }

TARGET=macos-arm64
checkout plain 1
plain_pin=$root/plain-pin.toml
pin_text 1 > "$plain_pin"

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
pin_text 2 > "$root/recipe-pin.toml"
commit_file "$root/recipe" "$real_sha" ci/cef/pin.toml "$root/recipe-pin.toml"
theirs=$("$python" -I "$cef/build.py" recipe-id --pin "$root/recipe-pin.toml")
mine=$("$python" -I "$cef/build.py" recipe-id)
run_case recipe
check "a run of another recipe is refused, and both ids are named" \
  "$([ "$code" -eq 1 ] && grep -q "$theirs" <<< "$output" && grep -q "$mine" <<< "$output" && grep -q 'must be of the same recipe' <<< "$output" && [ -z "$(downloads)" ] && [ ! -s "$outdir" ] && echo true || echo false)" \
  "code $code, output $output"

# 5. The same recipe, with other comments and whitespace, is taken: the archive.
run_object "$root/archive" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/archive" cef-archive-macos-x64 cef-archive-macos-arm64
{
  echo "# a note added by a later commit"
  { echo "# Files under ci/cef are the recipe's input"; cat "$plain_pin"; } |
    sed 's/^# Files under/# Reworded in a later commit: Files under/; s/^recipe = 1$/recipe   =   1   # the same/; s/^cef_version = /cef_version    =  /'
  echo
  echo "# a trailing note"
} > "$root/archive-pin.toml"
# Each substitution must have changed its line: the reworded comment, the respaced recipe and version.
check "the archive's pin has the reworded comment and the respaced fields" \
  "$(grep -Fxq '# Reworded in a later commit: Files under ci/cef are the recipe'"'"'s input' "$root/archive-pin.toml" \
    && grep -Fxq 'recipe   =   1   # the same' "$root/archive-pin.toml" \
    && grep -Fxq 'cef_version    =  "156.0.31"' "$root/archive-pin.toml" && echo true || echo false)" \
  "$(cat "$root/archive-pin.toml")"
commit_file "$root/archive" "$real_sha" ci/cef/pin.toml "$root/archive-pin.toml"
run_case archive
check "the same recipe, with other comments and whitespace, is taken, and the finished archive is downloaded" \
  "$([ "$code" -eq 0 ] && grep -q '^status=done$' "$outdir" && grep -q -- '--name cef-archive-macos-arm64' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, outputs $(outputs), downloads $(downloads)"

# 6. Trees 2, 9 and 10 of this target, and another target's: the newest, 10.
run_object "$root/trees" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/trees" cef-tree-macos-arm64-2 cef-tree-macos-arm64-9 cef-tree-macos-arm64-10 cef-tree-macos-x64-11
commit_file "$root/trees" "$real_sha" ci/cef/pin.toml "$plain_pin"
run_case trees
check "the newest saved tree of the target is taken (10, not 9 or 2)" \
  "$([ "$code" -eq 0 ] && grep -q '^kind=tree$' "$outdir" && grep -q -- '--name cef-tree-macos-arm64-10 ' <<< "$(downloads)" && [ "$(downloads | wc -l | tr -d ' ')" -eq 1 ] && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 7. Only other targets' artifacts: nothing is taken, and the chain starts afresh.
run_object "$root/others" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/others" cef-archive-macos-x64 cef-tree-windows-x64-4 cef-tree-macos-x64-7
commit_file "$root/others" "$real_sha" ci/cef/pin.toml "$plain_pin"
run_case others
check "other targets' artifacts are ignored: the chain starts afresh, with a warning" \
  "$([ "$code" -eq 0 ] && grep -q -F "::warning::run 51649356415 left nothing unexpired for macos-arm64: starting afresh" <<< "$output" && [ ! -s "$outdir" ] && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 8. Expired artifacts are ignored: an expired archive and the expired tree 5 are not taken; tree 4 is.
run_object "$root/expired" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/expired" cef-archive-macos-arm64:expired cef-tree-macos-arm64-5:expired cef-tree-macos-arm64-4
commit_file "$root/expired" "$real_sha" ci/cef/pin.toml "$plain_pin"
run_case expired
check "expired artifacts are ignored: tree 4 is taken, not the expired archive or tree 5" \
  "$([ "$code" -eq 0 ] && grep -q '^kind=tree$' "$outdir" && grep -q -- '--name cef-tree-macos-arm64-4 ' <<< "$(downloads)" && ! grep -q 'cef-archive' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 9. Nothing left, the recipe the same: the chain starts afresh.
run_object "$root/nothing" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/nothing"
commit_file "$root/nothing" "$real_sha" ci/cef/pin.toml "$plain_pin"
run_case nothing
check "nothing left for the target: the chain starts afresh, with a warning" \
  "$([ "$code" -eq 0 ] && grep -q -F "::warning::run 51649356415 left nothing unexpired for macos-arm64: starting afresh" <<< "$output" && [ ! -s "$outdir" ] && echo true || echo false)" \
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
pin_text 1 lto.patch > "$root/listed-pin.toml"
commit_file "$root/patch" "$real_sha" ci/cef/pin.toml "$root/listed-pin.toml"
run_case patch
check "a listed patch the commit lacks is refused" \
  "$([ "$code" -eq 1 ] && grep -q 'lists patch lto.patch, which the commit does not have' <<< "$output" && [ -z "$(downloads)" ] && echo true || echo false)" \
  "code $code, output $output"

# 12. A checkout whose pin lists a patch: the same pin and patch bytes in the
# commit are taken, the archive downloaded.
checkout listed 1 lto.patch
printf 'the patch lto.patch\n' > "$root/lto-same.patch"
run_object "$root/listed-same" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/listed-same" cef-archive-macos-arm64
commit_file "$root/listed-same" "$real_sha" ci/cef/pin.toml "$root/listed-pin.toml"
commit_file "$root/listed-same" "$real_sha" ci/cef/patches/lto.patch "$root/lto-same.patch"
run_case listed-same
check "a pin that lists a patch is taken when the commit has the same recipe, and its archive is downloaded" \
  "$([ "$code" -eq 0 ] && grep -q '^status=done$' "$outdir" && grep -q -- '--name cef-archive-macos-arm64' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 13. The same pin, but the commit's patch differs in its bytes: refused, the
# recipes differ, and nothing is taken.
printf 'a different patch\n' > "$root/lto-other.patch"
run_object "$root/listed-other" .github/workflows/cef.yml "$repo" "$real_sha"
artifacts "$root/listed-other" cef-archive-macos-arm64
commit_file "$root/listed-other" "$real_sha" ci/cef/pin.toml "$root/listed-pin.toml"
commit_file "$root/listed-other" "$real_sha" ci/cef/patches/lto.patch "$root/lto-other.patch"
run_case listed-other
check "a listed patch whose bytes differ from the commit's is refused as another recipe" \
  "$([ "$code" -eq 1 ] && grep -q 'must be of the same recipe' <<< "$output" && [ -z "$(downloads)" ] && [ ! -s "$outdir" ] && echo true || echo false)" \
  "code $code, output $output"

# 14. A python whose output lines end in CR (Windows text mode) is read as the
# same recipe: the pin lists a patch, the commit has it, and the archive is taken.
cat > "$root/crlf-python" <<'WRAP'
#!/usr/bin/env bash
# A python whose stdout lines end in CR, as a Windows text stream's do.
set -o pipefail
"$REAL_PY" "$@" | awk '{ printf "%s\r\n", $0 }'
WRAP
chmod +x "$root/crlf-python"
interp=$root/crlf-python
RESUME=51649356415
run_case listed-same
interp=$python
check "a python whose lines end in CR gives the same recipe, and the archive is taken" \
  "$([ "$code" -eq 0 ] && grep -q '^status=done$' "$outdir" && grep -q -- '--name cef-archive-macos-arm64' <<< "$(downloads)" && echo true || echo false)" \
  "code $code, output $output, downloads $(downloads)"

# 15. The calls are reads, and gh run download is the only other.
cef=$root/plain/ci/cef
RESUME=51649356415
run_case nothing
check "the calls are reads, and run download is the only other" \
  "$([ "$(grep -c -v -E '^(api |run download )' "$log" || true)" -eq 0 ] && echo true || echo false)" \
  "unexpected calls in $log"

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
