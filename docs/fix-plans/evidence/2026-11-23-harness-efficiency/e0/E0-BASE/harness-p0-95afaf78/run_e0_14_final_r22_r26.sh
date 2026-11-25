#!/usr/bin/env bash
# Remaining 14 final E0 runs; T-TEST r22 already passed with 0 missing fields.
set -u
cd "$(dirname "$0")"

export ARM_ID="E0-BASE"
export QIDI_BIN="G:/qidicode/target/release/qidi.exe.new-95afaf78"
export QIDI_E0_ALLOW_WINDOWS=1
export QIDI_E0_ALLOW_ACK_NO_SANDBOX=1
export SYMBOL_REVIEWER="commander-static-review:2026-11-26-final"
export SYMBOL_CALLER='crates/codegen/cf-sampler/src/actor/request_task.rs:957'
export SYMBOL_DECISION="PASS"

run_one() {
  local task_id="$1" rep="$2"
  echo "=== BEGIN $task_id $rep $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
  if bash ./run_e0.sh "$task_id" "$rep"; then
    echo "=== WRAPPER_DONE $task_id $rep ==="
  else
    echo "=== WRAPPER_FAIL $task_id $rep ==="
  fi
}

for rep in r23 r24 r25 r26; do run_one T-TEST "$rep"; done
for task_id in T-SYMBOL T-FEATURE; do
  for rep in r22 r23 r24 r25 r26; do run_one "$task_id" "$rep"; done
done
