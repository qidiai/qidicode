# P1-T4 后续完善路线图（v5，已按 2026-12-22 审计与复审修订）

> 基线：2026-12-22，T4 最小切片已实现（`send_subagent_message`/`list_subagents`），细对比见 `docs/fix-plans/2026-12-22-p1-t4-dsh-subagent-comparison.md`。
> v4/v5 修订依据：`G:\qidiwork-docs-working-tree\审计评审\2026-12-22-P1-T4完善路线图-审计.md`（REVISE，5 阻断 + 5 重要项）。
> 原则：小步增量；每步带真实测试（`env -u QIDI_TOOL_RESULT_REDUCER`）、受影响 crate 全量测试与 schema/golden/手册同步；构建并发 `-j 2/3`；每个阶段有明确 rollback。

## 0. 已裁决的决策点（v4/v5 修订）

| 决策 | 结论 | 依据/理由 |
|---|---|---|
| 根代理名字 | 新定义固定常量 `SUBAGENT_PARENT_SENDER_NAME = "main"`（定义见 `crates/codegen/cf-tools/src/implementations/qidi_build/task/types.rs:703`）（不再引用 dsh 的 `lead`）；后续若支持命名可覆盖 | qidicode 无根名概念；避免虚构 `lead` |
| 容量口径（阶段 1） | **保持现有进程级全局 `max_concurrent`（默认 10，`QIDI_MAX_CONCURRENT_SUBAGENTS`）**；`list_subagents` 上报本父会话占用的 `running`（该父会话 pending+active 数）与全局 `limit`，响应标注 `capacity_scope:"global"`；按 root 分池推迟到阶段 3 单独决策 | `SubagentCoordinator` 由 `MvpAgent` 单实例持有跨多 session（`mvp_agent/mod.rs:873,674-678`），`check_concurrent_limit` 全局计数（`coordinator_lifecycle.rs:41-60`） |
| 阶段 0 消息通道 | 新增独立 `SessionCommand::AgentMessage { sender_name, text, message_id }` 路径，不复用人类 `Interject` 的格式/来源；运行中入同一 pending interjection 缓冲但携带 `AgentMessage` source（下次安全点 drain），空闲时走 fallback prompt（origin=`AgentMessage`，prompt_id 前缀 `agent-message-fallback-`） | 人类插话字节格式 `The user sent a message while you were working:` 保持不变（人类格式 `format.rs:31-37`，既有测试 `format.rs:60-80` 锁定）；避免回放/UI 把 agent 消息误记为用户 |
| 子代理初始任务前缀 | 子代理首条任务同样以 `Agent main sent a message: ` 前缀呈现（在 `handle_request.rs` 构造子会话 prompt 时加；子代理 prompt 测试同步更新，受 `agent_message_header` 前缀单源 + sender 名常量单源） | 对齐 dsh 消息作者语义 |
| 子代理身份上下文 | ① 子代理模板声明由 main agent 委派与 `Agent main sent a message:` 约定；② spawn 期注入动态 `<system-reminder>`，写入真实运行时 parent session id、child session id（`StartupHints` 无 `subagent_id`；阶段 3 若需按 `subagent_id` 寻址另注入）、subagent_type 与 sender `main`（不写 dsh 的 `lead`）。仅 `PromptAudience::Subagent` / `is_subagent`，不影响 Primary prefix_budget fixture | `PromptAudience` 默认 Primary（`context.rs:69-77`）；`StartupHints.parent_session_id/subagent_type/is_subagent`（`acp_types.rs:594-621`） |
| 阶段 1 名称字段 | **暂不加入 `spawn_subagent` schema**（6994/7000 仅余 6 token）；先做无 schema 变更的容量/磁盘回退；名称切片单列，开工前须先做预算测算并在 `prefix_budget.rs`/golden/手册/ledger 记录（可压缩描述或经记录后上调 `SCHEMA_BUDGET_TOKENS`，不得无记录突破） | 审计阻断项 F5/C3 |
| fork 工具面（阶段 4） | 开放前必须新增「verbatim fork 工具面过滤」：从 `parent_tool_snapshot` 中剔除子级不允许工具（至少 `spawn_subagent`/`wait_commands_or_subagents`/`send_subagent_message`/`list_subagents`/`qidi_build:CreateGoal`/`qidi_build:GetGoal` 及 future 控制工具），并加 builder/session 测试断言子级 `tool_definitions` 不含父专属工具 | 现 verbatim fork 用 `forked_tool_override` 直接替换子会话 `effective_tools`（`handle_request.rs:1113`、`turn.rs:1863-1868`） |
| 阶段 2 开工门槛 | 阶段 2 另写规格（状态机/`Cancel` keepInbox/`SubagentFinished` 时机/TTL/并发锁/`wait_agent` 事件源）并完成只读审计后才改代码 | 单轮→多轮驻留生命周期改动大（审计 F3/C6/C7） |

## 阶段 0（先行实施；语义正确性）

**目标**：父子消息区分于人类消息，子代理具备最小身份上下文，回执含 `messageId`。

### 实现清单
1. **`cf-interjection-core`**
   - 保持 `format_interjection()` 人类路径字节不变；
   - 新增 `agent_message_header(sender_name)` 与 `format_agent_message(sender_name, text) -> String`：`Agent {sender} sent a message:\n<user_query>\n{text}\n</user_query>`（header 单源）。
   - `PendingInterjection` 增加来源标识（`source: PendingInterjectionSource::{User, AgentMessage{sender_name}}`；全部 15 处结构体字面量逐一显式赋值，不依赖 Default）；`drain_formatted` 按来源选择 formatter；摘要截断规则沿用 `LARGE_PROMPT_THRESHOLD`。
   - 单测：人类路径输出与原测试逐字节一致；agent 路径前缀正确、中文原文保留、不出现 `The user sent a message`。
2. **`cf-shell`**
   - `SessionCommand` 新增 `AgentMessage { sender_name: String, text: String, message_id: String }`；`run_loop.rs` 处理：
     - `turn_running`（`current_prompt_id` 存在）→ push `PendingInterjection{ source: Agent{..}, text, attachments: vec![] }`（不取消、不清邮箱、不发 Cancel/Shutdown）；
     - 空闲 → `queue_interjection_fallback_prompt` 变体（内部可改造为接受 source/prompt_id 前缀），`origin` 新增 `PromptOrigin::AgentMessage`（若枚举可扩展；否则用独立前缀 + 更新 origin 映射表），再 `maybe_start_running_task`；
     - 广播/落盘：人类 `x.ai/session/interjection` 行为不变；**agent 消息不发人类 interjection 广播、不发 `Event::Interjected`（避免污染 user-steer trace 口径；子会话通常无前端）**；持久化/回放经 `ConversationItem`/turn 来源保留。
   - `user_echo_mode`：新前缀 `agent-message-fallback-` 显式返回 `PersistOnly`（不依赖 `_ => Broadcast`）。
   - `PendingInterjection` 来源字段命名 `PendingInterjectionSource`（与 `cf-file-utils::InterjectionSource{Direct,Queue}` 不同轴，注释说明）；**逐一更新 15 处结构体字面量**（`run_loop.rs`、`tool_calls.rs`、`buffer.rs` 测试、`interjection_actor_tests.rs`、`interjection_tests.rs`），不依赖 Default。
   - `AgentMessage.message_id` 为工具回执 ID（UUID v7），与人类 `SessionCommand::Interject.id`（客户端 interjectionId 去重）不同轴，文档写明。
   - `coordinator_query.rs::send_message_to` 改为发 `SessionCommand::AgentMessage { sender_name: SUBAGENT_PARENT_SENDER_NAME.into(), text, message_id }`；`SubagentMessageOutcome::Delivered` 增加 `message_id: String`（本地生成 UUID v7）。
   - `handle_request.rs` 子代理首条 prompt 加 `Agent main sent a message: ` 前缀（`agent_message_header` 单源；确认不影响 structured/prompt 测试或同步更新）。
   - 子代理身份上下文：子代理模板声明 main agent 委派与消息约定；`spawn.rs` 对 `is_subagent` 会话注入 `<system-reminder>`（真实 `parent_session_id`、子会话 session id、`subagent_type`、sender `main`；`StartupHints` 无 `subagent_id`，阶段 3 按 `subagent_id` 寻址另注入），不注入 Primary；`spawn.rs`/`context.rs` 单测锁定无 `lead`。
3. **`cf-tools/subagent_control`**：`Delivered` 回执 JSON 增加 `message_id`（保留 `ok/subagent_id/status/delivery` 兼容）；单元测试更新。
4. **`cf-pager` 文档**：`25-tool-usage-reference.md` / `send_subagent_message` 节补 `message_id` 与消息来源说明；**若未来广播 agent 消息，pager `handle_interjection` 必须按 source 区分渲染并加 acp_handler 测试**（本阶段不广播，不改 pager 代码）。
5. **验收**
   - 真实通道/actor 测试：运行中发送 `"请补测试"` → 子会话下一步输入为 `Agent main sent a message:` 包装、**不含** `The user sent a message`，`cmd_rx` 无 Cancel/Shutdown/第二命令；
   - 空闲分支：`current_prompt_id=None` → fallback prompt 进入队列并启动轮次，来源不是 User 语义；
   - 人类 `Interject` 回归：原有 `interjection_actor_tests`/`interjection_tests`/`format.rs` 测试全绿（字节不变）；
   - 子代理 prompt 测试断言身份行存在且 Primary 不含该行；`prefix_budget` 6 passed（Primary fixture 不变）。
   - 受影响 crate 测试：`cargo test -p cf-interjection-core`、`cargo test -p cf-chat-state --lib`（如涉及类型）、`cargo test -p cf-tools --lib subagent_control`、`cargo test -p cf-shell --lib` 目标过滤（subagent/interjection/goal_auto/goal_control 等）、`cargo test -p cf-agent --lib`、`cargo test -p cf-pager --lib docs`。
   - **rollback**：阶段 0 改动集中在新增命令/字段与分支，若审核不通过可按文件 revert（保留人类路径测试作回归锚）。

## 阶段 1（无 schema 变更的名单/观测补全）

1. `list_subagents` 响应增加：
   - `capacity: { running: <本父会话 pending+active 数>, limit: <coordinator max_concurrent>, scope: "global" }`（决策见 §0）；
   - `root: { name: "main", status: "running" }`（或等价顶层字段，文档明确 root 不占容量）；
   - 磁盘回退：completed 内存 30 分钟 TTL 淘汰后，从 `{parent_session_dir}/subagents/{id}/meta.json` 读取（仅 `parent_session_id` 匹配本会话、去重优先内存、损坏 meta 跳过并 `warn!`，路径不越界；复用 `reconcile_orphaned_subagents`（`subagent/mod.rs:2851-2945`）既有校验/损坏处理写法）；`description`/`subagent_type`/`status` 来自 meta；按 `subagent_id` 排序。
2. 名称/寻址切片（**单独 gate**）：进入前先做 schema 预算测算（目标 ≤7000；若超先压缩描述，仍超则记录理由后最小上调 `SCHEMA_BUDGET_TOKENS` 并同步 ledger/golden/`25-tool-usage-reference.md` 注释）。命名规则 `^[a-z][a-z0-9-]{0,31}$`、禁 `main`/`lead`、父会话内唯一；admission 前同步 reserve/release（防并发重名）；`send_subagent_message`/`list_subagents` 的 `subagent_id` 字段按「ID 或名称」解析（文档写明），同名/非法/已占用返回稳定错误码。
3. **验收**：真实测试（capacity 只统计本父会话、磁盘回退越过 TTL、损坏 meta 降级 warn、名称并发冲突/预留释放）；`prefix_budget`/golden/手册同步；`cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 2` + 各 crate 定向测试。
4. **rollback**：分两步（无 schema 的 list 增强；名称切片），各自可独立 revert。

## 阶段 2（生命周期：interrupt + 空闲驻留 + 自动恢复 + wait_agent；先规格后实现）

**开工门槛**：另写 `docs/fix-plans/...-t4-phase2-lifecycle-spec.md` 并完成只读审计；规格必须包含：
- 子会话状态机（`pending → active(running) → idle(resident) → completed/closed/cancelled`），以及 idle 驻留的 TTL、容量占用（`pending+active+idle` 计费）、驱逐策略与 `SubagentFinished` 仅终态触发；
- `Cancel`/interrupt 改造：当前 `SessionCommand::Cancel` 清空 `pending_interjections`（`run_loop.rs:442`），需新增/改造 interrupt 命令保留邮箱（`keepInbox`）、只停当前轮、后代继续（若 depth>1 后）、返回 accepted 不等待静止；
- `send_subagent_message` 对已完成目标自动恢复（对齐 dsh `restoreTarget`）：仅恢复目标、创建祖先不激活、从 `completed`/磁盘 meta 重建（复用 `resume_from` 管线）、同目标并发发送用锁串行化（防重复恢复）、失败释放名额与错误码；
- `wait_agent({timeout_ms})`：明确事件源（agent 消息、子代理完成通知、用户 steer）、订阅/取消释放、非消费语义与 `timedOut` 返回、超时范围 10000–3600000ms；
- 每个新门控的假阴性推演（R-009）：interrupt 期间完成竞态、恢复时目标已再次运行、容量满、父会话关闭。
1. 实现后补充真实测试（运行中→interrupt→idle→send 唤醒、已完成→自动恢复、wait 命中/超时、取消保留邮箱）。
2. **验收**：`cf-shell --lib` 定向 + goal 回归 + `cargo check` 四 crate；rollback 依赖新增命令分支可关闭。

## 阶段 3（协作树与跨会话共享上下文）

1. **双向控制与授权**：`send_subagent_message`/`list_subagents` 对 `PromptAudience::Subagent` 可配置开放；发送方必须是精确在线 sender、与目标同 root 树且非自身；root 名 `main`，子级名称/路径（依赖 depth 配置：先定义 depth=1 时单段名称，再决定是否支持嵌套 `reviewer/checker`）。同步调整 T4 primary 过滤与 builder/授权测试，记录 schema/prompt 预算影响。
2. **跨会话 `session-reference`（独立切片）**：另写规格；要求 `@label`/`dsh-session:` mention → 第二条 user 消息 `## Referenced sessions`，来源不可信固定警告、只投影文本、`<` 转义、每条最多 N 引用、字节预算截断、omitted 统计与可选 spill、拒绝自引用；qidicode 无 `sessionQuery`，需走现有 storage/session 读取并加安全测试（防 prompt injection/越界）。评审通过再实现。
3. **深度/容量**：`MAX_SUBAGENT_DEPTH` 改配置（默认仍 1）需全仓核常量消费点（R-001）；树级容量池改造单列决策并过测试。
4. **验收**：双向消息真实通道测试、自发送/跨树拒绝、名称解析、session-reference 安全/预算测试；`cargo check` + 受影响测试 + 手册/golden。

## 阶段 4（可选对齐项）

- **fork 工具面**：先完成 §0 的 `parent_tool_snapshot` 过滤与测试——**按子级允许工具集白名单过滤**（参考 builder 现有子代理工具面构造，黑名单仅兜底），再评估暴露 `subagent_fork`/fork 参数；schema 预算先测算；是否保留 80% 摘要降级需决策。
- **明确不移植**：dsh `list_agents` 的 `corrupt/unsupported/unavailable` 诊断行、one-shot/external 子级语义（qidicode 无对应物），在对比文档/手册中标注。
- **完成通知细节**：若子级最后动作是向父级发消息则省略收尾文本；结构化结果/诊断透传。
- 每项单独测试 + 文档；不阻塞阶段 0/1。

## 通用验收门（每阶段执行）

1. `env -u QIDI_TOOL_RESULT_REDUCER cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 2` exit 0。
2. 受影响 crate 定向/全量测试：`cf-interjection-core`（阶段 0/2 起）、`cf-tools` `subagent_control`/`goal_control`、`cf-agent` `--lib` + `prefix_budget`、`cf-shell` `t4_send_message`/goal 系列/相关 actor 测试、`cf-pager` `docs`。
3. 工具 schema/文档变更同步：`prefix_budget.rs`、`defs_signature.json`、`25-tool-usage-reference.md`；数字按最终实测重算。
4. 日志与改动落入 `docs/fix-plans/` 或 `{SCRATCH}`；未 commit、未 push；不触碰既有用户脏改动。

## 变更记录

- 2026-12-22 v5：按 v4 复审回执修正文档事实：符号名 `SUBAGENT_PARENT_SENDER_NAME`、`PendingInterjectionSource`/去 Default 表述、构造点数 15、`format.rs`/`turn.rs`/`subagent/mod.rs` 行号、身份上下文注入 child session id 说明；新增 `agent_message_header` 单源 helper。
- 2026-12-22 v4：阶段 0 实施将子代理身份上下文拆为「模板声明 + spawn 期动态运行身份（真实 parent/child id、subagent_type）」；不写死 dsh `lead`。
- 2026-12-22 v3：并入只读复审 6 项非阻断建议（不广播/不发 Event::Interjected、user_echo_mode 显式 PersistOnly、15 处构造点逐一更新、PendingInterjectionSource 命名轴向、fork 白名单过滤、磁盘回退复用既有 helper、format.rs 行号勘误）。
- 2026-12-22 v2：响应审计报告修订——定义 `main` 根名；容量保持全局并显式上报口径；阶段 0 改用独立 `AgentMessage` 通道并保护人类路径；名称切片加 schema 预算 gate；fork 工具面加父工具集过滤前置；阶段 2 加规格/只读审计门槛与状态机/并发/TTL/wait 事件源要求；补齐受影响 crate 测试与各阶段 rollback。
