# T2b2a — serve 单实例锁、readiness 与优雅退出

## 背景

T2b1 已完成连接级背压，但 serve 仍是“首次连接才懒加载 agent”，没有单实例锁、readiness 和 SIGTERM 优雅退出。systemd/隧道无法判断服务是否真正可用，也可能出现同 QIDI_HOME 双 agent。本任务只做服务端生命周期，不改部署文件、不实现 leader attach、不改 ACP 协议。

## 改动范围

### 新增

- `docs/mobile/i0-t2b2a-lifecycle.md`

### 修改

- `crates/codegen/cf-shell/src/agent/server.rs`
- `crates/codegen/cf-pager-bin/src/main.rs`

### 明确不要动

- `mobile/**`
- `android/**`
- `crates/codegen/cf-shell/src/leader/**`
- `deploy/**`
- `.github/workflows/**`
- 任何无关工作区文件

## 功能规格

### 1. 单实例锁

- `run_agent_server` 启动时使用 `crate::leader::LeaderLock::new(&agent_config.grok_com_config.grok_ws_url)`。
- `try_acquire()` 失败时立即返回清晰错误：已有 serve/leader 持有同一 QIDI_HOME + WS URL 锁。
- 获取成功后 `write_pid()`，并持有 lock 直到服务器退出。
- 本阶段不实现 `--attach`；已有 leader 时 serve 明确拒绝，不能静默再起第二个 agent。

### 2. Agent  eager 初始化

- 在 `run_agent_server` 中创建有界 `NewConnectionChannels` 控制通道，并在开始 accept 前启动持久 agent 线程。
- `ServerState.agent_conn_tx` 在启动时即为 `Some(sender)`，不再由 `handle_connection` 懒初始化。
- 新增 `ServerState.ready: Arc<AtomicBool>`。
- `run_persistent_agent` 在 `MvpAgent::new` 成功后设置 `ready=true`；线程退出时设置 `ready=false`。
- `handle_connection` 只负责克隆 sender、限时注册通道；注册失败立即返回。
- 保留 T2b1 的有界队列、超时、relay 身份清理、pong watchdog 和慢客户端驱逐。

### 3. Health / Readiness

新增路由：

- `GET /health`：始终返回 HTTP 200，body 为通用 JSON，例如 `{"status":"ok"}`。
- `GET /ready`：
  - `ready=true` 返回 HTTP 200 `{"status":"ready"}`；
  - `ready=false` 返回 HTTP 503 `{"status":"starting"}`。
- 两个端点不返回 secret、路径、模型、会话或其他敏感信息。
- 提取纯函数 `health_response()` / `readiness_response(ready)` 便于单测。

### 4. 优雅退出

- 新增 `ServerState.shutdown: CancellationToken`。
- 监听 Ctrl+C 与 Unix SIGTERM。
- 收到信号后：
  1. 记录 info；
  2. `shutdown.cancel()`；
  3. 所有 `handle_connection` 的 read/write select 增加 `shutdown.cancelled()` 分支，abort 双方任务并关闭 socket；
  4. `axum::serve` 使用 `with_graceful_shutdown` 等待连接任务收尾。
- 服务器返回后释放 state 和 `agent_conn_tx`，持久 agent 线程因控制通道关闭而退出，并设置 `ready=false`。
- 不得通过 `std::process::exit` 绕过正常清理。

### 5. 日志

- 启动日志增加 lock 状态、health/ready 路径。
- 关闭日志包含 shutdown 原因与活跃连接数（若容易获取）。
- 仍不得打印 secret 或带 `server-key=` 的 URL。

## 约束

- 不引入新 crate。
- 不修改 `LeaderLock` 语义。
- 不实现 TLS、不做公网暴露、不修改 systemd/隧道。
- 不改变 T2a/T2b1 的鉴权、Origin、限流、连接上限和背压行为。
- 遵守 rustfmt/clippy。

## 验收标准

- [ ] scoped rustfmt 通过。
- [ ] `cargo test -p cf-shell --lib agent::server` 通过。
- [ ] `cargo check -p cf-pager-bin` 或更强 build 通过。
- [ ] 真实启动后 `GET /health` 返回 200；`GET /ready` 最终返回 200。
- [ ] 同 QIDI_HOME + WS URL 启动第二个 serve 实例时，第二个明确失败并提示锁已被持有。
- [ ] 发送 SIGTERM 后进程在合理时间内退出，监听端口关闭，无残留 agent/serve 进程。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-28）

1. 扩围允许修改 `crates/codegen/cf-pager-bin/src/main.rs`：Serve 模式不得再启动通用 `_signal_flush` 看门狗，避免它先于 `run_agent_server` 调用 `std::process::exit`。
2. 将 telemetry flush 拆为可复用函数；Serve 正常返回后调用 flush，其他 agent 模式保留原信号退出行为。
3. `server.rs` 的 Unix shutdown signal 增加 SIGHUP，统一返回 `sighup` 原因并走优雅退出。
4. 调整启动顺序：先 bind listener，再 spawn eager agent，避免端口占用时白白启动 agent。
5. 真实冒烟必须验证 SIGTERM/SIGINT/SIGHUP 后退出码为 0、锁文件被删除、端口关闭、无残留进程。
6. 冻结其余已验收部分：LeaderLock 单实例、eager agent、/health、/ready、连接 draining、T2a/T2b1 安全与背压行为。


## R2 返工单（2026-11-28）

1. 将 shutdown signal 监听前移到 eager agent 启动之前：启动时创建 `CancellationToken` 与信号等待任务，收到 SIGTERM/SIGINT/SIGHUP 立即记录原因并 cancel。
2. `axum::serve` 的 graceful future 只等待该 shutdown 任务/令牌，不得在 serve 开始后才首次注册 signal handler。
3. 若 agent 启动期间已收到 shutdown，跳过 accept/serve，按正常清理路径释放锁并返回 `Ok(())`。
4. 增加真实冒烟：进程启动后立即（不等 `/ready`）发送 SIGTERM，验证退出码 0、锁文件删除、端口关闭、无残留。
5. 冻结 R1 已验收部分：Serve 跳过通用看门狗、flush_telemetry、SIGHUP、先 bind 后 spawn、单实例锁、health/ready、连接 draining。
