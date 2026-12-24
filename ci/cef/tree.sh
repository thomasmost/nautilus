#!/usr/bin/env bash
# Save the CEF build tree for the next stage, or restore one.
#
#   ci/cef/tree.sh save    <work dir> <parts dir>
#   ci/cef/tree.sh restore <work dir> <parts dir>
#
# The tree goes through tar and zstd into one file, which is then cut
# into parts of 1 GB (an upload of many files resumes better than one
# of tens of GB; writing the file first and cutting it after is twice
# as fast as cutting a pipe). The tree is removed as it is packed: a
# runner has no room for both. Test data that the build files do not
# name is dropped first.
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

tar=tar
command -v gtar > /dev/null 2>&1 && tar=gtar

# Git Bash's tar cannot make a link whose target comes later in the
# archive, and exits 2 having unpacked everything else. Make those
# links afterwards; anything else in its errors is a real failure.
repair_links() {
  local errors=$1 dest=$2 line link target
  local pattern="^tar: (.+): Cannot create symlink to '(.+)': No such file or directory$"
  if grep -Ev "Cannot create symlink to|Exiting with failure status" "$errors" | grep -q .; then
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
      [ -e "$target" ] && cp -r "$target" "$(basename "$link")"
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
    if "$tar" --version 2> /dev/null | grep -q "GNU tar"; then
      remove="--remove-files"
    fi
    "$tar" $remove -C "$(dirname "$work")" -cf - "$(basename "$work")" \
      | zstd -q -T0 -10 --long=27 -o "$whole"
    rm -rf "$work"
    split -b 1000m "$whole" "$whole."
    rm "$whole"
    ls -l "$parts" | awk '$5 ~ /^[0-9]+$/ { n += 1; total += $5 } END { printf "saved %d files, %.1f GB\n", n, total / 1e9 }'
    ;;
  restore)
    if ! ls "$whole".?? > /dev/null 2>&1; then
      echo "$0: no tree parts in $parts" >&2
      exit 1
    fi
    if [ -f "$parts/work.txt" ]; then
      work=$(cat "$parts/work.txt")
    fi
    mkdir -p "$(dirname "$work")"
    : > "$whole"
    for part in "$whole".??; do
      cat "$part" >> "$whole"
      rm "$part"
    done
    errors=$(mktemp)
    rc=0
    zstd -d -q --long=27 -c "$whole" | "$tar" -C "$(dirname "$work")" -xf - 2> "$errors" || rc=$?
    rm -f "$whole"
    cat "$errors" >&2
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
