# QIDI Code 遥控 · Android 壳工程

把手机端 Web 客户端（`../mobile`，ACP over WebSocket）包成一个可安装的 Android App：
一个极简 WebView 壳，**不拷贝** `mobile/` 下的任何文件，而是让 Gradle 直接把
`../mobile` 作为 assets 源目录打包进 APK（单一事实源）。

- 应用 id / 命名空间：`com.qidicode.remote`
- 唯一 Activity：`MainActivity`（`WebView` + `WebViewAssetLoader`）
- 入口页面：`https://appassets.androidplatform.net/assets/index.html`
- 版本：`versionCode 3` / `versionName 0.3.0`（**缺省值**，可由 `QIDI_ANDROID_VERSION_CODE` /
  `QIDI_ANDROID_VERSION_NAME` 覆盖，见 §1、§3）
- 构建可追溯：APK 内 `BuildConfig.GIT_COMMIT` + 同目录 `BUILDINFO.txt` 记录 commit / 版本 / 构建时间 /
  APK SHA-256 / 签名证书 SHA-256
- minSdk 24（Android 7.0+），compileSdk / targetSdk 35
- 深链接：`qidi://pair#u=…&p=…&c=…&go=1` 直接唤起 App 并预填配对（见 §7）
- 语音输入：`window.QidiVoice.start()` 桥接**系统**语音识别（zh-CN，见 §6.3）；
  点麦克风时先查 `RECORD_AUDIO`，未授权弹 App 内说明弹窗 + 拒绝后引导去设置（UX-2.1，见 §6.3.4）
- 后台保活：`window.QidiBackground.start()/stop()` 桥接前台服务 `dataSync` + WakeLock，
  App 退到后台后 WebSocket 心跳继续跑（见 §6.4）
- 构建链：AGP 8.7.3、Kotlin 2.0.21、Gradle 8.10.2（wrapper 已入库）、JDK 17

---

## 1. 构建入口（唯一入口）

**`tools/deploy/android/build-apk-linux.sh` 是仓库内唯一的 APK 构建入口**，
本地与 CI 都走它（`~/qidi-android-build/build.sh` 只是历史副本，**不再维护**；
本仓库不会再有 `android/build.sh`）。

```bash
# debug（默认；AGP debug 签名，可连 ws://）
bash tools/deploy/android/build-apk-linux.sh --debug

# release（必须提供 4 个 QIDI_ANDROID_* 签名变量，缺失立即失败）
bash tools/deploy/android/build-apk-linux.sh --release

# 覆盖版本号
bash tools/deploy/android/build-apk-linux.sh --release --version-code 4 --version-name 0.4.0
```

参数：

| 参数 | 说明 |
|---|---|
| `--debug` | 默认。产物 `android/dist/qidicode-remote-debug-v<name>-<code>.apk` |
| `--release` | 校验签名变量后产物 `android/dist/qidicode-remote-release-v<name>-<code>.apk` |
| `--version-code N` | versionCode，正整数（缺省 `QIDI_ANDROID_VERSION_CODE`，再缺省 `3`） |
| `--version-name X` | versionName（缺省 `QIDI_ANDROID_VERSION_NAME`，再缺省 `0.3.0`） |

脚本会自动复用本机工具链（`JAVA_HOME` / `ANDROID_HOME` 已设置则直接用；
否则安装到 `~/qidi-android-build/`），并把 commit 写入构建（`QIDI_GIT_COMMIT`，
缺省 `git rev-parse HEAD`）。

### 产物（`android/dist/`，已被 `.gitignore` 忽略）

| 文件 | 内容 |
|---|---|
| `qidicode-remote-<variant>-v<name>-<code>.apk` | APK |
| `SHA256SUMS` | `sha256sum` 格式，`cd android/dist && sha256sum -c SHA256SUMS` 可校验 |
| `signing-cert-sha256.txt` | `apksigner verify --print-certs` 全文（含签名证书 SHA-256） |
| `BUILDINFO.txt` | 可追溯清单，见下 |

`BUILDINFO.txt` 示例：

```
package=com.qidicode.remote
versionCode=3
versionName=0.3.0
gitCommit=374d2c2cbfb4ee8a453d6a7a772085f401349d05
buildTimeUtc=2026-11-30T07:48:07Z
variant=debug
apk=qidicode-remote-debug-v0.3.0-3.apk
apkSha256=12c0312aca4a35f0643c1d3e6aa55980e2b9d726b037b301142bd25704a7e476
signerSha256=4d6ac250247f7282075f98091f38109518b958b2cb52c58563cb337d1387b160
GIT_COMMIT=374d2c2cbfb4ee8a453d6a7a772085f401349d05
```

> 末行 `GIT_COMMIT=` 与 `gitCommit=` 同值，供 CI 侧按大写键名读取。

### 也可以用 wrapper 直接构建（仅调试用）

仓库已提交 Gradle wrapper（`gradlew` / `gradlew.bat` / `gradle/wrapper/*`），
排查构建问题时可直接调用（**发布产物请仍走上面的脚本**，否则拿不到 BUILDINFO/校验文件）：

```bash
cd android
./gradlew --version          # 应显示 Gradle 8.10.2
./gradlew :app:assembleDebug # 产物：app/build/outputs/apk/debug/app-debug.apk
```

CI / 命令行环境需要 JDK 17 和 Android SDK：

```bash
export JAVA_HOME=/path/to/jdk-17
export ANDROID_HOME=/path/to/android-sdk     # 或写进 android/local.properties（已被 .gitignore 忽略）
cd android
./gradlew :app:lintDebug :app:testDebugUnitTest :app:assembleDebug
```

> Windows 下用 `gradlew.bat`；Android Studio 打开 `android/` 目录也可直接构建，
> 它同样会使用仓库内的 wrapper 版本。

---

## 2. debug 与 release 的差异

| 项 | debug | release |
|---|---|---|
| 签名 | AGP 默认 debug 签名 | **必须**由环境变量提供正式 keystore；缺失则构建直接失败 |
| `usesCleartextTraffic` | `true`（`src/debug/AndroidManifest.xml` 覆盖） | `false` |
| `networkSecurityConfig` | `src/debug/res/xml/network_security_config.xml`：允许明文，仅信任系统 CA | `src/main/res/xml/network_security_config.xml`：禁止明文，仅信任系统 CA |
| WebView 混合内容 | `MIXED_CONTENT_ALWAYS_ALLOW`（可用 `ws://`） | `MIXED_CONTENT_NEVER_ALLOW`（只能用 `wss://`） |

两种构建都做了加固：`allowFileAccess=false`、`allowContentAccess=false`、
禁止 JavaScript 自动开窗、禁止多窗口。权限只有这五条，全部有明确用途：

| 权限 | 用途 |
|---|---|
| `INTERNET` | WebSocket 连接电脑会话（必需） |
| `RECORD_AUDIO` | 运行时权限，语音输入用；**点击麦克风时才申请**，不在启动/安装时弹窗（见 §6.3.4） |
| `FOREGROUND_SERVICE` | 后台保活前台服务（Android 9+，见 §6.4） |
| `FOREGROUND_SERVICE_DATA_SYNC` | `dataSync` 类型前台服务的类型权限（Android 14+，见 §6.4） |
| `WAKE_LOCK` | `PARTIAL_WAKE_LOCK`，退后台时 CPU 不休眠（见 §6.4） |

`RECORD_AUDIO` 是唯一会触发系统运行时授权对话框的权限：只有用户点麦克风、
并在 App 内说明弹窗里点「允许并继续」之后才会弹出（拒绝过一次后只能去系统设置里开）。
壳工程本身**不录音**——录音仍由持有识别器的系统组件完成（见 §6.3）。

`<queries>` 是包可见性声明，**不是**权限（见 §6.3.2）；
**不申请 `POST_NOTIFICATIONS`**（前台服务通知无需运行时授权）。

因此：

- **debug 包**适合在可信局域网内用 `ws://` 调试，**不适合对外分发**。
- **release 包**只能连 `wss://`（服务端需启用 TLS）；release **不会**回退到 debug 签名，
  没有正式签名材料时 `assembleRelease` 会明确报错退出。

---

## 3. release 签名（CI 与本地）

签名材料**绝不入库**，全部通过环境变量注入：

| 环境变量 | 含义 |
|---|---|
| `QIDI_ANDROID_KEYSTORE_FILE` | keystore 文件路径（`.jks` / `.keystore`） |
| `QIDI_ANDROID_KEYSTORE_PASSWORD` | keystore 密码 |
| `QIDI_ANDROID_KEY_ALIAS` | key alias |
| `QIDI_ANDROID_KEY_PASSWORD` | key 密码 |

本地构建 release：

```bash
export QIDI_ANDROID_KEYSTORE_FILE=/secure/path/release.jks
export QIDI_ANDROID_KEYSTORE_PASSWORD='...'
export QIDI_ANDROID_KEY_ALIAS='...'
export QIDI_ANDROID_KEY_PASSWORD='...'
bash tools/deploy/android/build-apk-linux.sh --release
# 产物：android/dist/qidicode-remote-release-v0.3.0-3.apk + SHA256SUMS
#       + signing-cert-sha256.txt + BUILDINFO.txt
```

签名自检（脚本已自动生成 `android/dist/signing-cert-sha256.txt`，也可手动跑）：

```bash
apksigner verify --print-certs android/dist/qidicode-remote-release-*.apk
```

四个变量任一缺失、或 `QIDI_ANDROID_KEYSTORE_FILE` 指向的文件不存在，构建在
`checkReleaseSigning` 任务处以明确错误终止——不会生成任何"可分发"假象的产物。

### CI 中的 release 签名

GitHub Actions 使用仓库 Secrets（名称与本地环境变量不同，workflow 内做映射）：

| Secret | 用途 |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | base64 编码的 keystore，解码到 `$RUNNER_TEMP/release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | keystore 密码 |
| `ANDROID_KEY_ALIAS` | key alias |
| `ANDROID_KEY_PASSWORD` | key 密码 |

生成 base64：`base64 -w0 release.jks`（Windows：`certutil -encode release.jks out.txt` 后取正文）。

---

## 4. 获取 APK 的三条路径

### ① GitHub Actions（推荐，无需本机环境）

`.github/workflows/android-apk.yml` 触发条件：

- `pull_request`：改动落在 `android/**`、`mobile/**` 或 `tools/deploy/android/**`
- `push` 到 `main`：同上（GitHub 对 tag 推送不评估 `paths` 过滤）
- `push` **tag** `mobile-v*`（如 `mobile-v0.4.0`）→ **发布正式签名 APK 到 GitHub Release**
- `workflow_dispatch`（手动）

**PR / main**：执行 `./gradlew :app:lintDebug :app:testDebugUnitTest`，再用
`tools/deploy/android/build-apk-linux.sh --debug` 出包；release 步骤**只在非 PR 且
`ANDROID_KEYSTORE_BASE64` 等 secrets 齐全时**执行，缺失时输出
`::notice::` 明示「跳过 release 签名」。构建完成后在对应 run 的 **Artifacts**
里下载 `qidicode-remote-apk`（APK + `SHA256SUMS` + `signing-cert-sha256.txt` + `BUILDINFO.txt`）。
同一次运行若先后产出 debug 与 release 两个 APK，CI 会重算 `SHA256SUMS` 覆盖 `dist/`
内全部 APK，而 `BUILDINFO.txt` 描述**最后构建**的变体（看其中的 `variant=` 字段）。

**tag 发布**（`mobile-v*`）：独立 job，`permissions: contents: write`；
**签名 secrets 缺失直接失败**（绝不静默跳过、绝不降级 debug 签名）。
产物由发布脚本生成后，通过 `softprops/action-gh-release` 上传到对应 tag 的
GitHub Release：APK、`SHA256SUMS`、`signing-cert-sha256.txt`、`BUILDINFO.txt`。

版本规则：`versionName` = tag 去掉 `mobile-v` 前缀（`mobile-v0.4.0` → `0.4.0`）；
`versionCode` 取仓库变量 `QIDI_ANDROID_VERSION_CODE`，未设置时用 CI 运行号
（单调递增）。`BUILDINFO.txt` 的 `gitCommit` / `GIT_COMMIT` 即 `github.sha`。

发布步骤：

```bash
git tag mobile-v0.4.0
git push github mobile-v0.4.0     # 触发 android-apk 的 release job
```

> ⚠️ **Gitee 不执行 `.github/workflows`。** 需要 Actions 时必须把仓库同步/镜像到 GitHub；
> 否则请用路径 ② 或 ③。

### ② Android Studio

打开 `android/` 目录，Gradle 同步完成后 `Build → Build APK(s)`。

### ③ 命令行（见上文 §1）

---

## 5. 安装说明

1. 把 APK 传到手机。
2. 系统里允许「未知来源 / 安装未知应用」（Android 8+ 需针对来源 App 授权）。
3. 安装。

debug 包可直接安装用于调试；**公开分发必须用 release 包 + 正式签名**；
收包时先核对同目录 `BUILDINFO.txt` 的 `gitCommit` / `apkSha256` / `signerSha256`。

---

## 6. 设备令牌安全存储（Android Keystore，I4-A2）

设备令牌（`qdi_…`）不再明文落盘：`SecureStore` 用 **AndroidKeyStore 中的 AES-256
（AES/GCM/NoPadding）** 加密后，SharedPreferences 只保存 `ivBase64:ciphertextBase64`。

- Key alias：`qidi_device_token_v1`（首次使用时按需生成，256-bit，随机 IV，无需用户认证）。
- 解密失败 / Key 失效（如恢复出厂后 Keystore 密钥丢失）：自动清空存储并返回 `null`，
  页面回落 `localStorage["qidiPhone.secret"]`——不崩溃、不阻塞连接页。
- `allowBackup="false"`（AndroidManifest.xml 已设置）：令牌不随 `adb backup` 外流。
- 全部操作捕获异常；令牌明文**只出现在内存与加密结果中，不写日志**。

### 6.1 JS 桥契约（MainActivity 在 `loadUrl` 前注入）

页面内全局对象（`android.webkit.JavascriptInterface` 桥接，注入名 `QidiSecureStore`）：

```js
window.QidiSecureStore = {
  getToken(): string | null,          // 无令牌 / 解密失败 → null（并自动清空）
  saveToken(token: string): boolean,  // 成功 true；失败 false
  clearToken(): void                  // 删除 Keystore 密钥 + 清 SharedPreferences
}
```

页面 JS 优先用 `window.QidiSecureStore`；桥不存在（旧 WebView / 非本壳工程）时回落
`localStorage["qidiPhone.secret"]`。旧 localStorage secret 在首次成功读取安全存储后清理。

### 6.2 真机手测步骤（debug 包）

```bash
bash tools/deploy/android/build-apk-linux.sh --debug   # 产物 android/dist/qidicode-remote-debug-*.apk
adb install -r android/dist/qidicode-remote-debug-*.apk
```

1. **保存**：打开 App → 连接页填 `ws://<电脑IP>:2419/ws` 与配对码（或手动填设备令牌）
   → 连接成功后确认令牌已保存。验证：
   `adb shell run-as com.qidicode.remote cat shared_prefs/qidi_secure_store.xml`
   → 应**只**看到 `ivBase64:ciphertextBase64`，**无**令牌明文。
2. **重启**：彻底杀掉 App（或重启手机）→ 重新打开 → 连接页应**自动预填**令牌
   （安全存储有 token 时启动自动预填），无需重新配对。
3. **读取**：在页面控制台执行 `window.QidiSecureStore.getToken()` → 返回令牌字符串
   （`qdi_…`），重启后同样可读。
4. **清除**：页面控制台执行 `window.QidiSecureStore.clearToken()` → 再取
   `getToken()` 返回 `null`；`adb shell run-as com.qidicode.remote cat
   shared_prefs/qidi_secure_store.xml` → 值已删空；Keystore 密钥同样删除
   （clear 后再重启，旧密文无法解密即证）。
5. **Key 失效回落**：清除应用数据或恢复出厂后（Keystore 密钥丢失）→ `getToken()`
   返回 `null` 且不崩溃，页面回落 localStorage / 手动输入。

### 6.3 语音输入 JS 桥（UX-2，注入名 `QidiVoice`）

契约见 `docs/mobile/ux2-voice-image-rendering.md` §1.2。注入位置与 `QidiSecureStore` 相同
（`MainActivity.onCreate` 里 `loadUrl` **之前**），页面脚本一加载即可用。

```js
window.QidiVoice = {
  start(): void,          // 页面契约用这个
  startSpeech(): void     // 等价别名（UX-2 规格里的桥方法名）
}

// 原生回调：text 与 error 二选一，另一个为 null
window.__qidiVoiceResult(text: string | null, error: string | null)
```

实现要点（`MainActivity.kt` / `VoiceBridge`）：

- 启动：`RecognizerIntent.ACTION_RECOGNIZE_SPEECH` +
  `EXTRA_LANGUAGE_MODEL=LANGUAGE_MODEL_FREE_FORM` + `EXTRA_LANGUAGE=zh-CN` +
  `EXTRA_PROMPT="请说话…"` + `EXTRA_MAX_RESULTS=1`。
- **线程**：`@JavascriptInterface` 方法跑在 WebView 的 JavaBridge 线程，
  所以 `start()` / `startSpeech()` 内部统一 `runOnUiThread { … }` 再启动识别 Activity。
- 结果：`ActivityResultLauncher<Intent>` 收 `RESULT_OK` → 取 `EXTRA_RESULTS` 第一项，
  经 `webView.post { evaluateJavascript("window.__qidiVoiceResult && window.__qidiVoiceResult(<JSONObject.quote(text)>, null)") }`
  回调页面；转义走 `JSONObject.quote`，识别文本里的引号 / 换行 / 反斜杠不会破坏 JS。
- 降级（全部只回调 error，不崩溃）：

  | 情形 | 回调 error 文案 |
  |---|---|
  | 取消 / 识别器放弃（`RESULT_CANCELED`） | `语音识别已取消` |
  | 结果为空 | `未识别到语音内容` |
  | 设备无识别器 / 启动被拒（`ActivityNotFoundException`） | `当前设备没有可用的语音识别服务` |
  | 其它异常（如 `SecurityException`） | `语音识别启动失败：<原因>` |

- 连点保护：识别在途（`voiceInFlight`）或权限引导流程在途（`permissionFlowInFlight`）时
  忽略重复 `start()`，不叠弹窗。
- **`RECORD_AUDIO`**：UX-2.1 起在清单声明并由 `MainActivity` 在点击麦克风时申请
  （录音仍由持有识别器的系统组件负责，壳工程不自己录）。说明弹窗与拒绝后的设置引导见 §6.3.4。
- 清单里另有 `AndroidManifest.xml` 的 `<queries>`（见 §6.3.2），**不是权限**。

#### 6.3.1 真机验证步骤

```bash
bash tools/deploy/android/build-apk-linux.sh --debug
adb install -r android/dist/qidicode-remote-debug-*.apk
# 确认设备至少有一个语音识别器（无则走降级分支，见 6.3.2）
adb shell pm list packages | grep -iE "speech|googlequicksearchbox|iflytek|xiaomi"
adb shell settings get secure voice_recognition_service
```

1. 打开 App → 连接会话 → 点输入框旁的麦克风按钮 → 应弹出**系统**语音识别界面，
   提示语「请说话…」，语言为中文。
2. 说一句话 → 界面关闭 → 识别文字**追加**到输入框（不覆盖已输入内容），按钮复位。
3. 再点一次后按返回键取消 → 页面提示「语音识别已取消」，按钮复位，**App 不崩溃**。
4. 页面控制台确认桥存在（`adb logcat -s chromium | grep CONSOLE` 可看到页面 `console.log`）：
   ```js
   typeof window.QidiVoice            // "object"
   typeof window.QidiVoice.start      // "function"
   typeof window.QidiVoice.startSpeech// "function"
   window.__qidiVoiceResult("测试追加", null)   // 手动造一次回调，验证页面插入逻辑
   window.__qidiVoiceResult(null, "手动错误")   // 验证错误 toast + 复位
   ```
5. 崩溃看护：整段流程跑完 `adb logcat -d | grep -i "FATAL EXCEPTION"` 应为空。

#### 6.3.2 无识别器降级（以及为什么要 `<queries>`）

- Android 11（API 30）起的**包可见性过滤**会让本应用看不到语音识别服务，
  导致 `SpeechRecognizer.isRecognitionAvailable()` 恒 `false`、`resolveActivity` 返回 `null`。
  因此 `AndroidManifest.xml` 声明了两条 visibility 查询（普通清单元素，**不是权限**）：
  ```xml
  <queries>
      <intent><action android:name="android.speech.RecognitionService" /></intent>
      <intent><action android:name="android.speech.action.RECOGNIZE_SPEECH" /></intent>
  </queries>
  ```
- 设备上确实没有任何识别器（AOSP 无 GMS、被精简 ROM、识别器被禁用）时：
  点麦克风不弹任何界面，页面 toast「当前设备没有可用的语音识别服务」，按钮复位，App 正常运行。
- 想在真机上反向验证降级：临时禁用识别器后再点麦克风，验完记得启用回来：
  ```bash
  adb shell pm disable-user --user 0 com.google.android.googlequicksearchbox
  # 验完恢复
  adb shell pm enable com.google.android.googlequicksearchbox
  ```
- 识别器存在但系统语言/离线包缺失时，由识别器自身报错 → 同样落到上面的 error 回调文案。

#### 6.3.3 实测记录（2026-12-05，Xiaomi 2510DRK44C / Android API 37）

真机只读探测（识别器存在，且 `<queries>` 生效）：

```text
$ adb shell settings get secure voice_recognition_service
com.xiaomi.mibrain.speech/.asr.AsrService
$ adb shell cmd package query-services -a android.speech.RecognitionService
1 services found:  name=com.xiaomi.mibrain.speech.asr.AsrService
$ adb shell cmd package query-activities -a android.speech.action.RECOGNIZE_SPEECH
1 activities found: name=com.xiaomi.mibrain.speech/asr.AsrActivity  (enabled=true exported=true)
```

一次性 smoke APK（**独立 applicationId `com.qidicode.voicesmoke`**，验完已 `adb uninstall`，
全程未触碰手机上已装的正版包）实测桥与回调链路：

```text
chromium: [INFO:CONSOLE:1] "SMOKE_TYPEOF QidiVoice=object start=function startSpeech=function"
chromium: [INFO:CONSOLE:1] "SMOKE_CALL start() ok"
# 系统 ASR（MIUI 浮动窗口 AsrActivity）被拉起：WindowManager ... com.xiaomi.mibrain.speech/.asr.AsrActivity
chromium: [INFO:CONSOLE:1] "SMOKE_RESULT text=null error="语音识别已取消""
$ adb logcat -d | grep -iE "FATAL EXCEPTION|ANR in com.qidicode.voicesmoke"   # 空 → 无崩溃
```

即：桥存在 → `start()` 不抛异常 → 系统识别器被真实拉起 → 无语音输入时识别器返回
`RESULT_CANCELED` → 回调 `__qidiVoiceResult(null, "语音识别已取消")`，中文经
`JSONObject.quote` 转义后完整到达页面，App 不崩溃。

#### 6.3.4 麦克风权限引导（UX-2.1）

规格见 `docs/mobile/ux2-1-voice-permission.md`。目标：缺少麦克风权限时，
用户在 **App 内**就能看到"为什么需要 + 怎么办"，不用自己去系统设置里翻。
非目标：改语音识别逻辑 / 图片 / 后台保活（这三块代码未改动）。

##### 流程

| 步骤 | 触发 | 原生行为 | 页面收到 |
|---|---|---|---|
| 1 | 点麦克风，权限**已授予** | 直接调起系统识别器 | 识别结果（或识别器自身的 error） |
| 2 | 点麦克风，权限**未授予** | App 内 `AlertDialog`：标题「需要麦克风权限」，正文「用于把你说的话转成文字。不会保存或上传录音。」 | 暂时没有（等用户选择） |
| 2a | 弹窗点「允许并继续」 | `ActivityResultContracts.RequestPermission()` 触发系统授权对话框 | 授权后按步骤 1；拒绝后进步骤 3 |
| 2b | 弹窗点「取消」/ 返回键 | 关弹窗，什么都不做 | `__qidiVoiceResult(null, "未授予麦克风权限")` |
| 3 | 系统授权对话框**拒绝** | App 内 `AlertDialog`：标题「麦克风权限未开启」，正文「请在系统设置中允许 QIDI 使用麦克风，然后返回重试。」 | 暂时没有（等用户选择） |
| 3a | 点「去设置」 | 打开 `Settings.ACTION_APPLICATION_DETAILS_SETTINGS`（本 App 详情页） | `__qidiVoiceResult(null, "未授予麦克风权限")` |
| 3b | 点「取消」/ 返回键 | 关弹窗 | `__qidiVoiceResult(null, "未授予麦克风权限")` |
| 4 | 从系统设置返回后再点麦克风 | `startVoiceRecognition()` 每次点击都重新 `checkSelfPermission` | 已授权 → 步骤 1；仍拒绝 → 步骤 2 |

实现要点（`MainActivity.kt`）：

- `ActivityResultContracts.RequestPermission()` 的 launcher 与 `speechLauncher` 一样
  **构造期注册**（`registerForActivityResult` 做字段初始化），必须在 Activity 进入
  STARTED 前完成注册，否则 `IllegalStateException`。
- 两个引导弹窗都是 `androidx.appcompat.app.AlertDialog`（App 内弹窗，非系统 Toast/Dialog），
  文案是 `companion object` 里的常量，与规格 §1 逐字一致。
- **防连点**：`permissionFlowInFlight`（引导弹窗在显示 / 授权对话框在等结果）与
  `voiceInFlight`（识别结果在途）双闸；弹窗对象还被 `permissionDialog` 引用，
  已有弹窗时不会再建第二个。
- **销毁清理**：`onDestroy()` 里 `permissionDialog?.dismiss()` 并清引用，避免窗口泄漏。
- **每次点击恰好一次页面回调**：任何"没真正发起识别"的分支（取消 / 去设置 / 无识别器）
  都立刻回调 error。少了这一步，页面侧 `nativeVoicePending` 会一直为 true、
  麦克风按钮卡在"正在听"，之后点只会提示"正在听…请稍候"。
  因此「去设置」也算一次结束——用户回来**再点一次**即可重新走完整流程。

##### 真机验证步骤（UX-2.1）

```bash
bash tools/deploy/android/build-apk-linux.sh --debug
adb install -r android/dist/qidicode-remote-debug-*.apk
# 确保权限处于"未授予"状态（首次安装天然如此；重复验证时先撤销）
adb shell pm revoke com.qidicode.remote android.permission.RECORD_AUDIO
adb shell dumpsys package com.qidicode.remote | grep -A1 RECORD_AUDIO   # granted=false
adb logcat -c
```

1. **首次点击 → App 内说明弹窗**：连接会话 → 点麦克风 → 应弹「需要麦克风权限」+
   「用于把你说的话转成文字。不会保存或上传录音。」+「允许并继续」/「取消」。
   （应看到**先**是本 App 的弹窗，而不是系统授权框。）
2. **允许 → 系统授权框 → 识别器**：点「允许并继续」→ 系统「允许 QIDI 录制音频吗？」→
   点允许 → 系统识别界面（提示语「请说话…」）被拉起 → 说话 → 文字追加进输入框。
3. **取消不卡 recording**：撤回权限（上面 `pm revoke`）→ 点麦克风 → 弹说明弹窗 → 点「取消」→
   页面 toast「未授予麦克风权限」，麦克风按钮**复位**（不会一直显示录音中），App 不崩溃。
4. **拒绝 → 去设置**：再点麦克风 → 「允许并继续」→ 系统框里点**拒绝** →
   应弹「麦克风权限未开启」+「请在系统设置中允许 QIDI 使用麦克风，然后返回重试。」+
   「去设置」/「取消」。
5. **去设置落到本 App 详情页**：
   ```bash
   adb shell dumpsys activity activities | grep -m1 mResumedActivity
   # 期望是 com.android.settings/.applications.InstalledAppDetails（参数包名 com.qidicode.remote）
   ```
   返回 App 后点麦克风 → 仍拒绝则重新弹说明弹窗（步骤 4）；在设置里打开麦克风后
   点麦克风 → 直接进系统识别器（不再弹任何 App 内弹窗）。
6. **不重复弹窗**：说明弹窗弹出期间连点麦克风按钮 → 只应有一个弹窗（连点被忽略）。
7. **无崩溃 / 无窗口泄漏**：弹窗显示中按返回退出 App，再重开应正常；
   `adb logcat -d | grep -iE "FATAL EXCEPTION|WindowLeaked|ANR in com.qidicode.remote"` 应为空。

> 提示：`adb shell pm revoke` 在某些 ROM 上会把权限记为"拒绝且不再询问"，
> 此时点麦克风会直接进「去设置」分支（步骤 4）——这也正是验证 3a/3b 的快捷方式。

### 6.4 后台连接保活（UX-3，注入名 `QidiBackground`）

规格见 `docs/mobile/ux3-background-service.md`。目标：**App 退到后台后 WebSocket 不掉**，
回到前台无需手动重连。非目标：把 WebSocket 搬到原生层、iOS 后台能力、断线自动换网。

#### 6.4.1 JS 桥契约

```js
window.QidiBackground.start();  // 已连接 / 正在保持会话（onSessionReady 时调）
window.QidiBackground.stop();   // 用户主动断开（onDisconnect 时调）
```

- 桥不存在时页面静默 no-op（旧壳工程 / 浏览器直开场景）。
- **断线/重连期间不调用 `stop()`**：服务保持常驻，页面在后台自己重连。
- 两个方法都幂等、不抛异常：桥只开关前台服务，连接状态始终由页面掌握。

#### 6.4.2 保活原理（`ConnectionService.kt`）

| 手段 | 作用 |
|---|---|
| 前台服务 `foregroundServiceType="dataSync"` | 把应用进程标记为"用户可感知的正在工作"，退后台后不被当成可回收的后台进程；`startForeground` 必须在 5 秒内完成 |
| `PARTIAL_WAKE_LOCK`（tag `qidi:connection`） | 只锁 CPU、不亮屏：屏幕熄灭/CPU 浅睡时，页面心跳与重连计时器仍能按时触发 |
| `START_NOT_STICKY` | 进程被系统杀死后**不**自动重建服务——否则会出现"通知写着已连接、实际没有连接"的假状态 |
| `onPause` 不再调 `webView.onPause()` | 原实现会暂停页面 JS（心跳/重连计时器挂起），是"退后台即断连"的直接原因；`onResume` 仍保留 `webView.onResume()` |

`exported="false"`：服务只由本应用启动，外部应用不能拉起。
`onDestroy` 释放 WakeLock 并 `stopForeground(STOP_FOREGROUND_REMOVE)` 撤通知；
`startForeground` 失败（ROM 限制/权限被收回）时服务自行退出，**不崩溃、不残留持锁**。

#### 6.4.3 常驻通知

- 渠道 id：`qidi_connection`（渠道名「连接保活」，重要性 `IMPORTANCE_LOW`：
  无声音、无横幅、不显示时间、无角标）。
- 标题「QIDI 已连接」，正文「手机端正在保持与电脑会话的连接」，点击回到 App
  （`PendingIntent` 打开 `MainActivity`，已在栈里则复用实例）。
- 小图标复用现有单色 vector `@drawable/ic_launcher_foreground`，**不新增图片资源**。
- **不申请 `POST_NOTIFICATIONS`**：前台服务通知无需运行时授权。用户若在系统设置里
  隐藏/关闭该渠道，通知栏看不到条目，但**服务与进程照常运行**（保活不受影响）。

#### 6.4.4 停止方式

| 操作 | 结果 |
|---|---|
| 页面调 `window.QidiBackground.stop()`（用户主动断开） | `stopService` → 服务 `onDestroy` → WakeLock 释放 + 通知消失 |
| App 里再按一次返回键退出（`onDestroy`） | MainActivity 先 `stopService` 再销毁 WebView |
| 系统设置里「强行停止」/ 手动结束应用 | 进程与通知一起消失（`START_NOT_STICKY` 不会复活） |
| 只是按 Home / 切到别的 App | **不停止**——这正是保活的场景 |

> 说明：Activity 因配置变更（旋转/深色模式切换）走 `onDestroy` 时会一并停服务，
> 重建后页面重新加载、按既有逻辑重建会话，届时 `onSessionReady` 会再次 `start()`。
> 想避免这种重建开销，可在 Manifest 里给 `MainActivity` 加 `configChanges`（本次未改）。

#### 6.4.5 真机验证步骤

```bash
bash tools/deploy/android/build-apk-linux.sh --debug
adb install -r android/dist/qidicode-remote-debug-*.apk
adb logcat -c
```

1. **桥存在**：连接成功后页面控制台（`adb logcat -s chromium | grep CONSOLE`）确认
   ```js
   typeof window.QidiBackground          // "object"
   typeof window.QidiBackground.start    // "function"
   typeof window.QidiBackground.stop     // "function"
   ```
2. **服务在跑**：
   ```bash
   adb shell dumpsys activity services com.qidicode.remote | grep -A5 ConnectionService
   # 期望看到 isForeground=true / foregroundServiceType=0x1 (dataSync) / 通知 id=1
   ```
3. **通知在栏**：
   ```bash
   adb shell dumpsys notification --noredact | grep -A3 qidi_connection
   # 期望出现 "QIDI 已连接" / "手机端正在保持与电脑会话的连接"
   ```
4. **WakeLock 已持**：
   ```bash
   adb shell dumpsys power | grep 'qidi:connection'
   # 期望出现 PARTIAL_WAKE_LOCK 'qidi:connection' ACQ=-…（未释放）
   ```
5. **后台 60 秒不掉线**：App 停在会话页 → 按 Home → 等 ≥60 秒 →
   ```bash
   adb shell pidof com.qidicode.remote     # 进程仍在
   ```
   回前台：会话应**仍是已连接**状态（不需要点重连、不需要重新扫码）；
   电脑端会话页也不应显示"手机已断开"。
6. **断开即释放**：页面点断开（或 `window.QidiBackground.stop()`）→ 复查
   ```bash
   adb shell dumpsys activity services com.qidicode.remote | grep -c ConnectionService   # 0
   adb shell dumpsys power | grep 'qidi:connection'                                      # 空
   adb shell dumpsys notification --noredact | grep -c qidi_connection                    # 0
   ```
7. **无崩溃**：全流程跑完 `adb logcat -d | grep -i "FATAL EXCEPTION"` 应为空。

#### 6.4.6 已知限制

- **Android 15（API 35）起 `dataSync` 前台服务有 6 小时/天累计上限**：超时后系统回调
  `Service.onTimeout()` 并停止服务（本服务未覆写，超时即静默停止）。长会话跨过该上限后
  需要回前台重新连接——这是系统约束，不是本实现缺陷。
- **电池优化白名单**：部分国产 ROM（MIUI/EMUI/ColorOS 等）会额外杀后台；
  前台服务已大幅降低被清概率，如需极端稳定请在系统设置里把本应用加入
  「电池 → 无限制 / 允许后台活动」。
- **`stop()` 不会触发重连**：桥只关服务，页面仍显示"已连接"时要由页面自己收尾。
- 前台服务是**保活**手段，不能让已断的链路自动恢复：网络切换（WiFi↔蜂窝）后的重连
  仍由页面 WebSocket 逻辑负责。

### 6.5 WebChromeClient：文件选择与录音权限（UX-2.4）

规格见 `docs/mobile/ux2-4-webchrome-file-audio.md`。目标：修复真机「**图片按钮点了没反应**」
与「**发语音提示权限失败**」。

> **根因**：壳工程原先只设了 `WebViewClient`，**没有 `WebChromeClient`**。
> `<input type="file">` 的回调没有任何人接（点了不弹系统选择器）；
> `getUserMedia()` 的权限请求也没人放行（WebView 默认直接拒绝）。

#### 6.5.1 实现（`MainActivity.kt`）

| 回调 | 行为 |
|---|---|
| `onShowFileChooser` | 保存 `ValueCallback<Array<Uri>>` → 启动 `ACTION_GET_CONTENT`（`type="image/*"`、`CATEGORY_OPENABLE`、`EXTRA_ALLOW_MULTIPLE=true`）→ 返回 `true` |
| `onPermissionRequest` | 主线程查 `RECORD_AUDIO`：已授予 → `grant(arrayOf(RESOURCE_AUDIO_CAPTURE))`；否则 `deny()`；只放行音频，其它资源一律拒绝 |

- 文件选择结果经**构造期注册**的 `ActivityResultContracts.StartActivityForResult()` launcher 回投：
  单选取 `data.data`、多选取 `data.clipData`，组装 `Array<Uri>`；
- **取消/异常 → 回调 `null`**（WebView 约定 `null` = 用户没选，页面据此复位附件按钮，不会崩溃）；
- **同一时刻只有一个在途回调**：新的 `onShowFileChooser` 到来先取消旧的，`onDestroy` 再取消一次
  ——否则页面输入框会永远等一个不再到来的结果，表现为「点一次没反应，之后再也点不动」；
- 启动选择器失败（无可用选择器 / 策略禁用）→ 取消回调并返回 `false`，交回 WebView 默认处理。
- 未改动语音识别（`QidiVoice`）、深链接（`qidi://pair`）、后台保活（`QidiBackground`）任何逻辑。

#### 6.5.2 真机验证步骤

```bash
bash tools/deploy/android/build-apk-linux.sh --debug
adb install -r android/dist/qidicode-remote-debug-*.apk
adb logcat -c
```

1. **图片按钮可用**：会话页点图片/附件按钮 → 应弹出**系统文件选择器**
   （只列图片，可多选）。选中 1 张 → 回到 App → 附件缩略图出现。
2. **多选**：选择器里长按/勾选 2 张以上 → 回 App 应全部成为附件（`EXTRA_ALLOW_MULTIPLE` 生效）。
3. **取消不崩**：再点图片按钮 → 选择器里直接返回/取消 → 回到 App 无崩溃、按钮可再次点击
   （这条专测「回调被正确回收」）。
4. **录音权限放行**：首次发语音 → 允许麦克风 → 点麦克风按住说话 → 出现 recording 条，
   不再提示权限失败。
5. **未授权时被拒**（不崩溃）：
   ```bash
   adb shell pm revoke com.qidicode.remote android.permission.RECORD_AUDIO
   ```
   再点麦克风 → 走 UX-2.1 引导弹窗（§6.3.4），不是网页层面的权限报错。
6. **无崩溃/无窗口泄漏**：
   ```bash
   adb logcat -d | grep -iE "FATAL EXCEPTION|WindowLeaked|ANR in com.qidicode.remote"   # 应为空
   ```
7. 纯壳侧排查（不看页面代码）：
   ```bash
   # 选择器是否真的被拉起（期望看到系统 DocumentsUI / 选择器 Activity 成为前台）
   adb shell dumpsys activity activities | grep -m1 mResumedActivity
   ```

#### 6.5.3 已知限制

- **只挑图片**（`type="image/*"`）：这是页面图片按钮的用途；要支持任意文件需改 MIME 与页面侧契约。
- **网页录音仅限音频**：`getUserMedia({video:true})` 会被 deny（`RESOURCE_VIDEO_CAPTURE` 不放行）。
- **App 未持有 `RECORD_AUDIO` 时网页一定被拒**：壳不会替用户假 grant；先按 §6.3.4 授权。
- 选择器由系统实现（不同 ROM 界面差异大）：`ACTION_GET_CONTENT` 无选择器时回落到
  WebView 默认处理（`onShowFileChooser` 返回 `false`），此时页面可能仍无反应——属 ROM 缺失选择器的情形。


## 7. 深链接 `qidi://pair`：二维码直达 App（I4-A4）

电脑端启动脚本生成的二维码内容就是一条深链接（不再需要手填三项）：

```text
qidi://pair#u=ws%3A%2F%2F192.0.2.10%3A2419%2Fws&p=<pairCode>&c=<urlencoded-cwd>&go=1
```

| 参数 | 含义 |
|---|---|
| `u` | WebSocket 地址（`ws://<lan>:2419/ws`，percent 编码） |
| `p` | 一次性配对码（App 用 `/pair` 兑换设备令牌，不落明文） |
| `c` | 项目路径（percent 编码，如 `%2Fhome%2Fme%2Fproj`） |
| `go=1` | 兑换成功后自动连接（扫码即连，零操作） |

### 7.1 原生层怎么处理（只搬运，不解码）

- `AndroidManifest.xml`：`MainActivity` 增加 `ACTION_VIEW` + `DEFAULT` + `BROWSABLE`
  + `<data android:scheme="qidi" android:host="pair" />`；Activity 设
  `launchMode="singleTop"`，已在前台时复用实例（走 `onNewIntent`，不叠新 Activity）。
- `MainActivity`：`onCreate` / `onNewIntent` 读 `intent.dataString`，若以 `qidi://pair` 开头：
  - 取 `#` 之后的**原始** fragment（保留 `%3A`、`%2F` 等编码，**不 decode、不 re-encode**）
    → `loadUrl("…/index.html#" + 原始载荷)`；
  - 无 `#` 但有 `?` → 取 `?` 之后的 query 整体作为 hash 载荷（对页面与 fragment 等价）；
  - 既无 `#` 也无 `?`、或载荷为空 → 按无深链接处理，只加载 `index.html`；
  - 无深链接时的行为与旧版完全一致：`loadUrl(INDEX_URL)`。
- 页面侧 `mobile/app.js` 的 `parseDeepLink()` 读 `location.hash`（回退 `location.search`）
  解析参数，随后清掉 hash 里的配对码；**`qidi://` 永不进入 WebView**，只由原生层转成 hash。
- 原生层**不打印任何含完整 URL / 配对码的日志**（一次性码只在 URL 与页面内流转）。
- ⚠️ **实测坑（已在代码里绕开）**：WebView 把「只有 fragment 不同」的 `loadUrl` 当**同文档导航**，
  文档不会重载 → 页面 `init()` / `parseDeepLink()` 不会再跑，前台扫码会"看起来没反应"。
  因此 `onNewIntent` 走**两段式加载**：先 `loadUrl("about:blank")` 换掉当前文档，
  在 `onPageFinished` 里再加载 `index.html#<新载荷>`，确保页面重新解析 hash。
  （只在 App 已在前台、由 `onNewIntent` 复用实例时遇到；冷启动不受影响。）

### 7.2 扫码流程（真机）

1. 电脑：`bash mobile/start-server.sh`（或 `tools/deploy/linux/install.sh`）→ 终端打印
   `qidi://pair#…` 链接与 `qidi-*.png` 二维码（另有浏览器兜底地址 `http://<lan>:8419/`）。
2. 手机：系统相机 / 扫码应用识别二维码 → 系统弹「用 QIDI 打开」→ 允许。
   App 未安装时该二维码无法处理，请先装 APK（见 §5）。
3. App 启动 → 连接页自动预填服务器地址与项目路径 → 兑换配对码 → 自动连接。
4. 想省掉每次的选择弹窗：在弹窗里勾选「总是用此应用打开」。

### 7.3 命令行验证（无需二维码）

```bash
# 冷启动（App 未运行），等同于扫码
adb shell "am start -a android.intent.action.VIEW \
  -d 'qidi://pair#u=ws%3A%2F%2F192.0.2.10%3A2419%2Fws&p=ABCD1234&c=%2Fhome%2Fme%2Fproj&go=1' \
  com.qidicode.remote"

# 已在前台：应走 onNewIntent 重新加载带 hash 的页面（不新开 Activity 实例）
adb shell "am start -a android.intent.action.VIEW \
  -d 'qidi://pair#u=ws%3A%2F%2F192.0.2.10%3A2419%2Fws&p=EFGH5678&c=%2Fhome%2Fme%2Fproj&go=1' \
  com.qidicode.remote"

# 只带 query 的容错形态（等价于 #u=…&p=…）
adb shell "am start -a android.intent.action.VIEW \
  -d 'qidi://pair?u=ws%3A%2F%2F10.0.0.2%3A2419%2Fws&p=TESTTEST&c=%2Ftmp&go=1' \
  com.qidicode.remote"

# 确认只存在一个 MainActivity 实例（singleTop 生效）；instances 数应保持 1
adb shell dumpsys activity activities | grep -i -A2 qidicode.remote

# 确认系统把 qidi://pair 解析到本 App
adb shell "cmd package query-activities -a android.intent.action.VIEW -d 'qidi://pair#u=x'"

# 反例：host 不匹配，不应唤起
adb shell "am start -a android.intent.action.VIEW -d 'qidi://other#u=x'"
```

注意事项：

- 命令整体用双引号包住、URL 用单引号包住：`#` 之后若有空格会被设备端 shell 当注释，
  `&` 不引用会被当后台作业运算符截断——**别让设备端 shell 看到裸 `&`**。
- URL 里的 `%3A` / `%2F` 必须原样保留；手动解码会改变页面解析结果。
- 原生层日志（`adb logcat`）不应出现配对码或完整深链接；如需排查，只看是否加载了
  `index.html#…`，不要贴出 hash 内容。

---

## 8. 已知限制

- **release 只支持 `wss://`**：release 禁止明文流量与混合内容，连接局域网
  `ws://` 请在 debug 包上调试。
- **debug 签名不可分发**：debug 包使用 Android 默认 debug 证书，不能用于上架或公开分发。
- **系统版本**：最低 Android 7.0（minSdk 24）。
- **语音输入依赖系统识别器**：壳工程不自带 ASR（不新增依赖）；设备无识别器 / 被禁用时
  按 §6.3.2 优雅降级（页面 toast，不崩溃）。麦克风权限（`RECORD_AUDIO`）由本应用持有，
  点击麦克风时才申请（UX-2.1，见 §6.3.4）；壳工程本身不录音，录音仍由系统识别器完成。
- **拒绝麦克风权限后只能去系统设置开启**：Android 的运行时权限被拒过一次后，
  再次 `requestPermission()` 系统会直接静默返回拒绝（不弹框）。这是平台约束，
  所以被拒后改弹「去设置」引导，用户从设置返回后**下次点击**才重新检查（见 §6.3.4）。
- **网页录音只放行音频**：`onPermissionRequest` 仅 grant `RESOURCE_AUDIO_CAPTURE`，
  且前提是本应用已持有 `RECORD_AUDIO`；摄像头等其它资源一律 deny（见 §6.5）。
- **文件选择只挑图片**：`onShowFileChooser` 用 `type="image/*"` + 多选（见 §6.5）；
  选择结果为空/取消时回调 `null`，页面按钮会自动复位。
- **后台保活受系统约束**：Android 15 起 `dataSync` 前台服务有 6 小时/天累计上限；
  部分国产 ROM 仍需手动加入「电池 → 无限制」白名单；保活只让连接**不被冻结**，
  不会替页面恢复已断的链路（详见 §6.4.6）。
- **不产出 SBOM / provenance 证明**（明示非目标）：可追溯性由 `BUILDINFO.txt`
  （commit / 版本 / 构建时间 / APK SHA-256 / 签名证书 SHA-256）承担。
- **`output-metadata.json` 保持 AGP 原样**，不加自定义字段。
- **原生层不写日志，但 WebView 控制台不由壳控制**：页面自己在 `console`/混合内容警告里
  可能带出当前 URL（含一次性配对码），会出现在 `adb logcat` 的 `chromium: [INFO:CONSOLE]` 行。
  排查问题请勿整段贴出 logcat；`logcat` 里的 `adbd`/`AppStartScenario` 行同样含原始深链接。

---

## 9. 目录结构

```
android/
├── gradlew / gradlew.bat         # Gradle wrapper 脚本（已入库）
├── gradle/wrapper/               # wrapper jar + properties（Gradle 8.10.2）
├── settings.gradle.kts           # 单模块 :app
├── build.gradle.kts              # 插件版本（AGP 8.7.3 / Kotlin 2.0.21）
├── gradle.properties             # jvmargs / AndroidX 开关
├── dist/                         # 构建入口脚本产物（APK/SHA256SUMS/BUILDINFO，已 gitignore）
└── app/
    ├── build.gradle.kts          # 版本号、签名（环境变量）、assets 引用 ../mobile
    ├── proguard-rules.pro
    └── src/
        ├── main/
        │   ├── AndroidManifest.xml            # cleartext=false + networkSecurityConfig
        │   ├── java/com/qidicode/remote/MainActivity.kt      # WebView 壳 + WebChromeClient（文件选择/录音权限）+ JS 桥
        │   ├── java/com/qidicode/remote/ConnectionService.kt # UX-3 保活前台服务（dataSync + WakeLock）
        │   ├── java/com/qidicode/remote/SecureStore.kt
        │   └── res/xml/network_security_config.xml   # release：禁明文
        └── debug/
            ├── AndroidManifest.xml            # cleartext=true（tools:replace 覆盖）
            └── res/xml/network_security_config.xml   # debug：允许明文
```

## 10. 不入库的内容

以下路径已被根 `.gitignore` 忽略，**不要**提交：

- `android/local.properties`（本机 SDK 路径）
- `android/**/*.jks`、`android/**/*.keystore`、`android/app/src/**/keystore*`（签名材料）
- `android/.qidi-signing/`（本地签名工作目录）
- `android/dist/`（构建产物：APK 与校验/追溯文件，由脚本生成并随 GitHub Release 分发）

构建入口脚本本身位于仓库的 `tools/deploy/android/build-apk-linux.sh`（唯一源，
`android/` 下不会再有 `build.sh`）。