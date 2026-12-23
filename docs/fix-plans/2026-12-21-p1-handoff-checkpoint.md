# 交接检查点 · P1（T1/T2 已验收，T3 半成品待续跑）

> 时间：2026-12-21 22:10（本地）　　原因：用户关机，主动停止 T3 编码手
> 基线 HEAD：`feat/evo-1-5-evolution-management` @ `e1253608`（**所有本轮改动均未 commit**）
> 相关文档：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md`、`2026-12-21-p1-unattended-impl-spec.md`、`2026-12-21-p1-t3-goal-tools-spec.md`

---

## 1. 已完成并验收（T1 + T2）✅

### 改动面（25 个跟踪文件 + 3 个新文件；均为未提交工作区改动）

T1/T2 功能文件：
- cf-shell：`agent/config.rs`、`agent/mod.rs`、`agent/unattended.rs`（新）、`agent/mvp_agent/mod.rs`、`agent/mvp_agent/agent_ops.rs`、`session/agent_rebuild.rs`、`session/acp_session_impl/spawn.rs`、`session/acp_session_impl/turn.rs`、`session/acp_session_impl/goal.rs`、`session/acp_session_impl/goal_support.rs`、`session/acp_session.rs`、`session/mod.rs`、`session/goal_auto_enter.rs`（新）、`session/compaction.rs`、测试夹具（support/cancel/idle/inline/memory/replay）与 `session/acp_session_tests/goal/{goal_auto_enter_tests.rs（新）,goal_backoff_tests.rs,goal_classifier_e2e_tests.rs}`
- cf-agent：`builder.rs`
- cf-pager：`app/cli.rs`、`app/mod.rs`、`acp/mod.rs`；cf-pager-bin：`main.rs`
- 文档：`docs/fix-plans/2026-12-21-{dsh-goal-mode-alignment,p1-unattended-impl-spec,p1-t3-goal-tools-spec}.md`

### 已验收命令（指挥官复跑，日志在 `target/tmp/`）
- `cargo check -p cf-shell -p cf-pager -j 4` → exit 0
- `cargo test -p cf-shell --lib goal_auto` → 26 passed
- `... plan_mode` → 91 passed
- `... goal_backoff` → 106 passed
- `... goal_classifier` → 295 passed
- `... goal_planner` → 76 passed；`goal_summarizer` → 22 passed
- `... resolve_goal_auto_enter` → 7 passed；`goal_classifier_max_runs` → 6 passed
- `cargo test -p cf-agent --lib plan_mode` → 4 passed
- `cargo test -p cf-pager --lib unattended` / `unsupported_leader_flags` → 4 / 4 passed
- 日志：`target/tmp/t1-unattended/commander-qa.log`、`target/tmp/t2-unattended/commander-qa.log`、`commander-final-qa.log`

### 已构建与安装的二进制 ✅
- 构建：`RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 4`（31m12s，exit 0）
- `target/release/qidi.exe` 与 `C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 均为：
  `bd0f9acce24fb22a392e807afa46938e0a5b7ccabf735af62272330b34349be7`
- `qidi --version`：`qidi 0.2.2 (e1253608)`（HEAD 未变，故 hash 后缀仍 e1253608；以 SHA 区分新旧）
- 旧 exe 备份：`target/release/qidi.exe.old-20261221-202147`、`C:\Users\ASUS\.qidi\bin\qidi.exe.bak-20261221-202147`

### 用户配置 ✅
- `C:\Users\ASUS\.qidi\config.toml` 追加：
  ```toml
  [unattended]
  enabled = true
  ```
- 备份：`C:\Users\ASUS\.qidi\config.toml.bak-20261221-202215`

### 端到端冒烟（新二进制 + 隔离 QIDI_HOME，`target/tmp/smoke_unattended_p1.py`）
- `qidi agent stdio` + `session/new` + 发送中文消息 `目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档`
- 确认日志出现 `goal.auto_enter`（mode=Heuristic）与 `goal_updated`（objective 中文原文保留）；planner 子代理被拉起。
- 未捕获到 `已自动进入目标模式` 文本通知（`send_slash_command_output` 走 AgentMessageChunk；stdio smoke 只看到 goal_updated/queue 通知，TUI 侧未目视确认；后续可查）。

---

## 2. T3（create_goal/get_goal 工具）半成品 ⏸️

T3 编码手（qidi-fast，session `01a298ad-96a3-75d1-8693-ea111d50b6c4`）已于 22:08 被主动取消（Duration 4296s，未出最终回执）。
规格书：`docs/fix-plans/2026-12-21-p1-t3-goal-tools-spec.md`（已通过只读规格审计 PASS）。
执行日志/检查点：`target/tmp/t3-goal-tools/log.md`（cp1/cp2/cp3）与同目录 `.log` 文件。

### 已落盘（未验收，建议下次先 `git diff` 检查）
- 新增 `crates/codegen/cf-tools/src/implementations/qidi_build/goal_control/mod.rs`（两工具 + 通道 + 单测，~20KB）
- cf-tools 同步改动已写入（在既有 `read_evidence`/reducer 脏 hunk 之上增量追加）：`types/slash_commands.rs`、`types/mod.rs`、`implementations/qidi_build/mod.rs`、`registry/types.rs`、`types/output.rs`、`types/tool_io.rs`、`normalization.rs`、`reminders/task_completion.rs`
- cf-agent：`config.rs`（三 preset 注册+保序断言）、`builder.rs`（subagent 过滤+测试）
- cf-shell：`agent/config.rs`（`GoalAutoEnter::Model` 及测试更新）、`session/acp_session.rs`（`goal_control_rx/tx` 字段+测试模块注册）、`spawn.rs`（channel+drainer+handle）、`model_switch.rs`（rebuild 重注册）、`goal_support.rs`（`handle_goal_control` + Model hook 分支）、`acp_conversion.rs`（ToolOutput 合并臂）、全仓测试夹具补字段
- 新增 `crates/codegen/cf-shell/src/session/acp_session_tests/goal/goal_control_tools_tests.rs`（~26KB，已编译；未见测试运行结果）
- 已有证据：`target/tmp/t3-goal-tools/test-tools.log`（cf-tools `goal_control` 10 passed）；`check-agent.log` / `check-shell.log`（cargo check exit 0）；`compile-shell-tests.log`（cf-shell lib test 编译 exit 0）；`test-shell-goal-control.log` 仅编译警告（末尾未见 test result，可能未跑完就被停）

### 剩余未完成（按 specs T3 验收）
1. 运行并让 `cargo test -p cf-shell --lib goal_control`、`-p cf-agent --lib` 相关新测试、`-p cf-tools --lib goal_control` 全绿；修可能的失败（goal_control_tools_tests.rs 有 unused import 警告）。
2. `crates/codegen/cf-agent/tests/prefix_budget.rs`：`PER_TOOL_TOKEN_CEILING` 29→31、字母序插入 `qidi_build:CreateGoal`/`qidi_build:GetGoal`（SchedulerCreate 前），按 ceil(measured*1.1) 填上限；留意 7000 总预算（实测基线 6563，余量 ~437）。
3. 更新 `crates/codegen/cf-agent/tests/data/defs_signature.json`（按测试提示方式）。
4. `crates/codegen/cf-pager/docs/user-guide/25-tool-usage-reference.md` 增加 `## create_goal` / `## get_goal`；必要时同步 `cf-pager/src/docs.rs` 测试。
5. 回归：`resolve_goal_auto_enter` / `goal_auto` / `goal_auto_enter_tests` / `goal_backoff` / `goal_classifier` 全绿；确认 `auto_enter="model"` 断言改为 `Model`。
6. 检查既有 cf-tools 三个脏文件的原 hunk 完整保留；不要运行整仓 rustfmt。
7. T3 通过后需要再次 `RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 4`（~30 分钟）并替换 `C:\Users\ASUS\.qidi\bin\qidi.exe`；**当前已安装二进制只含 T1/T2，不含 T3**。

### 续跑入口（下次会话）
1. 读本文件 + `docs/fix-plans/2026-12-21-p1-t3-goal-tools-spec.md` + `target/tmp/t3-goal-tools/log.md`。
2. `git status --short` 确认工作区（不要回滚 T1/T2 或既有用户改动）；`git diff` 审 T3 半成品。
3. 可直接续派 orchestra-coder（qidi-fast）完成剩余项，或先靶向运行 `cargo check/test` 看当前缺口。
4. 注意：本轮**没有 git commit**；T1/T2 与 T3 半成品混在工作区，提交前需按文件分组审慎挑选（不要带入 `AGENTS.md`、`cf-tools` 既有 reducer 改动、`docs/audit-rubrics` 等用户既有脏改动）。

---

## 3. 既有未提交改动（全程未触碰，务必保留）
`AGENTS.md`、`crates/codegen/cf-telemetry/tests/external_otlp_{gates_on,guard,session_ctx}.rs`、`crates/codegen/cf-tools/src/{implementations/qidi_build/mod.rs,registry/types.rs,types/mod.rs}`（含未跟踪 `read_evidence/`、`tool_result_reducer*.rs`）、`docs/audit-rubrics/RUBRICS.md`、`docs/fix-plans/evidence/2026-12-02-adm-v087-update.md`、`docs/ops/qidicode-迭代文档.md`、`docs/ops/relay-provider-config.md`。另仓库根有大量既有未跟踪文件，勿清。

---

## 4. 2026-12-22 01:25 更新：T3 完成 + 子代理误触发 bug 修复 ✅

- **T2 bug 修复**：`GoalAutoEnter` 启发式/Always 只对顶层 `PromptAudience::Primary` 生效（`spawn.rs` 对非 Primary 强制 `Off`；`maybe_auto_enter_goal_from_prompt` 与 `handle_goal_control Create` 增加 Primary 守卫并返回 `goal_create_not_primary_agent`），新增子代理不自动进目标模式的集成测试。修复后 `[unattended] enabled=true` 下派子代理不会再被中文启发式劫持（23:46 T3 子代理卡在 goal_planner 的根因）。
- **T3 收尾**（全程指挥官亲自执行，未再用编码手）：
  - 修测试夹具 goal_control channel 接线：`support.rs`、`cancel_running_task_tests.rs`、`compaction.rs` 改为同一 `unbounded_channel()` 拆分 tx/rx（之前两处各自 `unbounded_channel()` 导致 round-trip `goal_channel_closed`）。
  - `cf-agent/src/builder.rs` 子代理工具面测试断言改为真实 advertised 名 `qidi_build:CreateGoal` / `qidi_build:GetGoal`。
  - `cf-agent/tests/prefix_budget.rs`：ledger 29→31，新增 `qidi_build:CreateGoal`(实测 120→上限 132) / `qidi_build:GetGoal`(实测 82→上限 91) 于 `SchedulerCreate` 前；注释更新为 prompt 1044 / schemas 6813 / total 7857 / 31 tools。
  - `cf-agent/tests/data/defs_signature.json`：用 `env -u QIDI_TOOL_RESULT_REDUCER CF_UPDATE_DEFS_SIGNATURE=1 cargo test -p cf-agent --test prefix_budget -j 4 defs_signature_matches_baseline` 重新生成，diff 只新增上述两工具（未带入 `read_evidence`）。
  - `cf-pager/docs/user-guide/25-tool-usage-reference.md` 增加 `## create_goal` / `## get_goal` 小节。
  - 去掉 test 未使用 `GoalSnapshot` import。
- **最终自测全绿（`env -u QIDI_TOOL_RESULT_REDUCER`，热 target `C:\qidi-cfshell-test`，日志 `target/tmp/t3-goal-tools/commander-final-t3.log`）**：
  - `cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 4` → 0
  - cf-tools `goal_control` 10 passed；cf-agent `goal_control` 2 passed；`prefix_budget` 6 passed
  - cf-shell：`goal_control` 13 passed、`goal_auto` 27 passed、`resolve_goal_auto_enter` 7 passed、`goal_backoff` 106 passed、`goal_classifier` 295 passed、`goal_planner` 76 passed、`goal_summarizer` 22 passed
  - cf-pager `docs` 19 passed
- **释放构建与安装**：`cargo build --release -p cf-pager-bin --bin qidi -j 4` 33m55s exit 0；`target/release/qidi.exe` 与 `C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 均为 `4b5a3be4659b0af169de4e57a2f68f8c860b1e73ec1eca0d5c079db8f6e11530`（`qidi 0.2.2 (e1253608) [stable]`，已含 T1/T2/T3 + 子代理守卫）。
  - 旧文件备份：`target/release/qidi.exe.old-20261222-004822`、`C:\Users\ASUS\.qidi\bin\qidi.exe.bak-20261222-004822` 及更早备份保留。
- **配置**：临时 `[goal] auto_enter="off"` 已移除；`~/.qidi/config.toml` 恢复为 `[unattended] enabled = true`（备份 `config.toml.bak-20261222-t3off` 为含临时 off 的版本，`config.toml.bak-20261221-202215` 为启用 unattended 前版本）。
- **新二进制冒烟**：`target/tmp/smoke_unattended_p1.py`（临时 QIDI_HOME，中文“目标：…”）确认 `goal.auto_enter` 日志 + goal 创建；stdio 仍只观察到 goal_updated/queue 通知，未捕获 AgentMessageChunk 文本“已自动进入目标模式”（TUI 目视验收待下次）。
- **仍未 commit**：所有改动（T1/T2/T3 + 既有用户未提交改动）保持未提交状态；提交前需按文件分组，避免带入 `AGENTS.md`、cf-tools 既有 reducer WIP、`docs/audit-rubrics` 等既有脏改动（注意 T3 的 goal_control 增量与 cf-tools 既有 reducer 改动同处 3 个文件，需按 hunk 挑选）。

---

## 5. 2026-12-22 09:00 交接补充：上下文已近上限，建议新开会话

- 当前会话上下文约 748K，建议新开 QIDI 会话继续；本文件 + `docs/fix-plans/2026-12-21-p1-t3-goal-tools-spec.md` + `docs/fix-plans/2026-12-21-p1-unattended-impl-spec.md` 为权威入口。
- **代码状态（截至本条）**：
  - T1（unattended、禁提问/禁 plan、规程/决策日志/权限告警）、T2（中文 `auto_enter`、审计不通过继续修）、T3（`create_goal`/`get_goal` 工具 + schema/golden/文档）、子代理误触发 guard 均已实现并通过定向测试（日志 `target/tmp/t3-goal-tools/commander-final-t3.log`）。
  - release 已重建并安装：`C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 `4b5a3be4659b0af169de4e57a2f68f8c860b1e73ec1eca0d5c079db8f6e11530`（旧备份 `qidi.exe.bak-20261222-004822`；`target/release/qidi.exe.old-20261222-004822`）。
  - 用户配置：`~/.qidi/config.toml` 当前 `[unattended] enabled = true`，无 `[goal] auto_enter` 覆盖（默认 Heuristic）；临时 off 备份 `config.toml.bak-20261222-t3off`，启用前备份 `config.toml.bak-20261221-202215`。
  - 所有改动仍未 git commit；既有脏文件（`AGENTS.md`、`cf-telemetry` tests、cf-tools 既有 reducer WIP、`docs/audit-rubrics`、docs/ops 等）仍原样保留，提交前按文件/hunk 分组。
  - 自测注意：本机 shell 环境可能设置了 `QIDI_TOOL_RESULT_REDUCER`（会额外暴露既有 WIP `read_evidence` 工具）；跑 `prefix_budget`/golden 相关测试请用 `env -u QIDI_TOOL_RESULT_REDUCER`。
- **待办（未实现）T4 提案：对齐 dsh 子智能体临时上下文注入**：
  - dsh 调研材料临时解包在 `target/tmp/dsh-subagent-ref/`（来自 DeepSeek Harness app.asar 的 `@deepseek-ai/dsh-subagent*` / `dsh-tool-subagent-control` 等）。
  - dsh 能力：运行中向同一 subagent 树 `send_message({agent, message})` 以 Steer 输入在下一步注入（不重启/不结束当前轮）；`list_agents` / `interrupt_agent` / `wait_agent`；`session_send_message` 跨普通会话 steer；`fork_context` 一次性继承、`spawn` 空白上下文、`session-reference` additionalContext 注入。
  - qidicode 现状：有 `fork_context`（一次性父级前缀）和 `resume_from`（仅已完成子代理恢复）；**缺**运行中子代理 `send_message`/Steer 注入、子代理名单/中断/等待工具、TUI 侧发消息。内部可复用主会话 interjection/steer 队列（`inject_synthetic_user_message`、`queue_interjection_fallback_prompt`）与 subagent coordinator handle/channel。
  - 建议最小切片：`send_subagent_message({subagent_id, message})`（运行中 → 下一步 steer 注入；已完成 → 提示用 `resume_from`）+ `list_subagents` + 可选 `interrupt_subagent`；模型侧先行，TUI 后补；作为 T4 纳入 P1。
- **新会话建议开场**：
  1. 先读本交接文件与 T3 规格；
  2. `git status --short` 确认识别工作区（不要回滚 T1/T2/T3 或既有用户改动）；
  3. 若继续 T4：先写规格 + 只读规格审计，再改；若只需提交/验收：按文件分组挑选 hunk。

---

## 6. 2026-12-22 T4 完成（模型侧子代理 steer 最小切片）

- 规格：`docs/fix-plans/2026-12-22-p1-t4-subagent-context-spec.md`；只读规格审计：`docs/fix-plans/evidence/2026-12-22-t4-spec-audit.md`（结论 WARN，已按 P1–P9 修订）。
- 实现（均未 commit，T1/T2/T3 与既有脏改动保留）：
  - cf-tools 新增 `implementations/qidi_build/subagent_control/mod.rs`：`send_subagent_message({subagent_id, message})` 与 `list_subagents({})`；`SubagentBackend` 新增 `send_message`/`list_subagents`，`ChannelBackend` 发 `SubagentEvent::SendMessage/ListSubagents`。
  - cf-shell `coordinator_query.rs`：`send_message_to` 对 active 子代理由 `child_handle.cmd_tx` 发送 `SessionCommand::Interject`（下一步 steer 注入，不重启/不取消）；completed→`NotRunning(completed|failed|cancelled)`、pending→`initializing`、未知→`NotFound`；`list_for_parent` 按父会话过滤并按 ID 排序。`subagent_coordinator.rs` 增 drain 臂；`acp_conversion.rs` 并入 Completed 合并臂。
  - cf-agent：default 系（含 plan/orchestrator/ask_user）与 hashline preset 在 TaskTool 后注册两工具（`.with_name("send_subagent_message")`/`.with_name("list_subagents")`；concise 无 spawn 故不加）；builder 对非 Primary 过滤；prefix_budget 33 工具 / schema 6994 / total 8038（新工具实测 list=70→ceil 77、send=110→ceil 121）；defs_signature 增两工具；25-tool-usage-reference 增两节。
- 测试：cf-tools `subagent_control` 9 passed（真实 ChannelBackend 往返）；cf-shell `t4_send_message_steers_running_and_lists_all_states` 1 passed（真实 coordinator + 命令通道断言 Interject 且无 Cancel/Shutdown）；cf-agent `prefix_budget` 6 passed / `subagent_tool_face_*` 2 passed / `--lib` 568 passed；cf-shell goal_control 13 / goal_auto 27 / resolve_goal_auto_enter 7 / goal_backoff 106 / goal_classifier 295 全 passed；cf-tools goal_control 10；cf-pager docs 19；`env -u QIDI_TOOL_RESULT_REDUCER cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 4` exit 0。
- 未做：release 重建/替换（T4 仅模型侧工具；当前已安装二进制仍为 T3 版 `4b5a3be4…`，需 release 时才重编）；TUI 侧发消息、interrupt_subagent/wait_agent 等见 spec §6 非目标。

### 6.1 复核修复（skeptic 反馈）
- cf-agent 不变量修复：`qidi_build_plan_no_subagents_toolset` 与 builder `task_stripped`/finalize 守卫都会在无 `spawn_subagent` 时移除 `send_subagent_message`/`list_subagents`，`tool_for_kind(Task)` 不再落到控制工具。
- 测试补齐：`pager_flag_combinations_satisfy_tool_invariants`、`every_main_session_toolset_ships_skill_invocation`、`empty_discovered_subagents_strips_subagent_control_tools`、`subagent_tool_face_excludes_subagent_control_tools`；cf-agent lib 目标测试 5 passed，prefix_budget 6 passed。

- Release（用户授权"审计没问题就可以构建"）：`RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 3` exit 0；`target/release/qidi.exe` 与 `C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 均为 `b42927a77dd648dd69b23c7f80bc77a143ef4597248640be6a06271991df906b`（`qidi 0.2.2 (e1253608) [stable]`）；旧 exe 备份 `target/release/qidi.exe.old-20261222-1050`、`bin/qidi.exe.bak-20261222-1052`。注意：重编前发现 3 个运行中的 `target/release/qidi.exe` 进程锁定 exe（拒绝访问），按 AGENTS 先改名旧 exe 后重链成功，未杀任何进程。
- 品牌：用户提示品牌为 Qidi（非 grok/x.ai）；已将 `25-tool-usage-reference.md` 中 `<grok_home>` 占位符改为 `<qidi_home>`，T4 新增文案无旧品牌字样。

---

## 7. 2026-12-22 T4 路线图修订 + 复审 + 阶段 0 实施

- 路线图：`docs/fix-plans/2026-12-22-p1-t4-next-roadmap.md` v4（5 项阻断全部裁决：容量保持全局并标注；fork 工具面白名单过滤前置；阶段 2 先规格+只读审计；AgentMessage 独立路径且保护人类格式、root 名 `main`；命名字段单独 schema 预算 gate）。
- 审计：`G:\qidiwork-docs-working-tree\审计评审6-12-22-P1-T4完善路线图-审计.md` 含自由审查+per-claim 表+复审回执；修订后复审 **WARN 无阻断项**，允许开工。
- 阶段 0 已实现（未 commit）：
  - `cf-interjection-core`：新增 `format_agent_message`（`Agent <sender> sent a message:`）、`PendingInterjectionSource`（User/AgentMessage），人类 `format_interjection` 字节不变；全 17 tests passed。
  - `cf-shell`：`SessionCommand::AgentMessage { sender_name, text, message_id }`；运行中入 pending_interjections（带 source，下次安全点 drain 为 agent frame，无 Cancel/Shutdown/广播/Event::Interjected）；空闲走 `agent-message-fallback-` + `PromptOrigin::AgentMessage` + `user_echo_mode=PersistOnly` + `maybe_start_running_task`；`handle_request.rs` 子代理首条任务前缀 `Agent main sent a message:`；`spawn.rs` 子代理身份 reminder 注入真实 parent session id/child subagent id/subagent_type；模板 `subagent_prompt.md` 说明委派身份与消息约定（已重加密 prompt_encrypted.rs）。
  - `cf-tools`：`SubagentMessageOutcome::Delivered` 增 `message_id`，`send_subagent_message` 回执 JSON 增 `message_id`。
  - `cf-pager`：`25-tool-usage-reference.md` 同步 message_id 与 agent-origin 说明、`<qidi_home>` 品牌占位符。
- 验证：`cf-interjection-core` 17 passed；`cf-tools --lib` 全量 2881 passed（首次并行运行有 1 个既有竞态 flaky，单跑与复跑均过）；`cf-agent --lib` 570 passed、`prefix_budget` 6 passed；`cf-shell` 目标过滤（`subagent` 289+ / `interjection` 20 / t4 6）全 passed；`cf-pager docs` 19 passed；`cargo check -p cf-tools -p cf-agent -p cf-shell -p cf-pager -j 2` exit 0。日志见 `{SCRATCH}/phase0-*.log`、`pager-docs.log`。
- 未做：阶段 1–4（名称/磁盘回退/容量上报、interrupt 驻留、wait_agent、双向树、session-reference、fork 工具面）按计划仍为后续独立切片；未 commit / 未 push。

### 7.1 复审结论与 Release（2026-12-22）
- 只读复审最终判定：**ACCEPT（blocking_findings=0，factual_errors=0）**；审计报告 §五 含 v4/v5 per-claim 表（私有库 `审计评审/2026-12-22-P1-T4完善路线图-审计.md`）。
- Release（Phase 0 后重编）：`RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 3` exit 0（32m53s）；`target/release/qidi.exe` 与 `C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 = `5cf85b7179e7cf457c4a6ab396728825d5a045e992c1bff53a3dab8fa2ee0ab5`；`qidi 0.2.2 (e1253608) [stable]`；旧 exe 备份 `target/release/qidi.exe.old-20261222-1315`、`bin/qidi.exe.bak-20261222-1348`。
- 证据日志（私有 scratch）：`phase0-real-channel.log`、`phase0-human-interjection.log`、`phase0-prompt-check.log`、`pager-docs.log`、`phase0-assertion-check.log`、`phase0-regression-parts.log`、`phase0-posthelper-verify.log`、`workspace-status-phase0.log`、`roadmap-audit-final.md`、`release-phase0.log`。

---

## 8. 复核修复与 goal 输入吞键修复（2026-12-22 晚）

- **skeptic 复核缺口补齐（阶段 0）**：
  - 真实 `run_session` 派发测试（`cf-shell --lib interjection` 过滤命中）：`agent_message_command_via_run_session_running_path_buffers_agent_source`（真实命令循环：AgentMessage→pending source=AgentMessage、无 Cancel/结束、无人类广播、drain 为 agent frame）与 `agent_message_command_via_run_session_idle_path_starts_agent_turn`（空闲命令循环：持久化 agent-framed user echo + `hideFromScrollback` meta、无人类广播、`signals.turn_count >= 1` 证明启动新轮次）。
  - 子代理初始任务 framing：`handle_request.rs` 抽出 `frame_initial_subagent_prompt`（`agent_message_header` 单源）由 spawn 调用，新增 `initial_subagent_prompt_uses_agent_sender_header_and_keeps_task_verbatim` 断言 `Agent main sent a message:` 且不出现人类措辞。
- **用户新报告 bug：执行 goal 时打字发送不进去**
  - 根因：`cf-pager` goal detail 模态覆盖层把除 Esc/g/q 外的所有按键静默吞掉（用户点击 goal 状态栏或触发快捷键后打字无反应）；同时裸 `g` 的 goal-detail 快捷判定未排除 composer。
  - 修复（`crates/codegen/cf-pager/src/app/agent_view/input.rs`）：goal detail 覆盖层遇到非关闭键先关闭覆盖层并继续派发该键（打字直接落入 composer）；裸 `g` 快捷仅在 `active_pane != AgentPane::Prompt` 生效（不再抢 composer 字符）。
  - 回归测试 `goal_input_typing_tests`（3 passed）：goal active + prompt 焦点按 `g` 入 composer；overlay 打开时打字关闭并转发；scrollback `g` 不误触 goal detail。
- 证据日志（新 scratch `C:\Users\ASUS\AppData\Local\Temp\grok-goal-310c36843bbe\implementer\`）：`phase0-real-channel.log`、`phase0-human-interjection.log`、`phase0-prompt-check.log`、`pager-docs.log`、`goal-input-fix.log`、`roadmap-audit-final.md`。
- Release（skeptic 修复 + goal 输入修复后重编）：`RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 3` exit 0（21m05s）；`target/release/qidi.exe` 与 `C:\Users\ASUS\.qidi\bin\qidi.exe` SHA256 = `2d84de2f3003ef1dc41d4184910cf482edf11dd0bccc98dfc497a4781f5b2af2`；旧 exe 备份 `target/release/qidi.exe.old-20261222-1440`、`bin/qidi.exe.bak-20261222-1502`；需重启 TUI/会话加载新 exe。
