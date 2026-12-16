# T2a — 远程 serve 安全基线

## 背景

当前 `qidi agent serve` 会自动生成 48 bit secret、启动时打印 secret 和带密钥 URL，鉴权用普通字符串比较，且没有 Origin、失败限流或连接上限。本任务只做安全基线，不实现设备令牌、不做多客户端 router、不改手机端。

## 改动范围

### 新增

- `crates/codegen/cf-shell/src/agent/server_security.rs`
- `docs/mobile/i0-t2a-serve-security.md`

### 修改

- `crates/codegen/cf-shell/src/agent/mod.rs`（如需要导出新模块）
- `crates/codegen/cf-shell/src/agent/server.rs`
- `crates/codegen/cf-pager/src/app/cli.rs`
- `crates/codegen/cf-pager-bin/src/main.rs`

### 明确不要动

- `mobile/**`
- `android/**`
- `crates/codegen/cf-shell/src/leader/**`
- `deploy/**`
- 任何无关工作区文件

## 功能规格

### 1. Secret 策略

- 移除 `ServeArgs::get_secret` 的自动生成行为。
- `--secret` 或 `QIDI_AGENT_SECRET` 必须提供；缺失时返回明确错误。
- secret 至少 32 字节，不允许首尾空白、空白字符或控制字符。
- 启动日志不得打印 secret，也不得打印带 `server-key` query 的 URL。
- 启动信息只打印监听地址和 `ws://<addr>/ws`，并提示 secret 来自 `--secret`/`QIDI_AGENT_SECRET`、不会回显。

### 2. 常量时间比较

- 新增 `constant_time_eq(a, b)`，用于 bearer token 与 query token 校验。
- 长度不同直接返回 false；同长度按字节 XOR 累积比较。

### 3. Origin 策略

- 新增 `OriginPolicy`：
  - 默认允许无 `Origin` 的非浏览器客户端；
  - 默认允许 Android WebView 合成源 `https://appassets.androidplatform.net`；
  - 其他 Origin 必须通过 `--allowed-origin <origin>` 显式加入；
  - 未允许的 Origin 返回 HTTP 403。
- `--allowed-origin` 可重复，大小写按 URL scheme/host 规范化。
- Origin 校验失败不得进入鉴权分支。

### 4. 鉴失败限流

- 按来源 IP（`IpAddr`）记录最近 60 秒鉴权失败次数；不得按 `SocketAddr`/源端口计数，否则每条新 TCP 连接都会绕过限流。
- 默认 60 秒内最多 5 次失败；超过返回 HTTP 429。
- 鉴权成功后清空该来源失败计数。
- 限流状态只在内存中，不落盘。

### 5. 连接上限

- 默认最大 32 个并发 WebSocket 连接。
- 使用 semaphore 或等价机制，在 upgrade 前 `try_acquire`；满时返回 HTTP 503。
- permit 必须持有到 WebSocket 连接结束，断开/异常时自动释放。

### 6. 消息大小

- 入站 WebSocket text/binary 帧超过现有 `MAX_BUFFER_SIZE`（8 MiB）时关闭连接并记录 warn。
- 不得把超大帧继续转发给 agent。

### 7. AgentMode

- `main.rs` 的 `Serve` dispatch 在构造 `AgentConfig` 后设置：
  - `agent_config.mode = AgentMode::Serve`
- 目的：避免后续模型切换在非 Leader 模式修改全局模型状态。

### 8. 可测试性

新模块必须可在 JVM 无关的 Rust 单测中直接测试：

- `validate_secret`：缺省、过短、空白、合法。
- `constant_time_eq`：相同、不同、长度不同。
- `OriginPolicy`：无 Origin、默认合成源、显式允许源、拒绝源。
- `AuthRateLimiter`：未超限、超限、60 秒窗口过期、成功重置；key 必须为 `IpAddr`，同 IP 不同源端口共享预算。

## 约束

- Rust 风格遵循 rustfmt/clippy。
- 不引入新 crate；标准库与现有 axum/tokio 足够。
- 不修改 ACP 协议形状，不改变 `?server-key=` 兼容性（设备令牌是后续 I4）。
- 不实现 TLS termination；公网 TLS 仍由隧道承担。
- 不打印任何 secret。

## 验收标准

- [ ] `cargo fmt --all -- --check` 通过（至少对本任务改动文件）。
- [ ] `cargo test -p cf-shell agent::server_security --lib` 通过。
- [ ] `cargo check -p cf-pager-bin` 通过。
- [ ] `qidi agent serve` 未提供 secret 时明确失败，不再自动生成。
- [ ] 启动输出不含 secret 和 `server-key=`。
- [ ] 源码中 `validate_auth` 使用 `constant_time_eq`。
- [ ] Origin 拒绝返回 403，鉴权失败限流返回 429，连接满返回 503。
- [ ] 真实 HTTP 冒烟：同一 IP 连续 6 次错误鉴权，第 6 次返回 429（每次使用不同 TCP 源端口）。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-28）

1. `server_security.rs`：`AuthRateLimiter` 的 key 从 `SocketAddr` 改为 `IpAddr`；公开 API 与测试同步修改。
2. `server.rs`：调用限流器时传 `addr.ip()`，日志仍可打印完整 `SocketAddr`。
3. 增加真实 HTTP 验收脚本或命令，证明同 IP 不同源端口共享失败预算。
4. 冻结以下已验收部分，不得回退或顺手重构：secret 校验、常量时间比较、OriginPolicy、连接 semaphore、消息大小限制、AgentMode::Serve、启动不打印 secret。
