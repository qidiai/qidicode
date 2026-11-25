# T3 返工单 R2

## 背景

指挥官全量 `cargo test -p cf-shell --lib cost_events` 发现 65 passed / 1 failed：`cost_events_tests::events_contain_only_cost_metadata` 仍按旧 key 列表断言 sampler_metrics，不含 T3 新增的 `phase` 与 `outcome`。

## 改动范围

允许修改：

- `crates/codegen/cf-shell/src/session/acp_session_impl/cost_events_tests.rs`

明确不要动：

- 任何生产代码、cf-log、其它测试、Cargo.toml、docs、模型配置。
- external_otlp_* / src/external/**。

## 必须做

- 更新 `events_contain_only_cost_metadata` 中 sampler metrics 的期望 key 列表，加入 `phase` 与 `outcome`，保持其余断言不变。
- 重跑 `cargo test -p cf-shell --lib cost_events -- --nocapture`，必须 66/66 通过。
- `git diff --check`。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
