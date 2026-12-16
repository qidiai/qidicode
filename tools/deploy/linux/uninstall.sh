#!/usr/bin/env bash
# 卸载 QIDI Code 手机遥控服务：停服务 → 删 unit / env / 日志（删除前打印路径）。
# 用法：sudo bash tools/deploy/linux/uninstall.sh
# 不会动仓库文件，不会动 .qidi/config.toml 的 [permission] 段。
set -euo pipefail

UNIT_DIR=/etc/systemd/system
ENV_FILE=/etc/qidi-remote.env
TARGETS=(
  "${UNIT_DIR}/qidi-remote.service"
  "${UNIT_DIR}/qidi-remote-web.service"
  "${UNIT_DIR}/qidi-remote-tunnel.service"
  "${ENV_FILE}"
  /var/log/qidi-remote.log
  /var/log/qidi-remote.err
  /var/log/qidi-remote-web.log
  /var/log/qidi-remote-web.err
)

info() { printf '==> %s\n' "$*"; }
die()  { printf '[错误] %s\n' "$*" >&2; exit 1; }

[ "${EUID:-$(id -u)}" -eq 0 ] || die "需要 root：sudo bash tools/deploy/linux/uninstall.sh"

# 隧道 unit 可能不存在（预检失败时 install.sh 会跳过安装）：全部 || true 兜底
systemctl disable --now qidi-remote.service qidi-remote-web.service qidi-remote-tunnel.service 2>/dev/null || true
info "已 disable --now qidi-remote / qidi-remote-web / qidi-remote-tunnel（不存在的单元会被忽略）"

echo "以下文件将被删除："
for path in "${TARGETS[@]}"; do
  echo "  ${path}"
done
for path in "${TARGETS[@]}"; do
  rm -f "$path"
done

systemctl daemon-reload
info "已删除上述文件并 daemon-reload"

cat <<'EOF'

保留项（按需手动清理）：
  - .qidi/config.toml 的 [permission] 段（回滚：还原 .qidi/config.toml.bak-phase0-20261121）
  - mobile/ 静态页面
  - ufw 里手动加过的 2419/8419 放行规则
EOF
