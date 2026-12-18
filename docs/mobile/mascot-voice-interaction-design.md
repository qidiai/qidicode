# QIDI 形象动画与实时语音交互 — 技术方案

- 日期：2026-12-18
- 状态：Draft（技术方案，未冻结接口）
- 参考产品：塔塔 Ai（tatai.app）—— 水獭形象 + 状态动画 + Realtime Voice 的 Codex 桌面工作台
- 目标：为 QIDI Mobile（PWA / Android WebView）增加“有生命感的 AI 形象”和“像通话一样”的语音交互，复用现有 ACP 事件流与 Voice-1 音频链路，不破坏既有协议与离线契约。
- 非目标：不做云端语音转写服务；不把 API Key 放到手机端；不在 TUI（字符界面）里渲染图形形象；不引入重型前端框架。

---

## 1. 设计原则

1. **协议零侵入**：形象状态完全由客户端消费现成的 ACP 通知推导，Core / `qidi agent serve` 不为动画新增字段。
2. **分层解耦**：形象渲染层只吃“状态”；状态由纯函数 reducer 从协议事件 + 本地语音状态算出，可单测。
3. **语音是输入/输出模态，不改变会话语义**：语音最终产出的仍是 `session/prompt` 文本或 `x.ai/interject` 纠偏；任务会话与语音会话互相独立。
4. **本地优先**：形象资源随应用包/Service Worker 离线可用；密钥、转写、TTS 都留在电脑端（`qidi agent serve`）。
5. **可降级**：任何动画/实时语音能力不可用时，界面退回现有按钮与文字交互，不阻塞主流程。

---

## 2. 总体架构

```text
┌──────────────────────────── QIDI Mobile (PWA / Android WebView) ────────────────────────────┐
│                                                                                             │
│  ACP WS 事件流 ──► app.js 现有分发 (interactionRouter / turn renderer)                       │
│                          │                                                                  │
│                          ▼                                                                  │
│                 lib/qidi-mascot.js  (纯函数状态机 reducer)                                   │
│                          ▲                                                                  │
│  本地语音状态机 ──────────┘                                                                  │
│  (idle/listening/thinking/speaking)                                                         │
│                          │                                                                  │
│                          ▼                                                                  │
│           views/mascot renderer (DOM + CSS/WAAPI)  ◄── 皮肤包 (manifest + 资源)              │
│                                                                                             │
│  麦克风 ──► 音频采集 (WebAudio/MediaRecorder) ──► WSS 二进制帧 ──► 扬声器 ◄── TTS PCM/Opus  │
│                                                                                             │
└──────────────────────────────────────────┬──────────────────────────────────────────────────┘
                                           │  WSS（设备令牌鉴权）
                                           ▼
┌──────────────────────────── 电脑端 qidi agent serve ───────────────────────────────────────┐
│  语音网关 (新增可选模块)：VAD / 流式 ASR（现有 Whisper sidecar）/ TTS / 打断(barge-in)      │
│  ──► 文本注入 session/prompt 或 x.ai/interject                                             │
│  ──► 读取现有 turn/tool/permission 事件回传给手机（驱动形象状态）                           │
└────────────────────────────────────────────────────────────────────────────────────────────┘
```

三个阶段互不依赖，可分批上线：

| 阶段 | 内容 | 是否改服务端 |
|---|---|---|
| P1 | 状态机 + 形象动画（纯前端） | 否 |
| P2 | 现有 Voice-1 接入形象状态 + 回复 TTS（可选） | 少量（TTS 出口） |
| P3 | 实时通话（流式 ASR/TTS、打断、全双工） | 是（新增语音网关） |

---

## 3. P1：状态驱动的形象动画

### 3.1 状态模型

形象状态由 reducer 统一产出，渲染层只读 `state`（唯一数据源，避免多处 `classList` 打架）。

**状态枚举（一期）**

| 状态 | 触发来源（现有 ACP / 本地事件） | 动画语义 |
|---|---|---|
| `idle` | 无运行中 turn | 呼吸/眨眼 |
| `connecting` | WS 建连、`session/load` 中 | 张望、加载环 |
| `thinking` | `turn_started` 后、首个工具/文本到达前 | 思考（头顶气泡） |
| `working` | `tool_started` / `tool_call_update` in_progress | 忙碌（敲键盘/搬运） |
| `waiting` | `permission_requested`、计划审批、`ask_user_question` | 举牌等待用户 |
| `listening` | 本地语音录音/识别中（Voice-1 按住或实时通道） | 耳朵/麦克风波纹 |
| `speaking` | TTS 播放中（P2/P3） | 说话口型 |
| `error` | `turn_completed` 失败、连接断开、工具失败 | 委屈/故障提示 |
| `done` | `turn_completed` 成功（短暂停留后回 `idle`） | 比心/点头 |

**优先级**（高 → 低）：`listening` / `speaking`（本地语音模态）> `waiting` > `working` > `thinking` > `connecting` > `error` > `done` > `idle`。
若任务在 `working` 而用户同时按住语音按钮：展示 `listening`，松开后回到之前任务态（reducer 用栈保存 base 状态）。

**落位**：新增 `mobile/lib/qidi-mascot.js`（纯函数、无 DOM），导出：

```js
createMascotMachine() -> machine
reduce(machine, event) -> { state, prev, reason, transientUntil? }
```

事件源直接复用 `app.js` 已有入口：`turn_started`、`tool_started`、`tool_call_update`、`permission_requested` / `permission_resolved`、`turn_completed`、WS 连接状态、以及语音按钮的 press/release。

### 3.2 渲染层

- **单容器**：`<div id="mascot" data-state="idle" data-mood="normal">`，内部 SVG 分层（身体 / 眼睛 / 道具 / 气泡），CSS 变量控制主题色。
- **动画实现**：优先 CSS keyframes + Web Animations API；每个状态一段声明式动画，不常驻 `requestAnimationFrame` 循环（idle 用轻量 CSS 动画，零 JS 开销）。
- **降级**：
  - `prefers-reduced-motion: reduce` → 仅切换静态表情帧，不做位移/缩放动画；
  - 页面不可见（`visibilitychange` / 后台服务保活场景）暂停动画；
  - 低端机/无资源时退化为单个静态 SVG + 状态文案。
- **不遮挡内容**：形象放在空白态（欢迎页）、顶栏小头像或可折叠悬浮角；设置里可关闭（`mascot_enabled`，本地存储）。
- **交互**：点一下形象可切换表情 / 展示当前状态提示（如“等待你确认权限”），不作唯一操作入口。

### 3.3 皮肤系统（P1 只做内置 + 本地切换）

- 资源目录：`mobile/assets/mascot/<skin>/`，含 `manifest.json`：

```json
{
  "id": "default",
  "name": "默认水獭",
  "version": 1,
  "palette": { "primary": "#f97316", "bg": "#fff7ed" },
  "states": {
    "idle": "idle.svg",
    "thinking": "thinking.svg",
    "working": "working.svg",
    "waiting": "waiting.svg",
    "listening": "listening.svg",
    "speaking": "speaking.svg",
    "error": "error.svg",
    "done": "done.svg"
  }
}
```

- 一期使用 SVG（每状态一个轻量文件，可复用一个 SVG 的不同图层/Timeline）；若后续引入 Lottie/WebM，保持 `manifest.json` 契约不变，并对单皮肤设体积预算（≤ 300KB gzip）。
- 皮肤只影响客户端外观，不写入仓库配置，不在多端同步；切换状态存 localStorage（与 `LS.` 现有前缀一致）。
- 服务端**不需要**感知皮肤；`mobile/` 的离线契约（PWA）只需把内置皮肤加入 Service Worker precache。

---

## 4. P2：现有语音接入 + 回复朗读

复用 Voice-1 已落地的能力（`docs/mobile/voice1-wechat-audio.md`）：

- **状态接入**：`beginVoiceRecording` / `stopVoiceRecording` / `startWebSpeechVoice` 的起止处 dispatch `voice_press` / `voice_release`，reducer 产出 `listening`，松手回到任务态。
- **播放语音消息**：已有音频气泡 `<audio>` 播放，播放期间置 `speaking`（基于 `audio.onplay/onended`），多气泡播放用单实例管理。
- **可选增强（TTS）**：
  - 电脑端 `qidi agent serve` 增加可选 HTTP/WSS 出口 `POST /voice/tts`（本地引擎如 Piper / edge-tts 等可选后端，默认关闭）；
  - 手机端仅在有开关且服务端声明能力时显示“朗读回复”按钮；文本不落第三方；
  - 若不做 TTS，`speaking` 状态仅由音频气泡播放驱动，零服务端改动。

---

## 5. P3：实时语音通道（像通话一样）

目标：按住/点按进入通话，说话中可打断 AI，回复以语音播放，任务仍走现有会话。

### 5.1 交互形态

- 通话按钮：进入后麦克风常开（有明确红点/波形），首次需麦克风权限（走 UX-2.1 权限引导）；
- 用户说话结束（VAD 静音判定或松手）→ 文本作为 `session/prompt`；若当前有运行中 turn，则走 `x.ai/interject`（与 I1c 一致）；
- 模型回复流式到达 → TTS 播放；用户再次说话立即打断播放并发纠偏；点击静音/挂断结束。
- 电话态与任务态解耦：通话面板是独立浮层，不改变主转写；断线自动回落到现有文字/语音条。

### 5.2 传输与协议（新增、可选能力）

- 复用现有 `agent serve` 的 WS 端口与设备令牌鉴权；通过 `initialize._meta.qidiMobile.capabilities.realtimeVoice = true` 做能力协商（与 I1d 同一 gating 思路；旧客户端/未声明者不接收相关事件）。
- 音频帧：WebSocket 二进制帧，Opus 16kHz 单声道，20ms 一帧；控制消息用 JSON 文本帧：

```json
{ "type": "voice.start", "sessionId": "…", "format": "opus/16k", "mode": "ptt|call" }
{ "type": "voice.stop" }
{ "type": "voice.interrupt" }
{ "type": "voice.settings", "tts": { "enabled": true, "voice": "default" } }
```

- 服务端回传：
  - `voice.partial`（流式转写片段，仅用于通话浮层显示，不入会话转写）
  - `voice.final`（定稿文本，随后由服务端按会话状态走 prompt/interject）
  - `voice.tts_audio`（二进制帧，PCM/Opus，客户端播放器解码）
  - `voice.state`（`listening|thinking|speaking|idle`，与形象状态互补，断线可重同步）
- 现有 `agent serve` 的背压与慢客户端驱逐（T2b1）直接覆盖音频流；单连接并发话筒数上限 1，超出返回 `voice.busy`。

### 5.3 服务端语音网关（新模块，默认关闭）

- 位置：`crates/codegen/cf-shell/src/agent/` 下新增 `voice_gateway.rs`（或独立 crate），在 `serve` 内按配置开关装配。
- 组件：
  1. **VAD**：轻量能量/WebRTC VAD 判定语音起止；
  2. **流式 ASR**：一期复用现有 Whisper sidecar（`deploy/whisper/transcribe_service.py`）做分段转写，后续可换流式引擎；不可用时整段录音回退到现有 Whisper 流程；
  3. **TTS**：本地可选后端；无后端时只回文本，前端不进入 `speaking`；
  4. **打断**：收到 `voice.interrupt` 或 VAD 检测到用户开口 → 取消当前 TTS 流并通知会话 `interject`/停止播报。
- **资源与安全**：音频缓冲区有界（例如 60s）；不落盘（调试模式除外）；密钥与模型都在电脑端；通话权限沿用 `agent serve` 的设备令牌与项目信任状态。

### 5.4 延迟预算与验收指标

| 指标 | 目标 |
|---|---|
| 松手到文本进入会话（PTT） | ≤ 1.0s（WLAN 局域网） |
| 首段语音回复开始播放 | ≤ 1.5s（TTS 开启时） |
| 打断响应（停止播放 + 纠偏发出） | ≤ 300ms |
| 单小时通话流量 | ≤ 100MB（Opus 16k 双向） |
| 形象状态与事件一致性 | 事件到达后 ≤ 100ms 切换 |

---

## 6. 改动文件清单（预估）

| 阶段 | 文件 | 作用 |
|---|---|---|
| P1 | `mobile/lib/qidi-mascot.js` | 状态机 reducer（纯函数）+ 极薄 DOM 渲染器（**已实现**） |
| P1 | `mobile/mascot.css` | 默认形象动画与主题变量（**已实现**；动态加载，不随首屏引入） |
| P1 | `mobile/index.html` / `mobile/app.js` | 菜单开关、动态加载/卸载、事件接入（**已实现**；默认关闭） |
| P1 | `mobile/test/mascot.test.js` | 状态迁移、优先级、瞬态回落、挂载/卸载单测（node，现有测试风格） |
| P2 | `mobile/app.js` | 语音起止/音频播放 → reducer |
| P2（可选） | `crates/.../voice_gateway.rs`、`serve` 装配 | 本地 TTS 出口 |
| P3 | `mobile/lib/qidi-realtime-voice.js` | 采集/播放/通话控制客户端 |
| P3 | `crates/.../agent/voice_gateway.rs` | VAD/ASR/TTS/打断 网关 |
| P3 | `docs/mobile/` 规格文档 | 冻结协议后再写实现 |

---

## 7. 风险与对策

1. **动画吃性能/耗电**（移动端 WebView）：CSS-only 动画 + 页面隐藏暂停 + 低端机降级静态图；设定帧率上限（≤ 30fps）。
2. **状态打架**（任务态 vs 语音态）：reducer 单源 + 优先级 + 基态栈；所有状态切换只经 `reduce()`。
3. **TTS 音质与语言**：默认关闭、可选后端；无后端不假装“会说话”（诚实降级）。
4. **回声/打断误触发**：通话模式要求耳机或启用回声消除（`getUserMedia` 的 `echoCancellation: true`）；VAD 阈值可调。
5. **隐私**：不默认上传音频、不落盘；麦克风开启必须有可见指示；沿用项目现有设备令牌鉴权。
6. **协议膨胀**：语音能力全部放在可选扩展与能力协商后，旧客户端/旧服务端互不感知、不破坏现有契约。

---

## 7.1 P1 实现记录（2026-12-18）

按“可选择性加载”落地，与方案正文的差异：

- **加载方式**：`index.html` 不新增任何静态 `<script>`/`<link>`（既有脚本顺序契约不变）。默认关闭；会话列表菜单「AI 形象：关/开」写入 `localStorage["qidiPhone.mascot"]`，开启后才动态插入 `mascot.css` 与 `lib/qidi-mascot.js`，并挂载到 `#view-chat`；脚本加载失败回滚为关闭并 toast 提示；关闭时卸载并移除节点。
- **默认皮肤**：P1 采用模块内联 SVG（水獭形象）+ CSS 状态动画，未引入 `assets/mascot/<skin>/manifest.json` 皮肤包机制；`manifest` 皮肤系统留待后续需要多皮肤/在线下载时再引入（届时需更新本节）。
- **状态事件映射**：`turn_started` → 思考中；`tool_call` / `tool_call_update` → 工作中；`tool_call_update completed/failed` → 回思考中；权限/计划/提问排队 → 等你确认；`endTurn(reason, isError)` → 完成/出错/取消；`connection_lost`/`connection_ready` → 出错/恢复；`setVoiceButtonRecording` → 在听；`setAudioPlayState` → 说话中；`clearMessages` → `reset`（避免语音气泡被清掉后卡在说话中）。
- **测试**：`node --test mobile/test/*.test.js` 318 通过（含 10 条 `mascot.test.js` 与 6 条集成测试）。

---

## 8. 建议实施顺序

1. **先做 P1 状态机 + 默认皮肤**（1–2 天，纯前端、可独立验收：事件驱动动画、可关闭、prefers-reduced-motion 通过）；
2. 用 P1 形象状态把现有 Voice-1 录音/播放接上（半天）；
3. 评估是否需要 TTS（决定是否动服务端）；
4. 若确定要做实时通话，先按 I 系列惯例冻结 wire contract（`docs/mobile/…` 规格），再并行实现移动端客户端与服务端语音网关。
