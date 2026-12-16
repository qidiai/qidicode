# I2 — 多端协同 Session Hub

- 日期：2026-11-29
- 状态：Implemented（A/B/C/D 已完成并通过集成审计）
- 目标：让 `qidi agent serve --attach` 成为机器 leader 的 WebSocket transport，多个手机/浏览器与 TUI 共享同一会话。
- 非目标：I2 不自动 spawn leader；不改设备令牌；不做 iOS；不引入新的手机执行沙箱。

## 1. 冻结架构

```text
Mobile / browser WS clients
  -> qidi agent serve --attach
     * WS secret / Origin / rate limit / connection cap
     * one bounded LeaderClient per WebSocket
     * no MvpAgent / no LeaderLock / no relay
  -> machine leader
     * LeaderLock + MvpAgent + AuthManager + managed policy
     * SessionHub: subscribers / driver / initialize coordinator
     * per-client capability filter + bounded queues
  -> TUI / IDE / headless IPC clients
```

### 1.1 模式

- 保留现有 `qidi agent serve` 直连模式，兼容旧部署。
- 新增 `qidi agent serve --attach`：
  - 必须连接已有 leader；
  - leader 不存在或未声明 `session_hub_v1` 时明确失败；
  - 不调用 `connect_or_spawn`；
  - 不获取/释放 `LeaderLock`；
  - 不创建 `MvpAgent`；
  - 不接受静默忽略的 leader-owned 策略参数；至少显式 warning，推荐拒绝 `--model/--yolo/--permission-mode/--plugin-dir/--grok-ws-url/--grok-ws-origin`。
- 自动 spawn leader 留到后续迭代，必须使用 typed policy handoff，禁止复用当前只传 env URL 的 subprocess 路径。

### 1.2 冻结 public API

`leader/protocol.rs`：

```rust
pub struct LeaderCapabilities {
    // existing fields...
    #[serde(default)]
    pub session_hub_v1: bool,
}
```

`leader/client.rs`：

```rust
pub struct LeaderClientPolicy {
    pub inbound_capacity: usize,
    pub outbound_capacity: usize,
    pub write_timeout: std::time::Duration,
}

pub struct BoundedLeaderClient {
    // registration(), send().await, recv().await,
    // disconnect_reason(), cancel()
}

impl LeaderClient {
    pub async fn connect_bounded(
        socket_path: std::path::PathBuf,
        client_type: &str,
        mode: ClientMode,
        capabilities: ClientCapabilities,
        policy: LeaderClientPolicy,
    ) -> Result<BoundedLeaderClient, ClientError>;
}
```

`agent/ws_adapter.rs`：

```rust
pub struct LeaderAttachment {
    pub socket_path: std::path::PathBuf,
    pub client_policy: cf_shell::leader::LeaderClientPolicy,
}

pub async fn run_ws_adapter(
    config: crate::agent::ServerConfig,
    attachment: LeaderAttachment,
) -> anyhow::Result<()>;
```

`LEADER_PROTOCOL_VERSION` 保持 `1`，通过 additive capability 扩展兼容旧客户端。

### 1.3 冻结 wire contract

Detach 使用独立扩展方法，避免与 terminal close 混淆：

```json
{
  "jsonrpc": "2.0",
  "id": 42,
  "method": "x.ai/session/detach",
  "params": { "sessionId": "..." }
}
```

- detach：leader 拦截，取消订阅/转移 driver；最后订阅者走现有 evict；返回 `{"success": true}`；不转发 agent。
- terminal close：仍为 `x.ai/session/close`，仅 driver 可调用，转发 agent 并清理路由。
- 手机“新会话/恢复其它会话”发 detach；“断开连接”只关闭 socket。

---

## 2. Workstream A — leader/router

### 文件所有权

- `crates/codegen/cf-shell/src/leader/protocol.rs`
- `crates/codegen/cf-shell/src/leader/server.rs`
- `crates/codegen/cf-shell/src/leader/client.rs`
- `crates/codegen/cf-shell/src/leader/mod.rs`
- `crates/codegen/cf-shell/src/leader/test_support.rs`
- `crates/codegen/cf-shell/src/agent/app.rs`
- `crates/codegen/cf-shell/src/agent/mvp_agent/acp_agent.rs`
- 新增 `crates/codegen/cf-shell/tests/test_leader_session_hub.rs`

### 任务

1. 抽取可测试 `SessionHub`：subscribers、driver、interaction cache、detach/evict。
2. `InitializeCoordinator`：
   - 只转发第一次全局 initialize；
   - 缓存成功响应；
   - 后续/并发 initialize 用缓存响应并替换为各自 JSON-RPC id；
   - 按 client patch model/mcpApps；
   - 失败不缓存。
3. `MvpAgent::initialize` 防御：仅在 `auth_method_id` 仍为 None 时发布默认 auth method。
4. capability-aware driver election：
   - 保留 capable driver；
   - 断开时选 capable 且最低稳定 ClientId；
   - 无 capable driver 时 driver-only 请求回 `-32601`，不挂起。
5. per-subscriber mobile capability filter：
   - 解析 initialize `_meta.qidiMobile.capabilities`；
   - shared interaction 只发给支持的 subscriber；
   - 拒绝请求回 method_not_found，通知丢弃。
6. detach/close 语义。
7. bounded leader event/client/agent queues；慢客户端只驱逐自己，不阻塞 fast client。
8. `session_hub_v1` capability。

### 验收

- 只有一次 initialize 到 agent，多客户端 auth 不降级。
- detach 不 terminal close；最后订阅者只 evict 一次。
- capable driver 选举确定。
- 慢客户端被驱逐，快客户端无损。
- 现有 leader 测试全绿。

---

## 3. Workstream B — WS adapter

### 文件所有权

- `crates/codegen/cf-shell/src/agent/server.rs`
- 新增 `crates/codegen/cf-shell/src/agent/ws_adapter.rs`
- `crates/codegen/cf-shell/src/agent/mod.rs`
- `crates/codegen/cf-pager/src/app/cli.rs`
- `crates/codegen/cf-pager-bin/src/main.rs`

### 任务

1. 抽取 WS transport 公共部分，保留 direct serve 行为。
2. 新增 `--attach` CLI 与 dispatch。
3. attach 模式启动一个 adapter control registration，验证 `session_hub_v1`，用于 readiness 和保活。
4. 每个 WS 创建独立 bounded `LeaderClient`：
   - `ClientMode::Stdio`
   - `client_type="qidi-mobile"`
   - `terminal=false/fs_read=false/fs_write=false`
   - 不覆盖 leader 的 yolo/auto/model 策略。
5. 原样转发 ACP payload；不在 adapter 重复做 I1d direct-serve filter。
6. leader disconnect 关闭对应 WS，交给手机重连。
7. `/ready` 反映 leader attachment ready；adapter shutdown 只关闭自己的注册，不 stop leader。
8. attach 模式拒绝/警告 leader-owned 策略参数。

### 验收

- attach 不获取 LeaderLock、不创建 MvpAgent、不 spawn leader。
- 两个 WS 映射到两个不同 leader ClientId。
- 数据客户端注册为 Stdio，不是 Headless。
- leader 断开时 WS 关闭。
- direct serve 原有测试与行为不回退。

---

## 4. Workstream C — 多客户端验收测试

### 文件所有权

仅测试/验收文件：

- `crates/codegen/cf-shell/tests/common/leader_hub.rs`
- `crates/codegen/cf-shell/tests/common/agent_serve.rs`
- `crates/codegen/cf-shell/tests/fixtures/leader_hub/*.json`
- `crates/codegen/cf-shell/tests/test_leader_hub_routing.rs`
- `crates/codegen/cf-shell/tests/test_leader_hub_interactions.rs`
- `crates/codegen/cf-shell/tests/test_leader_hub_lifecycle.rs`
- `crates/codegen/cf-shell/tests/test_leader_hub_policy.rs`
- `crates/codegen/cf-shell/tests/test_agent_serve_multiclient.rs`
- `crates/codegen/cf-shell/tests/test_agent_serve_backpressure.rs`
- `scripts/acceptance/lib/acp_client.mjs`
- `scripts/acceptance/mobile_multiclient_accept.mjs`

### 覆盖矩阵

- HUB-01 同会话广播、跨会话隔离、driver-only、请求 ID 冲突。
- HUB-02 permission/ask/plan 任意端回答、race、first-answer-wins。
- HUB-03 late-joiner pending replay。
- HUB-04 interaction_resolved eviction/幂等。
- HUB-05 capable driver disconnect transfer。
- HUB-06 多客户端 initialize/auth 稳定。
- HUB-07 detach vs terminal close。
- HUB-08 policy preservation。
- HUB-09 bounded queue/slow client。
- HUB-10 reconnect/live-load buffer。
- WS-01 两个真实 WS 客户端共享会话。
- WS-02 leader disconnect 关闭 WS。
- WS-03 attach 模式 lock/PID 不变。

### 验收

- 所有新增测试可重复、无外部网络依赖。
- `cargo test -p cf-shell --test test_leader_hub_*` 通过。
- `cargo test -p cf-shell --test test_agent_serve_*` 通过。
- `node --check scripts/acceptance/mobile_multiclient_accept.mjs` 通过。

---

## 5. Workstream D — 手机 detach 语义

### 文件所有权

- `mobile/app.js`
- `mobile/test/app.integration.test.js`
- `mobile/README.md`

### 任务

1. “新会话”与“恢复其它会话”将 `session/close` 改为 `x.ai/session/detach`。
2. “断开连接”只关闭 WebSocket，不发送 terminal close。
3. 更新集成测试：detach 参数、响应、失败不影响后续操作。
4. 更新 README：detach 与 terminal close 的区别。
5. 不实现显式 terminal close UI。

### 验收

- 新会话/恢复会话发送 `x.ai/session/detach { sessionId }`。
- 断开只关闭 socket。
- 不再向旧服务器发送未实现的 `session/close`。
- mobile 全套测试通过。

---

## 6. 并行与合并顺序

1. A、C、D 可立即并行；C/D 按冻结 wire/API 编写。
2. B 可与 A 并行开发，但 B 的编译依赖 A 的 `BoundedLeaderClient`/`session_hub_v1`。
3. 合并顺序：A → B → C → D。
4. 每个 worktree 由指挥官审计后提交；主仓库只做 cherry-pick/merge，不由编码手提交。
5. 合并后运行完整 Rust + mobile + 多客户端 acceptance。

---

## 7. 风险与约束

- 不做 auto-spawn，避免当前 subprocess 丢策略。
- 不把单槽 relay 改成无脑广播。
- 不在 adapter 重复过滤，否则可能提前拒绝本可由其它 capable subscriber 处理的消息。
- 不允许慢客户端阻塞 router loop。
- 不改变 `LEADER_PROTOCOL_VERSION`，只加 capability。
- 不触碰无关工作区改动。
