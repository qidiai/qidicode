# T4 返工单 R1

## 冻结部分

- RAII guard、三后端 stream 边界、finish/disarm、Drop exactly-once、Option<u64> 投影全部保留，不得回退。
- 现有 pre-stream 真实 drop、连接失败、post-stream guard 单元测试、契约投影测试保留。

## 必须修

1. 新增一条真实 `generate_session_compact` outer-future drop 测试（至少 ChatCompletions）：
   - loopback HTTP/SSE server 先建立 stream 并发送至少一个有效 chunk，然后保持 pending；
   - 测试确认 server 已写出 stream 响应后 drop 外层 future；
   - 断言恰好一条 `outcome="cancelled"` 且 `usage_source="estimate"`、estimate 与入口计算值一致。
2. 修正 `cost_events_compaction_tests.rs:191-195` 附近旧注释：失败请求只在 stream 建立后才保留 estimate；建立前失败为 null usage。
3. 重跑三条靶向测试：
   - `cargo test -p cf-shell cost_events_compaction -- --nocapture`
   - `cargo test -p cf-shell compaction_cost -- --nocapture`
   - `cargo test -p cf-shell cost_events_contract -- --nocapture`
4. `cargo check -p cf-shell` 与 `git diff --check`。

## 禁止

- 不得改 T3 cf-log 词表/常量/投影测试语义。
- 不得改 external_otlp_* / src/external/** / Cargo.toml / docs / 模型配置。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
