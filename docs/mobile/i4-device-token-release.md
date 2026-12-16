# I4 — 设备令牌与可追溯发布

- 日期：2026-11-30
- 状态：Implemented（I4-A/B 已完成并通过集成审计）
- 目标：
  1. **I4-A**：引入每设备独立令牌与撤销；保留 legacy secret 逃生口。
  2. **I4-B**：建立可追溯、可复现的 Android 构建/发布流水线（debug 与 release）。
- 非目标（本切片不做）：一次性配对码二维码、Android Keystore/EncryptedSharedPreferences、iOS Keychain、SBOM/provenance、Gitee 发布。

## 0. 已确认现状（侦察结论）

- 当前只有单一 `QIDI_AGENT_SECRET`；无设备概念、无撤销实现。
- 手机把 secret 明文存 `localStorage["qidiPhone.secret"]`，并以 `?server-key=` 放 WS URL。
- 二维码/深链接把 `k=<长期 secret>` 放在 URL fragment 且从不清理。
- 服务端校验顺序：Origin → 失败限流 → secret → 连接数；secret 比较使用 constant-time。
- `~/.qidi` 目录 0700；已有 `write_secure_file`（0600 + 原子写）先例。
- Android release 签名读 4 个 `QIDI_ANDROID_*` 环境变量，缺失时 `checkReleaseSigning` 直接失败，不回退 debug。
- CI `android-apk.yml` 只上传 artifact，无 tag 触发、无 Release、无 commit 追溯。
- `versionCode=2` / `versionName=0.2.0` 硬编码；APK 无法反查 commit。

## 1. I4-A 冻结契约

### 1.1 令牌格式

- 设备令牌：32 字节 CSPRNG，hex 编码（64 字符），前缀 `qdi_`，总长 68。
- 服务端只持久化 `sha256(token)`（hex），**绝不落明文**。
- 比较使用 constant-time。
- 设备记录：

```json
{
  "devices": [
    {
      "id": "dev_01J...",
      "name": "Pixel 8",
      "token_sha256": "…64 hex…",
      "created_at": "2026-11-30T15:00:00Z",
      "last_seen": "2026-11-30T15:10:00Z",
      "revoked_at": null
    }
  ]
}
```

### 1.2 存储

- 路径：`cf_config::grok_home().join("agent_devices.json")`，即 `~/.qidi/agent_devices.json`（受 `QIDI_HOME` 影响）。
- 权限：目录 0700、文件 0600；使用 `cf_shell_base::util::secure_file::write_secure_file`（cf-shell 经 `crate::util` 再导出）。
- 写入必须原子（tmp + rename + fsync），并发写需进程内锁。
- 读取失败/文件损坏：**拒绝启动 serve** 并给出可读错误，不得静默清空。

### 1.3 服务端鉴权

- 顺序保持不变：Origin → 失败限流 → 鉴权 → 连接数。
- 鉴权优先级：
  1. `Authorization: Bearer <token>` 或 query `server-key=<token>` 命中有效设备令牌；
  2. 未命中且 `allow_legacy_secret=true` 时，回落 `QIDI_AGENT_SECRET`；
  3. 否则 401。
- 被撤销设备（`revoked_at != null`）一律拒绝，不得回落到 legacy secret（防止撤销后仍可连）。
- 命中后把 `device_id` 放进连接上下文，用于日志与撤销。
- 日志只允许记录 `device_id` 与 `token_sha256` 前 8 位，**禁止**记录明文令牌。

### 1.4 CLI

新增子命令（放在 `qidi agent` 下）：

```text
qidi agent devices list
qidi agent devices create --name "Pixel 8" [--json]
qidi agent devices revoke <device-id>
```

- `create` 打印一次明文令牌（仅此一次），并提示“请立即保存，之后无法再次查看”。
- `list` 输出 id/name/created/last_seen/revoked。
- `revoke` 幂等：已撤销返回成功。
- CLI 直接操作 `DeviceStore`，不要求 serve 正在运行。
- `serve` 新增：
  - `--device-store <path>`（默认 `~/.qidi/agent_devices.json`）
  - `--no-legacy-secret`（关闭 legacy 回落；缺失设备表时仍可用 `--secret` 启动，但日志必须 warn）

### 1.5 撤销生效

- `revoke` 写盘后，serve 必须在下一次连接拒绝该设备。
- 活跃连接：若 serve 进程能感知文件变化（watch 或每次鉴权重读 mtime），必须主动关闭该设备的 WS；若本轮不做文件 watch，则**必须在 README/CLI 输出中明确“重启 serve 后生效”**，不得宣称即时生效。
- 本切片选择：**每次鉴权重读设备表 mtime；不新增文件 watch**。活跃连接撤销即时性记为后续切片。

### 1.6 兼容与安全底线

- 默认保留 legacy `--secret`，避免现有部署立刻失效。
- 令牌不得进 URL 日志；手机端本轮只把“输入的密钥”当令牌使用，不改 UI 语义。
- 不修改现有 Origin/限流/连接数逻辑。

## 2. I4-B 冻结契约

### 2.1 版本注入

- `android/app/build.gradle.kts`：
  - `versionCode` 读取 `QIDI_ANDROID_VERSION_CODE`，缺省 **3**
  - `versionName` 读取 `QIDI_ANDROID_VERSION_NAME`，缺省 **"0.3.0"**
  - 新增 `buildConfigField("String", "GIT_COMMIT", "\"<commit>\"")`，来源 `QIDI_GIT_COMMIT`，缺省 `"unknown"`
- 更新 `android/README.md` 与 `docs/mobile/i0-t1-android-release.md` 中硬编码版本。

### 2.2 统一构建入口

`tools/deploy/android/build-apk-linux.sh` 成为唯一入口，支持：

```text
build-apk-linux.sh [--debug|--release] [--version-code N] [--version-name X]
```

- `--debug`：保持现有行为，产物 `android/dist/qidicode-remote-debug-v<name>-<code>.apk`
- `--release`：校验 4 个 `QIDI_ANDROID_*` 变量，缺失即失败；产物 `android/dist/qidicode-remote-release-v<name>-<code>.apk`
- 两种模式都生成：
  - `SHA256SUMS`
  - `signing-cert-sha256.txt`（apksigner）
  - `BUILDINFO.txt`：
    ```
    package=com.qidicode.remote
    versionCode=...
    versionName=...
    gitCommit=...
    buildTimeUtc=...
    variant=debug|release
    apk=<filename>
    apkSha256=...
    signerSha256=...
    ```
- 不创建 `android/build.sh`；`~/qidi-android-build/build.sh` 视为副本，README 明确“唯一源在 tools/deploy/android/”。

### 2.3 CI 发布

修改 `.github/workflows/android-apk.yml`：

- 新增 `push.tags: ['mobile-v*']`。
- tag 构建：
  - `permissions: contents: write`
  - 必须注入 `ANDROID_KEYSTORE_BASE64`/密码/alias；缺失时 **失败**，不得静默跳过
  - 生成 release APK、`SHA256SUMS`、`signing-cert-sha256.txt`、`BUILDINFO.txt`
  - 用 `softprops/action-gh-release`（或等价）创建 GitHub Release 并上传全部产物
- PR / main 构建：
  - 保持只上传 artifact
  - keystore 缺失时输出 `::notice::` 明示“跳过 release 签名”
- `BUILDINFO.txt` 必须含 `GIT_COMMIT=${{ github.sha }}` 与构建时间。

### 2.4 可追溯性验收

- 从 APK 同目录 `BUILDINFO.txt` 能读出 commit、版本、构建时间、APK SHA-256、签名证书 SHA-256。
- `output-metadata.json` 保持 AGP 原样。
- 不承诺 SBOM/provenance，README 明确列为非目标。

## 3. 改动范围

### I4-A（Rust）

- 新增 `crates/codegen/cf-shell/src/agent/device_store.rs`
- 修改 `crates/codegen/cf-shell/src/agent/server_security.rs`
- 修改 `crates/codegen/cf-shell/src/agent/server.rs`
- 修改 `crates/codegen/cf-shell/src/agent/mod.rs`
- 修改 `crates/codegen/cf-pager/src/app/cli.rs`
- 修改 `crates/codegen/cf-pager-bin/src/main.rs`
- 新增 `crates/codegen/cf-shell/tests/test_device_auth.rs`

### I4-B（构建/CI/文档）

- `android/app/build.gradle.kts`
- `tools/deploy/android/build-apk-linux.sh`
- `.github/workflows/android-apk.yml`
- `android/README.md`
- `docs/mobile/i0-t1-android-release.md`

两组的文件集合**零重叠**，可并行。

## 4. 验收标准

### I4-A

- [ ] `qidi agent devices create` 生成 `qdi_` + 64 hex，落盘只含 sha256。
- [ ] `list` 不含明文令牌。
- [ ] `revoke` 后该令牌 401；legacy secret 仍可用（默认）。
- [ ] `--no-legacy-secret` 下 legacy secret 401。
- [ ] 设备表文件权限 0600，目录 0700。
- [ ] 损坏设备表导致 serve 启动失败且有可读错误。
- [ ] 鉴权日志不含明文令牌。
- [ ] `cargo test -p cf-shell --test test_device_auth` 通过。
- [ ] 现有 `test_agent_serve_*`、`test_leader_*` 零回退。

### I4-B

- [ ] `build-apk-linux.sh --debug` 在无签名变量时成功，dist 含 APK/SHA256SUMS/BUILDINFO。
- [ ] `build-apk-linux.sh --release` 缺变量时失败且信息可读。
- [ ] `BUILDINFO.txt` 的 gitCommit 与 `git rev-parse HEAD` 一致。
- [ ] APK SHA-256 与 `SHA256SUMS` 一致。
- [ ] CI YAML 语法合法；tag 分支有 contents:write 与 upload release。
- [ ] `versionCode=3`/`versionName=0.3.0` 出现在 output-metadata 与 BUILDINFO。

## 5. 共同约束

- 遵守 `AGENTS.md`；不新增依赖（Android 侧不引入新库）。
- 编码手不得 git commit、不得派子代理。
- 每个数字/结论附真实命令输出。
- 两处 Linux 基线修复仅用于测试，不得进入提交。
