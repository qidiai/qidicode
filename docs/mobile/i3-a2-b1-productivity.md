# I3-A2 / I3-B1 — 推理强度、用量与服务端会话列表

- 日期：2026-11-30
- 状态：Implemented（A2/B1 已完成并通过集成审计）
- 目标：并行完成两个独立手机生产力切片：
  - I3-A2：推理强度选择/多端同步、回合用量展示。
  - I3-B1：服务端会话列表、搜索、恢复。
- 非目标：Fork/Handoff、Diff/子代理可视化、记忆、语音、iOS、自动 spawn leader。

## 0. 共同架构决策

1. 不新增 ACP `session/set_config_option` / `config_option_update` / `usage_update` 实现。当前 Core 未实现这些标准方法，现有 x.ai 元数据与 `model_changed`、`turn_completed` 已能闭环。
2. 推理强度通过现有 `session/set_model` 的 `_meta.reasoningEffort` 修改，通过现有 `model_changed.reasoning_effort` 广播同步。
3. 用量通过现有 `turn_completed.usage` 展示，不伪造实时 `usage_update`。
4. 会话列表/搜索统一使用现有 `x.ai/session/list` 的 `query` 参数；恢复继续使用 `session/load`。
5. Fork/Handoff 留到 I3-B2，本切片不做。

---

## 1. Workstream A2-Core — 推理强度与用量契约回归

### 改动范围

- `crates/codegen/cf-shell/src/agent/mvp_agent/tests.rs`
- `crates/codegen/cf-shell/tests/test_leader_hub_models.rs`
- 如确有必要，`crates/codegen/cf-shell/src/extensions/notification.rs` 仅允许补测试，不改 wire。

不要修改：生产 model switch 逻辑、leader 路由、手机端、Node 验收、session list 相关文件。

### 功能规格

1. 验证 `session/set_model` 携带 `_meta.reasoningEffort` 时：
   - 当前 session 的 reasoning effort 更新；
   - `ModelChanged` 广播携带有效 `reasoning_effort`；
   - Serve/Leader 全局默认 reasoning effort 不被污染（复用 I3-A1 测试辅助）。
2. 验证 `TurnCompleted.usage` 序列化字段：
   - `inputTokens`、`outputTokens`、`totalTokens`、`cachedReadTokens`、`reasoningTokens`；
   - `costUsdTicks` 存在/缺失；
   - `usageIsIncomplete`、`costIsPartial`。
3. 若现有实现已满足，只补回归测试，不为了“有产出”修改生产代码。

### 验收标准

- [ ] `cargo test -p cf-shell --lib agent::mvp_agent::tests -j 4` 通过。
- [ ] `cargo test -p cf-shell --test test_leader_hub_models -j 4` 通过。
- [ ] 新测试明确锁定 camelCase request/meta 与 snake_case broadcast 字段。
- [ ] scoped rustfmt 新增代码无差异；`git diff --check` 通过。

---

## 2. Workstream B1-Core — sessionList capability 与列表路由

### 改动范围

- `crates/codegen/cf-shell/src/agent/client_capabilities.rs`
- `crates/codegen/cf-shell/src/leader/server.rs`（仅测试/必要路由修正）
- 新增 `crates/codegen/cf-shell/tests/test_leader_hub_session_list.rs`

不要修改：手机端、Node 验收、session handler/unified list 业务实现、model switch。

### 功能规格

1. `MobileClientCapabilities::allows_method` 增加：
   - `x.ai/session/list` => `session_list`
   - `x.ai/session/search` => `session_list`
   - 其他方法保持现有行为。
2. leader 入站 capability gate 自动获得 list/search 拒绝能力；声明 `sessionList: true` 的手机允许转发。
3. 新增 leader 集成测试：
   - `sessionList: false` 的 qidi-mobile 调用 list/search 得到 `-32601`，FakeAgent 收不到；
   - `sessionList: true` 的 qidi-mobile 调用 list/search 被转发；
   - list/search 响应按 JSON-RPC id 回到正确客户端，不广播给其他客户端。
4. 不改变 `x.ai/session/list` 业务返回形状。

### 冻结 wire

请求：

```json
{ "cwd": "/work/project", "query": "auth", "limit": 50 }
```

JSON-RPC `result` 实际为 `ExtMethodResult` 包装：

```json
{
  "result": {
    "sessions": [
      {
        "sessionId": "sess-1",
        "title": "修复登录",
        "summary": "修复登录",
        "cwd": "/work/project",
        "updatedAt": "2026-11-30T00:00:00Z",
        "_meta": { "x.ai/session": { "kind": "build" } }
      }
    ],
    "nextCursor": "optional",
    "_meta": { "x.ai/facets": {}, "x.ai/partial": { "conversations": false } }
  }
}
```

手机端必须读取 `payload.result.sessions`（并兼容旧式直接 `payload.sessions`）；Node FakeLeader 必须模拟相同包装。

### 验收标准

- [ ] `cargo test -p cf-shell --lib agent::client_capabilities::tests -j 4` 通过。
- [ ] `cargo test -p cf-shell --test test_leader_hub_session_list -j 4` 通过。
- [ ] scoped rustfmt 新增代码无差异；`git diff --check` 通过。

---

## 3. Workstream Mobile — 推理强度、用量、会话列表 UI

### 改动范围

- `mobile/app.js`
- `mobile/index.html`
- `mobile/style.css`
- `mobile/test/app.integration.test.js`
- 可选新增 `mobile/lib/qidi-sessions.js` + `mobile/test/sessions.test.js`

不要修改：Rust Core、leader、Node 多客户端验收、Android 原生工程。

### A2 功能规格

1. initialize `_meta.qidiMobile.capabilities.sessionList` 改为 `true`；`modelSwitch` 保持 `true`。
2. 从 new/load 响应 `_meta["x.ai/sessionConfig"].options` 解析推理强度：
   - `category === "mode"`；
   - 保存 `{id,label,description?,selected}`；
   - 模型不支持时隐藏推理强度区。
3. 在模型选择 sheet 中增加“推理强度”区；选择后发送：
   ```json
   {
     "sessionId": "sess-1",
     "modelId": "current-model",
     "_meta": { "reasoningEffort": "high" }
   }
   ```
4. 复用 I3-A1 的 pending/version 保护：
   - 非乐观更新；
   - 防重复；
   - `model_changed.reasoning_effort` 更新选择；
   - 旧响应不得覆盖新广播。
5. 用量展示：
   - 监听 `turn_completed` 的 `update.usage`；
   - 显示总 tokens；有可靠 `costUsdTicks` 时显示 USD（`ticks / 1e10`）；
   - `usageIsIncomplete` 或 `costIsPartial` 时不显示可信成本，显示“用量不完整”；
   - 无 usage 时保持上次显示或隐藏，不得伪造 0。
6. 所有动态文本使用 textContent。

### B1 功能规格

1. 会话列表页新增搜索框。
2. 打开列表时调用 `x.ai/session/list`：
   ```json
   { "cwd": "<current cwd>", "query": "<optional>", "limit": 50 }
   ```
3. 搜索防抖 250ms；使用递增 request sequence 丢弃过期响应。
4. 解析 `payload.result.sessions`（兼容旧式 `payload.sessions`）：`sessionId`、`title || summary`、`cwd`、`updatedAt || lastActiveAt`、`_meta["x.ai/session"].kind`。
5. 列表状态：loading、empty、error、ready；错误时保留本地历史作为 fallback，并显示非阻塞提示。
6. 点击服务器会话继续调用现有 `session/load` 恢复流程；成功后回到聊天页。
7. 不做 Fork/Handoff。

### 验收标准

- [ ] `node --test mobile/test/*.test.js` 全绿。
- [ ] 推理强度来自 sessionConfig，选择发送正确 `_meta.reasoningEffort`。
- [ ] `model_changed` 同步推理强度，旧响应不覆盖新状态。
- [ ] `turn_completed.usage` 正确显示 tokens/成本，不完整成本不显示。
- [ ] 会话列表发送正确 list 请求，搜索防抖且过期响应被丢弃。
- [ ] 点击服务器会话触发 `session/load`。
- [ ] `sessionList` capability 为 `true`。
- [ ] XSS 测试覆盖会话标题/摘要。

---

## 4. Workstream Acceptance — WS-05 / WS-06

### 改动范围

- `scripts/acceptance/mobile_multiclient_accept.mjs`
- 如需，`scripts/acceptance/lib/acp_client.mjs`

不要修改：生产代码、手机 UI、Rust 测试。

### 功能规格

1. FakeLeader 增强：
   - `session/set_model` 保存 `_meta.reasoningEffort` 并在 `model_changed` 广播；
   - `x.ai/session/list` 返回当前 session 行，支持 `query` 过滤；
   - 错误 query/参数返回 JSON-RPC error。
2. WS-05：
   - 两个 WS 客户端共享 session；
   - 客户端 A 发送带 `_meta.reasoningEffort` 的 set_model；
   - A/B 都收到 `model_changed.reasoning_effort`；
   - initialize 仍只执行一次。
3. WS-06：
   - 客户端调用 list，响应包含当前 session；
   - 非匹配 query 返回空列表；
   - 对返回 session 调用 `session/load` 成功；
   - 断言 capability `sessionList: true`（若 FakeLeader 能观察 initialize meta）。
4. 保留 WS-01..04，不得回退。

### 验收标准

- [ ] `node --check scripts/acceptance/mobile_multiclient_accept.mjs` 通过。
- [ ] `node scripts/acceptance/mobile_multiclient_accept.mjs` 6/6 PASS。
- [ ] 真实 `qidi` 二进制模式 6/6 PASS（由指挥官终检执行）。
- [ ] `git diff --check` 通过。

---

## 5. 共同约束

- 遵守 `AGENTS.md`，不新增依赖，不做规格外重构。
- 编码手不得 git commit，不得派子代理。
- 每个数字/结论必须附真实命令输出。
- 子代理 worktree 隔离，文件所有权严格划分。
- 两处 Linux 基线修复（clipboard/probe）仅用于测试，不得进入 I3 提交。
