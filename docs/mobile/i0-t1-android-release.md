# T1 — Android 发布工程基线

## 背景

当前 Android 壳只有 debug 构建，CI 也只产出 debug APK；release 网络安全、签名、版本和可复现构建均未闭环。本任务只做 Android 发布工程，不修改 `mobile/` 业务代码，不改 Rust Core。

## 改动范围

### 新增/修改

- `android/gradlew`
- `android/gradlew.bat`
- `android/gradle/wrapper/gradle-wrapper.properties`
- `android/gradle/wrapper/gradle-wrapper.jar`
- `android/app/build.gradle.kts`
- `android/app/src/main/AndroidManifest.xml`
- `android/app/src/main/java/com/qidicode/remote/MainActivity.kt`
- `android/app/src/main/res/xml/network_security_config.xml`
- `android/app/src/debug/AndroidManifest.xml`
- `android/app/src/debug/res/xml/network_security_config.xml`
- `.gitignore`
- `.github/workflows/android-apk.yml`
- `android/README.md`

### 明确不要动

- `mobile/**`
- `crates/**`
- `deploy/**`
- 任何 keystore、密码、`local.properties`
- 其他无关工作区文件

## 功能规格

### 1. Gradle Wrapper

- 使用 Gradle 8.10.2。
- 提交 wrapper 脚本和 jar，后续命令统一 `./gradlew`。
- `./gradlew --version` 可运行。

### 2. 版本与签名

> 2026-11-30 更新（I4-B）：版本号与 commit 改为**构建期环境变量注入**，
> 缺省值与先前冻结值保持同一语义（`versionCode 3` / `versionName 0.3.0`）。
> 详见 `docs/mobile/i4-device-token-release.md` §2.1。

- `versionCode = System.getenv("QIDI_ANDROID_VERSION_CODE") ?: 3`
- `versionName = System.getenv("QIDI_ANDROID_VERSION_NAME") ?: "0.3.0"`
- `buildConfigField("String", "GIT_COMMIT", \"<commit>\")`，来源 `QIDI_GIT_COMMIT`，缺省 `"unknown"`
- release 签名从环境变量读取，禁止把 keystore/密码写入仓库：
  - `QIDI_ANDROID_KEYSTORE_FILE`
  - `QIDI_ANDROID_KEYSTORE_PASSWORD`
  - `QIDI_ANDROID_KEY_ALIAS`
  - `QIDI_ANDROID_KEY_PASSWORD`
- 未提供 release 签名环境时，`assembleRelease` 必须明确失败，不能静默回退 debug 签名。
- debug 继续使用 debug signing。

### 3. 网络安全

- release 默认：
  - `android:usesCleartextTraffic="false"`
  - `android:networkSecurityConfig="@xml/network_security_config"`
  - base-config 仅信任 system CA，禁止 cleartext。
- debug 仅允许 cleartext，方便可信局域网 `ws://` 调试。
- `MainActivity`：
  - `allowFileAccess=false`
  - `allowContentAccess=false`
  - release 使用 `MIXED_CONTENT_NEVER_ALLOW`
  - debug 可使用 `MIXED_CONTENT_ALWAYS_ALLOW`
  - 禁止 JavaScript 自动打开窗口，禁止多窗口。
- 不得新增任何 Android 权限。

### 4. CI 与构建入口

`.github/workflows/android-apk.yml`：

- 触发：
  - `pull_request`，paths 包含 `android/**`、`mobile/**` 或 `tools/deploy/android/**`
  - `push main`，paths 同上
  - `push tag` `mobile-v*` → 发布正式签名 APK 到 GitHub Release
  - `workflow_dispatch`
- PR/main 至少执行：
  - `./gradlew :app:lintDebug :app:testDebugUnitTest`
  - 经统一入口 `tools/deploy/android/build-apk-linux.sh --debug` 出包
  - `bash tools/deploy/android/build-apk-linux.sh --release` 仅在非 PR 且 release 签名 secrets 存在时执行；
    缺失时输出 `::notice::`
- tag 构建：`permissions: contents: write`，签名 secrets 缺失**直接失败**，
  上传 APK / `SHA256SUMS` / `signing-cert-sha256.txt` / `BUILDINFO.txt` 到 Release
- release 签名 secrets：
  - `ANDROID_KEYSTORE_BASE64`
  - `ANDROID_KEYSTORE_PASSWORD`
  - `ANDROID_KEY_ALIAS`
  - `ANDROID_KEY_PASSWORD`
- CI 将 keystore 解码到 `$RUNNER_TEMP`，通过环境变量传入 Gradle。
- 上传 debug/release APK、`SHA256SUMS`、签名证书 SHA-256、`BUILDINFO.txt`。
- PR 不得读取或输出 secrets。

构建入口（I4-B 冻结）：`tools/deploy/android/build-apk-linux.sh` 是唯一入口，
产物统一落 `android/dist/`；不创建 `android/build.sh`。

### 5. Gitignore

新增忽略：

- `android/local.properties`
- `android/**/*.jks`
- `android/**/*.keystore`
- `android/app/src/**/keystore*`
- `android/.qidi-signing/`
- `android/dist/`（I4-B：构建入口脚本的产物目录）

### 6. README

更新 Android README：

- wrapper 构建命令。
- debug/release 网络安全差异。
- release 签名环境变量。
- 不再声称仓库不提交 wrapper。
- 不再声称 release 可直接使用 debug 签名分发。

## 约束

- 语言/构建：Kotlin、AGP 8.7.3、Gradle 8.10.2、JDK 17。
- 遵守 `AGENTS.md`，不引入无关依赖。
- 不提交任何密钥或签名文件。
- 不改 `mobile/` 资产内容。

## 验收标准

- [ ] `cd android && ./gradlew --version` 显示 Gradle 8.10.2。
- [ ] `./gradlew :app:lintDebug :app:testDebugUnitTest :app:assembleDebug` 通过。
- [ ] `./gradlew :app:assembleDebug` 产物可用 `aapt dump badging` 读取，versionCode=3/versionName=0.3.0（缺省值，可由 `QIDI_ANDROID_VERSION_CODE` / `QIDI_ANDROID_VERSION_NAME` 覆盖）。
- [ ] release 未配置签名环境时 `assembleRelease` 失败并给出明确错误。
- [ ] `bash tools/deploy/android/build-apk-linux.sh --debug` 成功，`android/dist/` 含 APK / `SHA256SUMS` / `BUILDINFO.txt`。
- [ ] `bash tools/deploy/android/build-apk-linux.sh --release` 在缺少 4 个 `QIDI_ANDROID_*` 时失败且信息可读。
- [ ] 使用临时测试 keystore 配置环境后 `assembleRelease` 成功，`apksigner verify --print-certs` 不是 Android Debug 证书。
- [ ] release APK manifest 不含 `usesCleartextTraffic=true`，不新增权限。
- [ ] `git diff --check` 通过，`git status` 无 keystore/local.properties 被跟踪。
- [ ] CI YAML 可解析，PR 构建不引用 release secrets。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`
