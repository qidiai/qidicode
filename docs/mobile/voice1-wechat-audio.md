# Voice-1 — 微信式语音输入与电脑端转写

> 2026-12-16 统一说明：Core 的手机语音转写不再依赖 `tools/deploy/whisper` HTTP sidecar，
> 改为直接调用 `cf-voice` 本地 STT 引擎（`[voice.local]`，默认 faster-whisper；
> 自动发现 `tools/deploy/whisper/install.sh` 创建的 venv / Hugging Face 模型缓存，
> 自动语言检测）。下文 Workstream A 的 HTTP sidecar 契约仅作为环境安装/遗留参考保留。

- 日期：2026-12-05
- 状态：Implemented（Whisper sidecar/Core/手机/验收已完成并通过真实音频端到端测试）
- 目标：
  1. 手机可选择“转文字”或“发语音”。
  2. “转文字”：手机本地识别后把文本放进输入框，用户确认发送。
  3. “发语音”：按住录音、松开发送音频；电脑端本地 Whisper 转成文本后继续会话。
  4. 语音引擎引导不再反复弹；用户选择继续/设置后即视为已引导。
- 非目标：iOS、云端语音转写、语音消息翻译、噪声抑制。
- 本规格取代 UX-2.2/UX-2.3 的“系统语音引擎授权引导”实现；默认发语音模式不再依赖系统识别器。

## 1. 冻结架构

```text
手机（发语音模式）
  -> MediaRecorder 录音（audio/webm|audio/mp4）
  -> session/prompt content: [{type:"audio", data:base64, mimeType}]
  -> leader / direct serve
  -> QIDI Core 提取 AudioContent
  -> POST http://127.0.0.1:18423/transcribe (raw bytes)
  -> faster-whisper small / CPU int8
  -> transcript 作为 user prompt 继续会话
```

## 2. Workstream A — Whisper sidecar

### 文件

- `tools/deploy/whisper/transcribe_service.py`
- `tools/deploy/whisper/install.sh`
- `tools/deploy/whisper/qidi-whisper.service`
- `tools/deploy/whisper/README.md`

### 契约

- `POST /transcribe`，body 为原始音频字节，`Content-Type` 为 mime。
- 请求上限 25MB；超限 413。
- 响应 200：`{"text":"...","language":"zh","duration":1.23}`。
- 错误 400/500 JSON。
- 模型：`faster-whisper==1.2.1` + `av==15.1.0`，`WhisperModel("small", device="cpu", compute_type="int8")`。
- 下载镜像：`HF_ENDPOINT=https://hf-mirror.com`。
- 监听：`127.0.0.1:18423`。
- systemd user service：`qidi-whisper.service`，`Restart=always`。
- `install.sh` 幂等：创建 `~/.venvs/qidi-whisper`、安装依赖、安装/启动 unit。

### 验收

- [ ] 中文测试音频转写包含“语音输入测试”。
- [ ] `/transcribe` 返回 JSON；空音频返回空 text。
- [ ] 25MB 上限生效。
- [ ] `install.sh` 可重复执行。
- [ ] systemd 服务 active。

## 3. Workstream B — Core 音频管线

### 文件

- `crates/codegen/cf-shell/src/agent/config.rs`（EndpointsConfig 增加 `audio_transcription_url`，默认 `http://127.0.0.1:18423/transcribe`）
- `crates/codegen/cf-shell/src/agent/mvp_agent/acp_agent.rs`（prompt capabilities `.audio(true)`）
- `crates/codegen/cf-shell/src/session/acp_session_impl/turn.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/prompt_build.rs`
- 新增 `crates/codegen/cf-shell/src/session/audio_transcribe.rs`
- 新增/修改对应 Rust 测试

### 行为

1. 从 `prompt_blocks` 提取 `ContentBlock::Audio`。
2. 音频保存到 session assets（复用 image persistence 的安全写文件模式）。
3. 调用 `transcribe_user_audio(original_text, &audios)`：
   - raw bytes POST 到 sidecar，`Content-Type` 使用 audio mime；
   - 120 秒超时；
   - 成功 text 拼 `<voice_transcript>...</voice_transcript>` 到原文本前；原文本为空时只用 transcript；
   - 失败返回 `acp::Error`，不静默丢音频。
4. 多个音频按顺序转写并合并。
5. 图片处理顺序不变；音频在图片之前或之后均可，但不得互相覆盖。
6. 单元测试用 mock HTTP server 覆盖成功、多音频、超时、500、空文本。

### 验收

- [ ] `cargo test -p cf-shell --lib session::audio_transcribe::tests` 通过。
- [ ] ACP initialize 广告 `audio` prompt capability。
- [ ] 音频 + 文本 prompt 能生成带 transcript 的 user message。
- [ ] sidecar 不可用时返回明确错误。

## 4. Workstream C — 手机录音与模式

### 文件

- `mobile/app.js`
- `mobile/index.html`
- `mobile/style.css`
- `mobile/test/app.integration.test.js`
- 可选新增 `mobile/lib/qidi-voice.js` + `mobile/test/voice.test.js`

### 行为

1. 麦克风旁增加模式切换：
   - `转文字`：点击麦克风走现有本地识别，识别文本追加输入框，不自动发送。
   - `发语音`：按住麦克风录音，松开发送；显示录音时长/波形或至少红色 recording 状态。
2. 录音使用 `navigator.mediaDevices.getUserMedia({audio:true})` + `MediaRecorder`：
   - mime 优先 `audio/webm;codecs=opus`，回落 `audio/mp4` / 浏览器默认。
   - 最长 60 秒、25MB；超限取消并提示。
   - pointerup/pointercancel/visibilitychange 正确处理；录音中切模式取消。
3. 发送 `session/prompt` content：
   ```json
   [{ "type": "audio", "data": "<base64>", "mimeType": "audio/webm" }]
   ```
   - 可带同时输入的文本 block。
4. 用户消息中的 `audio` block 渲染语音气泡：播放按钮 + 时长；音频 data 转 Blob URL，页面销毁时 revoke。
5. 语音引擎引导：
   - 仅在“转文字”模式且首次使用时显示。
   - 用户点“继续语音输入”或“语音引擎设置”后写 `engine_ready=true`，不再反复弹。
   - “发语音”模式不依赖系统语音引擎，不弹引导。
6. 麦克风权限沿用 UX-2.1；录音被拒时复位并提示。
7. 所有动态文本 textContent；Blob URL 只用于 audio src。

### 验收

- [ ] 模式切换持久化。
- [ ] 转文字模式识别结果进输入框。
- [ ] 发语音模式按住录音、松开发送 audio block。
- [ ] 录音取消/超时/超限/权限失败不卡 UI。
- [ ] 语音气泡可播放、时长正确。
- [ ] 引擎引导继续/设置后不再重复。
- [ ] 既有 283 条测试零回退，新增 ≥12 条。

## 5. Workstream D — 验收

### 文件

- `tools/acceptance/voice_input_accept.mjs`
- 必要时 `tools/acceptance/lib/acp_client.mjs`

### 行为

- 启动真实 qidi + FakeLeader/真实 sidecar（可选）。
- WS 客户端发送 audio content block，断言 Core 调用 sidecar 并把 transcript 作为 prompt。
- 验证 initialize 广告 audio capability。
- 验证 sidecar 不可用时返回错误、不静默丢弃。
- 保留 WS-01..06。

### 验收

- [ ] `node tools/acceptance/voice_input_accept.mjs` PASS。
- [ ] 真实中文音频端到端转写成功。

## 6. 共同约束

- 不新增 Rust 外部 crate（使用现有 reqwest/tokio）。
- Whisper Python 依赖只装隔离 venv。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
