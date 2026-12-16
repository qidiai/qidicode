#!/usr/bin/env bash
#
# ci-ratchet — 采集当前 fmt / clippy / deny 发现并归一化为棘轮指纹。
#
# 本脚本需要完整 Rust 工具链（cargo / rustfmt / clippy）与 cargo-deny，供
# ci-ratchet CI job 或维护者本地生成 current 清单；比对逻辑在零工具链依赖的
# check.sh 里完成。
#
# 用法：
#   bash tools/ci-ratchet/collect.sh [<out-dir>]
# 产物（均为 LC_ALL=C 排序的纯文本）：
#   <out-dir>/fmt.txt, clippy.txt, deny.txt
#   <out-dir>/raw/  （原始输出，便于排查）
# 退出码：0 采集完成（发现条目多少不影响退出码）/ 2 工具或输入错误。

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 2
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)" || exit 2
OUT_DIR="${1:-$REPO_ROOT/target/tmp/ci-ratchet}"
RAW_DIR="$OUT_DIR/raw"

if ! command -v cargo >/dev/null 2>&1; then
  echo "ci-ratchet collect: cargo not found in PATH" >&2
  exit 2
fi
if ! cargo fmt --version >/dev/null 2>&1; then
  echo "ci-ratchet collect: rustfmt component missing (cargo fmt --version failed)" >&2
  exit 2
fi
if ! cargo clippy --version >/dev/null 2>&1; then
  echo "ci-ratchet collect: clippy component missing (cargo clippy --version failed)" >&2
  exit 2
fi
if ! cargo deny --version >/dev/null 2>&1; then
  echo "ci-ratchet collect: cargo-deny not found in PATH" >&2
  exit 2
fi

if command -v python3 >/dev/null 2>&1 && python3 -c 'import sys' >/dev/null 2>&1; then
  PYTHON=python3
elif command -v python >/dev/null 2>&1 && python -c 'import sys' >/dev/null 2>&1; then
  PYTHON=python
else
  echo "ci-ratchet collect: python3/python not found (needed to parse clippy/deny JSON)" >&2
  exit 2
fi

mkdir -p "$RAW_DIR" || exit 2

ROOT_M="$REPO_ROOT"
if command -v cygpath >/dev/null 2>&1; then
  ROOT_M="$(cd "$REPO_ROOT" && cygpath -m "$PWD" 2>/dev/null || printf '%s' "$REPO_ROOT")"
fi

# 1) fmt — cargo fmt --check 在存在差异时返回 1；>1 且没有 Diff 行视为工具错误。
(
  cd "$REPO_ROOT" || exit 2
  cargo fmt --check
) > "$RAW_DIR/fmt.raw" 2>&1
FMT_RC=$?
if [ "$FMT_RC" -ne 0 ] && ! grep -q '^Diff in ' "$RAW_DIR/fmt.raw"; then
  echo "ci-ratchet collect: cargo fmt --check failed unexpectedly (exit $FMT_RC):" >&2
  tail -n 20 "$RAW_DIR/fmt.raw" >&2
  exit 2
fi
"$PYTHON" "$SCRIPT_DIR/normalize.py" fmt "$RAW_DIR/fmt.raw" "$REPO_ROOT" "$ROOT_M" \
  > "$OUT_DIR/fmt.txt" || exit 2

# 2) clippy — 故意不带 `-D warnings`：否则第一个 crate 的 warning 变 error 后
#    cargo 会停止编译依赖它的 crate（实测 cf-tool-types 的两个 warn 掩盖了
#    整个 workspace 其余 clippy 债务），棘轮基线必须拿到全量清单。
(
  cd "$REPO_ROOT" || exit 2
  cargo clippy --workspace --locked --message-format=json
) > "$RAW_DIR/clippy.raw" 2> "$RAW_DIR/clippy.err"
CLIPPY_RC=$?
if [ "$CLIPPY_RC" -ne 0 ] && [ "$CLIPPY_RC" -ne 101 ]; then
  echo "ci-ratchet collect: cargo clippy failed unexpectedly (exit $CLIPPY_RC):" >&2
  tail -n 20 "$RAW_DIR/clippy.err" >&2
  exit 2
fi
"$PYTHON" "$SCRIPT_DIR/normalize.py" clippy "$RAW_DIR/clippy.raw" "$REPO_ROOT" "$ROOT_M" \
  > "$OUT_DIR/clippy.txt" || {
  echo "ci-ratchet collect: clippy normalization failed; stderr tail:" >&2
  tail -n 20 "$RAW_DIR/clippy.err" >&2
  exit 2
}

# 3) deny — cargo-deny 在存在违规时返回非 0；JSON 事件写 stderr，合并解析。
(
  cd "$REPO_ROOT" || exit 2
  cargo deny --format json check
) > "$RAW_DIR/deny.raw" 2>&1
"$PYTHON" "$SCRIPT_DIR/normalize.py" deny "$RAW_DIR/deny.raw" "$REPO_ROOT" "$ROOT_M" \
  > "$OUT_DIR/deny.txt" || {
  echo "ci-ratchet collect: deny normalization failed; raw tail:" >&2
  tail -n 20 "$RAW_DIR/deny.raw" >&2
  exit 2
}

for kind in fmt clippy deny; do
  LC_ALL=C sort -o "$OUT_DIR/$kind.txt" "$OUT_DIR/$kind.txt" || exit 2
  count="$(wc -l < "$OUT_DIR/$kind.txt" | tr -d '[:space:]')"
  echo "ci-ratchet collect: $kind = $count item(s)"
done
echo "ci-ratchet collect: wrote $OUT_DIR"
