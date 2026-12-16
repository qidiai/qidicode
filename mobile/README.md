# qidicode 手机端瘦客户端（ACP over WebSocket）

在**手机浏览器**里遥控电脑上正在运行的 qidicode：连接电脑上的远程 Agent 服务器，
用 ACP（Agent Client Protocol）v1 协议开会话、发消息、看流式输出、批工具权限、审批实施计划与回答 AskUserQuestion 表单。

纯 Vanilla JS，**零依赖 / 零 CDN / 零构建工具**，可从 `file://`、静态 `http://`
或 Android WebView 的 assets 直接打开。后续 T2 会把它包进 WebView 打成 APK。

## 一、在电脑上启动服务端

```bash
qidi agent serve --bind 0.0.0.0:2419 --secret <你的密钥>
```

要点：

- **必须用 `0.0.0.0`**：默认 `127.0.0.1:2419` 只能本机访问；`0.0.0.0:2419` 才允许
  局域网内其它设备（手机）连入。端口 `2419` 可自行更换。
- **`--secret` 建议自设 16 位以上随机串**（如 `openssl rand -hex 16` 的结果）。
  密钥就是访问口令，请勿用弱口令或默认值。手填连接页时这个 secret 仍可直接用；
  **扫码/二维码请走一次性配对码**（见下小节），不要把 secret 印进链接。
- 启动后 WebSocket 端点为：`ws://<电脑局域网IP>:2419/ws`
  （例如电脑 IP 是 `192.168.1.10`，则地址为 `ws://192.168.1.10:2419/ws`）。
- 手机和电脑需在**同一局域网**；若连不上，检查 Windows 防火墙是否放行了 2419 端口。

### 扫码即连：一次性配对码（推荐）

一键脚本会自动起 `qidi agent serve` + 静态托管，并生成**一次性配对码**链接与二维码：

```bash
./start-server.sh                                   # Linux/macOS：起服务 + 打印链接/二维码
powershell -File start-server.ps1                   # Windows：同上
./start-server.sh --link-only                        # 只生成配对码与链接，不启动任何服务
./start-server.sh --device-name "Pixel 8"            # 给配对码绑定设备名（可在 devices 列表里认出来）
./start-server.sh --link-only --device-name "手机"   # 预览链接（服务另行启动）
```

深链接（唯一推荐格式，`k=` 已不再生成；I4-A4 起用 `qidi://` scheme）：

```text
qidi://pair#u=ws%3A%2F%2F<LAN_IP>%3A2419%2Fws&p=<配对码>&c=<urlencoded-cwd>&go=1
```

- **扫码直接进 App**：已安装 QIDI App（`com.qidicode.remote`，Manifest 注册了 `qidi` scheme +
  `pair` host）的手机，用系统相机/扫码器扫这个二维码即唤起 App；原生层把 `#` 之后的 fragment
  转成页面 hash 再加载，`go=1` 打开即兑换配对码并自动连接，**不再手填三项**。
- **浏览器兜底**：脚本仍会另起一行打印 `http://<LAN_IP>:8419/`（**不含配对码、不含密钥**）。
  未装 App、或在电脑上调试时，用这个地址打开页面手填服务器地址/密钥/项目路径。
- `p=` 是 `qidi agent pairing create --json` 生成的**一次性配对码**：**5 分钟内有效、只能用一次**，
  扫码即消耗（页面兑换后会立刻把 `p` 从地址栏抹掉，并拿到该设备的独立令牌）。过期或已用过 →
  重新运行脚本生成新码。
- 链接里**不再携带长期访问密钥**；脚本也**从不打印** secret 值。secret 只在 `serve` 侧
  （`--secret` / `QIDI_AGENT_SECRET`）作为逃生口使用，例如部署环境里的
  `/etc/qidi-remote.env`（600），不要外传。
- 配对码只打印一次；`--link-only` / `-LinkOnly` 适合验收和"先看链接再起服务"的场景，
  它不启动 `serve`，也不启动静态托管。
- 局域网链接与公网链接必须**各用一个独立配对码**，同一个码不能两处同时用。

### serve 启动与权限须知

`qidi agent serve` 子命令只接受 `--bind` 与 `--secret`（或等价的 `QIDI_AGENT_SECRET`
环境变量）。父级的 yolo 旗标（`--yolo-tools` / `--ack-no-sandbox` 等）**必须写在子命令
`serve` 之前**，例如：

```bash
qidi agent --yolo-tools read_file,grep serve --bind 0.0.0.0:2419 --secret <token>
```

- **继承用户配置**：`serve` 会继承用户 `config.toml` 里已有的 yolo 设置。若 config 开启了
  **全量 yolo**，在没有 OS 沙箱的机器上启动会被**直接拦截**（拒绝启动），并提示需要
  `--ack-no-sandbox` / `--yolo-tools` 或启用沙箱。
- **只读工具通常不弹窗**：`list_dir` / `read_file` / `grep` 等**只读**工具即使在权限模式下
  也通常**自动批准**，不会向客户端发权限请求；**权限弹窗只针对写 / 执行类工具**。
- **对手机端的含义**：PC 端的 yolo 配置会**静默吞掉手机端的权限确认机会**（一律自动批准）。
  远程遥控时若想**逐项确认**，PC 端**不要开全量 yolo**；可用 `--yolo-tools read_file,grep`
  只对只读工具放行，把写 / 执行类留给手机端逐项批准。

## 二、如何用手机打开

本客户端是纯静态文件：页面与样式为 `index.html` / `style.css`，协议与交互模块为
`lib/qidi-protocol.js` / `lib/qidi-interactions.js` / `lib/qidi-plan.js` / `lib/qidi-questions.js` /
`lib/qidi-steer.js` / `lib/qidi-diff.js` / `lib/qidi-subagent.js`，应用入口为 `app.js`
（本说明为 `README.md`），任选一种方式：

0. **扫码（推荐，需已装 App）**：跑 `./start-server.sh`（或 `-LinkOnly`）后用手机系统相机/
   扫码器扫终端里的二维码，链接为 `qidi://pair#u=...&p=...&c=...&go=1` → 直接唤起 QIDI App
   并自动兑换配对码、自动连接，无需手填。二维码图片可用
   `node make-qr.mjs "<qidi://pair#...>" out.png` 生成。
   没装 App 时退回下面第 1/2 种方式，入口是同屏打印的浏览器兜底地址 `http://<LAN_IP>:8419/`。
1. **任一静态服务器**（仅在 http 下才自动推断地址）：把 `mobile/` 目录下文件放到任意静态
   Web 服务器（如 `python -m http.server`）根目录，手机浏览器访问
   `http://<电脑IP>:8000/` 即可；此时"服务器地址"会自动预填为
   `ws://<电脑IP>:8000/ws`，请**改成电脑上 qidi 的实际地址与端口**（如 `:2419`）。
   > 预填有守卫：**只在页面以 `http://` 打开时**才会预填 `ws://<页面host>/ws`；
   > 以 `https://` 或 `file://` 打开时"服务器地址"一律留空，需手填。
   > 另外，用了静态服务器就请确认它**不记录含 query 的 access log**（见第三节密钥警告）。
2. **直接发送文件**：把上述 HTML、CSS、`lib/` 与 `app.js` 一起发到手机，
   用浏览器以 `file://` 打开 `index.html`。`file://` 下无法自动推断地址，
   "服务器地址"需手动填写 `ws://<电脑IP>:2419/ws`。

> 注意：用静态服务器托管页面时，页面端口（如 8000）与 WebSocket 端口（2419）
> 是两个不同端口，请按上面的说明分别填对。

打开后：填写**服务器地址**、**访问密钥（Secret）**、**项目路径（cwd，电脑上的绝对路径）**，
点"连接"。三项都会被记住（见下节安全说明），下次自动填充。

### 运行中纠偏与独立停止

Agent 正在执行回合时，输入框保持可用，发送按钮变为**“纠偏”**，旁边显示独立的**“停止”**按钮：

- 在输入框补充说明后点“纠偏”（或按 `Ctrl/⌘+Enter`），客户端发送 `x.ai/interject`。
  这只会把文本排入当前回合的安全点，**不会自动取消或中断当前回合**。
- 纠偏气泡会先显示**“已排队，将在安全点处理”**。服务端返回 `queued` 后仍保持该状态；
  **“已排队”不等于“已送达”**，也不代表模型已经读取或执行。
- 如果 10 秒内没有响应，气泡显示**“纠偏未确认，请检查会话状态”**；如果服务端返回错误，
  气泡显示**“纠偏发送失败”**，并在输入框仍为空时恢复原文。客户端不会自动降级为
  `session/prompt`。
- 点**“停止”**会发送 `session/cancel`，用于明确请求停止当前回合；它和“纠偏”是两个独立动作。
- 本版本不支持图片纠偏。

### 能力协商与服务端过滤

每次 `initialize` 都会在 `_meta.qidiMobile.capabilities` 声明本客户端能力：
`planMode`、`askUserQuestion`、`interject` 为 `true`；`modelSwitch`、`sessionList` 为 `false`。
后两项是未来能力，必须等对应 UI/服务端实现后再开启，避免能力协商撒谎。
服务端按声明过滤 agent → 手机的反向消息：

- `planMode=false` 时拒绝 `x.ai/exit_plan_mode`；
- `askUserQuestion=false` 时拒绝 `x.ai/ask_user_question`；
- `interject=false` 时丢弃 `x.ai/session/interjection` 广播；
- 被拒绝的请求返回 JSON-RPC `-32601`（method not found），避免 agent 永久等待；被拒绝的通知直接丢弃；
- direct 与 gateway-wrapped 扩展都会按实际内层 method 过滤；标准 `session/request_permission`
  以及未知方法保持放行，确保前向兼容。

兼容策略：旧客户端没有提供 `_meta.qidiMobile.capabilities`（或该字段不是对象）时，服务端视为
“未声明能力”，**不过滤任何消息**，行为与协商前一致。能力状态按 WebSocket 连接隔离，重连会重新
`initialize` 并重新协商。leader 多客户端 transport 的过滤接入留待 I2。

## 三、安全注意事项

- **明文 WebSocket，无 TLS**：协议是 `ws://` 而非 `wss://`，链路上的数据（含密钥与对话
  内容）**不加密**。请仅在可信局域网内使用，切勿在公网 / 公共 Wi-Fi 暴露 2419 端口。
- **⚠ 令牌走 URL query 参数，泄露面更大**：浏览器的 WebSocket 不能自定义请求头，所以本
  客户端必须把**配对后拿到的设备令牌**放在 `?server-key=<device-token>` 里，即
  `ws://<host>:2419/ws?server-key=<设备令牌>`。这带来两个额外风险：
  1. **令牌会出现在服务端（以及中间代理）的 HTTP access log 里**。因此**不要**把 `mobile/`
     目录托管在会记录 access log 的服务器上——即使那台服务器只是用来分发这些静态文件，
     "页面地址"与"WS 地址"也会一起进日志。推荐直接用 `file://` 打开，或使用**关闭
     access log / 只记路径不记 query** 的托管方式。
  2. 令牌也会出现在浏览器历史记录、书签与开发者工具的网络面板中，**同机他人可见**。
     用完请在菜单点"断开连接"，并清除该站点数据。
- **二维码/深链接里只有一次性配对码**：新链接是 `qidi://pair#...&p=<配对码>`，**不含长期 secret**；
  配对码 5 分钟有效、单次使用，扫码即消耗，泄露窗口远小于过去把 secret 印在二维码上。
  旧 `k=<secret>` 深链接**仅作兼容**（客户端仍能识别），但**任何脚本都不再生成/打印**它。
  仍然不要截图外传链接——链接里的 `c=` 暴露了电脑上的绝对路径。
- **PC 端 qidi 必须已登录**：远程 Agent 服务器只能"接管"一个已经登录的 qidi 主程序。
  若电脑上的 qidi 处于未登录状态，`session/new` 会返回 `auth_required`，客户端会弹出
  "PC 端 qidi 未登录，请先在电脑上完成登录"并退回连接页。请**先在电脑上完成登录**再连接。
- **密钥明文存 localStorage**：`qidiMobile.secret` 以明文保存在手机浏览器，
  同源脚本/被授权的调试工具可读取。这是为"免重复输入"做的 MVP 权衡；请避免在
  共享设备上保存密钥，用完可在菜单"断开连接"或清除浏览器数据。
- **访问范围**：`protocolVersion` 协商成功后的会话由服务端 Agent 执行，cwd 指向的目录会被
  Agent 读写。请确认密钥只发给可信的人，绑定 `0.0.0.0` 时尤其注意。
- **XSS 防护**：客户端对一切来自服务端与用户的字符串做 HTML 转义后再入 DOM（Markdown
  渲染器第一步即整体转义），链接仅允许 `http/https`。但**根本信任边界仍在服务端**。

## 四、已知 MVP 限制

- **重连可恢复历史（v2 起，I1a 起支持 cursor 增量 replay）**：断线后客户端会自动重连
  （退避 1/2/4/8/16s，5 轮失败转手动重试）。重连成功会重新 `initialize`；若 localStorage 里有
  `qidiPhone.sessionId` 且服务端支持 `agentCapabilities.loadSession`，则用 `session/load`
  恢复会话。若当前页面仍保留该会话 DOM 且存在 `qidiPhone.cursor.<sessionId>`，请求会带
  `_meta.cursor` 并保留旧 DOM，等待服务端增量 replay；没有 cursor（或切换到另一会话）时，
  先清空消息区再全量 load。若服务端 cursor 失效并回退全量 replay，首个
  `_meta.isReplay=true` 事件会先清空旧 DOM、重置去重状态，再重新渲染，避免历史叠加。
  只有"服务端已无可恢复的历史"（load 失败或 `loadSession=false`）时才会新建会话并清空消息区。
- **⚠ 重复 `initialize` 的 auth 降级隐患（服务端行为，客户端只能规避）**：同一条连接上重复
  发送 `initialize` 会覆盖第一次协商出来的状态，可能把连接**降级**为未鉴权态；此后
  `session/new` 会返回 `auth_required`，客户端只能退回连接页让用户重新连接。本客户端
  保证**每条 WebSocket 只发一次 `initialize`**（重连走全新 socket），并已加 15 秒
  `initialize` 超时（超时即断开重连）；但如果后续改动引入"同一连接重发 initialize"，
  就会踩到这个坑。
- **明文 `ws://`，无 TLS**：无传输加密（同上）。
- **secret 明文存 localStorage 且出现在 URL query**：无加密、无过期机制（同上）。
- 仅实现受限 Markdown：**不支持**表格、脚注、嵌套结构、图片语法；代码块不做语法高亮。
- 服务端 `session/update` 中未知种类会被忽略（仅 `console.debug`），不会报错；但其
  `_meta.eventId` 仍会推进 cursor，保证后续增量 replay 不重复。
- 已实现 Plan Mode 切换、`x.ai/exit_plan_mode` 计划审批、`x.ai/ask_user_question` 表单与运行中
  `x.ai/interject` 纠偏；权限、计划审批与问题共用同一 FIFO 队列，不会同时弹出多个 sheet。
- 会话恢复依赖服务端 `agentCapabilities.loadSession`；为 `false` 时每次都新建会话。
- 未实现消息本地持久化；刷新页面即丢失当前会话视图（会话仍存活于服务端）。

## 五、本地存储键

| 键 | 内容 |
| --- | --- |
| `qidiMobile.url` | 服务器地址 |
| `qidiMobile.secret` | 访问密钥（明文，见上） |
| `qidiMobile.cwd` | 项目路径 |
| `qidiMobile.sessionId` | 当前会话 id（用于重连/重开时尝试恢复） |
| `qidiPhone.cursor.<sessionId>` | 该会话最后接受并渲染的 `_meta.eventId`（用于增量 replay） |

## 六、协议速览（实现依据）

JSON-RPC 2.0 / camelCase；**1 个 WS text 帧 = 1 条完整消息**。鉴权用 query 参数
`?server-key=<secret>`（浏览器 WebSocket 不能自定义 header）。通知兼容 ACP 直发
`session/update`、扩展直发 `x.ai/session/update`，以及网关包装的
`_x.ai/session_notification`（内层 `method/params`）；

`initialize`（`protocolVersion` 必须是**数字 1**，`clientCapabilities` 为空对象 `{}`，
不得声明 fs/terminal 能力；`_meta.qidiMobile.capabilities` 声明手机扩展能力，见上文）→
`session/load`（恢复，必须同时带 `sessionId`/`cwd`/`mcpServers`
三字段；应答里没有 `sessionId`，沿用请求时的值；replay 历史会先于应答到达）或
`session/new` → `session/prompt`（回合进行中收到 `session/update` 的 `user_message_chunk` /
`agent_message_chunk` / `agent_thought_chunk` / `tool_call` / `tool_call_update` / `plan` /
`session_info_update`；回合结束以 `session/prompt` 应答含 `stopReason` 或
`_x.ai/session_notification` 里的 `turn_completed` 为信号，先到为准、幂等）→ 取消用
`session/cancel`（通知，无应答）；运行中纠偏用 `x.ai/interject { sessionId, text, interjectionId }`，
服务端以 `{ status: "queued" }` 应答，并向各客户端广播
`x.ai/session/interjection { sessionId, text, interjectionId }`（兼容 snake_case）；
子代理进度以 `subagent_spawned` / `subagent_progress` / `subagent_finished` 三个 **snake_case**
变体发到**父会话**通道（`subagent_id`、`parent_session_id`、`child_session_id`、`duration_ms`、
`turn_count`、`tool_call_count`、`tokens_used`、`context_usage_pct`、`tools_used`、`error_count`、
`status`、`error`、`tool_calls`、`turns`、`output`、`will_wake`）；卡片停止走
`x.ai/subagent/cancel { subagentId }`（camelCase，**没有** `sessionId` 字段），响应
`{ subagentId, cancelled, outcome?: { kind, status? } }`，`kind ∈ cancelled | already_finished |
not_found | unknown`；重连后对账用 `x.ai/subagent/list_running { sessionId }` → `{ subagents: [...] }`。
只读 diff 只认 ACP `tool_call(_update).content[]` 里的 `{ type: "diff", path, oldText, newText }`
（camelCase；缓存 transport 的 `old_text` / `new_text` 也兼容），`diff_review` 仅在 update
顶层带 `content[]` 时做兼容解析；
`current_mode_update` 更新聊天顶栏的 Agent/Plan 状态，
点击模式胶囊会发送 `session/set_mode { sessionId, modeId }`；服务端反向请求
`session/request_permission` 需按用户选择回传 `selected`/`cancelled`（带原 id），
`x.ai/exit_plan_mode` 则回传 `{ outcome: "approved" }`、
`{ outcome: "cancelled", feedback: "<非空>" }` 或 `{ outcome: "abandoned" }`；
`x.ai/ask_user_question` 回传 `{ outcome: "accepted", answers, annotations? }`、
`{ outcome: "cancelled" }`、`{ outcome: "chat_about_this", partial_answers }` 或
`{ outcome: "skip_interview", partial_answers }`。answers 以问题原文为 key、label 数组为值；
Other 使用 label `"Other"`，补充说明进入 `annotations[问题原文].notes`，单选 preview 进入
`annotations[问题原文].preview`。chat/skip 的 `partial_answers` 同样以问题原文为 key，
多选 label 用 `", "` 连接，Other 不携带 notes；
**带 `id` 的未识别方法一律回 `-32601`**（防止 agent 侧永久挂起）。菜单"新会话"与
"恢复其它会话"先发 `x.ai/session/detach { sessionId }`，仅解除当前客户端对旧会话的
订阅/驱动绑定；服务端返回 `{ success: true }`，失败不阻止后续的 `session/new` 或
`session/load`。terminal close 仍是 `x.ai/session/close`，只有 driver 可调用，会真正
结束会话并清理路由；手机端不提供该操作。菜单"断开连接"只关闭本端 WebSocket，不发送
detach 或 terminal close，也不停止 leader 上的会话。

## 七、模块结构与本地测试

脚本均为 classic script，按以下顺序加载（不能使用 ES module `import`，以兼容
`file://`、PWA 与 Android WebView assets）：

1. `lib/qidi-protocol.js`：消息分类、direct/wrapped 扩展归一化、event meta 解析、
   `ReplayDedup`；
2. `lib/qidi-interactions.js`：反向请求注册、toolCallId 去重、resolve/clear；
3. `lib/qidi-plan.js`：计划请求归一化、审批响应形状、Agent/Plan 模式纯函数；
4. `lib/qidi-questions.js`：AskUserQuestion 请求归一化、accepted/partial 响应形状纯函数；
5. `lib/qidi-steer.js`：纠偏 id、广播归一化与 queued/failed/unconfirmed 状态常量；
6. `lib/qidi-diff.js`：ACP `content[]` diff 项规整 + 有界行级 diff（`buildRows`/`summarize`/`limits`）；
7. `lib/qidi-subagent.js`：`subagent_*` 通知规整、状态/耗时/进度文案、`x.ai/subagent/cancel` 结果解析；
8. `app.js`：DOM、WebSocket、会话、统一交互队列、Plan Mode、问题表单、运行中纠偏、
   子代理卡片与只读 diff 预览 UI 接线。

零依赖测试使用 Node 内置 `node:test` + `assert`：

```bash
node --test mobile/test/*.test.js
```

语法检查：

```bash
for f in mobile/app.js mobile/lib/qidi-protocol.js mobile/lib/qidi-interactions.js mobile/lib/qidi-plan.js mobile/lib/qidi-questions.js mobile/lib/qidi-steer.js mobile/lib/qidi-diff.js mobile/lib/qidi-subagent.js mobile/test/steer.test.js mobile/test/diff.test.js mobile/test/subagent.test.js mobile/test/app.integration.test.js; do
  node --check "$f"
done
```

---

## v2 更新（2026-11-16 · 吸收 MausBot 方案 P0 执行）

`mobile/` 现在是唯一的手机端目录（曾短暂分出的 `qidiiphone/` 已合并回来并删除，
遵循"不乱建文件夹、基于现有功能"原则）。v2 增量：

- **扫码即连（深链接）**：`index.html#u=<ws地址>&p=<一次性配对码>&c=<会话目录>&go=1`，
  打开即预填三项并自动连接。启动脚本会打印这个链接和二维码。
  （v2 时代是 `&k=<密钥>` 的旧格式，**自 I4-A3 起只在客户端保留兼容，脚本不再生成**，
  详见文末 v9。）
- **一键启动脚本**：`start-server.sh`（Linux/macOS）/ `start-server.ps1`（Windows），
  自动生成密钥、起 `qidi agent serve` 与静态托管、打印扫码链接。
  注意：无 OS 沙箱的机器上必须写 `qidi agent --yolo-tools read_file,grep serve ...`
  （只读自动批准，写/执行类推到手机端逐项批准），裸 `serve` 会被拒绝启动。
- **PWA**：`manifest.webmanifest` + `icon-180/512.png`，Safari"添加到主屏幕"即成 App。
- **iOS 壳工程**：`ios/`（WKWebView + `qidiiphone://` 深链接），与仓库根 `android/` 壳对应。
- **二维码工具**：`make-qr.mjs`（需 `npm install qrcode`）。

安全模型不变且更明确：**密钥 = 该电脑的完整遥控权**，仅限可信局域网；
`ws://` 明文，勿暴露 2419 端口到公网，勿把带密钥的链接/二维码提交进 git。

## v3 更新（2026-11-17 · 聊天软件界面）

界面从“遥控器表单”重设计为**聊天软件**（连接/会话列表/聊天 三视图）：

- **会话列表**：魔宠头像 + 标题 + 项目名/会话号 + 时间（今天显示时分、昨天显示“昨天”），当前会话标注；
- **聊天页**：气泡对话（用户=蓝紫渐变右侧气泡，助手=左侧面板气泡 + 魔宠头像 + 在线绿点）、
  “正在输入…”指示器、思考过程/工具调用/执行计划折叠卡片、权限请求底部弹窗；
- **语音输入按钮**：输入框左侧麦克风，走 Web Speech API（zh-CN），不支持的环境给出提示
  （iOS Safari 需用户手势触发，符合平台约束）；这是语音助手 L1 的第一步；
- **品牌**：魔宠形象（mascot.png）作为助手头像与连接页主视觉，与 Logo 同色系；
- 连接信息：列表页底栏常显服务器地址，菜单里可看“连接信息”。

协议层（握手/重连/权限队列/历史/深链接）未动，扫码即连的链接与二维码不变；
手机上已打开的旧页面下拉刷新即可。验证记录：连接→发消息→思考→回答→返回列表，全链路实测通过。

## v4 更新（2026-11-29 · I1a 协议地基）

- 新增 `QidiProtocol` 与 `QidiInteractions` classic-script 模块，统一 ACP / xAI direct /
  gateway-wrapped 消息形状，并为后续 Plan / Ask / Steer 反向请求预留通用路由。
- 反向请求按 `toolCallId` 去重；`interaction_resolved` 可关闭对应 pending UI；未注册
  方法仍回 `-32601`，避免 agent 永久挂起。
- 新增按会话持久化的 event cursor 与 `ReplayDedup`：只拒绝重复和同会话旧序号，**不把
  Core 的跨 session 全局计数器当作连续序号做缺口判断**；cursor 失效时由首个
  `isReplay` 事件触发一次全量重建。
- v4 阶段尚未实现 Plan / Ask / Steer 的具体 UI；Plan Mode 已在下一节 I1b1 中补齐。

## v5 更新（2026-11-29 · I1b1 Plan Mode）

- **手机切换 Plan Mode**：聊天顶栏新增 Agent/Plan 胶囊，点击发送 `session/set_mode`；
  服务端 `current_mode_update` 会同步文案、`aria-pressed` 与提示条，切换失败会 toast 并回滚。
- **计划审批**：收到 `x.ai/exit_plan_mode` 后显示“实施计划”底部 sheet，正文使用现有
  Markdown 渲染器。可“批准执行”“要求修改”或“放弃”；修改意见 trim 后为空时不发送、
  保留 sheet 并聚焦输入框。响应形状与 Rust `ExitPlanModeExtResponse` 一致。
- **统一交互队列**：权限请求与计划审批进入同一 FIFO，任一时刻只显示一个 sheet；
  `interaction_resolved` 可关闭当前或排队中的对应审批，断线/重连会清空队列。
- **Plan Mode 边界**：界面固定提示 **“Plan 模式：编辑受限，Shell 按权限策略执行”**。
  Plan Mode 不是绝对只读沙箱，实际约束仍取决于 Agent 与权限策略。
- **AskUserQuestion**：本任务不实现，仍返回 `-32601`，留到 I1b2。

## v6 更新（2026-11-29 · I1b2 AskUserQuestion）

- **手机问题表单**：新增 `QidiQuestions` 纯函数模块与“需要你的选择”底部 sheet，支持单选、
  多选、自动追加 Other、Other 补充说明与单选 preview；所有题目和选项文本均按纯文本渲染。
- **Rust 兼容响应**：accepted 的 `answers` 始终以问题原文为 key（question id 不参与 wire key），
  值为 label 数组；Other 写入 label `"Other"`，notes/preview 按需写入 `annotations`。
- **Plan Mode 额外动作**：plan 模式显示“继续讨论”和“跳过提问”，分别返回
  `chat_about_this` / `skip_interview` 与 `partial_answers`；default 模式隐藏这两个按钮。
- **统一 FIFO**：权限、计划审批与问题进入同一队列，任一时刻只显示一个 sheet；
  `interaction_resolved` 可关闭当前或排队中的问题。断线或重连仍会清空全部交互。
- **Steer**：仍为下一任务，本版本未实现。

## v7 更新（2026-11-29 · I1c 运行中纠偏）

- **运行中发送改为纠偏**：输入框保持可用，发送按钮显示“纠偏”，通过
  `x.ai/interject { sessionId, text, interjectionId }` 将补充说明排入当前回合安全点。
- **独立停止按钮**：运行时显示“停止”，只发送 `session/cancel`，不再把发送按钮复用为取消。
- **状态诚实**：乐观气泡显示“已排队，将在安全点处理”；错误显示“纠偏发送失败”并恢复原文，
  10 秒无响应显示“纠偏未确认，请检查会话状态”。迟到响应不会覆盖失败/未确认状态。
- **广播去重**：direct/wrapped `x.ai/session/interjection` 按 `interjectionId` 更新或新增气泡，
  不走普通 `session/update` 的 eventId 去重；重连只结算未完成请求并保留 id→DOM 记录，
  `clearMessages` 全量重建时才同时清空记录与 DOM。
- **边界**：不自动取消当前回合、不降级为 `session/prompt`、不支持图片纠偏；能力协商见 I1d 章节。

## v8 更新（2026-11-30 · I3-C diff 预览、子代理卡片与会话事件分流）

- **会话事件分流（缺陷修复）**：`handleUpdate` 在 `interaction_resolved` 特判与 eventId 去重之后、
  `switch` 之前按 `params.sessionId` 分派——等于当前会话（或正在 load 的会话）走原逻辑；
  命中已知子代理会话（`subagentCards` / `subagentCardByChildSession`）只更新对应卡片，
  **绝不进主转写**；`model_changed` / `turn_completed` 等全局更新不受分流影响；其余会话
  debug 后丢弃。子会话的 `tool_call` 标题会覆盖卡片的「当前工具」。
- **子代理卡片**：`spawned` 建卡、`progress` 只改卡内 `textContent`、`finished` 收尾并保留最近
  3 条已结束卡。卡片展示状态点、描述、类型、当前工具、耗时、token、轮数/工具数、上下文%、
  错误数；运行中显示「停止」。
- **停止只停子代理**：发送 `x.ai/subagent/cancel { subagentId }`（10 秒超时），pending 时按钮
  禁用并显示「停止中…」。`cancelled` → 「已停止」；`already_finished` → 「已结束（<真实状态>）」；
  `not_found` → 「已结束」；`unknown` / 超时 / RPC 错误 → 复位按钮并 toast「停止失败：…」。
  卡片上的停止**从不**调用 `session/cancel`（那会连带杀掉子代理）。
- **重连对账**：重连成功后发 `x.ai/subagent/list_running { sessionId }`，把「卡片运行中但不在
  返回列表」的子代理收尾为「已结束」；请求失败只 `console.debug`，不影响主流程。
- **只读 diff 预览**：`lib/qidi-diff.js` 提供 `MAX_LINES = 400` / `MAX_BYTES = 200000` 的有界
  行级 diff——先裁公共前后缀，中间段行数乘积超阈值直接整段 del+add（不做 O(n·m) LCS），
  行数/字节超限显示截断提示（超字节时只给新文前 200 行预览，不逐行 diff）。工具卡内的 diff
  默认折叠、逐行 `textContent` 渲染（`<img onerror=…>` 之类不可能变成节点），缺 `oldText`
  显示「新文件」徽标。`content[]` 是全量语义，`tool_call_update` 会整块替换 diff 区。
- **清理**：`resetTurnRefs` / `clearMessages` / replay 全量重建 / 切会话都会清空子代理表与
  diff 节点；断线只结算在途的停止请求（卡片保留，重连后靠对账收敛）。

## v9 更新（2026-12-01 · I4-A3 二维码全面改用一次性配对码）

- **二维码不再印长期密钥**：`start-server.sh` / `start-server.ps1` 改为调用
  `qidi agent pairing create --json`（可带 `--device-name`），把返回的 `code` 填进深链接的
  `p=`：`#u=<ws地址>&p=<配对码>&c=<会话目录>&go=1`。**不再生成 `&k=` 链接**。
- **配对码有效期与次数**：5 分钟（`--ttl` 默认 300 秒）、**单次使用**，扫码兑换即消耗；
  脚本会打印过期时间并提示"只打印一次，不要外传"。过期/用过 → 重新运行脚本。
- **secret 只作逃生口**：脚本**从不打印** secret 值；`--secret` / `QIDI_AGENT_SECRET` 仍喂给
  `serve`（部署侧在 `/etc/qidi-remote.env`，600），仅供老客户端直连与故障排查。
- **`--link-only` / `-LinkOnly`**：只生成配对码并打印链接/二维码，**不启动** `serve` 与静态托管；
  用于验收、无服务预览，或"先发链接、稍后起服务"。
- **兼容**：旧 `k=` 深链接客户端仍识别（`app.js` 的 `parseDeepLink` 未变），但任何脚本都不再
  产出它；兑换成功后页面会用 `history.replaceState` 把 `p` 从地址栏抹掉。
- **失败不兜底降级**：`pairing create` 失败时脚本**退出非 0**并给出手动命令，绝不退回打印
  带 secret 的旧链接。

## v10 更新（2026-12-02 · I4-A4 二维码直接唤起 App）

- **二维码主链接改为 `qidi://pair#` scheme**：`start-server.sh` / `start-server.ps1` /
  `tools/deploy/linux/install.sh` / `tools/deploy/linux/rotate-secret.sh` 打印的链接统一为
  `qidi://pair#u=<ws地址>&p=<配对码>&c=<会话目录>&go=1`。手机扫码**直接唤起已安装的 QIDI App**
  （Manifest 注册 `qidi` scheme + `pair` host），打开即兑换配对码并自动连接，不再手填三项。
- **原生层只做转发**：App 的 `MainActivity` 取 `intent.data` 的 fragment（优先）或 query，
  拼成 `INDEX_URL + "#" + fragment` 后 `loadUrl`；`onNewIntent` 同法处理并在前台时重载。
  `qidi://` 不进 WebView，页面侧 `parseDeepLink` 读的仍是 `location.hash`，故无需改动。
- **浏览器兜底仍打印**：四个脚本在深链接下方另起一行打印 `http://<LAN_IP>:8419/`
  —— **不含配对码、不含密钥**，供未装 App 或用电脑调试时手填三项。
- **`make-qr.mjs` 协议不变**：仍接收完整链接字符串，二维码内容即 `qidi://pair#...`。
- **禁止项不变**：任何脚本都不输出 `&k=` / `server-key=`；`p=` 一次性配对码 5 分钟、单次使用。

## v11 更新（2026-12-05 · Voice-1 微信式语音：转文字 / 发语音）

- **麦克风旁新增模式切换**（分段控件「发语音 | 转文字」），选择持久化在
  `qidiPhone.voiceMode`，**默认 `audio`（发语音）**。
- **转文字**：点麦克风走既有本地识别（原生 `QidiVoice` 桥 → Web Speech 兜底），
  识别文本**追加进输入框、不自动发送**。
- **发语音**：**按住麦克风录音、松开发送**。`pointerdown` 时
  `navigator.mediaDevices.getUserMedia({audio:true})` + `MediaRecorder`，
  mime 优先 `audio/webm;codecs=opus` → `audio/webm` → `audio/mp4` → 浏览器默认；
  录音中显示红条状态与时长（`#recording-bar`）。`pointerup` 发送，
  `pointercancel` / 切模式 / 页面隐藏 一律取消；**最长 60 秒（到点自动发送）、单条 25MB
  （超限取消并提示）**。
- **发送 content**：`[{type:"text",...}, {type:"audio", data, mimeType}]`，
  纯语音消息只发 `[{type:"audio", data, mimeType}]`；`data` 为**去掉 `data:...;base64,` 前缀**
  的 base64。
- **语音气泡**：用户消息里的 `audio` block 渲染为「播放按钮 + 时长」气泡，播放走
  `Blob` + `URL.createObjectURL`（无该能力时兜底 data URL），`clearMessages` 时统一
  `revokeObjectURL`。
- **语音引擎引导只弹一次**：仅「转文字」模式首次使用时出现，点「继续语音输入」或
  「语音引擎设置」即写 `qidiPhone.voiceEngineReady=1`，不再反复弹；「发语音」模式不依赖
  系统语音引擎，不会弹引导。
- **失败一律复位**：权限拒绝 / 录音错误 / 包体超限 / 读取失败 / 桥异常都立刻退出
  recording 状态并给出提示，不会卡住 UI。老设备没有 `MediaRecorder`/`getUserMedia` 时，
  发语音模式降级为点击转文字。
- 测试：`mobile/test/app.integration.test.js` 新增 19 条（含 MediaRecorder / getUserMedia /
  Blob / `URL.createObjectURL` 替身），既有 283 条零回退。
