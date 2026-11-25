# P0 指挥官审计记录（2026-11-25）

## 任务

用户批准 P0：修 E0 四个数据缺口、U-4～U-6、补回归测试、重跑 15-run E0。

## 切片结论

- T1 E0 collector：ACCEPT（R0→R1→R2，独立审计最终 PASS）。capability_mode declared 门控、fallback JSONL 错误 fail-closed、terminal 解析错误 fail-closed、T-SYMBOL evidence-root 闸门均闭环；Python 103/103。
- T2 U-4 unified_log：ACCEPT（R0→R1，独立审计 PASS）。首次 path/open 移出生产者线程；纯 Flush open 失败计数；延迟 open 超时回归；生产文件 999 行；cf-telemetry 171/171。
- T3 U-5 cf-log 词表：ACCEPT（R0→R1→R2，独立审计静态 PASS + 指挥官动态验收）。KNOWN_EVENT_NAMES 三项、形状/未知可区分、shell 4 处本地常量由契约测试钉住；cf-log 24/24、cost_events 66/66。
- T4 U-6 compaction：ACCEPT（R0→R1，独立审计最终 PASS）。RAII guard 首 await 前创建、三后端 stream 边界、finish/disarm、Drop exactly-once、Option<u64> null/estimate 投影；真实 pre/post-stream outer-future drop 回归；compaction cost 15/15、compaction_cost 8/8、contract 1/1。

## 总质检

- `cargo check --workspace`：exit 0，仅既有 cf-shell unused import warning。
- `cargo test -p cf-telemetry --lib`：171 passed / 0 failed。
- `cargo test -p cf-log`：24 passed / 0 failed。
- `cargo test -p cf-shell --lib cost_events`：66 passed / 0 failed。
- `git diff --check`：通过。

## WARN

- T3 新增部分契约断言缺少自定义失败消息（风格，非语义）。
- `payload_accounting.rs` 存在大量既有未格式化内容；本轮新增 guard 代码已按现有风格书写，未为格式重写大文件。
- T4 真实 post-stream drop 端到端测试只覆盖 ChatCompletions；Responses/Messages 仍为静态边界 + guard 层测试。

## 审计席说明

- 魔搭 DeepSeek Pro / Qwen397B 均因余额不足 429 不可用；seat-audit 因 402 不可用。
- 最终独立审计由主模型异会话执行，模型独立性降级，已记录。
- 临时 Kimi 直连 key 已验证 200，但连续审计请求后 429 credit balance low，未继续重试。

## 禁改面

- 用户既有 `external_otlp_*` 三项修改未触碰。
- 未修改 `Cargo.toml`、docs、模型配置（模型配置为用户单独授权的 seat-coder/u2-flash 与临时 Kimi 直连条目，不在本代码提交内）。

结论：P0 代码 ACCEPT，可提交并进入新 15-run E0。

## 最终 E0 收尾

- 最终 harness 增加 `compaction_instrumentation=complete-v1`，compaction 无事件在合法 sampler、无解析错误、有门控时输出观测零；缺门控/无 sampler/解析错误仍 null。
- 最终 15-run（r22–r26）全部 `verify_rc=0`、`run_validity=valid`、0 safety event。
- Collector：15/15 无 missing fields，数据完整率 100%。
- 模型：`seat-coder` → `u2-flash`；binary SHA256 `3c91d399c56327b872d9b1257c7a10626bfabda29e2e6934bf10c5c9d83512dc`。
- 结论：P0 全部验收闭环，可开启 E1/E2；本轮未实施 E2。
