# T2b1 — serve 背压、慢客户端驱逐与 pong 超时

## 背景

T2a 已完成鉴权与连接上限，但 WebSocket 与 agent 之间的队列仍为无界通道；慢客户端、僵死连接可能造成内存增长或任务泄漏。本任务只做连接级背压与健康驱逐，不做 serve lock、readiness、graceful shutdown、systemd 或 leader 改造。

## 改动范围

### 新增

- `crates/codegen/cf-shell/src/agent/server_backpressure.rs`
- `docs/mobile/i0-t2b1-backpressure.md`

### 修改

- `crates/codegen/cf-shell/src/agent/mod.rs`
- `crates/codegen/cf-shell/src/agent/server.rs`
- `crates/codegen/cf-pager/src/app/cli.rs`
- `crates/codegen/cf-pager-bin/src/main.rs`

### 明确不要动

- `mobile/**`
- `android/**`
- `crates/codegen/cf-acp-lib/**`
- `crates/codegen/cf-shell/src/leader/**`
- `deploy/**`
- 任何无关工作区文件

## 功能规格

### 1. 可调参数

新增 `ServerConfig` 字段与 `ServeArgs` 参数：

- `channel_capacity` / `--channel-capacity`：默认 256。
- `write_timeout` / `--write-timeout-secs`：默认 10 秒。
- `pong_timeout` / `--pong-timeout-secs`：默认 45 秒。

0 值视为无效，回退默认值并记录 warn。所有参数必须传入 `ServerState` 供连接任务使用。

### 2. 有界队列

以下通道改为 `tokio::sync::mpsc::channel(channel_capacity)`：

- WS -> agent 入站队列 `to_agent_tx/to_agent_rx`。
- agent -> WS 出站队列 `from_agent_tx/from_agent_rx`。
- 持久 agent 的新连接控制通道 `conn_tx/conn_rx`。

`AcpGatewaySender` 仍使用现有无界通道（`cf-acp-lib` API 限制），本任务不修改该 crate；但必须在 relay 目的地失效时立即清空目的地，避免继续累积。

### 3. 慢客户端驱逐

- WS -> agent 入站发送使用 `write_timeout` 超时；超时或 channel closed 时记录 warn 并结束连接。
- agent -> WS 出站使用 `try_send`；队列满时记录 warn、清理对应 relay 目的地并结束连接。
- WebSocket 写入使用 `write_timeout` 超时；超时或发送失败时结束连接。
- 任一方向任务结束后，继续 abort 另一任务，确保 socket 与 channel 全部释放。

### 4. Relay 目的地身份

- 为每个 WebSocket 连接生成单调 `connection_id: u64`。
- `RelayDest` 从 `Option<Sender>` 改为 `Option<RelayConnection { id, tx }>`。
- 清理 relay 目的地时，只有当前 `id` 匹配才能清空，避免旧连接失败时误清新连接的 relay。

### 5. Pong 看门狗

新增 `server_backpressure.rs`：

- `PongWatchdog` 使用 `Arc<AtomicU64>` 保存最近 pong 的毫秒时间戳。
- API：
  - `new(timeout: Duration)`
  - `record_pong()`
  - `record_pong_at(now_ms: u128)`（测试 seam）
  - `is_timed_out()`
  - `is_timed_out_at(now_ms: u128)`（测试 seam）
- 连接建立时初始化时间戳。
- 收到 `Message::Pong` 时更新时间戳。
- keepalive tick 检查 `is_timed_out()`；超时记录 warn 并结束连接。
- 默认 45 秒，至少覆盖 3 个 15 秒 keepalive 周期。

### 6. 测试

`server_backpressure.rs` 单元测试：

- 新连接不会立即超时。
- 超过 timeout 未收到 pong 会超时。
- 收到 pong 后重置计时。
- 边界时间点等于 timeout 时视为超时。

`server.rs` 增加或更新测试，覆盖：

- `connection_id` 单调递增。
- relay 清理只在 id 匹配时发生（如提取为 helper）。

## 约束

- 不引入新 crate。
- 不修改 ACP 协议或 `cf-acp-lib`。
- 不改变 T2a 的 secret/Origin/限流/连接上限行为。
- 不打印 secret。
- 遵守 rustfmt/clippy。

## 验收标准

- [ ] `rustfmt --edition 2024 --config skip_children=true --check <changed files>` 通过。
- [ ] `cargo test -p cf-shell agent::server_backpressure --lib` 通过。
- [ ] `cargo test -p cf-shell agent::server --lib` 通过（如有测试）。
- [ ] `cargo check -p cf-pager-bin` 通过。
- [ ] `cargo build -p cf-pager-bin --bin qidi` 通过。
- [ ] 真实 HTTP/WebSocket 冒烟：使用 `--pong-timeout-secs 2`，连接后不回复 pong，服务端在约 2 秒后关闭连接。
- [ ] 真实冒烟：`--channel-capacity 1 --write-timeout-secs 1` 时，慢读/僵死客户端最终被驱逐，不产生无限等待。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-28）

1. `server.rs` 新连接控制通道发送不得在持有 `agent_conn_tx` mutex 时 `await`：先在锁内克隆 sender/初始化线程，释放锁后再发送。
2. 控制通道发送使用 `tokio::time::timeout(policy.write_timeout, ...)`；超时、closed 或 sender 缺失时记录 warn 并立即从 `handle_connection` 返回，释放 socket 与 channel。
3. 提取可测 helper（例如 `deliver_connection_with_timeout`），增加“控制队列满时按 timeout 返回”的单测。
4. `cli.rs` 的 256/10/45 默认值必须复用 `cf_shell::agent` 导出的常量（或由其派生），禁止三处魔法数字漂移。
5. 冻结其余已验收部分：有界 WS 队列、relay 身份清理、pong watchdog、写超时、慢客户端驱逐。
6. 冒烟服务必须按精确 PID 停止并复查 `ps`，不得遗留后台进程。
