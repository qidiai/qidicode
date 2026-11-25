# T3 — U-5 cf-log 事件名闭合词表

## 背景

用户批准 P0 修 U-4～U-6。审计原文：“U-5 事件名校验是形状闭合，不是词表闭合。”当前 `LogEvent.event` 只校验 dotted shape，任意 `a.b` 均通过，与注释中的 “closed vocabulary” 不符。

## 改动范围

允许修改：

- `crates/codegen/cf-log/src/event.rs`
- `crates/codegen/cf-log/src/validate.rs`
- `crates/codegen/cf-log/src/lib.rs`
- `crates/codegen/cf-log/tests/contract.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_progress.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_contract_tests.rs`

明确不要动：

- `unified_log`、compaction、terminal、collector
- 其它 `cf-shell` 日志事件
- 任何 `Cargo.toml`、模型配置、docs
- 用户既有 `external_otlp_*` / `src/external/**` 未提交改动

## 功能规格

- 在 `cf-log` 定义并导出闭合词表 `KNOWN_EVENT_NAMES`，当前只包含三个生产投影事件：
  - `harness.task.cost.detail`
  - `harness.task.cost.sampler_metrics`
  - `harness.task.progress`
- 保持 `LogEvent.event: String` 公开类型不变，避免 API 破坏。
- `LogEvent::validate()` 同时检查：
  1. 现有 dotted shape；
  2. 精确命中 `KNOWN_EVENT_NAMES`。
- 形状非法与“形状合法但未知事件名”都报 `InvalidEventName`，但消息必须可区分。
- `cf-shell` 生产侧保留三个事件名的 4 处本地常量绑定（`DETAIL_EVENT`、`METRICS_EVENT`、`PROGRESS_EVENT`、`PROGRESS_EVENT_KIND`），不新增 `cf-log` 生产依赖；通过契约测试断言这 4 处常量与 `cf-log` 导出常量及 `KNOWN_EVENT_NAMES` 完全一致，防止漂移。
- 不把 `shell.turn.payload_tap`、`shell.compact.payload_tap` 或其它非 cf-log 投影事件纳入 v1 词表。
- 更新测试 fixture：`request.started`、`sampler_metrics.attempt_2`、`a.b` 不再作为合法事件名；正例遍历 `KNOWN_EVENT_NAMES`。
- 新增 `sampler_metrics` 的 shell→cf-log 投影测试，补齐当前缺口。

## 问题定性

- 类问题：事件名是跨 crate 契约，采用“单一词表 + 精确成员校验”的泛化方案。
- 扩展成本：新增同类事件时只改 `cf-log` 词表常量、增加一个正例和一个 shell 投影测试，不改校验核心。
- 跨版本注意：旧 reader 会拒绝新事件名；词表变更必须随 schema/版本协同，不得静默扩词。

## 被否方案

- 只允许 `harness.task.*` 前缀：仍不是闭合词表，拼写错误会继续通过。
- 把 `event` 改成 enum：会造成公开 API 破坏，且不利于 forward-compatible extra 字段。
- 为测试 fixture 扩充任意事件名：会把测试便利性带入生产契约。

## 约束

- 遵循 rustfmt；不新增依赖、配置、公开 CLI。
- 编码手只跑靶向测试，不跑全量 workspace。
- 禁止 `git commit`、`git push`、清理磁盘、杀进程。
- 开工记录 `git status --porcelain crates/codegen/cf-log crates/codegen/cf-shell`；收尾用 `git diff --stat` 证明禁改面零改动。
- 每约 15 次工具调用更新 `target/tmp/p0/T3-progress.md`；输出超 40 行只贴 `tail -20`。

## 验收标准

- [ ] `KNOWN_EVENT_NAMES` 只含三个生产事件并从 `cf-log` 导出。（回溯：用户批准 P0“修 U-5”）
- [ ] 已知事件通过；形状合法但未知的事件报 `InvalidEventName`；畸形事件仍报错。（回溯：审计 U-5“形状闭合，不是词表闭合”）
- [ ] shell 4 处本地事件常量与 `cf-log` 常量/词表通过契约测试断言一致，且不新增生产依赖。（回溯：推导自 U-5 跨 crate 契约闭环）
- [ ] 新增 `sampler_metrics` 投影测试；旧任意形状正例已移除。（回溯：探索证据 `cost_events_contract_tests.rs` 缺 sampler_metrics 投影）
- [ ] `cargo test -p cf-log` 通过。（回溯：用户批准 P0“补回归测试”）
- [ ] `cargo test -p cf-shell cost_events_contract -- --nocapture` 通过。（回溯：用户批准 P0“补回归测试”）
- [ ] 主动声明未验证项：未跑全量 workspace、未处理 U-4/U-6、未改其它日志事件。（回溯：乐团回执规范“主动声明未验证项”）
