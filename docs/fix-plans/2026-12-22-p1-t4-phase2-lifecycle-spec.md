# P1-T4 阶段 2 规格：子代理生命周期（interrupt / idle 驻留 / 自动恢复 / wait_agent）

> 日期：2026-12-22　　基线：阶段 0 已落地（AgentMessage/身份上下文）；阶段 1 同轮实施中（list/命名）
> 前置评审：需通过只读审计后按本规格实现。

## 1. 范围与决策

- 仅 Primary（root）可调用 `interrupt_subagent` / `wait_agent`；子代理双向控制在阶段 3 开放。
- 保持默认并发与深度不变（`max_concurrent=10` 全局、depth=1）；idle 驻留会话计入 `pending+active+idle` 容量。
- 状态机（coordinator tracker）：
  `pending → active(running) → idle(resident) → (wake) active(running) → … → completed|failed|cancelled|closed`
  - `interrupt_subagent { subagent_id }`：对 active running 子代理发送新命令 `SessionCommand::InterruptTurn { keep_background_tasks: true }`；**保留 `pending_interjections`**（与现有 `Cancel` 清空邮箱不同），仅取消当前轮；子代理不进入终态，标记 `interrupted` 并在当前 prompt 返回后转为 `idle`（保留 child session handle 与 tracker，不触发 `SubagentFinished`/completion 通知；容量仍占用）。非运行中目标为成功空操作（`Accepted{noop:true}`）；未知返回 `subagent_not_found`。
  - IDLE 驻留 TTL：`IDLE_TTL = 15min`，`evict_stale_idle()` 移除超时 idle（发送 Shutdown/Cancel 清理），由 coordinator 常规清理点/列表/发送前调用；被驱逐后按 completed 语义处理（meta 已有则自动恢复）。
  - `send_subagent_message` 到 idle 目标：发送 `SessionCommand::AgentMessage`（复用阶段 0 路径，child session 空闲分支会 queued front prompt 并 `maybe_start_running_task`），状态回到 `running`，返回 `Delivered{running}`。
  - **自动恢复（completed/failed/cancelled 目标）**：`send_message_to` 返回 `NotRunning` 时，由 `MvpAgent` coordinator drain 层执行自动恢复：构造 `SubagentRequest { id: 新 uuid, subagent_type: 原类型, prompt: message, resume_from: Some(old_id), run_in_background: true, surface_completion: true, name: 原名, ... }` 并调用 `handle_subagent_request`；目标串行化由 coordinator `restoring: HashSet<String>` 防重复并发恢复（恢复中再次发送返回 `NotRunning{status:"restoring"}` 或等待后投递；本规格取：并发第二次返回 `NotRunning{status:"restoring"}`，恢复失败清理标记）。工具响应 `Delivered{subagent_id: 新 id, status:"restoring", message_id}`；恢复出的子会话继承旧 transcript/tools（已有 `resume_from` 管线）；父级收到完成通知。
  - `wait_agent { timeout_ms }`：等待调用者“下一步收件箱输入”。事件源（本实现）= ①父会话的 `pending_interjections` 出现条目；②该父会话任一子代理进入终态（completed/failed/cancelled）且尚未被本父会话 `wait_agent` 消费的完成事件；③用户 steer 到来（同①）。实现：在 coordinator 增加 `InputNotifier`（`tokio::sync::Notify` + 代际计数 `inbox_seq`）；`on_completion`/`AgentMessage` 到达时 `notify_waiters`；`wait_for_input(parent_session_id, timeout)` 若 `inbox_seq > observed` 立即返回 `{timedOut:false}`，否则 `tokio::time::timeout` 等待；超时返回 `{timedOut:true, waited_ms}`。范围：`10000..=3600000ms`，缺省 `30000`；越界返回 `ToolError code wait_agent_invalid_timeout`。非消费（不丢弃待读事件；等待期间仅等待下一次变化）。
  - 兼容：`kill_command_or_subagent` 仍是终止取消；`Cancel` 仍清空邮箱（人类取消语义不变）；仅新 `InterruptTurn` 保留邮箱。

## 2. 新命令与通道

```rust
// cf-shell SessionCommand
InterruptTurn { keep_background_tasks: bool, respond_to: Option<oneshot::Sender<...>> }
// run_loop: cancel_running_task(...); pending_interjections 不清空
```
- `SubagentTracker.idle_since: Option<Instant>`；`interrupted: bool`；`idle` 状态在 coordinator maps：保持 `active` 但 `idle_since.is_some()`；`active` 查询状态输出 `"idle"`。
- cf-tools `SubagentBackend` 新增 `interrupt(&self, id) -> SubagentInterruptOutcome`、`wait_input(&self, parent_session_id, timeout_ms) -> SubagentWaitOutcome`；`SubagentEvent::{Interrupt, WaitInput}`。
- 新工具（Primary only，default/hashline preset 登记、builder 过滤 subagent）：
  - `interrupt_subagent({ subagent_id })` → `{"ok":true,"subagent_id":"...","status":"accepted"}` 或空操作 `{"ok":true,"noop":true,...}`。
  - `wait_agent({ timeout_ms? })` → `{"ok":true,"timed_out":true|false,"waited_ms":N}`。
- schema 预算：新增两工具增加 token；在 `prefix_budget.rs` 记录实测并调整 `SCHEMA_BUDGET_TOKENS`（总前缀仍 ≤8500），同步 ledger/golden/手册。

## 3. 验收（真实测试）

- `interrupt`：real `run_session` 命令循环测试：`pending_interjections` 预置条目 + running stub → 发送 `SessionCommand::InterruptTurn` → 邮箱保留条目且取消 running（不触发清理）；
- coordinator 测试：interrupt active→idle（不通知完成）；idle 期间 `send_message_to` 发 AgentMessage 并回 running；idle TTL 驱逐（构造旧 idle_since 调 `evict_stale_idle` 清除并关闭）；
- completed 自动恢复：drain 层 helper 测试（`plan_restore_request(completed, message) -> SubagentRequest` 设置 `resume_from`/prompt/name/background）与 `restoring` 并发去重；失败清理；
- `wait_agent`：命中（存在未消费完成/收件箱 seq 变化）返回 timed_out=false；超时返回 timed_out=true；范围校验错误码；
- 工具级真实 ChannelBackend 往返测试；schema/golden/手册同步；既有 phase-0/interjection/goal 回归全绿。
- 回滚：新命令/工具/事件独立新增；移除工具注册与命令臂即可回滚，不影响既有路径。


## 4. 只读审计修订（2026-12-22，assertion-checker REJECT 后修订）

审计发现与处置：
- **B1 终态泄漏**：`InterruptTurn` 取消后 `handle_request.rs` 会按 Cancelled 进终态。修订：`handle_request` 在 `await prompt_rx` 后先检查 coordinator `take_interrupted(id)`；命中则**park**：不进 `move_to_completed`、不发 `SubagentFinished`/完成通知，保留 child handle；后续 wake 由 park 循环负责（见下）。
- **B2 轮末 auto-start**：`run_loop` 轮末无条件 `flush_stranded_interjections` + `maybe_start_running_task`，且 `pending_interjections` 非空会立刻起下一轮。修订：`SessionActor` 新增 `parked_after_interrupt: AtomicBool`；`SessionCommand::InterruptTurn` 置 true 并调用 `cancel_running_task`（保留 `pending_interjections` 清空例外）；轮末 completion 分支若 `parked_after_interrupt` 为 true 则跳过 flush/auto-start；下一次 `SessionCommand::Prompt` 清该 flag。
- **B3 唤醒监督**：park 后不再依赖子会话自发 AgentMessage。修订：`handle_request` park 循环创建 `mpsc::UnboundedSender<String>` 注册到 coordinator `idle_wake` map；`send_message_to` 对 idle 目标改发 wake text 给该 sender（返回 `Delivered{status:"idle"}`），park 循环收到后向 child_handle 发 `SessionCommand::Prompt`（带 respond_to），await 结果；结果再次 interrupt → 继续 park；成功/失败/取消 → 走原有终态逻辑（`move_to_completed` + 通知）。这样终态通知/用量账本仍由原 handle_request 监督。
- **B4 drain 死锁**：`wait_agent` 与自动恢复一律在 `subagent_coordinator.rs` 内 `spawn_local` 执行，不阻塞顺序事件循环（沿用 Query/Spawn 臂模式）。
- **B5 账本/活性**：park/idle 时不保留 `parent_prompt_id`（置 None，避免 `outstanding_for_prompt` 计入）且 `sync_running_gauge` 仅计 pending+active-not-idle（idle 不计入 running gauge）；idle TTL 驱逐/Shutdown 前先 evict。
- **B8 schema 预算**：不无记录突破。决策：新增 interrupt/wait/name/fork 后统一实测，压缩新工具描述至最简；若仍超 7000，按记录在 `prefix_budget.rs` 上调 `SCHEMA_BUDGET_TOKENS`（目标 ≤7400，总前缀 ≤8500 不变），并同步 ledger 条目/golden/手册/unattended-decisions；本规格批准该记录化调整（替代 T3 SPEC GAP 的指挥官裁定）。
- **B10 自动恢复边界**：仅对 terminal status 白名单 `completed|failed|cancelled|closed` 触发；`initializing` 不恢复；`restoring: HashSet<old_id>` 串行化（并发第二次返回 `NotRunning{status:"restoring"}`）；恢复请求显式复用/重绑原 name（coordinator `rebind_name` 处理旧 owner），生成新 id，`resume_from=old_id`，`runtime_overrides` 复用源 persona/model pin 由 resume 校验；恢复失败清 restoring 并释放新 name。
- **E4 cancel 极性/trigger**：`InterruptTurn` 臂调用 `cancel_running_task(cancel_subagents=false, kill_background_tasks=false, trigger="interrupt_turn")`（保持后台任务、仅停当前轮），并在 completion 结果中保留 trigger；park 判定以 coordinator interrupted 标记为准。
- **E5 跨树作用域**：`interrupt`/`wait` 均带 `parent_session_id` 作用域；目标必须在调用者作用域内，否则 `subagent_not_found`。
- **E6 wait 语义**：明确为**增量等待**：wait 开始时记录 `inbox_seq` 基线；仅当等待期间（或基线之后已有未读）seq 增加才返回 `Input`；超时返回 `TimedOut`；非消费。共享 `Arc<AtomicU64> inbox_seq` + `Arc<Notify>` 由 coordinator 持有，在 `record_completion` 与子→root 消息投递时自增并 notify（父 pending_interjections 事件源经 MvpAgent 注入 `notify_inbox` 调用点；本阶段实现 completion + agent message 两类，文档说明）。
- **WARN1**：仅 terminal 状态触发恢复；`initializing` 维持 NotRunning。
- **WARN2**：TTL 驱逐将 idle tracker 移入 `completed`（合成 cancelled result）并写 meta（若已有）后再移除/关闭 child；`resolve_target` 对 disk-only 目标由 drainer 在 `NotFound` 时查磁盘 meta 触发恢复（阶段 2 实现可选）→ 本实现 evict 保留在 completed 供匹配。
- **WARN7**：`inbox_seq` 不入 `SessionHandle`，由 coordinator 持有并暴露 `inbox_handle()`；完成/消息投递点调用 `bump_inbox()`。

## 5. 最终实现边界（与验收对应）

- 新增 `interrupt_subagent`/`wait_agent` 工具、`SubagentEvent::{Interrupt, WaitInput}`、`SubagentBackend::{interrupt, wait_input}`；
- 测试：真实 run_session `InterruptTurn` 保留 pending_interjections 且不自动起下一轮（park gate）；coordinator interrupt→idle→wake deliver→evict TTL；restore request builder + restoring 去重 + name rebind；wait helper hit/timeout + tool 范围校验与 ChannelBackend 往返。
