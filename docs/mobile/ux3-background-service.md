# UX-3 — 后台连接保活

- 日期：2026-12-05
- 状态：Implemented（后台保活已通过 60 秒真机验证）
- 目标：App 进入后台后 WebSocket 不被系统暂停/回收，回来无需手动重连。
- 非目标：把 WebSocket 搬到原生 Service、iOS 后台能力、断线自动换网。

## 1. 冻结契约

### 1.1 JS 桥

```js
window.QidiBackground.start();  // 已连接/正在保持会话
window.QidiBackground.stop();   // 用户主动断开
```

- Logic 在 `onSessionReady` 调用 `start()`。
- `onDisconnect` 调用 `stop()`。
- 网络断开/重连期间不 stop（前台服务继续保活，便于重连）。
- 桥不存在时 no-op。

### 1.2 Android 前台服务

新增 `ConnectionService`：

- `foregroundServiceType="dataSync"`，`exported="false"`。
- `onStartCommand`：`startForeground` + 获取 `PARTIAL_WAKE_LOCK`。
- `onDestroy`：释放 WakeLock。
- 常驻通知：渠道 `qidi_connection`，标题“QIDI 已连接”，正文“手机端正在保持与电脑会话的连接”，点击打开 MainActivity。
- 小图标使用现有应用图标/单色图标；不新增图片资源。
- `START_NOT_STICKY`（进程被杀死后不虚假恢复“已连接”通知）。

### 1.3 MainActivity 生命周期

- `onCreate` 在 `loadUrl` 前注入 `QidiBackground`。
- `onPause` **不再调用** `webView.onPause()`，避免暂停 JS/重连计时器。
- `onResume` 保留 `webView.onResume()`。
- `onDestroy`：`QidiBackground.stop()`（或直接 `stopService`）后销毁 WebView。
- 不新增 Activity 布局。

### 1.4 权限

- `FOREGROUND_SERVICE`
- `FOREGROUND_SERVICE_DATA_SYNC`（Android 14+）
- `WAKE_LOCK`
- 不申请 `POST_NOTIFICATIONS`（前台服务通知无需运行时授权；系统可能折叠通知栏，但服务仍运行）。

## 2. 改动范围

### Logic

- `mobile/app.js`
- `mobile/test/app.integration.test.js`

### Android

- 新增 `android/app/src/main/java/com/qidicode/remote/ConnectionService.kt`
- `MainActivity.kt`
- `AndroidManifest.xml`
- `android/README.md`

两组文件零重叠。

## 3. 验收标准

### Logic

- [ ] `onSessionReady` 调用 `QidiBackground.start()`。
- [ ] `onDisconnect` 调用 `stop()`。
- [ ] 断线/重连不调用 stop。
- [ ] 桥不存在时不报错。
- [ ] 既有 277 条测试零回退，新增 ≥4 条。

### Android

- [ ] `assembleDebug` / `lintDebug` 通过。
- [ ] Manifest 声明 service + 三条权限。
- [ ] 连接后 `dumpsys activity services` 可见 `ConnectionService`。
- [ ] 通知栏出现“QIDI 已连接”。
- [ ] App 按 Home 后台 60 秒后进程仍存在，WebSocket 不需手动重连。
- [ ] 主动断开后 service 停止、WakeLock 释放。

### 最终

- [ ] APK `versionCode=7`、`versionName=0.3.4`，安装后真机后台保活验证。

## 4. 共同约束

- 不新增依赖。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
