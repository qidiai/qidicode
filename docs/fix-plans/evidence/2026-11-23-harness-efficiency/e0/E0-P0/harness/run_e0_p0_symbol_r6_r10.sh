#!/usr/bin/env bash
set -u
cd "$(dirname "$0")"
export ARM_ID="E0-P0"
export QIDI_E0_ALLOW_WINDOWS=1
export QIDI_E0_ALLOW_ACK_NO_SANDBOX=1
for rep in r6 r7 r8 r9 r10; do
  echo "=== BEGIN T-SYMBOL $rep $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
  if bash ./run_e0.sh T-SYMBOL "$rep"; then
    echo "=== WRAPPER_DONE T-SYMBOL $rep ==="
  else
    echo "=== WRAPPER_FAIL T-SYMBOL $rep ==="
  fi
done
