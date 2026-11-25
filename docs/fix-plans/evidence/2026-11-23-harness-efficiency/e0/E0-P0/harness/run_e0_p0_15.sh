#!/usr/bin/env bash
# Final E0-P0 baseline: 3 task classes x 5 reps on binary 95afaf78.
set -u
cd "$(dirname "$0")"

export ARM_ID="E0-P0"
export QIDI_E0_ALLOW_WINDOWS=1
export QIDI_E0_ALLOW_ACK_NO_SANDBOX=1

for task_id in T-TEST T-SYMBOL T-FEATURE; do
  for rep in r1 r2 r3 r4 r5; do
    echo "=== BEGIN $task_id $rep $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
    if bash ./run_e0.sh "$task_id" "$rep"; then
      echo "=== WRAPPER_DONE $task_id $rep ==="
    else
      echo "=== WRAPPER_FAIL $task_id $rep ==="
    fi
  done
done
