# I1d — 手机能力协商与服务端 gating

## 背景

I1a-I1c 已实现 Plan/Ask/Steer，但手机端尚未声明能力，服务端仍会向不支持这些扩展的客户端发送反向请求。目标是让 `initialize._meta.qidiMobile.capabilities` 真正参与服务端过滤，而不是单边口号。

本阶段先覆盖当前手机直连的 `qidi agent serve` 路径；leader 多客户端 transport 在 I2 接入时复用同一过滤器。

## 改动范围

### 新增

- `crates/codegen/cf-shell/src/agent/client_capabilities.rs`
- `docs/mobile/i1d-capability-negotiation.md`

### 修改

- `crates/codegen/cf-acp-lib/src/gateway.rs`
- `crates/codegen/cf-acp-lib/src/message.rs`
- `crates/codegen/cf-shell/src/agent/mod.rs`
- `crates/codegen/cf-shell/src/agent/server.rs`
- `mobile/app.js`
- `mobile/test/app.integration.test.js`
- `mobile/README.md`

### 明确不要动

- `android/**`
- `deploy/**`
- `.github/workflows/**`
- `crates/codegen/cf-shell/src/leader/**`（I2 再接入）
- 其它无关工作区文件

## 功能规格

### 1. 手机 initialize 能力声明

`mobile/app.js` 的 initialize 请求增加：

```json
{
  "protocolVersion": 1,
  "clientCapabilities": {},
  "_meta": {
    "qidiMobile": {
      "capabilities": {
        "planMode": true,
        "askUserQuestion": true,
        "interject": true,
        "modelSwitch": false,
        "sessionList": false
      }
    }
  }
}
```

### 2. `MobileClientCapabilities`

新增 `agent/client_capabilities.rs`：

- 字段：`plan_mode`、`ask_user_question`、`interject`、`model_switch`、`session_list`。
- `from_initialize_params(params)`：
  - 读取 `params._meta.qidiMobile.capabilities`；
  - 缺失或不是对象时返回 `None`，表示旧客户端，不做过滤。
- `allows_method(method)`：
  - `x.ai/exit_plan_mode` → `plan_mode`
  - `x.ai/ask_user_question` → `ask_user_question`
  - `x.ai/session/interjection` → `interject`
  - 其它方法默认允许，保持前向兼容。
- 提供共享类型 `Arc<RwLock<Option<MobileClientCapabilities>>>` 或等价封装。

### 3. ACP Gateway 过滤器

`cf-acp-lib` 增加通用客户端消息过滤器：

- `AcpGatewayReceiver::with_client_message_filter(...)`。
- 过滤器签名：`Fn(&AcpClientMessage) -> bool`。
- `AgentSide` 转发每条消息前调用过滤器：
  - 允许：正常转发。
  - 拒绝请求：向对应 `response_tx` 返回 `acp::Error::method_not_found()`，避免 agent 永久等待。
  - 拒绝通知：直接丢弃。
- `ClientSide` 行为不变。
- 提供 `client_message_method_name(&AcpClientMessage) -> &str`：
  - 标准消息返回 ACP method name；
  - `ExtMethod/ExtNotification` 返回内层 `request.method`。

### 4. serve 接线

`agent/server.rs`：

- `NewConnectionChannels` 增加共享 `mobile_capabilities`。
- `handle_connection` 创建共享状态并传给 agent thread。
- WS 入站帧在转发给 agent 前解析：
  - 若是 `initialize` 请求，读取 `_meta.qidiMobile.capabilities` 并更新共享状态。
- `setup_acp_connection` 为 `GatewayReceiver` 安装过滤器：
  - 未声明能力（None）→ 允许全部，兼容 TUI/旧客户端；
  - 已声明 → 按 `allows_method` 过滤。
- 过滤器必须覆盖 direct/wrapped ext 的实际内层 method。

### 5. 测试

Rust：

- `MobileClientCapabilities`：缺失 meta、完整声明、部分声明、方法 gating。
- initialize frame 解析：camelCase 能力字段正确写入共享状态。
- Gateway 过滤器：允许消息转发；拒绝请求返回 method not found；拒绝通知丢弃。
- 旧客户端无 `_meta` 时不过滤。

Mobile：

- initialize 请求包含 5 个能力字段。
- 现有 Plan/Ask/Steer 集成测试保持通过。

### 6. 文档

更新 `mobile/README.md`：

- 能力协商字段与过滤行为。
- 旧客户端兼容策略。
- leader 多客户端过滤留待 I2。

## 约束

- 不引入新 crate。
- 不改变现有 ACP method 名称或响应形状。
- 不过滤标准 `session/request_permission`。
- 不对未声明能力的旧客户端启用过滤。
- 不实现 leader WS adapter（I2）。

## 验收标准

- [ ] `cargo fmt --all -- --check` 或改动文件 scoped rustfmt 通过。
- [ ] `cargo test -p cf-acp-lib` 通过。
- [ ] `cargo test -p cf-shell agent::client_capabilities --lib` 通过。
- [ ] `cargo test -p cf-shell agent::server --lib` 通过。
- [ ] `cargo check -p cf-pager-bin` 通过。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] 旧客户端无能力声明时行为不变。
- [ ] 声明不支持 Plan/Ask/Interject 时，对应反向请求被服务端拒绝而不是发出。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. 手机只声明已实现能力：`planMode/askUserQuestion/interject=true`；`modelSwitch/sessionList=false`，避免能力协商撒谎。
2. 更新 mobile initialize 集成测试与 README：未来能力明确为 false，待对应 UI/服务端实现后再开启。
3. 增加断言确保 modelSwitch/sessionList 不会被误设为 true。
4. 冻结其余已验收部分：服务端过滤器、旧客户端兼容、direct/wrapped method 解析、Rust 测试。
