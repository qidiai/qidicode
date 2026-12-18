#!/usr/bin/env bash
# 轮换 QIDI_AGENT_SECRET（legacy 逃生口）：重生成密钥 → 保持 env 文件 600 root:root →
# 重启服务 → /ready 检查 → 为局域网/公网各生成新的一次性配对码，打印 qidi://pair# 深链接
# （扫码直接唤起已安装的 App；浏览器兜底地址另行打印，不含配对码/密钥）。
# 用法：sudo bash tools/deploy/linux/rotate-secret.sh
# 注意：legacy secret 轮换只影响用旧 secret 直连的老客户端；已配对设备持有的是
# 每设备令牌，不受影响，无需重新配对。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"

ENV_FILE=/etc/qidi-remote.env
SERVICE_USER="${QIDI_SERVICE_USER:-qidi}"
WS_PORT=2419
WEB_PORT=8419

info() { printf '==> %s\n' "$*"; }
die()  { printf '[错误] %s\n' "$*" >&2; exit 1; }

[ "${EUID:-$(id -u)}" -eq 0 ] || die "需要 root：sudo bash tools/deploy/linux/rotate-secret.sh"
[ -f "$ENV_FILE" ] || die "$ENV_FILE 不存在，请先运行 tools/deploy/linux/install.sh"
command -v openssl >/dev/null 2>&1 || die "缺少 openssl"
grep -q '^QIDI_AGENT_SECRET=' "$ENV_FILE" || die "$ENV_FILE 里没有 QIDI_AGENT_SECRET 行"

new_secret="$(openssl rand -hex 24)"
sed -i "s|^QIDI_AGENT_SECRET=.*|QIDI_AGENT_SECRET=${new_secret}|" "$ENV_FILE"
chown root:root "$ENV_FILE"
chmod 600 "$ENV_FILE"

env_perm="$(stat -c '%a %U:%G' "$ENV_FILE")"
[ "$env_perm" = "600 root:root" ] || die "$ENV_FILE 权限异常（当前 ${env_perm}）"
info "已写入新密钥（$ENV_FILE 600 root:root）"

WAIT_READY="$REPO_ROOT/tools/deploy/linux/wait-ready.sh"
[ -f "$WAIT_READY" ] || die "缺少 $WAIT_READY（tools/deploy/linux 目录不完整）"

# 显式失败分支：systemctl 非 0 时若裸跑会被 set -e 直接中断，用户看不到排查线索。
if ! systemctl restart qidi-remote.service; then
  printf '排查命令：\n  systemctl status qidi-remote --no-pager\n  journalctl -u qidi-remote -n 100 --no-pager\n  tail -n 50 /var/log/qidi-remote.err\n' >&2
  die "systemctl restart qidi-remote 失败（新密钥已写入 ${ENV_FILE}，旧链接已失效；服务修好后重跑本脚本）"
fi
info "已重启 qidi-remote.service"

# 轮换完成的判据是 /ready 返回 200（agent 已起来并加载了新 env），不是"端口在监听"。
# 未就绪 → 退出非 0，且不打印新链接（避免把不可用的密钥发出去）。
if ! bash "$WAIT_READY" "http://127.0.0.1:${WS_PORT}/ready" 60; then
  printf '排查命令：\n  systemctl status qidi-remote --no-pager\n  journalctl -u qidi-remote -n 100 --no-pager\n  tail -n 50 /var/log/qidi-remote.err\n' >&2
  die "轮换未完成：重启后 60 次尝试内 /ready 未返回 200。新密钥已写入 ${ENV_FILE}（旧链接已失效），服务修好后请重跑本脚本或 systemctl restart qidi-remote"
fi
info "qidi-remote 已就绪（/ready 200），新密钥已生效"

LAN_IP="$(ip route get 1.1.1.1 2>/dev/null | awk '{for (i=1;i<=NF;i++) if ($i=="src") {print $(i+1); exit}}')"
[ -n "$LAN_IP" ] || LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
[ -n "$LAN_IP" ] || LAN_IP=127.0.0.1

# I4-A3/A4：轮换后打印的一次性配对码深链接（不再打印 secret 值）。
# scheme 为 qidi://pair#…：Android 原生层把 fragment 转成页面 hash，扫码直接进 App。
if command -v runuser >/dev/null 2>&1; then
  as_service_user() { runuser -u "$SERVICE_USER" -- "$@"; }
elif command -v sudo >/dev/null 2>&1; then
  as_service_user() { sudo -u "$SERVICE_USER" -- "$@"; }
else
  as_service_user() { su -s /bin/sh "$SERVICE_USER" -c "$(printf '%q ' "$@")"; }
fi

QIDI_BIN="${QIDI_BIN:-/home/${SERVICE_USER}/.local/bin/qidi}"
if [ ! -x "$QIDI_BIN" ]; then
  QIDI_BIN="$(command -v qidi || true)"
fi
[ -n "$QIDI_BIN" ] && [ -x "$QIDI_BIN" ] || die "找不到 qidi 可执行文件（设置 QIDI_BIN 或先把 qidi 加入 PATH）"

create_pairing_code() {
  local json code expires
  if ! json="$(as_service_user "$QIDI_BIN" agent pairing create --json --device-name "$1")"; then
    die "配对码生成失败（以 ${SERVICE_USER} 身份执行 qidi agent pairing create 失败）。手动补一条：
  runuser -u ${SERVICE_USER} -- ${QIDI_BIN} agent pairing create --json --device-name \"$1\"
把输出的 code 拼进深链接的 p= 字段即可（同样 5 分钟、单次使用）。"
  fi
  code="$(printf '%s' "$json" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("code") or "")' 2>/dev/null || true)"
  expires="$(printf '%s' "$json" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("expiresAt") or "")' 2>/dev/null || true)"
  [ -n "$code" ] || die "配对码生成失败：qidi agent pairing create --json 的输出里没有 code 字段。手动执行：
  runuser -u ${SERVICE_USER} -- ${QIDI_BIN} agent pairing create --json --device-name \"$1\""
  PAIR_CODE="$code"
  PAIR_EXPIRES="$expires"
}

ENC_CWD="$(python3 -c 'import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1], safe=""))' "$REPO_ROOT")"

WEB_URL="http://${LAN_IP}:${WEB_PORT}/"
create_pairing_code "Phone"
LAN_LINK="qidi://pair#u=ws%3A%2F%2F${LAN_IP}%3A${WS_PORT}%2Fws&p=${PAIR_CODE}&c=${ENC_CWD}&go=1"

# 公网链接（隧道在跑时）用另一个独立配对码。
PUBLIC_BLOCK=""
if systemctl is-active --quiet qidi-remote-tunnel.service; then
  create_pairing_code "Phone"
  PUBLIC_LINK="qidi://pair#u=wss%3A%2F%2Fba.qidiai.ltd%2Fws&p=${PAIR_CODE}&c=${ENC_CWD}&go=1"
  PUBLIC_BLOCK="公网（首尔中转，独立配对码）:
  ${PUBLIC_LINK}"
else
  PUBLIC_BLOCK="公网（隧道未启用或未安装）——局域网遥控不受影响"
fi

cat <<EOF

==================== 新连接链接（一次性配对码） ====================
${LAN_LINK}
====================================================
扫码方式: 已装 QIDI App（com.qidicode.remote）→ 系统相机/扫码器直接打开 App 并自动连接
浏览器兜底: ${WEB_URL}   （未装 App 时用；不含配对码/密钥，需手填三项）
会话目录: ${REPO_ROOT}
过期:   ${PAIR_EXPIRES:-（未知，默认 5 分钟）}（5 分钟内有效、单次使用，扫码即消耗）

${PUBLIC_BLOCK}

legacy secret 已轮换：仅影响用旧 secret 直连的老客户端；
已配对设备的令牌不受影响，无需重新配对。
EOF
