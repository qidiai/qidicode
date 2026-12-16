#!/usr/bin/env bash
# 等待 HTTP 端点真正就绪（T2b2b）：每秒 curl 一次，直到返回 2xx。
# 用法：wait-ready.sh <url> [attempts]      # attempts 默认 60（约 60 秒）
# 退出码：0=就绪；1=用尽尝试次数仍未就绪；2=参数/依赖错误。
# 只判状态码：不输出响应体，也不回显除 url 之外的任何内容 —— 调用方不要传含密钥的 URL。
set -euo pipefail

usage() { printf '用法: %s <url> [attempts]\n' "$(basename "$0")" >&2; exit 2; }

url="${1:-}"
attempts="${2:-60}"

[ -n "$url" ] || usage
case "$attempts" in
  '' | *[!0-9]*) printf '[错误] attempts 必须是非负整数: %s\n' "$attempts" >&2; exit 2 ;;
esac
command -v curl >/dev/null 2>&1 || { printf '[错误] 缺少 curl\n' >&2; exit 2; }

i=1
while [ "$i" -le "$attempts" ]; do
  # -f：HTTP >=400 记为失败（/ready 在 agent 未起来时是 503）；
  # -sS：静默但保留错误；-o /dev/null + 2>/dev/null：丢弃响应体与 curl 噪声。
  if curl -fsS --max-time 2 -o /dev/null "$url" >/dev/null 2>&1; then
    exit 0
  fi
  if [ "$i" -lt "$attempts" ]; then
    sleep 1
  fi
  i=$((i + 1))
done

printf '[错误] %s 在 %s 次尝试内仍未就绪（每次 curl 超时 2 秒）\n' "$url" "$attempts" >&2
exit 1
