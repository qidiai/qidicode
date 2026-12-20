#!/usr/bin/env bash
# Read-only disk budget audit for qidicode dev machines (Linux / Git Bash).
# Reports free space and known hot spots; never deletes or moves anything.
#
# Usage: tools/ops/disk-audit.sh [REPO_ROOT]
# Env:   MIN_FREE_GB=80  warn below this many GB free on a relevant mount

set -u

MIN_FREE_GB="${MIN_FREE_GB:-80}"
REPO_ROOT="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
warn=0

echo "== Drives =="
df -Pk "$REPO_ROOT" "$HOME" 2>/dev/null | awk -v min="$MIN_FREE_GB" '
  NR == 1 { next }
  {
    free = int($4 / 1024 / 1024)
    flag = ""
    if (free < min) flag = " [LOW]"
    printf "%s: free %d GB (%s used)%s\n", $6, free, $5, flag
    if (free < min) low = 1
  }
  END { exit low }
' || warn=$((warn + 1))

release="$REPO_ROOT/target/release"
if [ -d "$release" ]; then
  mapfile -t backups < <(find "$release" -maxdepth 1 -type f -name 'qidi.exe.*' -printf '%s %f\n' 2>/dev/null | sort -rn)
  if [ "${#backups[@]}" -gt 0 ]; then
    total=0
    for line in "${backups[@]}"; do
      total=$((total + ${line%% *}))
    done
    echo "== Old qidi.exe backups: ${#backups[@]} files, $((total / 1024 / 1024)) MB (keep <= 2) =="
    printf '  %s\n' "${backups[@]}"
    [ "${#backups[@]}" -gt 2 ] && warn=$((warn + 1))
  fi
fi

tmp_root="$REPO_ROOT/target/tmp"
if [ -d "$tmp_root" ]; then
  wt_targets="$(find "$tmp_root" -mindepth 2 -maxdepth 2 -type d -name target 2>/dev/null)"
  if [ -n "$wt_targets" ]; then
    echo "== Worktree target dirs under target/tmp (review before removing) =="
    printf '  %s\n' $wt_targets
  fi
fi

downloads="$HOME/.qidi/downloads"
if [ -d "$downloads" ]; then
  tmps="$(find "$downloads" -maxdepth 1 -type f -name '*.tmp' -printf '%s %f\n' 2>/dev/null)"
  if [ -n "$tmps" ]; then
    echo "== Update temp files (remove only when no qidi update runs) =="
    printf '  %s\n' "$tmps"
    warn=$((warn + 1))
  fi
fi

log="$HOME/.qidi/logs/unified.jsonl"
if [ -f "$log" ]; then
  echo "== unified.jsonl: $(du -h "$log" | cut -f1) =="
fi

if [ "${AUDIT_DEEP:-0}" = "1" ]; then
  if [ -d "$HOME/.cargo/registry" ]; then
    echo "== Cargo registry: $(du -sh "$HOME/.cargo/registry" 2>/dev/null | cut -f1) =="
  fi
  if [ -d "$REPO_ROOT/target" ]; then
    echo "== target/: $(du -sh "$REPO_ROOT/target" 2>/dev/null | cut -f1) =="
  fi
fi

if [ "$warn" -gt 0 ]; then
  echo "WARN: $warn budget item(s) need attention"
  exit 1
fi
echo "OK: disk budget looks healthy"
