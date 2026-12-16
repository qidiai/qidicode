#!/usr/bin/env bash
# QIDI Whisper sidecar 安装器（Voice-1 Workstream A）
#
# 幂等：重复执行只会补齐缺失的东西，不会重复下载/重复安装。
#   1) 创建隔离 venv  ~/.venvs/qidi-whisper        （已存在则复用）
#   2) 安装固定依赖    faster-whisper==1.2.1 + av==15.1.0（已满足则跳过）
#   3) 预热模型        small / cpu / int8           （走 hf-mirror 镜像）
#   4) 渲染 user unit  ~/.config/systemd/user/qidi-whisper.service
#   5) daemon-reload + enable（默认再 start 并做健康检查）
#
# 用法：
#   bash tools/deploy/whisper/install.sh              # 全量安装并启动
#   bash tools/deploy/whisper/install.sh --no-start   # 只安装，不启动服务
#   bash tools/deploy/whisper/install.sh --force-deps # 强制重装 Python 依赖
#   bash tools/deploy/whisper/install.sh --no-warm    # 跳过模型预热（首请求时才下载）
#
# 可用环境变量覆盖：
#   QIDI_WHISPER_VENV=/path/to/venv      （默认 $HOME/.venvs/qidi-whisper）
#   QIDI_WHISPER_PORT=18423              （只影响健康检查端口，unit 内固定 18423）
#   QIDI_PYPI_INDEX=https://.../simple   （pip 镜像，可选）
#   HF_ENDPOINT=https://hf-mirror.com    （模型下载镜像，默认已是 hf-mirror）
#
# 退出码：0 成功 / 1 用法或前置条件错误 / 2 依赖安装失败 / 3 服务未起来

set -euo pipefail

# ---------------------------------------------------------------------------
# 常量与默认值
# ---------------------------------------------------------------------------

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SERVICE_SCRIPT="$SCRIPT_DIR/transcribe_service.py"
UNIT_TEMPLATE="$SCRIPT_DIR/qidi-whisper.service"

VENV_DIR="${QIDI_WHISPER_VENV:-$HOME/.venvs/qidi-whisper}"
VENV_PY="$VENV_DIR/bin/python"

UNIT_NAME="qidi-whisper.service"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT_PATH="$UNIT_DIR/$UNIT_NAME"

SERVICE_HOST="127.0.0.1"
SERVICE_PORT="${QIDI_WHISPER_PORT:-18423}"
HEALTH_URL="http://$SERVICE_HOST:$SERVICE_PORT/health"

FASTER_WHISPER_PIN="faster-whisper==1.2.1"
AV_PIN="av==15.1.0"
HF_ENDPOINT_DEFAULT="${HF_ENDPOINT:-https://hf-mirror.com}"

OPT_START=1
OPT_WARM=1
OPT_FORCE_DEPS=0
HEALTH_WAIT_SECONDS="${QIDI_WHISPER_HEALTH_WAIT:-120}"

# ---------------------------------------------------------------------------
# 输出工具
# ---------------------------------------------------------------------------

if [ -t 1 ]; then
  C_OK=$'\033[32m'; C_WARN=$'\033[33m'; C_ERR=$'\033[31m'; C_DIM=$'\033[2m'; C_END=$'\033[0m'
else
  C_OK=''; C_WARN=''; C_ERR=''; C_DIM=''; C_END=''
fi

log()  { printf '%s==>%s %s\n' "$C_OK" "$C_END" "$*"; }
step() { printf '%s  -%s %s\n' "$C_DIM" "$C_END" "$*"; }
warn() { printf '%s[警告]%s %s\n' "$C_WARN" "$C_END" "$*" >&2; }
die()  { printf '%s[错误]%s %s\n' "$C_ERR" "$C_END" "$*" >&2; exit "${2:-1}"; }

usage() {
  # 打印文件开头的注释块（shebang 之后连续的 # 行）
  awk 'NR>1 && /^#/ { sub(/^# ?/, ""); print; next } NR>1 { exit }' "${BASH_SOURCE[0]}"
}

# ---------------------------------------------------------------------------
# 参数
# ---------------------------------------------------------------------------

while [ $# -gt 0 ]; do
  case "$1" in
    --no-start)   OPT_START=0 ;;
    --no-warm)    OPT_WARM=0 ;;
    --force-deps) OPT_FORCE_DEPS=1 ;;
    -h|--help)    usage; exit 0 ;;
    *)            die "未知参数: $1（--help 查看用法）" ;;
  esac
  shift
done

# ---------------------------------------------------------------------------
# 1. 前置检查
# ---------------------------------------------------------------------------

log "QIDI Whisper sidecar 安装"

[ -f "$SERVICE_SCRIPT" ] || die "缺少 $SERVICE_SCRIPT（请在仓库 tools/deploy/whisper 目录下运行）"
[ -f "$UNIT_TEMPLATE" ] || die "缺少 $UNIT_TEMPLATE"

command -v python3 >/dev/null 2>&1 || die "找不到 python3，请先安装 python3（>=3.10）"
PY_VERSION="$(python3 -c 'import sys; print("%d.%d" % sys.version_info[:2])')"
step "系统 python3 = $PY_VERSION"
python3 -c 'import sys; raise SystemExit(0 if sys.version_info[:2] >= (3, 10) else 1)' \
  || die "需要 python3 >= 3.10，当前 $PY_VERSION"

# 路径里带 | 会破坏下面 sed 的占位符替换
case "$VENV_PY$SCRIPT_DIR" in
  *'|'*) die "路径中不能包含 '|' 字符（venv: $VENV_PY，脚本目录: $SCRIPT_DIR）" ;;
esac

UNIT_SUPPORTED=1
command -v systemctl >/dev/null 2>&1 || UNIT_SUPPORTED=0

# ---------------------------------------------------------------------------
# 2. venv
# ---------------------------------------------------------------------------

if [ -x "$VENV_PY" ]; then
  step "复用已有 venv: $VENV_DIR"
else
  step "创建 venv: $VENV_DIR"
  mkdir -p "$(dirname "$VENV_DIR")"
  # 先试标准创建（带 pip）；本机没有 ensurepip 时回退 --without-pip，
  # 之后由 ensure_pip 用系统 pip / get-pip.py 补齐（Ubuntu 24.04 实测无 ensurepip）。
  if ! python3 -m venv "$VENV_DIR" >/dev/null 2>&1; then
    step "系统 venv 无 ensurepip，回退 --without-pip 创建"
    python3 -m venv --without-pip "$VENV_DIR" \
      || die "无法创建 venv：请安装 python3-venv（sudo apt install python3-venv）"
  fi
  [ -x "$VENV_PY" ] || die "venv 创建后仍找不到 $VENV_PY"
fi

# ---------------------------------------------------------------------------
# 3. pip（venv 内 pip 缺失时补齐）
# ---------------------------------------------------------------------------

PIP_CMD=()

pip_probe_module() {
  # $1 = 解释器路径；把 pip 装进 $VENV_PY 指向的环境
  "$1" -m pip --python "$VENV_PY" --version >/dev/null 2>&1
}
pip_probe_binary() {
  # $1 = pip 可执行文件
  "$1" --python "$VENV_PY" --version >/dev/null 2>&1
}

ensure_pip() {
  if "$VENV_PY" -m pip --version >/dev/null 2>&1; then
    PIP_CMD=("$VENV_PY" -m pip)
    step "pip: venv 内置（$("$VENV_PY" -m pip --version 2>/dev/null | awk '{print $2}')）"
    return 0
  fi

  local candidate
  for candidate in python3 "$HOME/.local/bin/pip3" pip3 pip; do
    command -v "$candidate" >/dev/null 2>&1 || continue
    if [[ "$candidate" == *python3* ]] && pip_probe_module "$candidate"; then
      PIP_CMD=("$candidate" -m pip --python "$VENV_PY")
      step "pip: 借用系统解释器的 pip（$candidate -m pip --python）"
      return 0
    fi
    if [[ "$candidate" != *python3* ]] && pip_probe_binary "$candidate"; then
      PIP_CMD=("$candidate" --python "$VENV_PY")
      step "pip: 借用系统 pip（$candidate --python）"
      return 0
    fi
  done

  # 最后兜底：bootstrap.pypa.io 的 get-pip.py
  command -v curl >/dev/null 2>&1 || die "venv 内无 pip 且没有 curl 可下载 get-pip.py" 2
  local tmp
  tmp="$(mktemp -d)"
  step "下载 get-pip.py 到 $tmp"
  if ! curl -fsSL --max-time 120 -o "$tmp/get-pip.py" https://bootstrap.pypa.io/get-pip.py; then
    rm -rf -- "$tmp"
    die "get-pip.py 下载失败，请配置 QIDI_PYPI_INDEX 或手动 pip install --python $VENV_PY" 2
  fi
  "$VENV_PY" "$tmp/get-pip.py" --no-warn-script-location >/dev/null 2>&1 || {
    rm -rf -- "$tmp"
    die "get-pip.py 执行失败" 2
  }
  rm -rf -- "$tmp"
  "$VENV_PY" -m pip --version >/dev/null 2>&1 || die "pip 仍未安装成功" 2
  PIP_CMD=("$VENV_PY" -m pip)
  step "pip: 已通过 get-pip.py 装进 venv"
}

ensure_pip

PIP_ARGS=(--disable-pip-version-check --no-input)
if [ -n "${QIDI_PYPI_INDEX:-}" ]; then
  PIP_ARGS+=(--index-url "$QIDI_PYPI_INDEX")
  step "pip index: $QIDI_PYPI_INDEX"
fi

# ---------------------------------------------------------------------------
# 4. 依赖（固定版本，已满足则跳过）
# ---------------------------------------------------------------------------

deps_ok() {
  "$VENV_PY" - <<'PY' >/dev/null 2>&1
import importlib.metadata as md
want = {"faster-whisper": "1.2.1", "av": "15.1.0"}
for name, expected in want.items():
    if md.version(name) != expected:
        raise SystemExit(1)
import faster_whisper  # noqa: F401
PY
}

if [ "$OPT_FORCE_DEPS" -eq 0 ] && deps_ok; then
  step "依赖已就绪：$FASTER_WHISPER_PIN + $AV_PIN（跳过）"
else
  log "安装依赖：$FASTER_WHISPER_PIN + $AV_PIN"
  REINSTALL_ARGS=()
  [ "$OPT_FORCE_DEPS" -eq 1 ] && REINSTALL_ARGS+=(--force-reinstall)
  "${PIP_CMD[@]}" install "${PIP_ARGS[@]}" ${REINSTALL_ARGS[@]+"${REINSTALL_ARGS[@]}"} \
    --upgrade "$FASTER_WHISPER_PIN" "$AV_PIN" \
    || die "pip 安装失败（网络？可设 QIDI_PYPI_INDEX 指定镜像）" 2

  # av 必须钉在 15.1.0：19.x 与 faster-whisper 1.2.1 不兼容（实测）。
  "$VENV_PY" - <<'PY' || die "依赖校验失败：av 必须为 15.1.0（19.x 不兼容）" 2
import importlib.metadata as md
want = {"faster-whisper": "1.2.1", "av": "15.1.0"}
bad = [(n, md.version(n), v) for n, v in want.items() if md.version(n) != v]
if bad:
    for n, got, exp in bad:
        print(f"  {n}: 得到 {got}，期望 {exp}")
    raise SystemExit(1)
PY
  step "依赖校验通过"
fi

# ---------------------------------------------------------------------------
# 5. 模型预热（best-effort）
# ---------------------------------------------------------------------------

if [ "$OPT_WARM" -eq 1 ]; then
  log "预热模型 small / cpu / int8（首次会下载 ~240MB，走 $HF_ENDPOINT_DEFAULT）"
  if HF_ENDPOINT="$HF_ENDPOINT_DEFAULT" HF_HUB_DISABLE_TELEMETRY=1 "$VENV_PY" - <<'PY'
from faster_whisper import WhisperModel
model = WhisperModel("small", device="cpu", compute_type="int8")
print("model small ready")
PY
  then
    step "模型就绪"
  else
    warn "模型预热失败（服务启动后会再试）；如网络受限请检查 HF_ENDPOINT"
  fi
else
  step "跳过模型预热（--no-warm）"
fi

# ---------------------------------------------------------------------------
# 6. 渲染并安装 user unit
# ---------------------------------------------------------------------------

if [ "$UNIT_SUPPORTED" -eq 0 ]; then
  warn "本机没有 systemctl，跳过 unit 安装。可直接运行："
  warn "  $VENV_PY $SERVICE_SCRIPT --host $SERVICE_HOST --port $SERVICE_PORT"
  exit 0
fi

log "安装 systemd user unit: $UNIT_PATH"
mkdir -p "$UNIT_DIR"
RENDERED="$(mktemp)"
sed -e "s|@VENV_PY@|$VENV_PY|g" -e "s|@SERVICE_DIR@|$SCRIPT_DIR|g" \
  "$UNIT_TEMPLATE" >"$RENDERED"

if [ -f "$UNIT_PATH" ] && cmp -s "$RENDERED" "$UNIT_PATH"; then
  step "unit 内容未变（跳过写入）"
  rm -f -- "$RENDERED"
else
  install -m 0644 "$RENDERED" "$UNIT_PATH"
  rm -f -- "$RENDERED"
  step "unit 已写入"
fi

systemctl --user daemon-reload || die "systemctl --user daemon-reload 失败（用户 systemd 未运行？）"
step "daemon-reload 完成"

# 开机自启（用户级 unit 需要 linger 才能在未登录时启动）
if command -v loginctl >/dev/null 2>&1; then
  if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null || echo no)" != "yes" ]; then
    loginctl enable-linger "$USER" >/dev/null 2>&1 \
      && step "已开启 linger（登录前也能启动）" \
      || warn "开启 linger 失败；重启后需登录才会启动服务"
  else
    step "linger 已开启"
  fi
fi

if [ "$OPT_START" -eq 0 ]; then
  systemctl --user enable "$UNIT_NAME" >/dev/null 2>&1 || warn "enable 失败"
  log "已安装并 enable，但按 --no-start 未启动"
  printf '  启动：systemctl --user start %s\n' "$UNIT_NAME"
  exit 0
fi

# ---------------------------------------------------------------------------
# 7. 启动 + 健康检查
# ---------------------------------------------------------------------------

log "启动 $UNIT_NAME"
# 用 restart 而不是 start：重复执行时让新代码/新 venv 生效
systemctl --user restart "$UNIT_NAME" || die "systemctl --user restart $UNIT_NAME 失败" 3
systemctl --user enable "$UNIT_NAME" >/dev/null 2>&1 || warn "enable 失败（服务已启动，但重启后不会自启）"

probe_health() {
  "$VENV_PY" - "$HEALTH_URL" <<'PY'
import json, sys, urllib.request
try:
    with urllib.request.urlopen(sys.argv[1], timeout=3) as resp:
        print(resp.read().decode("utf-8"))
except Exception:
    raise SystemExit(1)
PY
}

log "等待健康检查 $HEALTH_URL（最多 ${HEALTH_WAIT_SECONDS}s）"
HEALTH_BODY=""
elapsed=0
while [ "$elapsed" -lt "$HEALTH_WAIT_SECONDS" ]; do
  if HEALTH_BODY="$(probe_health 2>/dev/null)" && [[ "$HEALTH_BODY" == *'"status": "ok"'* ]]; then
    break
  fi
  sleep 2
  elapsed=$((elapsed + 2))
  if [ $((elapsed % 20)) -eq 0 ]; then
    step "等待中… ${elapsed}s（首次启动可能在下载模型）"
  fi
done

if [ -z "$HEALTH_BODY" ]; then
  warn "服务未在 ${HEALTH_WAIT_SECONDS}s 内响应健康检查"
  printf '  排查：systemctl --user status %s\n' "$UNIT_NAME" >&2
  printf '  日志：journalctl --user -u %s -n 80 --no-pager\n' "$UNIT_NAME" >&2
  exit 3
fi

printf '%s  /health%s %s\n' "$C_DIM" "$C_END" "$HEALTH_BODY"

if [[ "$HEALTH_BODY" == *'"status": "ok"'* ]]; then
  log "服务就绪：$HEALTH_URL"
else
  warn "服务进程在跑但模型尚未 ready（首次启动下载中），稍后重试 $HEALTH_URL"
  printf '  跟进：systemctl --user status %s\n' "$UNIT_NAME" >&2
fi

cat <<EOF

下一步：
  转写测试（fixture 自带一段中文测试音频）：
    curl -sS -X POST --data-binary @"$SCRIPT_DIR/fixtures/voice-test.mp3" \\
      -H 'Content-Type: audio/mpeg' http://$SERVICE_HOST:$SERVICE_PORT/transcribe
  期望输出包含 {"text":"你好,这是语音输入测试。" ...}

  查看日志：journalctl --user -u $UNIT_NAME -f
  停止服务：systemctl --user stop $UNIT_NAME
EOF
