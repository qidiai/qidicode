# 对齐 dsh 目标模式（Goal Mode）改造方案

> 日期：2026-12-21　　基线：`main` @ `e1253608`　　状态：方案，未改代码
> 来源：
> - 本机 DeepSeek Harness 0.3.0 内置包 `@deepseek-ai/dsh-goal` / `dsh-goal-round-driver` / `dsh-tool-goal` / `dsh-command-goal` / `dsh-client-ui-goal`（从 `app.asar` 实读，参考摘录临时落在 `target/tmp/dsh-goal-ref/`）
> - `G:\dsh-super-agent`（`docs/000-philosophy.md`、`prompts/work.md`、`prompts/worker.md`、`tests/bundle-patch.spec.ts`）
> - 本机 dsh 桌面配置 `~/.dsh/profiles/desktop/cordis.patch.yml`
> - qidicode 代码与 `~/.qidi/config.toml` 当前状态（含 2026-12-21 实读）

---

## 0. 结论与目标

qidicode **已经有完整的目标编排引擎**（`/goal`、GoalTracker、planner/classifier/strategist/skeptic、token budget、blocked 三连、续跑指令、持久化与恢复），并不是“没有 goal 模式”。真正拉开体验的差距是：

1. **入口**：qidicode 必须手打 `/goal <objective>`；普通请求不会进入目标模式，也没有 `create_goal` 工具。
   - **用户反馈的核心痛点**：每次都在对话/文档里写了“目标是什么”，但 qidicode 仍不自己推进——因为普通文本里的目标只是普通消息或项目上下文，**不会创建 GoalTracker**；普通会话做完一轮就结束，模型还会停下来提问。dsh 之所以“省事”，是它有 `create_goal` 工具能从一句话里推断并创建目标，且配套禁止提问/自动续轮。**这是本方案的最高优先级（P1 核心）。**
   - **不要求记命令 + 中文自然语言**：用户习惯直接用中文说任务/目标，不能要求先记住 `/goal` 等斜杠命令。目标入口必须做到：中文自然语言写出任务即可自动进入目标模式（`/goal` 仅保留为高级显式入口）；模型从直接人类请求推断目标（任意语言，中文优先），并配套启发式/配置兜底，避免依赖模型临场“愿不愿意建 goal”。
2. **夜里会自己停下**：`ask_user_question` 默认开启（单次最长等 30 分钟）；plan 模式/审批交互可能等待；goal 因验证上限（默认 10 次）、无进展、规划失败、基础设施错误自动暂停，暂停后需人工 `/goal resume`。
3. **没有“目标轮次上限”这一持久进度轴**：dsh 默认 256 个 Goal Round；qidicode 只有 classifier 次数与可选 token budget。
4. **没有无人值守策略档**：不能一次性表达“不要问、按默认值做并记录决策、只在连续 3 轮同一阻塞时停”。
5. **后台/无人值守执行弱**：goal 绑定打开的会话；重启后 Active 恢复为 `UserPaused`；`qidi -p` headless 默认 1800s 超时且没有显式 goal/续跑入口。

**目标**：新增“无人值守模式（Unattended Mode）”与目标模式补齐，使 `G:\quant-platform` 这类长任务可以在夜间以 `/goal <objective>` 或 `--unattended` 无人值守推进，早晨只需看结果、决策记录与阻塞原因；**默认安全行为不变**，所有放宽均为显式 opt-in。

**非目标**：
- 不照搬 dsh 的 5 包拆分与 Cordis 插件体系；复用现有 GoalTracker/Goal 会话引擎。
- 不改变非 unattended 会话的默认权限、默认暂停策略与现有 `/goal` 语义。
- 不建通用任务调度内核（后台常驻 runner 单独立项，见 P3）。

---

## 1. dsh 目标模式拆解（参照物）

| 机制 | dsh 行为 | 参考 |
|---|---|---|
| 目标状态 | 持久 `goal/change` 事件，phase: `active/paused/blocked/complete` + 进程本地 `armed/disarmed`；`create/edit/pause/resume/complete/block/clear`；compare-and-set `{id, revision}` | `@deepseek-ai/dsh-goal` README.zh |
| 目标创建 | `/goal <objective>` 命令；或模型工具 `create_goal(objective, max_goal_rounds?)` 从**直接人类请求**推断创建；`create/edit/pause/resume` 要求运行时根 agent 当前轮次存在人类消息 | `@deepseek-ai/dsh-tool-goal`、`dsh-command-goal` |
| 轮次驱动 | `dsh-goal-round-driver` 在 agent idle（且后代子 agent 结束）时自动注入 `<goal_round> Round N/Max`，同会话继续；默认 `defaultMaxGoalRounds = 256`；完成/暂停/阻塞/上限/持久化失败/取消才停 | `@deepseek-ai/dsh-goal-round-driver` README.zh、`src/prompt.ts` |
| 阻塞定义 | `update_goal(blocked)` 必须同一阻塞条件连续 **3 个 Goal Round**；系统提示明确“困难、不确定、还有有用工作不算 blocked” | `@deepseek-ai/dsh-tool-goal` README.zh |
| 重启/分叉 | 会话 resume/fork 后 active goal 自动 `disarm`，必须人工 `/goal resume` 重新授权 | `dsh-goal`、`dsh-goal-round-driver` |
| 减少打扰 | 桌面 profile `permission presets defaultPreset: danger-full-access`、`approval: never`；dsh-super-agent worker 工具集**排除 `ask_user_question`**；prompt 要求“常规步骤选合理默认值，不要问人”“仅真实阻塞才报 blocked” | `~/.dsh/profiles/desktop/cordis.patch.yml`、`G:\dsh-super-agent\tests\bundle-patch.spec.ts:44-50`、`prompts/work.md`、`prompts/worker.md` |
| UI | 输入框上方 GoalBar 显示 objective / phase / rounds | `@deepseek-ai/dsh-client-ui-goal` |

---

## 2. qidicode 现状与差距（逐项已核）

### 2.1 已有能力（不要重造）

| 能力 | 位置 |
|---|---|
| `/goal <objective> / status / pause / resume / clear` 解析与拦截 | `crates/codegen/cf-shell/src/session/acp_session_impl/turn.rs:310-330`、`slash_exec.rs:797-905` |
| goal 状态机、5 类暂停变体（User/BackOff/NoProgress/Infra/Blocked）、持久化 | `crates/codegen/cf-shell/src/session/goal_tracker.rs:47-175, 428-548, 718` |
| 自动续跑：回合末 `prepare_goal_continuation` → 注入续跑指令并在同轮继续 | `crates/codegen/cf-shell/src/session/acp_session_impl/goal.rs:1937-2130` |
| 规划器/验证器（classifier + skeptic）/策略师/summarizer 与 model pin | `goal.rs`、`goal_classifier.rs`、`goal_planner.rs`、`agent/config.rs:4309` `[goal]` |
| `update_goal` 工具：progress / completed / blocked_reason；blocked 需连续 3 次 | `crates/codegen/cf-tools/src/implementations/qidi_build/update_goal/mod.rs:1-120`；`goal.rs:99-246` |
| goal 开关默认 ON；`[goal]` 可配 classifier/planner/verifier 等 | `crates/codegen/cf-shell/src/agent/config.rs:2401-2550` |
| `ask_user_question` 可关闭开关 | `agent/config.rs:2333-2345`（env `QIDI_ASK_USER_QUESTION` / `[features] ask_user_question`）、CLI `--no-ask-user`（`cf-pager/src/app/cli.rs:752`） |
| headless 已有 `--timeout` / `--max-turns` / `--yolo` 等 | `cf-pager/src/app/cli.rs:818-827`、`headless.rs:1017` |

### 2.2 差距清单

| # | 差距 | 证据 |
|---|---|---|
| G1 | **只能 `/goal` 显式进入**；普通对话不创建目标；`update_goal` 在非 goal 会话直接拒绝 `NonActive`，没有 `create_goal`/ `get_goal` 等价物 | `update_goal/mod.rs` RejectReason::NonActive 注释；`turn.rs` 仅在 slash 命中时 `setup_goal` |
| G2 | **没有 Goal Round 上限/进度**：`GoalOrchestration` 只有 `total_worker_rounds` 计数与可选 `token_budget`，无 `max_goal_rounds` 与“Round N/M”指令 | `goal_tracker.rs:428-517` |
| G3 | **自动暂停太多且阈值低**：classifier 默认最多 10 次（`GOAL_CLASSIFIER_MAX_RUNS_DEFAULT = 10`）；复核每 8 轮（`GOAL_REVERIFY_AFTER_DEFAULT = 8`）；无进展/backoff 3 次连续失败即暂停；规划失败、turn Err 直接暂停 | `goal_classifier.rs:38`、`goal_support.rs:10,218`、`goal.rs:1004-1065`、`turn_end.rs:395` |
| G4 | **`ask_user_question` 默认可用且阻塞 30 分钟**：`RESPONSE_TIMEOUT = 30 * 60`，默认 toolset 保留该工具 | `cf-tools/.../ask_user_question/mod.rs:59-70`；`cf-agent/src/builder.rs:561-570, 812` |
| G5 | **plan 模式交互可能等待**：agent 可调用 `enter_plan_mode`；TUI 有 plan approval 界面；`--no-plan` 是全局关闭而不是无人值守策略 | `cf-pager/docs/user-guide/19-plan-mode.md`、`cf-pager/src/app/cli.rs` `--no-plan`、`app/event_loop.rs:636-652` |
| G6 | **重启后需人工恢复**：Active → `UserPaused`；无“显式 --resume-goal 自动 re-arm”入口；headless 默认 1800s 超时 | `goal_tracker.rs:718-725`、`cli.rs:818-827`、`test headless_timeout_defaults_to_1800_and_zero_disables` |
| G7 | **瞬时失败没有无人值守重试策略**：turn Err/429/网络抖动直接 `InfraPaused`；dsh 对提供方/网络瞬时失败退避重试 3 次 | `turn_end.rs:395`、`goal.rs` `auto_pause_goal_if_active` 调用点；dsh `dsh-goal-round-driver`/super-agent 文档 |
| G8 | **默认权限档虽已 always-approve，但 unattended 没有独立校验**：若用户换配置为 ask/default，夜里会卡在权限提示而无人值守入口无告警 | `~/.qidi/config.toml [ui] permission_mode = "always-approve"`；`cf-shell/src/util/config/permissions.rs` |
| G9 | **无统一“决策记录 + 交接”机制**：没有强制模型把“自行拍板的默认值/待确认项”写盘，早晨无法区分“已做”与“被问住” | 无对应实现；quant-platform 已有 `项目档案/` 可承载 |

---

## 3. 改造设计

### 3.1 核心概念：`unattended` 策略档（只做为显式 opt-in）

不新增第二套目标状态机，而是在现有配置/会话装配上加一个 **unattended 策略层**：

- 启用方式（优先级：CLI > env > 用户 config > 默认 off）：
  - CLI：`qidi --unattended`（新，可见）
  - env：`QIDI_UNATTENDED=1`
  - config：`~/.qidi/config.toml` 或（若项目配置支持）项目 `.qidi/config.toml`：

```toml
[unattended]
enabled = true                 # 总开关
strip_ask_user_question = true # 默认随 enabled 开启
disable_plan_mode = true       # 默认随 enabled 开启；禁止 enter/exit_plan_mode 工具
decisions_log = ".qidi/unattended-decisions.md"  # 相对 cwd；存在则注入提示
max_goal_rounds = 256          # 见 3.2；与 [goal] 共用或由 [goal] 默认
transient_retry_attempts = 3   # turn 级瞬时错误重试次数（退避 15/30/60s）
require_always_approve = true  # 启动时检查权限模式；不满足则警告（不静默提权）
```

- 会话装配行为（在 `cf-shell` 构建 agent config 时生效，沿用已有开关，不碰权限判定核心）：
  1. **移除 `ask_user_question`**：直接复用 `Builder::with_ask_user_question_enabled(false)`（`cf-agent/src/builder.rs:561,812`），与 `--no-ask-user` 等价；确保 subagent 继承同一策略。
  2. **移除 plan 工具**：无人值守时从工具集剥离 `enter_plan_mode`/`exit_plan_mode`（或跳过 plan profile 注入）；避免模型进入需要人按 `a` 的审批界面。
  3. **系统提示追加“无人值守规程”**（短文本，固定前缀，避免破坏缓存）：
     - 不向用户提问；常规决策选最保守、可回滚的默认值，并把「决策 / 备选 / 理由 / 时间」追加到 `decisions_log`；
     - 不得进入 plan mode；不得以“需要确认”为由结束回合；
     - 只有同一阻塞连续尝试 3 轮仍无进展，才 `update_goal(blocked_reason=..., message=...)` 暂停；
     - 达到目标后用 `update_goal(completed=true, message=交接摘要)`，摘要列明改动、跑过的测试、未解决/待确认项。
  4. **权限启动检查**：若 `require_always_approve=true` 且解析出的权限模式不是 `always-approve`/`bypassPermissions`，在会话启动提示/日志中给出明确警告（或直接拒绝启动 unattended，二选一由用户拍板；**不自动提权**）。
  5. **headless 对齐**：`-p` 与 `--unattended` 组合时提示/约束 `--timeout 0`（或按需给足够大值）——默认 1800s 对长任务太短；同时在日志记录实际使用的 timeout。

### 3.1.1 无命令化的目标进入（中文自然语言）

目标：用户不需要记任何命令，直接用中文说出目标/任务，qidicode 自己进入目标模式。

- **`create_goal` 模型工具（核心）**：系统提示写明“当用户用自然语言（中文、英文等任意语言）下达多步/持续任务时，先调用 `create_goal(objective)` 进入目标模式；简单问答不创建 goal”。与 dsh 相同，目标 objective 保留用户原文（中文），不翻译、不改写。
- **确定性兜底 `[goal] auto_enter`**（env `QIDI_GOAL_AUTO_ENTER` / CLI 可覆盖）：
  - `off`：保持现状（仅 `/goal`）
  - `model`：仅靠 `create_goal` 工具推断（模型判断）
  - `heuristic`：pager/会话入口检测中文多步任务特征（如以“目标：/目标是/帮我完成/推进…直到完成/修复…并验证/今晚把…”等开头或包含验收/多步表述、长度阈值），无 active goal 时直接内部 `setup_goal(objective)`，不依赖模型调用工具；简单问答不触发
  - `always`：无 active goal 时，任何非斜杠用户消息都自动作为 goal（适合 quant-platform 专用配置）
- **推荐配置**：普通用户默认 `model` 或 `heuristic`；像 quant-platform 这种“一进会话就是长任务”的项目，在项目/用户配置中设 `auto_enter = "heuristic"` 或 `"always"` + `[unattended] enabled = true`，之后只需用中文说话，不用任何命令/参数。
- **可见反馈**：自动进入目标模式时在 TUI 输出一行明确提示（“已进入目标模式：<objective>；/goal status 可查看”），避免用户不知道为何在自动续跑；需要中止时仍可用 `/goal pause|clear`。
- **边界**：自动目标只在“当前会话无 active goal 且没有显式离开目标模式”时触发；`update_goal` 的 `create_goal` 权限检查沿用 dsh 语义——仅根 agent 当前轮次有直接人类消息时允许创建，subagent 不允许。

### 3.2 目标生命周期补齐

| 项 | 方案 | 文件落点 |
|---|---|---|
| **Goal Round 上限** | `GoalOrchestration` 增 `max_goal_rounds: Option<u32>`、`rounds_started: u32`（serde default 兼容旧快照）；默认值取 `[goal] max_rounds`（建议 256，可配；`0` 拒绝）；每次准入续跑前检查并递增；耗尽时暂停为 `Blocked`（或新 pause 原因 `RoundLimit`，复用 `BackOffPaused` 需谨慎——推荐新增稳定状态或 `Blocked` + 固定 reason 文本，避免 UI/测试枚举漂移需评估） | `goal_tracker.rs`、`acp_session_impl/goal.rs` (`prepare_goal_continuation` / render directive)、`agent/config.rs` `GoalConfig` |
| **续跑指令显示进度** | 续跑/恢复指令体内加 `Round: {N}/{max}` 与“剩余轮次”；对齐 dsh `<goal_round>` 的“以工作区、工具结果、持久状态为准” | `goal.rs` 的 directive 渲染 |
| **目标创建（低风险版）** | P1：`qidi --unattended -p "<objective>"` 或 TUI `--goal <objective>` 直接等价 `/goal <objective>`（在 pager/headless 入口把首条 prompt 包装为目标创建），不依赖模型判断 | `cf-pager/src/app/cli.rs`、`headless.rs`、`event_loop.rs` |
| **目标创建（dsh 完整版，P1 核心）** | 新增 `create_goal(objective, max_goal_rounds?)` / `get_goal` 工具（或扩展 `update_goal` action 枚举，但 dsh 明确拆分更清晰）；系统提示要求「用户用中文/任意语言直接说出多步目标时调用 create_goal」；权限：仅当当前根 agent 打开轮次中存在直接人类消息（禁止 subagent/非人类生产方创建）；同步 schema 预算、`defs_signature.json`、golden、随包手册与专属测试 | `cf-tools/src/implementations/qidi_build/create_goal/`、`registry/types.rs`、`types/mod.rs`、`slash_commands.rs`、`cf-shell` toolset 注入、`goal.rs` |
| **中文自然语言自动进入** | `[goal] auto_enter = off/model/heuristic/always` + env/CLI；heuristic 中文多步目标检测；无 active goal 时自动 `setup_goal(objective)`；TUI 自动进入提示；`/goal` 保留为高级入口 | `agent/config.rs` `GoalConfig`、`cf-pager/src/app/event_loop.rs` / `dispatch/prompt.rs`、`acp_session_impl/turn.rs`、`goal_support.rs` |
| **暂停策略可配（仅 unattended 生效）** | `[goal]` 或 `[unattended]` 增加：`classifier_max_runs`（已有，unattended 默认建议提高到 30 或沿用配置）、`pause_on_no_progress: bool`（unattended 默认 false：同 gap 连续出现时改为注入策略纠正/继续，而非停）、`planner_failure_policy = "pause" \| "retry_once"`；默认关闭/保持现状 | `agent/config.rs`、`goal.rs:1004-1065`、`goal_classifier.rs` |
| **瞬时失败重试** | 仅对瞬时 provider/transport 错误（408/429/5xx、连接重置/超时）在 turn 级退避重试 `transient_retry_attempts`（15/30/60s，可取消；401/403/配置/用户取消不重试）；重试耗尽才 `InfraPaused`/`Blocked` 并带原因 | `turn_end.rs` / `turn.rs` 错误分支；沿用 `cf-sampler` 既有错误分类函数，不重复造 |
| **重启/恢复安全** | 保持现有“恢复为 UserPaused”；新增显式 `qidi --resume <id> --unattended --resume-goal`（或 `qidi goal resume <id>`）才自动 re-arm，并在日志/UI 明确记录“由 CLI 请求恢复”；**默认不自动恢复**（与 dsh disarm 语义一致） | `cf-pager/src/app/cli.rs`、`headless.rs`、`goal_tracker.rs:718`、`acp_session_impl/goal.rs` (`resume_goal`) |
| **后台/headless 目标 runner（P3）** | 先验证 `qidi -p "/goal …" --unattended --timeout 0` 是否能在单次 headless run 内跑完整 goal 循环（in-turn loop 理论上可）；如不成立，增加 pager 级 goal driver：启动→resume（显式 flag）→等待 goal 终态→输出结构化结果；结果写 stdout JSON/日志；随后可接系统计划任务 | `cf-pager/src/headless.rs`、`cf-shell` goal 事件；不在本轮建常驻调度服务 |

### 3.3 自审（Self-audit）策略

**结论：目标模式必须带审计，而且这是 qidicode 相对 dsh 的优势，不能为了“不停”而关掉。**

qidicode 现有审计链路（保留并强化）：

- `update_goal(completed=true)` 不直接算完成：会触发 `goal_classifier` 验证阶段（包含最多 3 个 skeptic 反驳者，可配 `[goal] verifier_count` / `skeptic_models`）；
- 目标进行中每 `reverify_after`（默认 8）轮或 classifier 判定 `NotAchieved` 后，把 verifier gaps 注入下一轮续跑指令（`last_classifier_gaps` / `render_verifier_gaps_block`）；
- 每轮审计明细/verdict 落盘（`_GOAL_CLASSIFIER_DETAILS_PATH_`、`_GOAL_VERIFIER_VERDICT_PATH_` 等），并写 `GoalUpdated`/日志。

结合 unattended 的调整（**审计默认保持开启**）：

1. **完成必经审计**：unattended 下 `classifier_enabled` 默认仍为 true；`update_goal(completed=true)` 必须拿到 `Achieved` 才算完成；禁止把“模型说完成了”当完成。
2. **审计失败 → 继续修，不是停**：`NotAchieved` 时把 gap 作为下一轮硬要求继续；unattended 下 `NoProgressPaused` 默认改为“升级审计/策略提示后继续”（`pause_on_no_progress=false`），到 `max_goal_rounds` 或同一硬阻塞连续 3 轮才停；`classifier_max_runs` 在 unattended 下建议默认 30（可配，不再 10 次即停）。
3. **独立审计模型**：有可用强模型时建议用 `[goal] skeptic_models` / `planner_model` 把审计与执行模型分开，减少“自己批自己”的同源偏差；不强制绑定具体模型名。
4. **审计报告作为早晨交接物**：新增/约定 `unattended-audit.md`（或复用现有 details 路径汇总）：每轮 round、verifier 判定、gaps、跑了哪些测试/命令与结果、最终完成/阻塞判定；`update_goal(completed=true, message=...)` 的交接摘要必须引用审计结论 + 测试证据。
5. **测试与验收命令驱动**：objective 中的验收标准（测试绿门、构建命令、文档更新）由 planner 落成清单；完成前 auditor 要核对证据，而不是只看文本声明。
6. **安全阀**：审计认为“无模型可修复路径”（所有 refuter 一致认为矛盾/环境不可验证）时，不无限循环烧钱；按阻塞处理并写清原因，等待早晨人工处理。

### 3.4 观测与交接

- 统一日志 `unified.jsonl` 增加/复用事件：`goal.round.started`（带 round/max）、`goal.paused`（reason + 是否 unattended）、`goal.auto_rearmed`（显式 CLI）、`unattended.decision_logged`（可选，仅路径）、`unattended.tool_stripped`。
- 早晨交接物（由无人值守规程要求模型产出）：
  1. `unattended-decisions.md`：自主决策列表（含时间、选项、选择、理由、回滚方式）；
  2. goal 完成/暂停摘要：`update_goal` message 或阻塞原因；
  3. 项目既定文档更新（quant-platform 按 `项目档案/01-当前状态/当前交接.md` 规则）；
  4. 测试命令与原始输出摘要。

---

## 4. 里程碑与工作量（粗估，单机串行）

| 阶段 | 内容 | 交付 | 估时 |
|---|---|---|---|
| **P0（今天可做，不改代码）** | 在 quant-platform 加“无人值守”项目规则 + 启动命令模板（当前仍需 `qidi --no-ask-user` + `/goal <objective>`；决策记录路径、blocked 书写规则）；验证一晚 | `G:\quant-platform\AGENTS.md` 增补 + 启动脚本（不在本仓库） | 0.5 天 |
| **P1（unattended MVP + 中文自然语言自动目标，核心）** | CLI/env/config `unattended`；剥离 `ask_user_question` 与 plan 工具；无人值守系统提示注入；启动权限告警；`create_goal/get_goal` 工具 + 系统提示引导（中文一句话写目标即可进入 goal）；`[goal] auto_enter`（off/model/heuristic/always）+ 中文启发式检测 + 自动进入提示；自审默认保持开启（可选审计模型 pin）（含 schema 预算/golden/手册/测试） | cf-shell/cf-pager/cf-agent/cf-tools 修改 + 测试 + 文档 | 4–6 天 |
| **P2（目标生命周期对齐）** | `max_goal_rounds` + round 进度指令；暂停策略可配（unattended 下 stall 改为审计升级继续）；turn 级瞬时错误重试；显式 `--resume-goal`；审计报告汇总/交接字段 | 上述 + goal 回归套件全绿 | 3–5 天 |
| **P3（后台 runner 与打磨）** | headless goal 端到端验证或补 goal driver；结构化结果输出；UI GoalBar/round 展示完善；文档与运维手册 | e2e 测试 + 文档 | 3–5 天 |

依赖：P1 可独立上线解决夜里被 `ask_user_question`/plan 卡住的问题；P2 的 `create_goal` 与 P1 的 `--unattended` 自动建 goal 可分开做（先做确定性 CLI 包装，风险更低）。

---

## 5. 测试与验收

### 5.1 必需测试（每项修复配测试，遵循 `AGENTS.md §9.4`）

- **配置/CLI 解析**：`--unattended`、`QIDI_UNATTENDED`、`[unattended]` 优先级与默认 off；`require_always_approve` 告警不改变权限模式。
- **工具面**：unattended 会话工具列表不含 `ask_user_question`、`enter_plan_mode`/`exit_plan_mode`；显式 `--no-ask-user` 仍生效；非 unattended 工具面零变化。
- **目标轮次**：`max_goal_rounds` 到限即停并带稳定原因；旧快照（无字段）反序列化后行为兼容；`Round N/M` 出现在续跑指令。
- **暂停策略**：unattended 下 `NoProgress` 不停而继续（或按配置停）、classifier 上限提高生效、默认模式保持原测试断言。
- **瞬时错误重试**：mock provider 返回 429/503 时重试 3 次后暂停；401/用户取消不重试。
- **重启/恢复**：进度保存→重启→Active 恢复为 UserPaused；`--resume-goal` 显式 re-arm 后继续；不带 flag 绝不自动续跑。
- **创建权限（P1）**：`create_goal` 仅人类直接顶层消息可调用；subagent 调用拒绝；与 `/goal` 行为一致（compare-and-set 不适用可简化，但 objective 替换规则与现有 `setup_goal` 对齐）。
- **中文自然语言入口**：`auto_enter = heuristic` 对“目标是…/帮我完成…并验证/推进…直到…”等中文多步请求自动进入 goal（提示可见、objective 保留中文原文）；“这个函数干嘛用的”等短问答不触发；`model` 档下 `create_goal` 保留中文 objective；`always` 档所有非斜杠消息建 goal；无 active goal 条件与 `/goal clear` 后行为正确。
- **自审**：unattended 下 `update_goal(completed=true)` 未过 classifier 不算完成；NotAchieved 的 gap 注入下一轮；`pause_on_no_progress=false` 时同 gap 继续并升级提示而非暂停；到 `max_goal_rounds`/同一硬阻塞 3 轮才停；`unattended-audit.md` 汇总轮次、verdict、gaps、测试命令与结果。
- **headless e2e（P3）**：临时 `QIDI_HOME` + mock inference server，`qidi -p "/goal …" --unattended --timeout 0` 完成多轮 goal；输出交接摘要；进程退出码/结果正确。
- **回归**：现有 `goal_backoff_tests`、`goal_classifier_e2e_tests`、`goal_planner_e2e_tests`、`goal_summarizer_e2e_tests` 全绿；`defs_signature.json`/golden 若改工具 schema 则显式更新并评审；`cargo check --workspace`。

### 5.2 真实场景验收（quant-platform）

1. 晚上启动：`qidi --unattended`，`/goal <可验收目标>`，`permission_mode = "always-approve"`；
2. 早晨检查：
   - 进程未卡在某条 ask/plan 审批；
   - goal 状态为 Complete 或明确的 Blocked（附原因与已尝试次数）；
   - `unattended-decisions.md` 有自主决策记录；
   - 项目档案/测试输出已按规则更新；
   - unified 日志有 round/pause/rearm 记录。

---

## 6. 风险与防护

| 风险 | 处置 |
|---|---|
| 无人值守放宽后破坏性操作无人拦 | unattended **不自动提权**；要求用户已配置 always-approve / allow 规则；deny 规则、hooks、沙箱仍生效；默认 off；建议 quant-platform 保持测试网与不 push/不部署红线 |
| 模型乱“完成” | 默认保留 classifier/skeptic 验证；`classifier_enabled=false` 仅作为显式高成本/高连续性的选项，需在目标里写清验收命令 |
| 成本失控 | 新增 `max_goal_rounds` 作为硬上限；保留 `token_budget`；unattended 默认 `max_goal_rounds=256` 可下调；日志记录 token/round 消耗 |
| 重启自动续跑越权 | 保持默认 UserPaused；只有显式 `--resume-goal` 才 re-arm，且记录日志；fork 同 dsh 需人工 resume |
| 工具面/schema 改动漂移 | `create_goal` 等按仓库要求同步 schema 预算、`defs_signature.json`、golden、随包手册与专属测试 |
| 旧快照/回放不兼容 | 所有新字段 `#[serde(default)]`，`from_snapshot` 兼容旧记录；补回归测试 |
| 与现有 orchestra/skills 冲突 | unattended 提示只约束提问/plan/默认决策；不影响 commander/coder 编排；可在 quant-platform 的 AGENTS 规则中优先 |

---

## 7. 待用户拍板的问题

1. 默认 `[goal] auto_enter` 档位：`model`（仅模型推断）还是 `heuristic`（中文多步任务确定性触发，推荐）？`always` 仅建议按项目/会话显式开启。
2. 中文 heuristic 的触发边界：哪些措辞算目标（例如“目标：/帮我完成/推进…直到/修复…并验证/今晚把…”）、哪些短问答不触发；需要一份可测的规则表。
3. 默认 `max_goal_rounds`：对齐 dsh 的 256，还是更省成本的 64/128？
4. 自审策略：默认保留 classifier/skeptic（推荐）并只提高连续运行容忍度，还是允许在 unattended 显式关闭审计（不推荐）；是否配置独立审计模型 pin。
5. 是否现在就把 P0 落到 `G:\quant-platform\AGENTS.md`（加夜间无人值守规则 + 决策记录文件路径），今晚即可试跑；
6. 后台 runner 是否必须做（P3），还是先用 TUI + 自然语言自动目标过夜，观察够用再决定。

---

## 8. 附：现有用户配置核对（只读）

- `~/.qidi/config.toml`：`[ui] permission_mode = "always-approve"`、`yolo = false`；**无 `[goal]`、无 `[auto_mode]`、无 `[permission]` 节**。
- 结论：当前配置已经跳过工具权限询问；夜里卡住的主要候选是 `ask_user_question`（默认 30 分钟超时）与 goal 自动暂停/plan 交互，而不是普通权限审批。
