# T2 — U-4 unified_log 首次 I/O 移出生产者线程

## 背景

用户批准 P0 修 U-4～U-6。审计原文：“U-4 LazyLock 首次初始化仍会在首个生产者线程做一次文件 open/trim。”当前 `WRITER` 初始化闭包在 spawn writer 线程之前同步调用 `LogWriterCore::open`，与“生产者不碰文件系统”的设计注释不符。

## 改动范围

允许修改：

- `crates/codegen/cf-telemetry/src/unified_log.rs`
- `crates/codegen/cf-telemetry/src/unified_log_tests.rs`

明确不要动：

- `replace_path` / Windows FFI（U-3 已冻结）
- U-1 trim reopen 状态机、U-2 shutdown helper 与退出路径
- `cf-log`、`cf-shell`、任何 `Cargo.toml`
- 用户既有 `external_otlp_*` / `src/external/**` 未提交改动

## 功能规格

- `WRITER: LazyLock<WriterHandle>` 初始化只做：
  1. 创建有界 channel；
  2. 创建 health counters；
  3. spawn writer 线程。
- `LogWriterCore::open(path, max_size, health)` 必须在 writer 线程内部、进入 `writer_loop` 前执行。
- `writer_loop` 接收 path/max_size（或等价的延迟 open 参数），在 writer 线程完成 open；open 失败时按现有 `None` 分支计数 `write_errors`，不得 panic。首个 batch 即使只包含 `Flush` 也必须增加 `write_errors`，不能只在有 append bytes 时计数。
- 测试辅助 `spawn_writer_thread` 同步采用相同延迟 open 语义。
- 公开 API `emit/info/warn/error/debug/flush/writer_health/shutdown_flush_and_report` 签名与调用方式不变。
- 首次 `flush()` 的现有 2 秒超时包含延迟 open 时间；不得新增配置或改变超时值。
- 增加 test-only opener/barrier seam，证明：
  - writer handle 初始化/spawn 在 open 完成前返回；
  - 首次 flush 会等待延迟 open 完成；
  - open 失败时生产者不 panic，health 可见错误；
  - 首次操作仅为 `Flush` 且 open 失败时，`write_errors` 仍增加；
  - 延迟 open 超过 flush 超时预算时 flush 返回 false，释放 opener 后后续 flush 成功。
- 不引入运行时环境变量或 feature flag。
- 删除无行为的 `open_core` 包装，直接传 `LogWriterCore::open`。
- 生产文件 `unified_log.rs` 最终不得超过 1000 行；优先删除冗余注释，不做高风险模块拆分。

## 问题定性

- 点问题：仅修 unified_log 首次初始化位置，不泛化到其它 LazyLock。
- 类问题不成立：其它 LazyLock 不共享该 writer 生命周期。

## 被否方案

- 在 `WRITER` 初始化闭包中先 spawn 一个 open 线程再等待：仍阻塞首个生产者，未修根因。
- 用 `OnceLock` 替换 `LazyLock`：只解决“是否已初始化”查询，不解决首次 open 的生产者 I/O。
- 忽略慢盘首次 flush 超时：会掩盖真实行为，必须保留现有超时并测试。

## 约束

- 遵循 rustfmt；不新增依赖、配置、公开 CLI。
- 编码手只跑靶向测试，不跑全量 workspace。
- 禁止 `git commit`、`git push`、清理磁盘、杀进程。
- 开工记录 `git status --porcelain crates/codegen/cf-telemetry` 基线；收尾用 `git diff --stat` 证明禁改面零改动。
- 每约 15 次工具调用更新 `target/tmp/p0/T2-progress.md`；输出超 40 行只贴 `tail -20`。

## 验收标准

- [ ] `LogWriterCore::open` 的调用点只位于 writer 线程内部，`WRITER` 初始化闭包无文件 open/trim。（回溯：用户批准 P0“修 U-4”）
- [ ] 新增测试证明 writer handle 初始化不被 open 阻塞，首次 flush 等待 open 完成。（回溯：推导自审计 U-4“首次初始化仍在首个生产者线程做文件 open/trim”）
- [ ] open 失败时 writer loop 走现有 `None` 分支，`write_errors` 增加且生产者不 panic；首次操作仅为 Flush 时也计数。（回溯：推导自 U-4 延迟 open 的错误边界）
- [ ] 延迟 open 超时回归测试通过：flush 在预算内返回 false，释放 opener 后后续 flush 成功。（回溯：独立审计 T2-4 缺口）
- [ ] `unified_log.rs` ≤1000 行，且已删除无行为 `open_core` 包装。（回溯：独立审计 T2-8 结构质量）
- [ ] `cargo test -p cf-telemetry --lib unified_log -- --nocapture` 通过。（回溯：用户批准 P0“补回归测试”）
- [ ] `cargo check -p cf-telemetry` 通过且零新增 warning。（回溯：用户批准 P0“修 U-4”）
- [ ] 主动声明未验证项：未跑全量 workspace、未改 U-1/U-2/U-3、未处理 U-5/U-6。（回溯：乐团回执规范“主动声明未验证项”）
