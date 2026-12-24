#!/usr/bin/env bash
# Trials of ci/cef/release-files.sh and ci/cef/release-notes.sh, the two
# steps of cef.yml's publish job, on sample files in a scratch directory.
# The pin the notes read is a pin of this test's own (pin_text), so the
# expected text is written out here, not taken from the live pin.
#
#   bash ci/cef/release-test.sh
#
# Exit 0 when every row passes. Needs bash, sha256sum or shasum, and Python
# 3.11 or later (PYTHON names it; python3 by default).
set -eo pipefail

here=$(cd "$(dirname "$0")" && pwd)
export PYTHON=${PYTHON:-python3}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
fails=0
check() {
  if [ "$2" = true ]; then
    echo "PASS $1"
  else
    echo "FAIL $1: ${3:-}"
    fails=$((fails + 1))
  fi
}
rev_a=0123456789abcdef0123456789abcdef01234567
rev_b=fedcba9876543210fedcba9876543210fedcba98
want_head="CEF 156.0.31 (Chromium 156.0.8078.100), built from source"

# pin_text: a complete pin of the test's own.
pin_text() {
  cat <<'PIN'
cef_version = "156.0.31"
cef_commit = "e603d97dd5cb8b0e37d8f1daa2bc5c7eab1aa7a5"
branch = 8078
chromium = "156.0.8078.100"
stock_year = 2026
automate_git_blob = "9c0a6695396ae8397a17c4a406ae8f9becf1fa29"
recipe = 1
gn_defines = "is_official_build=true proprietary_codecs=true ffmpeg_branding=Chrome symbol_level=0"
patches = []
PIN
}

# sample DIR REV: a release directory with all three targets' files, FFmpeg
# at revision REV for every target.
sample() {
  local dir=$1 target
  mkdir -p "$dir"
  for target in macos-arm64 macos-x64 windows-x64; do
    echo "archive of $target" > "$dir/cef-$target.tar.bz2"
    echo "args of $target" > "$dir/args-$target.gn"
    echo "$2" > "$dir/ffmpeg-revision-$target.txt"
  done
}

# 1. An empty directory (a publish with no archive at all): the nine missing
# files are named, one error a file, and the exit status is 1.
mkdir -p "$root/empty"
set +e
out=$(bash "$here/release-files.sh" "$root/empty" 2>&1)
code=$?
set -e
check "an empty directory: exit 1" "$([ "$code" -eq 1 ] && echo true || echo false)" "code $code: $out"
check "an empty directory: nine errors, one a file" \
  "$([ "$(grep -c '^::error::' <<< "$out")" -eq 9 ] && echo true || echo false)" "$out"

# 2. A bad call keeps its usage error: no argument, or a directory that is not there.
set +e
bash "$here/release-files.sh" > /dev/null 2>&1
code_none=$?
bash "$here/release-files.sh" "$root/not-there" > /dev/null 2>&1
code_missing=$?
set -e
check "no directory argument: usage, exit 2" "$([ "$code_none" -eq 2 ] && echo true || echo false)" "code $code_none"
check "a directory that is not there: usage, exit 2" "$([ "$code_missing" -eq 2 ] && echo true || echo false)" "code $code_missing"

# 3. One file missing: it is named, and nothing is summed.
sample "$root/short" "$rev_a"
rm "$root/short/args-windows-x64.gn"
set +e
out=$(bash "$here/release-files.sh" "$root/short" 2>&1)
code=$?
set -e
check "one file missing: exit 1, and that file is named" \
  "$([ "$code" -eq 1 ] && grep -q 'args-windows-x64.gn is not there' <<< "$out" && [ ! -e "$root/short/SHA256SUMS" ] && echo true || echo false)" "code $code: $out"

# 4. All nine: the pin and SHA256SUMS over the ten files.
sample "$root/whole" "$rev_a"
out=$(bash "$here/release-files.sh" "$root/whole")
check "a whole release: pin.toml is added beside the files" "$([ -s "$root/whole/pin.toml" ] && echo true || echo false)" "no pin"
check "a whole release: SHA256SUMS lists the nine files and the pin" \
  "$([ "$(wc -l < "$root/whole/SHA256SUMS" | tr -d ' ')" -eq 10 ] && echo true || echo false)" "$(cat "$root/whole/SHA256SUMS")"

# 5. The notes with one FFmpeg revision: one link, "revision", the versions as written.
sample "$root/one" "$rev_a"
pin_text > "$root/one/pin.toml"
notes_one=$(bash "$here/release-notes.sh" "$root/one")
check "one revision: the first line names CEF and Chromium as the pin has them" \
  "$(grep -q -F "$want_head" <<< "$notes_one" && echo true || echo false)" "$notes_one"
check "one revision: a Markdown link to its commit" \
  "$(grep -q "from Chromium's \`third_party/ffmpeg\` at revision \[$rev_a\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_a)\. " <<< "$notes_one" && echo true || echo false)" "$notes_one"
check "one revision: no line starts with a space" "$(grep -q '^ ' <<< "$notes_one" && echo false || echo true)" "$notes_one"

# 6. Two revisions: two links, "revisions", separated by a comma.
sample "$root/two" "$rev_a"
echo "$rev_b" > "$root/two/ffmpeg-revision-windows-x64.txt"
pin_text > "$root/two/pin.toml"
notes_two=$(bash "$here/release-notes.sh" "$root/two")
check "two revisions: both linked, in order, separated by a comma" \
  "$(grep -q "at revisions \[$rev_a\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_a), \[$rev_b\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_b)\. " <<< "$notes_two" && echo true || echo false)" "$notes_two"
check "two revisions: no line starts with a space" "$(grep -q '^ ' <<< "$notes_two" && echo false || echo true)" "$notes_two"
check "the notes name the pinned CEF and Chromium" \
  "$(grep -q -F "$want_head" <<< "$notes_two" && echo true || echo false)" "$notes_two"

# 6b. A respaced pin (TOML reads it the same, and so does the recipe digest):
# the same names, not a blank.
mkdir -p "$root/spaced"
cp "$root/one/ffmpeg-revision-"*.txt "$root/spaced/"
pin_text | sed 's/^cef_version = /cef_version    =    /; s/^chromium = /chromium   =    /' > "$root/spaced/pin.toml"
notes_spaced=$(bash "$here/release-notes.sh" "$root/spaced")
check "a respaced pin: the notes still name CEF and Chromium, not a blank" \
  "$(grep -q -F "$want_head" <<< "$notes_spaced" && echo true || echo false)" "$notes_spaced"

# 7. A revision that is not a commit id is refused.
mkdir -p "$root/bad"
cp "$root/one/pin.toml" "$root/bad/"
echo "not-a-commit" > "$root/bad/ffmpeg-revision-macos-arm64.txt"
set +e
bash "$here/release-notes.sh" "$root/bad" > /dev/null 2>&1
code_bad=$?
set -e
check "a revision that is not a commit id: exit 1" "$([ "$code_bad" -eq 1 ] && echo true || echo false)" "code $code_bad"

# 8. An empty or missing version is refused with an error and no notes on stdout.
for field in cef_version chromium; do
  mkdir -p "$root/blank-$field"
  cp "$root/one/ffmpeg-revision-"*.txt "$root/blank-$field/"
  if [ "$field" = cef_version ]; then
    pin_text | sed 's/^cef_version = "156.0.31"/cef_version = ""/' > "$root/blank-$field/pin.toml"
  else
    pin_text | sed 's/^chromium = "156.0.8078.100"/chromium = ""/' > "$root/blank-$field/pin.toml"
  fi
  set +e
  notes=$(bash "$here/release-notes.sh" "$root/blank-$field" 2> "$root/blank-$field.err")
  code_blank=$?
  set -e
  err=$(cat "$root/blank-$field.err")
  check "an empty $field: exit 1, an ::error:: naming it" \
    "$([ "$code_blank" -eq 1 ] && grep -q "^::error::the release's pin.toml has no usable $field" <<< "$err" && echo true || echo false)" "code $code_blank: $err"
  check "an empty $field: no notes are printed" "$([ -z "$notes" ] && echo true || echo false)" "$notes"
done

# 9. A pin with no chromium at all: the parser's reason is printed, the
# notes are not, and the step fails with an ::error:: (the first field read,
# cef_version, is the one that finds the pin unusable).
mkdir -p "$root/missing-chromium"
cp "$root/one/ffmpeg-revision-"*.txt "$root/missing-chromium/"
pin_text | grep -v '^chromium = ' > "$root/missing-chromium/pin.toml"
set +e
notes=$(bash "$here/release-notes.sh" "$root/missing-chromium" 2> "$root/missing-chromium.err")
code_missing=$?
set -e
check "a pin with no chromium: exit 1, the reason and an ::error::, no notes" \
  "$([ "$code_missing" -eq 1 ] && [ -z "$notes" ] && grep -q 'pin.toml has no chromium' "$root/missing-chromium.err" && grep -q '^::error::' "$root/missing-chromium.err" && echo true || echo false)" "code $code_missing: $(cat "$root/missing-chromium.err")"

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
