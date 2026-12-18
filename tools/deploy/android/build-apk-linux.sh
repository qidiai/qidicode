#!/usr/bin/env bash
# ===========================================================================
# QIDI Code 遥控 APK —— 唯一构建入口（I4-B）
#
#   bash tools/deploy/android/build-apk-linux.sh [--debug|--release] \
#        [--version-code N] [--version-name X]
#
# 约定（见 docs/mobile/i4-device-token-release.md §2.2）：
#   * 本文件是**唯一源**；~/qidi-android-build/build.sh 只是历史副本，不再维护。
#   * 产物统一落 android/dist/，文件名含版本：qidicode-remote-<variant>-v<name>-<code>.apk
#   * 每次构建都生成 SHA256SUMS / signing-cert-sha256.txt / BUILDINFO.txt，
#     用于从 APK 反查 commit、版本、构建时间、APK 与签名证书指纹。
#   * release 必须由 4 个 QIDI_ANDROID_* 环境变量提供签名材料，缺失即失败，
#     绝不回退 debug 签名（Gradle 侧 checkReleaseSigning 同样拦截）。
#
# 环境变量（构建工具链，可选；缺省时自动安装到 ~/qidi-android-build/）：
#   JAVA_HOME / ANDROID_HOME / ANDROID_SDK_ROOT / QIDI_GRADLE / QIDI_ANDROID_BUILD_HOME
# 环境变量（版本注入，可选；命令行参数优先）：
#   QIDI_ANDROID_VERSION_CODE / QIDI_ANDROID_VERSION_NAME / QIDI_GIT_COMMIT
# ===========================================================================
set -euo pipefail

PROG="$(basename "$0")"

die()  { printf '\n[ERROR] %s\n\n' "$*" >&2; exit 1; }
info() { printf '=== %s ===\n' "$*"; }

usage() {
  cat <<'EOF'
用法:
  build-apk-linux.sh [--debug|--release] [--version-code N] [--version-name X]

选项:
  --debug               构建 debug APK（默认；AGP debug 签名，可连 ws://）
  --release             构建 release APK（必须提供 4 个 QIDI_ANDROID_* 签名变量）
  --version-code N      覆盖 versionCode（正整数，缺省取 QIDI_ANDROID_VERSION_CODE，再缺省 3）
  --version-name X      覆盖 versionName（缺省取 QIDI_ANDROID_VERSION_NAME，再缺省 0.3.0）
  -h | --help           显示本帮助

产物（android/dist/）:
  qidicode-remote-<variant>-v<versionName>-<versionCode>.apk
  SHA256SUMS                 APK 的 sha256
  signing-cert-sha256.txt    apksigner --print-certs 全文
  BUILDINFO.txt              package/versionCode/versionName/gitCommit/buildTimeUtc/variant/apk/apkSha256/signerSha256

release 签名环境变量（全部必需）:
  QIDI_ANDROID_KEYSTORE_FILE / QIDI_ANDROID_KEYSTORE_PASSWORD
  QIDI_ANDROID_KEY_ALIAS     / QIDI_ANDROID_KEY_PASSWORD
EOF
}

# ---------------------------------------------------------------------------
# 1. 参数解析
# ---------------------------------------------------------------------------
VARIANT="debug"
ARG_VERSION_CODE=""
ARG_VERSION_NAME=""

while [ $# -gt 0 ]; do
  case "$1" in
    --debug)          VARIANT="debug" ;;
    --release)        VARIANT="release" ;;
    --version-code)   [ $# -ge 2 ] || die "--version-code 需要一个参数"
                      ARG_VERSION_CODE="$2"; shift ;;
    --version-code=*) ARG_VERSION_CODE="${1#*=}" ;;
    --version-name)   [ $# -ge 2 ] || die "--version-name 需要一个参数"
                      ARG_VERSION_NAME="$2"; shift ;;
    --version-name=*) ARG_VERSION_NAME="${1#*=}" ;;
    -h|--help)        usage; exit 0 ;;
    *)                usage >&2; die "未知参数: $1" ;;
  esac
  shift
done

case "$VARIANT" in
  debug|release) ;;
  *) die "内部错误：非法 variant=$VARIANT" ;;
esac

# ---------------------------------------------------------------------------
# 2. 定位仓库根（脚本位置无关，worktree 亦可用）
# ---------------------------------------------------------------------------
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
ANDROID_DIR="$REPO_ROOT/android"
[ -f "$ANDROID_DIR/app/build.gradle.kts" ] \
  || die "未找到 $ANDROID_DIR/app/build.gradle.kts，请在仓库内运行本脚本"

# ---------------------------------------------------------------------------
# 3. 版本 / commit 解析（命令行参数 > 环境变量 > 冻结缺省值）
# ---------------------------------------------------------------------------
VERSION_CODE="${ARG_VERSION_CODE:-${QIDI_ANDROID_VERSION_CODE:-3}}"
VERSION_NAME="${ARG_VERSION_NAME:-${QIDI_ANDROID_VERSION_NAME:-0.3.0}}"

case "$VERSION_CODE" in
  ''|*[!0-9]*) die "versionCode 必须是正整数，当前值：\"$VERSION_CODE\"" ;;
esac
[ "$VERSION_CODE" -gt 0 ] || die "versionCode 必须 > 0，当前值：$VERSION_CODE"
[ -n "$VERSION_NAME" ] || die "versionName 不能为空"

GIT_COMMIT="${QIDI_GIT_COMMIT:-}"
if [ -z "$GIT_COMMIT" ]; then
  GIT_COMMIT="$(git -C "$REPO_ROOT" rev-parse HEAD 2>/dev/null || true)"
fi
[ -n "$GIT_COMMIT" ] || GIT_COMMIT="unknown"

# ---------------------------------------------------------------------------
# 4. release 前置门禁：签名材料必须齐全（不回退 debug 签名）
# ---------------------------------------------------------------------------
if [ "$VARIANT" = "release" ]; then
  missing=()
  for v in QIDI_ANDROID_KEYSTORE_FILE QIDI_ANDROID_KEYSTORE_PASSWORD \
           QIDI_ANDROID_KEY_ALIAS QIDI_ANDROID_KEY_PASSWORD; do
    if [ -z "${!v:-}" ]; then missing+=("$v"); fi
  done
  if [ "${#missing[@]}" -gt 0 ]; then
    {
      echo
      echo "[ERROR] release 构建缺少签名环境变量："
      for v in "${missing[@]}"; do echo "          - $v"; done
      echo
      echo "  release 必须使用正式签名材料，本脚本不会回退到 debug 签名。"
      echo "  请设置上述 4 个变量（export，或写在受保护的外壳脚本里）后重试，例如："
      echo "    export QIDI_ANDROID_KEYSTORE_FILE=/secure/path/release.jks"
      echo "    export QIDI_ANDROID_KEYSTORE_PASSWORD='...'"
      echo "    export QIDI_ANDROID_KEY_ALIAS='...'"
      echo "    export QIDI_ANDROID_KEY_PASSWORD='...'"
      echo "  仅需 debug 包时请改用：bash $0 --debug"
      echo
    } >&2
    exit 2
  fi
  [ -f "${QIDI_ANDROID_KEYSTORE_FILE:-}" ] || die \
    "QIDI_ANDROID_KEYSTORE_FILE 指向的文件不存在或不可读：${QIDI_ANDROID_KEYSTORE_FILE:-<未设置>}"
fi

# ---------------------------------------------------------------------------
# 5. 工具链（JDK 17 / Android SDK / Gradle 8.10.2）
#    已存在则复用，缺失才下载安装到 ~/qidi-android-build/（无需 sudo）
# ---------------------------------------------------------------------------
BASE="${QIDI_ANDROID_BUILD_HOME:-$HOME/qidi-android-build}"
mkdir -p "$BASE"

CURL="curl -sSL --retry 3 --retry-delay 2 --connect-timeout 15 --speed-time 60 --speed-limit 10240"

if [ -n "${JAVA_HOME:-}" ] && [ -x "${JAVA_HOME}/bin/java" ]; then
  : # 使用调用方提供的 JDK
elif [ -x "$BASE/jdk/bin/java" ]; then
  export JAVA_HOME="$BASE/jdk"
else
  info "JDK 17 (Temurin, 清华镜像)"
  ( cd "$BASE" && $CURL -o jdk17.tar.gz \
      "https://mirrors.tuna.tsinghua.edu.cn/Adoptium/17/jdk/x64/linux/OpenJDK17U-jdk_x64_linux_hotspot_17.0.21_9.tar.gz" \
    && mkdir -p jdk && tar xzf jdk17.tar.gz -C jdk --strip-components=1 && rm -f jdk17.tar.gz ) \
    || die "JDK 下载/解压失败，请手动设置 JAVA_HOME"
  export JAVA_HOME="$BASE/jdk"
fi
[ -x "$JAVA_HOME/bin/java" ] || die "JAVA_HOME 无效：$JAVA_HOME"
# apksigner 是 shell wrapper，内部直接调用 `java`，必须把 JDK 放进 PATH
export PATH="$JAVA_HOME/bin:$PATH"
info "JDK: $("$JAVA_HOME/bin/java" -version 2>&1 | head -1)"

# Android SDK：优先调用方提供的，其次 $BASE/android-sdk（缺组件时补装）
SDK_DIR="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [ -z "$SDK_DIR" ] || [ ! -d "$SDK_DIR" ]; then
  SDK_DIR="$BASE/android-sdk"
fi

need_sdk_pkg() {
  [ -d "$SDK_DIR/platforms/android-35" ] && [ -d "$SDK_DIR/build-tools/35.0.0" ]
}

if ! need_sdk_pkg; then
  info "Android cmdline-tools + SDK 组件 (platform-tools / android-35 / build-tools 35)"
  if [ ! -f "$SDK_DIR/cmdline-tools/latest/bin/sdkmanager" ]; then
    ( cd "$BASE" && $CURL -o cmdline-tools.zip \
        "https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip" \
      && mkdir -p "$SDK_DIR/cmdline-tools" \
      && python3 -c "import zipfile,sys; zipfile.ZipFile('cmdline-tools.zip').extractall(sys.argv[1])" "$SDK_DIR/cmdline-tools" \
      && mv "$SDK_DIR/cmdline-tools/cmdline-tools" "$SDK_DIR/cmdline-tools/latest" \
      && rm -f cmdline-tools.zip ) || die "Android cmdline-tools 下载失败，请手动设置 ANDROID_HOME"
  fi
  chmod +x "$SDK_DIR/cmdline-tools/latest/bin/"* 2>/dev/null || true
  yes 2>/dev/null | "$SDK_DIR/cmdline-tools/latest/bin/sdkmanager" \
      --sdk_root="$SDK_DIR" --licenses >/dev/null 2>&1 || true
  "$SDK_DIR/cmdline-tools/latest/bin/sdkmanager" --sdk_root="$SDK_DIR" \
      "platform-tools" "platforms;android-35" "build-tools;35.0.0" 2>&1 | tail -2
fi

export ANDROID_HOME="$SDK_DIR"
export ANDROID_SDK_ROOT="$SDK_DIR"
info "Android SDK: $ANDROID_HOME"

# Gradle：显式覆盖 > 本机已装的 8.10.2 > 仓库 wrapper
if [ -n "${QIDI_GRADLE:-}" ]; then
  GRADLE_BIN="$QIDI_GRADLE"
elif [ -x "$BASE/gradle-8.10.2/bin/gradle" ]; then
  GRADLE_BIN="$BASE/gradle-8.10.2/bin/gradle"
else
  GRADLE_BIN="$ANDROID_DIR/gradlew"
fi
[ -x "$GRADLE_BIN" ] || die "找不到可执行的 Gradle：$GRADLE_BIN"
info "Gradle: $GRADLE_BIN"

# ---------------------------------------------------------------------------
# 6. 构建
# ---------------------------------------------------------------------------
export QIDI_ANDROID_VERSION_CODE="$VERSION_CODE"
export QIDI_ANDROID_VERSION_NAME="$VERSION_NAME"
export QIDI_GIT_COMMIT="$GIT_COMMIT"

if [ "$VARIANT" = "release" ]; then GRADLE_TASK="assembleRelease"; else GRADLE_TASK="assembleDebug"; fi

info "构建 $VARIANT（versionCode=$VERSION_CODE versionName=$VERSION_NAME commit=$GIT_COMMIT）"
"$GRADLE_BIN" -p "$ANDROID_DIR" "$GRADLE_TASK" --no-daemon --stacktrace 2>&1 | tail -20

SRC_APK="$ANDROID_DIR/app/build/outputs/apk/$VARIANT/app-$VARIANT.apk"
[ -f "$SRC_APK" ] || die "APK 未生成：$SRC_APK"

# ---------------------------------------------------------------------------
# 7. 产物归集：android/dist/
# ---------------------------------------------------------------------------
DIST="$ANDROID_DIR/dist"
mkdir -p "$DIST"

APK_NAME="qidicode-remote-$VARIANT-v$VERSION_NAME-$VERSION_CODE.apk"
DST_APK="$DIST/$APK_NAME"
cp -f "$SRC_APK" "$DST_APK"

APK_SHA256="$(sha256sum "$DST_APK" | awk '{print $1}')"
printf '%s  %s\n' "$APK_SHA256" "$APK_NAME" > "$DIST/SHA256SUMS"

# 签名证书指纹（debug/release 都做，便于核对"这包是谁签的"）
SIGNING_CERT_FILE="$DIST/signing-cert-sha256.txt"
APKSIGNER="$(find "$ANDROID_HOME/build-tools" -type f -name apksigner 2>/dev/null | sort -V | tail -1)"
if [ -n "$APKSIGNER" ] && [ -x "$APKSIGNER" ]; then
  if ! "$APKSIGNER" verify --print-certs "$DST_APK" > "$SIGNING_CERT_FILE" 2>&1; then
    echo "apksigner verify 退出码非 0（上方为原始输出）" >> "$SIGNING_CERT_FILE"
  fi
else
  echo "未找到 apksigner（ANDROID_HOME/build-tools），签名指纹不可用" > "$SIGNING_CERT_FILE"
fi
SIGNER_SHA256="$(awk -F': *' '/Signer #1 certificate SHA-256 digest/ {print $2; exit}' \
  "$SIGNING_CERT_FILE" 2>/dev/null || true)"
[ -n "$SIGNER_SHA256" ] || SIGNER_SHA256="unknown"

BUILD_TIME_UTC="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
BUILDINFO="$DIST/BUILDINFO.txt"
{
  echo "package=com.qidicode.remote"
  echo "versionCode=$VERSION_CODE"
  echo "versionName=$VERSION_NAME"
  echo "gitCommit=$GIT_COMMIT"
  echo "buildTimeUtc=$BUILD_TIME_UTC"
  echo "variant=$VARIANT"
  echo "apk=$APK_NAME"
  echo "apkSha256=$APK_SHA256"
  echo "signerSha256=$SIGNER_SHA256"
  # 兼容 CI 规格里的大写键名（docs/mobile/i4-device-token-release.md §2.3）
  echo "GIT_COMMIT=$GIT_COMMIT"
} > "$BUILDINFO"

# ---------------------------------------------------------------------------
# 8. 汇总
# ---------------------------------------------------------------------------
echo
info "构建完成：$VARIANT"
echo "  APK      : $DST_APK"
echo "  大小     : $(du -h "$DST_APK" | awk '{print $1}')"
echo "  sha256   : $APK_SHA256"
echo "  signer   : $SIGNER_SHA256"
echo "  产物清单 : $DIST/{$APK_NAME,SHA256SUMS,signing-cert-sha256.txt,BUILDINFO.txt}"
echo "BUILD_SUCCESS: $DST_APK"
