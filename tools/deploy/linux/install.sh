#!/usr/bin/env bash
# QIDI Code 阶段 0：把手机遥控服务装成 Linux 系统级 systemd 常驻服务。
# 用法：sudo -E bash tools/deploy/linux/install.sh
#       （-E 很重要：模型 key 从当前 shell 环境复制，sudo 默认会清空环境）
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"

# unit 文件里写死的仓库根（从其它路径安装时会被替换成实际 REPO_ROOT）
UNIT_DEFAULT_ROOT='/opt/qidicode'

UNIT_DIR=/etc/systemd/system
ENV_FILE=/etc/qidi-remote.env
SERVICE_USER="${QIDI_SERVICE_USER:-qidi}"
WS_PORT=2419
WEB_PORT=8419
LOGS=(
  /var/log/qidi-remote.log
  /var/log/qidi-remote.err
  /var/log/qidi-remote-web.log
  /var/log/qidi-remote-web.err
)
KEY_VARS=(ANTHROPIC_API_KEY MOONSHOT_API_KEY OPENAI_API_KEY)
if [ -n "${QIDI_REMOTE_KEY_VARS:-}" ]; then
  read -r -a KEY_VARS <<< "$QIDI_REMOTE_KEY_VARS"
fi
QIDI_BIN="${QIDI_BIN:-$(command -v qidi || true)}"

info() { printf '==> %s\n' "$*"; }
warn() { printf '[警告] %s\n' "$*" >&2; }
die()  { printf '[错误] %s\n' "$*" >&2; exit 1; }

[ "${EUID:-$(id -u)}" -eq 0 ] || die "需要 root：sudo -E bash tools/deploy/linux/install.sh"

# ── 1. 必要检查 ─────────────────────────────────────────────────────────────
[ -n "$QIDI_BIN" ] && [ -x "$QIDI_BIN" ] || die "找不到 qidi 可执行文件（设置 QIDI_BIN 或先把 qidi 加入 PATH）"
[ -f "$REPO_ROOT/mobile/index.html" ] || die "$REPO_ROOT/mobile/index.html 不存在，mobile/ 目录不完整"
id -u "$SERVICE_USER" >/dev/null 2>&1 || die "系统用户 $SERVICE_USER 不存在（先创建用户，或通过 QIDI_SERVICE_USER 指定已有用户）"

port_owner() { ss -tlnp 2>/dev/null | awk -v p=":${1}$" '$4 ~ p'; }
for port in "$WS_PORT" "$WEB_PORT"; do
  owner="$(port_owner "$port")"
  if [ -n "$owner" ]; then
    printf '%s\n' "$owner" >&2
    die "端口 ${port} 已被占用。先停掉占用进程（若是旧服务：sudo systemctl stop qidi-remote qidi-remote-web）后重试"
  fi
done

# ── 2. 生成 /etc/qidi-remote.env ────────────────────────────────────────────
secret=""
if [ -f "$ENV_FILE" ]; then
  secret="$(sed -n 's/^QIDI_AGENT_SECRET=//p' "$ENV_FILE" | head -1)"
fi
if [ -n "$secret" ]; then
  info "复用 /etc/qidi-remote.env 里已有的 QIDI_AGENT_SECRET"
else
  command -v openssl >/dev/null 2>&1 || die "缺少 openssl，无法生成密钥"
  secret="$(openssl rand -hex 24)"
  info "已生成新的 QIDI_AGENT_SECRET"
fi

umask 077
env_tmp="$(mktemp)"
{
  echo "# 由 tools/deploy/linux/install.sh 生成于 $(date -Is)"
  echo "# 权限必须 root:root 0600；轮换密钥用 tools/deploy/linux/rotate-secret.sh"
  echo "QIDI_AGENT_SECRET=${secret}"
  for var in "${KEY_VARS[@]}"; do
    value="${!var:-}"
    if [ -n "$value" ]; then
      case "$value" in
        *[[:space:]]*) die "环境变量 ${var} 含空白字符，无法写入 systemd EnvironmentFile" ;;
      esac
      echo "${var}=${value}"
    fi
  done
} > "$env_tmp"
install -m 600 -o root -g root "$env_tmp" "$ENV_FILE"
rm -f "$env_tmp"

env_perm="$(stat -c '%a %U:%G' "$ENV_FILE")"
[ "$env_perm" = "600 root:root" ] || die "$ENV_FILE 权限异常（当前 ${env_perm}，期望 600 root:root）"
info "已写入 $ENV_FILE（600 root:root）"

# ── 3. 日志文件 ─────────────────────────────────────────────────────────────
# T2a 之后 serve 不再把 secret 写到 stderr（启动横幅只打印 bind/路径）。
# 600 权限作为纵深防御保留：日志里可能有会话内容，仍不该被同机其它用户读到。
for f in "${LOGS[@]}"; do
  touch "$f"
  chown "${SERVICE_USER}:${SERVICE_USER}" "$f"
  chmod 600 "$f"
done
info "已准备日志文件（600 ${SERVICE_USER}）"

# ── 4. 安装 unit 并启动 ─────────────────────────────────────────────────────
for unit in qidi-remote.service qidi-remote-web.service; do
  [ -f "$SCRIPT_DIR/$unit" ] || die "缺少 $SCRIPT_DIR/$unit"
  install -m 644 -o root -g root "$SCRIPT_DIR/$unit" "$UNIT_DIR/$unit"
  sed -i "s|${UNIT_DEFAULT_ROOT}|${REPO_ROOT}|g; s|/home/qidi/.local/bin/qidi|${QIDI_BIN}|g; s|User=qidi|User=${SERVICE_USER}|g; s|Group=qidi|Group=${SERVICE_USER}|g" "$UNIT_DIR/$unit"
  info "unit 已适配仓库路径 $REPO_ROOT（用户 ${SERVICE_USER}，qidi ${QIDI_BIN}）"
done
systemctl daemon-reload
# 显式失败分支：systemctl 非 0 时若裸跑会被 set -e 直接中断，用户看不到任何排查线索。
if ! systemctl enable --now qidi-remote.service qidi-remote-web.service; then
  printf '\n排查命令：\n  systemctl status qidi-remote qidi-remote-web --no-pager\n  journalctl -u qidi-remote -n 100 --no-pager\n  journalctl -u qidi-remote-web -n 100 --no-pager\n  tail -n 50 /var/log/qidi-remote.err /var/log/qidi-remote-web.err\n' >&2
  die "systemctl enable --now qidi-remote qidi-remote-web 失败（服务未能启动，详见上面的排查命令）"
fi
info "已 enable --now qidi-remote.service qidi-remote-web.service"

# ── 5. 等真正就绪：/ready 返回 200（端口监听 ≠ agent 可用）────────────────────
WAIT_READY="$REPO_ROOT/tools/deploy/linux/wait-ready.sh"
[ -f "$WAIT_READY" ] || die "缺少 $WAIT_READY（tools/deploy/linux 目录不完整）"

if ! bash "$WAIT_READY" "http://127.0.0.1:${WS_PORT}/ready" 60; then
  printf '\n排查命令：\n  systemctl status qidi-remote --no-pager\n  journalctl -u qidi-remote -n 100 --no-pager\n  tail -n 50 /var/log/qidi-remote.err\n' >&2
  die "qidi-remote 启动后 60 次尝试内 /ready 未返回 200（端口可能通了，但 agent 没起来）"
fi
info "qidi-remote 已就绪：http://127.0.0.1:${WS_PORT}/ready 返回 200"

if ! bash "$WAIT_READY" "http://127.0.0.1:${WEB_PORT}/" 30; then
  printf '\n排查命令：\n  systemctl status qidi-remote-web --no-pager\n  journalctl -u qidi-remote-web -n 100 --no-pager\n  tail -n 50 /var/log/qidi-remote-web.err\n' >&2
  die "qidi-remote-web 启动后 30 次尝试内首页未返回 200"
fi
info "qidi-remote-web 已就绪：http://127.0.0.1:${WEB_PORT}/ 返回 200"

# ── 5b. 公网 wss 反向隧道（首尔中转）────────────────────────────────────────
# 预检与转发检查都必须以服务用户身份跑：密钥在 /home/qidi/.ssh，用 root 测会误判。
TUNNEL_UNIT=qidi-remote-tunnel.service
tunnel_ready=0
PROBE_DESC="（未执行）"
if command -v runuser >/dev/null 2>&1; then
  as_service_user() { runuser -u "$SERVICE_USER" -- "$@"; }
elif command -v sudo >/dev/null 2>&1; then
  as_service_user() { sudo -u "$SERVICE_USER" -- "$@"; }
else
  as_service_user() { su -s /bin/sh "$SERVICE_USER" -c "$(printf '%q ' "$@")"; }
fi
probe_tunnel_ssh() {
  PROBE_DESC="ssh -o BatchMode=yes -o ConnectTimeout=8 seoul true（以 ${SERVICE_USER} 身份）"
  as_service_user ssh -o BatchMode=yes -o ConnectTimeout=8 seoul true
}

if ! command -v ssh >/dev/null 2>&1; then
  warn "未安装 ssh 客户端，跳过公网隧道安装（局域网遥控不受影响）"
elif probe_tunnel_ssh >/dev/null 2>&1; then
  tunnel_ready=1
  info "隧道预检通过：${PROBE_DESC}"
else
  warn "公网隧道预检失败：${PROBE_DESC}"
fi

if [ "$tunnel_ready" -eq 1 ]; then
  WAIT_FORWARD="$REPO_ROOT/tools/deploy/linux/wait-remote-forward.sh"
  [ -f "$WAIT_FORWARD" ] || die "缺少 $WAIT_FORWARD（tools/deploy/linux 目录不完整）"
  install -m 644 -o root -g root "$SCRIPT_DIR/$TUNNEL_UNIT" "$UNIT_DIR/$TUNNEL_UNIT"
  systemctl daemon-reload
  # enable --now 会等 unit 的 ExecStartPost（真实转发检查）跑完；
  # 之后再加一道显式检查，双保险且不受 systemd job 重试语义影响。
  if systemctl enable --now "$TUNNEL_UNIT" && as_service_user bash "$WAIT_FORWARD" seoul 24190 30; then
    # "已启用"不等于"能连"：ssh 登录通但 -R 被拒/被顶掉时 unit 仍会 active。
    # 必须验证首尔 127.0.0.1:24190 真实监听才打印这句。
    info "公网遥控已启用（${TUNNEL_UNIT}）：wss://ba.qidiai.ltd/ws（首尔 24190 已确认监听）"
  else
    tunnel_ready=0
    warn "首尔 24190 未建立真实转发 → 已停用 ${TUNNEL_UNIT}，降级为局域网可用（公网链接暂不可用）"
    systemctl disable --now "$TUNNEL_UNIT" || true
    warn "排查：systemctl status ${TUNNEL_UNIT} --no-pager"
    warn "      journalctl -u ${TUNNEL_UNIT} -n 100 --no-pager"
    warn "      手动核对：ssh seoul \"ss -ltn | grep 24190\"（应以 ${SERVICE_USER} 身份跑）"
  fi
else
  warn "已跳过 ${TUNNEL_UNIT} 安装——局域网遥控仍可用，公网链接暂不可用。排查三步："
  warn "  ① ls -l ~qidi/.ssh/qidi_seoul（须存在、600、属主 qidi）"
  warn "  ② 手动跑 runuser -u qidi -- ssh seoul true（或 su - qidi -c 'ssh seoul true'）"
  warn "  ③ 首尔 sshd 是否允许该密钥登录（ubuntu@<seoul-server-ip>）"
fi

# ── 6. 生成一次性配对码并打印连接方式 ────────────────────────────────────────
# I4-A3/A4：深链接只带 `qidi agent pairing create` 的一次性配对码（5 分钟、单次使用），
# 手机拿它兑换自己的设备令牌；长期 secret 不再出现在任何输出里。
# I4-A4：深链接改用 qidi://pair# 方案，扫码直接唤起已安装的 App；浏览器兜底地址另行打印。
LAN_IP="$(ip route get 1.1.1.1 2>/dev/null | awk '{for (i=1;i<=NF;i++) if ($i=="src") {print $(i+1); exit}}')"
[ -n "$LAN_IP" ] || LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
[ -n "$LAN_IP" ] || LAN_IP=127.0.0.1
LAN_CIDR="$(printf '%s' "$LAN_IP" | awk -F. '{print $1"."$2"."$3".0/24"}')"

# QIDI_BIN 已在文件顶部按 PATH / QIDI_BIN 解析。

# 生成一个一次性配对码；成功时设置全局 PAIR_CODE / PAIR_EXPIRES，失败即 die。
# 失败分支绝不打印任何旧式链接，只给手动补码命令。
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

# 会话目录按冻结契约做 URL 编码（路径可能含中文/冒号）。
ENC_CWD="$(python3 -c 'import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1], safe=""))' "$REPO_ROOT")"

# 局域网链接：u=ws 地址，p=一次性配对码（局域网与公网各一个独立码）。
# scheme 为 qidi://pair#…：Android 原生层把 fragment 转成页面 hash，扫码直接进 App。
WEB_URL="http://${LAN_IP}:${WEB_PORT}/"
create_pairing_code "Phone"
LINK="qidi://pair#u=ws%3A%2F%2F${LAN_IP}%3A${WS_PORT}%2Fws&p=${PAIR_CODE}&c=${ENC_CWD}&go=1"
# 公网链接（隧道就绪时）用另一个独立配对码，不复用局域网那个（同一码不能两处同时用）。
PUBLIC_BLOCK=""
if [ "$tunnel_ready" -eq 1 ]; then
  create_pairing_code "Phone"
  PUBLIC_LINK="qidi://pair#u=wss%3A%2F%2Fba.qidiai.ltd%2Fws&p=${PAIR_CODE}&c=${ENC_CWD}&go=1"
  PUBLIC_BLOCK="公网（首尔中转，${TUNNEL_UNIT} 在跑，独立配对码）:
  ${PUBLIC_LINK}
（与局域网共用同一 serve；wss 有 TLS 加密；手机无需在同一局域网）"
else
  PUBLIC_BLOCK="公网（未启用：隧道预检或转发检查失败，见上方告警）——局域网遥控不受影响"
fi

cat <<EOF

==================== 手机扫码即连（一次性配对码） ====================
${LINK}
====================================================
扫码方式: 已装 QIDI App（com.qidicode.remote）→ 系统相机/扫码器直接打开 App 并自动连接
浏览器兜底: ${WEB_URL}   （未装 App 时用；不含配对码/密钥，需手填三项）
WS:     ws://${LAN_IP}:${WS_PORT}/ws
会话目录: ${REPO_ROOT}
过期:   ${PAIR_EXPIRES:-（未知，默认 5 分钟）}（5 分钟内有效、单次使用，扫码即消耗）
（该链接含一次性配对码，勿截图外传、勿提交进 git）

${PUBLIC_BLOCK}

legacy secret 仍保存在 /etc/qidi-remote.env（600 root:root），仅作逃生口，不要外传。
EOF

if command -v ufw >/dev/null 2>&1; then
  echo
  info "检测到系统装有 ufw，如需放行局域网请手动执行（脚本不自动改防火墙）："
  echo "     sudo ufw allow from ${LAN_CIDR} to any port ${WS_PORT},${WEB_PORT} proto tcp"
fi

if [ "$tunnel_ready" -eq 1 ]; then
  tunnel_ops="  systemctl status ${TUNNEL_UNIT}     # 公网隧道（首尔 24190）
  journalctl -u ${TUNNEL_UNIT} -f
"
else
  tunnel_ops=""
fi

cat <<EOF

运维命令:
  systemctl status qidi-remote qidi-remote-web
  journalctl -u qidi-remote -f
  tail -f /var/log/qidi-remote.err     # serve 的 stderr（600；T2a 后不再含 secret）
${tunnel_ops}  轮换密钥: sudo bash tools/deploy/linux/rotate-secret.sh
  卸载:     sudo bash tools/deploy/linux/uninstall.sh
EOF
