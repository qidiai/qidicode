# I1a — 手机端协议地基、反向请求路由与 replay 去重

## 背景

手机端目前只有一个约 1100 行的 `app.js`：只处理 `session/request_permission`，忽略其它反向请求；重连时无条件全量 replay 到旧 DOM，存在重复历史风险。Core 的 `eventId` 是进程级全局计数器（`{sessionId}-{counter}`），不同 session 的数字天然不连续，不能用 `last+1` 做缺口判断。

本任务只做协议地基，不实现 Plan/Ask/Steer 的具体 UI，为 I1b/I1c 铺路。

## 改动范围

### 新增

- `mobile/lib/qidi-protocol.js`
- `mobile/lib/qidi-interactions.js`
- `mobile/test/protocol.test.js`
- `mobile/test/interactions.test.js`
- `docs/mobile/i1a-protocol-foundation.md`

### 修改

- `mobile/index.html`
- `mobile/app.js`
- `mobile/README.md`

### 明确不要动

- `android/**`
- `crates/**`
- `deploy/**`
- `.github/workflows/**`
- 任何无关工作区文件

## 功能规格

### 1. 经典脚本模块

保持零框架、零 CDN、零构建，兼容 `file://`、PWA、Android WebView assets：

- `qidi-protocol.js` 暴露 `window.QidiProtocol`。
- `qidi-interactions.js` 暴露 `window.QidiInteractions`。
- `index.html` 按顺序加载两个 lib，再加载 `app.js`。
- 不使用 ES module import，避免 `file://` CORS 问题。

### 2. `QidiProtocol`

至少提供：

- `classifyMessage(msg)`：返回 `request` / `notification` / `response` / `unknown`。
- `normalizeNotification(msg)`：
  - `session/update` → `{ kind: "acp", method: "session/update", params }`
  - `_x.ai/session_notification` → 解包内层 `method/params`
  - `x.ai/session/update`、`x.ai/session/interjection` 等 direct ext → 原样归一化
  - 其它 `_x.ai/*` wrapped ext → 解包
- `normalizeReverseRequest(msg)`：同规则，供反向请求路由使用。
- `extractEventMeta(params)`：读取 `params._meta.eventId` 与 `params._meta.isReplay`。
- `eventSeq(eventId)`：取最后一个 `-` 后的数字；无合法后缀返回 `null`。
- `ReplayDedup`：
  - `accept(eventId, isReplay)` 返回 `{ accept, rebuild, reason }`
  - 无 eventId：接受。
  - 已见 eventId：拒绝重复。
  - 同 session 数字序号小于等于已接受高水位：拒绝乱序旧事件。
  - `isReplay=true` 返回 `rebuild=true`，由调用方决定清空重建。
  - `reset()` 清空状态。
- 明确禁止：用 `eventSeq === lastSeq + 1` 判断缺口；Core 计数器是跨 session 全局的。

### 3. `QidiInteractions`

实现通用路由器：

- `register(method, handler)`。
- `route(rawMsg)`：
  - 先 `normalizeReverseRequest`；
  - 未注册方法返回 `false`，由调用方回 `-32601`；
  - 已注册方法返回 `true`；
  - 提取 `toolCallId` / `tool_call_id` / `toolCall.id`；
  - 同一 toolCallId 重复请求只处理一次。
- `resolve(toolCallId)`：删除 pending，并调用该交互的 `onResolved` 回调。
- `clear()`：断线/重连时清空 pending。
- handler 接收 `{ method, params, raw, toolCallId, onResolved }`。

### 4. app.js 接线

- 用 `QidiProtocol.classifyMessage` 替换现有消息分类。
- 用 `QidiProtocol.normalizeNotification` 统一 direct/wrapped ext。
- 用 `QidiInteractions` 路由反向请求：
  - 注册现有 `session/request_permission`；
  - 未注册方法保持 `-32601`，避免 agent 永久挂起。
- `interaction_resolved`：
  - 支持 `x.ai/session/update` 内 `update.sessionUpdate === "interaction_resolved"`；
  - 读取 `tool_call_id` / `toolCallId`；
  - 调用 `router.resolve()`，关闭对应 pending UI。
- 支持 direct `x.ai/session/update` 与 wrapped `_x.ai/session_notification` 两种形式。

### 5. Cursor replay 与去重

- 新增 `lastEventId`，按 session 持久化到 localStorage（key 形如 `qidiPhone.cursor.<sessionId>`），读写失败静默降级。
- `session/load`：
  - 若当前 session 已有 cursor，请求带 `_meta: { cursor: lastEventId }`，保留旧 DOM 等待增量 replay；
  - 若没有 cursor，先 `resetTurnRefs()` + `clearMessages()` 再 load，兼容不支持 cursor 的旧服务端，避免全量 replay 叠加；
  - 切换到新 session 时重置 cursor 与 dedup。
- 收到带 `_meta.isReplay=true` 的 replay 事件：
  - 若本次 load 尚未开始重建，先 `resetTurnRefs()` + `clearMessages()` + 重置 dedup；
  - 再正常渲染该事件；
  - 这覆盖服务端 cursor 失效后回退全量 replay 的情况。
- `session/load` 响应后结束重建状态。
- ACP `session/update` 与 ext `x.ai/session/update` 都先更新 dedup/cursor，再进入现有 switch；未知 update 类型也要推进 cursor。
- 新 session、主动断开、load 失败时重置对应状态。

### 6. 测试

使用 Node 内置 `node:test` + `assert`，零依赖：

- direct/wrapped ext 归一化；
- request/notification/response 分类；
- eventId 提取与序号解析；
- ReplayDedup：重复、乱序、合法跨 session 大间隔、isReplay rebuild、reset；
- InteractionRouter：注册/未注册、重复 toolCallId、resolve、clear；
- 明确测试“跨 session 全局序号不连续不得误判缺口”。

验收命令：`node --test mobile/test/*.test.js`。

### 7. README

更新 `mobile/README.md`：

- 新增模块结构与脚本加载顺序。
- 新增测试命令。
- 说明 cursor replay 与 `isReplay` 全量重建策略。
- 说明本阶段尚未实现 Plan/Ask/Steer UI。

## 约束

- 不引入 npm 包、构建工具或 CDN。
- 不改变现有权限请求 JSON 形状。
- 不修改 ACP/Rust 协议。
- 不顺手修复 `session/close`、`resumeSession` 等已知问题（留 I2/I3）。
- 遵守现有 Vanilla JS 风格。

## 验收标准

- [ ] `for f in mobile/app.js mobile/lib/qidi-protocol.js mobile/lib/qidi-interactions.js; do node --check "$f"; done` 通过。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] 页面加载顺序在 `index.html` 正确，三个脚本均存在。
- [ ] 现有权限请求行为不变。
- [ ] 未注册反向请求仍回 `-32601`。
- [ ] `interaction_resolved` 能清除对应 pending 交互。
- [ ] reconnect 带 `_meta.cursor`；全量 replay 首次事件会清空旧 DOM 后重建。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. `ReplayDedup` 不得无界保存所有 eventId：数字 eventId 只依赖按 session 高水位去重；非数字 eventId 使用有界集合（默认上限 4096，FIFO 淘汰）。增加长序列/上限测试。
2. cursor 不得每个流式 chunk 同步写 localStorage：新增 `CursorStore`（或等价实现），内存即时更新，写入节流（默认 500ms），并在 `pagehide`、主动断开、load 完成时 flush。
3. `CursorStore` 需可单测：读取、节流写入、flush、delete；测试使用注入 backend/scheduler，避免依赖真实浏览器。
4. app.js 接线改为 `CursorStore`，保持 `_meta.cursor` 与 `isReplay` 重建行为不变。
5. 冻结其余已验收部分：消息归一化、反向请求路由、interaction_resolved、权限响应形状、脚本加载顺序。


## R2 返工单（2026-11-29）

1. 将临时 Node `vm` + fake DOM / fake WebSocket 冒烟固化为 `mobile/test/app.integration.test.js`，纳入 `node --test mobile/test/*.test.js`。
2. 至少覆盖：reconnect `_meta.cursor`、全量 replay 清空重建、重复 replay 丢弃、未知 update 推进 cursor、`interaction_resolved` 关闭权限 UI、未知反向请求 `-32601`、权限响应形状不变、100 chunk 不同步写 localStorage。
3. 测试必须零依赖、可重复、不启动真实服务。
4. 冻结 R1 已验收部分，不借机重构。
