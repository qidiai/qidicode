# LSP 缺陷修复方案 v3（2026-11-21，吸收两轮 codely-core 审计修订）

> **修订记录**：v1 初稿 → 审计一（`01a1fbd9`）RETURN FOR REVISION → v2（3 阻塞真修）→ 审计二（`01a1fe78`，独立复审）RETURN FOR REVISION（轻量）→ v3 → 审计三（`01a1fe82`，step-5-preview-222 独立复审）RETURN FOR REVISION（轻量）→ v3.1 → **路线乙评估（`01a20107`，sensenova-6.8-flash-lite-222）+ token 估算核查（`01a20100`，魔搭 deepseek）→ 本 v3.2（开工版）**。
> 三轮审计均实证模型身份。审计三确认核心设计成立；路线乙评估确认**走路线甲**、吸收乙唯一一点（编辑族上限）；token 估算核查判定**无偏差**、补 3 行回归锁。设计主干自审计二起未再变动，后续修订均为规格文本级。
> 来源：codely-core 分析席报告（`01a1fb95`）+ 指挥官逐行代码复核 + 三轮审计。
> 前置阅读：`crates/codegen/cf-tools/src/implementations/lsp/`（mod/client/manager/dispatch/config/format/types/tests）+ `crates/codegen/cf-tools/src/reminders/`。

## 一、缺陷清单（按"打开后疼痛程度"排序）

| # | 级别 | 缺陷 | 后果 | 根因位置 |
|---|---|---|---|---|
| D1 | **P0** | 干净文件的 pending 诊断永不清除 | 编辑过无问题文件后，**每次工具调用（含只读工具）恒定 +500ms**，直到该文件出现 error/warn 或会话结束 | `manager.rs:229-256` |
| D2 | P1 | workspaceSymbol 无条数上限、query 不归一 | 宽 query 一次返回数千行全进上下文 = token 炸弹 | `dispatch.rs:493-528` + `format.rs:59-70` |
| D3 | P1 | 孤儿 LSP server 进程 | qidi.exe 崩溃/强杀时子进程无人回收（同型前科：§11.15 浏览器 89 进程/9.2GB 事故） | 生命周期设计 |
| D4 | P2 | apply_patch 不触发诊断闭环 | codex 系 apply_patch 编辑后诊断不刷新 | `reminders/lsp_diagnostics.rs:31-36` |
| D5 | P2 | Windows 下 LSP 路径 strip 带前导斜杠 | 诊断提醒路径 `/G:/qidicode/...` 模型无法直接用于 read_file；**同型 strip 在 restart replay 静默丢文档**（审计二新增实证） | `manager.rs:277` + `restart.rs:39` |

### 对分析席两处误判的勘误（指挥官实证，两轮 codely-core 审计 + step-5 审计三度确认成立）

1. **"write_file 没接诊断闭环" ❌ 不实**：opencode write emit `SearchReplaceOutput::EditsApplied`（`implementations/opencode/write/mod.rs:184`），已被 `lsp_diagnostics.rs:31-36` 覆盖。真正没接的只有 codex `apply_patch`（emit `ApplyPatchOutput::Success { files, .. }`，`implementations/codex/apply_patch/tool.rs:479`）。
2. **"子进程 detach 不在 Job Object 内" ❌ 不实**：Windows 上 `detach_std_command` 只设 `CREATE_NO_WINDOW`（`cf-tty-utils/src/lib.rs:135-138`），不是 breakaway——子进程继承父进程 job（审计一实证 LSP spawn 确走此函数，`client.rs:253`）。D3 准确表述：正常退出有兜底，崩溃/强杀且 qidi.exe 自身不在 job 内时才成孤儿。

## 二、修复规格

### D1（P0）pending 永不清除 → 500ms 持续税

**根因链**（逐行实证）：

1. `manager.rs:186-198` `notify_file_changed`：编辑后 `mark_path_pending_diagnostics` 标记 pending。
2. `manager.rs:229-256` `build_pending_diagnostics_summary`：**仅当 `collected.lines` 非空才 `pending_diagnostics_by_server.clear()`**。
3. `client.rs:66-78` PublishDiagnostics handler：**丢弃 `params.version`**，只存 `params.diagnostics`——manager 无法区分"server 已回复且干净"与"server 还没回复"。
4. 干净文件场景：map 有 `uri → []`，`collect_pending_diagnostics`（`manager.rs:258-308`）中 `server_had_diagnostics=true` 但内层循环 0 次 → `lines` 空 → 返回 None → **pending 保留**。
5. `manager.rs:445-479` `drain_lsp_diagnostics`：此后每次 reminder 调用都 lock→build→None→等 notify 满 500ms→再 build→None。pending 永不消 → **每工具调用 +500ms**。drain 在 `if let EditsApplied` 之外**无条件执行**（`lsp_diagnostics.rs:39-45`），只读工具同样交税。

**修复设计**（v3 在 v2 基础上并入审计二的 B1/B3）：

1. **版本随诊断一起存**：`mod.rs:44` `DiagnosticsMap` 的 value 改为 `FileDiagnostics { version: Option<i32>, seq: u64, items: Vec<Diagnostic> }`——**`seq` 为 per-uri 序号**（审计二 B3：v2 的 per-client 全局 seq 会让文件 A 的 publish 把文件 B 的 pending 误判 settled；per-uri 后跨文件误清除消除）。`client.rs:66-78` handler 在同锁内写 version + `seq = client_seq.fetch_add(1)`（client 级单调计数器仅用于生成 per-uri seq 的递增值，判定一律按 uri 自己的 seq）。
2. **pending 记录带上"期待版本"**：`PendingDiagnosticsState`（`manager.rs:22-25`）的 `uris: BTreeSet<String>` 改为 `BTreeMap<String, PendingUri { doc_version: i32, expected_seq: u64 }>`。**`doc_version` 用 i32**（与 `client.rs:37` `open_documents: HashMap<String,(i32,String)>` 同源，防 cast 歧义）。`client.notify_file_change`（`client.rs:427-486`，版本逻辑 437-449）改为返回发出的 version；`notify_file_changed` 经 `mark_path_pending_diagnostics` 写进 pending。`expected_seq` 取该 uri 当前 `FileDiagnostics.seq`（无则 0）。
3. **settled 分层语义**：
   - `FileDiagnostics.version` **存在**时：**仅以 version 为准**——`version ≥ doc_version` 才 settled（防陈旧回报冒充实效；multi-edit 竞态下迟到 publish version=N < doc_version=N+1 正确不清）；
   - `version` 缺失时：用 **per-uri seq** 兜底——`uri.seq > expected_seq` 视为 settled。
   - **已知边界（审计三记录，代码注释须注明）**：versionless server 下"didChange 已发出、针对旧 version 的 publish 在 mark 读取 seq 之后落地"存在窄竞态——陈旧回报可能冒领 settled。rust-analyzer 等带 version 的 server 不受影响；skip-publish 型 server 的残留由 §3 TTL backlog 覆盖。
4. **restart 过期清除**：`build_pending_diagnostics_summary` 开头——`pending.lifecycle_id` 与当前 client 的 `lifecycle_id` 不匹配的条目**直接清除**（对齐 collect 的 continue 语义，`manager.rs:263-267`——v3.1 记 265-267，lite 席实测漂 2 行，语义无误）；**client 整个不在 `self.clients` 的条目同样清除**（审计二附注：server 宕机窗口的 pending 不在失配面内，会持续交税）。不修此条则 server 崩溃重建后 map 为空、settled 永假、500ms 税在重启场景复发。
5. **清除动作**：所有 pending uri settled 且 lines 空 → 清除该 server pending、返回 None；lines 非空 → 照常出 summary 并清除。未 settled 的 uri 保持 pending（现有 timeout 语义不变）。
6. **drain 早退（审计二 B1，验收必需）**：`drain_lsp_diagnostics` 在首次 `build_pending_diagnostics_summary()` 返回 None 后**复查 `has_pending_diagnostics()`**，为 false 立即返回 None，**不进 500ms 等待**。不修此条则"耗时 <100ms"与"lifecycle 失配即清除"两条验收按现流程必挂（build 清了 pending 但 drain 仍等满超时再二次 build）。

**ripple checklist（三轮审计累计盘点，派工单逐项打勾）**：

| 位置 | 改动 | 性质 |
|---|---|---|
| `manager.rs:91-101` mark_uri_pending_diagnostics | BTreeSet→BTreeMap 的 insert；签名加 doc_version/expected_seq（restart 调用方见下） | 必改 |
| `manager.rs:103-111` mark_path_pending_diagnostics | 签名透传 version/seq | 必改 |
| `manager.rs:217-225` is_uri_pending（cfg(test)） | `contains` → `contains_key`（BTreeMap 无 contains，编译必断） | 必改，波及现有测试 |
| `manager.rs:200-209` has_pending / pending_file_count | `is_empty()/len()` 对 BTreeMap 语义等价 | 机械适配（审计二实测：零改动即可编译） |
| `manager.rs:273-299` collect 的 diags 迭代 | 改读 `.items` | 必改 |
| `manager.rs:445-479` drain_lsp_diagnostics | B1 早退逻辑 | 必改 |
| `client.rs:66-78` publish handler | 存 FileDiagnostics（version+seq+items） | 必改 |
| `client.rs:488-500` get_diagnostics（cfg(test)） | 返回类型随 DiagnosticsMap value 变（v3 记 487-495，审计三实测尾漂 5 行，以此为准） | 必改，波及现有测试断言 |
| `dispatch.rs:270-297` read_diagnostics（`LspBackend` trait 活实现，types.rs:50 / dispatch.rs:231） | `for d in diags` + `d.severity/range/message/source` 改读 `.items`——**审计三抓出的漏网编译必断点** | 必改 |
| `restart.rs:112-117` install_restarted_client | 调 `mark_uri_pending_diagnostics`——**语义决策：replay 后的 pending 记 doc_version=0、expected_seq=0**（新 client 的 open_documents 与计数器均从 0 起，client.rs:442-446 实测支持） | 必改 |
| `tests.rs:1358` | 直接调用 mark_path_pending_diagnostics，签名变即断 | 必改 |
| `tests.rs:473` 附近（mock 测试直接读 diagnostics map） | **无需改动**（审计三核实：只做 `contains_key`，key 类型未变）——列入以防编码手过度改动 | 不动 |

**验收**：
- 新测试：mock server publish 空诊断 → drain 后 pending 清零、返回 None、**耗时 <100ms**（不等满 500ms）。
- 新测试：publish 带**旧于** pending 的 version → **不清** pending。
- 新测试：server 从不发 version → per-uri seq 兜底生效。
- 新测试：lifecycle 失配 / client 缺失的 pending → 下次 drain 即清除（restart 场景）。
- 新测试（B3 回归）：文件 A、B 先后编辑，A 先 publish（versionless），B 未回报 → B 的 pending **不得**被 A 的 publish 误清。
- 回归：`e2e_drain_timeout_preserves_pending_diagnostics`（`tests.rs:1258`，server 未回报时保留 pending）必须仍过——**不得改坏**。
- `cargo test -p cf-tools --lib lsp::` 全绿；`cargo check --workspace` 0 errors。
- **测试基建注意（lite 席实证）**：现有 mock server 的 `send_diagnostics`（`tests.rs:50` 附近）**不发 `version` 字段**——第 2 条验收（旧 version 不清 pending）必须**先给 mock 加 version 透传**才能测；第 1、3、5 条走 versionless/seq 路径用现有 mock 即可。

#### D1 附录：路线乙（ADM 同步封顶等待）评估结论（2026-11-22，lite 席）

**裁定：不走乙，走甲；只吸收乙一点。** 证据：`01a20107` 评估报告（18 次调用，实证为主）。

1. **乙的核心卖点我们早有**：诊断本来就拼进**当次**工具结果——`registry/types.rs:1913-1917` 的 `format_with_reminders` 把 reminder 产物拼进同一次调用的 `prompt_text`。“甲=下次调用 vs 乙=当次结果”的对比不成立，两路线差异只是超时参数（甲的 500ms+notify 唤醒 vs 乙的 5s 轮询上限）。
2. **乙删 pending = 丢语义**：pending 能捕获“诊断晚于 500ms 到达”并在后续只读调用补救；乙下直接丢失，且守门测试 `tests.rs:1258` 必须删除——删守门测试即红旗。
3. **乙的 5s 同步等在大项目必吃满**：ADM 自己的 `WaitForDiagnostics` 是“1s 无变化直接返回、上限由调用方控制”（`admAgent-lsp-managed-runtime-plan.md:166`），与甲同构；ADM 吃得下是因为有桌面面板展示进度，我们是纯工具链。
4. **乙工作量 1.5–2× 甲**（推断）：删状态机改同步轮询 + 侵入 4 个工具实现；甲全是机械签名适配。
5. **吸收点（已并入 P0，见下）**：编辑族工具 drain 上限 500ms→2000–3000ms，只读调用维持 500ms（`lsp_diagnostics.rs:40` 按 tool_output 类型分支取值，约 +8 行 1 测试，与甲正交）。

### D2（P1）workspaceSymbol token 炸弹

**根因**：`dispatch.rs:508-520` 聚合所有 server 的全量结果无截断；`format.rs:59-70` `format_symbols` 全量 `join("\n")`；query 原样透传（`dispatch.rs:507`）无 trim/归一。

**修复设计**：
1. 新增 `format_symbols_capped(symbols: &[SymbolInformation], limit: usize) -> String`：超出 limit 时截断并追加 `… and {n} more results (refine your query)`。limit 取常量 `WORKSPACE_SYMBOL_LIMIT = 100`（`format.rs`）。
2. `dispatch_workspace_symbols` 改用 capped 版本；documentSymbol 保持不截断（单文件符号量可控）——此决策写入代码注释。
3. query `trim()`，**trim 后为空串 → 与 None 同样返回友好报错**（现状 `dispatch.rs:498-500` 只拦 `None`，`Some(" ")` 会透传给 server）。大小写归一做不了（匹配在 server 侧）——工具描述模板（`implementations/qidi_build/lsp/mod.rs:37`）加一句"query 写完整符号名效果最好"。**注意**：该文件可能有 description 快照测试，派工单要求编码手跑 lsp:: 过滤测试时顺带确认。

**验收**：mock server 返回 300 符号 → 输出恰 100 行 + 1 行提示；空/空白 query → 友好报错。

### D3（P1）孤儿进程

**准确的风险表述**：正常退出链路完备且是活代码——`LspBackendAdapter` Drop（`dispatch.rs:122-131`，spawn shutdown）→ `LspManager::shutdown`（`manager.rs:164-171`）→ `LspClient::shutdown`（`client.rs:348-384`：shutdown+exit，5s 超时后 abort main loop，最后 `child.kill()`+`wait()`）。缺口只在：qidi.exe **崩溃/被强杀/断电**时 Drop 不执行，且 qidi.exe 自身不在 job 内 → 子进程无主。

**本方案只做观察项 + 文档，不写自动杀**（§11.6 铁律：绝不擅杀进程；多会话并存时按命令行扫描必误杀）：
- 灰度观察指标（见 §5）：会话退出后 1 分钟内 rust-analyzer 应消失；未消失即手动杀（先 `Get-CimInstance` 看 CommandLine 确认带本 workspace root，只杀本工具链进程）。
- **根治方案（backlog，不在本批）**：session 级 Windows Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，spawn 后 `AssignProcessToJobObject`）；注意 qidi.exe 自身在 job 内时需处理嵌套/breakaway，工作量 1-2 天且进程生命周期测试难写，独立立项。

### D4（P2）apply_patch 不触发诊断闭环

**根因**：`lsp_diagnostics.rs:31-36` 只 match `ToolOutput::SearchReplace(SearchReplaceOutput::EditsApplied(edits))`。已覆盖：search_replace / edit / write / concise search_replace / hashline edit（hashline 内部是自有 `HashlineEditOutput::EditsApplied`，但对外强制包裹为 `ToolOutput::SearchReplace`，`edit/mod.rs:586` 注释 + :616-617 测试钉死——审计二澄清）。bash/git 变更不追踪是**设计**（`manager.rs:184` 注释自陈），保持。

**修复设计（v3.1 按审计三修订 B2）**：
1. `ToolOutput` 新增 helper `touched_paths(&self) -> Option<Vec<PathBuf>>`：SearchReplace::EditsApplied 与 ApplyPatch::Success 两族返回变动文件路径，其余返回 None（审计二核过全枚举 `src/types/output.rs:643-683`：携带文件变动路径的仅此两族，对现行枚举完备；`Dynamic` 变体返 None 与现状一致）。
2. **仅 `lsp_diagnostics.rs` 的编辑族分支改走 `touched_paths()`**。
3. **`skill_discovery.rs` 本批整体不改动（审计三裁定，推荐方案）**。理由（审计三实证）：该文件的编辑族 match 是三条独立路径的入口——`extract_target_path`（`:53-62`，SearchReplace/ListDir 两 arm）喂 `extract_activation_paths`（`:69-80`，paths 门控技能激活，`:113-115` 消费）与 walk-up discovery + SKILL.md 直注册（`:126-127` target_path 为 None 即 `return vec![]`，`:131-156`）。v2/v3"去掉编辑族特化 match"的字面执行会**静默删除** edit/apply_patch 之后的技能激活、向上发现、SKILL.md 直注册——编译不报错、测试全绿，缺陷直达交付。helper 是新增函数，该文件无需改动即达成 D4 目标；**若编码手认为应统一消费，必须逐 arm 等价委托 `touched_paths()` 且带等价性测试，否则不许动**。
4. 行为测试（替代不可行的"注册表级快照测试"）：对每个已知文件变更型 ToolOutput 变体构造实例 → 断言 lsp reminder 触发 notify；**补 skill discovery 侧回归**：SearchReplace::EditsApplied 与 ApplyPatch::Success 输出仍触发 `extract_activation_paths`（paths 激活）与 `extract_target_path`（walk-up + SKILL.md 直注册）——两条路径各至少一个测试（审计三 B2 验收要求）；helper 本体纯函数单测（None 变体返回 None）。
5. 顺带更新 `manager.rs:184` 过时注释（"Only called after `search_replace`"——write/edit 也调用）。

### D5（P2）Windows LSP 路径 strip 前导斜杠（v3 扩大范围）

**根因与范围（审计三最终核定）**：`uri.strip_prefix("file://")` 在 lsp 目录共 **2 处代码 + 1 处注释**——
- `manager.rs:277`（诊断显示路径，注释自陈 Unix-only）：Windows 上 `file:///G:/...` strip 后得 `/G:/qidicode/...`；
- `restart.rs:35-41`（replay 时 uri→path）：strip 后 `read_to_string` 失败 → `.ok()?` 过滤 → **Windows 上 restart replay 静默丢失全部已跟踪文档**（审计二推断，指挥官实证成立）；
- `tests.rs:1352` 经审计三核实为**注释**（且该测试 1354-1356 用的正是 `Url::parse`+`to_file_path` 的正确写法）——**不在改动范围**，v3 误列，本版删除。

**修复设计**：统一 helper `fn uri_to_display_path(uri: &str) -> String`（放 `mod.rs` 或 `format.rs`）：`Url::parse(uri).ok().and_then(|u| u.to_file_path().ok())` → 成功用 `PathBuf` 的 display，失败回退现 strip 行为。**比"三元处理盘符"稳，且顺带修复 percent-encoding 显示缺陷**（`%20`/`%XX` 路径当前同样显示坏——审计二发现的同根隐藏缺陷）。**2 处代码调用点**（manager.rs:277、restart.rs:39）全切 helper；补 Windows 路径单测（构造 `file:///G:/x%20y.rs` 断言显示为 `G:\x y.rs`）。

## 三、明确不做（范围边界）

- rename / codeAction / callHierarchy 等新 LSP 能力：rename 是写操作，与 `lsp` 工具 `is_read_only: true`（`implementations/qidi_build/lsp/mod.rs:74`）冲突，须先做能力模型决策，独立立项。
- 全量文本同步改增量（`client.rs:470` range:None 全文序列化）：需 capability 协商，独立立项。
- 全局默认打开开关：灰度数据后再评估。
- 项目级开关键（`[features]` 无项目层）：如确需"仅本项目启用"，另案。
- MCP 工具写盘不追踪：与 bash/git 同属设计外，不在本批。
- **TTL 兜底（审计二结论：非阻塞、backlog）**：唯一残留场景是"server 对诊断未变的文件跳过 publish"——rust-analyzer 每次 change 都 publish（含空集）【推断，待灰度实测】；但**打开任何第三方 server（gopls/pyright 等）之前**，"pending 条目超过 M 次 drain 未 settled 即丢弃 + debug 日志"应作为硬前置项。

## 四、批次与门禁

| 批次 | 内容 | 风险 |
|---|---|---|
| **P0（开工批）** | D1（甲 6 修复 + 6 测试）+ **编辑族 drain 上限 500ms→2s**（路线乙吸收点，`lsp_diagnostics.rs:40` 按 tool_output 分支取值）+ D2 + D4 + D5 + **token 估算 3 行回归锁**（`cf-token-estimation/src/lib.rs:255` 测试块，另一 crate 可并行） | **中**（含 drain 语义改动、restart 语义决策；skill_discovery 默认不动） |
| — | D3 观察项进灰度清单 | 零代码 |
| backlog | TTL 兜底（打开第三方 server 前硬前置）；legacy token 口径合并（见 §六） | — |

**门禁**：`cargo test -p cf-tools --lib lsp::` 全绿（新增测试覆盖上述各条）；`cargo check --workspace` 0 errors；cf-tools 总数基线 2674/0/7（§5，2026-10-19 快照，其后未复测——以"不回归"为准，数字变化须解释）；**编码手禁 commit**，指挥官质检后统一提交；每项修复带测试（§9 铁律）。

**派工单必须携带的检查点**（三轮审计移交）：
1. **`skill_discovery.rs` 50-160 全段取证后再决定动不动**（审计三：B2 缺陷正藏在 70 行后的三个消费点；默认结论=不动，见 D4 规格第 3 条）；
2. `qidi_build/lsp/mod.rs:37` description 改动前确认有无快照测试；
3. ripple checklist 11 处逐项打勾（含审计三补的 dispatch.rs:270-297），漏一处即编译断或测试断；
4. 回归测试 `e2e_drain_timeout_preserves_pending_diagnostics` 不得改坏；
5. 行号以当轮工作树为准（本方案行号经三轮当轮核取，仍可能有 ±2 漂移）。

**派工纪律**（§9）：单次派工 ≤20 次工具调用；大文件只 `sed -n 'a,bp'`；全量测试只贴 `tail -5`；回执三要素（可复现命令+原始输出 / 改动摘要 / 主动声明未验证项）。

## 五、灰度（修完后启用，规格沿用分析席 §5）

1. 前置：`rustup component add rust-analyzer`（本机当前未装，`~/.cargo/bin/rust-analyzer.exe` 是 rustup 代理壳，直跑报 Unknown binary）。
2. `~/.qidi/lsp.json`：`command` 用**绝对路径直指 toolchain 内 exe**；`startupTimeout: 60000`；`restartOnCrash: true`；`maxRestarts: 3`；**不配 TS server**（全仓 3 个 TS 文件）。
3. 开关：`QIDI_LSP_TOOLS=1` 会话级启用，不落全局配置。
4. 观察指标与阈值：rust-analyzer RSS >3GB 警戒 / >4GB 停；干净文件编辑后每步 +500ms（D1 修复验证点）；workspaceSymbol 单次 >500 行（D2 验证点）；退出后进程存活 >1min（D3 观察点）；C: 余量 <20GB 停（§12 红线）。
5. 回退：退出会话即止；配置层清 lsp.json；进程层精确杀（见 D3）。

---

## 六、token 估算核查记录（2026-11-22，魔搭 deepseek 席，结论：无偏差）

触发：ADM 文档自述曾因“中文按 rune/4 估算把预算放宽 3–4 倍”而修正，故对照核查我们自己的 `cf-token-estimation`。

**结论**：**没有同款偏差，且方向相反。** 主链路 `estimate_tokens_aware`（`lib.rs:132-154`：`floor(ascii*10/34) + ceil(cjk*4/5) + other_bytes/4`）按 DeepSeek V4.1 官方 tokenizer 校准（6376 项/3.91M 参考 token），聚合比 0.981、±2%；194 项集成断言在 [0.97, 1.01]。我们的 legacy 是 `s.len()`（**字节**）/4，中文 0.75 token/字（保守），与 ADM 旧 bug（字符/4 → 0.25 token/字，放宽）方向相反。混合串对照：`hello 世界你好` 我们=5、ADM 修正=5、ADM 旧=2。纯中文 100 字：我们 80 vs 真实 ≈57（偏高 40% = 早压缩，非溢出）。

**唯一缺口（已入 P0）**：legacy `estimate_tokens` 的测试只锁 ASCII（`lib.rs:255-261`），而 ASCII 下 `s.len()` 与 `chars().count()` 恒等——若有人把 `lib.rs:28` 改成 rune 计数，**25 个测试全绿而中文静默劣化 3 倍**（复刻 ADM）。修复 = 3 行回归锁：
```rust
assert_eq!(estimate_tokens("你好你好"), 3);  // 12 字节/4，锁死"字节而非 rune"
assert_eq!(estimate_tokens("你好你好"), estimate_tokens("aaaaaaaaaaaa"));
```

**遗留路径方向判定（不动）**：read_file 门限（`read_file/mod.rs:477`）中文早截断 ~31%（保守=安全）；web_fetch（`web_fetch/overflow.rs:174`）低估 6.7%（无关量级）；`compaction_utils.rs:197` 少给 ~9%（保守）。

**Backlog（双口径合并，用户 11-22 批准立项）**：legacy bytes/4 全切 aware，消灭“两套口径并存、每次重新论证”的反复审计对象。注意：会让中文读取门限放宽 ~24%，需配灰度。

---

**三轮审计 + 两轮评估结论存档**：审计一/二/三（均 RETURN FOR REVISION → 真修闭环）→ v3.1；路线乙评估（lite 席，`01a20107`）→ 走甲 + 吸收编辑族上限；token 核查（魔搭 deepseek 席，`01a20100`）→ 无偏差 + 3 行锁。三轮 28 处行号断言 26 处准确（已校正）。适用 rubric（累计）：R-006、R-001、R-002、R-008、R-009、R-021、R-034、R-035。

**未验证项移交**（编码手顺带取证，不阻塞）：opencode/write/mod.rs:184 与 codex/apply_patch/tool.rs:479 上游引用；D3 关闭链逐行；mock server version 透传（**lite 席已实证当前不发，D1 第 2 条验收必须先给 mock 加 version**）；description 快照测试存在性；cf-memory chunker 中文分块口径（另案低优先）。
