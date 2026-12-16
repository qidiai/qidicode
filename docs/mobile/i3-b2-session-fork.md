# I3-B2 — 手机端整会话 Fork

- 日期：2026-11-30
- 状态：Frozen interface for parallel implementation
- 目标：手机端可对服务端会话执行「整会话 Fork」，fork 成功后自动切到子会话。
- 依据：`x.ai/session/fork` 已由 cf-shell 实现并在 capability gate 默认放行（`_ => true`），**本轮不改 cf-shell / cf-pager**。
- 非目标：回合级 fork（`targetPromptIndex`）、Handoff、worktree 新建、Fork 历史批量迁移。

## 1. 冻结 wire contract

请求（camelCase）：

```json
{
  "sourceSessionId": "sess-1",
  "sourceCwd": "/work/project",
  "newCwd": "/work/project",
  "sessionKind": "fork"
}
```

可选字段（本轮按下面规则处理，不得自由发挥）：

| 字段 | 本轮规则 |
|---|---|
| `newSessionId` | **始终省略**，由服务端生成 UUIDv7 |
| `newModelId` | **始终省略**，子会话沿用父模型 |
| `targetPromptIndex` | **始终省略**，只做整会话 fork |
| `sessionKind` | **显式发 `"fork"`** |
| `sourceWorkspaceDir` | 父会话为 worktree 时，**传父会话 cwd**（镜像 TUI `session_startup.rs:75-77`）；否则省略 |

响应（裸对象）：

```json
{ "newSessionId": "...", "chatMessagesCopied": 12, "updatesCopied": 34, "planStateCopied": true, "newCwd": "/work/project", "parentSessionId": "sess-1", "newModelId": "..." }
```

解析必须兼容两种形状：

- `msg.result.newSessionId`
- 裸 `newSessionId`（TUI 在 `session_startup.rs:117-131` 就是这样兼容的）

`newSessionId` 缺失或为空 → 视为失败。

## 2. 冻结交互决策（指挥官判定）

1. **入口**：会话列表行内「⋯」按钮 + 弹出菜单「Fork 此会话」。
   - 不把 `.session-row` 从 `<button>` 改成 `div`；不嵌套 button。
   - 「⋯」按钮与行是同级的兄弟节点，位于「行容器」内；行容器本身不处理点击。
   - 点击「⋯」不触发 `openSessionFromList`。
2. **可 Fork 对象**：任意 `server===true` 且 `cwd` 非空的会话行（含当前会话）。
   - `kind === "chat"`、`cwd` 为空的 conversation 行不显示「⋯」。
   - 本地 fallback 行不显示「⋯」。
3. **运行中**：`turnState === "running"` 时「Fork 此会话」禁用，点击只 toast，不发请求（对齐 `resumeSession` 的既有拒绝语义）。
4. **成功后**：自动切到子会话聊天页，toast `已 Fork 新会话 <id 前 8 位>`。行为等价于 `resumeSession(newId)`，但**必须先 fork 成功再 detach**。
5. **失败**：只 toast `Fork 失败：<原因>`，复位 busy；**不得**触碰 `sessionId` / `LS.sessionId` / `cursorStore` / `turnState` / 消息区。
6. **防重入**：`forkBusy` 标志；请求期间「⋯」菜单项 disabled。

## 3. 冻结执行顺序

```text
点击 Fork
  -> guard: connected && ws OPEN && item.cwd && item.server && turnState !== "running"
  -> forkBusy = true
  -> request("x.ai/session/fork", {sourceSessionId, sourceCwd, newCwd, sessionKind:"fork"[, sourceWorkspaceDir]})
  -> 提取 newSessionId
  -> forkBusy 仍为 true 期间忽略重复点击
  -> (不 await) request("x.ai/session/detach", {sessionId: oldId})
  -> request("session/load", prepareSessionLoad(newId, false))   // 必须在 fork 成功后
  -> 成功: sessionId = newId; store(LS.sessionId,newId); rememberSession(newId,true);
          updateHeader(); showView("chat"); toast("已 Fork 新会话 ...")
  -> 失败: toast("Fork 失败：...")；forkBusy=false；不改任何会话状态
```

`cwd` 取值：**新增 cwd 参数**，`session/load` 与 `x.ai/session/detach` 一律使用 `item.cwd`（父会话真实 cwd），不得再使用 `conn.cwd`。这是既有缺陷，本轮 fork 路径必须避开；`resumeSession` 既有路径**不改**（避免扩大范围）。

## 4. 改动范围

- `mobile/app.js`
 хо: 新增 `forkServerSession(item)`、`openSessionRowMenu(item)`、`onForkRowClick`；`appendSessionRow` 增加「⋯」入口与行容器；`prepareSessionLoad(sessionId, retainDom, cwdOverride)` 增加可选 cwd 覆盖（默认 `conn.cwd`，保持现有调用不变）。
- `mobile/index.html`：新增 `#session-action-menu` 弹出菜单节点（hidden）。
- `mobile/style.css`：行容器、「⋯」按钮、弹出菜单样式。
- `mobile/test/app.integration.test.js`：新增 6 条测试（见 §5）。

不要修改：`mobile/lib/*`、Rust、Node 验收、Android 原生工程、`resumeSession` 既有语义。

## 5. 验收���准

- [ ] 点击「⋯」再点「Fork 此会话」，`sent` 中出现 `x.ai/session/fork`，参数恰好为 `{sourceSessionId, sourceCwd, newCwd, sessionKind:"fork"}`，**无** `targetPromptIndex`/`newSessionId`/`newModelId`。
- [ ] worktree 父会话（`item.kind==="build"` 且来源标记为 worktree）携带 `sourceWorkspaceDir === item.cwd`。
- [ ] 成功响应后依次出现 `x.ai/session/detach`（旧 id）与 `session/load`（新 id，cwd 为 `item.cwd`），并切到聊天页。
- [ ] 失败响应后**无** detach、**无** load，`sessionId` 仍为旧值，出现「Fork 失败」toast。
- [ ] `turnState === "running"` 时点击不发任何请求。
- [ ] 请求中重复点击只发一次 fork。
- [ ] conversation 行 / 本地 fallback 行不出现「⋯」。
- [ ] 标题 XSS：恶意标题只经 `textContent` 渲染，菜单内无注入节点。
- [ ] `node --check mobile/app.js` 通过；`node --test mobile/test/*.test.js` 全绿（现有 142 条不得回退）。

## 6. 共同约束

- 遵守 `AGENTS.md`；不新增依赖；不做规格外重构。
- 编码手不得 git commit，不得派子代理。
- 每个数字/结论附真实命令输出。
- 只改 `mobile/` 文件；不得修改 Rust、leader、Node 验收、Android 工程。
