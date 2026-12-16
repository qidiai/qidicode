# I1c — 运行中纠偏 x.ai/interject

## 背景

手机端当前运行时禁用输入框，发送按钮变成“取消”，无法像桌面端一样边跑边纠偏。Core 已提供 `x.ai/interject` 请求与 `x.ai/session/interjection` 广播。本任务把手机发送行为改为运行中纠偏，并保留独立停止按钮。

## 改动范围

### 新增

- `mobile/lib/qidi-steer.js`
- `mobile/test/steer.test.js`
- `docs/mobile/i1c-steering.md`

### 修改

- `mobile/index.html`
- `mobile/style.css`
- `mobile/app.js`
- `mobile/test/app.integration.test.js`
- `mobile/README.md`

### 明确不要动

- `android/**`
- `crates/**`
- `deploy/**`
- `.github/workflows/**`
- 能力协商、设备令牌、session/close 等后续事项

## 功能规格

### 1. `QidiSteer` 纯函数模块

暴露 `window.QidiSteer`：

- `newId()`：优先 `crypto.randomUUID()`，否则生成 `interj-<timestamp>-<random>`。
- `normalizeBroadcast(params)`：兼容 `sessionId/session_id`、`text`、`interjectionId/interjection_id`。
- 状态常量：
  - `QUEUED = "已排队，将在安全点处理"`
  - `FAILED = "纠偏发送失败"`
  - `UNCONFIRMED = "纠偏未确认，请检查会话状态"`

### 2. Composer 状态

- 运行时：
  - textarea 保持可用；
  - 发送按钮文案变为“纠偏”；
  - 显示独立 `#btn-cancel`“停止”按钮；
  - placeholder 变为“补充纠偏…（不会中断当前回合）”。
- 空闲时：
  - 发送按钮恢复“发送”；
  - 隐藏停止按钮；
  - placeholder 恢复默认。
- `onSendClick`：
  - running → `sendInterjection()`；
  - idle → 原有 `sendPrompt()`。
- `#btn-cancel` 绑定原有 `cancelTurn()`，发送 `session/cancel`。

### 3. 发送纠偏

- 仅当 `sessionId` 存在且 WebSocket OPEN 时发送。
- 参数：
  ```json
  {
    "sessionId": "<id>",
    "text": "<trim 后文本>",
    "interjectionId": "<newId>"
  }
  ```
- 方法：`x.ai/interject`。
- 发送前乐观渲染纠偏气泡，状态为 `QUEUED`。
- 清空输入框。
- 收到 `{ "status": "queued" }`：保持 `QUEUED`，不显示“已送达”。
- JSON-RPC error：
  - 状态改为 `FAILED`；
  - 若输入框为空则恢复原文；
  - toast 错误；
  - 不自动降级为 `session/prompt`。
- 10 秒无响应：
  - 状态改为 `UNCONFIRMED`；
  - toast 提示检查会话；
  - 不宣称已送达或已错过。
- 迟到响应不得覆盖 `FAILED/UNCONFIRMED` 状态。

### 4. 广播去重

- `handleNotification` 识别 direct/wrapped `x.ai/session/interjection`。
- 按 `interjectionId` 去重：
  - 已有乐观气泡：更新文本与状态为 `QUEUED`；
  - 无已有气泡：新增纠偏气泡；
  - 无 id：按新消息渲染。
- 重连时只结算未完成请求的 timer/pending，保留 `interjectionId → DOM` 记录以继续去重；`clearMessages` 全量重建时同时清空记录与 DOM。
- 不把 `x.ai/session/interjection` 当普通 session update 做 eventId 去重。

### 5. 纠偏气泡

- 使用现有 user bubble 视觉，增加状态小字。
- 文本使用 `textContent`，禁止 HTML 注入。
- 状态类：`interjection-status`。

### 6. 测试

`mobile/test/steer.test.js`：

- newId 唯一且格式合理（注入/兼容随机源）。
- normalizeBroadcast camelCase / snake_case / 缺字段。
- 状态常量。

扩展 `mobile/test/app.integration.test.js`：

- 运行时输入框可用、发送按钮为“纠偏”、停止按钮可见。
- 点击发送调用 `x.ai/interject`，不调用 `session/prompt` 或 `session/cancel`。
- 参数包含 sessionId/text/interjectionId。
- 乐观气泡只出现一次。
- 同 id 广播去重，新 id 广播新增。
- queued 响应保持“已排队，将在安全点处理”。
- 错误恢复输入并标记失败。
- 10 秒超时标记未确认。
- 停止按钮发送 `session/cancel`。
- 空闲发送仍走 `session/prompt`。
- clearMessages/重连后本地记录清空。

### 7. README

更新 `mobile/README.md`：

- 运行中纠偏用法与状态含义。
- 独立停止按钮。
- 明确“已排队”不等于“已送达”。
- 能力协商仍为下一任务。

## 约束

- 零框架、零 CDN、零构建。
- 不修改 Rust/ACP 协议。
- 不自动取消当前回合。
- 不实现图片纠偏（Core 支持 content blocks，本任务仅 text）。
- 保留 I1a/I1b 的 replay、权限、Plan、Ask 行为。

## 验收标准

- [ ] `node --check` 全部新增/修改 JS 通过。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] 脚本顺序为 protocol → interactions → plan → questions → steer → app。
- [ ] 运行中发送走 `x.ai/interject`，空闲发送走 `session/prompt`。
- [ ] 广播按 interjectionId 去重。
- [ ] queued/error/timeout 状态符合规格，不宣称已送达。
- [ ] 停止按钮独立工作。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. 拆分“结算未完成请求”与“清空全部记录”：重连/closeSocket/startReconnect 只调用 settle，保留 id→DOM 映射；`clearMessages` 才清空映射与 DOM。
2. 更新重连测试：同一 interjectionId 广播重连后仍只有 1 个气泡；新 id 才新增。
3. 保留 clearMessages 全量重建测试：重建后同 id 再广播可新增 1 个气泡。
4. 冻结其余已验收部分：运行中发送、独立停止、queued/error/timeout、广播归一化与状态文案。
