# P1-T4 细对比：dsh 子智能体控制面 vs qidicode 当前实现

> 日期：2026-12-22
> dsh 参考：`target/tmp/dsh-subagent-ref/`（`dsh-tool-subagent-control`、`dsh-subagent`、`dsh-tool-subagent`、`dsh-subagent-{fork,spawn}-in-process`）
> qidicode 实现：`crates/codegen/cf-tools/src/implementations/qidi_build/subagent_control/mod.rs`、`crates/codegen/cf-shell/src/agent/subagent/coordinator_query.rs`、`crates/codegen/cf-shell/src/agent/mvp_agent/subagent_coordinator.rs`、`crates/codegen/cf-agent/src/{config,builder}.rs`

## 1. 对照总表

| 维度 | dsh | qidicode（T4） | 结论 |
|---|---|---|---|
| 向运行中目标发消息 | `send_message({agent, message})`：运行时目标在**下一步**收 Steer；不取消当前轮；返回 `{messageId}` + 渲染 `message delivered to agent <agent>`（`dsh-tool-subagent-control/src/index.ts:45-86`、`dsh-subagent/src/manager.ts:582-596`） | `send_subagent_message({subagent_id, message})`：对 active tracker 的子会话 `cmd_tx` 发 `SessionCommand::Interject`，在安全点并入当前轮；返回紧凑 JSON `{"ok":true,"subagent_id","status":"running","delivery":"steer"}`（`subagent_control/mod.rs:213-280`；`coordinator_query.rs:361-403`） | **语义对齐**（下一步 steer、不重启不结束当前轮）；回执形状不同（无 `messageId`） |
| 向空闲/冷目标发消息 | 目标不驻留时只恢复该目标（其创建祖先保持离线），投递消息并开始轮次（`manager.ts:582-596, 1377-1400, 1423-1495`） | 已完成/失败/取消目标返回 `subagent_not_running`，提示 `spawn_subagent(resume_from: "<id>")`（`subagent_control/mod.rs:138-160`）；pending 返回 `initializing` | **能力等价但非自动**：dsh 一次调用自动恢复；qidicode 需要模型第二次调用 `spawn_subagent(resume_from)` |
| 发送方/接收方范围 | 在线 root（`lead`）或驻留可继续子代理均可；同树任意其他成员（含 root），不能发给自己；同一树授权（`manager.ts:576-595`） | 仅 Primary（根）可见并调用两控制工具；只能发给 coordinator 当前跟踪的子代理；子代理工具面被 builder 过滤（`builder.rs:855-865`） | **有意裁剪**：不支持子代理→父/兄弟/其他树成员 |
| 寻址方式 | 名称：`lead` / 路径 `reviewer/checker`（规则 `[a-z][a-z0-9-]{0,31}`、排除 `lead`），或 Session id；`resolveName` 只沿目录解析（`dsh-subagent/src/names.ts`、`list-children.ts:161-180`） | 仅 UUID `subagent_id`；无名称、无路径、无 root 自身条目 | **缺口**：无人类可读名称/树路径 |
| 名单工具 | `list_agents({})`：`{running, limit, agents}`；含 root `lead`、调用者、所有可达可继续后代；状态 `running`/`inactive` 或诊断 `corrupt`/`unsupported`/`unavailable`；省去一次性与外部子级（`list-agents.ts:44-109`） | `list_subagents({})`：`{ok, subagents:[{subagent_id,status,description,subagent_type}]}`；只列当前父会话 coordinator 内存中的 pending/active/completed；状态 `initializing`/`running`/`completed`/`failed`/`cancelled`，按 id 排序（`subagent_control/mod.rs:282-350`；`coordinator_query.rs:407-448`） | **部分对齐**：覆盖跟踪状态与描述；缺 root 行、容量 `running/limit`、诊断行、磁盘回退；30 分钟 TTL 后会从名单消失 |
| 中断工具 | `interrupt_agent({agent})`：只接受祖先调用方；本地只停当前轮、`keepInbox`（排队消息保留，后续 `send_message` 可继续），后代继续运行；外部执行永久停止；立即返回 `accepted`（`index.ts:122-158`、`manager.ts:218-254`） | 无 `interrupt_subagent`；已有 `kill_command_or_subagent` 是终止性子代理取消（可再 `resume_from`） | **缺口**：无「仅停当前轮、保留邮箱、可原地续聊」的中断语义 |
| 等待工具 | `wait_agent({timeout_ms})`：等待调用者下一步收件箱输入（agent 消息/完成通知/用户 steer），非消费，返回 `{timedOut}`；10000–3600000ms，默认 30000（`wait-agent.ts:84-131`） | 无收件箱等待工具；现有 `wait_commands_or_subagents` 是等待子代理完成（语义不同） | **缺口**（T4 非目标） |
| 消息标识/作者归属 | 每条 agent 消息加前缀 `Agent <sender-name> sent a message: `，落盘 source `kind: 'agent-message', form: 'relay', senderSessionId`，与人类 `user` 消息区分（`continuation-messages.ts:15-75`） | 直接把原文经 `SessionCommand::Interject` 注入子会话；子会话 `format_interjection` 包装成 `The user sent a message while you were working:\n<user_query>...`（`cf-interjection-core/src/format.rs:16-39`） | **实质语义偏差**：模型会把父代理的 steer 当成人发来的消息，且无 sender 标识 |
| 子代理身份/通信指引 | `subagent:identity` 运行时上下文注入每个 agent：root `lead` / `You are a subagent delegated by agent "..."`、自己的名字、根名、`send_message`/`list_agents` 用法、完成时回报委派方（`index.ts:87-118`） | 无子代理身份上下文；子代理拿不到 `send_subagent_message`/`list_subagents` | **缺口**：dsh 的协作树能力依赖身份+双向通信，qidicode 仍是单向（父→子）控制 |
| 完成通知 | 结算通知到直接父级（空闲父级会因此起一个轮次）；含子级收尾文本/结构化结果/诊断；若子级最后一个动作是给父级发消息则省略收尾文本（`continuation-messages.ts:99-155`） | 已有完成提醒/自动唤醒：`format_subagent_completion`、`inject_subagent_completed_prompt`（`subagent/mod.rs:2095-2150`、`reminders/task_completion.rs:405-430`） | **大体已有且可互通**；文本形状、省略规则、结构化结果不来自 T4 |
| 委派面/层级 | `subagent`/`subagent_fork` 工具：可选 `name`；立即返回 `started subagent <name>` 并后台运行；`maxDepth` 可配（默认 1），到达上限有运行时上下文提示；fork 后端以父级已完成轮次做一次性快照，spawn 后端空上下文 | `spawn_subagent`（`TaskTool`）：foreground/background、`model`/`isolation`/`resume_from` 等；`MAX_SUBAGENT_DEPTH = 1` 硬编码（`task/mod.rs:31,157`）；`fork_context` 仅内部字段、模型面不暴露（`task/mod.rs:317`） | **架构性差异**：无模型可选 fork、无深度可配置、无名称 |
| 并发与容量 | 每棵 subagent 树共享容量池（`maxActiveSubagents` 默认 8），`list_agents` 暴露 `running/limit`，满额新启/冷恢复以 `ACTIVATION_LIMIT_REACHED` 拒绝（`dsh-subagent/README.zh.md` Activation 容量节、`manager.ts:971-977`） | `SubagentCoordinator.max_concurrent`（`QIDI_MAX_CONCURRENT_SUBAGENTS` 默认 10，`coordinator_lifecycle.rs:41`）；`list_subagents` 不暴露容量 | **部分对齐**：有上限，缺上报与统一树池口径 |
| 权限校验 | 发送要求发送者/目标同 root、精确在线实例；中断要求祖先权限；自发送拒绝；名称解析不授予权限 | 发送/列表由 coordinator 只跟踪本会话子代理 + Primary 限定；`resume_from`/cancel 校验 parent session；根不是子代理 id，无自发送场景 | **效果基本等价**（单层树），但无显式 sender 校验与跨树测试 |
| 持久化/目录 | 会话日志 `subagent/catalog` + descriptor 持久化，冷恢复读持久投影，列表可读未驻留历史（不激活 Agent）（`list-children.ts:51-114`） | active/pending/completed 全在内存；completed 30 分钟 TTL 淘汰（`coordinator_query.rs:290` 附近）；列表不落盘；`resume_from` 有 `meta.json` 磁盘回退但 `list_subagents` 没有 | **缺口**：重启/淘汰后名单丢失 |

## 2. 最值得注意的 5 个差异（按影响排序）

1. **消息作者归属缺失（D1）**：qidicode 用 `SessionCommand::Interject` 注入，子会话把它格式化成 `The user sent a message while you were working:`；dsh 明确是 `Agent <name> sent a message:` 且落盘 source 区分 agent/user。对「子智能体临时上下文注入」目标而言，模型会把父代理指令误判为人类介入；`send_subagent_message` 的 `message` 也没有 sender 前缀。
2. **单向控制 vs 协作树（D2）**：dsh 的 `send_message`/`list_agents` 对根和可继续子代理同样开放，配合 `subagent:identity` 让子代理可回报父级、互相协调；qidicode T4 把两工具限定在 Primary，子代理无法回消息，也没有 identity 上下文。
3. **缺 `interrupt_agent` / `wait_agent`（D3）**：dsh 有「只停当前轮、保留邮箱、可续聊」和「等待下一步收件箱输入」；qidicode 只有终止性 `kill_command_or_subagent` 与等待完成的 `wait_commands_or_subagents`。
4. **空闲/冷目标非自动恢复（D4）**：dsh `send_message` 一次调用即恢复并投递；qidicode 需模型再调 `spawn_subagent(resume_from)`（T3/交接时定为最小切片，已写明提示）。
5. **寻址/名单能力差异（D5）**：dsh 有人类可读名称、路径、root 行、容量 `running/limit`、诊断状态与持久目录；qidicode 仅 UUID + 内存状态，TTL 后名单消失。

## 3. 已对齐（无需改）

- 运行中目标下一步 steer 注入，不重启、不取消当前轮（`Interject` 语义与 dsh `agent.steer` 对应）。
- 对不活跃/已完成目标的处理均明确引导到恢复路径（dsh 自动 restore，qidicode 显式 `resume_from`）。
- 列表按父会话/树内过滤、按稳定顺序返回（dsh 目录顺序 vs qidicode id 排序）。
- 工具在无 `spawn_subagent` 时不可见（qidicode 不变量守卫；dsh 工具随提供方存在/消失）。
- 完成通知与自动唤醒能力已存在（非 T4 引入），与 dsh 结算通知目标一致。

## 4. 后续候选切片（未实施）

- **T4.1（小）**：把 agent→subagent 的注入与人类 interjection 区分开（专属 `AgentMessage` 通道/来源，至少加 `Agent <sender> sent a message:` 前缀与身份提示），避免模型误解为用户插话。
- **T4.2（中）**：`interrupt_subagent`（仅停当前轮、`keepInbox`、可继续）与消息等待工具；需子会话轮次控制配合。
- **T4.3（中）**：子代理 `name` + `list_subagents` 的 root/容量/诊断行 + 子代理侧控制工具与 `subagent:identity`（双向协作树）。
- **T4.4（大）**：`send_subagent_message` 对已完成目标自动 `resume_from` 续聊（dsh restoreTarget 语义），以及 `subagent_fork` 模型工具面。

## 5. 共享上下文（补充对比）

### 5.1 dsh 的共享上下文机制

| 机制 | 行为 | 证据 |
|---|---|---|
| fork 后端（`subagent_fork` 工具） | 子级以父级**截至最后一个已完成轮次**（`turn/end`）的事件为初始内容，一次性快照；**不含进行中的当前轮**；子级获得独立工具作用域/权限/preset；之后父级新增内容不会同步到子级；任务提示以 `Agent <parent name> sent a message: ` 形式追加在继承历史之后 | `dsh-subagent-fork-in-process/README.zh.md`、`dsh-subagent/src/manager.ts`（`materializeTracked`: `forkEvents` → `findLast(turn/end)` → `seed`）、`dsh-subagent/README.zh.md` 消息作者节 |
| spawn 后端（`subagent` 工具） | 全新空上下文，不继承父级任何对话；继承 cwd、模型/推理强度/maxTokens 等运行设置；提示词必须自足 | `dsh-subagent-spawn-in-process/README.zh.md`、`dsh-subagent/README.zh.md` |
| 冷恢复/续聊 | 仅恢复目标可继续子级自己的持久会话（descriptor/transcript/model/preset），**不重读父级上下文**；`send_message` 可自动恢复目标并投递 | `manager.ts:1377-1495`、`dsh-subagent/README.zh.md` 恢复子级组装节 |
| 跨会话引用 `session-reference` | 用户 `@[label](dsh-session:<id>)` mention 另一会话 → 插入第二条 user 消息 `## Referenced sessions`：有界、不可信（固定警告）、只含文本、转义 `<`、按字节预算截断并可 spill；一次性快照非实时链接 | `dsh-session-reference/README.zh.md`、`dsh-session-reference/src/index.ts:161-185, 369-385` |
| 身份/协作上下文 | `subagent:identity` 运行时上下文注入每个 agent（root `lead`、子级名称/父级名、通信指引），不是父级对话内容 | `dsh-tool-subagent-control/src/index.ts:87-118` |

要点：dsh 的「共享上下文」都是**一次性快照**，不存在父子实时同步；每次 `subagent_fork` 捕获当时已完成轮次，后续父级变化不流入子级。

### 5.2 qidicode 现状

| 机制 | qidicode 行为 | 与 dsh 的差异 | 证据 |
|---|---|---|---|
| `spawn_subagent`（`TaskTool`） | 模型面**恒为 `fork_context: false`**（schema 不含该字段且有测试锁死）——等价 dsh `spawn` 空上下文；任务 prompt 原样作为 child user 消息（无 `Agent ... sent a message:` 前缀） | 对齐 dsh spawn；缺消息作者前缀 | `task/mod.rs:317, 1449-1492` |
| 内部 `fork_context: true` | 目前仅 goal_planner 等内部 harness 使用（`goal_planner.rs:354`）。两档：① **verbatim mirror fork**：父对话 ≤ 子窗口 80% 且尾部为完整 assistant（无未完成 tool_calls）→ 逐字节保留父对话、保留父 system prompt 与父工具快照（KV 前缀可复用）；② **summarized fork**：超预算或尾部不完整 → `fork_filter_chat`（裁到完整轮次、去 synthetic user）+ `normalize_forked_context` → 单条 `<background_context>`（早轮摘要 + 最近 `MAX_VERBATIM_TURNS=3` 轮逐字）；磁盘回退 path 复制父会话 `fork_filter: true`；元数据标 `subagent_fork`/`forked` | 一次快照、无实时同步与 dsh 一致；但 qidicode 有 80% 守卫与摘要降级（dsh fork 直接继承已完成轮次原始前缀）；且 **模型面不暴露** fork 选项/独立 fork 工具 | `subagent/mod.rs:1237-1296, 1438-1540`；`cf-subagent-resolution/src/context.rs:14, 48-95`；`jsonl/mod.rs:769-814` |
| `resume_from` | 复制某个**已完成子代理自己的**会话历史+工具状态（`copy_tool_state: true`，80% 窗口守卫、模型 pin），新任务追加后继续；不能恢复运行中目标 | 对应 dsh cold resume/续聊；但 qidicode 需显式 `spawn_subagent(resume_from)` 且要求 parent session 相同/同 subagent_type；dsh `send_message` 自动恢复目标 | `subagent/mod.rs:1359-1428`、`handle_request.rs:216-241` |
| 项目/环境共享 | 子会话重新渲染系统提示；AGENTS.md 全量注入（子代理与主代理一致）；skills 按 `definition.inherit_skills` 继承；MCP 按 `mcp_inheritance` 从父 pool 过滤继承；persona 不注入子代理；cwd 默认为父 cwd（worktree 隔离可选） | 与 dsh 的 preset/persona/工具作用域继承大体同类，但 qidicode verbatim fork 特例保留父 system prompt/tool snapshot；dsh 始终由 preset 生成 | `prompt/context.rs:205-235`、`handle_request.rs:1041-1088` |
| 跨会话引用 | **无对应实现**：未找到 session mention / `## Referenced sessions` / additionalContext 跨会话快照支持 | 缺口：dsh 有可选 `dsh-session-reference` 跨会话有界只读快照 | 全仓检索 |
| 完成通知 | 完成提醒/自动唤醒携带输出摘要（user 注入），不是完整 transcript 共享 | 与 dsh 结算通知目标一致，形状不同 | `subagent/mod.rs:2095-2150`、`reminders/task_completion.rs:405-430` |

### 5.3 共享上下文结论

- **两边都是快照式共享，不是实时共享**：dsh fork 捕获父级已完成轮次；qidicode `fork_context` 捕获父 `parent_chat_state`/磁盘会话（一次性），`resume_from` 继承子代理自己的会话。
- **qidicode 内部共享上下文能力不弱**：verbatim（保 KV 前缀）+ summarized（`<background_context>`，保留最近 3 轮）+ `resume_from`（子代理自身完整 transcript/工具状态）。
- **差距在模型面与机制暴露**：
  1. 模型不能选择 fork：`spawn_subagent` 固定 `fork_context: false`，没有 dsh 的独立 `subagent_fork` 工具；
  2. 无跨会话 `session-reference` 引用（`## Referenced sessions` 快照）；
  3. 父代理发给子代理的消息无 `Agent <sender> sent a message:` 作者前缀/来源标注（与 dsh 消息作者语义不一致）；
  4. dsh 的 fork 不因 80% 阈值改写为摘要（摘要降级是 qidicode 特有保护）。

## 6. 阶段 3/4 对齐结果与非移植项（2026-12-22）

- 已对齐并实现：子代理命名（唯一、自动 agent-N、禁 main/lead）、双向同树授权（自发送/跨树拒绝）、
  `fork_context` 模型面参数、verbatim fork 父工具快照按子级允许工具白名单过滤、子代理深度配置
  （`QIDI_MAX_SUBAGENT_DEPTH` 默认 1，1..=4）、session-reference 安全投影（同 cwd 存储根、不可信警告、
  `<` 转义、最多 3 条、单条 8KiB / 总 16KiB 截断、omitted 统计）、interrupt 保留 inbox、idle 驻留 TTL、
  completed 自动恢复请求、`wait_agent` 增量等待（范围 10000..=3600000ms）。
- 明确不移植（dsh 有、qidicode 无对应物）：`list_agents` 的 `corrupt`/`unsupported`/`unavailable` 诊断行、
  one-shot / external 子代理语义。
- 完成通知保持 qidicode 既有 `format_subagent_completion` 摘要+输出提醒，不新增 dsh 的结构化收尾字段。
- 容量决策：保持进程级全局 `max_concurrent`（默认 10），`list_subagents` 显式报
  `capacity {running: 本树占用, limit: 全局上限, scope:"global"}`，不做按树分池（记录在阶段 3 规格）。
