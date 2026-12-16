#!/usr/bin/env bash
# I4-A3 + I4-A4 验收：用户可见深链接全面切换到一次性配对码（p=），且二维码主链接为
#   App 深链接 scheme（qidi://pair#u=…），不再出现长期 secret（&k= / server-key=）
#   权威规格: docs/mobile/i4-a3-pairing-qr.md §4 Workstream Acceptance
#             docs/mobile/i4-a4-qr-deeplink.md §2 Acceptance / §3 验收标准
#   增量断言（I4-A4）：--link-only 输出必须含 `qidi://pair#u=` 前缀，且该前缀行是主链接
#   （二维码主链接不得回退成 http 浏览器 URL）；浏览器兜底 URL 仍可打印，但不得携带
#   配对码/密钥；静态/动态两侧继续禁止 `&k=`、`server-key=`。
# 用法:
#   bash tools/acceptance/pairing_link_accept.sh
#   KEEP_TMP=1 bash tools/acceptance/pairing_link_accept.sh   # 保留动态检查临时目录以便排查
# 退出码: 0 = 全部 PASS；非 0 = 存在 FAIL。CI / 本地均可重复运行，无副作用（不动仓库文件）。
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

SHELL_SCRIPTS=(mobile/start-server.sh tools/deploy/linux/install.sh tools/deploy/linux/rotate-secret.sh)
STATIC_TARGETS=("${SHELL_SCRIPTS[@]}" mobile/start-server.ps1)
SELF_REL="tools/acceptance/pairing_link_accept.sh"
LINK_SCRIPT="mobile/start-server.sh"
QR_SCRIPT="mobile/make-qr.mjs"

# 动态检查夹具：fake qidi 的固定输出 + 一个绝不该出现在输出里的 secret 字面量
FAKE_CODE="pair_test123abc"
FAKE_EXPIRES="2026-12-01T12:05:00Z"
FAKE_SECRET="FAKESECRET_donotprint_6f2a9c"

TMP=""
cleanup() {
  if [[ -n "$TMP" && -d "$TMP" ]]; then
    if [[ "${KEEP_TMP:-0}" == "1" ]]; then
      printf '\n(保留临时目录: %s)\n' "$TMP"
    else
      rm -rf "$TMP"
    fi
  fi
}
trap cleanup EXIT

STEP=0
FAILURES=0
pass() { STEP=$((STEP + 1)); printf 'PASS  [%02d] %s\n' "$STEP" "$*"; }
fail() { STEP=$((STEP + 1)); FAILURES=$((FAILURES + 1)); printf 'FAIL  [%02d] %s\n' "$STEP" "$*" >&2; }

echo "I4-A3 + I4-A4 pairing link acceptance"
echo "repo: $REPO_ROOT"
echo

# ---------------------------------------------------------------- 0. 前置检查
echo "== 0. 前置检查 =="
for f in "${STATIC_TARGETS[@]}" "$QR_SCRIPT"; do
  if [[ -f "$f" ]]; then
    pass "存在 $f"
  else
    fail "缺少文件 $f"
  fi
done
for bin in bash node; do
  if command -v "$bin" >/dev/null 2>&1; then
    pass "可用命令 $bin ($("$bin" --version 2>&1 | head -1))"
  else
    fail "缺少命令 $bin（语法检查/动态检查无法进行）"
  fi
done

# ----------------------------------------------------------- 1. bash -n 检查
echo
echo "== 1. bash -n 语法检查 =="
for f in "${SHELL_SCRIPTS[@]}" "$SELF_REL"; do
  if [[ ! -f "$f" ]]; then
    fail "bash -n $f：文件不存在"
  elif err="$(bash -n "$f" 2>&1)"; then
    pass "bash -n $f"
  else
    fail "bash -n $f：${err}"
  fi
done

# -------------------------------------------------------------- 2. node --check
echo
echo "== 2. node --check $QR_SCRIPT =="
if ! command -v node >/dev/null 2>&1; then
  fail "$QR_SCRIPT：node 不可用，无法做语法检查"
elif [[ ! -f "$QR_SCRIPT" ]]; then
  fail "$QR_SCRIPT：文件不存在"
elif err="$(node --check "$QR_SCRIPT" 2>&1)"; then
  pass "node --check $QR_SCRIPT"
else
  fail "node --check $QR_SCRIPT：${err}"
fi

# ----------------------------------------------------------------- 3. 静态检查
echo
echo "== 3. 静态检查（禁止 &k= / server-key=；必须含 agent pairing create、p= 与 qidi://pair#）=="
for f in "${STATIC_TARGETS[@]}"; do
  if [[ ! -f "$f" ]]; then
    fail "$f：文件不存在，跳过静态检查"
    continue
  fi

  if hits="$(grep -nE -- '&k=' "$f" 2>/dev/null | head -3)"; then
    fail "$f：仍存在生成 '&k=' 长期 secret 链接的代码 → $(printf '%s' "$hits" | tr '\n' ' ')"
  else
    pass "$f：未出现 '&k='"
  fi

  if hits="$(grep -niE -- 'server-key=' "$f" 2>/dev/null | head -3)"; then
    fail "$f：仍存在 'server-key=' 输出 → $(printf '%s' "$hits" | tr '\n' ' ')"
  else
    pass "$f：未出现 'server-key='"
  fi

  if grep -qF -- 'agent pairing create' "$f" 2>/dev/null; then
    pass "$f：含 'agent pairing create'"
  else
    fail "$f：缺少 'agent pairing create'（配对码必须由 CLI 生成，见规格 §1.2）"
  fi

  if grep -qE -- '(^|[&?])p=' "$f" 2>/dev/null; then
    pass "$f：含 'p=' 深链接字段"
  else
    fail "$f：缺少 'p=' 深链接字段（链接必须携带一次性配对码）"
  fi

  # I4-A4 §1.3：四个脚本的二维码/深链接必须统一为 qidi://pair#…（扫码直接唤起 App）
  if grep -qF -- 'qidi://pair#' "$f" 2>/dev/null; then
    pass "$f：含 'qidi://pair#' App 深链接 scheme"
  else
    fail "$f：未出现 'qidi://pair#'（二维码主链接必须为 qidi://pair#u=…，见 i4-a4 §1.1/§1.3）"
  fi
done

# ----------------------------------------------------------------- 4. 动态检查
echo
echo "== 4. 动态检查 $LINK_SCRIPT --link-only =="
DYNAMIC_BLOCKED=0
if [[ ! -f "$LINK_SCRIPT" ]]; then
  fail "$LINK_SCRIPT：文件不存在，动态检查无法进行"
  DYNAMIC_BLOCKED=1
elif ! grep -qF -- '--link-only' "$LINK_SCRIPT"; then
  fail "$LINK_SCRIPT：尚不支持 --link-only，动态检查无法进行（不伪造 PASS）"
  DYNAMIC_BLOCKED=1
fi

if [[ "$DYNAMIC_BLOCKED" == "1" ]]; then
  cat >&2 <<'HINT'

  [阻塞说明] Workstream Mobile 尚未落地，本脚本不会伪造 PASS。
  mobile/start-server.sh 需按 docs/mobile/i4-a3-pairing-qr.md §2 补齐：
    * 新增 --link-only：只生成配对码并打印链接/二维码，不启动 serve / 静态托管；
    * 新增 --device-name NAME（可选），透传给配对码生成；
    * 调 `qidi agent pairing create --json`，解析 code / expiresAt；
    * 深链接改用 &p=${code}，删除 &k=${SECRET}；不再打印 secret 值
      （SECRET 仅保留给 serve 的 legacy 逃生口）。
  并按 docs/mobile/i4-a4-qr-deeplink.md §1.3 把二维码主链接改为：
    qidi://pair#u=<urlencoded ws>&p=<code>&c=<urlencoded cwd>&go=1
    同时仍打印浏览器兜底 http://<lan>:8419/（不带 p= / 密钥），且它不得作主链接。
  补齐后重跑: bash tools/acceptance/pairing_link_accept.sh
HINT
fi

if [[ "$DYNAMIC_BLOCKED" == "0" ]]; then
  TMP="$(mktemp -d "${TMPDIR:-/tmp}/pairing-accept.XXXXXX")"
  mkdir -p "$TMP/bin"
  CALLS="$TMP/qidi-calls.log"
  : >"$CALLS"

  # fake qidi 置于 PATH 首位：仅对 `agent pairing create` 回固定 JSON，其余安静成功
  cat >"$TMP/bin/qidi" <<FAKE
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$CALLS"
case "\$*" in
  *"agent pairing create"*)
    printf '{"code":"%s","expiresAt":"%s"}\n' "$FAKE_CODE" "$FAKE_EXPIRES"
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
FAKE
  chmod +x "$TMP/bin/qidi"
  pass "夹具就绪：fake qidi（code=$FAKE_CODE）"

  OUT="$TMP/start-server.out"
  RC=0
  set +e
  PATH="$TMP/bin:$PATH" \
    QIDI_AGENT_SECRET="$FAKE_SECRET" \
    timeout 60 bash "$LINK_SCRIPT" --link-only --device-name "Test Phone" >"$OUT" 2>&1
  RC=$?
  set -e

  if [[ "$RC" -eq 0 ]]; then
    pass "bash $LINK_SCRIPT --link-only 退出码 0"
  else
    fail "bash $LINK_SCRIPT --link-only 退出码 ${RC}（见下方原始输出）"
  fi

  echo "---- $LINK_SCRIPT --link-only 原始输出 ----"
  sed 's/^/  | /' "$OUT" 2>/dev/null || true
  echo "---- 原始输出结束 ----"

  if [[ -f "$OUT" ]]; then
    if grep -qF -- 'p=pair_test' "$OUT"; then
      pass "输出含一次性配对码字段 'p=pair_test…'"
    else
      fail "输出缺少 'p=pair_test…'（链接未携带配对码）"
    fi

    if grep -qF -- 'go=1' "$OUT"; then
      pass "输出含 'go=1'"
    else
      fail "输出缺少 'go=1'（扫码后无法自动连接）"
    fi

    # ---- I4-A4 增量：二维码主链接必须是 App 深链接 qidi://pair#u=… ----
    if grep -qF -- 'qidi://pair#u=' "$OUT"; then
      pass "输出含 'qidi://pair#u=' App 深链接前缀"
    else
      fail "输出缺少 'qidi://pair#u='（二维码仍是 Web URL，扫码不会直接唤起 App；见 i4-a4 §1.1）"
    fi

    first_link="$(awk 'match($0, /(qidi|https?):\/\/[^ \t]+/) { print substr($0, RSTART, RLENGTH); exit }' "$OUT" 2>/dev/null || true)"
    if [[ -z "$first_link" ]]; then
      fail "输出中找不到任何链接行，无法判定主链接（不伪造 PASS）"
    elif [[ "$first_link" == qidi://pair#u=* ]]; then
      pass "主链接行以 'qidi://pair#u=' 开头（二维码主链接为 App 深链接）"
    else
      fail "主链接行不是 'qidi://pair#u=' → ${first_link}（浏览器 URL 不得作为二维码主链接）"
    fi

    fallback_url="$(awk 'match($0, /https?:\/\/[^ \t]+/) { u = substr($0, RSTART, RLENGTH); if (u !~ /p=|&k=|server-key=/) { print u; exit } }' "$OUT" 2>/dev/null || true)"
    if [[ -n "$fallback_url" ]]; then
      pass "浏览器兜底 URL 仍打印且不含密钥/配对码（${fallback_url}）"
    else
      fail "未找到干净的浏览器兜底 URL（应打印 http://<lan>:8419/，不带 p= / &k= / server-key=）"
    fi

    if grep -qF -- '&k=' "$OUT"; then
      fail "输出仍出现 '&k=' 长期 secret 链接 → $(grep -nF -- '&k=' "$OUT" | head -2 | tr '\n' ' ')"
    else
      pass "输出不含 '&k='"
    fi

    if grep -qiF -- 'server-key=' "$OUT"; then
      fail "输出出现 'server-key='"
    else
      pass "输出不含 'server-key='"
    fi

    if grep -qF -- "$FAKE_SECRET" "$OUT"; then
      fail "输出泄露了 secret 值（$FAKE_SECRET）"
    else
      pass "输出不含 secret 值"
    fi

    if grep -qE -- '[0-9a-fA-F]{32}' "$OUT"; then
      fail "输出疑似泄露 32 位十六进制 secret → $(grep -oE -- '[0-9a-fA-F]{32}' "$OUT" | head -2 | tr '\n' ' ')"
    else
      pass "输出不含 32 位十六进制 secret 令牌"
    fi
  fi

  if [[ -f "$CALLS" ]]; then
    if grep -qF -- 'agent pairing create' "$CALLS"; then
      pass "实际调用了 'qidi agent pairing create'"
    else
      fail "未调用 'qidi agent pairing create'（配对码必须由 CLI 生成）"
    fi

    if grep -qF -- '--json' "$CALLS"; then
      pass "调用带 '--json'"
    else
      fail "调用未带 '--json'（无法解析 code / expiresAt）"
    fi

    if grep -qF -- '--device-name' "$CALLS" && grep -qF -- 'Test Phone' "$CALLS"; then
      pass "--device-name 'Test Phone' 已透传给 qidi"
    else
      fail "--device-name 'Test Phone' 未透传给 qidi"
    fi

    if grep -qF -- 'agent serve' "$CALLS"; then
      fail "--link-only 模式仍启动了 'qidi agent serve'（应只生成链接）"
    else
      pass "--link-only 未启动 qidi agent serve"
    fi
  fi
fi

# --------------------------------------------------------------------- 5. 结论
echo
if [[ "$FAILURES" -gt 0 ]]; then
  printf 'PAIRING_LINK_ACCEPT: FAIL（%d 项失败 / 共 %d 项检查）\n' "$FAILURES" "$STEP" >&2
  exit 1
fi
printf 'PAIRING_LINK_ACCEPT: PASS（%d 项检查）\n' "$STEP"
