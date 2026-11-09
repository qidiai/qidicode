# AGENTS.md — qidicode 工作区约定（每次会话与子代理必读）

> 本文件是本仓库的**工作约定与实测快照**（活文档，维护协议见 §0）。任何会话、任何子代理在创建文件前必须先读此文件。
> 经 Step5 + K3 双审计修订（2026-09-25，r2）。本仓库为生产工具——本文件有错会系统性误导所有会话：发现不符，**先修本文件再继续**。

---

## 0. 本文件是活文档（维护协议）

本文件记录的是**编写时点的实测快照**，不是永恒法律。环境会变，本文件必须跟着变。

**裁决顺序：实测事实 > 本文件 > 会话习惯。**
任何会话（含子代理）发现本文件与实际不符 → **应当立即修订本文件并 commit**，这优先于继续遵守过时条目。遵守一条已知过时的规则不是"守规矩"，是传错。

**必须触发修订的时机**：
- 硬件/环境变化：内存扩容（§11 的 cf-shell OOM 配方可能不再需要）、磁盘增减、安装了 `rg`、git 钩子增删（§10 密钥扫描条款随之更新）、工具链升级
- 实测推翻文件：命令行为、耗时数值、测试基线数字与文件描述矛盾 → 以实测为准并回写
- 模型 slug / 技能 / MCP 服务增删（§7/§8/§9）
- 远程仓库或推送策略变化（§10）
- 文件落位目录结构调整（§2/§3）
- 返工/审计闭环 → durable 教训合入 `docs/audit-rubrics/RUBRICS.md`（流程见 audit-rubrics 技能）

**修订方式**：改完即 commit，信息注明 `AGENTS.md 维护: <触发原因>`；涉及 §10 推送策略等生产纪律的**语义变化**，先经用户确认再落盘。

**最易过时的节**（阅读时带时效意识）：§10 环境硬约束、§11 耗时数值与测试基线、§7/§8/§9 的模型与技能清单。其余章节（文件落位、提交纪律）相对稳定。

---

## 1. 文件放置总则（硬规则）

**🚫 禁止在仓库根新建任何散文件或散目录。**

根目录白名单：`README.md`、`AGENTS.md`、`Cargo.toml`、`Cargo.lock`、`.gitignore`、`build_release.ps1` 及既有目录（`crates/`、`docs/`、`third_party/`、`tools/`、`bin/`、`prod/` 等）。
**白名单之外的一切根级条目均为历史遗留**（见 §6）——不要读它们的结构做参照，不要往里写。
不确定放哪 → **先问用户，不要猜根目录**。

> **2026-10-17 纪律修订（用户确认）**：`qidiwork-docs/` 已从白名单和本仓库**永久移除**（历史已重写清除）——本仓库是对外公开的代码库，**只放代码与 §2 定义的工程技术文档**；办公/研究/个人文档一律不进本仓库，落位见 §3。
>
> **2026-10-27 勘误（实测推翻上句的"已清除"）**：`qidiwork-docs/审计评审/` 下 4 篇 2026-10-17 内部审计文档（Phase C R7/R8 落点复核、Phase C 终态审计、推进方案 v2 评审、v2.1 双模合成）自 `a8cf763e` 等提交起**一直被 git 跟踪**，可匿名读全文，分布在 GitHub `main` + GitHub/Gitee 的 `feat/evo-1-5-evolution-management`（Gitee `main` 无）。根因两条：① 忽略行**对已跟踪文件无效**（加 `.gitignore` ≠ 移出索引，必须 `git rm --cached`）；② pre-commit 密钥钩子对中文路径静默漏扫（`fatal: Invalid path '/346'`，修复见 `44a8f69e`）。当日止血：内容逐字核对（SHA256 一致）后落位私有库 `qidiwork-docs@30e911b`，分支 `91b2e2f6`（`--cached` 移除，磁盘副本保留）、GitHub `main` `2c8f25e7`。**历史旧 blob 仍在**（按 commit SHA 仍可取回），彻底清除待重写历史+双仓强推的专门排期。

---

## 2. 编程项目（代码 / 测试 / 构建产物 / 技术文档）

| 内容 | 位置 | 说明 |
|---|---|---|
| 源码 / 单元测试 | `crates/<crate>/src/`、`.../tests/` | 严格遵循现有 workspace 结构，不新造顶层目录 |
| 代码文档 / 技术设计 / 代码评审报告 | `docs/<主题>/` | 例如 `docs/memory-optimization/方案.md` |
| 构建产物 | `target/` | 由 cargo 管理，**禁止手工往里塞任何自造文件** |
| 临时脚本 / 日志 / 沙箱 / 一次性验证 | `target/tmp/<主题>/` 或系统 `%TEMP%` | `cargo clean` 会回收 |

**归属判定（2026-10-17 修订）**：`docs/` 仅收**与代码演进直接相关**的技术设计、代码评审、构建/工具链文档。**研究资料、标书、纪要、个人文档、业务交付物一律不得进 `docs/`，更不得进本仓库**——落位见 §3。`docs/` 与已迁出的 `qidiwork-docs/` 曾有 4 个同名文件，以私有库版本为快照。

---

**产品竞品分析与吸收方案**：docs/absorption/（ADM 竞品分析+吸收方案 **v3 三席审计裁决定稿，2026-10-20**；含 WeCom 消息桥 P0 规格、qidi-update 技能、纪律互鉴、开放问题。v1/v2 仅作修订记录）。**DeepInfer / deepseek-recipe 吸收分析（2026-10-20）**：`docs/absorption/deepseek-deepinfer-absorption.md`——官方 tokenizer 补 `docs/token-optimization/方案.md` P0-1 的真值源（A 批）、`max_tokens` 契约对齐（B 批）、缓存限容纪律（CVE-2025-32381）；DeepInfer 服务端代码判为不吸收。

## 3. 办公项目（方案 / 标书 / 审计 / 资料 / 纪要 等非代码交付物）

**统一根：私有库 `github.com/qidiai/qidiwork-docs`（Private），本地工作副本 `G:\qidiwork-docs-local\qidiwork-docs\`（2026-10-17 勘误：原写 `G:\qidicode-docs-local\` 实测不存在，真实副本为带 `qidiwork-docs` 子目录的本路径）。**
一个项目/主题一个子目录，同项目所有文件（含中间稿）都进同一子目录。

| 类型 | 位置 | 命名规范 |
|---|---|---|
| 方案 / 标书 / 投标文件 | `方案标书/<项目名>/` | `YYYY-MM-DD-名称.docx/.pdf` |
| 审计 / 评审 / 验证报告 | `审计评审/` | `YYYY-MM-DD-主题-类别.md` |
| 资料 / 参考文献 / 素材 | `资料/<主题>/` | 自描述名 |
| 会话结论 / 交接纪要 | `会话纪要/` | `YYYY-MM-DD-主题.md` |

**铁律（2026-10-17 用户确认，源于公开仓库误暴露事故）**：
- **办公/研究/个人文档绝不进入本公开仓库**（曾因误判远程可见性，157 个文档文件在 GitHub/Gitee 双公开仓库暴露 3 周，已重写历史清除。2026-10-27 追加：同族泄露再次发生且**从未被清除**——4 篇 10-17 审计文档自始被跟踪到当日才止血，详见 §1 勘误；教训是"删过一轮"不等于"当前干净"，须按 tip 实测）
- 文档的 git 工作流在私有库进行：`cd G:\qidiwork-docs-local` 后常规 add/commit/push（remote 为私有库 origin）
- 文档**不参与**本仓库的双推纪律（§10）——两边是完全不同的仓库
- 本地副本未 clone 到位时，先在 `G:\qidiwork-docs-local` 执行 `git clone https://github.com/qidiai/qidiwork-docs.git`
- `.gitignore` 已永久屏蔽 `qidiwork-docs/` 与 `MEMORY_SCOPE.md`，误建该目录也不会被提交。**但屏蔽只管未跟踪文件**——已在索引里的条目加忽略行毫无效果，历史遗留的已跟踪文档必须 `git rm --cached` 才真正出库（2026-10-27 实测漏网即此因）。自检口令：`git ls-files qidiwork-docs/ MEMORY_SCOPE.md` **应为 0 行**（勿只信 `.gitignore`，也勿只信"以前删过"）

---

## 4. 临时文件

一次性脚本、探针、日志 → `target/tmp/<主题>/` 或系统 `%TEMP%`。需要保留的验证证据按 §2/§3 归位后，临时原件可删。**绝不进仓库根、绝不进文档私有库（`G:\qidiwork-docs-local\`）的提交面。**

---

## 5. 记忆与交接

- 跨会话要记住的结论/偏好 → `/remember` 或 `/flush`（记忆存于 `C:\Users\ASUS\.qidi\memory\`，与仓库无关，所有项目共享）
- **文档及时更新（2026-10-04 主理人原则）：结论即时落文档（夜报/纪要/NAS 档案），不依赖会话记忆——记忆会错，文档不会。** 大型任务当日内完成《会话纪要》；审计/裁定/交付当日落 NAS 档案并登记索引
- 大型任务的方案与最终结论 → 除 memory 外，同时落文档私有库 `G:\qidiwork-docs-local\会话纪要\`（git 提交推私有库，见 §3）
- 换会话/新开会话前若有未沉淀结论 → 先 `/flush`
- **自动兜底**：compact 出错前会自动落盘（`pre_compact_on_error-*.md`），`/flush` 是主动版
- **关键安心条款**：`cargo clean` / `git clean` / 仓库清理**物理隔离**于 `C:\Users\ASUS\.qidi\`（记忆、会话、技能、配置都在 C 盘，不受任何仓库清理影响）
- 测试绿门基线见记忆：`reference-qidicode-green-gates`（**2026-10-19 批次2修复后实测：cf-tools 2674 passed / 0 failed / 7 ignored；cf-pager 7060 passed / 0 failed / 6 ignored；cf-shell 全量（跳 10 项既有环境失败，见 §12 行注）5630 passed，改动面过滤 `mvp_agent::` 185 passed / 1 failed（既有 flaky）**；`cargo check --workspace` 0 errors）——先对照基线再判断"是不是我跑挂了"
  - **2026-11-06 指挥官实测回写（估算器收口批次 `5e0c0521` + `e95177bc` 的门禁，覆盖上面的 cf-shell / cf-chat-state 旧数；cf-tools 与 cf-pager 本轮未复测，仍沿 10-19 快照）**：**cf-shell** 5647 passed / 1 failed / 7 ignored（C 盘热 target + `CARGO_PROFILE_TEST_DEBUG=0` + 跳过 17 项既有环境失败；那 1 failed 是已知环境项 `terminal::streaming_local_terminal::tests::test_ext_create_output_wait_release`，**非回归**，根因与处置见 §12 cf-shell 行）；**cf-chat-state** 387 passed / 0 failed；**cf-token-estimation** 29 passed / 0 failed（25 单元 + 4 calibration 集成）；`cargo check --workspace` 0 errors；`cargo test -p cf-sampler` 全绿
  - **2026-11-08 实测回写（C2 终端系列收口，覆盖上条 cf-shell 数）**：**cf-shell 5661 passed / 0 failed / 7 ignored**（同法，`cargo test -p cf-shell --lib -j 4 -- --skip ...`；12 filtered，178.78s，末次实测 2026-11-09 12:50；`cargo check --workspace` 0 errors）。较 11-08 的 5654 **+7** = 今日新增 1 个 `test_kill_reaps_process_tree`（`967fa384`）+ 6 个 R11-B 模型回落 notice 测试（`50df2bf9`/`a9e58fc0`）。①上文第 18 项 `test_ext_create_output_wait_release` **已修好**（`e7503b8a`），`terminal::` 双 shell（Git Bash / PowerShell）**均 49 passed / 0 failed / 0 ignored**（2026-11-09 新增 `test_kill_reaps_process_tree` 后由 48 变 49，见 §12.1）；②总数 +6 源于 C2 系列新增断言；③唯一 failed 变为 `cli_models::tests::resolve_priority_session_over_byok_and_deployment`（`grok.com` 陈旧期望，rebrand 漏改），已于 `0acc1489` 修复，其余 6 条 `cli_models::tests::resolve_*` 仍是上表所述预置 API key 环境失败。详见 §12 cf-shell 行

---

## 6. 历史遗留与 target 风险

- 根目录除 §1 白名单外均为历史遗留：`tmp_relay/`、`9.22方案/`、`review_tmp/`、`audit-*`、`_show_pages.py`、`gen_*.py`、`patch*.py`、`tender_full.txt`、`temp_*.png`、`build_log*.txt`、`MEMORY_SCOPE.md` 等——**只出不进**
- ⚠️ `target/debug/` 雷区清单（**2026-11-06 按 §0 维护协议实测修订；原清单为 2026-10-10 事故时点快照，已被推翻**）：
  - **原列内容实测已不存在**：`target/debug/_archive/`、`target/debug/staging/`、`target/debug/sagent/`、`target/debug/少儿英语小程序/`、`target/debug/quant_deploy_*.zip` 全部无匹配（`ls -d` 逐项探测，2026-11-06），`target/debug/` 现只剩 `build/`、`deps/`、`examples/`、`incremental/` 四项纯 cargo 产物。消失时点与具体命令未取证（推测随某次 `cargo clean` / 磁盘清理被带走，**此半句为推断、非实证**）。
  - **`target/tmp/` 才是当前真正的用户文件聚集地**：实测 295 个条目（一次性脚本、审计草稿、沙箱、备份），**全部在 `cargo clean` 的销毁半径内**（clean 覆盖整个 `target/`，不只 `debug/`）。与原雷区清单同名可追溯的三处：`target/tmp/contest-plan/_archive_all.py`、`target/tmp/nasal-hack/staging/`、`target/tmp/tcm-kg-audit/staging/`。**"三处"不是全仓残留的上限**——`target/tmp/` 的 295 项未逐一核对归属，勿据此认为其余条目可随意清理。
  - **纪律本身不过期，只是清单要跟着实测走**：①重要文件绝不寄居 `target/`（含 `target/tmp/`）；②**删除任何目录前必须先列出内容确认无用户文件**；③"清 X"类命令一律写成 `cargo clean -p <crate>`，禁止模糊的"清 debug 目录"（详见 §12 磁盘清理硬性规则）；④清理前先确认无 cargo 在跑

---

## 7. 模型与推理强度

| 操作 | 命令 |
|---|---|
| 切换模型 | `/model <模型名> [effort]`（下拉中也可选强度） |
| 当前会话推理强度 | `/effort <low\|medium\|high\|xhigh> [--save]`（`--save` 写入 `[models].default_reasoning_effort`） |
| 启动全局覆盖 | `qidi --reasoning-effort <level>`（等价别名 `--effort`） |
| 查看当前 | `/session-info`、`/context` |

- `max` 是 `xhigh` 的 **CLI 别名**；但技能/代理 frontmatter 的 `Effort` 枚举中 `Max` 是**独立值**——两层语义不同，写技能时勿混
- 仅对支持推理的模型生效（模型目录 meta `supportsReasoningEffort` 门控）；`/effort` 默认会话级，`--save` 才持久化
- 推理强度默认：`ReasoningEffort` 枚举 `#[default] Medium`（`cf-sampling-types/src/types.rs`）；`SamplingConfig.reasoning_effort` 字段默认 `None`（未显式设置时不带 effort 参数）
- （勘误 2026-10-04）`Some(0.35)` 是 `memory_search` 的 `min_score` 默认（`cf-config/src/types.rs:2189/2343`、`cf-memory/src/search.rs:926`），与推理强度无关——本节原误植该数字，勿再混入
### 7.1 agent 选择（2026-11-08 实测；本节曾两次写错，已按代码+解析实测重写）

**agent 在会话 initialize 那一刻定型，运行中无法切换**（无 `/agent` 斜杠命令；dashboard 的 `/agent <name>` 只给"下一个新建会话"暂存 `_meta.agentName`）。

**TUI 正确用法（实测通过）**：
```powershell
qidi --agent pure                      # 顶层参数，收"名字 或 定义文件绝对路径"
$env:QIDI_AGENT = "pure"; qidi         # 等价
# 或在 config.toml 顶层加 [agent] name = "pure"（最稳，见下文解析链）
```

**⚠️ 三个反复踩错的点**：
1. **`--agent-profile <PATH>` 不是顶层参数**，它属于 `qidi agent` 子命令。顶层写会直接报 `error: unexpected argument '--agent-profile' found`（实测）。TUI 想指定文件路径，用 `--agent <绝对路径>`。
2. **`--agent` 对 TUI 有效**（`cf-pager/src/app/event_loop.rs:560` → 解析后写入 `app.agent_override`）。"headless_only" 名单里只有 `--agents` 和 `--max-turns`。**不要**误以为它只管 `-p`。
3. **`--agent <不存在的名字>` 解析期不报错**（实测 `--version` 照样输出），名字校验发生在会话初始化，失败是 warn 级回落，**不会静默保证生效**——所以验证必须查 `summary.json` 的 `agent_name`。

**解析链（`cf-shell/src/agent/mvp_agent/agent_ops.rs:2723` 起，命中即止）**：

| 级 | 来源 | 行 |
|---|---|---|
| 1 | 模型 `agent_type` 强制档（仅在**未设** `QIDI_AGENT` 且**未设** `[agent] name` 时生效） | 2738 |
| 2 | `_meta.agentName`（dashboard 派发 / CLI `--agent` 落点） | 2753 |
| 3 | `_meta.agentProfile`（pager 在 `--plan`/`--subagents`/ask-user 时 stamp） | 2759 |
| 4 | `--agent-profile`（**仅 `qidi agent` 子命令**） | 2766 |
| 5 | `[agent] definition = "<路径>"` | 2781 |
| 6 | `[agent] name = "<名字>"` ← 最稳，走 discovery | 2799 |
| 7 | `QIDI_AGENT=<名字或绝对路径>` | 2813 |
| 8 | 兜底 `qidi_build_plan()`（**不是** `config.rs:1674` doc 注释写的 cf-tools） | 2835 |

**其他要点**：
- 名称查找走 discovery：内置 → 项目 `.qidi/agents/`、`.claude/agents/`（cwd→git root）→ `<QIDI_HOME>/agents/` → **literal `~/.qidi/agents/`（当 QIDI_HOME 指向别处时的 legacy 回退，`discovery.rs:195-205`）** → `~/.claude/agents/` → `<QIDI_HOME>/bundled/agents/`。**所以裸 home 也能发现 `~/.qidi/agents/` 下的定义**。
- 只设 `QIDI_AGENT` 时第 1 级 strict-harness 模型仍能顶掉你；设 `[agent] name` 才免疫。
- TUI 内 `/config-agents`（别名 `/agents`）按 `s` 可把选中 agent 写进 `[agent] name`（`cf-pager/src/views/agents_modal.rs:2023` → `:2032` → `:637`），再按一次清除。
- **验证生效**：查 `~/.qidi/sessions/<ws>/<session-id>/summary.json` 的 `agent_name`（本机实测当前会话为 `qidi-build-plan`，即第 8 级兜底）。

### 7.2 模型条目的两个坑（2026-11-09 实测）

**① `-ms-222` 后缀不代表 ModelScope 直连。** `[model.deepseek-v4-1-flash-1017-ms-222]`
名字带 ms、`group = "modelscope"`，但 `base_url` 实际是 `https://luyou.qidiai.ltd:8443/v1`。
**本机所有模型条目都走同一个 luyou 网关，没有"换上游即可并行"这条路**——
按名字挑"另一个上游"派并行工，只会在同一网关上叠加并发触发 429（实测：T2 用该条目
与 T1 并行，两个任务一起被挤爆，报错模型名还被归一化成 `amd/DeepSeek-V4.1-Flash`）。
**要并行只能错开时间（串行）。**

**② 项目级 `.qidi/config.toml` 的 `[model.*]` 不进模型目录。** 模型目录唯一来源是
`ConfigLayers::load()`（`cf-config/src/loader.rs:186-200`），只由 `system_managed` /
`managed` / `user` / `*_requirements` 四层构成，**没有项目层**；
`find_project_configs` 的调用方全是 MCP / watcher / folder_trust / claude_import /
project-plugin-dirs / reloader，**没有一处向模型目录喂数据**。
后果：agent 定义写 `model: <项目级 id>` → `resolve_model_id` 返回
`Err("unknown model id")`（`cf-shell/src/agent/mvp_agent/agent_ops.rs:1076-1081`），
**且只有 `tracing::debug!`（正常日志级别看不到）** → 子代理 warn 后回落父模型，
该模型的 `auto_compact_threshold_percent` 等 per-model 设置**全部静默失效、零报错**。
**要 per-model 设置必须写全局 `~/.qidi/config.toml`（user 层）。**
（对照：`[permission]` 段确实从项目层加载——`cf-workspace/src/permission/resolution.rs:253-282`
会 `find_project_grok_configs(cwd)`。同一个 `.qidi/config.toml`，不同段加载路径不同，
**不能因为文件在项目级就假设它的所有段都生效**。）

### 7.3 agent 定义解析失败会静默回落到默认 agent（2026-11-09 实测）

**现象**：`~/.qidi/agents/<name>.md` 的 frontmatter 任何解析错误（字段值非法、YAML 语法错、
键名拼错），会话**照常启动并正常应答**，但 `summary.json` 的 `agent_name` 是
`qidi-build-plan`（第 8 级兜底），**没有任何报错**。

**实证**：把 `orchestra-coder.md` 的 `maxTurns` 临时改成 `0`
（`deserialize_nonzero_u32` 对 0 返回 `Err("maxTurns must be greater than 0")`，
`cf-agent/src/config.rs:616-617`，有测试 `test_parse_max_turns_zero_rejected` 钉住）：
```
maxTurns: 16 → agent_name='orchestra-coder', current_model_id='seat-coder'
maxTurns: 0  → agent_name='qidi-build-plan', current_model_id='step-5-preview-222'   ← 静默回落
```

**判据**：验 agent 是否真加载，**唯一可靠口径是 `summary.json` 的 `agent_name`
必须等于目标名**。只看到"会话能跑/PONG 正常"什么都证明不了——两种失败
（flag 名拼错、定义文件解析失败）都会落到 `qidi-build-plan`。

**顺带证明**：`maxTurns` 键名正确（`AgentDefinition` 有
`#[serde(rename_all = "camelCase")]`，`cf-agent/src/config.rs:697-698`）；
正因为键名被识别，`0` 才触发校验错误。30 秒自检法：临时设 `maxTurns: 0` 起会话，
回落=键名通且定义坏，报错=键名不通。

## 8. Skills（技能）

- 触发：`/<技能名>` 或自然语言触发词（`SkillInfo.when_to_use`）；技能库 `C:\Users\ASUS\.qidi\skills\`
- **技能库资产状态（2026-10-19 批次3 清理后）**：398 个 SKILL.md（原 432）。已清：6 个 malformed frontmatter、29 组同 scope 重名（删 34 个捆绑副本+4 个改名消歧）、1 个 `Skill.md` 大小写、9 个 BOM、`.bak`/孤立 references 残留；验收五项（malformed/大小写/BOM/重名/总数对账）全过，Essential 投影 29 白名单无损。**回滚备份**：`target/tmp/fix-batch3/skills-backup/`（463 文件，cargo clean 前先转移）。已知残留（记录未处理）：10 个脚本类 BOM（.py/.ps1/.xsd，PowerShell 5.1 的 BOM 有解码语义待单独裁决）、16 个 .bak、`_skill_mirror/`、420→368 个技能缺 triggers/when_to_use（生态缺口）、`handdraw-style` 等 4 个改名的产品显示名待用户复核
- 技能 frontmatter 可带 `effort:`（枚举含独立 `Max`，见 §7 分层）与 `model:` 覆盖
- 创建/修改技能用内置 `/create-skill`
- **子代理技能面实测（2026-10-16，DeepSeek 子代理 72 次调用深挖；根因经 GLM+step5 双席独立裁决修正）**：**子代理不能调用技能——差两层**。**①⚠️ 2026-11-07 席位能力实测补记：`subagent_type="explore"` 与 `plan` 是只读型，工具面没有终端——派工时写"用 `grep`/`python` 跑某某门禁命令"对它们是无效指令**，席会如实报"无 shell 权限，已改人工复核"并跳过全部机器校验（合肥标书 R2 三席中有两席如此）。需要边读边跑门禁的复核席一律用 `general-purpose`＋`capability_mode="read-write"`（或明确禁止改文件的读写席）；纯只读席的任务书写"按证据行号人工核对，并列出你无法执行的检查项"。****（勘误 2026-10-17 深夜：①可见层快照已被 F2R 返工推翻——代码实证 `inject_subagent_baseline_listing`（spawn.rs:98）在子代理真实初始化点 spawn.rs:1011 与 session_setup.rs:104 调用，配套测试 subagent_skill_listing_spawn_tests.rs；F2R=commit 432cb8ee"技能清单注入缝搬至子代理真实初始化点(B-1)"、F2S=996f69a4"危险技能门禁默认禁止"。故子代理现有的是 **Essential 投影的基线技能清单**（非 0、非全量）；**激活层三层已落地（2026-10-19 全面测试实证：子代理工具面含 `skill` 调用工具——`default_qidi_build_toolset()` 内 config.rs:303 接线，F1=commit 362eb07c，指挥官任务书无需自带技能要点；危险门禁 subagent_gate.rs 默认拒 qwen-image-lowvram/pdf-to-word-ocr/seal-extractor/bid-/**wecom-** 前缀（wecom- = 2026-10-20 v3 决策 1：堵子代理经 wecom-unified 直发微信、绕过 wecom-bridge daemon 审计的外泄面），先于投影作用于 listing 与运行时集）**。以下为 10-16 深挖时的原始快照，真因部分仍有效：）**①可见层（10-16 时点）：子代理技能清单注入 = **0**。真因（双席裁决，早版"账本继承"叙事已证伪）：**子代理 spawn 不经 initialize/rebuild 注入缝**（handle_request.rs 只发 CopyFile/Prompt，conversation 由 install_system_prompt+replace_conversation 直接装配），且 **finalize 预填 announced_names（startup 全量）**使 seed 的 pending 门（`has_skills && announced_names.is_empty()`）不放行 → 工具调用 drain 无货；②激活层：子代理工具面（`default_qidi_build_toolset()`）只有安装型 `deploy_skill`，技能调用工具 `OpenCodeSkillTool`（id=`"skill"`）只存在于 `opencode_toolset()` 未接入——**设计应支持、实现未接通（F1 已接线，commit 362eb07c，审计通过）**；③内容层兜底 ✅：`read_file` 出 workspace 边界被拒，但 `run_terminal_command`+`Get-Content -Encoding UTF8` 可读任意 SKILL.md。子代理需技能时由指挥官把 SKILL.md 要点写进任务书，或待 F2 返工（缝搬子代理真实初始化点）落地
- **bid-content-diff（标书内容比对，标书技能族配套）**：每一版修改前备份（`bid_backup.py`）、修改后比对（`bid_diff.py`：哪些修改了+有没有修改坏别的内容=数字口径漂移/表格行数/图片引用/禁用词/编号连续/关键数据消失/评审因素标注回归检查）、改坏一键回滚（`bid_restore.py`，回滚前自动安全备份）。**加载规则：仅随标书技能族（bid-write/construction-tender-proposal/hefei-bid-review/bid-drawing）加载；极简模式、非标书任务一律不加载**。铁律：不备份不改内容，每轮修改=备份→修改→比对→(SAFE/REVIEW/BROKEN处置)闭环。2026-10-17 创建并全链路沙箱验证（注入4类损坏全部精准检出）
- 常用：办公全家桶（office-tools / bid-* / seal-extractor / pdf-to-word-ocr）、编程流程（check-work / auto-bug-fixer / python-refactoring）、编排（dev-orchestra / find-skills）、安全（pre-commit-secret-check / secret-scan / check-secrets）、本地AI生图（qwen-image-lowvram：1660 Ti 低显存 Qwen-Image-2.1 + 标书效果图流水线，含 ComfyUI 部署/踩坑/PIL 叠字/元数据清零全套）
- **主会话 skill 可达性（2026-10-20 修复，FAIL-1）**：主会话默认 agent=`qidi-build-plan` → 预设 `cf-tools-plan` 原为**手抄工具清单**，F1（362eb07c）只给 `default_qidi_build_toolset()` / `opencode_toolset()` 加了 `OpenCode:skill`，plan 系预设因此从未拿到 skill 栈（`deploy_skill` + skill 调用），且还漏了 `wait_tasks`。现 `qidi_build_plan/plan_no_subagents/ask_user/orchestrator_toolset()` 一律**从 default 派生后 push 各自 delta**（`cf-agent/src/config.rs`），未来 default 新增工具自动共享。回归 `every_main_session_toolset_ships_skill_invocation` 覆盖四个主会话预设 + orchestrator。**新增预设时不要再手抄清单**。`qidi_build_concise_toolset()` 例外（SFT/RL 精确最小面，有意手写）。

## 9. 子代理编排（乐团模式，实测有效）

> **⚠️ 2026-11-04 用户裁定（席位选择总原则）**：
> **质量优先于成本。免费只在"质量可接受"时才优先——不能因为免费就把项目搞坏。**
> 判据不是"这个模型不要钱"，而是"这个模型能否胜任当前任务"。能力不足导致的返工（上下文污染、重复沟通、错误结论）
> 所消耗的 token 与时间，远高于省下的那点费用。
>
> **具体落地**：`agnes` 系已退出 relay 兜底链（2026-11-04，12 条链全部替换为 amd 同族真模型）——
> 用户原话"它的能力太差了，会造成信息污染的"。agnes 仍可用于**低风险的短任务**（探针、格式转换、简单查询），
> 但**不得进入兜底链、不得做审计席、不得承担需要事实准确性的工作**。
>
> **另一条**：兜底链用 `amd/DeepSeek-V4.1-Flash` 时**必须是真 V4.1**，不得用 `amd/DeepSeek-V4-Flash`（V4）顶替——
> 二者是独立条目、能力不同，混用等于静默降级（2026-11-04 实测：`amd/DeepSeek-V4.1-Flash` → served `self-dploy/DeepSeek-V4.1-Flash`）。

| 角色 | 模型 / 类型 | 用途 |
|---|---|---|
**⚠️ step-5（阶跃）订阅时限（2026-10-17 用户告知，勘误 v2：非 apigoto）**：step-5 订阅 **2026-10-20 过期**——step-5 系模型（step-5-preview-222/step-5-preview/opencode-go step-5-preview-free）届时失效或降级。222 池（DeepSeek/K3/GLM 系）不受影响。step-5 位替代：luyou sonnet-5-5（今日实测可用）/zen 免费位其他模型/kimi 系。**2026-11-03 用户更新套餐后实测 `step-5-preview-222` 恢复可用（2.4s PONG），可作审计席。**

| 编码手 | **首选 `qwen3.8-flash-next-ms-222`（魔搭，1.8s，稳定有内容）**；备选 `amd-deepseek-v41-flash-222`（真 V4.1，但**池并发易满 429，需重试 2–3 次**，且响应 12–68s 波动）；再备 `amd-deepseek-v4-flash-222`（V4，18.8s 慢）。成本口径（以 deepseek-flash 为 1×）：`codely-flash` = deepseek-flash 别名 **1×**、`codely-core` = glm-5.3 别名 **4×**、`kimi-k3` **10×**。升级位 `jw/kimi-k3-1` 仅用于关键任务。**不要把 codely-core 当默认**（4 倍成本、质量同 glm-5.3）。**agnes 系不再作为编码手默认**（2026-11-04 起）。 | 按规格书写码+自测；**并行前提：任务文件零交集**（同 crate 不同文件可并行，同 crate 高内聚改动合并给一人） |
**【2026-10-31 卫生审计停用：本段原文 GBK 乱码损毁不可读】**残段可辨主题：luyou 渠道 2026-10-17 用户告知的额度机制（intern key、K3/GLM 系 429 语义、pro 账号 '39640'/'58863'、K3 429≈pro 档 10-20 分钟内挤占）。该主题存活口径见下方「luyou/codely 池为每日共享额度制」行与 2026-10-22 资源盘点表；原文不可恢复，勿据本段派活。

| 审计 | **首席深审 `GLM-5.3-FLASHX`**（codely pro 账号 39640，3.4s，**计费 1×（与 deepseek-flash 同价）**，池模型只能直选、不能做兜底）；**巡查 `Qwen/Qwen3.8-Flash-Next`**（ModelScope 免费池 0.6s）或 `a`agnes-2.5-flash``（免费 0.4s）；**第二席 `jw/kimi-k3-1`**（jiuwei，6/6 硬题，10× 成本；**2026-10-31 实测 403，派前先探活**）。apigoto `GLM-5.3-222` / `claude-haiku-5-5` 自 2026-10-22 起余额 0.1 元不可用。**2026-10-29 二次勘误**：`claude-haiku-5-5-ago-222` 探针可用（3.9s PONG，能跑只读审计并已产出完整报告），**但 0.1 元余额只够短任务**——同日子代理跑到 50 次工具调用 / 34 分钟、累计 5.32M tokens 时被 `429 Credits不足，账户余额 0.1 不足 1 元、无法自动兑换` 中止（退出码 1）。**结论：haiku 可用于探针与 10 分钟内的小审计，长审计必须选别的席位或先充值**；`go-claude-haiku-5-5` 路由始终 401 `Go requires a credential`（不可用）。**2026-10-30 三次勘误（apigoto 额度性质）**：apigoto **每天都有推广收益到账**，余额按天恢复、呈波动态——10-29 全天 429（余额 0.1 元），10-30 16:45 实测 `www.apigoto.com` 对 `deepseek-flash` 返回 200。所以"不可用"这类判定**只在当天有效**，跨天必须重测；另注意小写 `deepseek-flash` 由 apigoto 与 sensenova 同时声明，`match()` 先到先得 → 该请求实际由 apigoto 服务，**不是 52duck**（裸名 `deepseek-v4.1-flash` 又被 sensenova 抢，52duck 只能靠独占别名到达）。 | 双模型交叉审计；结论分歧时以代码证据裁决 |
| 只读探查 | `subagent_type="explore"` / `plan`（只读侦察/方案规划；**2026-10-19 起可指定 `Qwen/Qwen3.8-Flash-Next`（modelscope 魔粒池，slug `qwen3.8-flash-next-ms-222`）——零成本白嫖池，6/6 推理基准支撑规划质量；重规划仍建议 GLM/haiku**） | 只读侦察/规划 |
| 苦力活（**2026-11-06 新增，本节 slug 已实测**） | `model="agnes-2.5-flash"`——**19.6s 成跑、4 次工具调用、零污染**（同轮实测：DeepSeek-V4.1-Flash 277s 后 429、`agnes-3.0-flash` 4.9s 404）。适用：打包/校验和/批量改名/格式转换/抄写文件/跑脚本收日志等**步骤明确、无需判断**的活，不要拿它做设计或审计。⚠️ slug 陷阱见下行 | 机械执行，附 sha256 回执 |
| 隔离 | `isolation="worktree"` | 需要隔离时用（有冷构建代价） |
| **讯飞星火（2026-11-06 实测：长文写作可用，但并发是硬门槛）** | `model="spark-x2.6"`（config 条目，直连 `maas-api.cn-huabei-1.xf-yun.com/v2`，262K 窗口）| **探针 27.4s / 2 次调用成跑**，write 落盘 + sha256 与本地重算逐位吻合；正章写作 30 分钟级、25～33 次工具调用；**`cwd` 指到工作区外（E 盘项目目录）后 `write`/`read_file` 的边界检查随 cwd 放开**——跨盘写盘可用，这是标书类"交付物不进仓库"任务的标准派工形态。⚠️ **并发上限实测会随会话长度收紧**：4 并发下短任务（探针、附图脚本、≤20 次调用切片）可全部成跑；**长会话（40+ 次调用、每轮全量重发 ~110K token）在 4 并发下照样 429**——实测 R1-B 跑到 33 次模型调用/3.85M token（cache read 95.3%）时 `rate_limit_error: request frequency limit exceeded`，**死在最后一步的自检与回执上，但文件改动已落盘且经复验有效**（3.85M token 白烧）。5 并发则连返工短任务都死（见 §9 额度纪律）。**操作口径**：长任务先拆片（每片 ≤20 次调用、目标产出 ≤1 个文件），并发压到 2～3；派工单必须写"没做完报 `CODER RESULT: PARTIAL`"，并让席位把**自检放在改动之间**而非最后集中做，避免死前未验证。返工一律新开会话＋精确返工单，别 resume 长会话。**副作用实测**：返工死在 2/4 项时，落盘部分是好的（数字修正生效）、未完成部分静默缺失，必须按返工单逐项 grep 复验磁盘，不能信"已发出" |

**⚠️ agnes slug 归一化陷阱（2026-11-06 实测，易反复踩）**：`spawn_subagent` 传入的 `model` 与 relay 实际收到的模型名**可能不一致**——网关侧存在归一化/改写，而报错里列出的可用清单是 relay 侧的声明面。两层不同步时，**清单里看得见的条目不代表可调**，读者极易误判成"清单里有、那就是我传错了"。实测三连（同一轮、同一任务、仅差 slug）：

- `model="agnes-2.5-flash"` ✅ **19.6s 成跑**，4 次工具调用，产出 sha256 与本地重算逐位吻合
- `model="DeepSeek-V4.1-Flash"`（不带 model 时的默认） ❌ **277s 后 429**，input 53K / output 110 / `numTurns=1`——并发池满，死在第一轮
- `model="agnes-3.0-flash"` ❌ **4.9s 404**，报错正文 `The model 'agnes-3.0-flash' does not exist`，但错误头 `Model:` 字段与清单里都**写着同一个名字**；本会话另有一次 `agnes-3.0-flash-222` 同样 404，报错正文却变成 `'agnes-3.0-flash'`——**传进去的和报出来的不是一个串**，是归一化而非拼写问题

**纪律**：
1. 派 agnes 前**先派 30 秒探针**（"读一个文件回 sha256 前 8 位"），成跑再派正式任务；不要靠清单推断可用性。
2. 404 报错里"清单包含该名字"**不是**反证——那是 relay 声明面，与网关归一化面不同步。
3. agnes-3.0 在 spawn 通道**截至 2026-11-06 不可达**，需要的走 `agnes-2.5-flash` 或换模型；跨天重测再定。


### 回执契约（2026-11-03，relay 改动实战教训）

**问题**：Router/Worker 分离能压住上下文（主会话不读一堆无关代码），但 Worker 误报「已完成」而实际没做时，Router 不读代码就发现不了。
**解法不是「那就自己读代码」**，而是换验证对象：**验证据，不验代码**。

**回执三要素（缺一即拒收，Router 可打回重做）**：

| # | 要素 | 反例（拒收） | 正例 |
|---|---|---|---|
| 1 | **可复现命令 + 原始输出** | 「测试全部通过」 | `pytest tests/test_x.py -v → 12 passed, 0 failed` |
| 2 | **改动摘要**（文件 + 行数 + 关键片段） | 「改好了」 | `db.py +45 行：_SCHEMA 加 7 列、新增 _migrate_columns` |
| 3 | **主动声明未验证项** | 只报成功项 | 「K6 未验证（需真实流量）；V8 基准含自动 flush，未达 spec」 |

**第 3 项最关键**：Worker 主动暴露的缺口，比任何审计都有价值。2026-11-03 relay 那轮，编码手主动报的 3 个缺口（影子 `api_key_label` 为空、`K6` 未测、未删失效 import）**全部是真问题**，而它自报「全部通过」的部分里有 1 条未达标。

**Router 三层验证**：

| 层 | 谁做 | 成本 | 适用 |
|---|---|---|---|
| 1 自证 | Worker（回执三要素） | 0（本来就该给） | 全部任务 |
| 2 抽验 | Router **重跑 2–3 条关键命令** | ~1–2K token，**不读实现** | 全部任务 |
| 3 独立验证 | 另派**只读**子代理，不信自述、重新验一遍 | 中 | 中高风险 |

**风险分级（决定 Router 要不要读到代码级）**：

| 风险 | 例子 | 验证强度 |
|---|---|---|
| 低 | 文档、注释、格式化 | 第 1 层 |
| 中 | 配置、非核心逻辑 | 第 1 + 2 层 |
| **高** | **生产服务、数据迁移、路由、鉴权** | **三层全上 + 影子环境 + Router 亲读关键 diff** |

**关键约束**：Router 第 2 层**只重跑命令、不读实现**——这样主会话上下文只装「结论 + 证据摘要」，不装代码，分离才有意义。高风险时亲读 diff 是有意的例外，不是纪律松弛。

**实测依据（2026-11-03 relay 观测层 + 会话键统一）**：该轮经历 4 轮 K3.1 审计 + 3 次编码手失败（AMD 池 429、qwen 空回复）。Router 抽验 4 条断言：3 条通过、1 条未达标（V8a 声称 89µs 达到 spec，实际未屏蔽自动 flush）。结论：**抽验能抓确定性错误（数据不对、服务没起），抓不住边界偏差——后者靠第 3 项（Worker 自述缺口）与第 3 层补齐**。



### 2026-10-22 资源盘点与角色重排（codely 付费池到期后）

**成本基准（用户口径，deepseek-flash = 1×）**：

| 别名 / 模型 | 实际模型 | 相对成本 | 备注 |
|---|---|---|---|
| `codely-flash` | deepseek-flash | **1×** | 与主模型同源，可放心用 |
| `codely-basic` / `codely-air` | DeepSeek-V4.1-Flash 1017 | 1× 级 | 别名池，免费 |
| `codely-core` | **glm-5.3** | **4×** | 质量更好但贵 4 倍，不要当默认 |
| `GLM-5.3-FLASHX` / `glm-5.3-flash` | GLM-5.3 轻量档 | **1×** | **与 deepseek-flash 同价**，审计首席可放心用（2026-10-22 用户口径） |
| `kimi-k3` | Kimi K3 | **10×** | 仅关键任务 |
| `a`agnes-2.5-flash`` / `a`agnes-3.0-flash`` | Agnes | **免费（限时）** | 512K 上下文、10 RPM。**2026-11-04 裁定：能力不足，退出兜底链与审计席**，仅限低风险短任务 |

**实测可用面**（2026-10-22 逐项探测）：

| 资源 | 状态 | 额度 / 限制 |
|---|---|---|
| `a`agnes-2.5-flash`` / `a`agnes-3.0-flash`` | ✓ 0.4s / 7.6s | **限时免费**；512K 窗口 / 65K 输出；免费档 10 RPM |
| codely 别名池 core/flash/basic/air | ✓ 1.7–2.5s | 免费（core 计费 4×） |
| codely 池 `GLM-5.3-FLASHX` | ✓ 3.4s | 账号池（39640）；**不能作为兜底目标** |
| ModelScope 魔搭 | ✓ 0.6–1.4s | 3 key × 约 250 魔粒/日 |
| jiuwei `jw/kimi-k3-1` | ✓ 8–13s（6/6 硬题） | 10 元，10× 成本 |
| intern `intern-s2` | ✓ 1.8s | 月额度，月初恢复 |
| 52duck / openrouter | ✓ 0.6 / 3.4s | 免费档 |
| Gemini `gs/*`（11 个） | ✓ 1–40s | 免费档，按日重置 |
| apigoto 付费档 | △ **每日有推广收益到账**（用户 2026-10-30 告知），额度按天恢复、**会波动**：2026-10-29 全天 `429 Credits不足（余额 0.1 不足 1 元）`，2026-10-30 16:45 实测同一通道 `deepseek-flash` 返回 **200 OK** | 用法：**派活前先打一发小请求验当日可用性**，不要把 apigoto 当稳定线路或兜底目标；欠费日仍会整批 429 |

**Agnes key 池实测（2026-10-22）**：

- 配置里 9 把 key：**5 把文本有效**（主号 / 新2 / 新3 / 新4 / 新5），4 把（图1–图4）是图像模型令牌，
  对文本模型返回 `401 无效的令牌`，**已按 F14 语义停用**（config 备份 `config.json.bak-agneskeys-*`）。
- 限流实测：同一把 key 5 秒内连打 12 次 → **12/12 成功**，说明 10 RPM 并非严格硬限（或按账号宽松计）。
- 规划口径：有效文本 key 5 把 × 10 RPM ≈ **50 RPM 池**；派子代理时**同模型并行不超过 5 个**
  （每个并行任务会钉住一把 key 的 RPM），批量任务串行。
- 图像模型（`agnes-image-*` / `agnes-video-*`）需要单独建渠道并用图1–图4 的 key，文本渠道不复用。

**Agnes 3.0 Flash 的 Thinking 模式（实测经 relay 透传可用）**：

```json
{"model": "a`agnes-3.0-flash`",
 "messages": [{"role": "user", "content": "..."}],
 "chat_template_kwargs": {"enable_thinking": true}}
```

- 实测：普通调用 7.6s；开 Thinking 后 33.5s 并返回 `reasoning_content`（104 字符）。
- 适用：复杂调试、重构、多步骤规划、智能体工作流；常规编码不必开（免费档 10 RPM，开了更慢）。
- 限制：qidicode 的模型条目**没有透传自定义参数的字段**，Thinking 只在脚本/headless/自建调用里可用。

- **上下文口径**：免费档 `agnes-2.5-flash` / `agnes-3.0-flash` 均为 **512K**（输出 65K）；
  **1M 只属于付费 pro 档**（`agnes-2.5-pro` / `agnes-2.5-pro-beta`，¥3/M 输入、¥6/M 输出）。
  qidicode 配置里的 context_window 已按 512K（524288）修正。

**Agnes 媒体能力与 Unisound 渠道（2026-10-22 实测）**：

- **Key 池**：10 把中 **8 把有效**（主号 / 新2–新5 / 图1–图3）；`图4` 粘贴后仍 401，需重取。
  key 是**通用**的（同一把既能调文本也能调图像），"图N" 只是命名习惯。
- **图像**：用 `agnes-image-2.1-flash` / `agnes-image-2.5-flash`（**限时免费**，1K–4K 全 ¥0）；
  `agnes-image-2.0-flash` 在本账号**未开通**（所有 key 都返回 404 model_not_found，勿再试）。
  - 端点：`POST https://api.agnes-ai.cn/v1/images/generations`
  - 必填 `model` / `prompt` / `size`（如 `1024x1024`）；`response_format` 必须放在 `extra_body` 内
  - 返回 `data[0].url`（COS 地址），出图实测 < 20s
- **视频**：`agnes-video-2.5-flash`（**限时免费**，720P）
  - 创建：`POST /v1/videos`，必填 `model` / `prompt` / `mode`（text|keyframe|reference）/ `size="720P"`，`seconds` 取 "4"–"12"
  - 轮询：`GET /agnesapi?video_id=<id>&model_name=agnes-video-2.5-flash`，完成后取顶层 `url`
  - 实测：任务创建成功但免费档**排队严重**（150s 仍 pending），端点偶发 **503**——高负载时段不可依赖
- **relay 不支持媒体**：`routes/` 下没有 `/v1/images/generations`、`/v1/videos` 路由，图像/视频只能
  **直连 Agnes**（脚本或自建服务）；要统一入口需给 relay 加透传路由（未做）。
- **Unisound（讯飞）渠道**：`https://maas-api.unisound.com/v1`，key 标签 `U2`。
  `/v1/models` 列 29 个模型，但**该 key 只有 `u2-flash` 有权限**（glm-5.3 / kimi-k3 / deepseek-v4.1-flash
  等一律 404 model_not_found）；已在 relay 里把模型清单收敛为 `u2-flash` 一个。

**Agnes 编程基准（6 题 HumanEval 风格，真实执行判分，2026-10-22）**：

| 配置 | 得分 | 单题耗时 | 结论 |
|---|---|---|---|
| `agnes-2.5-flash`（不思考） | **9/10**（10 题复测；6 题小样本 5/6） | **0.9–7.8s** | 简单/常规编码首选，最快 |
| `agnes-3.0-flash`（不思考） | **9/10**（6 题小样本 6/6） | 1.4–5.4s | 与 2.5 同分，质量相当 |
| `agnes-3.0-flash` + Thinking | 7/10 | 13–33s | **3 题撞 1200 token 上限被截断**；简单任务不要开 |

纪律：**简单任务不开 Thinking**（更慢且更易截断）；Thinking 只用于规划/调试，且 `max_tokens` 要给到 1500+。

**子代理技能可见性（2026-10-22 最终方案，已实测闭环）**：

三层限制与对应解法：
1. **列表面**：子代理只拿 Essential 投影（`DEFAULT_ESSENTIAL_SKILLS`，编译在二进制里）。
   → 已把 `agnes-ai-models` 加入 `essential.rs` 默认名单（下次构建生效）；
   → 免构建覆盖：`config.toml` 的 `[skills].essential_allow`（**替换语义，必须列全**，现 30 项），
     实测子代理清单从 29 → 30 且含 agnes。
2. **正文可读性**：`skill()` 读 `C:\Users\ASUS\.qidi\skills\...` 会被工作区边界拒绝
   （`file_system.rs:97`，fail-closed，无白名单接口）。
   → 技能改放**工作区内** `G:\qidicode\.qidi-skills\agnes-ai-models\`，并配置
     `[paths] extra_skill_dirs = ["G:\\qidicode\\.qidi-skills"]`；
     实测子代理 `skill("agnes-ai-models")` **加载成功并读到正文**。
3. **公开仓库卫生**：第三方技能内容不进货仓。
   → `.qidi-skills/` 已加入 `.gitignore`；此前误提交的 `docs/agnes-models/` 已撤回（`e7509bce`）。

注意：`[skills].mode = "essential"` 只收敛**主会话的清单投影**（400+ → 30），
不限制 `skill()` 按名读盘（工具层仍可加载任意已安装技能）。

**Agnes 接入速查（官方 skill 口径）**：图像 `agnes-image-2.5-flash`（2.1 亦可），
`size` 用 **`1K`/`2K`/`3K`/`4K` 档位 + `extra_body.ratio`**（2026-10-22 实测：1K+1:1=1024²，2K+1:1=2048²，2K+16:9=2624×1472，各 7–11s；旧像素写法会被吸附——`1024x768` 实际出 1152×864），`response_format` 放 `extra_body`；
视频 `mode` ∈ {text,keyframe,reference}，**Flash 仅 720P**（基座 720P–2K，支持 reference 视频）；
官方 401 = **provider key 失效**（与我们媒体路由的 `provider_auth_failed` 归一化一致）。

**角色映射（2026-10-22 起）**：

- **编码手**：`qwen3.8-flash-next-ms-222`（默认，1.8s 稳定）→ `amd-deepseek-v41-flash-222`（真 V4.1，并发易满需重试）→ `codely-flash`（1×）
- **审计首席**：`GLM-5.3-FLASHX`（1× 级，直选）｜**巡查**：`Qwen/Qwen3.8-Flash-Next`（免费且质量可接受）｜**第二席**：`jw/kimi-k3-1`（10×，派前探活）
- **长文/研究/多模态**：`gs/gemini-3.5-flash`（免费档）
- **relay 兜底链（2026-11-04 起）**：`deepseek-flash` → **`amd/DeepSeek-V4.1-Flash`（真 V4.1，禁用 V4 顶替）** → `gs/gemini-3.5-flash` → 同族外部通道。**agnes 已全链移除**。

**纪律（2026-11-04 修订）**：**质量优先于成本**——免费额度（Gemini 日配额、魔粒 750/日、jiuwei 10 元）优先用于高价值任务，但**前提是该模型能胜任**；`codely-core`（4×）与 `kimi-k3`（10×）只在确有必要时用。**不得因"免费"把能力不足的模型放进兜底链或审计席**（agnes 系即因此退出，见本节顶部裁定）。

**AMD 池实测特性（2026-11-04）**：
- **并发上限 32**，满了返回 `429 concurrency limit (32)`，需重试
- **偶发坏响应**：`amd/GLM-5.3-Flash` 曾返回字面量字符串 `'None'`
- **V4.1 与 V4 是独立条目**：`amd/DeepSeek-V4.1-Flash` → served `self-dploy/DeepSeek-V4.1-Flash`；`amd/DeepSeek-V4-Flash` → served `self-dploy/DeepSeek-V4-Flash`。**不得互相顶替**。


### 笔记本侧 AI 工具调用双路径（2026-10-20 用户裁定：**默认走本机**，两条路都留）

| 路径 | 用法 | 定位 |
|---|---|---|
| **① ai-bridge 本机链（默认）** | `ai-bridge__dispatch(tools=["qoder", "opencode-flash", "codely"])`（hub 9800，本机执行，autoFallback 自动接力） | **默认**。qoder=Qoder 订阅全家桶（DeepSeek V4 Pro/Qwen3.8 Max/GLM-5.3/Kimi K3/M3.1）；opencode-flash=deepseek-v4.1-flash 快档；codely=兜底。零 LAN 跳转、失败自动降级、2026-10-20 实测 3/3 通 |
| ② 台式机 relay 条目（备用） | config.toml 的 `qoder-*` 三条（经 192.168.1.222:8765 → 台式机 qoder2api-hub 8790） | 备用。仅在本机链整链失败或需台式机侧特有通道时用；受台式机开机/负载/SMB 状态制约（历史痛点：两台同时调用慢且易失败） |

**纪律**：派子代理/任务分发**默认走 ①**；仅 ① 整链失败（qoder/opencode-flash/codely 全挂）才降 ②。
**注意**：qodercli（网页版 CLI）与 Qoder 桌面 IDE 是**两个应用、登录态独立**——本机链的 qoder 工具依赖 qodercli 已登录（2026-10-20 已登，若报 Not logged in 则重新 `qodercli /login`）。
铁律：指挥官不写码（写规格/审计/质检/提交）；编码手与子代理**禁止 commit**；每项修复必须有对应测试；**所有代码改动提交前必须用 `code-review` 技能做严格质量审查（模型可主动调用，重点查“只修表面/不修根源/结构变烂”；2026-10-21 用户指令）**；审计规格须按 **audit-rubrics 技能**执行（先自由审查、后对照清单，适用条目注入 ≤5，报告落文档私有库 `G:\qidiwork-docs-local\审计评审\`，见 §3），返工闭环后教训合入 `docs/audit-rubrics/RUBRICS.md`。

**子代理失败回报契约（2026-10-20 修复，B1）**：`insert_pending` 之后的失败**必须**走 `handle_request.rs::fail_post_pending`（`PendingGuard::set_error` + `send_failure`），不得只调 `send_failure`——只调它时后台调用方（oneshot 接收端早已丢弃）只能看到 `PendingGuard::drop` 的泛化兜底 `"Subagent failed during initialization"`，真实原因（resume 仍在运行/未找到/身份冲突、cwd 非法、源模型缺失、resume 拷贝中止）全丢。失败记录进 `completed` 快照 + **恰好 1 条** completion summary；**条数由 `surface_completion` 决定，`set_error` 只保证消息保真**（勿再把"防重复呈现"记在 `set_error` 账上）。回归：`post_pending_*_records_reason_{foreground,background}` 6 例（`tests/mod.rs`）。另：`is_valid_resume_id` 的哨兵容忍（只排除 `""`/`null`/`none`/`undefined`/空白）是**设计**，非标准 id 走 not-found 分支属受支持行为，**不要**改成显式报错。

**spawn 路由实测注意（2026-10-11 深挖）**：
- spawn 子代理的模型调用**与本机 config.toml / auth.json 解耦**（走平台内置目录+独立凭据，细节未全还原）：同模型手动直连 200 而 spawn 可能 401/503（实测：kimi-k2.6 手动 200 / spawn 503 `no usable credential for provider 'intern'`；kimi-k2.7-code 手动 200 / spawn 401 `Invalid token` from api.openai-next.com）——**派活前先 spawn 小任务验连通，勿以手动直连结果为准**
- **spawn_subagent 的 `model` 参数序列化 bug（2026-10-15 实测 10+ 连败）**：`model` 值的引号被序列化层稳定吞掉（`"model": KIMI-K3-222` 裸 token → Invalid JSON，改参数顺序/转义/换 slug 全无效；**不带 model 继承父模型可正常 spawn**）。**〔2026-11-05 用户裁定：此通道停用〕** qidi CLI headless——`qidi.exe --prompt-file <任务书> -m "<模型>" --permission-mode ... --cwd ... --output-format plain`（不经过 spawn_subagent 工具、直启无人值守 CLI 会话的派工通道；同走云端中转，实测 KIMI-K3-222 审计 170s 成跑；编码手派工用 `--permission-mode bypassPermissions`+相应工具面）。**B5 门坑**：`bypassPermissions`（=yolo）无 OS 沙箱时 CLI 拒启——解法按安全等级选：`--yolo-tools <逗号白名单>`（收窄自动批准面，推荐）或 `--ack-no-sandbox`（全放行，慎用）或 `--sandbox <profile>`；**2026-10-19 补实测：本机 config.toml `[ui] permission_mode="always-approve"` 即触发 B5 门——headless 默认跑法必挂（0.5s 拒启），任何 headless 任务书都须带 `--yolo-tools` 收窄**；另注意 PowerShell `>` 重定向默认写 UTF-16，报告落盘后须转 UTF8 再读。~~指针式短 prompt 可降低序列化风险~~（**勘误 2026-10-16 三测：短报文不豁免、值加尾随空格强制引号也不豁免——与报文大小无关；slug 选择性实存（同会话 DeepSeek-V4.1-Flash-222 spawn 正常成跑）。再勘误（用户口径）：故障为**间歇性非确定性**——另会话 GLM-5.3-FLASH-222 第三次重试成功；机制=参数 JSON 由会话模型逐 token 采样生成（无 schema 约束解码），丢引号是概率事件，畸形率按（会话模型×slug）分布（KIMI-K3-222 极高、DeepSeek ≈0）；产品的错误回带闭环（原始参数+列号塞回上下文）使重试自带 in-context 修正机会——**重试本身是有效应急绕法**，根治=宽容解析层（2026-10-16 落地，见当日 commit）**）
  **⚠ 2026-11-05 用户裁定（生产纪律变更）**：headless CLI 通道**停用**——派工一律走 `spawn_subagent` 子代理；子代理渠道故障（429/序列化）时只重试或等窗口，**不得**改道 headless CLI。原因：双通道并存使凭证/额度/审计面分裂，子代理通道是可观测（会话 `current_model_id` 可验）的唯一通道。
- **派发任务的会话卫生（2026-10-20）**：headless（`qidi -p/--prompt-file`，initialize `startupHints.nonInteractive=true`）新建会话自动写 `session_kind=subagent_headless`——**历史选择器默认不展示、搜索仍可见、凭 session id 可 `--resume`**（`Summary::is_hidden`，与子代理子会话同档）；`-c`/裸 `--resume` 也会跳过它们。显式控制（**仅 headless 路径**）：`--session-kind subagent` / 环境变量 `QIDI_SESSION_KIND=subagent`；`--session-kind user` 保留在历史。**交互式 TUI 尚未透传该标记**——派发任务统一走 headless，勿依赖交互式建会话隐藏。**历史里已存在的派发任务一次性回溯隐藏**：先 `qidi sessions hide --headless --dry-run` 看清单，确认后去掉 `--dry-run`（只匹配「无 session_kind + `system_prompt.txt` 含 "an autonomous agent that completes software engineering tasks"」的会话，用户自己的交互会话不动；跨工作区加 `--all-workspaces`）。
- **2026-10-17 标书编写实测补记**：①DeepSeek-V4.1-Flash-222 走 luyou 池当日 401（upstream returned 401 / no account could serve it）6 连败，不带 model 参数（继承父模型）可正常 spawn；②**父模型 step-5-preview 对大输出必截断**（max_tokens_truncation）——凡要求子代理重写整章/整文件的任务 100% 失败，必须改小步模式（逐节 search_replace、单次输出≤600字），并防跑偏（有个例转去 web 浏览需 kill）；③**并行写章的跨章口径冲突是最大质量风险**（两章各自自洽但互相矛盾：工种人数/工期窗口/曲线峰值），指挥官合并后必须做全案数据对账；④50 页硬限制的容积手段：表格 9.5 磅+12 磅行距、去 cantSplit、标题单倍行距、封面目录合一（本次 76→53 页）

  - **DeepSeek 401 备用通道（2026-10-17 下午实测）**：luyou 池 401 时 deepseek-v4-1-flash-260910 同样 401；可用位为 deepseek-flash（中间一段 2026-10-31 卫生审计判定 GBK 乱码损毁不可读；通道细节见 docs/ops/deepseek-flash-evolution.md）（200 通过）与 deepseek-flash（200 通过）；config 中 model 字段应写 deepseek/deepseek-v4.1-flash。
- luyou/codely 池为**每日共享额度制**（用户口径）：429 = 当日配额被共享用户挤占/用尽，波动型限流（同分钟内小请求与大请求成败可并存），等窗口或次日
- **2026-10-19 模型可用性实测快照（headless CLI 通道、串行、单实例）**：GLM-5.3-222（9.2s）/ KIMI-K3-222（9.6s，**当日稍后 429 并退役，勿再用**）/ kimi-k2.7-code-highspeed-222（10.7s）/ step-5-preview-222（10.5s，⚠️订阅明日到期）**可用**。**当晚追况**：luyou 中转 GLM 家族全族 401（"no account could serve it"，GLM-5.3/GLM-5.3-Flash/intern-glm-5.3 均中招，账号池波动，非我方问题）；**claude-haiku-5-5（apigoto 通道 `claude-haiku-5-5-ago-222`）顶替审计/第二席**（用户指定，深测判真）；**qwen3.8-flash 上魔塔**（config 条目 `qwen3.8-flash-ms-222`=ModelScope `Qwen/Qwen3.8-Flash-Next`，PONG 10s）；deepseek-flash-222 **池级 429**（串行+退避 30s 仍限=当日配额耗尽，非瞬时并发；**下午经用户铺设 apigoto 路由 `deepseek-flash-ago-222` 恢复，spawn 路径不认 config 条目须走 headless**）；claude-sonnet-4-6-222 上游 401（luyou 无账号可服务）、gpt-5.5-222 上游 404（apigoto 不支持，本地 catalog stale）。**编排教训（今日实测）：并行派发 3 个同模型子代理瞬间击穿 tpm/rps 全灭（单会话 77K tokens）——同模型派工必须串行，严禁并行挖吞吐；429 均 ~10s 快速返回（池级拒答非挂起）**
- luyou→kimi-k3 流的 `finish_reason:""` 空串坑已修（commit `b333b253`：`empty_finish_reason_as_none` 双路径归一化+5 回归测试）——**旧 qidi.exe 进程 spawn K3 必炸**（unknown variant ''），换新版 exe 后消除
- **Kimi 系唯一在位线 = `kimi-k2.7-code-highspeed-222`**（apigoto 直连带独立 key；spawn 与 headless 双通道今日实测均可用，编码手/审计第二席两职均可担）——**KIMI-K3-222 已于 2026-10-19 退役（用户决定，当日 429 后未恢复），任何任务书/编排不得再派**；其历史坑（`finish_reason:""` 空串需新版 exe）随退役归档
- **2026-10-31 席位实测勘误（上方「唯一在位线」行已过时；b333b253 修复行为历史事实不受影响）**：k2.7 三通道全灭——apigoto `kimi-k2.7-code-highspeed-222` 429 Credits不足（额度按天波动，当日重试无意义）；jiuwei 全系 403（`jw/kimi-k2.7`/`k2.6`/`k2.8-preview`/`kimi-k3-1` 均未部署或拒服务）；luyou `kimi-k2.7-code` 404（chat 端点拒认；报错附带的可用模型清单里含同名条目——清单可见而不可调）。GLM 当日仅实测 `glm-5.3-flashx-222` 401（no account；10-19 全族同款文案，"族灭"系机制推断、未经逐员复测）；魔搭 StepFun 系（`step-5-preview-ms-222`/`step-3.7-flash-ms-222`）400；zen `step-5-preview-free` "Model is unavailable"。当日实测可用：`qwen3.8-flash-next-ms-222`、`agnes-2.5-flash`、`qwen3.5-397b-ms-222`、`glm-5.2-ms-222`（均 PONG；agnes-3.0 当日未复测，沿 10-22 口径）；**强审计新在位线 = ai-bridge hub 的 `workbuddy` 工具**——tools.json 显示其 command 即 `codebuddy -p`（腾讯 CodeBuddy CLI `@tencent-ai/codebuddy-code@2.177.1`），默认模型 **step-5-preview 官方接入（1M 窗口，`.codebuddy/models.json`）**，实测 71.8s/489.6s 两轮审计可用且不造假（找不到任务书时如实报告）。**派发要点**：dispatch 必须传 `workspace`（缺省时 hub 建空临时目录跑，材料全不可见）；hub `async_tasks.result` 截断 2000 字符，**全文从 CodeBuddy 本地转录取**（`C:\Users\ASUS\.codebuddy\projects\<cwd编码>\*.jsonl` 最后一条 assistant output_text 块）；workbuddy 超时 600s（tools.json）。config.toml 另有 "K2.7 Coding (via ai-bridge)" /v1 代理条目未测。
- **headless 路由与"429=x.ai"假象实测（2026-10-16 深挖+两次勘误，RUST_LOG=debug 探针铁证）**：
  - **chat 路由遵守 config.toml `[model.*]`**——探针实测 `-m kimi-k3-sn-222` 实打实 POST `https://token.sensenova.cn/v1/chat/completions`（config.rs:3234 debug 行 base_url/has_api_key 可证）；早版"登录态平台旁路"结论**错误已勘误**（config.rs:4116 兜底仅对目录条目缺 base_url 时生效）
  - **"x.ai 配额"假象根源=自家 429 文案模板**：任何上游 429 经 `RATE_LIMITED_ERROR_CODE(-32003)` 契约抑制真实详情后显示硬编码 `RATE_LIMITED_USER_MESSAGE_API_KEY`（cf-shell/src/sampling/error.rs:27，grok 遗产，自称 "team's API rate limit...docs.x.ai"）——**sensenova 的 tpm/rpm 限流、luyou 池日配额尽都被渲染成"x.ai 配额耗尽"**；历史会话一切"x.ai 配额"定性须按此重解读（文案中性化+默认端点修复 2026-10-16 当日落地）
  - **真实配额事件（均非 x.ai）**：luyou/CodeLy 池 kimi 线日配额尽（K3#1 有输出后死、K3#2 一响应即死=波动型）；sensenova 直连线受账号自身 tpm/rpm 滑动窗限流，且大 prompt 触发 400 invalid_request（K3-sn 审计任务书被拒——该线暂不宜跑长审计）
  - **rebrand 漏网默认端点**：`CLI_CHAT_PROXY_BASE_URL_DEFAULT="https://cli-chat-proxy.grok.com/v1"`（config.rs:46）与 `XAI_API_BASE_URL_DEFAULT="https://api.x.ai/v1"`（config.rs:48）——无覆盖时启动期 aux（models fetch 等）真打 grok.com（缓存 origin mismatch 行铁证），非致命但方向错误；已改 `https://api.qidiai.ltd/v1`
  - **rebrand 漏网清算（2026-10-19 批次3）**：L1.5 清单**大部分已清**——`cf-env` cli_chat_proxy/asset_server（`cf-env/src/lib.rs:16` 区块）、`cf-workspace/src/handle.rs` fallback、`ASSET_SERVER_URL_DEFAULT`、billing UPSELL 全套（含 FREE_USAGE 文案）、`MANAGED_SECTION_CONNECTORS_URL`、app.rs 文案、B5 前缀 "grok:"、console.x.ai、install 脚本代理 URL、mcp_doctor、share/relay URL——全部改到 qidi 域。**`QIDI_COM_METHOD_ID` 已按迁移容忍改造**：新值 `qidi.com`（待用户最终确认）只写不读旧，`LEGACY_QIDI_COM_METHOD_ID="grok.com"` 只读不写新，`from_id` 双认+`is_qidi_com_method_id()` helper+钉常量防漂移测试（存量会话/老 peer 不掉线）。**WS relay 已切（2026-10-19 深挖后）**：`wss://ba.qidiai.ltd/ws` 是用户实测在跑的**手机遥控中继**（`agent headless` 模式，Bearer secret+JSON-RPC/ACP，配 ws://192.168.1.222:2419 局域网直连；握手/鉴权/协议全实证）——`cf-env` relay_ws_url+ws_origin 默认值已切到 ba，CLI flag 去 grok 化（`--qidi-ws-url/origin` 主名+`--grok-ws-*` visible alias），leader 派生与文档同步切主名。**仍留 grok 上游的**：gateway `/ws/gw/`（ba 实测 404、无 qidi 部署，待运营方部署后同方式切）、`leader/server.rs` `PROD_COMPUTER_HUB_URL`、`workspace_server.rs` computer-hub 默认值、`remote/client.rs` `QIDI_CODE_BACKEND_URL=code.grok.com`、`remote/chat_models_client.rs`——另一条后端链，需真实值后替换。**猜措值状态（2026-10-19 用户确认）**：`https://assets.qidiai.ltd` 与 `https://qidiai.ltd/superqidi` **已确认可用**（用户将注册 qidiai.ltd 域名，代码值已就位无需改）；auth 新 ID = **`qidiai.ltd`**（2026-10-19 用户确认 qidiai.ltd 为其域名后改定；legacy `grok.com` 仍双认，存量会话不掉线）

### 2026-11-05 编码手通道与子代理会话实测（新会话必读）

- **子代理自我报告的模型身份不可信**：deepseek 探针自称 `qwen3.8-flash-next-ms-222`（纯属臆造）。验席位唯一可靠口径 = 会话目录 `summary.json` 的 `current_model_id`（本会话两个魔搭 slug 均以此实证落地）。
- **spawn `model` 参数序列化 bug 的绕法**：fresh spawn 连续失败时（畸形 JSON/EOF）可试 `resume_from` 续跑既有同模型会话（resume 不携带 model 参数、继承会话模型）——对 deepseek 实测有效；**但对 qwen 无效**：qwen 的序列化错误也发生在会话模型自身的工具调用生成上，resume 后 turn 1 即复发（2026-11-05 实测 fresh 5 连败 + resume 1 连败）。结论：resume 只绕得开 spawn 层，绕不开会话模型层的畸形输出。
- **重派前必须确认旧会话真死**：`get_command_or_subagent_output` 报「task not found」**不等于**会话已退出——2026-11-05 实测：spawn 返回的 taskId 有几分钟不在注册表、会话却在后台跑（14 分钟/37 次调用），据此判断「静默失败」而重派，结果两个编码手**并发编辑同一文件**，产出腐烂行（`dcmread(fp entertaining=None)`）。正确做法：重派前查会话目录（`~/.qidi/sessions/<ws>/` 按 mtime 排序找新目录 + 读 `summary.json` 的 `current_model_id`）确证旧会话已终止；同文件派工原则上串行。
- **2026-11-05 当日通道状态**：`glm-5.3-flashx-222` 503 `no available upstream account` 两次（审计席不可用，以 step-5-preview-222 顶替）；`qwen3.8-flash-next-ms-222` spawn 序列化错误 5 连败（上午首派成功过，下午系统性坏）；`deepseek-v4-1-flash-1017-ms-222`（luyou→amd 池）429 波动——长会话（>5 分钟）易被切断，**resume 可续命**（实测续跑 30 分钟又断，半成品保留在树），池饱和时 fresh spawn 也会 2 分钟内死。跨天必须重测，勿以当日状态推明天。
- **pre-commit 钩子 MSYS 路径 bug（2026-11-05 修复））**：钩子 wrapper 用 bash `pwd` 得 `/c/...` 路径直传 `powershell -File`，PS 不认 ⇒ 一切提交 fail-closed（exit 127）。已改 cygpath -w 转换（备份 `pre-commit.bak-20261105-pathconv`）。若提交莫名被钩子拦且报 "-File 缺少参数"，先查此处。

### 派工额度纪律（2026-11-05 实测 ≈15–18M token/午间后的裁定，用户确认）

**实测账**：单日乐团派工（2 编码手 + 2 审计席 + 返工）约 15–18M token，其中 ≈9.5M 纯损耗于基础设施死亡（deepseek AMD 池 429 七连败 × 死前全额计费、qwen 序列化六连败）。烧得快四机制：① 会话上下文每轮全量重发（4M token 会话 = 58 轮 × 7 万/轮，cache read 94–96% 只省计算不省额度）；② 大文件整读（server.py 3695 行 ≈4 万 token/次，读一次永久驻留）；③ 全量 pytest 输出反复进上下文；④ 长会话被 429 切断 = 死前 2M 全额烧掉 + resume 再重载。

**纪律（写进每份派工单）**：
1. 输出纪律：命令输出超 40 行只 `tail -20`；pip/venv 输出重定向日志再 grep；全量 pytest 每轮最多贴一次 `tail -5`；**大文件只许 `sed -n 'a,bp'` 行范围，禁止整读 server.py/run_all.py 级文件**；
2. 切片：单次派工 ≤20 次工具调用，超了拆两次——长会话是 429 死亡与额度双损的来源；
3. 编码手只跑靶向测试；**全量套件由指挥官收尾跑**（指挥官在 step-5 池，不烧魔搭额度）；
4. 编码手每 ~15 次工具调用落一次进度笔记（文件），429 死后下一会话从笔记续，不重读盘；
5. 审计席提示词给精确行域与证据包，不让漫游读全仓；
6. 重试前先评估池窗口（死会话不退款，连败 3 次即停手上报，不盲烧）。
7. **qwen 通道两次长任务均因工具调用序列化截断中断；暂停派发长任务，仅使用短切片，失败一次不得原样重试。**（2026-11-06 实测：两次中断分别发生在 884s/7 次调用与 6428s/104 次调用，症状同为 `serialization error: EOF while parsing a string`；第二次烧掉约 1088 万 token。两次样本只证明风险存在，**不得据此推出硬阈值**——不写"N 次必死"这类数字。）

## 10. Git 提交与推送（生产纪律）

| 项 | 约定 |
|---|---|
| 远程 | `origin`（github）、`gitee`、`upstream`（**SMB 共享基线** `\\192.168.1.222\程序开发\grok-build-upstream`，2026-10-05 起；原本地路径 `C:\Users\ASUS\grok-build` 已不存在）。⚠️ **2026-10-17 API 实测：origin 与 gitee 均为 PUBLIC（用户确认软件对外公开即为此状态）**——文档私有库是另一个仓库 `github.com/qidiai/qidiwork-docs`（Private），勿混 |
| GitHub 网络分流 | **origin 推送走首尔 SSH 隧道**（2026-10-14 起）：git 已配域名级代理 `http.https://github.com.proxy = socks5://127.0.0.1:1080`——**仅 github.com 走首尔出口，gitee 等其他全部原网络直连**。隧道=`C:\qidi-proxy\seoul_socks5.py`（SSH 动态转发→首尔 VPS，源自 `\\192.168.1.222\程序开发\clash` 归档），**计划任务 `QidiSeoulProxy` 常驻**（登录自启+无执行时限；勿用 shell Start-Process 拉起——Job Object 会杀）。SOCKS5 1080 / PAC 1081。⚠️ **2026-10-19 实测：首尔代理当日两次掉线**（port 1080 TCP 不通→origin 推送失败）——**修复法：`Start-ScheduledTask -TaskName "QidiSeoulProxy"`**（计划任务本身 Ready，拉起后端口即恢复；进程跑在任务独立会话，本 shell 的 Get-Process 看不到但端口可验）；另注意：**并行会话会在同一分支落 commit**（今日实测到他人 commit a1c81e2f/e1adc824）——推送前 `git log` 核对，**勿 revert 他人提交** |
| 默认推送 | **双推 `origin` + `gitee`（仅限代码）**；worktree 分支用 `git push <remote> feat/xxx:main` 直推 main。**文档永不进本仓库双推面**（§3） |
| 可见性闸门（2026-10-17 事故后新增） | 每次会话首次推送前、以及任何远程配置变更后，跑一次 `curl.exe -s https://api.github.com/repos/qidiai/qidicode` 与 gitee 对应 API，确认可见性与预期一致（公开是预期状态；**若返回 private 或仓库消失，停止推送并报告**）。文档类内容一律推私有库，推完 `gh repo view qidiai/qidiwork-docs --json visibility` 验证 PRIVATE |
| 提交权 | 编码手/子代理禁止 commit；指挥官质检通过后统一提交 |
| 提交信息 | `<类型>: <摘要>` + 正文列要点（orchestra 战报格式，见 git log） |
| 密钥扫描 | ✅ **pre-commit 钩子已生效**（2026-09-30 实测：`git config core.hooksPath` 指向 `pre-commit-secret-check` 技能的 `scripts/hooks` 目录，提交时自动扫描，实测输出 `[Pre-commit] No secrets detected`）。⚠️ 注意 hooksPath 生效后 `.git/hooks/` 整体失效（含原 post-commit Qoder tracker）。敏感提交前仍建议手动复跑 `secret-scan` 技能兜底。**2026-10-27 修复：旧版对非 ASCII（中文）路径静默漏扫**——`git diff --cached --name-only` 输出八进制转义引号路径，回传后 git 报 `fatal: Invalid path '/346'`、diff 为空即 `continue`，钩子却仍报"干净"。新实现：`-z` 取原始字节自解码 UTF-8 + 路径直传 git（`git diff` **不支持** `--pathspec-from-file`，实测 exit 129，勿搬 add/commit/rm 的写法）+ **fail-closed**（git 失败或 diff 无该文件 `diff --git` 头 → 记"未扫描"并退出 1）。6 例回归 + 端到端真实提交实测通过；改前脚本备份 `%USERPROFILE%\.qidi\skills-backup\pre-commit.ps1.bak-20261027-100644`。另：hooks 目录内还有 4 个 Git LFS 钩子（`git lfs install` 写进全局 hooksPath 的副作用），git-lfs 3.7.1 在位，pre-push 正常，勿误删 |

## 11. 环境硬约束（本机实测，新会话必读）

1. ~~**本机无 `rg`**；内置 grep 工具在本环境 **100% 返空**~~ → **2026-11-03 已修复**：`rg.exe` 装进 `%USERPROFILE%\.cargo\bin`（该目录在启动期 PATH 内，免重启），内置 grep **实测可用**（搜已跟踪文件 15 行、未跟踪文件 1 行，见 §13）。`git grep` 不再是唯一选择，但注意它**只搜已跟踪文件**——历史上多次误判（"某处没调用"）都源于此盲区，现在用内置 grep 可避免。根因归档：`cf-tools/build.rs` 在 `target_os == "windows"` 时**主动跳过捆绑**并注明 "Users install ripgrep separately"，`grep/ripgrep.rs:169` 运行时回落 PATH 裸名 `rg`。
2. **PowerShell 不支持 `&&`**（用 `;`）；控制台 GBK 中文乱码 → `Get-Content -Encoding UTF8`。⚠️ **2026-11-03 起工具层 shell 已切换为 Git Bash**（`QIDI_SHELL=bash`，见 §13.2）——工具调用里跑的是 **bash 语法**（`&&`/管道/循环可用），不再是 PowerShell。仅当显式 `QIDI_SHELL=powershell` 时才用本条的 PS 规则。
3. **禁止递归扫描**：`target/`、`mem-log/`、`tmp_relay/`、`9.22方案/scripts`、`C:\Users\ASUS\.qidi\sessions\`（1.9 万文件）——都会卡死。**会话压缩阈值实测（2026-10-20）**：默认 **85%**（`cf-shell/src/util/config/resolve/compaction.rs:2` `DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT`），优先级 env `QIDI_AUTO_COMPACT_THRESHOLD_PERCENT` > 用户 config `[model.<id>].auto_compact_threshold_percent` / `[session]` > 服务端下发 > 默认；**1M 窗口模型要到 ~85 万 token 才触发压缩**——大窗口下"一天不压缩"属预期（实测 973K 会话确实在越阈后自动压缩）；嫌晚可设 env=60 提前触发；`[skills].subagent_denied_skills` 是**显式替换**非合并（写配置=整体取代默认集）（按需小范围扫可以，全量递归必卡）；**会话归档用 junction 模式**（2026-10-20 首用）：7 天未活动的会话 `Move-Item` 到 `E:\qidi-sessions-archive\<项目>\` + 原位 `mklink /J` 回填——C 盘字节真释放且选择器/`/resume` 无感；归档包带 README+catalog（convention 见 `G:\qidi-sessions-archive\2026-09-18\`）；反向=删 junction（`rmdir` 纯联接勿加 /s）+ move 回
4. `Format-Table` 输出有缓冲错位——重要判断以具体值/行号为准，勿凭表格位置
5. `read_file` 只能读 workspace 内文件（C 盘日志用终端 `-Encoding UTF8` 读）
6. 机器上有 25+ 常驻 python/node 进程（用户其它会话的活）——**绝不擅自杀进程**
7. `G:\quant-platform\` 是 G 盘根的**独立项目**（另一会话在用）：勿动其文件、勿杀其进程；本仓库 target 下**没有**它的构建产物
8. 后台任务输出常延迟/丢失——**以日志文件为准**：运维日志落点 `G:\qidi-clean.log`、`G:\qidi-release-build*.log`；exe 备份落点 `G:\qidi-exe-backup\`
9. **GPU 服务已不自启**（2026-09-30 起）：HunyuanOCR(`llama-server`@8899，~3.3GB 显存) 与 ComfyUI(@8188) 的开机 vbs、30 分钟保活计划任务（`qidicode-hyocr-keepalive` / `qidicode-comfyui-keepalive`）已全部禁用。**跑 OCR 类技能（pdf-to-word-ocr / seal-extractor / bid 文件解析）或出图前先确认端口在线**，离线则手动拉起（幂等可重复跑）：OCR → `powershell -File C:\hyocr\start_hyocr_cuda.ps1`；出图 → `powershell -File F:\AI\ComfyUI\start_comfyui.ps1`。OCR 用完跑 `C:\hyocr\stop_hyocr.ps1` 释放显存（脚本已修编码 bug，可用）
10. **远控唯一入口 = 自建 RustDesk**（2026-10-14 起）：ToDesk 5.0.2 与 AweSun(向日葵)16.6 已彻底卸载（服务/注册表卸载项/驱动 `OrayUSBVHCI.sys`+`OrayVGC.sys`/`Program Files\Oray` 与 x86 `SunLogin` 空壳目录全清，注册表项备份在 `target\tmp\uninstall-remotes\`）。RustDesk 1.5.0（`C:\Program Files\RustDesk`，服务 Automatic 常驻），自建服务器腾讯云首尔 `43.155.167.164`（中继 `:21117`，带 Key），台式机 ID `467704860`，接入说明见 `\\192.168.1.222\共享文件资料\RustDesk接入说明.txt`。旧 AweSun 时代 Run 项备份仍留 `%TEMP%\HKLM_Run_backup_20260930.reg`
11. **Intel 核显驱动** 2026-09-30 从 2019-11 版（26.20.100.7584）更新至 **31.0.101.2141**（微软更新目录 WHQL 包，修复 0x10E VidMm 蓝屏 `dxgmms2!VIDMM_CPU_HOST_APERTURE::MapRange`）。驱动库留有 31.0.101.2127 后备包。再遇蓝屏先查 `C:\Windows\Minidump\`；本机已装 WinDbg（`Get-AppxPackage Microsoft.WinDbg` 定位 cdb.exe），符号路径 `srv*C:\symbols*https://msdl.microsoft.com/download/symbols`
12. 【临时条目-完成后请删除】2026-09-30 深夜：Defender 隔离区 16.73GB 仍未清除——实测安全模式下 MsMpEng/WdFilter 依旧常驻，且进程级行为防护会拦截一切停服/强删命令（连 Stop-Service 都在终端层报拒绝访问）。safeboot 标志已清（重启回正常系统）。**终局方案已就位：`C:\purge_winre.cmd`**（纯ASCII、自定位盘符）——需 WinRE 环境执行：Shift+重启 → 疑难解答 → 高级选项 → 命令提示符 → 输入 `C:\purge_winre.cmd` → exit 回正常系统。⚠️ **防篡改保护仍处于关闭状态**，回正常系统后需在 Windows 安全中心手动重新打开。若读到本条时隔离区已清且防篡改已开，说明流程已完成——**请顺手删除本条并 commit**
12. **ant-ling（Ling 系模型）按 IP 限流 2 QPS，多配 key 无效**（2026-11-09 实测）。官方文档：每秒钟 2 次请求上限、同步调用 90s 超时、`thinking.type` 默认 `enabled`（3.x 系列默认开深度思考，小 `max_tokens` 会把输出全耗在 reasoning 上）。
    - **限额按调用方 IP**：同 key 同打法，服务器出口 429、笔记本出口 200；间隔 1.2s 即正常。所以给 antling 配 3 把 key（3 个独立账号）**不增加配额**。
    - **不要再给 429 加"换 key 重试"**：中转已把 antling 的 `provider_retry_status` 配成 `[401,402,403]`，429 直接报错并透传上游原因。改回去会让一次请求放大成 4 次上游调用，越限流越重试。
    - **派编码手别选 Ling 系**：47K token 的首轮 prompt 必被 TPM 拒（实测 3 连败）；`qwen3.8-flash-next-ms-222` 也不行（reasoning 吃掉输出预算，工具调用 JSON 被截断，2 连败）。**可用位实测：`r4-deepseek-v4-1-flash-222`（120 次工具调用/831s 成功）、`codely-flash`（审计可靠，81 次调用）**。
    - Ling 的 `cache_read` 只认 `prompt_cache_hit_tokens` 与 `prompt_tokens_details.cached_tokens`，与 stats 的字段表已对齐。



## 12. 构建与测试

| 操作 | 命令 | 耗时/备注 |
|---|---|---|
| 出产品 exe | `cargo build --release -p cf-pager-bin --bin qidi -j 4` | 冷 30-90 分钟；有缓存快；**运行中的 qidi.exe 无法覆盖 → 先改名旧 exe（Windows 允许改名不允许覆盖）**。**2026-10-19 构建实录**：含当日全部修复的产品 exe 已出（`qidi 0.1.220-alpha.4 (35045d22)`，独立目录 `C:\qidi-release-build` 冷编 101 分钟+冒烟 PONG+构建区已清），**暂存于 `G:\qidi-exe-backup\qidi-20261019-35045d22.exe`** 待换装（换装四步：备份旧→改名旧→拷新→`--version` 验；新会话生效）**2026-11-09 换装实录**：含 R11-B（模型回落显式告警）与 kill 进程树测试的产品 exe 已出并**已换装**——`C:\qidi-release-build` 冷编 14m38s（WMI 在 Job 外启动，`nohup` 无效见 §11.16），版本 `qidi 0.1.220-alpha.4 (5b601d33)`；换装四步：旧 exe（`ad405830`，10-25）移至 `G:\qidi-exe-backup\qidi-ad405830-20261109-swapped-out.exe` → 新 exe 拷入 `G:\qidicode\target\release\qidi.exe` → `--version` 验。**桌面 `QIDI Code.lnk` 与 `QIDI Code (Pure).lnk` 均指向该路径，点开即最新**；已打开的窗口仍是旧进程，需重开。 |
| cf-memory 测试 | `cargo test -p cf-memory --lib` | ~2-10 分钟 |
| **cf-shell 测试** | `$env:CARGO_TARGET_DIR='C:\qidi-cfshell-test'; $env:CARGO_PROFILE_DEV_DEBUG='0'; cargo test -p cf-shell --lib -j 4` | **热缓存全量 ~2.5 分钟**；`DEBUG=0`+串行是内存 OOM 的解药（本机 16GB，cf-shell 测试二进制直跑必 OOM）。⚠️ **2026-10-19 实测：全量跑不绿属既有问题（非回归），共 10 项已知失败**——① `acp_session::cancel_running_task_tests::persist_ack_waits_for_disk_flush_before_success` 栈溢出（Windows 测试线程 2MB 栈）会**中断整个 harness**；② `auth_method::tests::enterprise_byok_config_does_not_require_login`、`agent::config::tests::has_own_credentials_guards_session_vs_external_key`、`cli_models::tests::resolve_{deployment_key,model_api_key_byok,model_credentials_uses_first_catalog_key,model_env_key_byok,not_authenticated,priority_byok_over_deployment}` 共 8 项因本机预置多枚 API key（ANTHROPIC/OPENAI/DEEPSEEK/MOONSHOT/ZHIPU/ARK/AGNES）必败（kimi-k3-moonshot 条目 env 探针翻转，测试自己的注释记载了该机制）；③ `drain_finished_thread_returns_immediately` 负载敏感 flaky。**跑法：按名称跳过这 10 项（全量基线 5630 passed/7 env-failed，批次2 QC 实测），或 `cargo test -p cf-shell --lib mvp_agent::` 过滤跑（基线 185/186）**。**2026-10-20 三修合一后实测**：总数 5654（+6 个 post-pending 契约测试），跳过 17 项（含 `cli_models::tests::resolve_` 全组）后 **5630 passed / 0 failed / 7 ignored**；`mvp_agent::` 过滤 **186/0**。**2026-11-06 实测回写（估算器收口批次 `5e0c0521` + `e95177bc` 的门禁）**：同法（C 盘热 target + `CARGO_PROFILE_TEST_DEBUG=0` + 跳过 17 项既有环境失败）跑 **5647 passed / 1 failed / 7 ignored**——总数较 10-20 的 5654 因断言与夹具增删而变动，**唯一那条 failed 不是回归**，是已知环境项：**第 18 项已知失败 `terminal::streaming_local_terminal::tests::test_ext_create_output_wait_release`**（测试体 `cf-shell/src/terminal/streaming_local_terminal.rs:1340`，断言在 `:1373`，报 `Some(127) != Some(0)`）。**根因**：`#[cfg(not(unix))]` 分支（`:1359-1367`）用 PowerShell 命令 `"Write-Output hello"` 起终端，本机工具层 shell 已于 2026-11-03 切到 Git Bash（§13.2），bash 里没有 `Write-Output`，进程退出码 127。**对照实验**：`QIDI_SHELL=powershell` 下该用例 ok（指挥官 2026-11-06），故归类为**环境失败**而非回归。**状态：已派 C2 工作项做该用例的单点改造（命令按 shell 选择），合入后本项应从 failed 转入跳过清单或消失**；改造落地前，跑 17 项跳过清单仍见这 1 条红，**勿当新回归上报，也勿顺手把它加进跳过清单改数字**。**2026-11-08 实测回写（C2 全系列收口后 `0acc1489` 门禁，覆盖上面的 11-06 数）**：`cargo test -p cf-shell --lib -j 4 -- <--skip ...>` 跑 **5653 passed / 1 failed / 7 ignored**（当时口径：`running 5661 tests`，12 filtered out，169s）→ **末次复验 5654 passed / 0 failed / 7 ignored**（12 filtered，156.9s，`0acc1489` 修掉陈旧域名断言后）。三处口径变化：①**第 18 项已成历史**——`test_ext_create_output_wait_release` 随 C2 切片2（`e7503b8a`，命令改成 `shell_snippet("Write-Output hello", "echo hello")`）**转绿**，双 shell `terminal::` 均 48/0/0；②总数 5647→5653（+6）来自 C2 系列新增断言与测试，非测试丢失；③**当年的 1 failed 换了身份**：现为 `cli_models::tests::resolve_priority_session_over_byok_and_deployment`（测试体 `cf-shell/src/cli_models.rs:266`，期望 `LoggedIn("grok.com")` 而实现返回 `LoggedIn("ba.qidiai.ltd")`）——该用例**不在**上面 10 项跳过清单内，此前被"跳过 `cli_models::tests::resolve_` 全组"的做法掩盖，按单条跳过时才暴露；**已于 `0acc1489` 修复**（同文件 160-176 行 `resolve_oauth_session` 是它的同构版本、已是新域名且通过，判定为 rebrand 漏改；stash 对照实测 7 failed→6 failed，无新增失败）。**跑法校正（2026-11-08 实测，易踩）**：`--skip` 必须用 `--` 与 cargo 参数分隔，否则报 `error: unexpected argument '--skip' found` 并在 2 秒内退出（**看似失败实则一条测试都没跑**）；正确写法 `cargo test -p cf-shell --lib -j 4 -- --skip A --skip B`。用 `$env:` 写法的是 PowerShell；工具层 shell 已是 Git Bash 时等价环境变量写法为 `CARGO_TARGET_DIR=... CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER=''` |
| cf-chat-state 测试 | `cargo test -p cf-chat-state --lib`（G 盘直跑）；历史注记：2026-10-04 曾报 G 盘链接确定性挂起（link.exe ~369MB 零 I/O 冻结，两次复现），**2026-10-09 复测未复现**——冷编 21m22s + link.exe 活跃推进（工作集 5.4GB，非冻结特征）+ 链接正常完成 + 测试 0.53s；若再现挂起，改用 C 盘热 target 方案（同 cf-shell 行） | G 盘冷编（禁 sccache）~21 分钟；基线 **387 passed / 0 failed**（**2026-11-06 实测**，指挥官在估算器收口批次门禁跑，`cargo test -p cf-chat-state --lib`，0 failed）｜旧值 345 passed / 0 failed 为 2026-10-09 快照（较 2026-10-04 基线 343 +2 = B1-6 新增 cache_read_ratio 两测试，数目自洽），其间 `5e0c0521`/`e95177bc` 为 M1 常数收口改了 `actor/state.rs` 与 `actor/tests.rs` 断言并新增钉住测试，总数因此增长 |
| **cf-pager 测试** | ⚠️ G 盘冷链**严重偏离旧记载**（2026-10-04 实测 >90 分钟未完成，pdb 1.6GB 链接为瓶颈）→ **一律用 C 盘热 target 方案**（同 cf-shell 行） | C 盘热缓存 ~40 分钟；基线 **7055 passed + 6 ignored / 0 failed**（2026-10-19 批次1修复后实测，7061 总数；旧值 7033 作废）——**必须加 `$env:QIDI_FORCE_LEGACY_CONSOLE='0'`**：旧记载"53 预先存在字形失败"已作废（根因=legacy OEM 代码页遗留，非环境字体）；另注意既有 flaky：`needs_animation_gates_prompt_history_tick_delivery`（时序敏感，隔离重跑即过） |
| 快速全局校验 | `cargo check --workspace` | 0 errors 为过 |
| **macOS 构建** | `.github/workflows/ci.yml` 的 macos-build job（直推 main 自动触发，`git push origin feat/xxx:main`） | aarch64-apple-darwin 产物挂 artifact `qidi-macos-arm64`（~59MB）可下载；libc 依赖门教训（b507ae61）：依赖 cfg 不得比代码使用面窄（`cfg(unix)` ⊃ macos） |
| **ai-bridge 多工具桥** | Hub `http://127.0.0.1:9800`（`/api/dispatch` 等，鉴权 token=用户级环境变量 `AI_BRIDGE_TOKEN`） | claude-code 与 opencode 适配器已改 **stdin 传参**（2026-10-14——arg 模式多行长文本丢失实锤）；opencode 已注册免费模型 `opencode-go/deepseek-v4-flash`；开关状态在 switches.json（`/api/toggle`）；Hub 挂了用 WMI 拉起（`Win32_Process.Create`，脱离 Job Object）；**dispatch 是外部工具委派**（把任务交给 claude-code/opencode 等外部 CLI），**不属于 qidicode 子代理机制、不受 `MAX_SUBAGENT_DEPTH` 约束**——因此 max depth=1 拦得住原生 `spawn_subagent`，拦不住 MCP 派发；**勿把 dispatch 当作嵌套 spawn 通道**（无 depth 链、无父子会话生命周期、无子代理工具面投影）。⚠️ **空返回不等于成功**：dispatch 无内容返回时按失败处置并核对 `/api/logs`（2026-10-19 实测，Hub 侧尚无可区分的错误码）。**2026-11-05 追加实测（dispatch 通道能力边界）**：① **长任务静默失败**——task+context 超过一定长度后 CLI 收完不干活，hub 日志 `recordTokens: cli:X {"input":N,"output":0}` 即假成功（qoder 189 输入/0 输出、workbuddy 605 输入/0 输出 两例，文件零改动）；② **小切片可靠**——单文件、步骤明确的切片任务（如"改这一个文件的三件事"）workbuddy 98-258s 内正确落地（bootstrap.ps1/sh 两片全对）；③ **qoder 通道当日不可用**（探针与实任务双假成功）；④ 派工后**必须核实战果**（git status/diff 实证），不能信 task_status 的 done；⑤ dispatch 适合「小而具体」的切片，大任务要么拆片要么走 spawn 子代理。**2026-11-06 追加实测（A3 五片审计轮，5/5 片复盘）**：⑥ **workbuddy 适配器仍 `inputMode:"arg"`**（tools.json：`codebuddy -p {{task}}`；hub `server.js:802` 拼 `## 上下文\n{context}\n\n## 任务\n{task}` 后经 cli-adapter `spawn(shell:false)` 传参）——**首个换行后全文丢失**（实证：CodeBuddy 会话只收到字面 `## 上下文`，模型礼貌回复"消息不完整"；claude-code/opencode 2026-10-14 改 stdin 时 workbuddy 漏修）。**解法：派工 task 写成单行指针**——规格全文落盘 + 绝对路径指引编码手 Read，多行任务必假成功；⑦ hub 异步任务 **600s SIGTERM 后盘上产物仍可能完整**（五片同型：报告已含 `CODER RESULT: DONE` 才被杀）——`task_status` 的 done / `0 tokens` / SIGTERM 文案**均不可作成败判据**，只认盘上报告文件 + `git status` 零改动实证 |
| **playwright（MCP 25 工具 + 内置 5 `browser_*`）** | 2026-10-19 实测：枚举自洽（25=宣称数）、内置 5 工具全链路（导航/快照/读/点击/输入提交/错误路径）全部达成、错误路径报错清晰 | **⚠️ 双上下文陷阱：MCP 面 `playwright__*` 与内置 `browser_*` 操作两个完全隔离的浏览器上下文**——一面导航另一面不可见，带登录态/页面状态的任务严禁混用（静默错乱）；跳转后首次调用偶发 `Cannot find context with specified id`（~25%，操作实际均成功，重试即过）；**⚠️ 用完必自查：内置 `browser_*` 的 headless 会话不会自动回收（F9 / §11 第 14 条），任务结束前先跑清理命令** |
| **P1 缺陷台账（2026-10-19 全面测试发现；批次1修复 commit `45828f22`+`69677775`）** | ✅已修：①grep 静默返空→错误可见化（本机仍无 rg，grep 依旧不可用但不再伪装"没有匹配"，继续用 `git grep`；捆绑根治在批次2；**2026-10-20 追加**：spawn 失败文本附带 `RG_UNAVAILABLE_NOTICE`——点明 ripgrep 缺失 + `git grep` 兜底，`tool_grep_spawn_failure_error_visible_in_stdout` 逐字钉住）②冒号族广告即败→registry 归一化查找（含 `tool_identity` 残肢，7 常量全部恢复可调用）④headless `--worktree` 静默失效→显式报错退出（**真正创建 worktree 在批次2**）⏳未修：③~~`capability_mode=read-only/execute` 不禁 write（builder.rs:755-761 过滤后重注入）~~ **已于 `5c110091` 根治（F4）**：`subagent/handle_request.rs` 现把 `capability_mode.allows_write()` 结果传给 builder 的 `write_file_enabled`，抑制默认 `OpenCodeWriteTool` 回填注入；read-only/execute 子代理不再能写；**⑤ ~~F9（2026-10-20 用户报障发现）headless 浏览器会话泄漏~~ **已于 `1fa821e8` 修复（附覆盖边界）**——每进程一浏览器、static 永不 drop，进程退出不杀 Edge 进程树+不删 `%TEMP%\qidi-browser-*`，孤儿累积（实测 10 会话/9.2GB 致整机卡死）；已缓解未修复，纪律见 §11 第 14 条 | 规格与剩余批次（F4/F2b/F3根治/F6技能库/F7）见 `docs/fix-plans/2026-10-19-缺陷修复方案.md`（**F9 规格 2026-10-20 增补在同文件末**）；F8 Dashboard 代理类型选择已随批次1落地（Alt+A） |
| 清理 | `cargo clean` | 先备份 `target/release/qidi.exe` 到 `G:\qidi-exe-backup\`；**注意 §6 雷区清单（2026-11-06 实测修订：target/debug 已只剩纯 cargo 产物，用户文件残留现聚集在 `target/tmp/`）** |

⚠️ **磁盘清理硬性规则（2026-10-10 事故后强制，对所有编码手通用）**：target/debug 下**曾**混有大量历史用户文件（`_archive/`、`staging/`、`sagent/`、`少儿英语小程序/`、`quant_deploy_*.zip` 等——2026-10-10 被 DeepSeek 按"清 debug"指令**整目录删除后丢失**，无备份，仅部分有外部副本。**2026-11-06 实测勘误**：上述 target/debug 清单已全部不存在，残留现聚集在 `target/tmp/`（295 项，同样在销毁半径内）——清单以 §6 的实测口径为准）。**规则本身不过期**：
1. **"清 X"类命令一律写为 `cargo clean -p <crate>`**（只删包内产物）——绝不写模糊的"清 debug 目录"
2. **删除任何目录前必须先 `Get-ChildItem` 列出内容确认无用户文件**——发现 §6 列名文件立即排除并上报指挥官
3. **编码手任务书模板**：磁盘清理指令必须附带排除清单（"清除 cargo 托管产物，保留 _archive/staging/sagent 等用户文件"）
4. **违反后果**：不可恢复丢失（Remove-Item -Force 不走回收站；HDD 未覆盖前 winfr 可部分捞回但不可依赖）

注意：cf-shell 的 **test profile** 在 G 盘 target 直跑会 OOM——一律走上面的 C 盘热 target 方案（**每次跑前手动设** `$env:CARGO_PROFILE_TEST_DEBUG='0'`——未持久化到用户环境变量，规范命令行见上表 cf-shell 行）。
⚠️ **C 盘热 target 会无界增长**（2026-10-06 实测：`C:\qidi-cfshell-test` 累积 **44GB** 构建产物把 C: 盘填满到 0 bytes，cf-shell 测试编译报 `rustc-LLVM ERROR: IO failure on output stream: no space on device`）→ 每次跑前 `Get-PSDrive C` 看余量，低于 ~20GB 先清该目录（纯构建产物，可整目录删；cf-shell 冷重建 ~2 分钟）。带 `CARGO_PROFILE_TEST_DEBUG='0'` 时增量产物很小，44GB 是历史 debug 全量残留。**2026-10-19 实测更新**：该目录达 **72.1GB**（构成：`debug/incremental/` **47.2GB ≈65%**、`debug/deps/` 23.3GB、`debug/build/` 2.5GB）——**`incremental/` 是增量编译缓存，删除后 cargo 自动重建且不动 deps 热缓存，是精准清理首选**（当日经 §6 雷区守卫扫描后删除，回收 45.5GB，C: 56.1→101.5GB；删除前必须复扫 `_archive/staging/sagent/quant_deploy*/少儿英语*/*.zip` 雷区，且确认无 cargo 在跑）。

13. **upstream（SMB 基线）使用注意**（2026-10-05 实测）：① `git fetch upstream` 会报 "shallow roots are not allowed to be updated"（浅历史纠缠），**读上游更新改用直读**：`git --git-dir='\\192.168.1.222\程序开发\grok-build-upstream\.git' log/diff ...`（SMB 上可执行，慢但可用）；② 上游是 monorepo 镜像（提交均称 "Synced from monorepo"，每周 1-3 次）；③ 上游 crate 命名为 `xai-grok-*`，我们 7-25 已 rebrand 为 `cf-*`——**路径全不同，直接 merge 不可行**，同步只能按主题 cherry-pick + 手工改名适配；④ fork（2026-07-19）以来从未同步过上游；⑤ **定位声明（2026-10-05 用户确认）：上游为低频情报参考源、非合并目标**——分叉已深且双向加速演进，仅安全类修复（RUSTSEC/依赖漏洞）值得定期扫一眼，功能类改进一律以我们自己的设计与实现为准
14. **⚠️ headless 浏览器会话会泄漏（2026-10-20 实测，用户报"电脑很卡"根因）**：内置 `browser_*` 工具（`cf-tools/src/computer/local/browser.rs:581`）给每个启动过且用过它的 qidi 进程留一个**孤儿 headless Edge**（`--headless --user-data-dir=%TEMP%\qidi-browser-*`，6-9 进程/会话，~0.5-1.2GB），**代码注释（:605-612）自陈的 MVP 限制：进程退出不杀 Edge 进程树、不删临时 profile**。实测 33 小时累积 **10 个会话 = 89 进程 / 9.2GB 内存**，把 16GB 吃到仅剩 0.1GB → 内存压缩 + 12GB 换页 + 磁盘队列 21 → 整机卡死。**纪律：用完浏览器工具的任务，会话结束前关掉自己拉起的浏览器会话**；巡检/急救命令（只匹配 `qidi-browser-`，不碰其他程序）：
   ```powershell
   Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -match 'qidi-browser-' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
   Get-ChildItem "$env:TEMP\qidi-browser-*" -Directory -EA SilentlyContinue | Remove-Item -Recurse -Force -EA SilentlyContinue
   ```
   缺陷详情与修复方案（Job Object / static take / 启动期 GC）见 `docs/fix-plans/2026-10-19-缺陷修复方案.md` F9。
15. **sccache 会污染 target 缓存**（2026-10-07 实测）：sccache.exe 服务挂掉后，经它包装的 rustc 会产出**坏元数据产物**——后续编译报 `E0460 found possibly newer version of crate` 或直接 "process didn't exit successfully: sccache.exe..."（同一 target 内 release lib 与 test 二进制可同时中招，cf-shell 是高发点）。**解药：`$env:RUSTC_WRAPPER=''` 禁用后增量重编**（16 分钟级可过）；若增量仍 E0460 则 `cargo clean -p <crate>` 强制重编该 crate。多轮审计/长任务中 sccache 反复崩是本机常态（2026-10-06 起三次实测），长编译/测试任务建议起手就禁用
16. **⚠️ 经 `run_terminal_command` 启动的常驻/GUI 进程会被连带回收（2026-10-25 第三次实测，同机制第 3 次踩坑）**：本 TUI 的每条终端命令都圈在一个 Job Object 里，**调用返回即终止其全部子孙进程**（无宽限期）。实证两例：①`Start-Process msedge` 起独立 profile 实例，快照见 14 进程，调用一结束**整树归零**（不是应用崩溃，是被 Job 收掉，EventLog 无相关错误）；②headless 包装脚本走 `run_terminal_command` 跑长任务，同样需要 Detached 才能活过调用。**唯一可靠解法 = WMI 在 Job 外创建进程**。⚠️ **`nohup`、`&`、`Start-Process` 全部无效**——2026-11-09 实测：`nohup cargo build ... &` 启动的后台构建，在**调用返回的瞬间就死了**（无 error、无 Finished、日志停在 20 行），白跑 20 分钟。Job Object 杀子孙进程不看 nohup 标志。：
    ```powershell
    $cls = [WMIClass]'root\cimv2:Win32_Process'
    $res = $cls.Create('<完整命令行>', '<工作目录>')   # ReturnValue=0 即成
    ```
    注意 `Invoke-CimMethod -MethodName Create` 在 PS 5.1 传 `ProcessStartupInformation` 会报"无法提供 .NET 类型 CimType"，**必须走 `[WMIClass]` 而非 CIM cmdlet**；WMI 创建的进程**继承不到当前 shell 的环境变量**，路径一律写绝对路径。**起可视 GUI 后的标准动作**：起 → `Start-Sleep 10` 探活 → **换一次新的工具调用再查一次**（跨调用存活才算真 Detached，同调用内探活无效）。同类已知坑三处：`QidiSeoulProxy` 计划任务、ai-bridge Hub 的 `Win32_Process.Create`、本条。给用户起浏览器时要用**独立数据目录且避开 `qidi-browser-*` 前缀**（不撞 F9 清理面），收尾只按自建目录名精确杀，勿按 `msedge.exe` 名字乱杀用户窗口

---

### 12.1 Windows 上观测进程树的三个实测事实（2026-11-09，写进程类测试必读）

1. **`/proc/<pid>/cmdline` 的匹配只能看到第一段。** 可读，但 ` ` 之后的内容
   `grep` 碰不到——`sleep 30 <tag>` 时 `cmdline` 只剩 `sleep|30|`，tag 所在的 bash 段是第二段。
   **要把特征串挂在最终 exec 进去的那个进程自己的 argv 上**（`sleep 30 <tag>`），
   不能挂在 shell 段里。
2. **Windows 上不能从 Rust 直接 `read_dir("/proc")`。** 对 Win32 进程返回空；
   `cygpath -w /proc` **不做映射**（原样回 `/proc`，`read_dir` 报 `InvalidFilename` code 123）。
   必须经 Git Bash 跑（`Command::new(bash)`）。
3. **kill 后进程表消失是 0 ms**（插桩实测：kill 完成即取样，目标已不在
   `Get-CimInstance` 表里）。所以**不需要长轮询**，短轮询（≤2 s）足够。

另有两个坑：
- **幸存判定必须只认"杀前已存在的 pid"**：kill 后短窗口会出现**扫描查询自身 shell**
  的自命中 pid（`/usr/bin/bash -c for d in … grep -qaF -- '<needle>' …`，第一段就含 needle），
  它会自行消失、不是残留。用"杀前快照 ∩ 杀后匹配"即可排除。
- `ps -W` 的 COMMAND 列**截断成可执行文件路径**，拿不到命令行；`ps` 输出里 `3.6.6`
  那类"伪 pid"一律以 `C:\…` 开头，按"首列是数字且行里没有 `:`"过滤。

## 13. 工具链与 shell（2026-11-03，立项 v3，step-5 两轮审计通过）

> 规格：`docs/tooling/2026-11-03-工具链修复立项.md`（v3，唯一真值）
> 起因：2026-11-03 单会话实测 152 请求 / 6,026 万输入 / 输入输出比 **1257:1**，返工是主成本；返工主因是工具链缺陷。

### 13.1 工具状态（2026-11-03 实测）

| 状态 | 工具 | 说明 |
|---|---|---|
| ✅ 真可用 | `git` `gh` `python` `node` `cargo` `rustc` `tar` `tree` `ssh` `scp` `docker` `kubectl` | 裸名可调 |
| ✅ **2026-11-03 新增** | `rg`（`.cargo\bin`）、`.shims` 20 件（jq/xxd/sha256sum/base64/sed/awk/diff/file/unzip/patch/perl/openssl/cygpath 等） | 需重启 qidi 后 `.shims` 生效 |
| ⚠️ **别名陷阱** | `curl` 必须写 `curl.exe`；`wget` **根本不存在**（只有 PS 别名）；`bash` 裸名 → `C:\Windows\system32\bash.exe`（WSL，会卡住） | 见 13.3 |
| ❌ 仍缺 | `fd` `sqlite3` `7z` `uv` `bat` `delta` | 非阻塞项 |

**内置 `grep` 工具已恢复**（依赖 rg，2026-11-03 验证：搜已跟踪文件与未跟踪文件均正常）。此前长期返空，导致只能用 `git grep`——而 `git grep` **搜不到未跟踪文件**，这正是 2026-11-03 一次误判的根因。

### 13.2 shell 选择

`QIDI_SHELL` 环境变量可切换工具层 shell（`crates/codegen/cf-config/src/shell.rs:36-70`）：

| 值 | 效果 |
|---|---|
| `bash` / `gitbash` / `git-bash` | Git Bash（已设；`bash -c` 不加载 profile，`bash -l` 的 PTY 路径会加载） |
| `pwsh` | PowerShell 7 |
| `powershell` | **powershell.exe**（注意：写 `powershell.exe` 带 `.exe` 会落进 unknown 分支） |
| `cmd` / `cmd.exe` | cmd.exe |

Git Bash 分支已预设 `MSYS_NO_PATHCONV=1` 与 `MSYS2_ARG_CONV_EXCL=*`（`shell.rs:363`），**Windows 路径不会被转换**。

**为什么用 bash**：PS 5.1 不支持 `&&`、别名阴影严重（`curl`/`wget`）、双引号内 `$()` 会展开。这三类失败在 2026-11-03 会话中各出现约 10 次。

### 13.3 已知坑（踩过才写）

| 坑 | 现象 | 正确做法 |
|---|---|---|
| `bash` 裸名 | 落入 WSL 启动器，未装发行版时长时间等待 | 用全路径 `C:\Program Files\Git\bin\bash.exe`，或依赖 `QIDI_SHELL=bash` |
| `curl` 别名 | 被 `Invoke-WebRequest` 遮蔽，参数不兼容 | 写 `curl.exe` |
| `wget` | **全盘无 exe**，只有 PS 别名，行为完全不同 | 用 `curl.exe` 或 `Invoke-WebRequest` |
| `setx PATH` | User PATH 已 1327 字符，`setx` 有 1024/2048 截断风险，**静默损坏** | 用 `[Environment]::SetEnvironmentVariable(...,'User')`，改前备份、改后回读校验 |
| 整目录入 PATH | 会把 `link.exe` 带进来，**cargo 链接直接失败且难定位** | 只用精选 `.shims`，排除 `link/find/sort/tar/gzip/ssh` |
| 子进程环境变量 | 改系统/用户环境变量后，**运行中的进程看不到**（继承启动期环境块） | 需重启进程；免重启只能用**已在启动期 PATH 内**的目录（如 `.cargo\bin`） |
| 主会话读图 | 主会话模型**不支持视觉**：`read_file` 读 PNG 只返回"本模型不支持视觉"＋落盘路径 `/opt/codely-relay/media/<hash>.jpg` | 派视觉席读图**抄录**（提示的优先级 agnes-2.5-flash → codely-vl → agnes-2.5-pro-beta），指挥官按抄录自行比对；不要让视觉模型下"合格与否"的结论——它只负责转录像素里的文字与缺陷。**2026-11-06 实测追加：relay 给的视觉优先级第一位 `agnes-2.5-flash` 会虚构内容**——同一批 13 张图，它对图 5-1 报出"总用工 4908／峰值 107 人（12/26）／月均 56 人／木工 34%、油漆工 24%…"，对图 4-3 报出"客户满意度调查"节点，而**这些字符串在生成脚本里一处都不存在**（`grep -rl` 全数落空），真实标注是 json 的 126 人@2026-12-20／日均 67.7／储备 145。视觉 QC 首选 `codely-vl` 等真视觉模型，并要求它"看不清就写看不清"；同时**以生成脚本源码＋matplotlib 缺字告警数（`grep -icE "Glyph .* missing|missing from font"`＝0）作硬证据**，视觉抄录只用于查排版重叠 |

### 13.4 回滚

- `rg`：删 `%USERPROFILE%\.cargo\bin\rg.exe` 即可（无需重启）
- `.shims`：删目录 + 从 User PATH 移除该项（需重启生效）
- `QIDI_SHELL`：`[Environment]::SetEnvironmentVariable('QIDI_SHELL',$null,'User')`（需重启生效）
- PATH 备份：`%USERPROFILE%\path-backup-*.txt`
