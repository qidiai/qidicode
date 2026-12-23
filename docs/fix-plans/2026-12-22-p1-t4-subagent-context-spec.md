# P1-T4 规格书：子智能体运行中消息注入（对齐 dsh subagent-control 最小切片）

> 日期：2026-12-22　　基线：`feat/evo-1-5-evolution-management` @ `e1253608` + 已验收 T1/T2/T3 未提交工作区改动
> 交接来源：`docs/fix-plans/2026-12-21-p1-handoff-checkpoint.md` §5「待办（未实现）T4 提案」
> 调研参考：`target/tmp/dsh-subagent-ref/`（dsh-tool-subagent-control / dsh-subagent / dsh-tool-subagent）
> 前置：T1（unattended）、T2（中文 auto_enter + 子代理守卫）、T3（create_goal / get_goal）均已通过定向测试；当前改动均未 commit。
> 实现状态：工作树已含 T4 实现（未提交）：新增 `subagent_control` 模块、coordinator 投递/列表、cf-agent 注册与过滤、文档与测试；§2 为对应文件清单。

---

## 0. 背景：dsh 行为 vs qidicode 现状

**dsh（`@deepseek-ai/dsh-tool-subagent-control`，README.zh.md）**
- `send_message({agent, message})`：向同一 subagent 树成员发送消息。工作中的目标在**下一步**接收 Steer 输入（不重启、不结束当前轮）；不活跃目标开始/恢复一个轮次；成功返回收件箱接受结果（不返回回复）。
- `list_agents({})`：列出整棵 subagent 树成员及状态（`running` / `inactive`），含名称、描述，不预留名额。
- `interrupt_agent({agent})`：只停止当前轮次，排队消息保留；已结束目标为成功空操作。
- `wait_agent({timeout_ms})`：等待当前调用者收件箱。
- `fork_context`：一次性继承父级前缀；`session-reference` 经 additionalContext 注入。
- 身份上下文：子代理完成时用 `send_message` 把自包含结果发回委派方。

**qidicode 现状**
- `spawn_subagent`（cf-tools `TaskTool`，模型名覆盖 `spawn_subagent`）：**模型工具面不暴露 `fork_context`**（`TaskToolInput` 无此字段，spawn 恒 `fork_context: false`，有测试锁死），全新子会话不做前缀继承；`resume_from` 仅能恢复**已完成**子代理（`SubagentRequest.resume_from`；运行中直接拒绝）。dsh 的 `fork_context` / `session-reference` 能力在本仓模型工具面暂无对应物。
- 已有查询/取消/等待：`get_command_or_subagent_output`、`wait_commands_or_subagents`、`kill_command_or_subagent`。
- 子代理由 `SubagentCoordinator`（cf-shell `agent/subagent/`）持有：`active`（`SubagentTracker`，其 `child_handle: SessionHandle` 的 `cmd_tx: UnboundedSender<SessionCommand>` 即命令通道）、`pending`、`completed`。
- 子会话 `SessionActor` 已支持运行中 steer：`SessionCommand::Interject { text, id, images }` → 有运行轮次时入 `pending_interjections`，在当前轮下一个安全点并入（不取消/不结束当前轮）；空闲时转为 front 排队 prompt 并启动轮次（`run_loop.rs` Interject 臂；`extensions/interject.rs` 同路径）。
- **缺口**：无运行中子代理的 `send_message`/Steer 注入工具；无子代理名单工具。

## 1. 目标与最小切片

按交接 §5 建议，只做模型侧最小切片（TUI 侧后补）：

### 1.1 `send_subagent_message({subagent_id, message})`（模型名 `send_subagent_message`）

- 输入：
  - `subagent_id: String` —— `spawn_subagent` 返回或 `list_subagents` 列出的子代理 ID（trim 后必须非空，否则 `ToolError` code `subagent_id_empty`）。
  - `message: String` —— 注入文本（trim 后必须非空，否则 code `subagent_message_empty`；保留原文中英文，不翻译不改写）。
- 行为（经 `SubagentBackend::send_message` → `SubagentEvent::SendMessage` → `SubagentCoordinator`）：
  - **运行中（active tracker）**：取 `tracker.child_handle.cmd_tx` 发送 `SessionCommand::Interject { text: message, id: None, images: vec![] }`；消息在子代理当前轮下一个安全点以 steer/用户输入注入，**不重启会话、不取消/不结束当前轮**。发送成功返回紧凑 JSON：
    `{"ok":true,"subagent_id":"<id>","status":"running","delivery":"steer"}`。
  - **初始化中（pending）**：返回 `ToolError` code `subagent_not_running`，detail 含 `status=initializing` 与稍后重试提示。
  - **已完成/失败/取消（completed）**：返回 `ToolError` code `subagent_not_running`，detail 含 `status=<completed|failed|cancelled>` 并明确提示：
    `Use spawn_subagent with resume_from: "<id>" to continue this subagent`（对齐交接「已完成提示 resume_from」）。不自动恢复、不重发。
  - **未知 ID**：`ToolError` code `subagent_not_found`（detail 建议先调 `list_subagents`）。
  - **后端资源缺失/通道关闭**：`ToolError` code `subagent_control_unavailable`。
- 权限/可见性：仅顶层 primary 代理（`PromptAudience::Primary`）工具面保留；子代理构建时过滤掉（同 T3 create_goal/get_goal 守卫）。不复用 `UpdateGoal`，不新建第二套通道：扩展现有 `SubagentBackend` trait 与 `SubagentEvent`。

### 1.2 `list_subagents({})`（模型名 `list_subagents`）

- 输入：空结构 `{}`。
- 行为（经 `SubagentBackend::list_subagents` → `SubagentEvent::ListSubagents` → `SubagentCoordinator`）：
  - 返回当前会话（`SessionIdResource` 父会话）跟踪到的全部子代理：`active`（`running`）、`pending`（`initializing`）、`completed`（`completed` / `failed` / `cancelled`）。
  - 每项含 `subagent_id`、`status`、`description`、`subagent_type`；结果按 `subagent_id` 稳定排序。
  - 紧凑 JSON：`{"ok":true,"subagents":[{"subagent_id":"...","status":"running","description":"...","subagent_type":"general-purpose"}]}`；无子代理时 `{"ok":true,"subagents":[]}`。
  - `description`/`subagent_type` 来自 coordinator 记录，不读取子会话内容；状态只表示轮次活动/终态，不表示任务成功。
- 工具描述明确：用它找可 `send_subagent_message` 的运行中 ID，或找已完成 ID 供 `spawn_subagent(resume_from=...)`。

### 1.3 `interrupt_subagent`（本切片**不做**，延期）

- 现有 `kill_command_or_subagent` 已能取消子代理；dsh 的「仅停当前轮、保留排队消息」语义需子会话层轮次控制改造，超出最小切片，列入非目标与后续待办。

## 2. 改动范围（预计文件）

- 新增：`crates/codegen/cf-tools/src/implementations/qidi_build/subagent_control/mod.rs`（两工具 Input/Output、工具实现、单测）。
- 修改（**保留 cf-tools 既有 `read_evidence`/reducer 脏 hunk，只增量追加**）：
  - `crates/codegen/cf-tools/src/implementations/qidi_build/mod.rs`（`pub mod subagent_control;` + 导出）
  - `crates/codegen/cf-tools/src/registry/types.rs`（注册两工具；注册顺序不影响 `tool_for_kind(Task)`，该映射由 preset 的 `config.tools` 顺序按 `or_insert` 首写决定，约束见 `cf-agent/src/config.rs`）
  - `crates/codegen/cf-tools/src/types/slash_commands.rs`（新常量 `SEND_SUBAGENT_MESSAGE_TOOL_NAME` / `LIST_SUBAGENTS_TOOL_NAME`）
  - `crates/codegen/cf-tools/src/types/mod.rs`（导出常量）
  - `crates/codegen/cf-tools/src/types/tool_io.rs`（`ToolInput` 两变体）
  - `crates/codegen/cf-tools/src/types/output.rs`（`ToolOutput` 两变体 + `summary()` 臂）
  - `crates/codegen/cf-tools/src/normalization.rs`、`crates/codegen/cf-tools/src/reminders/task_completion.rs`（exhaustive match 补臂）
  - `crates/codegen/cf-tools/src/implementations/qidi_build/task/backend.rs`（`SubagentBackend` 新增 `send_message` / `list_subagents`；`ChannelBackend` 实现）
  - `crates/codegen/cf-tools/src/implementations/qidi_build/task/types.rs`（`SubagentEvent::SendMessage/ListSubagents` + 请求/结果类型 `SubagentMessageOutcome`、`SubagentSummary`）
- `crates/codegen/cf-agent/src/config.rs`（仅 **default 系 preset（含派生 plan/orchestrator/ask_user）与 hashline** 在 `TaskTool` 之后登记两工具，并用 `.with_name("send_subagent_message")` / `.with_name("list_subagents")`；**concise 不加**：其无 `spawn_subagent`，加控制工具会污染 `tools.by_kind.task` 并改变 `kill_command_or_subagent` 描述；`qidi_build_plan_no_subagents_toolset` 与 default 的 no-subagents 派生同时剥离两控制工具）
- `crates/codegen/cf-agent/src/builder.rs`（`prompt_audience != Primary` 时 retain 掉两工具；补 builder 单测）
- `crates/codegen/cf-agent/tests/prefix_budget.rs`（ledger 31→33，按实测 `ceil(measured×1.1)` 填上限；尽量压缩描述保持 schema ≤ 7000；若仍超 7000，需在本文件记录实测与理由并最小调整上限，同步写入 unattended 决策日志）
- `crates/codegen/cf-agent/tests/data/defs_signature.json`（按仓库流程 `env -u QIDI_TOOL_RESULT_REDUCER CF_UPDATE_DEFS_SIGNATURE=1 cargo test -p cf-agent --test prefix_budget -j 4 defs_signature_matches_baseline` 重新生成，diff 只含两新工具）
- `crates/codegen/cf-pager/docs/user-guide/25-tool-usage-reference.md`（新增 `## send_subagent_message` / `## list_subagents` 小节）
- `crates/codegen/cf-shell/src/agent/subagent/coordinator_query.rs`（`send_message_for` / `list_for_parent` 纯逻辑辅助 + 单测）
- `crates/codegen/cf-shell/src/agent/mvp_agent/subagent_coordinator.rs`（`SubagentEvent::SendMessage/ListSubagents` drain 臂）
- `crates/codegen/cf-shell/src/session/acp_conversion.rs`（`ToolOutput::SendSubagentMessage/ListSubagents` 并入 `UpdateGoal|CreateGoal|GetGoal|Monitor|Scheduler*` 合并臂，避免落 `_ => None` 静默丢弃）
- 新增测试：`crates/codegen/cf-shell/src/agent/subagent/tests/`（或既有 mod 追加）中真实 coordinator 通道测试；cf-tools `subagent_control` 模块内真实 `ChannelBackend` 往返测试。

明确不触碰：`AGENTS.md`、`cf-telemetry` 测试、cf-tools 既有 reducer 脏 hunk、`docs/audit-rubrics`、`docs/ops` 等既有脏改动；不 commit、不 push、不整仓 rustfmt。

## 3. 通道与数据结构

```rust
// cf-tools task/types.rs
pub struct SubagentSendMessageRequest {
    pub subagent_id: String,
    pub message: String,
    pub respond_to: oneshot::Sender<SubagentMessageOutcome>,
}
pub struct SubagentListRequest {
    pub parent_session_id: String,
    pub respond_to: oneshot::Sender<Vec<SubagentSummary>>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubagentMessageOutcome {
    /// Delivered as steer input to a running subagent's in-flight turn.
    Delivered { subagent_id: String, status: String }, // status: "running"
    /// Target exists but cannot take steer input now (completed/failed/cancelled/initializing).
    NotRunning { subagent_id: String, status: String },
    NotFound,
    Unavailable,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentSummary {
    pub subagent_id: String,
    pub status: String,
    pub description: String,
    pub subagent_type: String,
}
// SubagentEvent 新增 SendMessage(SubagentSendMessageRequest), ListSubagents(SubagentListRequest)
// SubagentBackend trait 新增:
//   async fn send_message(&self, subagent_id: &str, message: &str) -> SubagentMessageOutcome;
//   async fn list_subagents(&self) -> Vec<SubagentSummary>;
```

投递决策（coordinator）：`active` 命中 → clone `child_handle.cmd_tx`，`send(SessionCommand::Interject { text, id: None, images: vec![] })`；发送成功即 `Delivered{running}`；若 `send` 失败（子会话已关闭）按 `NotRunning{status:"closed"}`。`completed` 命中 → 由 `result.cancelled / success` 映射 `cancelled / completed / failed`。`pending` 命中 → `initializing`。均未命中 → `NotFound`。列表按 `pending ∪ active ∪ completed` 归并并排序。**父会话过滤**：`list_for_parent` 只返回记录中 `parent_session_id` 匹配当前会话的子代理（沿用 `active_summaries_for` 口径）；`send_message` 不额外校验归属（ID 本身不可猜测；沿用 `kill_task`/`get_task_output` 的裸 ID 语义）。

## 4. 验收标准

- [x] 运行中子代理收到 `send_subagent_message` 后，其子会话 `cmd_tx` 收到真实 `SessionCommand::Interject`（下一步 steer 注入）；不发送 Cancel/Shutdown，当前轮不结束、会话不重启（证据：cf-shell coordinator 测试断言 `SessionCommand::Interject { text, .. }` 且无终止命令）。
- [x] 已完成/失败/取消子代理返回 `ToolError` code `subagent_not_running`，detail 含 `resume_from` 指向 `spawn_subagent`；不产生任何子会话命令；未知 ID → `subagent_not_found`。
- [x] `list_subagents` 返回当前父会话下 `initializing/running/completed/failed/cancelled` 状态与描述、按 ID 稳定排序；空列表合法。
- [x] `send_subagent_message`/`list_subagents` 经真实 `ChannelBackend` + 真实 `SubagentBackendResource` 往返测试（cf-tools，非 mock 替代被测工具路径）；schema/golden/prefix_budget/随包手册同步；`env -u QIDI_TOOL_RESULT_REDUCER` 下 `cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 4` 退出 0。
  - schema 预算备注：原 `SCHEMA_BUDGET_TOKENS=7000` 余量仅 187；如两工具实测使总 schema >7000，允许在 `tests/prefix_budget.rs` 记录实测后最小调整上限并同步更新“final hard gate”注释与 unattended 决策日志（总前缀 8500 不变）。
- [x] 回归测试全绿：`goal_control`、`goal_auto`、`resolve_goal_auto_enter`、`goal_backoff`、`goal_classifier`、`prefix_budget`、cf-pager `docs`。
- [x] 子代理（`PromptAudience::Subagent`）工具面不含 `send_subagent_message`/`list_subagents`，Primary 含（builder 单测）。
- [x] 不变量：无 `spawn_subagent` 的工具面（no-subagents preset、`with_subagents_enabled(false)`、发现结果为空、allowlist/denylist 移除 spawn）不得出现两控制工具，且 `tool_for_kind(Task)` 永不解析为控制工具（builder 守卫 + `pager_flag_combinations_satisfy_tool_invariants` / `empty_discovered_subagents_strips_subagent_control_tools` / `every_main_session_toolset_ships_skill_invocation` 断言）。
- [x] 既有脏改动（`AGENTS.md`、`cf-telemetry`、cf-tools reducer WIP、`docs/audit-rubrics`、`docs/ops`、T1/T2/T3 改动）完整保留；未 commit/push。

## 5. 测试计划

- cf-tools 单测（`subagent_control` 模块）：
  1. 工具 id/名称/kind（`ToolKind::Task`）/capabilities（read_only=true，scope=Read；send 的副作用为内部通道）；
  2. 输入校验：空 id、空 message、trim 保留原文中文；
  3. 真实 `ChannelBackend`（`mpsc::unbounded_channel` + responder task 模拟 coordinator 语义）→ `SendSubagentMessageTool::run` 得到 `Delivered` 紧凑 JSON；`NotRunning` → `subagent_not_running` 且 detail 含 `resume_from`；`NotFound` → `subagent_not_found`；`ListSubagentsTool::run` 返回排序后的列表 JSON；
  4. 无 `SubagentBackendResource` → `subagent_control_unavailable`。
- cf-shell 测试（`agent/subagent/` 测试模块）：
  1. 真实 `SubagentCoordinator` + 真实 `tokio::sync::mpsc::unbounded_channel` 构造 active tracker，调用 coordinator 投递辅助 → `cmd_rx.try_recv()` 为 `SessionCommand::Interject { text: "..." }`，且队列无 Cancel/Shutdown；
  2. completed（success/cancelled/failed）与 pending 的 `NotRunning` 状态映射；
  3. `list_for_parent` 返回状态、描述并过滤其他父会话、按 ID 排序；
  4. `subagent_coordinator.rs` drain 臂可编译并路由（通道往返：发 `SubagentEvent::SendMessage` 收到 outcome）。
- cf-agent：builder 子代理过滤单测；`prefix_budget` + golden。
- 回归命令（`env -u QIDI_TOOL_RESULT_REDUCER`，日志落 `{SCRATCH}`）：
  - `cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 4`
  - `cargo test -p cf-tools --lib -j 4 subagent_control`
  - `cargo test -p cf-agent --lib -j 4 subagent`（新 builder 测试）与 `cargo test -p cf-agent --test prefix_budget -j 4`
  - `cargo test -p cf-shell --lib -j 4 subagent_message`（新测试过滤词）及 `goal_control` / `goal_auto` / `resolve_goal_auto_enter` / `goal_backoff` / `goal_classifier`
  - `cargo test -p cf-pager --lib -j 4 docs`

## 6. 非目标

有意收敛（与 dsh 有区别）：`list_subagents` 仅列 coordinator 托管的子代理，不含 root/caller 条目、不含 `running/limit` 计数、不含 `corrupt/unsupported/unavailable` 诊断状态；`send_subagent_message` 不返回 `messageId`（返回 `delivery:"steer"`）。

- 不实现 TUI/客户端向子代理发消息、不实现 `interrupt_subagent` / `wait_agent`（收件箱等待）、不实现树形命名路径（`reviewer/checker`）与跨会话 `session_send_message`、不实现子代理向父代理回报的自动投递。
- 不改 `resume_from` 语义、不改 `spawn_subagent` schema、不改子代理执行/取消生命周期。
- 不引入新依赖、不改远程/推送、不整仓 rustfmt、不 commit。

## 7. 只读规格审计记录

- 审计席：`assertion-checker`（只读，2026-12-22，session `01a29b3f-f285-7882-a85a-0a23f85cffc4`）
- 结论：**WARN** —— 核心机制断言属实（`SessionCommand::Interject` 语义、`SessionHandle.cmd_tx`、active/pending/completed 映射、`SubagentBackend/ChannelBackend/SubagentEvent` 位置、builder 过滤、prefix_budget 基线 6813/7000、`acp_conversion` 通配丢弃等均有 file:line 证据）。
- 已按审计修订：
  - P1 `spawn_subagent` 模型面并无 `fork_context`（`TaskToolInput` 不含该字段，恒 `false`）——§0 已更正。
  - P2 `registry/types.rs` 注册顺序不决定 `tool_for_kind`；顺序约束在 preset `config.tools`（`or_insert` 首写）——§2 已更正。
  - P3 concise preset 无 `TaskTool`，加入会污染 `tools.by_kind.task` 并改变 `kill_command_or_subagent` 描述——定为**不加**，只加 default 系与 hashline。
  - P4 7000 门槛余量仅 187 token——§4 预先给出最小调整策略与记录要求。
  - P5/P6 措辞修正（`child_handle: SessionHandle` 的 `cmd_tx`；`acp_conversion` 目标合并臂为 `UpdateGoal|CreateGoal|GetGoal|Monitor|Scheduler*`）。
  - P8/P9 明确与 dsh 的有意子集差异（§6）。
- 审计记录同步落 `docs/fix-plans/evidence/2026-12-22-t4-spec-audit.md`。

## 8. 复核修订记录（skeptic 反馈，2026-12-22）

- 问题：`qidi_build_plan_no_subagents_toolset` 仅剥离 `TaskTool`/`WaitTasksTool`，且 builder 在 `subagents_enabled=false` 或发现为空时仅剥离 `task`，导致两控制工具残留在无子代理工具面，`tool_for_kind(Task)` 落到 `send_subagent_message`、`kill_command_or_subagent` 描述误报 `subagent_present`。
- 修复：`config.rs` 的 no-subagents 剥离列表加入 `send_subagent_message`/`list_subagents`；`builder.rs` 在 `task_stripped` 分支剥离两控制工具，并在最终 finalize 前加不变量守卫（`spawn_subagent` 不在工具面时强制移除两控制工具，覆盖 allowlist/denylist/session-tools/classifier 等所有路径）。
- 测试：`pager_flag_combinations_satisfy_tool_invariants` 增加两控制工具与 `tool_for_kind(Task)` 断言（有子代理→`spawn_subagent`，无子代理→`None`）；`every_main_session_toolset_ships_skill_invocation` 增加 plan/no-subagents 差集与两控制工具断言；新增 `empty_discovered_subagents_strips_subagent_control_tools`；`subagent_tool_face_excludes_subagent_control_tools` 显式 `with_subagents_enabled(true)` 并断言 Primary 保留 `spawn_subagent`。
