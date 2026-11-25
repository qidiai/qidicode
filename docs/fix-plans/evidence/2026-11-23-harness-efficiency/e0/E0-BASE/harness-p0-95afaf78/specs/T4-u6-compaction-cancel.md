# T4 — U-6 compaction 取消终态与 estimate 语义

## 背景

用户批准 P0 修 U-4～U-6。审计原文：“U-6 compaction 外层 future 取消不发终态；发送前失败的 estimate 不应解释为已花费 token。”当前 `generate_session_compact` 只有内部 async block 正常返回后才发成本事件；外层 future 被 drop 时跳过终态。`estimated_tokens` 也无条件写进 usage。

## 改动范围

允许修改：

- `crates/codegen/cf-shell/src/session/helpers/session_compact.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/payload_accounting.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_compaction.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_compaction_tests.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_contract_tests.rs`

明确不要动：

- compaction 输出、重试、超时、后端选择行为
- `cf-log` 词表（T3 负责）
- `unified_log`、terminal、collector
- 任何 `Cargo.toml`、docs、模型配置
- 用户既有 `external_otlp_*` / `src/external/**` 未提交改动

## 功能规格

### 终态词汇

- `CompactionCostOutcome` 增加 `Cancelled`，映射到现有 `CostOutcome::Cancelled`。
- 正常完成仍为 `Ok`；已建立 stream 后的失败仍为 `Error`；外层 future drop 为 `Cancelled`。

### estimate 语义

- `compaction_detail_event` / `emit_compaction` / `emit_compaction_result` 的 `estimated_tokens` 改为 `Option<u64>`。
- `Some(n)`：保持 `usage_source="estimate"`，`request_usage.input_tokens/total_tokens=n`。
- `None`：使用现有 `request_usage(None)` 形状，`usage_source=null`，表示未发送/无 usage。
- 入口处 `observe_compaction_request` 已算好 `u64` estimate；guard 初始持有 `None`，只有对应后端的 `*_stream(...).await` 成功返回 stream 后才置为 `Some(estimate)`。estimate 值与 stream 建立信号必须分开传递，不得重新计算。
- stream 建立前的构造、序列化、连接失败：`Error + None usage`。
- stream 建立前外层 future 被 drop：`Cancelled + None usage`。
- stream 建立后的失败或取消：`Error/Cancelled + Some(estimate)`。

### 取消安全与 exactly-once

- 在第一个 await 前创建 RAII `CompactionCostGuard`，持有：
  - session/task/request/observation/parent id；
  - start time；
  - 当前 estimate 状态；
  - 是否已 disarm。
- 正常路径调用 `finish(outcome, receipt)`，发报并 disarm。
- 外层 future 被 drop 且未 disarm 时，`Drop` 同步、非阻塞地发一次 `cancelled` 终态；receipt 使用 `b"cancelled"`，duration 为 drop 时已耗时。
- 正常路径与 drop 路径必须 exactly-once；用 `Option::take` 或等价手段消费 pending。
- `Drop` 内不得 panic、不得阻塞、不得访问已释放资源；沿用 `unified_log::info` 的 best-effort 语义。

### 兼容性

- 事件 schema 版本不变；仅 `outcome` 新增已存在的 `cancelled` 值，usage 字段允许 `null`。
- collector 对 `phase="compaction"` 的现有聚合不得把 `None usage` 当作 provider token；保持 estimate 与 provider truth 分离。

## 问题定性

- 点问题：仅修 compaction 请求终态与 estimate 口径，不泛化到其它请求类型。
- 并发/取消安全属于高风险点，必须外送规格审与独立审计。

## 被否方案

- 只在现有终态代码外再包一层 `catch_unwind`：无法覆盖 async future drop，且会引入 panic 边界。
- 取消时继续无条件写 estimate：会把未发送请求记成已花费 token，违反审计要求。
- 在 `Drop` 中 await 或阻塞 flush：Drop 必须同步、非阻塞，否则可能死锁或放大退出延迟。

## 约束

- 遵循 rustfmt；不新增依赖、配置、公开 CLI。
- 编码手只跑靶向测试，不跑全量 workspace。
- 禁止 `git commit`、`git push`、清理磁盘、杀进程。
- 开工记录 `git status --porcelain crates/codegen/cf-shell`；收尾用 `git diff --stat` 证明禁改面零改动。
- 每约 15 次工具调用更新 `target/tmp/p0/T4-progress.md`；输出超 40 行只贴 `tail -20`。

## 验收标准

- [ ] drop 未完成的 compaction future 会发恰好一条 `outcome="cancelled"` 终态；stream 建立前 drop 时 `usage_source=null` 且 `request_usage` 全 null。（回溯：用户批准 P0“修 U-6”）
- [ ] stream 建立前失败发 `error + usage_source=null + request_usage 全 null`。（回溯：审计 U-6“发送前失败的 estimate 不应解释为已花费 token”）
- [ ] stream 建立后失败/取消保留 `Some(estimate)` 与 `usage_source="estimate"`。（回溯：推导自 U-6 的发送边界要求）
- [ ] 正常完成恰好一条终态，drop 不重复发报。（回溯：推导自取消安全的 exactly-once 要求）
- [ ] `cargo test -p cf-shell cost_events_compaction -- --nocapture` 通过。（回溯：用户批准 P0“补回归测试”）
- [ ] `cargo test -p cf-shell compaction_cost -- --nocapture` 通过。（回溯：用户批准 P0“补回归测试”）
- [ ] `cargo test -p cf-shell cost_events_contract -- --nocapture` 通过，cancelled + null usage 投影合法。（回溯：用户批准 P0“补回归测试”）
- [ ] 主动声明未验证项：未跑全量 workspace、未覆盖 SIGKILL/进程崩溃、未改 U-4/U-5。（回溯：乐团回执规范“主动声明未验证项”）
