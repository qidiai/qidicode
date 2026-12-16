# I1b1 — 统一交互队列与 Plan Mode 手机审批

## 背景

I1a 已提供通用反向请求路由，但 UI 仍只有权限 bottom sheet；`current_mode_update` 被忽略，`x.ai/exit_plan_mode` 会返回 `-32601`。本任务先打通 Plan Mode，AskUserQuestion 留到 I1b2。

## 改动范围

### 新增

- `mobile/lib/qidi-plan.js`
- `mobile/test/plan.test.js`
- `docs/mobile/i1b1-plan-mode.md`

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
- AskUserQuestion 的具体 UI（I1b2）

## 功能规格

### 1. `QidiPlan` 纯函数模块

暴露 `window.QidiPlan`：

- `normalizeRequest(params)`：
  - 兼容 `sessionId/session_id`、`toolCallId/tool_call_id`、`planContent/plan_content`；
  - 返回 `{ sessionId, toolCallId, planContent }`。
- `response(outcome, feedback)`：
  - 仅接受 `approved` / `cancelled` / `abandoned`；
  - `cancelled` 可带 `feedback`，其它 outcome 不带 feedback。
- `modeLabel(modeId)`：`plan` → `Plan`，其它 → `Agent`。
- `nextMode(currentModeId)`：`plan` → `default`，其它 → `plan`。

### 2. 统一交互队列

将现有权限队列升级为统一 FIFO：

- `interactionQueue` 存储 `{ kind: "permission" | "plan", ... }`。
- `currentInteraction` 为当前展示项。
- `enqueueInteraction(entry)`：入队并调用 `showNextInteraction()`。
- `showNextInteraction()`：无 current 时出队；按 kind 渲染权限或计划 sheet。
- `finishInteraction(entry)`：从队列移除；若为 current 则清空并展示下一项。
- `clearInteractions()`：清空队列/current、调用 `interactionRouter.clear()`、隐藏所有 sheet。
- 现有 `clearPermQueue` 可保留为 `clearInteractions` 的别名，避免无关调用点改动。
- 权限请求、计划审批共用队列，禁止两个 sheet 同时显示。

### 3. Plan Mode 状态与切换

- 聊天顶栏新增 `<button id="mode-chip" class="mode-chip" type="button" aria-pressed="false">Agent</button>`。
- 新增 `#plan-mode-banner`，文案固定为：
  - `Plan 模式：编辑受限，Shell 按权限策略执行`
- 状态：
  - `currentModeId` 默认 `default`；
  - `modeRequestPending` 防止重复点击。
- 处理 `current_mode_update`：
  - 读取 `update.currentModeId`；
  - 更新 chip 文案、`aria-pressed`、Plan 样式与 banner。
- 新会话/load 前重置为 `default`；replay 中的 `current_mode_update` 会再校正。
- 点击 chip：
  - 无 session 或 pending 时忽略；
  - 计算 `nextMode`；
  - 调用 `session/set_mode { sessionId, modeId }`；
  - 成功或收到对应 `current_mode_update` 后更新 UI；
  - 失败 toast 并回滚 UI。
- 不宣称 Plan Mode 是绝对只读沙箱。

### 4. 计划审批 sheet

新增 `#plan-sheet`：

- 标题：`实施计划`。
- `#plan-content` 使用现有 `renderMarkdown` 渲染 `planContent`。
- `#plan-feedback` 多行输入，placeholder 提示“要求修改时必填”。
- 按钮：
  - `#plan-approve`：批准执行；
  - `#plan-revise`：要求修改；
  - `#plan-abandon`：放弃。
- backdrop 不自动关闭，避免误触丢失计划。
- `planContent` 为空时显示“未提供计划正文”。

### 5. `x.ai/exit_plan_mode` 接线

- 注册 `interactionRouter.register("x.ai/exit_plan_mode", handlePlanApprovalRequest)`。
- 使用 `QidiPlan.normalizeRequest(ctx.params)`。
- 入统一队列；`ctx.onResolved` 调用 `finishInteraction(entry)`。
- 响应必须使用原始 JSON-RPC `id`，result 为纯对象：
  - 批准：`{ outcome: "approved" }`
  - 修改：`{ outcome: "cancelled", feedback: "<非空>" }`
  - 放弃：`{ outcome: "abandoned" }`
- 修改意见 trim 后为空：不发送，toast 并聚焦输入框。
- 发送成功后通过 `interactionRouter.resolve(toolCallId)` 或直接 `finishInteraction` 关闭 sheet。
- `interaction_resolved` 能关闭当前或排队中的计划审批。

### 6. 样式

- `mode-chip`：小胶囊，Plan 状态使用 warn 色，Agent 状态使用 accent/中性色。
- `plan-mode-banner`：紧凑提示条，不遮挡消息区。
- `plan-panel`：移动端可滚动，正文 max-height 约 45vh。
- `plan-actions`：三按钮自适应换行，主按钮明显。
- 不破坏现有 v3 视觉与权限 sheet。

### 7. 测试

`mobile/test/plan.test.js`：

- normalizeRequest camelCase / snake_case / 缺字段。
- response 三种 outcome 与 feedback 规则。
- modeLabel / nextMode。

扩展 `mobile/test/app.integration.test.js`：

- `current_mode_update` 更新 chip 与 banner。
- 点击 chip 发送 `session/set_mode`；失败回滚。
- 计划请求展示 Markdown 与三个按钮。
- 批准/修改/放弃的响应 JSON 形状完全正确。
- 空修改意见不发送且 sheet 保持。
- `interaction_resolved` 关闭计划 sheet。
- 权限与计划同时到达时按 FIFO 展示，不重叠。
- AskUserQuestion 仍未注册，继续返回 `-32601`（I1b2 接）。

### 8. README

更新 `mobile/README.md`：

- Plan Mode 手机切换与审批流程。
- 统一交互队列说明。
- 明确 Plan Mode 边界文案。
- 说明 AskUserQuestion 尚在下一任务。

## 约束

- 零框架、零 CDN、零构建。
- 不修改 Rust/ACP 协议。
- 不实现 AskUserQuestion UI。
- 不顺手修 `session/close` / `resumeSession`。
- 保留 I1a 的协议归一化、cursor replay、权限响应形状。

## 验收标准

- [ ] `node --check` 所有新增/修改 JS 通过。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] `index.html` 脚本顺序为 protocol → interactions → plan → app。
- [ ] Plan/Agent chip 可切换，失败回滚。
- [ ] 计划批准/修改/放弃响应与 Rust schema 完全一致。
- [ ] 权限与计划不重叠，FIFO 正确。
- [ ] `interaction_resolved` 能关闭计划审批。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. `session/set_mode` 增加 10 秒超时；超时后恢复切换前模式、toast、解除 chip 禁用。
2. `activeModeRequest` 保存 timeout id；`settleModeRequest` 与 `resetModeState` 必须 clear timeout，避免旧定时器影响新请求。
3. 超时后的迟到 RPC 响应不得覆盖当前模式；测试覆盖“超时回滚”“匹配 update 取消超时”“旧超时不污染新请求”。
4. 冻结其余已验收部分：统一 FIFO、计划审批响应、权限行为、Plan 边界文案、脚本顺序。
