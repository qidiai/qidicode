# UX-1 — 自动连接、会话列表缓存与界面升级

- 日期：2026-12-03
- 状态：Implemented（自动连接/缓存/超时/UI 已完成并通过集成验收）
- 目标：
  1. 打开 App 自动连接并恢复上次会话，不再每次点“连接”。
  2. 会话列表秒开（本地缓存 + 后台刷新 + 骨架屏），不再每次空等。
  3. 整体视觉/动效升级，保留现有 DOM id/class 契约。
- 非目标：离线消息读写、跨设备同步未读、iOS 原生 UI。

## 1. 冻结行为

### 1.1 自动连接

新增 localStorage key：

- `qidiPhone.autoConnect`：`"1"` 自动连接（默认），`"0"` 用户主动断开后暂停自动连接
- `qidiPhone.resume`：`"1"` 自动恢复上次 session（默认），`"0"` 关闭

规则：

1. `init()` 中先绑定事件，再判断自动连接。
2. 有深链接（`parseDeepLink()` 返回非空）时**不**走普通自动连接，交给深链接逻辑。
3. 同时满足以下条件才自动连接：
   - `load(autoConnect) !== "0"`
   - `load(url)` 非空
   - `secureStore.getToken()` 或 localStorage secret 非空
   - `load(cwd)` 非空
4. 自动连接：
   - 连接页可见；`btn-connect` 进入 busy：`textContent="正在自动连接…"`、`disabled=true`、`aria-busy=true`
   - `beginConnection({url,secret,cwd}, 120)`
5. 首次 `init` 时若 `resume` 为 null，写入 `"1"`。
6. 连接成功（`onSessionReady`）：
   - `autoConnect="1"`、`resume="1"`
   - 恢复 `btn-connect` 默认文案/可用状态
7. 用户主动断开（`onDisconnect` / `closeSocket(true)` 的显式入口）：
   - `autoConnect="0"`
   - 不改变 `resume`
8. 自动连接失败：
   - `showConnectError` 显示原错误
   - `btn-connect` 恢复“连接”且可用，不能永久 busy
9. 不新增自动重连次数；仍使用现有 5 次退避。

### 1.2 自动恢复上次会话

- `handshake` 现有判断 `localStorage.qidiPhone.resume === "1"` 改为 `load(LS.resume) !== "0"`。
- 有 `LS.sessionId` 且服务端支持 `session/load` → 直接 `session/load`（沿用现有 cursor 增量重放）。
- 失败仍清 `LS.sessionId` 并转 `session/new`（现有行为）。
- 自动连接 + 自动恢复后，用户打开 App 应直接看到上次聊天，而不是连接页/空列表。

### 1.3 会话列表缓存

新增 key：

- `qidiPhone.sessionList.v1`：`{ cwd, at, items: [...] }`

规则：

1. `loadSessionList()`：
   - 无搜索 query 且缓存 `cwd === conn.cwd` 时：
     - 先把 `sessionListItems = cache.items`、`sessionListState="ready"`、立即 `renderSessionList()`
     - 再后台请求 `x.ai/session/list`；请求成功覆盖并写缓存
     - 请求失败：保留缓存列表，`setSessionListNotice("刷新失败，显示上次结果")`，**不要**清空
   - 无缓存或搜索 query：维持现有 loading → ready/empty/error 流程
2. 成功响应后写缓存；最多保存 50 条；写入失败忽略。
3. `resetSessionList()` 不清缓存（缓存按 cwd 复用）。
4. 搜索始终请求服务端，不使用缓存。

### 1.4 加载骨架

- 列表无缓存且 `sessionListState="loading"`：渲染 6 个 `.session-skeleton` 占位行，而不是只显示“正在加载会话…”。
- 聊天恢复/切换时，`#messages` 为空且正在 `session/load` 时，可用 CSS `:empty::before` 显示“正在恢复会话…”。
- 骨架只在无数据时出现；有缓存/本地历史时不显示。

## 2. 改动范围

### Logic（app.js）

- `mobile/app.js`
- 新增/修改 `mobile/test/app.integration.test.js`
- 新增 `mobile/test/ux.test.js`（若拆分更清晰）

要求：

- 新增 `LS.autoConnect`、`LS.resume`、`LS.sessionList`。
- 新增 `setConnectBusy(busy, label)`、`readSessionListCache()`、`writeSessionListCache()`、`renderSessionListSkeleton()`。
- 测试 harness 必须在非自动连接测试中显式写 `qidiPhone.autoConnect="0"`，避免既有 223 条测试被自动连接干扰。
- 不修改 `style.css`、`index.html`。

### Visual（style.css / index.html）

- `mobile/style.css`
- `mobile/index.html`

要求：

1. 保留所有 DOM id/class 与 `app.js` 契约；不改结构语义，只可增加装饰性元素/包装 class。
2. 视觉升级：
   - 使用 `100dvh`，处理安全区与键盘。
   - 连接页更紧凑：hero 高度/间距优化，表单卡片化，按钮 loading 态。
   - 会话列表：卡片化行（圆角、间距、当前会话高亮），更清晰的标题/时间/预览层级。
   - 聊天：气泡最大宽度、内边距、消息间距、头像尺寸优化；工具/子代理卡视觉统一。
   - 输入区：浮动圆角 composer，发送按钮与停止按钮对齐；键盘弹出不遮挡。
   - 背景：低对比极光渐变，避免纯黑大片空洞。
   - 动画：视图切换 fade/slide、按钮 press、sheet 上升；尊重 `prefers-reduced-motion`。
   - 骨架屏 shimmer；空状态图标/文案。
3. 新增 `.session-skeleton`、`.connect-busy`、`.messages:empty::before` 等样式。
4. bump `style.css?v=20261203a`、`app.js?v=20261203a`，新增测试模块按需 bump。
5. 不修改 `app.js`/测试/Rust/Android。

## 3. 验收标准

### Logic

- [ ] 有保存配置且 autoConnect!=0：init 后自动调用 beginConnection，按钮显示“正在自动连接…”且 disabled。
- [ ] 深链接 / autoConnect=0 / 缺 secret / 缺 cwd：不自动连接。
- [ ] 连接成功：autoConnect=1、resume=1，按钮恢复。
- [ ] 主动断开：autoConnect=0。
- [ ] 自动连接失败：按钮恢复可点，错误可见。
- [ ] resume 默认 1；有 stored sessionId 时 handshake 走 session/load。
- [ ] 列表有缓存：loadSessionList 立即渲染缓存，再发请求；失败保留缓存并提示。
- [ ] 搜索不使用缓存。
- [ ] 无缓存 loading 渲染 6 个 `.session-skeleton`。
- [ ] 既有 223 条测试零回退；新增 ≥10 条测试。

### Visual

- [ ] 手机 390×844 与 360×800 下无横向滚动。
- [ ] 连接页、列表页、聊天页截图各一张，层级清晰、无重叠。
- [ ] 聊天空状态、列表骨架、loading 按钮可见。
- [ ] `prefers-reduced-motion` 下无长动画。
- [ ] 不改 DOM id/class，既有测试全绿。

### 最终

- [ ] 集成后 `node --test mobile/test/*.test.js` 全绿。
- [ ] APK `versionCode=5`、`versionName=0.3.2`，安装后打开 App 自动连接并恢复上次会话。
- [ ] 从会话列表切到另一个会话，仍能正常加载。

## 4. 共同约束

- 不新增依赖。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
