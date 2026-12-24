#!/usr/bin/env bash
# Save the CEF build tree for the next stage, or restore one.
#
#   ci/cef/tree.sh save    <work dir> <parts dir>
#   ci/cef/tree.sh restore <work dir> <parts dir>
#
# The tree goes through tar and zstd into one file, which is then split
# into parts of 1000 MiB each (split -b 1000m; writing the file first and
# cutting it after is twice as fast as cutting a pipe). TREE_PART_SIZE
# replaces 1000m, for the tests of restore. `save` writes the number of
# parts into the parts dir, and `restore` refuses a dir that holds another
# number. The tree is removed as it is packed: a runner has no room for
# both. Test data that the build files do not name is dropped first.
#
# The build files name the tree's own path, so `save` records it
# (work.txt) and `restore` puts the tree back there, whatever <work
# dir> says; it prints the path and, in CI, exports WORK and
# WORK_NATIVE (the same path as the actions want it on Windows).
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 save|restore <work dir> <parts dir>" >&2
  exit 2
fi
mode=$1
work=$2
parts=$3
whole="$parts/tree.tar.zst"
part_size=${TREE_PART_SIZE:-1000m}

tar=tar
command -v gtar > /dev/null 2>&1 && tar=gtar
# Which tar was chosen, and what it is: a log line on stderr (restore's
# stdout is the work dir's path). No pipe: parameter expansion takes the
# version's first line.
tar_version=$("$tar" --version 2> /dev/null || true)
tar_first_line=${tar_version%%$'\n'*}
echo "tar: $(command -v "$tar") ($tar_first_line)" >&2

# Git Bash's tar cannot make a link whose target comes later in the
# archive, and exits 2 having unpacked everything else. Make those
# links afterwards; anything else in its errors is a real failure.
repair_links() {
  local errors=$1 dest=$2 line link target
  local pattern="^tar: (.+): Cannot create symlink to '(.+)': No such file or directory$"
  # One grep over the file, with no pipe: a grep -q that exits early
  # would SIGPIPE an upstream grep under pipefail and read as "no errors".
  # Repairable only when tar said it could not make a link, and said nothing
  # else: an empty errors file with a failing tar is a failure, not a repair.
  if [ ! -s "$errors" ] || ! grep -q "Cannot create symlink to" "$errors"; then
    return 1
  fi
  if grep -Evq "Cannot create symlink to|Exiting with failure status" "$errors"; then
    return 1
  fi
  while IFS= read -r line; do
    [[ $line =~ $pattern ]] || continue
    link="$dest/${BASH_REMATCH[1]}"
    target=${BASH_REMATCH[2]}
    rm -rf "$link"
    (
      cd "$(dirname "$link")" || exit 0
      MSYS=winsymlinks:nativestrict ln -s "$target" "$(basename "$link")" 2> /dev/null && exit 0
      [ -e "$target" ] && cp -R "$target" "$(basename "$link")"
      exit 0
    )
  done < "$errors"
}

case "$mode" in
  save)
    rm -rf "$parts"
    mkdir -p "$parts"
    src="$work/chromium/src"
    for dir in third_party/blink/web_tests chrome/test/data content/test/data; do
      if [ -d "$src/$dir" ] && ! grep -q -s -F "$dir/" "$src"/out/*/build.ninja.d; then
        rm -rf "${src:?}/$dir"
        echo "dropped $dir, which no build file names"
      fi
    done
    rm -rf "$work/stock"
    printf '%s\n' "$work" > "$parts/work.txt"
    df -h "$work" || true
    # GNU tar removes each file once it is packed; a tar that cannot
    # (the one macOS ships) packs first and the tree is removed after.
    remove=""
    case "$tar_version" in
      *"GNU tar"*) remove="--remove-files" ;;
    esac
    "$tar" $remove -C "$(dirname "$work")" -cf - "$(basename "$work")" \
      | zstd -q -T0 -10 --long=27 -o "$whole"
    rm -rf "$work"
    split -b "$part_size" "$whole" "$whole."
    rm "$whole"
    # Counts the tree's parts only (work.txt is a line of metadata, not tree).
    count=0
    bytes=0
    for part in "$whole".??; do
      count=$((count + 1))
      bytes=$((bytes + $(wc -c < "$part" | tr -d ' ')))
    done
    printf '%s\n' "$count" > "$parts/parts.count"
    awk -v n="$count" -v b="$bytes" 'BEGIN { printf "saved the tree in %d part(s), %.1f GB\n", n, b / 1e9 }'
    ;;
  restore)
    if ! ls "$whole".?? > /dev/null 2>&1; then
      echo "$0: no tree parts in $parts" >&2
      exit 1
    fi
    if [ -f "$parts/work.txt" ]; then
      work=$(cat "$parts/work.txt")
    fi
    if [ ! -f "$parts/parts.count" ]; then
      echo "$0: no parts.count in $parts: the parts are not a whole save" >&2
      exit 1
    fi
    expected=$(cat "$parts/parts.count")
    found=0
    for part in "$whole".??; do
      found=$((found + 1))
    done
    if [ "$found" != "$expected" ]; then
      echo "$0: $found part(s) in $parts, the save has $expected: a part is missing" >&2
      exit 1
    fi
    mkdir -p "$(dirname "$work")"
    : > "$whole"
    for part in "$whole".??; do
      if ! cat "$part" >> "$whole"; then
        echo "$0: could not read $part" >&2
        exit 1
      fi
      rm "$part"
    done
    errors=$(mktemp)
    zerr=$(mktemp)
    # zstd and tar are judged apart. PIPESTATUS is read at once, under set +e,
    # because a failing zstd (a broken stream, a part not a save's) leaves
    # tar with nothing, and its own status says nothing about the save.
    set +e
    zstd -d -q --long=27 -c "$whole" 2> "$zerr" | "$tar" -C "$(dirname "$work")" -xf - 2> "$errors"
    statuses=("${PIPESTATUS[@]}")
    set -e
    zrc=${statuses[0]}
    rc=${statuses[1]}
    rm -f "$whole"
    cat "$zerr" >&2
    cat "$errors" >&2
    rm -f "$zerr"
    if [ "$zrc" -ne 0 ]; then
      echo "$0: zstd could not decompress the tree (zstd exit $zrc): the parts are not a valid save" >&2
      exit 1
    fi
    if [ "$rc" -ne 0 ] && ! repair_links "$errors" "$(dirname "$work")"; then
      echo "$0: unpacking the tree failed (tar exit $rc)" >&2
      exit 1
    fi
    rm -rf "$parts"
    df -h "$work" >&2 || true
    if [ -n "${GITHUB_ENV:-}" ]; then
      native=$work
      command -v cygpath > /dev/null 2>&1 && native=$(cygpath -m "$work")
      printf 'WORK=%s\nWORK_NATIVE=%s\n' "$work" "$native" >> "$GITHUB_ENV"
    fi
    echo "$work"
    ;;
  *)
    echo "$0: save or restore, not $mode" >&2
    exit 2
    ;;
esac
