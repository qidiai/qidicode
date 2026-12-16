#!/usr/bin/env bash
# QIDI iPhone 一键启动：qidi agent serve + 静态托管 + 打印扫码链接（一次性配对码）
#
# 用法:
#   ./start-server.sh [--link-only] [--device-name NAME] [密钥] [会话目录]
#
#   --link-only        只生成一次性配对码并打印链接/二维码，不启动 serve / 静态托管
#   --device-name NAME 配对码绑定的设备名（`qidi agent pairing devices` 里的标签）
#   -h, --help         显示帮助
#
# 链接形态（I4-A4）: qidi://pair#u=<ws 地址>&p=<一次性配对码>&c=<会话目录>&go=1
#   - 扫码直接唤起已安装的 QIDI App（qidi scheme），不再手填三项；浏览器兜底另起一行打印
#     http://<LAN_IP>:8419/（不含配对码/密钥，需手填）。
#   - 配对码由 `qidi agent pairing create --json` 生成：5 分钟有效、只能用一次，扫码即消耗。
#   - 本脚本从不打印访问密钥（legacy secret）；secret 只作 serve 侧的逃生口。
set -euo pipefail
cd "$(dirname "$0")"

QIDI_BIN="${QIDI_BIN:-qidi}"
WS_PORT=2419
WEB_PORT=8419
PAIRING_TTL_SECS=300          # 与 `qidi agent pairing create` 默认 TTL 一致（5 分钟）

LINK_ONLY=0
DEVICE_NAME=""
POSITIONAL=()

usage() {
  cat <<'EOF'
用法: ./start-server.sh [--link-only] [--device-name NAME] [密钥] [会话目录]

  --link-only        只生成一次性配对码并打印链接/二维码，不启动 serve / 静态托管
  --device-name NAME 配对码绑定的设备名（可选）
  -h, --help         显示本帮助

位置参数（兼容旧用法）:
  密钥       legacy 逃生口 secret；不打印，省略则随机生成，仅供 serve 使用
  会话目录   手机连接后默认打开的项目目录（默认本仓库根目录）

链接形态: qidi://pair#u=<ws 地址>&p=<一次性配对码>&c=<会话目录>&go=1
  - 安卓手机扫码直接唤起已安装的 QIDI App（scheme qidi://pair），打开即兑换配对码并连接。
  - 未装 App 时用同屏打印的浏览器兜底地址 http://<LAN_IP>:8419/ （不含配对码/密钥，手填三项）。
配对码 5 分钟内有效且只能用一次；过期或已用过请重新运行本脚本。
EOF
}

die() {
  echo "错误: $*" >&2
  exit 1
}

# ---------------------------------------------------------------- 参数解析
while [ "$#" -gt 0 ]; do
  case "$1" in
    --link-only)
      LINK_ONLY=1
      shift
      ;;
    --device-name)
      [ "$#" -ge 2 ] || die "--device-name 需要一个参数"
      DEVICE_NAME="$2"
      shift 2
      ;;
    --device-name=*)
      DEVICE_NAME="${1#*=}"
      shift
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    --)
      shift
      while [ "$#" -gt 0 ]; do POSITIONAL+=("$1"); shift; done
      ;;
    -*)
      echo "错误: 未知选项 $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      POSITIONAL+=("$1")
      shift
      ;;
  esac
done

if [ "${#POSITIONAL[@]}" -ge 1 ] && [ -n "${POSITIONAL[0]}" ]; then
  SECRET="${POSITIONAL[0]}"          # legacy 逃生口，只喂给 serve，绝不打印
else
  SECRET="$(openssl rand -hex 16 2>/dev/null || head -c16 /dev/urandom | od -An -tx1 | tr -d ' \n')"
fi
if [ "${#POSITIONAL[@]}" -ge 2 ] && [ -n "${POSITIONAL[1]}" ]; then
  SESSION_CWD="${POSITIONAL[1]}"
else
  SESSION_CWD="$PWD/.."              # 默认会话目录：qidicode 根目录
fi
SESSION_CWD="${SESSION_CWD%/}"
# 归一化成绝对路径（去掉 `..`），链接里的 c= 才是手机能直接用的目录
if [ -d "$SESSION_CWD" ]; then
  SESSION_CWD="$(cd "$SESSION_CWD" && pwd)"
fi

command -v python3 >/dev/null 2>&1 || die "找不到 python3（URL 编码与配对码 JSON 解析都需要它）"

# ---------------------------------------------------------------- 局域网 IP
LAN_IP="$(ip route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src") print $(i+1); exit}')"
[ -z "$LAN_IP" ] && LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
[ -z "$LAN_IP" ] && LAN_IP="127.0.0.1"

urlencode() {
  python3 -c 'import sys,urllib.parse
print(urllib.parse.quote(sys.argv[1], safe=""))' "$1"
}

# ---------------------------------------------------------------- 配对码
# 调用 `qidi agent pairing create --json`，成功时设置 PAIR_CODE / PAIR_EXPIRES。
# 输出契约见 docs/mobile/i4-a2-pairing-keystore.md §1.2：明文码只出现一次。
create_pairing_code() {
  local out err rc=0 parsed
  err="$(mktemp 2>/dev/null || echo "/tmp/qidi-pairing-err.$$")"
  if [ -n "$DEVICE_NAME" ]; then
    out="$("$QIDI_BIN" agent pairing create --json --device-name "$DEVICE_NAME" 2>"$err")" || rc=$?
  else
    out="$("$QIDI_BIN" agent pairing create --json 2>"$err")" || rc=$?
  fi
  if [ "$rc" -ne 0 ] || [ -z "$out" ]; then
    echo "错误: 生成配对码失败（$QIDI_BIN agent pairing create 退出码 $rc）" >&2
    [ -s "$err" ] && sed 's/^/    /' "$err" >&2
    rm -f "$err"
    return 1
  fi
  rm -f "$err"

  parsed="$(printf '%s' "$out" | python3 -c '
import json, sys
raw = sys.stdin.read().strip()
try:
    data = json.loads(raw)
except Exception:
    sys.exit(1)
if not isinstance(data, dict):
    sys.exit(1)
code = (data.get("code") or "").strip()
if not code:
    sys.exit(2)
expires = (data.get("expiresAt") or "").strip()
sys.stdout.write(code + "\n" + expires + "\n")
')" || { echo "错误: 无法解析 pairing create 的 JSON 输出" >&2; return 1; }

  PAIR_CODE="$(printf '%s\n' "$parsed" | sed -n '1p')"
  PAIR_EXPIRES="$(printf '%s\n' "$parsed" | sed -n '2p')"
  [ -n "$PAIR_CODE" ] || { echo "错误: pairing create 未返回配对码" >&2; return 1; }
  return 0
}

# 配对码生成失败时的唯一指引：给命令，不给任何旧式链接。
print_pairing_failure_hint() {
  echo "  请在电脑上手动生成配对码，然后把链接里的 p= 换成新码：" >&2
  if [ -n "$DEVICE_NAME" ]; then
    echo "    $QIDI_BIN agent pairing create --json --device-name \"$DEVICE_NAME\"" >&2
  else
    echo "    $QIDI_BIN agent pairing create --json" >&2
  fi
}

print_qr() {
  local link="$1"
  if command -v node >/dev/null 2>&1 && [ -f node_modules/qrcode/package.json ]; then
    node make-qr.mjs "$link" || true
  else
    echo "(可选) 安装 node 依赖后可在终端显示二维码: npm install qrcode && node make-qr.mjs \"<上面那条链接>\""
  fi
}

# ---------------------------------------------------------------- 链接
build_link() {
  # qidi://pair#u=<ws 地址> p=<一次性配对码> c=<会话目录> go=1 —— 不再携带长期密钥
  # scheme 由 Android 原生层转成页面 hash，WebView 里仍走 parseDeepLink 的旧逻辑。
  local enc_cwd
  enc_cwd="$(urlencode "$SESSION_CWD")"
  LINK="qidi://pair#u=ws%3A%2F%2F${LAN_IP}%3A${WS_PORT}%2Fws&p=${PAIR_CODE}&c=${enc_cwd}&go=1"
  WEB_URL="http://${LAN_IP}:${WEB_PORT}/"
}

print_link_block() {
  local title="$1"
  echo
  echo "=============== ${title} ==============="
  echo "$LINK"
  echo "==========================================="
  echo "浏览器兜底（未装 App 时用；不含配对码/密钥，需手填三项）: ${WEB_URL}"
  echo "会话目录: $SESSION_CWD"
  echo "配对码:   $PAIR_CODE"
  echo "过期时间: ${PAIR_EXPIRES:-未知}（生成后 ${PAIRING_TTL_SECS} 秒内有效，单次使用，扫码即消耗）"
  echo "配对码只在此处打印一次：不要截图外传，过期/用过请重新运行本脚本。"
  echo
  echo "手机与电脑需在同一局域网；WS 为明文，请勿暴露到公网。"
  echo "手机上已装 QIDI App（com.qidicode.remote）→ 直接扫上面的 qidi://pair 二维码，打开即连。"
  echo "未装 App → 浏览器打开上面的兜底地址，手填服务器地址/密钥/项目路径。"
  echo "访问密钥（legacy secret）只在 serve 侧使用（Linux 部署为 /etc/qidi-remote.env，600），"
  echo "本脚本不打印它；它仅作逃生口，不要外传。"
}

# ---------------------------------------------------------------- link-only
if [ "$LINK_ONLY" -eq 1 ]; then
  echo "==> --link-only：只生成配对码与链接，不启动 serve / 静态托管"
  create_pairing_code || { print_pairing_failure_hint; exit 1; }
  build_link
  print_link_block "手机扫码即连（预览，服务需另行启动）"
  echo "注意: 本模式没有启动任何服务；扫码前请先在电脑上运行不带 --link-only 的 ./start-server.sh。"
  echo
  print_qr "$LINK"
  exit 0
fi

# ---------------------------------------------------------------- 正常启动
echo "==> 启动 qidi agent serve (0.0.0.0:${WS_PORT})"
QIDI_AGENT_SECRET="$SECRET" nohup "$QIDI_BIN" agent serve --bind "0.0.0.0:${WS_PORT}" --secret "$SECRET" \
  >/tmp/qidi-serve.log 2>&1 &
SERVE_PID=$!
echo "    serve pid=${SERVE_PID}  日志: /tmp/qidi-serve.log"

echo "==> 启动静态托管 (0.0.0.0:${WEB_PORT})"
nohup python3 -m http.server "$WEB_PORT" --bind 0.0.0.0 >/tmp/qidi-web.log 2>&1 &
WEB_PID=$!
echo "    web   pid=${WEB_PID}"

# 服务起来后再生成配对码；失败则回收刚起的进程，不留半启动状态。
if ! create_pairing_code; then
  echo "==> 回收本次启动的进程" >&2
  kill "$WEB_PID" 2>/dev/null || true
  kill "$SERVE_PID" 2>/dev/null || true
  print_pairing_failure_hint
  exit 1
fi

build_link
print_link_block "手机扫码即连"
print_qr "$LINK"
echo
echo "停止服务: kill ${SERVE_PID} ${WEB_PID}（或结束 qidi / python3 进程）"
wait
