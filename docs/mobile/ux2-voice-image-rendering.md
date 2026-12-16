# UX-2 — 语音、图片、渲染修复与中断提示

- 日期：2026-12-05
- 状态：Implemented（语音/图片/渲染/中断提示已完成并通过真机验证）
- 目标：修复四项真机反馈：
  1. Android 可用的语音输入。
  2. 图片附件发送。
  3. 聊天卡片被压成 2px 横杠。
  4. 输出中断/取消时显示明确原因。
- 非目标：iOS Keychain、图片 OCR、语音流式识别、服务端图片存储改造。

## 1. 冻结契约

### 1.1 渲染修复（Visual）

- `.messages > * { flex-shrink: 0; }`
- `.thought`、`.tool-card`、`.plan-card`、`.subagent-card`、`.row`、`.sys` 均不得被 flex 压缩。
- 折叠 thought/tool card 保持可读高度（summary/head 可见），不能出现 2px 横线。
- 新增附件缩略图/移除按钮样式（`.attachment-strip`、`.attachment-thumb`、`.attachment-remove`）。
- 不修改 `app.js`/测试/Android。

### 1.2 语音输入（Logic + Android）

Android JS 桥契约：

```js
window.QidiVoice.start();                 // 启动系统语音识别
window.__qidiVoiceResult(text, error);    // 原生回调；text 或 error 二选一
```

- MainActivity 用 `RecognizerIntent.ACTION_RECOGNIZE_SPEECH`，语言 `zh-CN`，free-form。
- 无识别器/取消/错误时回调 `error`。
- 不新增依赖；不需要持久化音频。
- Logic `toggleVoiceInput()`：
  - 优先 `window.QidiVoice`：调用 `start()`，按钮进入 recording，等待原生回调。
  - 回调 text 非空：插入输入框（追加，不覆盖已有文字），保持光标在末尾。
  - 回调 error：toast 可读错误并复位。
  - 无桥时保留现有 Web Speech API fallback。
  - 不支持时 toast “当前设备不支持语音输入”。
- 原生回调必须 `webView.post { evaluateJavascript(...) }`，JSON 字符串安全转义。

### 1.3 图片附件（Logic）

- Composer 增加图片附件按钮 + hidden `<input type="file" accept="image/*" multiple>`。
- 限制：最多 4 张、每张原图 ≤ 8MB、合计 ≤ 20MB。
- 读取为 data URL；显示缩略图与移除按钮；发送前可删除。
- 发送 `session/prompt` 时 content：
  ```json
  [
    { "type": "text", "text": "用户文字" },
    { "type": "image", "data": "<base64>", "mimeType": "image/jpeg" }
  ]
  ```
  - 有图片时 text 可为空字符串。
  - 图片按选择顺序排列。
  - base64 不带 `data:...;base64,` 前缀。
- 发送成功后清空附件；失败保留附件与文字。
- 不做客户端压缩（首版控制范围）；超限给出明确错误。
- 所有缩略图 src 来自 FileReader data URL，文件名/描述不进入 innerHTML。

### 1.4 中断/取消提示（Logic）

- `endTurn(reason)` 增加停止原因映射：
  - `end_turn` / 空：不提示
  - `cancelled`：系统消息“回复已取消”
  - `max_tokens`：系统消息“回复达到长度上限，已停止”
  - `refusal`：系统消息“模型拒绝继续”
  - 其它非空：系统消息“回复中断：<reason>”
- `turn_completed.stop_reason` 与 prompt result `stopReason` 双信号幂等：一条回合最多提示一次。
- 工具权限失败导致的 cancelled：额外提示“权限请求失败，回复已取消；允许工具后可重试”。
- 重置回合时清标志；新发送重新武装。
- 不改变现有 idle/composer 行为。

## 2. 改动范围

### Logic

- `mobile/app.js`
- `mobile/index.html`
- `mobile/test/app.integration.test.js`
- 可选新增 `mobile/lib/qidi-attachments.js` + `mobile/test/attachments.test.js`

### Android

- `android/app/src/main/java/com/qidicode/remote/MainActivity.kt`
- `android/app/src/main/AndroidManifest.xml`（仅确认识别器所需权限；如不需要不加）
- `android/README.md`

### Visual

- `mobile/style.css`

三组文件零重叠。

## 3. 验收标准

### Logic

- [ ] 有 `QidiVoice` 时点击麦克风调用 `start()`，回调文字追加到输入框。
- [ ] 语音错误/取消复位按钮并 toast。
- [ ] 无桥且无 Web Speech 时提示不支持。
- [ ] 图片选择生成缩略图；超过 4 张/8MB/20MB 被拒绝并提示。
- [ ] 发送 prompt 的 content 含 text + image blocks，base64 无前缀。
- [ ] 发送成功清附件；失败保留。
- [ ] `cancelled`/`max_tokens`/`refusal`/未知 stop reason 显示对应系统消息。
- [ ] 双停止信号只提示一次。
- [ ] 既有 238 条测试零回退。

### Android

- [ ] `assembleDebug` 成功。
- [ ] Manifest/MainActivity 提供 `QidiVoice.start()` 与 `__qidiVoiceResult`。
- [ ] 无识别器时优雅回调 error，不崩溃。
- [ ] 真机点击麦克风能调起系统语音识别（若设备有识别器）。

### Visual

- [ ] CDP 实测 `.thought`/`.tool-card` 高度 ≥ 30px，不再出现 2px 横线。
- [ ] 长会话滚动正常，卡片不被压缩。
- [ ] 附件缩略图/移除按钮可见、可点。
- [ ] 390×844 无横向溢出。

## 4. 共同约束

- 不新增依赖。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
