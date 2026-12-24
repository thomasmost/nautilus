#!/usr/bin/env bash
# The verdict on a cef.yml run's chains: for each target, whether a stage
# uploaded its archive, and what to do when none did. cef.yml's verdict
# job runs it with the run's needs as JSON (toJSON(needs)) in NEEDS and the
# run id in RUN_ID; exit 0 when every target is built or nothing was to do,
# else 1.
#
#   NEEDS='<toJSON(needs)>' RUN_ID=<id> bash ci/cef/verdict.sh
#
# Trials: ci/cef/verdict-test.sh. Needs jq.
set -euo pipefail

: "${NEEDS:?NEEDS is not set}" "${RUN_ID:?RUN_ID is not set}"

if [ "$(jq -r '.gate.result' <<< "$NEEDS")" != "success" ]; then
  echo "::error::the gate did not pass, so no stage ran"
  exit 1
fi
if [ "$(jq -r '.gate.outputs.go' <<< "$NEEDS")" != "true" ]; then
  echo "nothing to do: the release already holds all three archives (force builds it again)"
  exit 0
fi
status=0
for target in macos-arm64 macos-x64 windows-x64; do
  failed=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.result == "failure" or .value.result == "cancelled") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  built=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.outputs.status == "done") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  running=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.outputs.status == "running") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  if [ -n "$failed" ]; then
    echo "::error::$target: a stage failed or was cancelled: $failed. The newest saved tree (this stage's, or the one before) is kept; to resume after a fix, run cef.yml on the same branch with resume_run_id=$RUN_ID"
    status=1
  elif [ -n "$built" ]; then
    echo "$target: built, $built uploaded the archive"
  elif [ -n "$running" ]; then
    # Every running stage has a stage after it but the last: that one ran out.
    last=$(tr ' ' '\n' <<< "$running" | awk -F- '{ print $NF "\t" $0 }' | sort -n -k1,1 | tail -1 | cut -f2-)
    echo "::error::$target: the chain ran out of stages: $last ended running, and no stage follows it. Its tree is saved. To go on, run cef.yml on the same branch with resume_run_id=$RUN_ID (gh workflow run cef.yml --ref <branch> -f resume_run_id=$RUN_ID)"
    status=1
  else
    echo "::error::$target: no stage reported a state, so there is no archive"
    status=1
  fi
done
exit "$status"
