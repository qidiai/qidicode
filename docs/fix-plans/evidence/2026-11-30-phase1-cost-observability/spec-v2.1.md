# Phase 1 成本可观测性规格（v2）

## 目标

在不改变模型行为、不改 unified log 存储格式的前提下，为当前 session 提供**进程内成本汇总**与本地查询出口：交互轮次、工具调用阶段、成功率、denial 分布、token 口径、推理 TTFB/attempts、rework/compaction/progress 计数，并与既有 `UsageLedger` 对账。

## 现有底座（不重复造）

- `cf-shell/session/acp_session_impl/cost_events.rs`
  - `harness.task.cost.detail`：sampler、tool proposed/denied/completed、compaction、fallback/rework。
  - `harness.task.cost.sampler_metrics`：`attempts_total` + `time_to_first_token_ms`。
  - 公共字段：`session_id`、`task_id`、`interaction_round_id`、`tool_call_id`、`parent_request_id`、`phase`、`outcome`、`duration_ms`、`request_usage`、`usage_source`、`tool_name`、`receipt_hash`；`denial_code` 仅 tool denied 事件携带。
  - `sequence` 是进程级计数器。
- `cf-sampler::InferenceLatencyStats`
  - 含 TTFB、TTLB、chunk_count、ITL、attempts、truncation_retry；但 metrics 事件当前只投影 attempts + TTFB。
- `cf-chat-state/src/usage.rs`
  - 既有 per-session `UsageLedger`：token/cost 账本，含 `by_model`、`incomplete`、`record_subagent`。
  - `total_tokens` 是 provider 线上原值；`UsageLedger` 的 `input + output` 是另一口径，二者不可混算。
- `cf-pager/src/slash/commands/usage.rs`
  - `/cost` 已是 `/usage` 别名；现有 usage 视图不覆盖工具轮次、denial、延迟、progress。
- `cf-telemetry/src/unified_log.rs`
  - `snapshot_session_log` 存在；unified log 是 best-effort（满即丢、5MB 修剪、多进程共写），**Phase 1 不用它做聚合**。

## 缺口

1. 没有从现有点事件到 session 汇总的确定性聚合层。
2. `/usage` 缺少工具阶段、轮次、denial、TTFB/attempts、rework/compaction/progress 汇总。
3. summary 缺少 cf-log 契约与隐私安全定义。
4. 聚合结果与 `UsageLedger` 的对账口径未定义。

## Phase 1 范围

### 1. 聚合层

新增 `SessionCostAggregator`（建议落在 `cf-shell/session/acp_session_impl/cost_events_summary.rs`）：

- 进程内内存聚合；由现有 emitter 在同一回合喂入，不解析日志。
- 聚合器实例归 `AcpSessionImpl` 每个 actor 一份，禁止按 `session_id` 建全局表：子代理与父会话共享 `session_id`，全局表会把子代理事件错并到父会话。
- 输入复用现有点事件的同一份数据，不第二套口径。
- 记录入口：
  - `record_sampler_detail(...)`
  - `record_sampler_metrics(...)`：只取 `attempts_total` 与 `time_to_first_token_ms`。
  - `record_tool_stage(...)`
  - `record_progress(...)`
  - `record_compaction(...)`
  - `record_rework(...)`
- 输出 `SessionCostSummary`：
  - `interaction_rounds`
  - `tool_calls_proposed / denied / completed`（stage 事件计数，不是唯一 tool_call_id 去重计数）
  - `tool_success_rate`：分母 = `completed` 阶段事件总数，分子 = `completed` 且 `outcome="ok"`。
  - `denial_codes` 直方图
  - `token_usage`：
    - `provider_usage_present: bool`
    - `provider_input_tokens` / `provider_output_tokens` / `provider_cached_input_tokens`
    - `provider_wire_total_tokens`：provider 线上 `total_tokens` 原值累加，**不是消耗量结论**
    - `ledger_input_plus_output_tokens`（来自 `UsageLedger` 的对账值）
    - `estimated_compaction_tokens`：仅 estimate 事件，禁止混入 provider 字段
    - `usage_source`：`provider` / `estimate` / `none`；任一笔 provider 存在即 `provider`，否则有 estimate 为 `estimate`，再否则 `none`
    - estimate 不混入 provider 合计
  - `inference`：`attempts_total`、`ttfb_ms_p50`、`ttfb_ms_max`
  - `rework_count`：只数 `phase="fallback"`，不与 `retry_of` 重复计数
  - `compaction_count`
  - `verified_progress`：`verification_passed` / `artifact_write` / `novel_receipt`
  - `sequence_min/max`：进程级计数器范围，需标注
  - `generated_at`
- 容错：锁中毒不 panic、不阻塞回合；空 session 输出 0 值和 `usage_source="none"`。

### 2. 查询出口（裁决：扩 `/usage`，不做新 CLI）

- 扩展 `cf-pager/src/slash/commands/usage.rs`：`/usage session` 子命令。
- 数据通路：pager 经新 ACP 扩展请求向 shell 要 `SessionCostSummary` JSON。新增分支放在 `cf-shell/src/extensions/session_admin.rs`（参照 `x.ai/session/fork` 等现有分发），命名 `x.ai/session/cost_summary`；pager 侧发送路径参照 `cf-pager/src/headless.rs:1624-1630`。注意 handler 通常只拿得到 `&MvpAgent`，必须再经 `SessionCommand` 向 session actor 取内存聚合器，不能在 extension handler 里直接读会话状态。
- 渲染为 scrollback-only 本地输出（等价 `CommandResult::Message` 路径），**不进模型 transcript**；不得改走 `Action::ShowUsage`，除非先实证其 system block 对模型不可见。
- 不新增 `qidi cost --session` CLI。
- `/usage session` 与 `/cost session` 别名都必须在 pager 侧解析；`cf-pager/src/slash/commands/usage.rs` 当前无测试，本片必须补解析与 Action 测试。

### 3. summary 日志事件（确定纳入）

- 事件名：`harness.task.cost.summary`
- 进入 `cf-log`：
  - 更新 `KNOWN_EVENT_NAMES` 与 `cf-log/tests/contract.rs`。
  - 更新 `cost_events_contract_tests.rs` 投影测试。
- ctx 契约：
  - `schema_version: 1`
  - `phase: "system"`
  - `outcome: "ok"`
  - `task_id`：当前活动 prompt id；无活动 prompt 时用 `session:<session_id>` 占位，保证非空。这是 session 级例外，读者与去重不得把它当真实任务 id。
  - `sequence > 0`
  - `event_id`：`summary:<session_id>:<sequence>`
  - `generated_at` 放 ctx；`ts` 由 unified log 信封提供，二者不互相覆盖。
  - 不要求 `interaction_round_id`。
- 发出时机：**仅在 `/usage session` 查询时发一次**；不在回合末或会话结束自动发，避免部分回合数据与重复 summary。查询出口返回的 JSON 与 summary 事件必须同源同值。
- 读者兼容：新增事件名会让旧版 `cf-log` 读者按未知事件名拒收；本片必须同步 `KNOWN_EVENT_NAMES`、合约测试与发布说明，不允许只加事件不改词表。
- 隐私：只放 id、计数、分位、usage、hash 派生信息；禁止命令/路径/参数/内容/receipt 文本。

### 4. 测试

- 聚合器单测：
  - 合成 sampler/tool/progress/compaction/rework 事件，验证计数、率、直方图、token 汇总、TTFB/attempts。
  - 空 session 不 panic，`usage_source="none"`。
  - `usage_source` provider/estimate 不混算。
  - `tool_success_rate` 分母定义为 completed 阶段事件。
  - 锁中毒 fail-open。
- 对账测试：
  - 无子代理且 `incomplete=false` 时，`provider_input_tokens + provider_output_tokens` 应等于 `ledger_input_plus_output_tokens`；`provider_wire_total_tokens` 并列展示，不参与相等断言。
  - estimate 事件不改变 provider 合计。
  - 子代理 usage 仍归 `UsageLedger`；聚合器输出 `includes_subagents=false`。
- 契约测试：
  - summary 投影进 cf-log 合约。
  - 查询返回 JSON 的聚合字段必须等于同一时刻 summary 事件 ctx 的聚合字段（同源同值）。
  - 隐私扫描：闭合键集断言 + canary 串（命令/路径/receipt）不泄漏。
- 调用点靶向：
  - `sampler_turn`
  - `tool_calls`
  - `tool_dispatch`：本片必须在 `tool_dispatch.rs` 新增 `#[cfg(test)] mod cost_hook_tests`，否则删除该命令；不允许保留匹配 0 个测试的过滤串。
  - `payload_accounting`
- 回归命令（修正模块路径）：
  - `cargo test -p cf-shell --lib session::acp_session::cost_events`
  - `cargo test -p cf-shell --lib sampler_turn`
  - `cargo test -p cf-shell --lib tool_calls`
  - `cargo test -p cf-shell --lib tool_dispatch`
  - `cargo test -p cf-shell --lib payload_accounting`
  - 若触及 pager/chat-state：`cargo test -p cf-pager --lib slash::commands::usage`、`cargo test -p cf-chat-state --lib usage`
  - `cargo test -p cf-log`
  - `cargo check --workspace --tests`
  - 收尾按 AGENTS.md §12 跑 cf-shell `--lib` 全量（C 盘 target + 17 项 skip）。

## 非目标

- 不改模型/工具行为。
- 不改现有 detail/metrics 事件字段。
- 不把 TTLB/ITL/chunk_count/truncation_retry 纳入 Phase 1 summary。
- 不解析 unified log 做聚合。
- 不跑 E1，不出收益结论。
- 不改 `UsageLedger` 的成本计算语义。

## 验收

- [ ] `/usage session` 能返回当前 session 的 `SessionCostSummary` JSON 与人类可读摘要。
- [ ] summary 事件通过 cf-log 契约校验。
- [ ] 聚合数值与点事件可对账；token 双口径明确。
- [ ] 隐私扫描通过。
- [ ] 指定测试全绿；workspace check 0 errors。

## 约束

- C 盘 target：`CARGO_TARGET_DIR=C:/qidi-cfshell-test`、`RUSTC_WRAPPER=''`、`CARGO_PROFILE_TEST_DEBUG=0`。
- 不设固定工具调用上限；按任务边界动态切片。
- 编码手不 commit；release 由指挥官收尾。
