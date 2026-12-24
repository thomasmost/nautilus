#!/usr/bin/env bash
# The verdict on a cef.yml run's chains: for each target, whether a stage
# uploaded its archive, and what to do when none did. cef.yml's verdict
# job runs it with the run's needs as JSON (toJSON(needs)) in NEEDS and the
# run id in RUN_ID, and the run id it resumed, if any, in RESUME; exit 0 when
# every target is built or nothing was to do, else 1.
#
#   NEEDS='<toJSON(needs)>' RUN_ID=<id> [RESUME=<id>] bash ci/cef/verdict.sh
#
# Trials: ci/cef/verdict-test.sh. Needs jq.
set -euo pipefail

: "${NEEDS:?NEEDS is not set}" "${RUN_ID:?RUN_ID is not set}"
# The run this one resumed (cef.yml's resume_run_id), when it was given one.
resume=${RESUME:-}
if [ -n "$resume" ] && [[ ! $resume =~ ^[0-9]+$ ]]; then
  echo "::error::resume_run_id is not a run id (digits only): '$resume'"
  exit 1
fi

# The advice after a failure or cancel at stage 1, the first stage of a
# chain: no earlier stage of this run saved a tree for it to keep. This
# job reads no artifacts, so it cannot say whether this run saved
# cef-tree-<target>-1 (its build got that far); it says what to do in each case.
stage_one_advice() {  # target
  if [ -n "$resume" ]; then
    echo "This run was given resume_run_id=$resume. To resume after a fix, run cef.yml on the same branch with resume_run_id=$RUN_ID if this run saved cef-tree-$1-1 (its build got that far), or else with resume_run_id=$resume; if run $resume left nothing for $1, the chain starts afresh."
  else
    echo "Stage 1 has no stage before it to keep a tree. To resume after a fix, run cef.yml on the same branch with resume_run_id=$RUN_ID if this run saved cef-tree-$1-1 (its build got that far); otherwise there is no tree and the chain starts afresh."
  fi
}

if [ "$(jq -r '.gate.result' <<< "$NEEDS")" != "success" ]; then
  echo "::error::the gate did not pass, so no stage ran"
  exit 1
fi
if [ "$(jq -r '.gate.outputs.go' <<< "$NEEDS")" != "true" ]; then
  echo "nothing to do: the release already holds all three archives (force builds it again)"
  exit 0
fi
status=0
# Whether a stage-1 failure (told to resume from this run or from the run
# given) and a later failure or a chain out of stages (told to resume from
# this run) were both advised: their ids differ when a resume id was given.
stage_one_advised=false
later_advised=false
for target in macos-arm64 macos-x64 windows-x64; do
  failed=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.result == "failure" or .value.result == "cancelled") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  built=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.outputs.status == "done") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  running=$(jq -r --arg p "$target-" 'to_entries[] | select(.key | startswith($p)) | select(.value.outputs.status == "running") | .key' <<< "$NEEDS" | paste -sd ' ' -)
  if [ "$failed" = "$target-1" ]; then
    echo "::error::$target: a stage failed or was cancelled: $failed. $(stage_one_advice "$target")"
    status=1
    if [ -n "$resume" ]; then stage_one_advised=true; fi
  elif [ -n "$failed" ]; then
    echo "::error::$target: a stage failed or was cancelled: $failed. The newest saved tree (this stage's, or the one before) is kept; to resume after a fix, run cef.yml on the same branch with resume_run_id=$RUN_ID"
    status=1
    later_advised=true
  elif [ -n "$built" ]; then
    echo "$target: built, $built uploaded the archive"
  elif [ -n "$running" ]; then
    # Every running stage has a stage after it but the last: that one ran out.
    last=$(tr ' ' '\n' <<< "$running" | awk -F- '{ print $NF "\t" $0 }' | sort -n -k1,1 | tail -1 | cut -f2-)
    echo "::error::$target: the chain ran out of stages: $last ended running, and no stage follows it. Its tree is saved. To go on, run cef.yml on the same branch with resume_run_id=$RUN_ID (gh workflow run cef.yml --ref <branch> -f resume_run_id=$RUN_ID)"
    status=1
    later_advised=true
  else
    echo "::error::$target: no stage reported a state, so there is no archive"
    status=1
  fi
done
if [ "$stage_one_advised" = true ] && [ "$later_advised" = true ]; then
  echo "A resume id applies to every chain: resume_run_id=$RUN_ID keeps what this run saved for each chain that saved a tree or archive here, and a chain with nothing saved here starts afresh (its material is still in run $resume); resume_run_id=$resume keeps run $resume's material for every chain, and so redoes this run's work for the chains that saved here."
fi
exit "$status"
