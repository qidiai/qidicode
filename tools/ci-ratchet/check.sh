#!/usr/bin/env bash
#
# ci-ratchet — fmt / clippy / deny 债务棘轮比对器（T-06 6.3）
#
# 用途：把「本次采集到的当前发现清单」与仓库内冻结基线逐条做多重集比对：
#   * 当前出现基线里没有的条目 => exit 1（CI 红，禁止新增债务）
#   * 已有基线条目原样存在       => 不阻塞
#   * 基线条目在当前已消失       => 只提示（可删基线行收紧棘轮，不发红）
#
# 本脚本只依赖 bash + awk + sort（零 Rust 工具链依赖），耗时毫秒级。
# 采集当前发现清单由 collect.sh 在 CI 的工具链步骤里完成，产物是纯文本：
#   <current-dir>/fmt.txt
#   <current-dir>/clippy.txt
#   <current-dir>/deny.txt
#
# 用法：
#   bash tools/ci-ratchet/check.sh <current-dir>
#   RATCHET_BASELINE_DIR=/path/to/baseline bash tools/ci-ratchet/check.sh <current-dir>
#
# 退出码：0 绿 / 1 有新发现 / 2 用法或输入缺失。

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 2
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)" || exit 2
BASELINE_DIR="${RATCHET_BASELINE_DIR:-$SCRIPT_DIR/baseline}"

if [ "$#" -ne 1 ]; then
  echo "usage: bash tools/ci-ratchet/check.sh <current-dir>" >&2
  exit 2
fi

CURRENT_DIR="$1"
if [ ! -d "$CURRENT_DIR" ]; then
  echo "ci-ratchet: current dir not found: $CURRENT_DIR" >&2
  exit 2
fi
if [ ! -d "$BASELINE_DIR" ]; then
  echo "ci-ratchet: baseline dir not found: $BASELINE_DIR" >&2
  exit 2
fi

TMP_DIR="$(mktemp -d)" || exit 2
trap 'rm -rf "$TMP_DIR"' EXIT

OVERALL=0
for kind in fmt clippy deny; do
  BASE_FILE="$BASELINE_DIR/$kind.txt"
  CUR_FILE="$CURRENT_DIR/$kind.txt"

  if [ ! -f "$BASE_FILE" ]; then
    echo "ci-ratchet[$kind]: ERROR baseline missing: $BASE_FILE" >&2
    exit 2
  fi
  if [ ! -f "$CUR_FILE" ]; then
    echo "ci-ratchet[$kind]: ERROR current list missing: $CUR_FILE" >&2
    exit 2
  fi

  # 统一排序后做多重集比较，重复条目按出现次数计入。
  LC_ALL=C sort "$BASE_FILE" > "$TMP_DIR/base.sorted" || exit 2
  LC_ALL=C sort "$CUR_FILE" > "$TMP_DIR/cur.sorted" || exit 2

  NEW_FILE="$TMP_DIR/new.txt"
  STALE_FILE="$TMP_DIR/stale.txt"
  : > "$NEW_FILE"
  : > "$STALE_FILE"

  awk -v newfile="$NEW_FILE" -v stalefile="$STALE_FILE" '
    NR == FNR { base[$0]++; next }
    {
      if (base[$0] > 0) {
        base[$0]--
      } else {
        print $0 >> newfile
      }
    }
    END {
      stale = 0
      for (line in base) stale += base[line]
      print stale > stalefile
    }
  ' "$TMP_DIR/base.sorted" "$TMP_DIR/cur.sorted" || exit 2

  NEW_COUNT="$(wc -l < "$NEW_FILE" | tr -d '[:space:]')"
  STALE_COUNT="$(tr -d '[:space:]' < "$STALE_FILE")"
  NEW_COUNT="${NEW_COUNT:-0}"
  STALE_COUNT="${STALE_COUNT:-0}"

  if [ "$NEW_COUNT" -gt 0 ]; then
    echo "ci-ratchet[$kind]: FAIL — $NEW_COUNT new finding(s) not in baseline:"
    head -n 20 "$NEW_FILE" | sed 's/^/  + /'
    if [ "$NEW_COUNT" -gt 20 ]; then
      echo "  ... and $((NEW_COUNT - 20)) more (full list: $CUR_FILE)"
    fi
    OVERALL=1
  else
    echo "ci-ratchet[$kind]: ok (0 new)"
  fi

  if [ "$STALE_COUNT" -gt 0 ]; then
    echo "ci-ratchet[$kind]: note — $STALE_COUNT baseline entry/entries no longer present; remove them from $kind.txt to tighten the ratchet."
  fi
done

if [ "$OVERALL" -ne 0 ]; then
  echo "ci-ratchet: FAILED (new debt introduced; fix the code or, for an approved baseline change, follow tools/ci-ratchet/README.md)"
  exit 1
fi

echo "ci-ratchet: OK (no new fmt/clippy/deny findings)"
exit 0
