# T3 返工单 R1

## 冻结部分

- cf-log `KNOWN_EVENT_NAMES`、三个导出常量、形状+成员校验、未知/畸形消息区分。
- cf-log 24 个契约测试。
- sampler_metrics 投影测试与 phase/outcome 补充。
- shell 契约测试对 4 处本地常量与 cf-log 词表的一致性断言。

## 必须修

- `cost_events.rs` 的 `DETAIL_EVENT` / `METRICS_EVENT` 改回本地字符串常量，不再引用 `cf_log::`。
- `cost_events_progress.rs` 的 `PROGRESS_EVENT` / `PROGRESS_EVENT_KIND` 改回本地字符串常量；可为测试保留 `pub(super)` 可见性，但不引用 `cf_log::`。
- 不得修改 `Cargo.toml`。
- 重跑：
  - `cargo test -p cf-log`
  - `cargo test -p cf-shell cost_events_contract -- --nocapture`
  - `cargo check -p cf-shell`

## 禁止

- 不得改 unified_log、compaction、terminal、collector、docs、模型配置。
- 不得碰 external_otlp_* / src/external/**。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
