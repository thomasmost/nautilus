#!/usr/bin/env bash
# Trials of ci/cef/fetch.sh, the parts that need no network and no cargo.
# Each case runs the real script from a scratch checkout (its own fetch.sh,
# build.py and pin.toml, and a Cargo.lock of the test's), with:
#   - a fake gh first on PATH, which answers `release download` from fixture
#     directories and refuses every other command (and prints to stdout, as
#     a stray line would, to prove the script keeps it off stdout);
#   - a fake cargo first on PATH, which accepts `install` only and writes a
#     fake export-cef-dir that records its arguments and writes archive.json.
# No real gh, cargo or export-cef-dir runs, and nothing is downloaded.
#
#   bash ci/cef/fetch-test.sh          (PYTHON names the Python; python3 by default)
#
# Exit 0 when every row passes; prints one PASS or FAIL line a row.
# Needs bash, Python 3.11 or later, and sha256sum or shasum.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
python=${PYTHON:-python3}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
fakebin=$root/bin
mkdir -p "$fakebin" "$root/tmp"
export TMPDIR=$root/tmp

cat > "$fakebin/gh" <<'FAKE'
#!/usr/bin/env bash
# A fake gh: `release download TAG --dir D --pattern P ...` copies the
# fixtures of TAG from $FAKE_RELEASES; a missing tag or pattern is an error.
# Anything else is refused.
set -u
printf '%s\n' "$*" >> "$FAKE_GH_LOG"
if [ "${1:-}" != release ] || [ "${2:-}" != download ]; then
  echo "fake gh: refusing: $*" >&2
  exit 99
fi
tag=$3
shift 3
dir=""
patterns=()
while [ $# -gt 0 ]; do
  case $1 in
    --dir) dir=$2; shift 2 ;;
    --pattern) patterns+=("$2"); shift 2 ;;
    *) echo "fake gh: unexpected $1" >&2; exit 97 ;;
  esac
done
src=$FAKE_RELEASES/$tag
if [ ! -d "$src" ]; then
  echo "release not found" >&2
  exit 1
fi
for p in "${patterns[@]}"; do
  if [ ! -f "$src/$p" ]; then
    # FAKE_PARTIAL: a missing asset is skipped, so the script's own checks see the release as it is.
    if [ -n "${FAKE_PARTIAL:-}" ]; then continue; fi
    echo "no assets match the pattern $p" >&2
    exit 1
  fi
  cp "$src/$p" "$dir/"
done
echo "fake gh: downloaded to $dir"
FAKE
chmod +x "$fakebin/gh"

cat > "$fakebin/cargo" <<'FAKE'
#!/usr/bin/env bash
# A fake cargo: only `install` is accepted. It writes a fake export-cef-dir
# under --root, and logs the install's arguments.
set -u
printf '%s\n' "$*" >> "$FAKE_CARGO_LOG"
if [ "${1:-}" != install ]; then
  echo "fake cargo: refusing: $*" >&2
  exit 98
fi
root=""
while [ $# -gt 0 ]; do
  case $1 in
    --root) root=$2; shift 2 ;;
    *) shift ;;
  esac
done
mkdir -p "$root/bin"
cat > "$root/bin/export-cef-dir" <<'EXPORT'
#!/usr/bin/env bash
# A fake export-cef-dir: records its arguments, writes archive.json naming the
# archive (or another name when FAKE_OMIT_NAME is set).
set -eu
printf '%s\n' "$*" >> "$FAKE_EXPORT_LOG"
archive=""
out=""
while [ $# -gt 0 ]; do
  case $1 in
    --force) shift ;;
    --archive) archive=$2; shift 2 ;;
    *) out=$1; shift ;;
  esac
done
case $out in
  /* | [A-Za-z]:[\\/]*) ;;
  *)
    # The real tool unpacks into the destination's parent, which tar canonicalizes;
    # a bare name's parent is empty, so it fails. This fake refuses every relative
    # destination, stricter than the tool, since fetch.sh must pass an absolute one.
    echo "Error: File I/O error: failed to create \`$archive\`" >&2
    echo "Caused by: No such file or directory (os error 2) while canonicalizing $out" >&2
    exit 1 ;;
esac
mkdir -p "$out"
if [ -n "${FAKE_OMIT_NAME:-}" ]; then
  printf '{"archive":"some-other.tar.bz2"}\n' > "$out/archive.json"
else
  printf '{"archive":"%s"}\n' "$(basename "$archive")" > "$out/archive.json"
fi
echo "fake export-cef-dir: $out"
EXPORT
chmod +x "$root/bin/export-cef-dir"
FAKE
chmod +x "$fakebin/cargo"

fails=0
check() {
  if [ "$2" = true ]; then
    echo "PASS $1"
  else
    echo "FAIL $1: ${3:-}"
    fails=$((fails + 1))
  fi
}

sum() {
  if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# A checkout of the script: its own fetch.sh, build.py and pin, and a Cargo.lock
# whose cef is 156.7.0 with a build suffix (fetch.sh drops the suffix).
co=$root/checkout
mkdir -p "$co/ci/cef"
cp "$here/fetch.sh" "$here/build.py" "$here/pin.toml" "$co/ci/cef/"
cat > "$co/Cargo.lock" <<'LOCK'
[[package]]
name = "cef"
version = "156.7.0+156.0.31"
source = "registry+https://github.com/rust-lang/crates.io-index"
LOCK
stock=$("$python" -I "$co/ci/cef/build.py" name --target macos-arm64)

# release TAG [SUM-LINE-FORMAT]: a release's fixtures: the archive for macos-arm64
# and its SHA256SUMS, correct unless the test says otherwise.
releases=$root/releases
mkdir -p "$releases"
archive_bytes="fake archive of $stock"
printf '%s' "$archive_bytes" > "$root/archive-bytes"
good=$(sum "$root/archive-bytes")
release() {  # tag, then the SHA256SUMS text
  mkdir -p "$releases/$1"
  printf '%s' "$archive_bytes" > "$releases/$1/cef-macos-arm64.tar.bz2"
  printf '%s\n' "$2" > "$releases/$1/SHA256SUMS"
}
release r-ok "$good  cef-macos-arm64.tar.bz2"
release r-bad "0000000000000000000000000000000000000000000000000000000000000000  cef-macos-arm64.tar.bz2"
release r-other-only "$good  cef-macos-x64.tar.bz2"
release r-binary "$good *cef-macos-arm64.tar.bz2"
# A release that holds the archive but no SHA256SUMS, and one with the sums only.
mkdir -p "$releases/r-no-sums" "$releases/r-no-archive"
printf '%s' "$archive_bytes" > "$releases/r-no-sums/cef-macos-arm64.tar.bz2"
printf '%s\n' "$good  cef-macos-arm64.tar.bz2" > "$releases/r-no-archive/SHA256SUMS"

export FAKE_RELEASES=$releases FAKE_GH_LOG=$root/gh.log FAKE_CARGO_LOG=$root/cargo.log FAKE_EXPORT_LOG=$root/export.log
PATH=$fakebin:$PATH
export PATH

# fetch TAG OUT [ENV...]: runs the script; sets code, and the files out_txt and err_txt.
fetch() {
  local tag=$1 out=$2
  shift 2
  : > "$root/gh.log"
  : > "$root/cargo.log"
  : > "$root/export.log"
  code=0
  env "$@" bash "$co/ci/cef/fetch.sh" "$tag" macos-arm64 "$out" > "$root/out.txt" 2> "$root/err.txt" || code=$?
  out_txt=$(cat "$root/out.txt")
  out_lines=$(wc -l < "$root/out.txt" | tr -d ' ')
  err_txt=$(cat "$root/err.txt")
  if [ "$code" -eq 0 ]; then good_runs=$((good_runs + 1)); fi
}

# The work directories fetch.sh left in TMPDIR (this trial's own temp directory).
work_dirs() {
  find "$root/tmp" -mindepth 1 -maxdepth 1 -name 'cef-fetch.*' | wc -l | tr -d ' '
}
good_runs=0

# 1. Bad usage is exit 2, with and without a name.
code=0
bash "$co/ci/cef/fetch.sh" > /dev/null 2>&1 || code=$?
check "no arguments is a usage error, exit 2" "$([ "$code" -eq 2 ] && echo true || echo false)" "code $code"
code=0
bash "$co/ci/cef/fetch.sh" r-ok macos-arm64 > /dev/null 2>&1 || code=$?
check "two arguments is a usage error, exit 2" "$([ "$code" -eq 2 ] && echo true || echo false)" "code $code"

# 2. Sums match: goes on, the archive's path is the last and only stdout line,
# with the stock name; the install asks for the lock's cef version.
fetch r-ok "$root/cef-ok" FAKE_OMIT_NAME=
path=$(tail -n 1 "$root/out.txt")
check "sums match: exit 0, and stdout is the archive's path alone" \
  "$([ "$code" -eq 0 ] && [ "$out_lines" -eq 1 ] && [ "$(basename "$path")" = "$stock" ] && [ -f "$path" ] && echo true || echo false)" \
  "code $code, stdout [$out_txt], stderr [$err_txt]"
check "sums match: the install is the lock's export-cef-dir version, and archive.json names the stock archive" \
  "$([ "$(cat "$root/cargo.log")" = "install export-cef-dir --version 156.7.0 --locked --root $(dirname "$path")/tools" ] \
    && grep -q -F "\"$stock\"" "$root/cef-ok/archive.json" && echo true || echo false)" \
  "cargo log [$(cat "$root/cargo.log")], archive.json [$(cat "$root/cef-ok/archive.json" 2>/dev/null)]"

# The good run keeps its work directory, a cef-fetch directory of TMPDIR, and the
# archive is in it (the printed path is the directory's child).
kept_dir=$(dirname "$path")
case "$kept_dir" in
  "$root/tmp/cef-fetch."*) kept_ok=$([ -d "$kept_dir" ] && [ -f "$path" ] && echo true || echo false) ;;
  *) kept_ok=false ;;
esac
check "a good run keeps its cef-fetch directory in TMPDIR, and the archive is in it" "$kept_ok" "path [$path]"

# 3. Sums mismatch: exit 1 with the ::error:: line, and nothing installed.
fetch r-bad "$root/cef-bad"
check "sums mismatch: exit 1 with the ::error:: line, and no install" \
  "$([ "$code" -eq 1 ] && [ -z "$out_txt" ] && grep -q -F '::error::cef-macos-arm64.tar.bz2 of r-bad is' <<< "$err_txt" && [ ! -s "$root/cargo.log" ] && echo true || echo false)" \
  "code $code, stdout [$out_txt], stderr [$err_txt], cargo [$(cat "$root/cargo.log")]"

# 4. SHA256SUMS without the archive's name: exit 1, the error names no sum.
fetch r-other-only "$root/cef-none"
check "SHA256SUMS without the name: exit 1, and the error says the sum is ''" \
  "$([ "$code" -eq 1 ] && grep -q -F "::error::cef-macos-arm64.tar.bz2 of r-other-only is" <<< "$err_txt" && grep -q -F "SHA256SUMS says ''" <<< "$err_txt" && echo true || echo false)" \
  "code $code, stderr [$err_txt]"

# 5. The binary-mode form of a sums line (the name starts with *) is accepted.
fetch r-binary "$root/cef-binary"
path=$(tail -n 1 "$root/out.txt")
check "a binary-mode SHA256SUMS line (*name) is accepted: exit 0, the path on stdout" \
  "$([ "$code" -eq 0 ] && [ "$out_lines" -eq 1 ] && [ "$(basename "$path")" = "$stock" ] && echo true || echo false)" \
  "code $code, stdout [$out_txt], stderr [$err_txt]"

# 6. A missing release: exit 1, the error names the tag, and nothing is installed.
fetch r-none "$root/cef-missing"
check "a missing release: exit 1, the ::error:: line names the tag, no install" \
  "$([ "$code" -eq 1 ] && [ -z "$out_txt" ] && grep -q -F '::error::the CEF release r-none, or its cef-macos-arm64.tar.bz2, is not there' <<< "$err_txt" && [ ! -s "$root/cargo.log" ] && echo true || echo false)" \
  "code $code, stderr [$err_txt]"

# 7. archive.json that does not name the archive: exit 1.
fetch r-ok "$root/cef-unnamed" FAKE_OMIT_NAME=1
check "archive.json not naming the archive: exit 1" \
  "$([ "$code" -eq 1 ] && grep -q -F "::error::$root/cef-unnamed/archive.json does not name $stock" <<< "$err_txt" && echo true || echo false)" \
  "code $code, stderr [$err_txt]"

# 7b. A release holding the archive but no SHA256SUMS, and one holding the sums
# only: exit 1 with a named ::error:: line, and nothing installed.
fetch r-no-sums "$root/cef-no-sums" FAKE_PARTIAL=1
check "no SHA256SUMS in the release: exit 1 with a named ::error:: line, and no install" \
  "$([ "$code" -eq 1 ] && [ -z "$out_txt" ] && grep -q -F '::error::the CEF release r-no-sums holds no SHA256SUMS' <<< "$err_txt" && [ ! -s "$root/cargo.log" ] && echo true || echo false)" \
  "code $code, stderr [$err_txt], cargo [$(cat "$root/cargo.log")]"
fetch r-no-archive "$root/cef-no-archive" FAKE_PARTIAL=1
check "no archive in the release: exit 1 with a named ::error:: line, and no install" \
  "$([ "$code" -eq 1 ] && [ -z "$out_txt" ] && grep -q -F '::error::the CEF release r-no-archive holds no cef-macos-arm64.tar.bz2' <<< "$err_txt" && [ ! -s "$root/cargo.log" ] && echo true || echo false)" \
  "code $code, stderr [$err_txt], cargo [$(cat "$root/cargo.log")]"

# 7c. A stale versioned download in CEF_PATH (cef-dll-sys would prefer it) is gone after a good fetch.
stale_out=$root/cef-stale
mkdir -p "$stale_out/156.0.31/stale"
fetch r-ok "$stale_out"
check "a good fetch removes the stale download in CEF_PATH" \
  "$([ "$code" -eq 0 ] && [ ! -e "$stale_out/156.0.31/stale" ] && echo true || echo false)" \
  "code $code, stderr [$err_txt]"

# 7d. A bare relative CEF_PATH (as the workflow passes `.cef`), from a working
# directory of its own: export-cef-dir must still get an absolute destination
# naming that directory's .cef, and archive.json must land there.
relwork=$root/relwork
mkdir -p "$relwork"
rel_code=0
: > "$root/export.log"
(cd "$relwork" && env FAKE_EXPORT_LOG="$root/export.log" FAKE_GH_LOG="$root/gh.log" FAKE_CARGO_LOG="$root/cargo.log" \
  bash "$co/ci/cef/fetch.sh" r-ok macos-arm64 .cef) > "$root/rel-out.txt" 2> "$root/rel-err.txt" || rel_code=$?
rel_err=$(cat "$root/rel-err.txt")
if [ "$rel_code" -eq 0 ]; then good_runs=$((good_runs + 1)); fi
rel_want=$(cd "$relwork" && pwd -P)/.cef
rel_dest=$(tail -n 1 "$root/export.log" | awk '{ print $NF }')
check "a bare relative CEF_PATH: exit 0" "$([ "$rel_code" -eq 0 ] && echo true || echo false)" "code $rel_code, stderr [$rel_err]"
check "a bare relative CEF_PATH: export-cef-dir is given the absolute .cef of the working directory" \
  "$([ "$rel_dest" = "$rel_want" ] && echo true || echo false)" "destination [$rel_dest], wanted [$rel_want]"
check "a bare relative CEF_PATH: archive.json names the stock archive in that .cef" \
  "$([ -f "$rel_want/archive.json" ] && grep -q -F "\"$stock\"" "$rel_want/archive.json" && echo true || echo false)" \
  "archive.json under [$rel_want] missing or wrong"

# 8. The gh fake refuses everything but release download: the script never asks for more.
code=0
env FAKE_GH_LOG="$root/gh-probe.log" bash -c 'gh run list' > /dev/null 2>&1 || code=$?
check "the fake gh refuses any command but release download" \
  "$([ "$code" -ne 0 ] && echo true || echo false)" "code $code"
fetch r-ok "$root/cef-calls"
check "every gh call of the script is release download" \
  "$([ "$(grep -c -v -E '^release download ' "$root/gh.log" || true)" -eq 0 ] && [ -s "$root/gh.log" ] && echo true || echo false)" \
  "unexpected calls in $root/gh.log"

# 10. Every failed run removed its work directory: what is left in TMPDIR is
# the directory of each good run, and no other.
check "failed runs leave no cef-fetch directory: $(work_dirs) left for $good_runs good runs" \
  "$([ "$(work_dirs)" -eq "$good_runs" ] && echo true || echo false)" \
  "$(work_dirs) left, $good_runs good runs"
echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
