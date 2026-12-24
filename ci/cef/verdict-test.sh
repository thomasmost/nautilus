#!/usr/bin/env bash
# Trials of ci/cef/verdict.sh over the needs of a cef.yml run. Each case
# builds the needs JSON that GitHub would give (a result and a status
# output per stage; a stage that did not run is skipped with no outputs)
# and checks the verdict's exit status and its lines.
#
#   bash ci/cef/verdict-test.sh
#
# Exit 0 when every row passes. Needs bash and jq.
set -eo pipefail

here=$(cd "$(dirname "$0")" && pwd)
fails=0
check() {
  if [ "$2" = true ]; then
    echo "PASS $1"
  else
    echo "FAIL $1: ${3:-}"
    fails=$((fails + 1))
  fi
}

# needs_json GATE_RESULT GATE_GO ARM64 X64 WIN: each target's stages as
# "result:status" tokens, stage 1 first; "-" for no status output. Stages
# after the last token are skipped.
needs_json() {
  local entries="\"gate\":{\"result\":\"$1\",\"outputs\":{\"go\":\"$2\",\"tag\":\"cef-156.0.31-r1\"}}"
  local target spec tokens token result status n
  for target in macos-arm64 macos-x64 windows-x64; do
    case $target in
      macos-arm64) spec=$3 ;;
      macos-x64) spec=$4 ;;
      *) spec=$5 ;;
    esac
    read -r -a tokens <<< "$spec"
    for n in 1 2 3 4 5 6 7 8; do
      token=${tokens[$((n - 1))]:-skipped:-}
      result=${token%%:*}
      status=${token#*:}
      if [ "$status" = "-" ]; then
        entries="$entries,\"$target-$n\":{\"result\":\"$result\",\"outputs\":{}}"
      else
        entries="$entries,\"$target-$n\":{\"result\":\"$result\",\"outputs\":{\"status\":\"$status\"}}"
      fi
    done
  done
  printf '{%s}\n' "$entries"
}

# verdict NAME NEEDS [RESUME]: runs the verdict over NEEDS (RUN_ID 4242, and
# RESUME as given, or none), sets code and output.
verdict() {
  set +e
  output=$(NEEDS="$2" RUN_ID=4242 RESUME="${3-}" bash "$here/verdict.sh" 2>&1)
  code=$?
  set -e
}

nothing_running="skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-"

# 1. Each target built, at stages 1, 3 and 2: the archive of each is uploaded.
verdict built "$(needs_json success true "success:done" "success:running success:running success:done" "success:running success:done")"
check "built at stages 1, 3 and 2: exit 0" "$([ "$code" -eq 0 ] && echo true || echo false)" "code $code: $output"
check "each target's line names the stage that uploaded its archive" \
  "$(grep -q '^macos-arm64: built, macos-arm64-1 uploaded the archive$' <<< "$output" \
    && grep -q '^macos-x64: built, macos-x64-3 uploaded the archive$' <<< "$output" \
    && grep -q '^windows-x64: built, windows-x64-2 uploaded the archive$' <<< "$output" && echo true || echo false)" \
  "$output"

# 2. A chain that ran out of stages: one line naming its last stage only.
eight="success:running success:running success:running success:running success:running success:running success:running success:running"
verdict out-of-stages "$(needs_json success true "$eight" "success:done" "success:done")"
ran_out=$(grep 'ran out of stages' <<< "$output" || true)
check "a chain out of stages: exit 1" "$([ "$code" -eq 1 ] && echo true || echo false)" "code $code"
check "a chain out of stages names only its last stage" \
  "$([ "$(grep -o 'macos-arm64-[0-9]' <<< "$ran_out" | wc -l | tr -d ' ')" -eq 1 ] \
    && grep -q 'macos-arm64-8 ended running' <<< "$ran_out" && echo true || echo false)" "$ran_out"
check "a chain out of stages says its tree is saved, and how to go on" \
  "$(grep -q 'Its tree is saved. To go on, run cef.yml on the same branch with resume_run_id=4242' <<< "$ran_out" && echo true || echo false)" "$ran_out"

# 3. A stage failed at 2: the stage is named, and the tree wording is the new one.
verdict failed-at-2 "$(needs_json success true "success:running failure:failed" "success:done" "success:done")"
failed_line=$(grep '^::error::macos-arm64: a stage failed' <<< "$output" || true)
check "a failure at stage 2: exit 1, and stage 2 is named" \
  "$([ "$code" -eq 1 ] && grep -q 'macos-arm64: a stage failed or was cancelled: macos-arm64-2\.' <<< "$failed_line" && echo true || echo false)" \
  "code $code: $output"
check "a failure says the newest saved tree (this stage's, or the one before) is kept" \
  "$(grep -q "The newest saved tree (this stage's, or the one before) is kept; to resume after a fix, run cef.yml on the same branch with resume_run_id=4242" <<< "$failed_line" && echo true || echo false)" \
  "$failed_line"
check "the failure line no longer says a failed stage saves its tree" \
  "$(grep -q 'A failed stage saves its tree' <<< "$output" && echo false || echo true)" "$output"

# 4. A stage cancelled at 1 in a run that resumed nothing: the stage stage-1
# wording, which names no earlier stage and no resume id: there is no tree.
verdict cancelled-at-1 "$(needs_json success true "cancelled:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")"
cancel_line=$(grep '^::error::macos-arm64: a stage failed' <<< "$output" || true)
check "a stage cancelled at 1: exit 1, and stage 1 is named" \
  "$([ "$code" -eq 1 ] && grep -q 'macos-arm64-1\.' <<< "$cancel_line" && echo true || echo false)" "$output"
check "a stage 1 cancel does not claim an earlier stage kept the tree" \
  "$(grep -q "or the one before" <<< "$cancel_line" && echo false || echo true)" "$cancel_line"
check "a stage 1 cancel, no resume id: there is no tree, and the chain starts afresh" \
  "$(grep -q 'Stage 1 has no stage before it to keep a tree' <<< "$cancel_line" \
    && grep -q 'if this run saved cef-tree-macos-arm64-1 (its build got that far); otherwise there is no tree and the chain starts afresh' <<< "$cancel_line" \
    && grep -q 'resume_run_id=4242' <<< "$cancel_line" && echo true || echo false)" "$cancel_line"
other_ids=$(grep -o 'resume_run_id=[0-9]*' <<< "$cancel_line" | grep -v '^resume_run_id=4242$' || true)
check "a stage 1 cancel with no resume id names no other run" \
  "$([ -z "$other_ids" ] && echo true || echo false)" "$other_ids"

# 4b. The same cancel in a run that resumed run 777: the advice names 777 as well.
verdict cancelled-at-1-resumed "$(needs_json success true "cancelled:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")" 777
resumed_line=$(grep '^::error::macos-arm64: a stage failed' <<< "$output" || true)
check "a stage 1 cancel of a resumed run: exit 1" "$([ "$code" -eq 1 ] && echo true || echo false)" "code $code: $output"
check "a stage 1 cancel of a resumed run: this run's tree, else run 777, else afresh" \
  "$(grep -q 'This run was given resume_run_id=777. To resume after a fix' <<< "$resumed_line" \
    && grep -q 'if this run saved cef-tree-macos-arm64-1 (its build got that far), or else with resume_run_id=777; if run 777 left nothing for macos-arm64, the chain starts afresh' <<< "$resumed_line" && echo true || echo false)" "$resumed_line"
check "a stage 1 cancel of a resumed run says what the run was given, not what it carried on from" \
  "$(grep -q 'carried on' <<< "$resumed_line" && echo false || echo true)" "$resumed_line"

# 4c. A resume id that is not digits is refused before any line is printed.
verdict bad-resume-id "$(needs_json success true "cancelled:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")" "7;rm"
check "a resume id that is not digits: exit 1, and no verdict line" \
  "$([ "$code" -eq 1 ] && grep -q 'digits only' <<< "$output" && ! grep -q 'a stage failed' <<< "$output" && echo true || echo false)" "code $code: $output"

# 5. A stage that failed before it reported (no status output): the failure line.
verdict before-reporting "$(needs_json success true "failure:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")"
check "a failure before reporting: exit 1, the failure line, not a tree-saving claim" \
  "$([ "$code" -eq 1 ] && grep -q 'macos-arm64: a stage failed or was cancelled: macos-arm64-1\.' <<< "$output" && ! grep -q 'A failed stage saves its tree' <<< "$output" && echo true || echo false)" "$output"

# 5b. A stage 1 failure before it reported, in a run that resumed run 777: the
# advice names this run, then run 777, and claims no earlier stage's tree.
verdict failed-at-1-resumed "$(needs_json success true "failure:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")" 777
failed_one=$(grep '^::error::macos-arm64: a stage failed' <<< "$output" || true)
check "a stage 1 failure of a resumed run: exit 1, and the advice names run 777" \
  "$([ "$code" -eq 1 ] && grep -q 'macos-arm64-1\.' <<< "$failed_one" && grep -q 'or else with resume_run_id=777; if run 777 left nothing' <<< "$failed_one" && echo true || echo false)" "$output"
check "a stage 1 failure never claims a tree kept by an earlier stage" \
  "$(grep -q 'or the one before' <<< "$failed_one" && echo false || echo true)" "$failed_one"

# 5c. Mixed: a stage 1 failure in one chain (told run 777 is the fallback) and a
# stage 3 failure in another (told this run only). With resume_run_id given,
# the ids differ, so one extra line says what each id keeps.
extra_text="A resume id applies to every chain: resume_run_id=4242 keeps what this run saved for each chain that saved a tree or archive here, and a chain with nothing saved here starts afresh (its material is still in run 777); resume_run_id=777 keeps run 777's material for every chain, and so redoes this run's work for the chains that saved here."
mixed_needs=$(needs_json success true "failure:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:running success:running failure:failed" "success:done")
verdict mixed-resumed "$mixed_needs" 777
check "a mixed run that was given a resume id: exit 1, and the one extra line with its exact text" \
  "$([ "$code" -eq 1 ] && grep -Fxq "$extra_text" <<< "$output" && echo true || echo false)" "code $code: $output"
verdict mixed-not-resumed "$mixed_needs"
check "a mixed run that was given no resume id: exit 1, and no extra line" \
  "$([ "$code" -eq 1 ] && ! grep -q 'A resume id applies' <<< "$output" && echo true || echo false)" "code $code: $output"

# 5d. Two chains both failing at stage 1, with a resume id: their advice agrees,
# so there is no extra line.
verdict two-at-1-resumed "$(needs_json success true "failure:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "cancelled:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done")" 777
check "two chains failing at stage 1 with a resume id: exit 1, and no extra line" \
  "$([ "$code" -eq 1 ] && ! grep -q 'A resume id applies' <<< "$output" && echo true || echo false)" "code $code: $output"

# 6. Nothing to do: the gate said no, and every stage was skipped.
verdict nothing "$(needs_json success false "$nothing_running" "$nothing_running" "$nothing_running")"
check "nothing to do: exit 0 and the message" \
  "$([ "$code" -eq 0 ] && grep -q '^nothing to do: the release already holds all three archives' <<< "$output" && echo true || echo false)" "code $code: $output"

# 7. The gate failed: no stage ran, and the verdict is a failure.
verdict gate-failed "$(needs_json failure "" "$nothing_running" "$nothing_running" "$nothing_running")"
check "a gate that failed: exit 1 and the message" \
  "$([ "$code" -eq 1 ] && grep -q '^::error::the gate did not pass, so no stage ran' <<< "$output" && echo true || echo false)" "code $code: $output"

# 8. A stage with no state and no archive.
verdict no-state "$(needs_json success true "success:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:- skipped:-" "success:done" "success:done")"
check "a stage that reported no state: exit 1" \
  "$([ "$code" -eq 1 ] && grep -q 'macos-arm64: no stage reported a state' <<< "$output" && echo true || echo false)" "$output"

echo "RESULT $([ "$fails" -eq 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" -eq 0 ]
