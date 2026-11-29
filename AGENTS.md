# AGENTS.md — qidicode 工作区约定（每次会话与子代理必读）

> 本文件是本仓库的**工作约定与实测快照**（活文档，维护协议见 §0）。任何会话、任何子代理在创建文件前必须先读此文件。本仓库为生产工具——本文件有错会系统性误导所有会话：发现不符，**先修本文件再继续**。
所有的项目立项都建立项目文档和框架进度文件,每次改动必须及时更新文档.除非文档特别庞大,不然同一个项目多个会话只维护一份文档.

---

## 0. 本文件是活文档（维护协议）

本文件记录**编写时点的实测快照**，不是永恒法律。

**裁决顺序：实测事实 > 本文件 > 会话习惯。** 发现不符 → 立即修订并 commit（信息注明 `AGENTS.md 维护: <触发原因>`）；涉及 §10 推送策略等生产纪律的语义变化，先经用户确认。

**必须触发修订**：硬件/环境变化（内存、磁盘、rg、git 钩子、工具链）；实测推翻文件（命令行为、耗时、测试基线数字）；模型 slug/技能/MCP 增删（§7/§8/§9）；远程或推送策略变化（§10）；文件落位调整（§2/§3）；返工/审计闭环 → 教训合入 `docs/audit-rubrics/RUBRICS.md`。

**最易过时**：§11 环境硬约束、§12 耗时与测试基线、§7/§8/§9 模型与技能清单。**本文件力求精简：过期信息直接删改，不打补丁堆积**（2026-11-22 用户裁定）。

---

## 1. 文件放置总则（硬规则）

**🚫 禁止在仓库根新建任何散文件或散目录。** 根目录白名单：`README.md`、`AGENTS.md`、`Cargo.toml`、`Cargo.lock`、`.gitignore`、`build_release.ps1` 及既有目录（`crates/`、`docs/`、`third_party/`、`tools/`、`bin/`、`prod/`）。白名单之外的一切根级条目均为历史遗留（§6）——只出不进，不要读它们的结构做参照。不确定放哪 → **先问用户，不要猜根目录**。

> `qidiwork-docs/` 已从白名单和本仓库**永久移除**——本仓库是对外公开代码库，只放代码与 §2 的技术文档；办公/研究/个人文档一律不进（落位见 §3）。`.gitignore` 屏蔽只管未跟踪文件，已在索引里的必须 `git rm --cached`；自检口令：`git ls-files qidiwork-docs/ MEMORY_SCOPE.md` **应为 0 行**。

---

## 2. 编程项目（代码 / 测试 / 技术文档）

| 内容 | 位置 | 说明 |
|---|---|---|
| 源码 / 单元测试 | `crates/<crate>/src/`、`.../tests/` | 遵循现有 workspace 结构，不新造顶层目录 |
| 代码文档 / 技术设计 / 代码评审 | `docs/<主题>/` | 如 `docs/memory-optimization/方案.md` |
| 构建产物 | `target/` | cargo 管理，**禁止手工塞自造文件** |
| 临时脚本 / 日志 / 沙箱 | `target/tmp/<主题>/` 或 `%TEMP%` | `cargo clean` 会回收 |

`docs/` 仅收**与代码演进直接相关**的技术设计、评审、构建/工具链文档；研究资料、标书、纪要、个人文档、业务交付物一律不进（§3）。

**竞品本地 checkout（2026-11-22 克隆）**：ADM 在 `G:\adm`（Tauri 桌面应用；架构入口 `super-agent.md` + `doc/000-008`；其 LSP 由常驻 Go server admAgent 托管、诊断走"同步封顶等待"）；DeepSeek Super-Agent 论文（*Exploring Super-agent Design*）配套原型在 `G:\dsh-super-agent`（TypeScript；Router/Worker 分离+订阅直通批处理+全双工+存算分离；自述 research prototype 非官方产品）。吸收方案见 `docs/absorption/`。

---

## 3. 办公项目（方案 / 标书 / 审计 / 纪要 等非代码交付物）

**统一根：私有库 `github.com/qidiai/qidiwork-docs`（Private），本地工作副本 `G:\qidiwork-docs-working-tree\`。** 一个项目/主题一个子目录，同项目所有文件（含中间稿）进同一子目录。

| 类型 | 位置 | 命名 |
|---|---|---|
| 方案 / 标书 | `方案标书/<项目名>/` | `YYYY-MM-DD-名称.docx/.pdf` |
| 审计 / 评审 / 验证报告 | `审计评审/` | `YYYY-MM-DD-主题-类别.md` |
| 资料 / 素材 | `资料/<主题>/` | 自描述名 |
| 会话结论 / 交接纪要 | `会话纪要/` | `YYYY-MM-DD-主题.md` |

**铁律（源于公开仓库误暴露事故）**：办公/研究/个人文档**绝不进本公开仓库**（曾因误判远程可见性，157 个文档文件在双公开仓库暴露 3 周）；文档 git 工作流在私有库进行（`cd G:\qidiwork-docs-working-tree` 后常规 add/commit/push）；**文档不参与本仓库双推**（§10）——两边是完全不同的仓库；本地副本未 clone 到位时先 `git clone https://github.com/qidiai/qidiwork-docs.git`。

---

## 4. 临时文件

一次性脚本、探针、日志 → `target/tmp/<主题>/` 或 `%TEMP%`。需要保留的验证证据按 §2/§3 归位后，临时原件可删。**绝不进仓库根、绝不进文档私有库的提交面。**

---

## 5. 记忆与交接

- 跨会话要记住的结论/偏好 → `/remember` 或 `/flush`（记忆存于 `C:\Users\ASUS\.qidi\memory\`，与仓库无关，所有项目共享）
- **文档及时更新：结论即时落文档（夜报/纪要/档案），不依赖会话记忆——记忆会错，文档不会。** 大型任务当日内完成《会话纪要》；审计/交付当日落私有库档案
- 大型任务的方案与最终结论 → 除 memory 外，同时落私有库 `G:\qidiwork-docs-working-tree\会话纪要\`
- 换会话前有未沉淀结论 → 先 `/flush`；compact 出错会自动落盘（`pre_compact_on_error-*.md`），`/flush` 是主动版
- **安心条款**：`cargo clean` / `git clean` / 仓库清理**物理隔离**于 `C:\Users\ASUS\.qidi\`（记忆、会话、技能、配置都在 C 盘，不受任何仓库清理影响）
- 测试绿门基线（**2026-11-22 复测**）：cf-shell **5661 passed / 0 failed / 7 ignored**（11-09，C 盘热 target + `CARGO_PROFILE_TEST_DEBUG=0`、跳 17 项既有环境失败、178.78s）；`terminal::` 双 shell 49/0/0；cf-chat-state **387/0/0**（11-06）；cf-token-estimation **30/0/0**（含字节口径回归锁）；`cargo check --workspace` **0 errors**（余 1 项先于本次存在的 cf-shell unused import warning）；**cf-tools 2697 passed / 12 failed / 7 ignored**——12 项失败全在 `computer::local::terminal::tests`（8）与 `qidi_build::bash::tests::bash_streaming_progress*`（4）两个 real-process 流式计数家族，属**环境性既有失败**（`c582477a` 已作 terminal flake 标注；隔离重跑确定性复现；**干净 HEAD 对照实证：同一批 12 项在无改动的 HEAD 上同样失败（11-22，worktree+C 盘热 target），回归嫌疑排除**）。cf-tools 2674/0/7 与 cf-pager 7061 为 10-19 旧快照，作废。先对照基线再判断"是不是我跑挂了"；跑法与跳过清单见 §12
- **LSP 缺陷修复（D1 500ms 税等四项，11-22 实施完成）见 `docs/fix-plans/2026-11-21-lsp-defects-fix.md`（v3.2）；LSP AI 自治演进路线见 `docs/fix-plans/2026-11-22-lsp-ai-control-roadmap.md`**

---

## 6. 历史遗留与 target 风险

- 根目录白名单外均为历史遗留：`tmp_relay/`、`review_tmp/`、`audit-*`、`gen_*.py`、`patch*.py`、`tender_full.txt`、`temp_*.png`、`build_log*.txt`、`_skill_mirror/`、`AGENTS.md.bak-*`、`0` 等——**只出不进**（清单为示例、非全量）
- `target/debug/` 已整个不存在（11-14 实测）；**当前真正的用户文件聚集地是 `target/tmp/`**（实测 359 个条目：一次性脚本、审计草稿、沙箱、备份，**全部在 `cargo clean` 销毁半径内**；未逐一核对归属，勿认为可随意清理）
- **纪律**：① 重要文件绝不寄居 `target/`（含 `target/tmp/`）；② 删除任何目录前必须先列出内容确认无用户文件；③ "清 X"类命令一律写成 `cargo clean -p <crate>`；④ 清理前先确认无 cargo 在跑

---

## 7. 模型与推理强度

| 操作 | 命令 |
|---|---|
| 切换模型 | `/model <模型名> [effort]` |
| 会话推理强度 | `/effort <low\|medium\|high\|xhigh> [--save]`（`--save` 写入 `[models].default_reasoning_effort`） |
| 启动全局覆盖 | `qidi --reasoning-effort <level>`（别名 `--effort`） |
| 查看当前 | `/session-info`、`/context` |

- `max` 是 `xhigh` 的 **CLI 别名**；但技能/代理 frontmatter 的 `Effort` 枚举中 `Max` 是**独立值**——两层语义不同，写技能时勿混
- 仅对支持推理的模型生效（模型目录 meta `supportsReasoningEffort` 门控）；默认 `ReasoningEffort::Medium`，`SamplingConfig.reasoning_effort` 默认 `None`
- `Some(0.35)` 是 `memory_search` 的 `min_score` 默认，与推理强度无关

### 7.1 agent 选择（2026-11-08 实测）

**agent 在会话 initialize 那一刻定型，运行中无法切换**（无 `/agent` 斜杠命令）。

**TUI 用法**：`qidi --agent <名字或绝对路径>`（顶层参数）｜`$env:QIDI_AGENT` 等价｜`[agent] name` 最稳。**三个坑**：① `--agent-profile` 只属于 `qidi agent` 子命令，顶层写直接报错；② `--agent` 对 TUI 有效，不是只管 `-p`；③ `--agent <不存在名字>` 解析期不报错，**验证生效唯一可靠口径 = `~/.qidi/sessions/<ws>/<id>/summary.json` 的 `agent_name` 等于目标名**（会话能跑/PONG 正常什么都证明不了）。

**解析链（命中即止）**：模型 `agent_type` 强制档（未设 QIDI_AGENT 且未设 [agent] name 时）→ `_meta.agentName` → `_meta.agentProfile` → `--agent-profile`（仅子命令）→ `[agent] definition` → `[agent] name` → `QIDI_AGENT` → 兜底 `qidi_build_plan()`。

**名称查找走 discovery**：内置 → 项目 `.qidi/agents/`、`.claude/agents/`（cwd→git root）→ `<QIDI_HOME>/agents/` → literal `~/.qidi/agents/`（QIDI_HOME 指向别处时的 legacy 回退）→ `~/.claude/agents/` → bundled。只设 `QIDI_AGENT` 时第 1 级 strict-harness 模型仍能顶掉你；设 `[agent] name` 才免疫。

### 7.2 模型条目的两个坑

**① `-ms-222` 后缀不代表 ModelScope 直连。** 如 `deepseek-v4-1-flash-1017-ms-222` 名字带 ms、`group = "modelscope"`，但 `base_url` 实际是 `https://luyou.qidiai.ltd:8443/v1`。**2026-11-22 复核：config 中 0 条 `base_url` 直连 `modelscope.cn`——所有"魔搭"条目均经 luyou 中转，本机不存在魔搭直连条目。** 并行是否被挤爆取决于条目实际打到的上游及其配额，**没有核实 base_url 之前，串行最稳**。

**② 项目级 `.qidi/config.toml` 的 `[model.*]` 不进模型目录。** 模型目录唯一来源是 `ConfigLayers::load()` 四层（`system_managed`/`managed`/`user`/`*_requirements`），没有项目层。后果：agent 定义写 `model: <项目级 id>` → `resolve_model_id` 返回 `Err("unknown model id")` 且只有 `tracing::debug!` → 子代理 warn 后**静默回落父模型**，该模型 per-model 设置全部失效零报错。**要 per-model 设置必须写全局 `~/.qidi/config.toml`（user 层）。**（对照：`[permission]` 段确实从项目层加载——同一个 `.qidi/config.toml` 不同段加载路径不同，不能因文件在项目级就假设所有段生效。）

### 7.3 agent 定义解析失败会静默回落

`~/.qidi/agents/<name>.md` 的 frontmatter 任何解析错误（字段值非法、YAML 语法错、键名拼错）→ 会话照常启动并正常应答，但 `agent_name` 落兜底 `qidi-build-plan`，**没有任何报错**。判据同 §7.1：只认 `summary.json`。

---

## 8. Skills（技能）

- 触发：`/<技能名>` 或自然语言（`when_to_use`）；技能库 `C:\Users\ASUS\.qidi\skills\`（有效约 400 个）；创建/修改用内置 `/create-skill`
- frontmatter 可带 `effort:`（枚举含独立 `Max`）与 `model:` 覆盖
- **子代理技能面**：子代理能用技能（skill 调用工具 + Essential 投影清单）；危险技能门禁默认拒 `qwen-image-lowvram`/`pdf-to-word-ocr`/`seal-extractor`/`bid-*`/`wecom-*` 前缀（堵子代理经 wecom-unified 直发微信、绕过 wecom-bridge daemon 审计的外泄面），先于投影作用于 listing 与运行时集
- **派工 capability_mode（2026-11-22 实测修正）**：`capability_mode="read-write"` **不含终端**（只含文件读写类工具，无 shell/exec）——任务书写"用 grep/python/跑某某命令"对 read-write 席是**无效指令**，必须 `capability_mode="all"`，禁写文件另在任务书声明
- **bid-content-diff**：标书技能族配套（备份→比对→回滚闭环）；仅随标书技能族加载，非标书任务不加载
- 主会话默认 agent 已拿到 skill 栈（2026-10-20 修复）；**新增预设时不要再手抄工具清单**（从 default 派生后 push delta）

---

## 9. 子代理编排（乐团模式，实测有效）

> **⚠️ 2026-11-29 用户裁定（覆盖旧串行/固定切片规则）**：允许并行派工，包括同模型并行，但必须按上游并发与限流能力控制；工具调用不设固定硬上限，按任务复杂度、上下文预算和限流动态切片；编码手模型由指挥官显式指定或使用用户配置的中转代号，未指定时继承父模型；派工一律走 `spawn_subagent`，不改走 headless CLI。

> **⚠️ 2026-11-04 用户裁定（席位选择总原则）：质量优先于成本。** 免费只在"质量可接受"时才优先——不能因为免费把项目搞坏。判据不是"这个模型不要钱"，而是"这个模型能否胜任当前任务"；能力不足导致的返工所耗的 token 与时间远高于省下的费用。agnes 系已因此退出兜底链/审计席。

**席位指定**：正常情况下指挥官直接指定模型派工，不依赖固定表；用户已配置中转模型代号时直接使用代号，未指定时继承父模型，技能内不写死具体模型名。实证备选（2026-11-22 更新）：`deepseek-v4-1-flash-1017-ms-222` 完成 129 次工具调用的编码长任务（23 分钟成跑）；`spark-x2.6`（星火，**1M 上下文**，长文写作可用；**config 条目 `context_window` 仍误为 262144，待改 1048576**）；`step-5-preview-222` 续套餐后可作审计席。**`r4-deepseek-v4-1-flash-222` 已废**（relay 404 无此模型 + 用户确认无额度，6 个 r4 条目已从 config 删除，备份 `config.toml.bak-20261122-r4removal`）。

**回执三要素（缺一即拒收，Router 可打回重做）**：
1. **可复现命令 + 原始输出**（反例：「测试全部通过」）；
2. **改动摘要**（文件 + 行数 + 关键片段）；
3. **主动声明未验证项**（只报成功项即拒收）——**第 3 项最有价值：Worker 主动暴露的缺口比任何审计都准**。

**Router 三层验证**：① 自证（回执三要素，零成本，全部任务）；② 抽验（重跑 2–3 条关键命令，~1–2K token，**不读实现**）；③ 独立验证（另派只读席重验，中高风险用）。**风险分级**：低（文档/注释/格式化）只第 1 层；中（配置/非核心逻辑）1+2；**高（生产服务/数据迁移/路由/鉴权）三层全上 + 影子环境 + Router 亲读关键 diff**。第 2 层只重跑命令不读实现——主会话上下文只装结论与证据摘要；高风险亲读 diff 是有意的例外。

**派工纪律（写进每份派工单）**：
1. 输出纪律：命令输出超 40 行只 `tail -20`；全量测试每轮最多贴一次 `tail -5`；**大文件只许 `sed -n 'a,bp'` 行范围，禁止整读千行级文件**；
2. 切片：不设固定工具调用数或总轮次上限；按任务边界、上下文预算、429/限流和可独立拆分程度动态切片，不得因达到某个固定次数而中止；
3. 编码手只跑靶向测试；**全量套件由指挥官收尾跑**；
4. 编码手在阶段边界、长命令前后、上下文紧张或预感限流前落进度笔记（落 `target/tmp/`），429 死后下一会话从笔记续，不重读盘；
5. 审计席提示词给精确行域与证据包，不让漫游读全仓；
6. 重试前先评估池窗口（死会话不退款，**连败 3 次即停手上报，不盲烧**）；
7. **允许同模型并行**，但必须按上游 tpm/rps 与并发限制控制；有文件交集的任务串行，429/限流时退避或降并发，严禁无脑并行挖吞吐；
8. qwen 通道有工具调用序列化截断前科（长任务 104 次调用级两次中断），**失败一次不得原样重试**；
9. **席位自我报告的模型身份不可信——唯一可靠口径是会话目录 `summary.json` 的 `current_model_id`**；用户配置中转代号时，按代号→模型映射核对实际解析结果，不一致立即停手报告；
10. **重派前必须确认旧会话真死**：查 `~/.qidi/sessions/<ws>/` 按 mtime 找新目录 + 读 `summary.json`；"task not found"不等于会话已退出（前科：据此误判导致两个编码手并发编辑同一文件）；
11. **当日通道状态会翻脸，勿外推**（同一天上午可用下午系统性坏都实测过）；跨天必须重测；
12. luyou/codely 池为**每日共享额度制**：429 = 当日配额被共享用户挤占/用尽，等窗口或次日；apigoto 额度按天恢复呈波动态，"不可用"判定只在当天有效；
13. **任何上游 429 都会被自家文案模板渲染成"x.ai 配额耗尽"**——历史会话一切"x.ai 配额"定性须按此重解读；
14. **Kimi 系已全线不可用（勿派）**；amd 池并发上限 32、V4.1 与 V4 是独立条目不得互相顶替；
15. **headless CLI 派工通道已停用**（2026-11-05 用户裁定）——派工一律走 `spawn_subagent`；子代理渠道故障（429/序列化）只重试或等窗口，不得改道 headless；
16. **ai-bridge dispatch 是外部工具委派，不属于子代理机制**（无 depth 链/无生命周期/无工具面投影，勿当嵌套 spawn 通道）；派工 task 写成单行指针（多行必假成功）；派后核实战果（git status 实证），task_status 的 done 不可信；
17. spawn 子代理的模型调用与本机 config 解耦——**派活前先 spawn 小任务验连通，勿以手动直连结果为准**。

**铁律**：指挥官不写码（写规格/审计/质检/提交）；编码手与子代理**禁止 commit**；每项修复必须有对应测试；**所有代码改动提交前必须用 `code-review` 技能做严格质量审查**（重点查"只修表面/不修根源/结构变烂"）；审计规格按 **audit-rubrics 技能**执行（先自由审查、后对照清单，适用条目注入 ≤5，报告落私有库 `G:\qidiwork-docs-working-tree\审计评审\`），返工闭环后教训合入 `docs/audit-rubrics/RUBRICS.md`。



**回执与派工规范（2026-11-29 更新；编码手以 `orchestra-coder.md` 五态为准，此处只钉不可协商项）**：
- `orchestra-coder` 回执以 `C:\Users\ASUS\.qidi\agents\orchestra-coder.md` 的五态为准：`DONE`/`CONTINUE`/`SPEC GAP`/`BLOCKED`/`REJECTED`；判定只读结构化字段、不从正文措辞推断；`DONE` 必挂六字段回执与四选一可验证物（命令+原始输出/产物 mtime+字节数/PR 或检查链接/diff 统计），缺即降 `BLOCKED`；
- 每份派工单必带合法出口："没做完报 `CONTINUE` + 剩余项与检查点，不许假装完成"；**指挥官只在回执支持时才宣称修复**；指挥官审计结论仍用 `ACCEPT`/`WARN`/`REJECT`/`SPEC GAP`；
- Router 四禁令：不写实现计划、不把短请求演绎成工作计划、**派工/路由阶段不读实现细节**（审计与质检席按三层验证工作、高风险亲读 diff 是有意例外）、不把 worker 的问题翻译成自己的技术决策、不跟随上下文引用自己调查阻塞；
- 重派必带 recovery note："先查目录/git 历史/已有产物，再重复任何外部动作"；429 瞬断优先 `resume_from` 续同会话（仅限确认旧会话仍存活时，否则 fresh——与派工纪律第 10 条共存）。

---

## 10. Git 提交与推送（生产纪律）

| 项 | 约定 |
|---|---|
| 远程 | `origin`（github）、`gitee`、`upstream`（SMB 共享基线 `\\192.168.1.222\程序开发\grok-build-upstream`）。⚠️ origin 与 gitee 均为 **PUBLIC**（软件对外公开即此状态）；文档私有库是另一个仓库，勿混 |
| GitHub 网络分流 | origin 推送走首尔 SSH 隧道（git 已配域名级代理 socks5://127.0.0.1:1080，仅 github.com 走；gitee 等原网络直连）。隧道计划任务 `QidiSeoulProxy` 常驻；**掉线修复：`Start-ScheduledTask -TaskName "QidiSeoulProxy"`**（port 1080 不通即掉线）。另注意：**并行会话会在同一分支落 commit——推送前 `git log` 核对，勿 revert 他人提交** |
| 默认推送 | **双推 `origin` + `gitee`（仅限代码）**；worktree 分支用 `git push <remote> feat/xxx:main` 直推 main。**文档永不进本仓库双推面**（§3） |
| 可见性闸门 | 每次会话首次推送前、以及任何远程配置变更后，跑 `curl.exe -s https://api.github.com/repos/qidiai/qidicode` 与 gitee 对应 API 确认可见性与预期一致（**若返回 private 或仓库消失，停止推送并报告**） |
| 提交权 | 编码手/子代理禁止 commit；指挥官质检通过后统一提交 |
| 提交信息 | `<类型>: <摘要>` + 正文列要点（orchestra 战报格式，见 git log） |
| 密钥扫描 | pre-commit 钩子已生效（`core.hooksPath` 指向 `pre-commit-secret-check` 技能的 hooks 目录，提交时自动扫描）。中文路径漏扫已修（`-z` 取原始字节 + fail-closed）。注意 hooksPath 生效后 `.git/hooks/` 整体失效（含原 post-commit tracker）；目录内另有 4 个 Git LFS 钩子勿误删。敏感提交前仍建议手动复跑 `secret-scan` 兜底 |

---

## 11. 环境硬约束（本机实测，新会话必读）

1. **`rg` 已装**（`%USERPROFILE%\.cargo\bin`，启动期 PATH 内免重启），内置 grep 实测可用；`git grep` 只搜已跟踪文件——查"某处没调用"慎用，未跟踪文件是它的盲区
2. **工具层 shell 是 Git Bash**（`QIDI_SHELL=bash`）——工具调用里跑 bash 语法（`&&`/管道/循环可用）；仅当显式 `QIDI_SHELL=powershell` 才用 PS 规则（PS 不支持 `&&`；控制台中文乱码用 `Get-Content -Encoding UTF8`）
3. **禁止递归扫描**：`target/`、`mem-log/`、`tmp_relay/`、`C:\Users\ASUS\.qidi\sessions\`（2026-11-14 实测 84,970 个文件）——都会卡死。会话压缩阈值默认 **85%**（env `QIDI_AUTO_COMPACT_THRESHOLD_PERCENT` > 用户 config > 服务端下发 > 默认）；1M 窗口模型要到 ~85 万 token 才触发。会话归档用 junction 模式（7 天未活动 `Move-Item` 到 `E:\qidi-sessions-archive\<项目>\` + `mklink /J` 回填）
4. `Format-Table` 输出有缓冲错位——重要判断以具体值/行号为准，勿凭表格位置
5. `read_file` 只能读 workspace 内文件（C 盘日志用终端 `-Encoding UTF8` 读）
6. 机器上有 25+ 常驻 python/node 进程（用户其它会话的活）——**绝不擅自杀进程**
7. `G:\quant-platform\` 是 G 盘根的独立项目（另一会话在用）：勿动其文件、勿杀其进程
8. 后台任务输出常延迟/丢失——**以日志文件为准**（`G:\qidi-clean.log`、`G:\qidi-release-build*.log`；exe 备份 `G:\qidi-exe-backup\`）
9. **GPU 服务已不自启**：跑 OCR 类技能或出图前先确认端口在线（OCR → `powershell -File C:\hyocr\start_hyocr_cuda.ps1`；出图 → `F:\AI\ComfyUI\start_comfyui.ps1`），用完跑 stop 脚本释放显存
10. **远控唯一入口 = 自建 RustDesk**（ToDesk/AweSun 已彻底卸载）。自建中继 `111.231.166.204`（21115–21119 与 8443 对外开放，21114 被防火墙挡掉无害）；**台式机 ID 非常量，连接前以台式机 `rustdesk --get-id` 实况为准**；排障 `ssh ubuntu@111.231.166.204` 看 `journalctl -u rustdesk-hbbs`
11. Intel 核显驱动 31.0.101.2141（2026-09-30 更新，修 0x10E 蓝屏）；再遇蓝屏先查 `C:\Windows\Minidump\`（已装 WinDbg）
12. **ant-ling（Ling 系）按 IP 限流 2 QPS，多配 key 无效；不要再给 429 加"换 key 重试"**（中转已配 401/402/403 才重试，429 直报）。**派编码手别选 Ling 系**（47K token 首轮 prompt 必被 TPM 拒，3 连败实测）
13. **台式机（192.168.1.222）显示**：GTX 660 + 1366x768 经 DVI-I→VGA 模拟线，EDID 读不到；在位解法 `/etc/X11/xorg.conf.d/10-nvidia-dvi-fix.conf` 手写 Modeline `1360x768_60.00` + 两处 `monitors.xml` 钉住（**1366 字宽会被拒，1360 才是工厂时序**）；根治=换 DVI-D 数字线
14. **upstream（SMB 基线）**：`git fetch` 会报 shallow roots 错误，读上游改用直读 `git --git-dir='\\...\grok-build-upstream\.git' log/diff`；上游是低频情报参考源、**非合并目标**（分叉已深，仅安全类修复值得定期扫一眼）
15. **⚠️ headless 浏览器会话会泄漏**：内置 `browser_*` 给每个用过的 qidi 进程留孤儿 headless Edge（~0.5-1.2GB/会话；前科：33 小时攒 89 进程/9.2GB 把 16GB 吃到卡死）。**用完浏览器工具的任务，会话结束前必清理**（只匹配 `qidi-browser-` 精确杀，勿按 `msedge.exe` 乱杀用户窗口）：
    ```powershell
    Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -match 'qidi-browser-' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
    Get-ChildItem "$env:TEMP\qidi-browser-*" -Directory -EA SilentlyContinue | Remove-Item -Recurse -Force
    ```
16. **sccache 会污染 target 缓存**（服务挂掉后经它包装的 rustc 产出坏元数据，报 `E0460` 或 sccache 错）——**解药 `$env:RUSTC_WRAPPER=''` 禁用后增量重编**；多轮审计/长任务中 sccache 反复崩是本机常态，长编译起手就禁
17. **⚠️ 经 `run_terminal_command` 启动的常驻/GUI 进程会被连带回收**（每条终端命令都在 Job Object 里，**调用返回即终止全部子孙进程，无宽限期**；实证三次）。**`nohup`/`&`/`Start-Process` 全部无效**——唯一可靠解法是 WMI 在 Job 外创建进程：
    ```powershell
    $cls = [WMIClass]'root\cimv2:Win32_Process'
    $res = $cls.Create('<完整命令行>', '<工作目录>')   # ReturnValue=0 即成
    ```
    注意必须走 `[WMIClass]` 而非 CIM cmdlet（PS 5.1 传 `ProcessStartupInformation` 会报 CimType 错）；WMI 进程继承不到当前 shell 环境变量，路径写绝对路径；起 GUI 后跨调用探活才算真 Detached

---

## 12. 构建与测试

| 操作 | 命令 | 耗时/备注 |
|---|---|---|
| 出产品 exe | `cargo build --release -p cf-pager-bin --bin qidi -j 4` | 冷 30-90 分钟；**运行中的 qidi.exe 无法覆盖 → 先改名旧 exe**。当前在位 `0.1.220-alpha.4 (25299d4f)`。长构建用 WMI 在 Job 外起（§11.17；`nohup`/`&` 无效） |
| cf-memory 测试 | `cargo test -p cf-memory --lib` | ~2-10 分钟 |
| **cf-shell 测试** | `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 cargo test -p cf-shell --lib -j 4 -- --skip <清单>`（Git Bash 写法） | 热缓存 ~2.5–3 分钟。`DEBUG=0` 是 OOM 解药（G 盘 target 直跑必 OOM）。**17 项既有环境失败按名跳过、勿当回归上报**：`cli_models::tests::resolve_*` 全组、`auth_method::...enterprise_byok...`、`agent::config::...has_own_credentials...`、`acp_session::...persist_ack_waits...`（栈溢出会中断整个 harness）、`drain_finished_thread_returns_immediately` 等。两个易踩点：① `--skip` 必须用 `--` 分隔；② shell 是 Git Bash，`$env:` 写法不生效 |
| cf-chat-state 测试 | `cargo test -p cf-chat-state --lib`（G 盘直跑） | 冷编 ~21 分钟；若链接挂起（link.exe 零 I/O 冻结）改 C 盘热 target |
| **cf-pager 测试** | 同 cf-shell 的 C 盘热 target 方案，加 `QIDI_FORCE_LEGACY_CONSOLE=0` | G 盘冷链 >90 分钟（pdb 链接瓶颈）；既有 flaky `needs_animation_gates_prompt_history_tick_delivery` 隔离重跑即过 |
| 快速全局校验 | `cargo check --workspace` | 0 errors 为过 |
| macOS 构建 | `.github/workflows/ci.yml` 的 macos-build job（直推 main 触发） | aarch64 产物挂 artifact；依赖 cfg 不得比代码使用面窄 |
| ai-bridge | Hub `http://127.0.0.1:9800`（token=环境变量 `AI_BRIDGE_TOKEN`） | claude-code/opencode 适配器 stdin 传参；**dispatch 空返回≠成功**，长任务静默失败（`input:N,output:0` 即假成功），只认盘上产物 + git status；hub 挂用 WMI 拉起 |
| playwright | MCP 25 工具 + 内置 5 `browser_*` | **双上下文陷阱：MCP 面与内置面操作两个隔离的浏览器上下文，严禁混用**；用完按 §11.15 清理 |

**磁盘清理硬性规则（2026-10-10 事故后强制）**：① "清 X"一律写 `cargo clean -p <crate>`；② 删任何目录前先列内容确认无用户文件（发现 §6 列名文件立即排除并上报）；③ 编码手任务书的磁盘清理指令必须附带排除清单；④ 违反后果=不可恢复丢失（不走回收站）。

**C 盘热 target 纪律**：`C:\qidi-cfshell-test` 会无界增长（历史最高 72.1GB，`incremental/` 占 65% 是精准清理首选；**2026-11-22 实测 30GB**）→ 每次跑前看 C 盘余量，**低于 ~20GB 先清**（纯构建产物可整目录删，但删 `incremental/` 即可精准回收且不动 deps 热缓存）。

**P1 缺陷台账**（2026-10-19 发现）：五项全部已修（grep 静默返空→错误可见化；冒号族广告即败→registry 归一；headless `--worktree` 静默失效→显式报错；`capability_mode` 不禁 write→`allows_write()` 根治；headless 浏览器泄漏→进程树清理）。

### 12.1 Windows 进程树观测三事实（写进程类测试必读）

1. `/proc/<pid>/cmdline` 的匹配只能看到第一段——特征串要挂在最终 exec 进程自己的 argv 上；
2. Windows 上不能从 Rust 直接 `read_dir("/proc")`（`cygpath -w` 不做映射）——必须经 Git Bash 跑；
3. kill 后进程表消失是 0 ms——不需要长轮询（≤2s 足够）；幸存判定只认"杀前已存在的 pid"（杀后短窗口有扫描 shell 自命中）。

---

## 13. 工具链与 shell（2026-11-03，立项 v3）

### 13.1 工具状态

| 状态 | 工具 |
|---|---|
| ✅ 真可用 | `git` `gh` `python` `node` `cargo` `rustc` `tar` `tree` `ssh` `scp` `docker` `kubectl` |
| ✅ 已装 | `rg`（`.cargo\bin`）、`.shims` 20 个第三方 shim（jq/xxd/sha256sum/base64/sed/awk/diff/file/unzip/patch/perl/openssl/cygpath 等）+ 6 个 qidi 启动包装器 |
| ⚠️ 别名陷阱 | `curl` 必须写 `curl.exe`；`wget` 不存在（只有 PS 别名）；`bash` 裸名落入 WSL 启动器会卡住 |
| ❌ 仍缺 | `fd` `sqlite3` `7z` `uv` `bat` `delta` `pnpm`（11-22 实测缺；克隆 ADM 需先 `npm i -g pnpm`）——非阻塞项 |

### 13.2 shell 选择

`QIDI_SHELL` 可切换工具层 shell：`bash`/`gitbash`（已设，不加载 profile）/`pwsh`/`powershell`（写 `powershell.exe` 带 `.exe` 会落 unknown 分支）/`cmd`。Git Bash 分支已预设 `MSYS_NO_PATHCONV=1` 与 `MSYS2_ARG_CONV_EXCL=*`，Windows 路径不被转换。用 bash 的原因：PS 5.1 不支持 `&&`、别名阴影严重、双引号内 `$()` 会展开。

### 13.3 已知坑（踩过才写）

| 坑 | 正确做法 |
|---|---|
| `setx PATH` | User PATH 已 1327 字符，setx 有 1024/2048 截断风险且**静默损坏**——用 `[Environment]::SetEnvironmentVariable(...,'User')`，改前备份、改后回读 |
| 整目录入 PATH | 会把 `link.exe` 带进来，cargo 链接直接失败且难定位——只用精选 `.shims`，排除 `link/find/sort/tar/gzip/ssh` |
| 子进程环境变量 | 改环境变量后运行中的进程看不到（继承启动期环境块）——需重启；免重启只能用已在启动期 PATH 内的目录 |
| 主会话读图 | 主会话模型不支持视觉——派视觉席**抄录**（只转录像素里的文字与缺陷，不让视觉模型下"合格与否"结论）；**第一优先级 `agnes-2.5-flash` 会虚构内容**（实测对同一批图报出生成脚本里不存在的字符串），首选 `codely-vl` 等真视觉模型并要求"看不清就写看不清"；以生成脚本源码 + matplotlib 缺字告警数作硬证据 |

### 13.4 回滚

`rg`：删 `%USERPROFILE%\.cargo\bin\rg.exe`；`.shims`：删目录 + 从 User PATH 移除（需重启）；`QIDI_SHELL`：`[Environment]::SetEnvironmentVariable('QIDI_SHELL',$null,'User')`（需重启）。PATH 备份在 `%USERPROFILE%\path-backup-*.txt`。
