# P1-T3 规格书：create_goal / get_goal 工具（模型可从中文自然语言直接建立目标）

> 日期：2026-12-21　　基线：`main` @ `e1253608` + 已验收 T1/T2 工作区改动
> 用户授权："可以,批准干活,编码手苦力模型qidi-fast" + "批准"（2026-12-21 本会话，批准包含"补 T3 create_goal/get_goal"）
> 前置：T1（unattended）、T2（中文 heuristic auto_enter + 审计继续）已实现并通过定向测试；
> ⚠️ `crates/codegen/cf-tools/` 下 `implementations/qidi_build/mod.rs`、`registry/types.rs`、`types/mod.rs` 有**既有未提交并行改动**（`read_evidence`/`tool_result_reducer`，2026-12-15）。本任务允许在这些文件上**增量追加**，但**绝对不得回滚/覆盖/重排/删除**既有改动；每次改动前保存副本，改完核对既有 hunk 仍在。

---

## 任务编号 T3 — `create_goal` / `get_goal` 模型工具

### 背景

T2 的 `auto_enter=heuristic` 已能用确定性规则让常见中文任务自动进入目标模式，但需要模型自己理解语义的请求仍缺 dsh 的 `create_goal` 工具。新增两个工具后：用户在任意会话用中文/英文自然语言下达多步目标时，模型可主动 `create_goal` 进入目标模式；`auto_enter="model"` 也从“临时映射 heuristic”变为真正的模型推断档。

### 改动范围

只允许修改/新增以下文件：
- 新增：`crates/codegen/cf-tools/src/implementations/qidi_build/goal_control/mod.rs`（两个工具 + 通道/数据类型）
- 修改（含既有脏改动，必须保留其 hunk）：
  - `crates/codegen/cf-tools/src/implementations/qidi_build/mod.rs`
  - `crates/codegen/cf-tools/src/registry/types.rs`
  - `crates/codegen/cf-tools/src/types/mod.rs`
  - `crates/codegen/cf-tools/src/types/output.rs`（**强制**：`ToolOutput` 加 `CreateGoal(CreateGoalOutput)` / `GetGoal(GetGoalOutput)` 变体并补 `summary()` 臂）
  - `crates/codegen/cf-tools/src/types/tool_io.rs`（**强制**：`ToolInput` 加 `CreateGoal(CreateGoalInput)` / `GetGoal(GetGoalInput)`，`derive_more::From` 同 UpdateGoal 模式）
  - `crates/codegen/cf-tools/src/normalization.rs`（**强制**：exhaustive match 补两臂）
  - `crates/codegen/cf-tools/src/reminders/task_completion.rs`（**强制**：exhaustive match 补两臂）
  - `crates/codegen/cf-tools/src/types/slash_commands.rs`（新常量）
- `crates/codegen/cf-agent/src/builder.rs`（`prompt_audience != Primary` 时过滤掉这两个工具，id 必须为 `QidiBuild:qidi_build:CreateGoal` / `QidiBuild:qidi_build:GetGoal`；测试断言工具名集合不含 create_goal/get_goal）
- `crates/codegen/cf-agent/src/config.rs`（在包含 UpdateGoal 的 preset 列表中登记新工具：default / concise / hashline）；**登记顺序必须在 `UpdateGoalTool` 之后**（`FinalizedToolset` 的 kind→name 首次写入生效，保证 `tool_for_kind(ToolKind::GoalUpdate)` 仍为 UpdateGoal；加断言测试）
- `crates/codegen/cf-agent/tests/prefix_budget.rs`（`PER_TOOL_TOKEN_CEILING` 29→31，按字母序在 `qidi_build:SchedulerCreate` 前插入 `qidi_build:CreateGoal` / `qidi_build:GetGoal`；上限按 `ceil(measured×1.1)`；实测 schema 基线 6563 / 门限 7000，余量仅约 437 tokens，两个新工具 description/schema 必须压缩并回执报实测值）
- `crates/codegen/cf-agent/tests/data/defs_signature.json`（按仓库流程更新基线；见下）
- `crates/codegen/cf-shell/src/agent/config.rs`（`GoalAutoEnter::Model` + 解析/resolver 单测更新）
- `crates/codegen/cf-shell/src/session/acp_session.rs`（新增 `goal_control_rx/tx` 字段与模块测试注册；补测试夹具）
- `crates/codegen/cf-shell/src/session/acp_conversion.rs`（**强制**：把 `ToolOutput::CreateGoal(_)`/`ToolOutput::GetGoal(_)` 加入约 :620 的合并臂（与 UpdateGoal 并列），否则输出落到 `_ => None` 静默不产 Completed 更新）
- `crates/codegen/cf-pager/docs/user-guide/25-tool-usage-reference.md`（新增 `## create_goal`、`## get_goal` 小节；若 `crates/codegen/cf-pager/src/docs.rs` 及其测试需要同步计数/断言，允许最小改动）
- `crates/codegen/cf-shell/src/session/acp_session_impl/spawn.rs`（建立 channel、drainer、注册 `GoalControlHandle`、补字段）
- `crates/codegen/cf-shell/src/session/acp_session_impl/goal_support.rs`（`handle_goal_control` 实现 + `auto_enter=Model` hook 分支）
- `crates/codegen/cf-shell/src/session/acp_session_impl/model_switch.rs`（rebuild 后重新注册 `GoalControlHandle`）
- `crates/codegen/cf-shell/src/session/acp_session_impl/types.rs`（仅若需要新增 command/envelope 类型）
- 测试夹具文件：全仓 grep `goal_update_rx:` / `SessionActor {` 补齐新字段默认值（`goal_control_rx: RefCell::new(Some(unbounded_channel().1))` 或按现有模式），至少 `acp_session_tests/support.rs`、`acp_session_tests/cancel_running_task_tests.rs`、`acp_session_tests/idle_resume_tests.rs`、`acp_session_tests/inline_auto_compact_flow_tests.rs`、`acp_session_tests/memory_config_tests.rs`、`acp_session_tests/replay_buffer_send_update_tests.rs`、`session/compaction.rs`、`goal_*` 测试。
- 新增测试文件：`crates/codegen/cf-shell/src/session/acp_session_tests/goal/goal_control_tools_tests.rs`
- `crates/codegen/cf-shell/src/agent/config.rs` 中 `GoalAutoEnter` 相关既有测试（把 `"model"` 期望从 Heuristic 改为 Model）

明确不要动：`AGENTS.md`、`docs/` 其他文件、`cf-telemetry` 等既有脏文件、不加依赖、不 commit、不做 T4/P2（max_goal_rounds 等）。

### 功能规格

#### 1) 工具与通道（cf-tools）

在 `qidi_build/goal_control/mod.rs`（或等价单模块）定义：

- 常量（同步到 `types/slash_commands.rs` 与 `types/mod.rs` 导出）：
  - `CREATE_GOAL_TOOL_NAME = "qidi_build:CreateGoal"`
  - `GET_GOAL_TOOL_NAME = "qidi_build:GetGoal"`
- `CreateGoalInput { objective: String }`：
  - schema description 明确（英文即可，模型可中文）：在用户以任意语言直接给出清晰的多步/持续目标且当前无目标时调用；不要为简单问答创建；`objective` 必须原样保留用户目标文本（包括中文，不翻译不改写）。
  - 非空校验（trim 后为空返回 ToolError kind `goal_objective_empty`）；trim 后 > 4000 chars 拒绝 `goal_objective_too_long`（objective 存 trim 后原文）。
- `GetGoalInput {}`（可空结构）。
- 输出：两者 `ToolOutput` 风格 JSON compact，经 `summary: String` 返回（像 UpdateGoalOutput）：
  - 成功（合法 compact JSON，**不拼接非 JSON 文本**）：
    - create：`{"ok":true,"goal":{"id":"...","objective":"...","status":"active|paused|blocked|complete|...","phase":"idle|planning|executing","total_worker_rounds":N,"total_verify_rounds":M},"hint":"Goal active. Continue working in this turn; use update_goal(completed=true) only when verified."}`；
    - get 有 goal：`{"goal":{"id":"...","objective":"...","status":"...","phase":"...","total_worker_rounds":N,"total_verify_rounds":M}}`；无 goal：`{"goal":null}`（get 不含 `hint`）；
  - 失败通过 `ToolError::custom(code, detail)`：`goal_control_harness_disabled`、`goal_create_not_human_turn`、`goal_create_already_exists`（detail 含当前 status/objective）、`goal_control_no_ack`、`goal_channel_closed` 等。
- 通道（放进 Resources，ephemeral 资源）：
  ```rust
  pub struct GoalControlHandle(pub tokio::sync::mpsc::UnboundedSender<GoalControlEnvelope>);
  pub enum GoalControlRequest { Create { objective: String }, Get }
  pub struct GoalSnapshot { pub id: String, pub objective: String, pub status: String, pub phase: String, pub total_worker_rounds: u32, pub total_verify_rounds: u32 }
  pub enum GoalControlAck {
      Created(GoalSnapshot),
      Snapshot(Option<GoalSnapshot>),
      Rejected { kind: &'static str, detail: String },
  }
  pub type GoalControlEnvelope = (GoalControlRequest, tokio::sync::oneshot::Sender<GoalControlAck>);
  ```
- `CreateGoalTool` / `GetGoalTool` 实现 `ToolMetadata`（`ToolKind::GoalUpdate` 复用，避免扩枚举）、`Tool`：
  - `requires_expr() = Expr::True`（可用性由工具集/运行时校验）；
  - `capabilities`: `is_read_only = true`（两者都不直接写文件；`create_goal` 的副作用为内部状态），`tool_scope = Some(ToolScope::Read)`（同 UpdateGoal）；
  - `run()` 从 `shared_resources` 取 `GoalControlHandle`，发送请求并 await ack（参考 `update_goal/mod.rs` 的发送/等待/超时缺失报 `goal_control_no_ack` 模式）；`create_goal` 校验 objective 空/超长在发送前即可报错。
- 注册：
  - `registry/types.rs`：`b.register::<qidi_build::CreateGoalTool>(); b.register::<qidi_build::GetGoalTool>();`（紧跟 UpdateGoal，保留既有 `read_evidence` 等改动）；
  - `qidi_build/mod.rs`：`pub mod goal_control;` + pub use 工具/常量；
  - `types/mod.rs`：按 `UPDATE_GOAL_TOOL_NAME` 模式导出新常量；
  - 强制同步清单（不得省略，详见文件清单与 §1）：`types/output.rs`（ToolOutput 变体 + `summary()`）、`types/tool_io.rs`（ToolInput 变体）、`normalization.rs`、`reminders/task_completion.rs`、`crates/codegen/cf-shell/src/session/acp_conversion.rs`（约 :620 与 UpdateGoal 并列的合并臂，该文件有 `_ => None` 通配，编译不会报错，必须显式添加）。不允许为此改动无关逻辑。
  - `cf-agent/src/config.rs` 三处包含 `UpdateGoalTool` 的 preset（default/concise/hashline）加入 `CreateGoalTool`、`GetGoalTool`。

#### 2) 权限与运行时（cf-shell）

- `GoalAutoEnter` 增加 `Model` 变体（`#[derive(Clone,Copy,Debug,PartialEq,Eq)]`）：
  - `parse_goal_auto_enter` / `recognize_goal_auto_enter`: `"model"` → `GoalAutoEnter::Model`（不再映射 Heuristic）；其余保持不变（off/heuristic/always/非法→Off）。
  - `resolve_goal_auto_enter` 不变逻辑（env 合法值优先，非法回落 config；config 非法→Off；默认 unattended?Heuristic:Off）。
  - `maybe_auto_enter_goal_from_prompt`: `Model` 与 `Off` 一样**不做确定性自动创建**（由模型收到工具后自行调用 `create_goal`）；其余分支不变。
  - 更新既有单测：`parse_goal_auto_enter("model")` 期望 `GoalAutoEnter::Model`；凡是把 model 当 Heuristic 的断言改掉。
- 根 agent 限定：`AgentBuilder` 在 `prompt_audience != PromptAudience::Primary`（即 subagent）时，从 `tool_config.tools` retain 掉真实 ToolConfig id `QidiBuild:qidi_build:CreateGoal` / `QidiBuild:qidi_build:GetGoal`（`ToolId` 为不透明字符串 `qidi_build:CreateGoal`，`ToolConfig.id` 再带一层命名空间 `QidiBuild:`，见 `registry/types.rs:244-251, 2557-2560`）；默认 Primary 保留。新增 builder 单测：subagent 工具名集合不含 `create_goal`/`get_goal`，Primary 含。
  - 注：若实际 `PromptAudience` 枚举/字段名不同，以代码为准并在回执记录。
- `SessionActor` 新字段：
  - `pub(crate) goal_control_rx: RefCell<Option<UnboundedReceiver<GoalControlEnvelope>>>`
  - `pub(crate) goal_control_tx: UnboundedSender<GoalControlEnvelope>`
  - `spawn.rs` 建 channel，存 tx/rx，启动 drainer task（与 `goal_update_rx` drainer 同模式）：
    ```rust
    while let Some((req, ack_tx)) = goal_control_rx.recv().await {
        let ack = drainer_session.handle_goal_control(req).await;
        let _ = ack_tx.send(ack);
    }
    ```
  - spawn 完成后（与 `GoalUpdateHandle` 注册同处）以及 `model_switch.rs` rebuild 路径都 `bridge.update_resource(GoalControlHandle(session.goal_control_tx.clone())).await;`；
  - 所有 `SessionActor` 测试字面量补字段：`goal_control_rx: RefCell::new(Some(tokio::sync::mpsc::unbounded_channel().1))` + `goal_control_tx: tokio::sync::mpsc::unbounded_channel().0`（或复用现有测试通道模式），务必全仓 grep `goal_update_rx:` 逐一补齐。
- `SessionActor::handle_goal_control(&self, req: GoalControlRequest) -> GoalControlAck`（放在 `goal_support.rs`）：
  - `Create { objective }`：
    1. 校验 `self.goal_enabled` 且 `self.goal_harness_enabled()`（或同步 tool names 后判断）；否则 `Rejected { kind: "goal_control_harness_disabled", ... }`；
    2. **直接人类回合校验**：读取 `self.current_prompt_id.lock()` 的 `Option<String>`；必须存在且 `PromptOrigin::from_prompt_id(pid) == PromptOrigin::User`；否则 `Rejected { kind: "goal_create_not_human_turn", detail: "create_goal requires a direct user turn" }`（需确认 SessionActor 字段类型是 `Arc<Mutex<Option<String>>>`/parking_lot 等，按实际代码取锁；若 `current_prompt_id` 为测试默认 None，则视为拒绝）；
    3. 空/超长 objective 校验（trim 后空 / chars>4000）——若工具层已校验，actor 仍防御性再拒 `goal_create_invalid_objective`；
    4. 当前 goal_tracker status 若为 `Some(Active | UserPaused | BackOffPaused | NoProgressPaused | InfraPaused | Blocked | BudgetLimited)` → `Rejected { kind: "goal_create_already_exists", detail: 含 status 与现有 objective }`，**不覆盖**；`None` 或 `Some(Complete)` 才允许创建；
    5. `let _reminder = self.setup_goal(&objective, None).await;`（objective 为 trim 后原文，保留中文；**语义定稿**：create_goal 工具调用发生在当前回合中，`setup_goal` 返回的 reminder 不直接注入当前 prompt；目标在本回合工具返回后保持 Active，当前回合结束时由既有 turn-end `run_goal_round_end` / `maybe_queue_goal_continuation`（`goal.rs:2171` 路径）注入续跑指令接管。工具成功结果的 summary 为合法 JSON，提示句放在 JSON 的 `hint` 字段（见 §1 输出契约：`"hint":"Goal active. Continue working in this turn; use update_goal(completed=true) only when verified."`））。集成测试必须断言：create_goal 成功后调用/走 turn-end 续跑路径确实产出 Continue/排队 GoalSummary（不能只断言 tracker 变 Active）。发送可见通知 `self.send_slash_command_output(&format!("已进入目标模式：{objective}")).await;`；返回 `GoalControlAck::Created(goal_snapshot)`，snapshot 从 `self.goal_tracker.lock().snapshot()` 取（goal_id/objective/status/phase snake/lowercase + total_worker_rounds/total_verify_rounds）。
  - `Get`：无权限限制；读取 `self.goal_tracker.lock().snapshot()`：`None` → `Snapshot(None)`；`Some(o)` → `Snapshot(Some(GoalSnapshot{...}))`；状态/phase 输出稳定小写字符串（status 用现有 wire 字符串如 `"active"`/`"user_paused"`/`"complete"` 等；phase 用 `"idle"`/`"planning"`/`"executing"`）。
  - 注意：`handle_goal_control` 不在 turn 内发生死锁 —— 它在独立 drainer task 中调用 `setup_goal`，返回 ack 给工具；`setup_goal` 内部会 emit GoalUpdated 等，同 `update_goal` drainer 模式。
- 系统提示/工具描述：`CreateGoalTool::description_template` 明确写“当用户用任意语言（含中文）直接给出清晰的多步/持续目标且当前无目标时调用；简单问答不要调用；objective 保留用户原文”。不改 base system prompt（避免 token/前缀预算变化），除非 `prefix_budget`/提示投影测试要求。

#### 3) schema 预算与 golden

- 运行 `RUSTC_WRAPPER='' cargo test -p cf-agent --test prefix_budget -j 4`；按仓库测试提示更新 `crates/codegen/cf-agent/tests/data/defs_signature.json`（仅新增这两个工具条目与必要描述签名；不得改动无关条目）。若 `SCHEMA_BUDGET_TOKENS`（`prefix_budget.rs:46` = 7000）超限：不得粗暴提高预算；优先压缩两工具 description/schema 至简洁（如 description 控制在 ~160 chars 内）并在回执说明；确需调整预算须先报告 SPEC GAP 等指挥官裁定。
- 若其他测试对 tool 列表/名称有断言（grep `UpdateGoal`/`ToolConfig::for_tool`），同步最小更新。

#### 4) 测试（至少覆盖）

- cf-tools 单测：tool id/name/canonical 显示（如 `qidi_build_CreateGoal`）、input 校验（空/超长/trim 保留中文原文）、无 handle 报错。
- cf-shell 集成测试（`goal_control_tools_tests.rs`，可复用 support / goal 测试夹具）：
  1. 无 goal + 当前 user turn（`current_prompt_id` 设为普通 prompt id）+ goal harness 可用 → `Create` 成功：GoalTracker status Active、objective 原文中文、返回 snapshot 字段正确、可见输出含“已进入目标模式”；
  2. 合成 prompt（`goal-summary-...` 等）或 `current_prompt_id=None` → `Create` 被拒 `goal_create_not_human_turn`，goal 不变；
  3. 已有 Active/Paused/Blocked/BudgetLimited goal → `Create` 被拒 `goal_create_already_exists` 且原 objective 不变；`Complete` 后允许重新创建；
  4. goal 开关/工具集不可用 → `goal_control_harness_disabled`；
  5. `Get`：无 goal → Snapshot(None)；有 goal → 字段与 tracker 一致（含中文 objective/full snapshot）；
  6. `CreateGoalTool`/`GetGoalTool` `run()` 走真实 Resource channel → actor ack 往返（至少一条端到端工具调用，断言返回 summary JSON 含 goal/objective）；参考 `goal_backoff_tests.rs` 中 UpdateGoal tool 的测试方式；
  7. subagent 过滤测试（cf-agent builder）：`PromptAudience::Subagent` 构建结果无 `create_goal`/`get_goal`，`Primary` 有；
  8. `GoalAutoEnter::Model`：`auto_enter="model"` 解析为 Model；`maybe_auto_enter_goal_from_prompt` 在 Model 下不自动创建（goal 仍 None），但 `create_goal` 工具路径可创建；
  9. T2 回归：`goal_auto` / `goal_backoff` / `goal_classifier` 关键过滤测试仍全绿；`resolve_goal_auto_enter` 更新后全绿。
- 自测命令（真实跑并贴输出；热 target `C:\qidi-cfshell-test`、`CARGO_PROFILE_TEST_DEBUG=0`、`RUSTC_WRAPPER=''`）：
  - `cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 4`
  - `cargo test -p cf-tools --lib -j 4 goal_control`
  - `cargo test -p cf-agent --lib -j 4 goal_control`（或对应新测试过滤词）
  - `cargo test -p cf-agent --test prefix_budget -j 4`
  - `cargo test -p cf-shell --lib -j 4 goal_control`
  - `cargo test -p cf-shell --lib -j 4 goal_auto`
  - `cargo test -p cf-shell --lib -j 4 resolve_goal_auto_enter`
  - `cargo test -p cf-shell --lib -j 4 goal_backoff`
  - `cargo test -p cf-shell --lib -j 4 goal_classifier`
  - 禁止运行/修改 `rustfmt` 整仓；格式化只针对本次新增/明确改动文件，且不可重排无关行。

### 问题定性

- **类问题**：goal 控制工具走统一 `GoalControlHandle`（一个资源 + request/ack 枚举），后续新增 goal 只读/写工具只加 request 变体与 tool 包装，不新建 channel；`auto_enter` 策略加 `Model` 枚举值不改 hook 结构。扩展成本：新增工具 = 一个 Tool 实现 + 一个 request 变体 + 注册。
- **反条款**：不扩展 `UpdateGoal` 语义混合创建；不把 create 权限只放在工具描述里（必须运行时校验 human turn）；不通过提高 schema 预算绕过约束。

### 被否方案

- 扩展 `UpdateGoalInput` 增加 create 字段：工具职责混杂、schema 膨胀，且 update_goal 在无 goal 时语义为拒绝 —— 否决。
- 只在 system prompt 让模型输出 `/goal` 文本：不会真正调用 `setup_goal`（slash 不会二次解析模型文本） —— 否决。
- 允许 subagent 创建 goal：违背“顶层人类请求才可建目标”，易被子代理滥用 —— 否决。

### 验收标准

- [ ] 任意语言（含中文）直接人类回合可通过 `create_goal` 创建目标，objective 保留原文、返回紧凑 JSON goal 快照、可见提示“已进入目标模式”、turn-end 续跑被正确注入/排队；已有未完成目标不覆盖；合成/子代理不可创建（回溯：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md` §3.1.1 create_goal 模型工具/模型从直接人类请求推断目标 + §2.2 G1；`docs/fix-plans/2026-12-21-p1-unattended-impl-spec.md` T2/T3 节及文首用户原话）。
- [ ] `get_goal` 无痛读取当前 goal（无 goal 返回 null）；工具注册/Canonical 名/输入输出枚举/acp_conversion 转换正确，既有未提交 cf-tools 改动完整保留（回溯：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md` §3.1.1 + AGENTS §0.2）。
- [ ] `auto_enter="model"` 解析为 Model，不再自动用 heuristic 代替；Model 档不触发确定性 hook，由模型调用 `create_goal`（回溯：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md` §3.1.1 model 档 + `2026-12-21-p1-unattended-impl-spec.md` T2 §1 model 映射与 T3 节）。
- [ ] subagent 工具面不含 create_goal/get_goal；Primary 含（回溯：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md` §3.1.1 权限："仅根 agent 当前轮次有直接人类消息时允许创建"）。
- [ ] `cargo check` 与上述定向测试（含 prefix_budget/golden）真实通过；schema 预算未超 7000 或事先获指挥官批准；`25-tool-usage-reference.md` 已同步两工具小节（回溯：AGENTS §14 改工具/schema → 同步 schema 预算、结构签名/golden、随包手册与专属测试；方案 §3.1.1/§3.2）。
- [ ] 未触碰/未改回滚任何既有未提交文件（`AGENTS.md`、`docs/`、`cf-telemetry`、cf-tools 既有 hunk 等）；未 commit（回溯：AGENTS §0.2/§9.4）。
