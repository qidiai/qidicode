# UX-2.3 — WebView 内语音引擎授权引导

- 日期：2026-12-05
- 状态：Frozen interface for parallel implementation
- 背景：UX-2.2 原生 AlertDialog 在 MIUI 上 `show()` 成功但不显示；改用 WebView 内底部弹层，确保用户一定能看到。
- 非目标：修改系统语音引擎、绕过授权、更换识别引擎。

## 1. 冻结契约

### 1.1 原生桥

```js
window.QidiVoice.start();          // 入口：检查权限/engine_ready
window.QidiVoice.proceed();        // 用户点“继续语音输入”：直接调起识别器
window.QidiVoice.openSettings();   // 用户点“语音引擎设置”：打开引擎 App 详情
window.QidiVoice.cancelGuide();    // 用户取消引导：复位并回调页面
```

- `start()`：
  - 麦克风未授权 → 沿用 UX-2.1 原生权限说明。
  - 已授权且 `engine_ready=true` → 直接识别。
  - 已授权且 ready=false → `evaluateJavascript("window.__qidiVoiceEngineGuide && window.__qidiVoiceEngineGuide()")`，不弹原生 AlertDialog。
- `proceed()`：清 `engineGuideInFlight`，直接 `launchSpeechRecognizer()`。
- `openSettings()`：清 flag，打开引擎详情页，回调页面 error。
- `cancelGuide()`：清 flag，回调页面 error。
- 识别成功非空文字 → 写 `engine_ready=true`。
- 取消/错误不写 ready。

### 1.2 WebView 弹层

- 新增 `#voice-engine-sheet`（复用 `.sheet/.sheet-backdrop` 结构）：
  - 标题：“首次使用语音输入”
  - 正文：“系统语音引擎可能要求登录或授权。点击继续会打开语音输入；若系统提示需要授权，请允许。”
  - positive：“继续语音输入” → `QidiVoice.proceed()`
  - neutral：“语音引擎设置” → `QidiVoice.openSettings()`
  - negative：“取消” → `QidiVoice.cancelGuide()`
- `window.__qidiVoiceEngineGuide()` 显示弹层；重复调用不叠加。
- 弹层关闭/取消时复位麦克风 recording 状态。
- 所有动态文案 textContent；不用 innerHTML。

## 2. 改动范围

### Android

- `MainActivity.kt`
- `android/README.md`

### Mobile

- `mobile/app.js`
- `mobile/index.html`
- `mobile/style.css`
- `mobile/test/app.integration.test.js`

两组零重叠。

## 3. 验收

- [ ] ready=false 点击麦克风显示 WebView 底部弹层（不是原生 AlertDialog）。
- [ ] “继续语音输入”调起系统识别器。
- [ ] “语音引擎设置”打开引擎 App 详情页。
- [ ] 取消复位麦克风。
- [ ] 识别成功 ready=true，后续直接识别。
- [ ] MIUI 真机可见弹层。
- [ ] 既有 283 条测试零回退，新增 ≥6 条。
