# I3-A1 — 手机切模型与多端同步

- 日期：2026-11-30
- 状态：Implemented（A/B/C 已完成并通过集成审计）
- 目标：手机展示当前模型与可用模型，调用 `session/set_model` 切换会话模型；leader 将 `model_changed` 广播给同会话其他客户端；direct serve 不污染全局默认模型。
- 非目标：推理强度 UI、`usage_update` 展示、会话列表、Fork/Handoff、模型目录改造、自动 spawn leader、iOS。

## 1. 冻结架构

```text
Mobile model picker
  -> session/set_model { sessionId, modelId }
  -> leader / direct serve
  -> MvpAgent session-scoped model switch
  -> x.ai/session_notification(ModelChanged)
  -> all clients subscribed to the same session
```

现有 `ModelChanged` wire contract 不变化：

```json
{
  "sessionId": "sess-1",
  "update": {
    "sessionUpdate": "model_changed",
    "model_id": "grok-4",
    "reasoning_effort": "high"
  }
}
```

`reasoning_effort` 可省略。I3-A1 只要求手机正确保存/展示模型 ID；推理强度选择 UI 不在本切片。

## 2. Workstream A — Core AgentMode 与全局模型隔离

### 改动范围

- `crates/codegen/cf-shell/src/agent/config.rs`
- `crates/codegen/cf-shell/src/agent/handlers/model_switch.rs`
- `crates/codegen/cf-shell/src/agent/mvp_agent/tests.rs`

不要修改：`cf-pager-bin/src/main.rs`、leader 路由、移动端、模型目录、会话持久化格式。

### 功能规格

1. 在 `AgentMode` 增加一个纯函数语义：`Leader` 与 `Serve` 使用 session-scoped 模型状态；`Tui`、`Headless`、`Stdio`、`Generic` 保持既有全局默认模型更新行为。
2. `model_switch::apply` 使用该语义决定是否调用 `models_manager.set_current_model_id/set_current_reasoning_effort`。
3. `session/set_model` 仍更新当前 session 的 `SessionHandle.model_id/reasoning_effort`，并继续广播 `ModelChanged`。
4. 不改变 `session/new`、`session/load` 的响应形状。

### 验收标准

- [ ] `Serve` 模式切模型后，`models_manager.current_model_id()` 保持不变。
- [ ] `Serve` 模式当前 session 的 model id 变为新值。
- [ ] `Tui` 模式切模型仍更新全局默认模型。
- [ ] `Leader` 模式行为不回退。
- [ ] `cargo test -p cf-shell --lib agent::mvp_agent::tests -j 4` 通过。
- [ ] `cargo test -p cf-shell --lib agent::handlers::model_switch -j 4` 通过。

## 3. Workstream B — 手机模型选择器

### 改动范围

- `mobile/app.js`
- `mobile/index.html`
- `mobile/style.css`
- `mobile/test/app.integration.test.js`
- 可选新增：`mobile/lib/qidi-models.js`、`mobile/test/models.test.js`

不要修改：Rust Core、leader、验收脚本、Android 原生工程。

### 功能规格

1. initialize 的 `_meta.qidiMobile.capabilities.modelSwitch` 改为 `true`。
2. 维护规范化模型状态：
   ```js
   {
     currentModelId: "grok-4",
     availableModels: [
       { modelId: "grok-4", name: "Grok 4", description: "..." }
     ]
   }
   ```
3. 按以下优先级读取模型状态：
   - initialize：`result.meta.modelState`
   - session/new：`result.models`
   - session/load：`result.models`
4. 头部显示当前模型按钮；点击打开模型选择 bottom sheet。无可用模型时隐藏按钮或显示不可用的默认模型，不得崩溃。
5. 选择模型后：
   - 非乐观更新；请求 pending 时禁用选择器；
   - 发送 `session/set_model`，参数为 `{ sessionId, modelId }`；
   - 成功后更新 `currentModelId`；
   - 失败保留旧值并显示可读错误。
6. 处理 `update.sessionUpdate === "model_changed"`：
   - 仅当 `params.sessionId` 与当前 session 相同时更新；
   - 读取 `update.model_id`；
   - `reasoning_effort` 可保存供后续切片使用，但本切片不渲染选择 UI；
   - 其他 session 的通知忽略。
7. 所有模型名称/描述必须用 `textContent` 渲染，禁止 innerHTML 注入。
8. 本切片继续明确忽略 `usage_update`；`config_option_update` 暂不实现，除非它携带 `model_changed` 之外的模型状态且测试证明需要。

### 验收标准

- [ ] initialize 返回 `meta.modelState` 时，手机显示当前模型与可用模型列表。
- [ ] session/new 与 session/load 返回 `models` 时，手机正确更新模型状态。
- [ ] 点击模型发送正确的 `session/set_model` 请求。
- [ ] pending 时重复点击不会发送第二个请求。
- [ ] 成功后当前模型更新；失败保留旧值并提示错误。
- [ ] 当前 session 的 `model_changed` 更新 UI；其他 session 的忽略。
- [ ] `modelSwitch` capability 为 `true`。
- [ ] `node --test mobile/test/*.test.js` 全部通过。

## 4. Workstream C — 多客户端模型同步验收

### 改动范围

- 新增 `crates/codegen/cf-shell/tests/test_leader_hub_models.rs`
- `scripts/acceptance/mobile_multiclient_accept.mjs`
- 如需，修改 `scripts/acceptance/lib/acp_client.mjs`

不要修改：生产代码、手机 UI、其他测试文件。

### 功能规格

1. Rust 集成测试：
   - 两个 Stdio 客户端订阅同一 session；
   - 客户端 A 发送 `session/set_model`；
   - A 与 B 都收到 `model_changed`，`model_id` 正确；
   - 另一个 session 的订阅者收不到该通知；
   - 请求失败时不产生 `model_changed`。
2. Node 验收新增 WS-04：
   - 两个真实 WS 客户端共享 session；
   - 一个客户端发送 `session/set_model`；
   - 两个客户端都观察到 `model_changed`；
   - 断言 initialize 仍只执行一次。
3. FakeLeader 的模型切换实现必须模拟真实 wire：成功时更新 session 当前模型并广播 `model_changed`；失败返回 JSON-RPC error。

### 验收标准

- [ ] `cargo test -p cf-shell --test test_leader_hub_models -j 4` 通过。
- [ ] `node --check scripts/acceptance/mobile_multiclient_accept.mjs` 通过。
- [ ] `node scripts/acceptance/mobile_multiclient_accept.mjs` 4/4 PASS。
- [ ] 测试不使用 sleep 作为唯一同步手段，使用有界等待。

## 5. 共同约束

- 遵守 `AGENTS.md`，Rust 使用 rustfmt/clippy 风格。
- 不新增依赖，不改 ACP/leader 既有 wire 形状。
- 不做规格外重构，不修改无关文件。
- 编码手不得 git commit。
- 每个数字/结论必须附真实命令输出。
- 子代理不能再派子代理。

## 6. 集成验收

- [ ] A→B→C 合并后 `cargo check --workspace` 通过。
- [ ] 现有 `test_leader_session_hub`、`test_leader_hub_*`、`test_agent_serve_*` 不回退。
- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] 真实 `qidi` 二进制 attach 验收通过。
- [ ] 审计报告结论为 ACCEPT 后才提交。
