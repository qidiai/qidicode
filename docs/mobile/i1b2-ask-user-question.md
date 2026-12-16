# I1b2 — AskUserQuestion 手机表单

## 背景

I1b1 已建立权限/计划统一 FIFO，并完成 Plan Mode。`x.ai/ask_user_question` 目前仍返回 `-32601`。本任务接入完整手机表单，严格对齐 Rust `AskUserQuestionExtRequest/Response`。

## 改动范围

### 新增

- `mobile/lib/qidi-questions.js`
- `mobile/test/questions.test.js`
- `docs/mobile/i1b2-ask-user-question.md`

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
- Steer、能力协商、session/close 等后续事项

## 功能规格

### 1. `QidiQuestions` 纯函数模块

暴露 `window.QidiQuestions`：

- `normalizeRequest(params)`：
  - 兼容 `sessionId/session_id`、`toolCallId/tool_call_id`、`questions`、`mode`。
  - question 保留原始 `question` 文本、`options`、`multiSelect/multi_select`、`id`。
  - option 保留 `label`、`description`、`preview`、`id`。
  - mode 仅 `plan` / `default`，未知值归为 `default`。
- `questionKey(question)`：**始终返回 `question.question` 原始文本**。Rust 的 answers/partial_answers/annotations 都以问题文本为 key，`id` 不参与 wire key。
- `isMulti(question)`：兼容 `multiSelect` 与 `multi_select`。
- `buildAcceptedResponse(questions, selections)`：
  - `selections` 为 `{ [questionText]: { labels: [], otherSelected: false, otherText: "", preview: "" } }`。
  - 未作答问题省略。
  - `answers[questionText]` 为 label 数组；多选每个 label 一个元素。
  - 纯 Other（无其它 option label）且 typed text 非空时返回 `["Other"]`，text 写入 `annotations[questionText].notes`；多选同时选其它 option 与 Other 时，answers 只包含其它 option labels，Other text 仍进入 notes。
  - 单选且选中 option 带 preview 时，写入 `annotations[questionText].preview`。
  - 无 annotations 时省略 `annotations` 字段。
- `buildPartialAnswers(questions, selections)`：
  - 返回 `{ [questionText]: labelString }`；
  - 多选 label 用 `", "` 连接；
  - 纯 Other 记为 `"Other"`；多选同时选其它 option 与 Other 时 partial 只包含 option labels，notes 不进入 partial answers。
- `response(outcome, payload)`：
  - 仅接受 `accepted` / `cancelled` / `chat_about_this` / `skip_interview`；
  - accepted 使用 `buildAcceptedResponse` 的结果；
  - cancelled 无额外字段；
  - chat/skip 带 `partial_answers`。

### 2. AskUserQuestion sheet

新增 `#ask-sheet`：

- 标题：`需要你的选择`。
- `#ask-questions` 渲染问题卡片。
- `#ask-submit`：提交答案。
- `#ask-cancel`：取消。
- `#ask-chat`：继续讨论（仅 plan mode）。
- `#ask-skip`：跳过提问（仅 plan mode）。
- backdrop 点击等同取消。
- 问题较多时 sheet body 可滚动，不要求分页。

每个问题卡片：

- 问题文本使用 `textContent`，禁止 HTML 注入。
- 选项显示 label + description。
- 单选：点击选项互斥选择；显示该 option 的 preview（纯文本）。
- 多选：点击选项切换；可同时选择 Other。
- 每张卡片自动追加 Other；selection 必须用独立 `otherSelected` 标记，不能靠 `labels.includes("Other")` 判断，以兼容真实 option label 恰好为 `"Other"`：
  - 单选 Other 与普通选项互斥；
  - 多选 Other 可与普通选项共存；
  - Other 输入框仅选中 Other 时显示。
- 选项 label 原样作为 answer value；option id 不参与回答。

### 3. 统一队列扩展

- `interactionQueue` entry kind 增加 `"question"`。
- `showNextInteraction()` 支持 `showQuestion(entry)`。
- `handleQuestionRequest(ctx)`：
  - `QidiQuestions.normalizeRequest(ctx.params)`；
  - 入队；
  - `ctx.onResolved` 调用 `finishInteraction(entry)`。
- 权限、计划、问题共用 FIFO，禁止 sheet 重叠。
- `interaction_resolved` 能关闭当前或排队中的问题。

### 4. 响应规则

- 提交：
  - 至少回答一个问题，否则 toast 且不发送；
  - result 为 `{ outcome: "accepted", answers, annotations? }`。
- 取消：`{ outcome: "cancelled" }`。
- 继续讨论：`{ outcome: "chat_about_this", partial_answers }`。
- 跳过提问：`{ outcome: "skip_interview", partial_answers }`。
- 所有响应使用原始 JSON-RPC `id`。
- 发送前检查 WebSocket OPEN；失败 toast 且保留 sheet。
- 发送成功后通过 `interactionRouter.resolve(toolCallId)` 或直接 `finishInteraction` 关闭。

### 5. 样式

- 问题卡片、选项按钮、选中态、Other 输入框、preview 区。
- plan-mode 两个额外按钮明显但次级于 Submit。
- 兼容现有 v3 深色玻璃风格，不破坏权限/计划 sheet。

### 6. 测试

`mobile/test/questions.test.js`：

- normalizeRequest camelCase / snake_case / 空 questions / mode 归一化。
- questionKey 使用问题文本而非 id。
- multiSelect / multi_select。
- accepted 单选、多选、Other+notes、preview、未作答省略、无 annotations 省略。
- partial answers 多选连接与 Other。
- 四种 outcome 响应形状。

扩展 `mobile/test/app.integration.test.js`：

- 问题请求渲染选项与 Other。
- 单选提交响应完全正确。
- 多选提交数组正确。
- Other notes 与 preview annotation 正确。
- 取消响应正确。
- plan mode 显示 chat/skip，default mode 隐藏。
- chat/skip 的 partial_answers 正确。
- 零答案提交被阻止。
- `interaction_resolved` 关闭问题 sheet。
- 权限/计划/问题混合 FIFO 不重叠。
- 带 question id 时 answer key 仍是问题文本。

### 7. README

更新 `mobile/README.md`：

- AskUserQuestion 支持范围与响应形状。
- 统一 FIFO 现包含权限/计划/问题。
- Plan mode 额外动作说明。
- Steer 仍为下一任务。

## 约束

- 零框架、零 CDN、零构建。
- 不修改 Rust/ACP 协议。
- 不实现 Steer、能力协商、设备令牌。
- 保留 I1a/I1b1 的 replay、权限、Plan Mode 行为。
- 用户文本一律 textContent/value，禁止 innerHTML 注入。

## 验收标准

- [ ] `node --check` 全部新增/修改 JS 通过。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] `index.html` 脚本顺序为 protocol → interactions → plan → questions → app。
- [ ] 单选/多选/Other/preview/notes 响应与 Rust schema 一致。
- [ ] answer key 始终为问题文本。
- [ ] plan/default 模式按钮与 partial_answers 正确。
- [ ] 权限/计划/问题 FIFO 不重叠。
- [ ] `interaction_resolved` 关闭当前或排队问题。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. selection 增加独立 `otherSelected: boolean`；UI 的普通 option 与自由 Other 按钮分别维护 labels / otherSelected，真实 option label `"Other"` 不得被误判为自由输入。
2. `buildAcceptedResponse` 对齐 Rust `QuestionViewState::build_accepted_response`：有 option labels 时 answers 只含 option labels；仅纯 Other 且 notes 非空时返回 `["Other"]`；Other notes 仍写 annotations。
3. `buildPartialAnswers` 同样对齐：有 option labels 时不追加 Other；纯 Other 返回 `"Other"`；notes 不进入 partial。
4. 增加“真实 option label 为 Other”“多选 + Other”“空 Other 省略”回归测试，并更新现有期望。
5. 冻结其余已验收部分：请求归一化、问题文本 key、FIFO、sheet 渲染、取消/chat/skip、WebSocket 失败保留。


## R2 返工单（2026-11-29）

1. selection 增加 `selectedIndices: number[]`，UI 按 option index 切换选择；label 仅用于最终 answer value，禁止用 label 去重。
2. `buildAcceptedResponse` / `buildPartialAnswers` 优先把 `selectedIndices` 映射为 question.options 的 label；无 indices 时兼容旧 `labels` 输入。
3. 单选 preview 必须取自实际选中的 option index，不能按 label 查找。
4. 增加重复 label 单/多选、不同 preview 的回归测试，确保不会串项。
5. 冻结 R1 的 Other 语义、FIFO、响应 shape、Plan 动作与 WebSocket 失败保留。
