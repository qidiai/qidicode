# T4 规格只读审计记录（2026-12-22）

- 审计对象：`docs/fix-plans/2026-12-22-p1-t4-subagent-context-spec.md`
- 审计席：assertion-checker（只读，session `01a29b3f-f285-7882-a85a-0a23f85cffc4`，97 tool calls / 627s）
- 结论：WARN（核心机制属实；1 条事实错误 + 2 条定位/注册风险 + 预算提醒 + 措辞项）

## 核实属实（关键证据）

| 断言 | 证据 |
|---|---|
| `SessionCommand::Interject` 运行中入 `pending_interjections`、空闲转 front prompt 并起轮 | `cf-shell/src/session/commands.rs:689-696`、`acp_session_impl/run_loop.rs:752-765` |
| `SessionHandle.cmd_tx: UnboundedSender<SessionCommand>` | `cf-shell/src/session/handle.rs:41-42` |
| active/pending/completed 映射，终态由 `result` 推导 | `agent/subagent/coordinator_query.rs:38-99` |
| `SubagentBackend` / `ChannelBackend` / `SubagentEvent` 位置 | `cf-tools/.../task/backend.rs:32,88,113,124`、`task/types.rs:682-693` |
| preset `config.tools` 顺序（`or_insert` 首写）决定 `tool_for_kind` | `cf-tools/src/registry/types.rs:1082-1087` |
| builder 非 Primary 过滤模式 | `cf-agent/src/builder.rs:855-872` |
| prefix_budget 基线 6813/7000（31 tools） | `cf-agent/tests/prefix_budget.rs:27-47,74-105` |
| `acp_conversion` 存在 `_ => None`，目标合并臂为 UpdateGoal/CreateGoal/GetGoal/Monitor/Scheduler* | `cf-shell/src/session/acp_conversion.rs:623-639` |
| `resume_from` 仅可恢复已完成子代理 | `agent/subagent/handle_request.rs:216-227` |
| dsh `send_message` / `interrupt_agent` / `list_agents` 语义 | `target/tmp/dsh-subagent-ref/dsh-tool-subagent-control/README.zh.md:40-50` |

## 问题与修订

- **P1 事实错误**：`spawn_subagent` 模型面不暴露 `fork_context`（`TaskToolInput` 无字段，`task/mod.rs:317` 恒 `false`，schema 测试锁死）。→ spec §0 已更正。
- **P2 定位错位**：`registry/types.rs` 中 `TaskOutputTool` 在 `TaskTool` 之前，注册顺序不决定 `tool_for_kind`；顺序约束属 preset `config.tools`。→ spec §2 已更正。
- **P3 注册风险**：concise preset 无 `TaskTool`，加入两工具会使 `tool_for_kind(Task)` 落到控制工具、改变 `kill_command_or_subagent` 描述。→ 定为 concise 不加，仅 default 系与 hashline。
- **P4 预算边界**：7000 余量仅 187，两工具需压缩或最小上调上限并记录。→ spec §4 已预先给出策略。
- **P5/P6 措辞**：`SubagentTracker.child_handle: SessionHandle`（其 `cmd_tx`）；`acp_conversion` 目标合并臂更正。
- **P7 状态**：spec 首部已加实现状态行。
- **P8/P9 有意子集**：§6 已注明 list 不含 root/caller/计数/诊断状态、send 不返回 messageId。
