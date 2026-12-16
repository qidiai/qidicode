# I4-A4 — 二维码直接唤起 App

- 日期：2026-12-02
- 状态：Implemented（Android 深链接/脚本/验收已完成并通过集成验收）
- 目标：二维码/深链接改为 `qidi://pair#...`，Android 注册 scheme，扫码直接打开已安装的 QIDI App，不再需要手动填三项。
- 非目标：App 内相机扫码（系统相机已足够）、iOS Universal Links、二维码图片美化。

## 1. 冻结契约

### 1.1 深链接

唯一推荐二维码：

```text
qidi://pair#u=ws%3A%2F%2F192.0.2.10%3A2419%2Fws&p=<pairCode>&c=<urlencoded-cwd>&go=1
```

- `u`：WebSocket URL
- `p`：一次性配对码
- `c`：项目路径
- `go=1`：自动兑换并连接
- 不再生成 `&k=`
- 浏览器兜底页面仍可打印：`http://<lan>:8419/`（不带密钥/配对码）

### 1.2 Android 行为

1. `AndroidManifest.xml` 在 MainActivity 增加：

```xml
<intent-filter>
    <action android:name="android.intent.action.VIEW" />
    <category android:name="android.intent.category.DEFAULT" />
    <category android:name="android.intent.category.BROWSABLE" />
    <data android:scheme="qidi" android:host="pair" />
</intent-filter>
```

2. `MainActivity`：
   - `onCreate` 读取 `intent.data`；若 scheme=`qidi`，取 fragment/query，拼成
     `INDEX_URL + "#" + fragment` 后 `loadUrl`。
   - `onNewIntent` 同样处理，并 `setIntent(intent)`；已在前台时重新加载带 hash 的页面。
   - 无深链接时保持 `loadUrl(INDEX_URL)`。
   - fragment 优先；若只有 query，则把 query 转成 hash 参数再拼。
   - 不记录完整 URL（含 pairing code）到日志。
3. 现有 `parseDeepLink` 读取 `location.hash`，无需改动；`qidi://` 不进入 WebView，只由原生层转成 hash。

### 1.3 脚本行为

- `mobile/start-server.sh`、`start-server.ps1`
- `tools/deploy/linux/install.sh`、`rotate-secret.sh`

全部把二维码/深链接变量改为：

```text
qidi://pair#u=...&p=...&c=...&go=1
```

- `--link-only` / install / rotate 输出同一 scheme。
- 仍打印浏览器兜底 `http://<lan>:8419/`（无密钥）。
- 不得输出 `&k=`、`server-key=`。
- `make-qr.mjs` 入参协议不变（接收完整链接）。

### 1.4 版本

本轮最终 APK 使用：

- `QIDI_ANDROID_VERSION_CODE=4`
- `QIDI_ANDROID_VERSION_NAME=0.3.1`

## 2. 改动范围

### Android

- `android/app/src/main/java/com/qidicode/remote/MainActivity.kt`
- `android/app/src/main/AndroidManifest.xml`
- `android/README.md`

### Scripts

- `mobile/start-server.sh`
- `mobile/start-server.ps1`
- `mobile/README.md`
- `tools/deploy/linux/install.sh`
- `tools/deploy/linux/rotate-secret.sh`
- `tools/deploy/linux/README.md`

### Acceptance

- `tools/acceptance/pairing_link_accept.sh`：新增断言输出含 `qidi://pair#`，且不含 `&k=`/`server-key=`。

三组文件零重叠。

## 3. 验收标准

### Android

- [ ] `assembleDebug` 成功。
- [ ] Manifest 含 `qidi` scheme + `pair` host。
- [ ] `adb shell am start -a android.intent.action.VIEW -d 'qidi://pair#u=...&p=...&c=...&go=1' com.qidicode.remote` 打开 App。
- [ ] 前台收到 `onNewIntent` 后重新加载并解析 hash。
- [ ] 日志无完整 pairing URL。

### Scripts

- [ ] 四个脚本生成的链接均以 `qidi://pair#` 开头。
- [ ] 输出含 `p=`、`go=1`，不含 `&k=`/`server-key=`。
- [ ] 浏览器兜底 URL 仍打印。
- [ ] `bash -n` 全部通过。
- [ ] `pairing_link_accept.sh` 更新后 PASS。

### 最终 APK

- [ ] `assembleDebug` 生成的 APK versionCode=4、versionName=0.3.1。
- [ ] `adb install -r` 成功（同 debug 签名）。
- [ ] 实际扫码/`am start` 能进入 App 并发起配对。

## 4. 共同约束

- 不新增 Android 依赖。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
