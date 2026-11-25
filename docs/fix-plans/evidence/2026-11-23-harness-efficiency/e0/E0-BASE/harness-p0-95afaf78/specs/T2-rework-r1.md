# T2 返工单 R1

## 冻结部分（不得回退）

- `WRITER` 初始化只建 channel/health/spawn。
- path 解析与 `LogWriterCore::open` 在 writer 线程内。
- 现有 gated opener 测试与 failing open 测试。
- U-1/U-2/U-3 实现与测试。

## 必须修

1. `writer_loop` 的 `None` 分支：首个 batch 即使只有 `Flush` 没有 append bytes，也必须增加 `write_errors`；不得 panic。
2. 新增测试：open 失败 + 首次操作仅 Flush → flush 返回 false 且 `write_errors>0`。
3. 新增延迟 open 超时测试：gate 住 opener，用较短 `request_flush` 超时断言 false；释放 opener 后后续 flush 成功。确保失败路径也释放 gate，不挂线程。
4. 删除无行为 `open_core` 包装，直接传 `LogWriterCore::open`。
5. `unified_log.rs` 最终 ≤1000 行；通过删除冗余注释实现，不做高风险模块拆分。
6. 重跑：
   - `cargo test -p cf-telemetry --lib unified_log -- --nocapture`
   - `cargo check -p cf-telemetry`
   - `rustfmt --edition 2024 --check crates/codegen/cf-telemetry/src/unified_log.rs crates/codegen/cf-telemetry/src/unified_log_tests.rs`

## 禁止

- 不得改 external_otlp_* / src/external/** / Cargo.toml / cf-shell / cf-log。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
