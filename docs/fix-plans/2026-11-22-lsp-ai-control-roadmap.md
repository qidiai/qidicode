# LSP AI 自治演进路线（2026-11-22）

> 背景：竞品 ADM 加强 LSP；我方 LSP 引擎完整但默认关闭。缺陷修复方案（`docs/fix-plans/2026-11-21-lsp-defects-fix.md`，已经 codely-core×2 + step-5 三轮审计至 v3.1）解决"打开就疼"的问题；本方案解决"谁来开、什么时候开"的问题。
> 核心命题：LSP 开关应从**用户静态配置**演进为 **AI 在策略信封内按需自治**。
> 本文件是路线图（phase + 门禁 + 风险），不是实现规格；每 phase 开工前出独立实现规格并过审计。
> **修订记录**：v1 初稿 → codely-core 审计（`01a200b6`，2026-11-22）RETURN FOR REVISION（5 项阻塞）→ 本 v1.1。方向判定成立，阻塞项全部落入；Phase 2 拆分 2a/2b，工作量重估 5.5–8.5 天。

## 一、现状与差距（代码实证）

| 维度 | 现状 | 位置 |
|---|---|---|
| 开关定型时机 | **会话初始化时一次性定型**：`resolve_lsp_tools()` 读 flag → 有则建 LspManager → 注入 `tool_ctx.lsp`；无则本会话再无 LSP | `cf-shell/src/agent/mvp_agent/agent_ops.rs:3290-3353` |
| 开关语义 | `BoolFlag` 默认 **false**；优先级实测为 **requirement pin > cli > env > `[features]` config > remote**（`cf-config/src/types.rs:154-181`，v1 把 env 与 pin 顺序写反，已纠正）——**注意 `.managed()` 对 lsp_tools 未接线**（`resolve_lsp_tools` builder 只有 env/requirement/config/feature_flag 四源），所谓"managed 层 pin"实为 requirement pin | `cf-shell/src/agent/config.rs:2268-2277`；`cf-config/src/types.rs:112/154-181` |
| server 配置 | `~/.qidi/lsp.json` / 项目 `.qidi/lsp.json`（后者受 folder-trust 门）；本机当前两者都不存在（指挥官 11-21 实测） | `implementations/lsp/config.rs:19-105` |
| 信任门单一真值 | `filter_project_lsp_when_untrusted`（doc 注释自称 "Single source of truth…shared by workspace build path and shell's per-session gate"）——**注意 `cf-workspace/src/folder_trust.rs` 是同名文件且同区间全是测试，引用须带全路径** | `cf-shell/src/agent/folder_trust.rs:483`；`implementations/lsp/config.rs:105-135` |
| 已注入的原料 | `tool_ctx.lsp_server_names` 在会话初始化时 stash 加载到的 server 名列表（`agent_ops.rs:3321`）——**但只在 `lsp_tools_enabled=true` 分支内发生**（flag 关时名单为空，懒构造不可达，见 Phase 2 的 init 变更前置）；且**名单≠配置**，懒构造仍需重跑加载函数 | `agent_ops.rs:3290-3324` |
| 进程模型 | 每会话一个 LspManager + 每 server 一个子进程（`LspManager::new` 生产侧仅 `agent_ops.rs:3340` 一处）；reminder 每次工具调用都 `ensure_started_background()`（`lsp_diagnostics.rs:27`，开了就立即拉起，不等首次 lsp 调用）；`lsp_server_names` 会随 spawn 路径传给子代理（`spawn.rs:680`）但 **backend 是否继承未证实**（三层搜证见 §8 TODO-1） | `agent_ops.rs:3338-3351`；`reminders/lsp_diagnostics.rs:27`；`session/acp_session_impl/spawn.rs:680` |
| 安全门 | 项目级 lsp.json 在目录未授信时被丢弃；**运行时无门**——因为运行时根本不能开（`resolve_lsp` 在 cf-shell/src 仅定义+init 调用点两处命中，`pub(crate)` 出不了 crate） | `config.rs:111-135`；`agent/config.rs:2268`+`agent_ops.rs:3291` |
| 能力模型 | `lsp` 工具 `is_read_only: true`（`ToolScope::Read`），但 ensure/dispatch 路径已在 spawn 进程——能力模型与进程 spawn 现实的**裂缝已存在**（非本方案新增，懒构造会放大） | `implementations/qidi_build/lsp/mod.rs:70-77` |
| 通知族 | LspServer* 五常量声明在工具 `emitted_notifications`，结构体在 notification types——Phase 1 的 RSS 越阈通知挂这条族 | `implementations/qidi_build/lsp/mod.rs:40-49`；`cf-tools/src/notification/types.rs:255` 起 |

**一句话差距**：引擎、诊断闭环、信任门都有；缺的是**运行时开关 + 成本可见 + 自动回收**三件套，所以现在只能靠用户一次性预判。

## 二、为什么终态是 AI 自治（论证）

1. **只有 AI 知道什么时候需要精度**：同一会话前段做 63-crate 代码考古（LSP 质变）、后段跑测试改文档（纯负担）。静态开关要求用户预判任务形态，不可能。
2. **静态开关是两个坑的并集**：常开 = 每会话 2–3GB + 每调用 +500ms 税；常关 = 引擎死代码。按需开关是唯一同时避开的路。
3. **成本必须可见才能自治**：AI 看不见 RSS/索引状态时的"自主"是盲驾。可观测是自治的前置，不是装饰。

## 三、演进路线（Phase 0–4）

### Phase 0：缺陷修复（进行中，v3.1 已过三轮审计）

D1（pending 永不清除/500ms 税）、D2（workspaceSymbol token 炸弹）、D4（apply_patch 闭环）、D5（Windows 路径）。**本路线的前置**：带着 500ms 税和 token 炸弹交给 AI 自治，等于让盲人开快车。

### Phase 1：可观测（1–2 天）

- `lsp` 工具新增 `status` 操作（`LspOperation` 加变体，`types.rs:82-89`）：返回每 server 的——进程存活、RSS（Windows `Get-Process` 等价查询 / `PROCESS_MEMORY_COUNTERS`，实现方式待规格定）、已索引/已打开文档数、pending 诊断数、uptime、idle 秒数。
- 阈值通知：RSS 超警戒（默认 3GB）发 `ToolNotification`（复用现有 LspServer* 通知族，`notification.rs:189-219`）。
- **验收**：mock server 场景 status 返回结构化字段；RSS 越阈通知有测试（可用 fixture 进程）。

### Phase 2：懒构造 + 进程级单例 + idle 回收（拆 2a/2b，审计重估 2a=2–3 天 / 2b=1 天）

**前置（B5，不做出死代码）**：改 init 行为——`agent_ops.rs:3290-3351` 块**只 stash 名单、移除 `:3349` 的 eager `ensure_started_background()`、不再注入 backend**。否则 flag=true 时 init 已构造完（懒路径永不触发）、flag=false 时名单为空（懒路径同样不可达）。

**Phase 2a（懒构造 + 单例 + 装配回归）**：
- **懒构造**：触发点**仅收敛为 lsp dispatch（及显式 status 查询）**——**不得把 reminder 当触发点**（审计 B2：reminder 每次工具调用都跑，以它为触发点等于第一个任意工具调用就全量拉起，"懒"破产）。`tool_ctx.lsp` 为 None 但 `lsp_server_names` 非空时现场构造 backend。构造后**回写 `tool_ctx.lsp_server_names`**（审计 D6：两次读取间 lsp.json/插件集可能变，防双源漂移；加载本身是毫秒级文件读，真开销在 spawn+initialize）。
- **共享加载函数**：agent_ops 的"加载+信任过滤"块（`agent_ops.rs:3294-3323`）抽成共享函数——**注意它耦合 `self.plugin_registry_handle`/`self.cfg` 会话态，cf-tools 工具层够不到 shell 插件注册表**，懒构造触发点需注入回调/闭包（规格必答，审计 D6/声称 19）。
- **进程级单例**：以 `(workspace_root, servers fingerprint)` 为 key 的进程内 refcount 单例，消掉多会话/子代理乘法。三个必答难题写进规格 checklist（审计 D4）：① **async shutdown vs Arc drop**——refcount 归零时 Arc drop 是同步的而 shutdown 是带 5s 超时的 async 流程，纯 Arc 计数不可行，需显式 registry（`Mutex<HashMap<key, Weak>>`）+ spawn shutdown task；② **double shutdown 幂等**——refcount 归零与 idle GC 同发需幂等，`restart.rs` 的 "take if still current"（lifecycle_id 防呆）是现成范本；③ **fingerprint 构成**——插件来源 server 是会话插件集快照，只按名字集指纹会误共享/误缺，按完整配置 hash 共享率缩水，需显式取舍。
- **零 trait 方法路线**（审计 D5）：`last_activity` 放 manager/adapter 内部（dispatch/notify 是必经点），`status` 走 `LspOperation::Status` 变体走既有 dispatch 通道——**不给 `LspBackend` trait 加方法**，避免破 `LspBackendAdapter`、`DummyLspDispatch`（`cf-shell/src/test_support/lsp_runtime.rs:180`）及 subagent mock 等一排实现。

**Phase 2b（idle 回收，前置=B2 裁决）**：
- **设计约束（审计 B2，不满足则 idle 白做）**：回收必须同时把 backend 置 **parked**（摘出 SharedResources 或标记停用），且 reminder 的 `ensure_started_background` **尊重 parked**（否则下次任意工具调用立即全量拉回，回收变"关了马上开"的抖动循环，每次还付 re-initialize 成本）；reminder 的 ensure 语义收窄为"仅 ready 才续活"。
- manager 记 `last_activity`（dispatch/notify 时更新）；超过 idle 阈值（默认 10 分钟，可配）→ shutdown 全部 server；下次调用按需重建。
- 实现二选一：后台 sweeper 任务（复用 `restart.rs` monitor 任务形态）或机会式 GC（更简单，先做机会式；**GC 调用点不得包含 reminder**，见上）。
- **验收**：单例测试（两个 tool_ctx 共享同一 manager）；懒构造测试（无 backend + 有 server 名 → 首次 lsp 调用即通，且非 lsp 工具调用不触发构造）；idle 测试（mock 时钟或短阈值；回收后 reminder 不复活）；parked 后状态查询返回 parked。

### Phase 3：策略信封（1–2 天）

策略层 = 懒构造前的四项检查，**任一不过即拒绝并回可读原因**：

| 检查 | 内容 | 复用 |
|---|---|---|
| 用户硬否决 | `resolve_lsp_tools()` 的 `Resolved` **带 `ConfigSource`**（`cf-config/src/types.rs:165-181`）：`Requirement`/`Cli`/`Env`/`Config` 源的 false = **硬否决，AI 无权开**；`Remote` 源的 false = 服务端关闭；**`Default` 源的 false = 用户未表态 → AI 自决**（语义变更落地机制，审计 D7 实证可行） | `config.rs:2268-2277` + `Resolved.source` 判别 |
| 内存下限 | 构造前查系统空闲内存，低于阈值（默认 2GB）拒——cf-tools 现有代码**无**内存查询设施（审计实测 `GlobalMemoryStatusEx` 等 0 命中），需新写 Windows API 封装；**查询失败时的 fail-closed/fail-open 策略须显式决策** | 新工具函数（依赖接线见规格必答） |
| 信任门 | 运行时构造必须过 `filter_project_lsp_when_untrusted` 同一函数（项目 server 在未授信目录照丢）——**不可因懒构造绕过** | `cf-shell/src/agent/folder_trust.rs:483` |
| 并发上限 | 进程内同时存活的 server 数上限（默认 4），防多语言配置爆进程 | 新计数器 |

**语义变更的迁移**：`[features] lsp_tools` 默认值仍是 false，但含义从"功能关闭"变为"用户未表态（AI 自决）"——存量显式 true/false 行为不变；**managed/requirement pin 仍可钉死**（企业部署不受影响）。需在文档与 release note 明示。**连带**：遥测消费方 `cf-shell/src/session/telemetry.rs:137` 的 `lsp_server_names` 字段语义随之变，届时按 R-001 全仓核消费方。

### Phase 4：AI 自治交付（0.5 天）

- 工具描述模板（`implementations/qidi_build/lsp/mod.rs:37`）重写：何时开（大仓库符号导航/诊断刚需）、何时不开（机械任务/内存紧张/未配 server）、怎么查（status）、怎么关（显式 disable 或 idle 自动）。
- 默认策略：AI 自决（Phase 3 的 unset 语义）。
- 文档：用户指南 + AGENTS.md §11/§12 更新（自治形态、硬否决方式、观察指标）。

## 四、不在范围（边界）

- rename/codeAction 等新 LSP 能力（写操作能力模型决策先行，另一议题）。
- D3 的 Job Object 根治（进程崩溃兜底，独立 backlog；Phase 2 的 idle 回收不覆盖崩溃场景）。
- 全量同步改增量（`client.rs:470`）。
- server 二进制缺失时的自动安装（rust-analyzer 组件装配属运维 SOP，不入产品）。

## 五、风险清单

| # | 风险 | 缓解 |
|---|---|---|
| R1 | **能力模型裂缝放大**：懒构造让"只读工具 spawn 进程"成为常态路径——权限 UI/审批语义需明确（spawn 要不要过批准面？） | Phase 2 规格必须做能力模型决策；最差兜底=构造路径挂 Execute 语义的内部操作 |
| R2 | AI 滥用（ trivial 任务也开） | 描述模板教育 + status 成本可见 + idle 自动回收兜底；灰度期观察"开/任务比" |
| R3 | 单例重构触及会话/子代理装配面（`agent_ops.rs:3340` 构造点、`spawn.rs:680` 名单传播、`tool_context.rs:143/179/235` 三处默认空构造），回归面大于缺陷修复批 | Phase 2a 独立规格 + 回归测试（cf-shell 侧装配测试）；**先做 §8 TODO-1 三层取证** |
| R4 | 不受信仓库的 build script 执行面（rust-analyzer 索引即执行） | Phase 3 信任门复用 + 描述模板明示"不受信目录不开" |
| R5 | 内存查询的平台差异（Windows/CI） | 查询失败时的策略（fail-closed 拒 or fail-open 放）须显式决策，写进规格 |
| R6 | flag 语义变更的兼容性（存量用户 config `lsp_tools = true` 行为不变；unset 用户从"关"变"AI 自决"——可能出乎意料） | release note + AGENTS.md 明示；提供显式 false 的硬否决路径 |

## 六、总门禁（每 phase）

`cargo test -p cf-tools --lib lsp::` 全绿 + phase 专属新测试；`cargo check --workspace` 0 errors；涉及 cf-shell 装配面时跑 `mvp_agent::` 过滤测试；编码手禁 commit；每 phase 实现规格先过独立审计再派工（沿用 11-21 方案的三轮审计纪律）。

**工作量合计（审计重估）**：Phase 1（1–2 天）+ Phase 2a（2–3 天）+ Phase 2b（1 天）+ Phase 3（1–2 天）+ Phase 4（0.5 天）≈ **5.5–8.5 个工作日**（v1 估 4.5–7.5，审计判下限乐观约 15–20%，已修正；Phase 0 另计，在 v3.1 方案内）。

## 七、规格必答清单（不阻塞路线，须写进对应 phase 规格）

1. **Phase 2a 单例三难题**（async shutdown vs Arc drop / double shutdown 幂等 / fingerprint 构成），见 Phase 2a 内；
2. 懒构造触发点的**回调注入**（工具层够不到 shell 插件注册表，`agent_ops.rs:3294-3310` 块抽共享函数时的参数化形态）；
3. 内存 API 的 **cf-tools 依赖接线**（是否已有 `windows` 依赖未确证——grep 结果截断，规格开头先定）；
4. **批准链实证**：`ToolCapabilities`（声明式）与 `cf-acp`/`request_permission`（运行时批准）是两套还是一套（本轮审计标推断）——决定 R1 的方案选型；
5. `last_activity` 内部字段与 manager 现有字段的合并形态（LspManager 是否已有 idle 类字段未核）。

## 八、开工前 TODO（Phase 2 前置取证）

1. **TODO-1（已完成 2026-11-22，deepseek 取证席）**：子代理 LSP 三层取证结论——
   - **子代理"继承式"持有 LSP**：`handle_request.rs:821` 纯 `Arc::clone` 父会话 backend（`subagent_coordinator.rs:380-388` 取父），**同一实例、同一批 rust-analyzer 子进程**，`Arc::as_ptr` 相等有测试锁定（`subagent/tests/mod.rs:141`）；
   - **"乘法效应"论断收窄**：子代理不新建 manager，乘法只发生在**顶层会话维度**（N 个顶层会话各自 `LspManager::new`）；子代理走 `spawn_session_on_thread` 直通车，永不到达构造点（`agent_ops.rs:3340` 生产唯一）；
   - **子代理无自行启用路径**：旗标唯一读取点 `agent_ops.rs:3288` 只在顶层会话创建路径内；
   - **两个实证缺口**（现有未披露行为）：① worktree 隔离子代理 cwd≠父 cwd 但 LSP 仍绑父 workspace_root——worktree 子代理拿到的诊断其实来自父工作树；② `lsp_server_names` 不传播到子代理（telemetry 恒空，既有缺陷）；
   - **Drop 语义约束**：`impl Drop for LspBackendAdapter`（`dispatch.rs:150-159`）= 引用计数归零才 shutdown——单例必须保证最后一个 owner 才关，任何会话不得主动 shutdown；
   - **对 Phase 2a 的影响**：单例收益从"消会话乘法"改为"顶层会话间共享 + 冷索引只付一次"；继承链（coordinator→handle_request→builder→Resources 六处）无需改；`lsp_server_names` 传播先修（fingerprint 与可观测性都依赖它）；worktree root 错配需在规格里显式决策（复用父根 or 另起）。
2. **TODO-2（已完成）**：2026-11-22 已装 rust-analyzer standalone（`C:/rust-analyzer/rust-analyzer.exe`，0.3.3121，GitHub release 经首尔代理下载）并写好 `~/.qidi/lsp.json`（单 server，startupTimeout 60000，restartOnCrash true，maxRestarts 3）——灰度基建就绪；**但灰度实测结论见 §九：本仓库默认形态不可行**。
ust-analyzer
ust-analyzer.exe`，0.3.3121，GitHub release 经首尔代理下载）并写好 `~/.qidi/lsp.json`（单 server，startupTimeout 60000，restartOnCrash true，maxRestarts 3）——灰度基建就绪。

## 九、灰度实测结论（2026-11-22，真机探针，结论性）

**方法**：rust-analyzer 0.3.3121 standalone + Python LSP 协议探针（`target/tmp/lsp_probe.py`）直连打本仓库，两次独立跑，安全阀 RSS>4GB 自动中止。

**数据**：
- 初始加载峰值 **~6.8GB RSS**，138 秒时仍在加载（未出诊断；workspaceSymbol 冷启 17.3s 仅回 2 个符号）；
- 协议层全部打通（initialize/didOpen/definition/references/hover/workspaceSymbol/shutdown 均正常应答；探针锚点修正后 hover 返回正确符号文档）；
- 本机 16GB、空闲 ~9GB——rust-analyzer + qidi 会话 + 日常负载 = 卡死配方（用户 11-22 刚经历一次机器卡死，同款压力）。

**判定：qidicode 本仓库 LSP 灰度不可行（默认形态）。** Phase 0（缺陷修复）价值不变——修完的代码对小仓库场景、将来硬件扩容、代码质量均有效；但"在本仓库启用 LSP"被实测堵死，Phase 1–4（可观测/懒构造/单例/自治）在本仓库 ROI 大幅打折，**降级定位为"小仓库场景的完整路线"**。

**备选（记录不展开）**：① 按项目配置（`<cwd>/.qidi/lsp.json`）只给小仓库开；② 轻量替代（ctags/tree-sitter 静态索引，MB 级）回到"穷人索引器"路线，覆盖"定义跳转/按名找符号"约 80% 需求；③ 内存扩容（≥32GB）后重估。已就绪基建（二进制 + `~/.qidi/lsp.json`）供小仓库场景直接使用。

## 十、待用户拍板的三个决策点

1. **idle 阈值默认值**（10 分钟？）与是否做后台 sweeper（还是只做机会式 GC）。
2. **flag 语义变更**是否接受（unset = AI 自决），以及是否需要对 AI 的每次开启记审计日志。
3. **spawn 审批面**：懒构造 spawn server 要不要进权限批准链（影响 R1 的方案选型；依赖 §7-4 的批准链实证结论）。

---

**审计记录**：v1 经 codely-core 审计（`01a200b6`，25 次只读调用）判 RETURN FOR REVISION——方向成立（Phase 链正确、unset 语义经 `Resolved.source` 实证可实现、内存设施 0 命中证实需新建），5 项阻塞（优先级链写反、reminder 交互死结、子代理装配未证实、通知族指错位置、init 前置未写明）已全部落入 v1.1。适用 rubric：R-006、R-008、R-009、R-021、R-035。

---

## 十一、2026-11-23 根因闭环：LSP 在用户未开启时仍启动

**现象**：用户未设 `QIDI_LSP_TOOLS`、config 无 `[features]` 段、进程环境也无该变量，但每个 qidi 会话仍拉起 rust-analyzer（本仓峰值 7.9GB，机器冻结两次）。

**根因（代码实证）**：`cf-workspace/src/handle.rs:529-558` 只要 lsp.json 有 server 就 `LspManager::new` + `ensure_started_background()`，**完全绕过 agent 工具层的 `resolve_lsp_tools` 资格门**。指挥官 11-22 为灰度准备写入 `~/.qidian/lsp.json` 后，该路径把 LSP 变成了“见配置即启动”的全局默认。

**修复（`515997d0`）**：删除 `cf-workspace/handle.rs` 与 `cf-shell/agent_ops.rs` 两处构造期 eager 启动，改为首次 dispatch 才启动（adapter 本身已有按需 ensure_ready）。回归测试 `workspace_lsp_backend_starts_only_on_first_dispatch` 用 marker 文件证明“构造期不 spawn、首查才 spawn”。

**运维止血**：`lsp.json` 已改名为 `lsp.json.disabled-20261123`（可逆，未删除）；新会话不再起 rust-analyzer。既有会话需重启才释放旧进程。

**教训**：配置文件的“存在”不能等同于“功能启用”；跨层功能（workspace vs agent tool）必须共用同一个资格判定，或至少延迟到真实消费点。此次两处 eager 启动都是该原则的违反。
