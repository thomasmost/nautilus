#!/usr/bin/env bash
# Trials of ci/cef/same-binary.sh. Each archive is made here, with the stock
# top-level layout (<top>/Release/libcef.dll and <top>/Release/Chromium
# Embedded Framework.framework/Chromium Embedded Framework), from made-up
# members or from copies of system binaries. Everything is made in a
# mktemp -d that the script removes.
#
# The Mach-O rows run on macOS only (dwarfdump and codesign), and say SKIP
# elsewhere; a SKIP is not a failure.
#
#   bash ci/cef/same-binary-test.sh
#
# Exit 0 when every row passes; prints one PASS, FAIL or SKIP line a row.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
same=$here/same-binary.sh
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export TMPDIR=$root/tmp
mkdir -p "$TMPDIR" "$root/packaged"

fails=0
check() {
  if [ "$2" = true ]; then
    echo "PASS $1"
  else
    echo "FAIL $1: ${3:-}"
    fails=$((fails + 1))
  fi
}
skip() {
  echo "SKIP $1: $2"
}

sum() {
  if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# make_archive NAME MEMBER SOURCE: NAME.tar.bz2 in $root/archives, whose top
# directory is NAME and whose member Release/MEMBER holds SOURCE's bytes.
mkdir -p "$root/archives"
make_archive() {
  local name=$1 member=$2 source=$3 dir
  dir=$root/build-$name
  rm -rf "$dir"
  mkdir -p "$dir/$name/Release/$(dirname "$member")"
  cp "$source" "$dir/$name/Release/$member"
  tar -C "$dir" -cjf "$root/archives/$name.tar.bz2" "$name"
  archive=$root/archives/$name.tar.bz2
}

printf 'the custom libcef, made here\n' > "$root/libcef-custom.dll"
printf 'a different libcef, made here\n' > "$root/libcef-other.dll"
printf 'a framework that is not a binary\n' > "$root/framework-text"
cp "$root/libcef-custom.dll" "$root/packaged/libcef.dll"

# 1. Bad usage is exit 2: no arguments, one argument, a missing file.
code=0
bash "$same" > /dev/null 2>&1 || code=$?
check "no arguments is a usage error, exit 2" "$([ "$code" -eq 2 ] && echo true || echo false)" "code $code"
code=0
bash "$same" "$root/archives/none.tar.bz2" > /dev/null 2>&1 || code=$?
check "one argument is a usage error, exit 2" "$([ "$code" -eq 2 ] && echo true || echo false)" "code $code"
make_archive cef-fixture libcef.dll "$root/libcef-custom.dll"
code=0
bash "$same" "$archive" "$root/packaged/missing.dll" > /dev/null 2>&1 || code=$?
check "a packaged file that does not exist is a usage error, exit 2" "$([ "$code" -eq 2 ] && echo true || echo false)" "code $code"

# 2. A DLL equal to the archive's passes.
out=$(bash "$same" "$archive" "$root/packaged/libcef.dll" 2>&1) && code=0 || code=$?
check "a .dll equal to the archive's passes, exit 0" \
  "$([ "$code" -eq 0 ] && grep -q -x 'the packaged CEF is the archive.s' <<< "$out" && echo true || echo false)" \
  "code $code, output $out"

# 3. A different DLL fails with the ::error:: line.
cp "$root/libcef-other.dll" "$root/packaged/libcef.dll"
out=$(bash "$same" "$archive" "$root/packaged/libcef.dll" 2>&1) && code=0 || code=$?
check "a different .dll fails: exit 1 with the ::error:: line" \
  "$([ "$code" -eq 1 ] && grep -q -F '::error::the packaged CEF is not the one in cef-fixture.tar.bz2' <<< "$out" && echo true || echo false)" \
  "code $code, output $out"
cp "$root/libcef-custom.dll" "$root/packaged/libcef.dll"

# 4. An archive with no member of that name: exit 1 with the ::error:: line.
make_archive cef-nomember other.dll "$root/libcef-custom.dll"
code=0
out=$(bash "$same" "$archive" "$root/packaged/libcef.dll" 2>&1) || code=$?
check "an archive without the member is refused: exit 1 with the ::error:: line" \
  "$([ "$code" -eq 1 ] && grep -q -F '::error::cef-nomember.tar.bz2 has no' <<< "$out" && echo true || echo false)" \
  "code $code, output $out"

# 5. Two non-Mach-O files, neither with a UUID: must not compare equal.
make_archive cef-text "Chromium Embedded Framework.framework/Chromium Embedded Framework" "$root/framework-text"
cp "$root/framework-text" "$root/packaged/framework-text-copy"
code=0
out=$(bash "$same" "$archive" "$root/packaged/framework-text-copy" 2>&1) || code=$?
check "two files with no Mach-O UUID do not pass on two empty ids: exit 1" \
  "$([ "$code" -eq 1 ] && grep -q -F '::error::no Mach-O UUID to compare' <<< "$out" && echo true || echo false)" \
  "code $code, output $out"

if [ "$(uname -s)" != Darwin ]; then
  skip "a Mach-O archive against the same binary passes" "not macOS"
  skip "a different Mach-O fails" "not macOS"
  skip "an ad-hoc re-signed copy passes though its SHA-256 differs" "not macOS"
  skip "a packaged file with no UUID against a Mach-O archive fails" "not macOS"
else
  # 6. A copy of a real Mach-O (universal: two slices) against the same binary passes.
  cp /bin/ls "$root/ls-archived"
  make_archive cef-macho "Chromium Embedded Framework.framework/Chromium Embedded Framework" "$root/ls-archived"
  mkdir -p "$root/packaged/framework"
  cp /bin/ls "$root/packaged/framework/Chromium Embedded Framework"
  out=$(bash "$same" "$archive" "$root/packaged/framework/Chromium Embedded Framework" 2>&1) && code=0 || code=$?
  packaged_line=$(grep 'of the packaged binary' <<< "$out" || true)
  check "a Mach-O copy of the same binary passes, exit 0, both slices' UUIDs compared" \
    "$([ "$code" -eq 0 ] && grep -q -F '(x86_64)' <<< "$packaged_line" && grep -q -F '(arm64e)' <<< "$packaged_line" && grep -q -x 'the packaged CEF is the archive.s' <<< "$out" && echo true || echo false)" \
    "code $code, output $out"

  # 7. A different Mach-O fails.
  cp /bin/cat "$root/packaged/framework/Chromium Embedded Framework"
  code=0
  out=$(bash "$same" "$archive" "$root/packaged/framework/Chromium Embedded Framework" 2>&1) || code=$?
  check "a different Mach-O fails: exit 1 with the ::error:: line" \
    "$([ "$code" -eq 1 ] && grep -q -F '::error::the packaged CEF is not the one in cef-macho.tar.bz2' <<< "$out" && echo true || echo false)" \
    "code $code, output $out"

  # 8. An ad-hoc re-signed copy of the archive's binary passes, though its SHA-256 differs.
  if command -v codesign > /dev/null 2>&1; then
    cp /bin/ls "$root/packaged/framework/Chromium Embedded Framework"
    codesign --force -s - "$root/packaged/framework/Chromium Embedded Framework" > /dev/null 2>&1 || true
    before=$(sum "$root/ls-archived")
    after=$(sum "$root/packaged/framework/Chromium Embedded Framework")
    code=0
    out=$(bash "$same" "$archive" "$root/packaged/framework/Chromium Embedded Framework" 2>&1) || code=$?
    check "an ad-hoc re-signed copy passes, exit 0, though its SHA-256 differs" \
      "$([ "$code" -eq 0 ] && [ "$before" != "$after" ] && echo true || echo false)" \
      "code $code, sha before $before, after $after, output $out"
  else
    skip "an ad-hoc re-signed copy passes though its SHA-256 differs" "codesign is not installed"
  fi

  # 9. A packaged file with no UUID, against the Mach-O archive, fails.
  code=0
  out=$(bash "$same" "$archive" "$root/packaged/framework-text-copy" 2>&1) || code=$?
  check "a packaged file with no UUID against a Mach-O archive fails: exit 1" \
    "$([ "$code" -eq 1 ] && grep -q -F '::error::no Mach-O UUID to compare' <<< "$out" && echo true || echo false)" \
    "code $code, output $out"
fi

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
