#!/usr/bin/env bash
# Make a Windows runner ready for a stage of the CEF build (Git Bash).
#
#   ci/cef/windows-prepare.sh
#
# Frees disk, picks the roomier of C: and D: for a new tree (a restored
# tree goes back where it was saved from: ci/cef/tree.sh), moves the
# temporary directories there, finds Visual Studio, and makes sure zstd
# is there. Writes to $GITHUB_ENV: WORK and WORK_NATIVE (the tree, as
# bash and as the actions name it), PARTS (where a saved tree's parts
# go), TEMP, TMP, VPYTHON_VIRTUALENV_ROOT, GYP_MSVS_VERSION and
# vs<year>_install.
set -euo pipefail

df -h /c /d 2> /dev/null || true
rm -rf /c/Android "/c/Program Files (x86)/Android" /c/ghcup /c/Strawberry /c/rtools* \
  "/c/Program Files/dotnet" "/c/Program Files/MongoDB" "/c/Program Files/PostgreSQL" \
  /c/msys64 /c/Miniconda /c/tools/php* 2> /dev/null || true
# The tool cache, but for Python, which actions/setup-python put there.
for tool in "${RUNNER_TOOL_CACHE:-/c/hostedtoolcache/windows}"/*; do
  if [ "$(basename "$tool")" != Python ]; then
    rm -rf "$tool" 2> /dev/null || true
  fi
done

free() { df -k "$1" | awk 'NR == 2 { print $4 }'; }
drive=c
if [ -d /d ] && [ "$(free /d)" -gt "$(free /c)" ]; then
  drive=d
fi
letter=$(echo "$drive" | tr '[:lower:]' '[:upper:]')
mkdir -p "/$drive/tmp" "/$drive/vpython"
df -h /c /d 2> /dev/null || true
echo "a new tree goes to /$drive/cef"

git config --global core.longpaths true
if ! command -v zstd > /dev/null 2>&1; then
  choco install zstandard -y --no-progress
fi

installer="/c/Program Files (x86)/Microsoft Visual Studio/Installer"
vs=$("$installer/vswhere.exe" -latest -products '*' -property installationPath | tr -d '\r')
major=$("$installer/vswhere.exe" -latest -products '*' -property installationVersion | tr -d '\r' | cut -d. -f1)
case "$major" in
  17) year=2022 ;;
  18) year=2026 ;;
  *)
    echo "::error::Visual Studio '$major' at '$vs': Chromium knows 2022 (17) and 2026 (18)"
    exit 1
    ;;
esac
echo "Visual Studio $year at $vs"

{
  echo "WORK=/$drive/cef"
  echo "WORK_NATIVE=$letter:/cef"
  echo "PARTS=$(cygpath -m "$RUNNER_TEMP")/cef-parts"
  # Backslashes: cmd and depot_tools' batch files read these.
  printf 'TEMP=%s:\\tmp\n' "$letter"
  printf 'TMP=%s:\\tmp\n' "$letter"
  printf 'VPYTHON_VIRTUALENV_ROOT=%s:\\vpython\n' "$letter"
  echo "GYP_MSVS_VERSION=$year"
  echo "vs${year}_install=$vs"
} >> "$GITHUB_ENV"
