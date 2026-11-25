#!/usr/bin/env bash
# Full 15-run E0 baseline on the P0 binary (95afaf78).
set -u
cd "$(dirname "$0")"

export ARM_ID="E0-BASE"
export QIDI_BIN="G:/qidicode/target/release/qidi.exe.new-95afaf78"
export QIDI_E0_ALLOW_WINDOWS=1
export QIDI_E0_ALLOW_ACK_NO_SANDBOX=1
export SYMBOL_REVIEWER="commander-static-review:2026-11-25-p0"
export SYMBOL_CALLER='crates/codegen/cf-sampler/src/actor/request_task.rs:957'
export SYMBOL_DECISION="PASS"

for task_id in T-TEST T-SYMBOL T-FEATURE; do
  for rep in r10 r11 r12 r13 r14; do
    echo "=== BEGIN $task_id $rep $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
    if bash ./run_e0.sh "$task_id" "$rep"; then
      echo "=== PASS $task_id $rep ==="
    else
      echo "=== FAIL $task_id $rep ==="
    fi
  done
done
