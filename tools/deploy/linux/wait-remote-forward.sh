#!/usr/bin/env bash
# 验证 ssh 反向转发"真实建立"（T2b2b）：远端 127.0.0.1:<port> 必须在监听。
# 用法：wait-remote-forward.sh <ssh-host> <remote-port> [attempts]   # attempts 默认 30
# 退出码：0=远端已监听；1=用尽尝试次数仍未监听；2=参数/依赖错误。
# 必须以服务用户（默认 qidi）运行：复用其 ~/.ssh/config 与密钥（root 没有该密钥）。
# 远端只用既有的 ss + grep，不引入 autossh 之类的新依赖。
set -euo pipefail

usage() { printf '用法: %s <ssh-host> <remote-port> [attempts]\n' "$(basename "$0")" >&2; exit 2; }

host="${1:-}"
port="${2:-}"
attempts="${3:-30}"

[ -n "$host" ] || usage
[ -n "$port" ] || usage
case "$port" in
  '' | *[!0-9]*) printf '[错误] remote-port 必须是数字: %s\n' "$port" >&2; exit 2 ;;
esac
case "$attempts" in
  '' | *[!0-9]*) printf '[错误] attempts 必须是非负整数: %s\n' "$attempts" >&2; exit 2 ;;
esac
command -v ssh >/dev/null 2>&1 || { printf '[错误] 缺少 ssh 客户端\n' >&2; exit 2; }

# 远端命令：LISTEN 表里出现 127.0.0.1:<port> 即视为 -R 转发已建立。
# BatchMode=yes 保证失败立刻退出（不卡在密码/口令提示）。
remote_lookup="ss -ltn | grep -q '127.0.0.1:${port}'"

i=1
while [ "$i" -le "$attempts" ]; do
  if ssh -o BatchMode=yes -o ConnectTimeout=5 "$host" "$remote_lookup" >/dev/null; then
    exit 0
  fi
  if [ "$i" -lt "$attempts" ]; then
    sleep 1
  fi
  i=$((i + 1))
done

printf '[错误] %s:%s 在 %s 次尝试内未监听 —— 反向转发未建立\n' "$host" "$port" "$attempts" >&2
exit 1
