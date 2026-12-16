# I3-C — 手机端 Diff 预览、子代理卡片与会话事件分流

- 日期：2026-11-30
- 状态：Frozen interface for parallel implementation
- 目标：
  1. 修复**子会话事件泄漏进主转写**的既有缺陷（按 `sessionId` 分流）。
  2. 手机端只读 Unified Diff 预览（来自 ACP `tool_call` 的 `content[].type=="diff"`）。
  3. 子代理卡片：状态、耗时、当前工具、停止。
- 依据：服务端 `subagent_*` 通知与 `x.ai/subagent/cancel`、`x.ai/subagent/list_running` 均已实现，且 capability gate 默认放行，**本轮不改 Rust**。
- 非目标：`diff_review` 生产者增多、hunk 级编辑、子代理转录流式展开、Worktree fork、iOS。

## 1. 已确认的 wire 事实（侦察结论，不得再猜）

1. **字段大小写规则**：`cf-shell` 的 `SessionUpdate` 是 `#[serde(rename_all="snake_case", tag="sessionUpdate")]`，**只重命名 tag，不重命名结构体字段** ⇒ `subagent_spawned`/`subagent_progress`/`subagent_finished`/`turn_completed` 的字段全是 **snake_case**（`subagent_id`、`duration_ms`、`tool_call_count`、`context_usage_pct`、`tools_used`、`error_count`、`tool_calls`、`turns`、`tokens_used`、`will_wake`、`output`、`status`、`error`）。
2. **`tool_call` / `tool_call_update` 不是 cf-shell 的变体**，它们是 ACP 原生 `SessionUpdate`，字段 **camelCase**（`toolCallId`、`title`、`kind`、`status`、`content`、`rawInput`、`rawOutput`）。现有 `mobile/app.js` 的读取方式正确，**不要"顺手统一"成 snake_case**。
3. **diff 唯一可靠来源**：ACP `tool_call(_update).content[]` 中 `{type:"diff", path, oldText, newText, meta}`（`cf-shell/src/session/acp_conversion.rs:214-233`，针对 `search_replace`）。
   - `diff_review` 目前**没有生产者**（仅测试与 hook 映射），只做兼容解析，不作为主路径。
   - 新文件可能缺 `oldText`；不得崩溃，按“新建”渲染。
   - 缓存 transport 也可能用 `old_text`/`new_text`，需 snake/camel 双写容错。
4. **停止子代理**：`x.ai/subagent/cancel`，请求字段只有 `{subagentId}`（camelCase；`CancelSubagentRequest` 无 `sessionId` 字段，多余键会被忽略、错键名则解析失败）。
   响应：`{subagentId, cancelled:bool, outcome?:{kind, status?}}`，`kind ∈ cancelled|already_finished|not_found|unknown`。
   响应在扩展包装层，客户端必须兼容 `result`/`result.result`/裸对象三种取法。
5. **整回合取消**：`session/cancel` 的 `_meta.cancelSubagents` **缺省为 true**（`acp_agent.rs:3077-3081`），会连带杀子代理。
6. **`subagent_id` 与 `child_session_id` 相同**（`notification.rs:618-619` 明文注释）。卡片可按 `subagentId` 建键，同时用两个字段做兜底匹配。
7. **`SubagentProgress` 瞬态不持久化**，约每 2 秒一次，另有 8 秒心跳；`SubagentSpawned`/`SubagentFinished` 走持久化轨道。
8. **replay 可能只含 Spawned 不含 Finished** ⇒ 重连后卡片可能永久“运行中”。
9. **`handleUpdate` 现在不做会话过滤**（`mobile/app.js:1088-1117`），只有 `onTurnCompleted` 过滤。serve relay 会把所有会话引用都转发给当前连接（`cf-shell/src/agent/server.rs:892-910`）。
10. **`el(tag, cls, text)` 第三参走 `textContent`**（`mobile/app.js:41-46`）；`innerHTML` 仅限 markdown 等已转义路径。

## 2. 冻结决策

1. **事件分流（本切片必做）**：`handleUpdate` 在 switch 之前统一分派：
   - `params.sessionId === sessionId` → 主转写；
   - 是已知子代理会话（`subagentCards` 里存在其 `childSessionId`）且 `sessionId` 已被主卡或已记录 → 只更新对应子代理卡，**绝不**进主消息区；
   - `model_changed`、`turn_completed` 等全局更新沿用现有逻辑；
   - 其它会话 → 丢弃（debug 日志）。
   先查卡片表，再查 `subagentCardByChildSession` 索引。
2. **diff 主源**：只消费 ACP `tool_call(_update).content[]` 的 `type==="diff"`。`diff_review` 只在 update 顶层的 `content` 存在时做兼容解析，不依赖。
3. **diff **呈现**：客户端自算行级 unified diff，**默认折叠**，展开只渲染前 `maxLines` 行；超出显示「已截断，共 N 行」。
   - 参数冻结：`maxLines = 400`、`maxBytes = 200_000`（按 `oldText+newText` 计）；
   - 超过上限：不计算行级 diff，只显示 `file   +?: 太大，展开查看首 N 行` 摘要 + 新文前 200 行；**禁止**在超限时逐行 diff。
4. **子代理卡位置**：独立于主转写的「运行中」列表中，按 `subagentId` 建键；`spawned` 建卡、`progress` 更新节点、`finished` 收尾并保留最近 3 条已完成卡（可配置常量）。
5. **当前工具来源**：优先用 `SubagentProgress.tools_used` 末项（简单可靠）；若有子会话 `tool_call` 事件被分流到卡片，则覆盖为更精确标题。
6. **停止按钮**：
   - 发 `x.ai/subagent/cancel {subagentId}`；10 秒超时；pending 时禁用并显示“停止中…”；
   - `cancelled:true` → 显示“已停止”；
   - `already_finished` → 显示“已结束（<status 中文>）”；
   - `not_found` → 卡片收尾为“已结束”；
   - 超时/错误 → 复位按钮并 toast「停止失败：…」。
   - 卡片上的停止**只停子代理**，不得调用 `session/cancel`。
7. **重连对账（低风险版）**：重连成功后调用 `x.ai/subagent/list_running {sessionId}`；响应为 `{subagents:[...]}`，元素同样 snake_case；对应 `SubagentProgress.parent_session_id` 也要在分流时使用。对「卡片是运行中但不在返回列表」的子代理标为 `已结束`。请求失败只 debug 日志，不影响主流程。
8. **未知 status**：仅 `completed/failed/cancelled` 为已知；其它显示中性「已结束」，不伪造成失败。
9. **主「停止」按钮不改语义**：保持现有 `session/cancel` 不带 `_meta`（会连带杀子代理），避免未经授权的行为变更。
10. **模块拆分**：新增 `mobile/lib/qidi-diff.js`（纯函数 diff）与 `mobile/lib/qidi-subagent.js`（通知规整 + 文案 + 取消结果解析）。`index.html` 在 `app.js` 之前加载，并 bump `?v=`。

## 3. 改动范围

- 新增 `mobile/lib/qidi-diff.js`
  - `normalizeContentItem(item)`：取 `path`、`oldText|old_text`（可缺）、`newText|new_text`；类型判定 `type==="diff"` 或存在 `newText`。
  - `buildRows(oldText, newText, options)`：返回 `{truncated, rows:[{tag:"add"|"del"|"ctx",oldNo,newNo,text}], added, removed}`；纯 LCS/最长公共子串实现，无依赖；必须限时限内存（简单 O(n·m) 仅在小规模启用，或退化为「前缀/后缀裁剪后整段替换」）。
    - **要求**：任何输入都在 <50ms 量级返回，禁止无界 O(n·m)。推荐实现：先裁公共前后缀；若中间段行数乘积超过阈值（如 200_000），整段按 del+add 输出。
  - `summarize(rows)`、`limits()`（导出 `MAX_LINES`、`MAX_BYTES`）。
范：
- 新增 `mobile/lib/qidi-subagent.js`
  - `normalizeSubagentUpdate(update)`：识别 `subagent_spawned|subagent_progress|subagent_finished`，snake_case 字段，缺省容错，`subagent_id` 与 `child_session_id` 互备。
  - `statusLabel(status)`、`formatDuration(ms)`、`progressSummary(progress)`（工具数/轮数/上下文%）。
  - `parseCancelResponse(msg)`：兼容 `result` / `result.result` / 裸对象，返回 `{kind, status}`。
- 修改 `mobile/app.js`
  - `handleUpdate` 前置分流（见 §2.1）；新增 `subagent_*` 分支。
  - 新增子代理卡渲染（`textContent`）、停止按钮与 pending/超时。
  - `tool_call(_update)` 的 `content[]` 中出现 diff 项时，在工具卡内追加只读 diff 视图（默认折叠、超限降级）。
  - `resetTurnRefs`、`clearMessages`、replay 重建、切会话处清理子代理表与 diff 节点。
  - reconnect 成功后对账。
- 修改 `mobile/index.html`：加载两个新模块（`app.js` 前），bump `app.js`/`style.css` 的 `?v=`。
- 修改 `mobile/style.css`：子代理卡、diff 卡与行样式。
- 新增测试：`mobile/test/diff.test.js`、`mobile/test/subagent.test.js`
- 修改测试：`mobile/test/app.integration.test.js`

**不要修改**：`crates/**`、`android/**`、`scripts/acceptance/**`、`resumeSession`/fork 既有语义。

## 4. 验收标准

- [ ] 子会话 `tool_call` 不进入主消息区；对应子代理卡更新（回归：构造 `sessionId="sess-child"` 且已在卡片表中）。
- [ ] 未知会话事件被丢弃，主转写不受影响。
- [ ] ACP diff content 渲染为行级 diff；`+/-` 行数与 `summarize` 一致。
- [ ] 缺 `oldText` 显示为新建文件，不崩溃。
- [ ] 超 `maxLines`/`maxBytes` 显示截断提示且不逐行 diff。
- [ ] diff 内容含 `<img onerror>` 等字符串时无节点注入（textContent 断言）。
- [ ] 子代理 spawned/progress/finished 正确建卡/更新/收尾；`finished` 保留上限正确。
- [ ] 进度更新不重绘消息区、不强制滚底（断言 `messages` 子节点数量与引用不变）。
- [ ] 停止按钮：成功、`already_finished`、`not_found`、超时、RPC 错误五条路径文案正确，且**从不**发送 `session/cancel`。
- [ ] 重连后 `list_running` 对账：不在列表的运行中卡片收尾；请求失败不影响主流程。
- [ ] `node --check` + `node --test mobile/test/*.test.js` 全绿（现有 142 条不得回退）。

## 5. 共同约束

- 遵守 `AGENTS.md`；不新增依赖。
- 编码手不得 git commit、不得派子代理。
- 每个数字/结论附真实命令输出。
- 只改 `mobile/`。
