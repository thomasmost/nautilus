#!/usr/bin/env bash
# Trials of ci/cef/release-files.sh and ci/cef/release-notes.sh, the two
# steps of cef.yml's publish job, on sample files in a scratch directory.
#
#   bash ci/cef/release-test.sh
#
# Exit 0 when every row passes. Needs bash, sha256sum or shasum.
set -eo pipefail

here=$(cd "$(dirname "$0")" && pwd)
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

# A release directory with all three targets' files, FFmpeg at revision $1 for
# every target when one is given, else each target at its own revision.
sample() {
  local dir=$1 target
  mkdir -p "$dir"
  for target in macos-arm64 macos-x64 windows-x64; do
    echo "archive of $target" > "$dir/cef-$target.tar.bz2"
    echo "args of $target" > "$dir/args-$target.gn"
    if [ -n "${2:-}" ]; then
      echo "$2" > "$dir/ffmpeg-revision-$target.txt"
    else
      printf '%040d\n' "$RANDOM" > "$dir/ffmpeg-revision-$target.txt"
    fi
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

# 5. The notes with one FFmpeg revision: one link, "revision".
sample "$root/one" "$rev_a"
cp "$here/pin.toml" "$root/one/pin.toml"
notes_one=$(bash "$here/release-notes.sh" "$root/one")
check "one revision: a Markdown link to its commit" \
  "$(grep -q "from Chromium's \`third_party/ffmpeg\` at revision \[$rev_a\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_a)\. " <<< "$notes_one" && echo true || echo false)" "$notes_one"
check "one revision: no line starts with a space" "$(grep -q '^ ' <<< "$notes_one" && echo false || echo true)" "$notes_one"

# 6. Two revisions: two links, "revisions", separated by a comma.
sample "$root/two" "$rev_a"
echo "$rev_b" > "$root/two/ffmpeg-revision-windows-x64.txt"
cp "$here/pin.toml" "$root/two/pin.toml"
notes_two=$(bash "$here/release-notes.sh" "$root/two")
check "two revisions: both linked, in order, separated by a comma" \
  "$(grep -q "at revisions \[$rev_a\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_a), \[$rev_b\](https://chromium.googlesource.com/chromium/third_party/ffmpeg/+/$rev_b)\. " <<< "$notes_two" && echo true || echo false)" "$notes_two"
check "two revisions: no line starts with a space" "$(grep -q '^ ' <<< "$notes_two" && echo false || echo true)" "$notes_two"
check "the notes name the pinned CEF and Chromium" \
  "$(grep -q "^CEF $(sed -n 's/^cef_version = "\(.*\)"/\1/p' "$here/pin.toml") (Chromium " <<< "$notes_two" && echo true || echo false)" "$notes_two"

# 7. A revision that is not a commit id is refused.
mkdir -p "$root/bad"
cp "$root/one/pin.toml" "$root/bad/"
echo "not-a-commit" > "$root/bad/ffmpeg-revision-macos-arm64.txt"
set +e
bash "$here/release-notes.sh" "$root/bad" > /dev/null 2>&1
code_bad=$?
set -e
check "a revision that is not a commit id: exit 1" "$([ "$code_bad" -eq 1 ] && echo true || echo false)" "code $code_bad"

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
