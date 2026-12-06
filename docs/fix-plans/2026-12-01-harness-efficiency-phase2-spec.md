# qidicode Harness 效率 Phase 2 实现规格（2026-12-01）

> 状态：规格草案，待独立复审。
> 目标：把 ADM 的优势拆成 qidicode 可实现、可验收的 Rust harness 机制；不改变模型默认推理强度，不重启通用 B2 receipt，不盲目复制 ADM 参数。

## 1. 目标与非目标

### 1.1 目标

1. 降低工具结果进入上下文后的**重复计费与上下文回放**。
2. 减少仓库探索的模型循环与工具次数。
3. 为长任务增加**证据充分后的停止与最终 consolidation**。
4. 确保效率改动不削弱既有权限规则，并与独立 P0 规格保持接口兼容。
5. 所有新模型可见行为先 opt-in，用同任务 A/B 数据决定默认状态。

### 1.2 非目标

- 不把 `reasoning_effort=none` 当优化手段；实测已证明它增加循环与总 token。
- 不重启已删除的通用模型可见 receipt / B2 full/report。
- 不让向量模型成为唯一检索器；FTS/规则/实体优先，向量可选。
- 不为小输出调用 LLM、embedding 或额外子代理。
- 不新建顶层目录；实现落在现有 `cf-tools`、`cf-chat-state`、`cf-shell`、`cf-memory`、`cf-workspace`、`cf-sandbox`。
- 权限效果边界拆为独立 P0 规格 `docs/fix-plans/2026-12-01-permission-effect-boundary-p0-spec.md`，不与效率 A/B 捆绑。

## 2. 实测基线

同模型 `sensenova-6.8-flash-lite-222`、同 ADM prompt、同修正沙箱：

| 组 | 模型调用 | 工具调用 | 总 token | 墙钟 | 产物 |
|---|---:|---:|---:|---:|---:|
| ADM | 13 | 27 | 589,061 | 786.2s¹ | 110 行 / 10.2KB |
| qidicode CLI medium | 18 | 53 | 1,151,013 | 336.5s | 193 行 / 16.0KB |
| qidicode CLI none | 24 | 48 | 1,365,736 | 297.0s | 258 行 / 19.0KB |
| qidicode general-purpose 子代理 | 26 | 55 | N/A | 472.9s | 233 行 / 16.5KB |

¹ ADM 含一次约 609s 卡住；剔除后活跃时间约 177s。

基准验收目标（仅针对该仓库分析/AGENTS.md 任务）：

```text
模型调用 ≤15
工具调用 ≤30
总 token ≤800,000
产物 ≤150 行
P0 验收矩阵内权限绕过 = 0（userland 效果检查口径，非绝对安全边界）
成功率 / 错误召回 / 返工率不下降
```

目标来源：ADM 13 次调用是 n=1 参考，不是统计基线；正式门以 15 对实验的 median 为准，mean/p95 同时报告。

## 3. 现状地图

### 3.1 工具结果主路径

```text
Tool::run
  → FinalizedToolset::finalize_output
  → ToolRunResult { output, prompt_text }
  → handle_bridge_tool_success
  → ConversationItem::ToolResult
  → ChatState.push_tool_result
  → ConversationRequest
  → sampler/provider
```

关键锚点：

- 并行工具批次：`cf-shell/src/session/acp_session_impl/tool_calls.rs:523-628`
- 原始 dispatch：`tool_dispatch.rs:26-97`
- 输出统一收口：`cf-tools/src/registry/types.rs:1753-1809,1899-1947`
- 成功结果转会话：`tool_calls.rs:2230-2418`
- 请求装配：`cf-chat-state/src/actor/request_builder.rs:137-249`

### 3.2 已有积木

| 能力 | 现状 | 复用方式 |
|---|---|---|
| `list_dir` 子树摘要 | 默认开启，按文件数/扩展名摘要 | 扩展 `view="repo"`，不新增工具 |
| symbol / LSP | 已实现，默认关闭；symbol 有 8000 文件闸门；LSP 默认值见 `cf-shell/src/agent/config.rs:2268-2278` resolver | 仓库地图不依赖它们，后续可按需开启 |
| `cf-memory` | FTS5 BM25 + 可选 sqlite-vec、chunk hash、行范围、source weight | 复用作 evidence 检索引擎 |
| `session_search.sqlite` | 索引 prompt/assistant/tool 元数据，不索引 tool output | 复用后台索引管理，不直接当 evidence 全文索引 |
| compaction segments | `compaction/segment_*.md + INDEX.md`；transcript 指针可选，部分路径为 `None` | 作为历史归档参考，不替代 tool evidence |
| payload tap | 默认关闭，已有字节/token 分账、前缀哈希、对账 | 保留为深度诊断；Phase 0 另加低成本 always-on 聚合计数 |
| B1 terminal capture | 已产生 hash/completeness/omitted ranges/error windows | 在 `BashOutput` 构造前保留，避免证据丢失 |

### 3.3 关键缺口

1. 没有统一的工具结果入口压缩/归档层；截断分散在 read_file、Bash、MCP、web_fetch。
2. `read_file` 并行批次没有聚合预算；单次默认 1000 行 / 约 25k tokens（CJK-aware 估算器），一批大文件可新增约 100k tokens。
3. `SKILL.md` 绕开限流；PDF/PPTX 在 token 检查前返回。
4. 请求剪枝 50% 闸门使用 `state.total_tokens`，**不包含刚 push 的 `estimated_tokens_since_model`**。
5. Bash spill 指针会诱发二次 `read_file`，B2-REPORT 已实证轮次与 token 反增。
6. 普通会话没有任务级停止条件和最终 consolidation；`/goal` 才有 closing summarizer。
7. `Edit(**/AGENTS.md)` 只挡直接文件工具；Python/Node/PowerShell 可经 terminal 绕过，Windows sandbox 又不提供文件系统隔离。

### 3.4 术语

| 术语 | 含义 |
|---|---|
| raw output | 工具执行原始输出，供 ACP/UI/hooks 使用 |
| prompt_text | 实际进入模型上下文的工具结果文本 |
| CCO | 远程/gRPC `TypedToolOutput` 轨，本规格 Phase 2 不改 |
| evidence | raw output 的内容寻址归档 + locator/hash/range |
| reducer | 将大工具结果变成有界摘要的确定性组件 |

---

## 4. 总体架构

```text
tool result
  ├─ small ─────────────────────────────→ legacy passthrough
  └─ large
      ├─ raw evidence sidecar（hash / range / completeness）
      ├─ deterministic reducer（cargo test / git diff / grep / ls）
      │    ├─ high confidence & meaningful gain → summary + evidence_ref
      │    └─ low confidence / no gain ───────→ legacy passthrough
      └─ unstructured long text
           ├─ head / tail / signal lines
           └─ evidence_ref（有界 read/search）

request builder
  ├─ aggregate tool-result budget
  ├─ prune gate uses total + since-model estimate
  └─ stable prefix / recent turns / error evidence protected

repo exploration
  ├─ list_dir(view="repo") 一次生成地图
  ├─ grep 收窄
  └─ read_files / read_file 只读证据范围

task completion
  ├─ evidence sufficiency / no-progress stop
  └─ same-session consolidation + deterministic validator
```

## 5. Phase 0：只加观测与修正明显闸门

### 5.1 raw vs model-visible 计量

在 `dispatch_tool` 后记录 raw，在 `handle_bridge_tool_success` 后记录 final：

```text
raw_bytes
raw_tokens_estimated
model_visible_bytes
model_visible_tokens_estimated
saved_bytes
reducer_decision: passthrough|deterministic|bounded|fallback
fallback_reason: closed enum
evidence_id: Option<String>
```

要求：

- always-on 聚合计数，不开全量 payload tap。
- 不记录 receipt/prompt 原文到成本事件。
- 复用 `cf-token-estimation`，CJK/字节口径与现有估算器一致。
- `/usage session` 增加工具结果 token 总量、缓存命中率、TTLB（与 Phase 2A 合并）。

### 5.2 修正 prune gate

`request_builder.rs` 的 `should_prune` 改为使用：

```text
state.total_tokens + state.estimated_tokens_since_model
```

或由 ChatState 提供等价 `effective_request_tokens()`。

验收：

- 新 push 的工具结果立即参与 50% 剪枝判断。
- 最近 N 轮、错误证据、protected anchors 不被误剪。
- disabled/batched 模式行为不变。

### 5.3 B1 capture 交接

- 在 `bash/mod.rs:2263-2284` 构造 `BashOutput` 前保留 `TerminalRunResult.capture`。
- evidence sidecar 记录完整 retained file 与 64MiB 截断后的诚实区别。
- 模型可见文本不变；ACP/UI/hooks 仍拿原始 output。

### 5.4 Phase 0 验收

- 同一任务可打印 raw/model-visible/saved 三栏账本。
- prune gate 回归测试覆盖“大工具结果刚 push”的场景。
- B1 capture 不再在 BashOutput 边界丢失。
- 无新增模型可见格式；prune gate 修正属 bug fix，会提前触发剪枝。A/B 中把 prune 修正作为所有臂共同的前置基线，并为旧 `total_tokens`-only 路径保留直接单测。

## 6. Phase 1：仓库地图与批量读取

### 6.1 MVP：扩展 `list_dir`，不新增工具

Schema：

```json
{
  "target_directory": ".",
  "view": "tree | repo"
}
```

- `view` 默认 `tree`，现有输出字节兼容。
- 实验开关 `QIDI_REPO_MAP` / `[features] repo_map`，默认 false。
- `repo` 初始预算：约 6000 chars、depth 4、最多 400 dirs；参数必须用实测校准。
- 不读文件正文、不启动 graph/LSP、不调用 LLM。

`repo` 输出包含：

- 入口文件：`README*`、`AGENTS.md`、`Cargo.toml`、`package.json`、`pyproject.toml`、`go.mod`、`Makefile` 等。
- 顶层目录：文件数、扩展名 top-3、source/test/docs 标记。
- 源码目录再展开一层；source hotspots 按文件数，不按 mtime。
- 明确 `truncated`、`omitted_dirs`、`omitted_files`。
- 非 git 仓库、hidden、gitignore、Windows 路径分隔符都有确定性回退。

Prompt 只加一条短纪律：

> 对不熟悉仓库，先调用一次 `list_dir(view="repo")`；随后用 grep 收窄，只读证据所在范围。除非任务范围变化，不重复生成地图。

### 6.2 独立实验臂：`read_files`

仅在地图证明仍有大量单文件读取时实现：

- 最多 8 文件、总 32KB、单文件 8KB。
- 保留行号、逐文件错误、总预算与截断标记。
- 有界并发；不把内部顺序 `workspace.get_files` 原样暴露。
- 新工具会增 schema/prefix 成本，必须过 7000/8500 预算门。

### 6.3 Phase 1 验收

- fixture golden map；gitignore/hidden/large dir/truncation；Windows 路径；非 git 回退。
- 与现有 `list_dir` 输出兼容。
- 单独 A/B：只开 repo map，不捆绑 reducer/consolidation。
- 目标：工具调用下降 ≥30%，模型调用不升，质量不降。

### 6.4 Phase 1.5：特殊文件 token 上限

- `SKILL.md`：cap + 明确 `shown/total/next` 标记，或转 Essential 投影；不得无限注入。
- PDF/PPTX：抽取后统一应用 token cap；超限返回有界预览与续读范围。
- 该切片独立开关、独立 A/B，不与 repo map 捆绑。

## 7. Phase 2：工具特异性 reducer + evidence

实验开关：`QIDI_TOOL_RESULT_REDUCER` / `[features] tool_result_reducer`，默认 false；关闭时 `prompt_text` 字节级回到 legacy。

### 7.1 透传与摘要规则

- 小输出（初始 ≤2KB，待 qidicode 实测校准）原样透传。
- 大输出先确定性 reducer；不为常见工具调用 LLM。
- 低置信度、摘要失败、超时、收益不足（初始 10%，待校准）→ legacy 透传或确定性截断，禁止空结果；所有截断分支必须带 marker + locator/evidence_id。

首批 reducer：

| 工具/命令 | 摘要内容 |
|---|---|
| `cargo test` | 退出码、通过/失败数、失败用例、关键 error window |
| `git diff` | 文件列表、统计、关键 hunk |
| `grep` | 匹配行/数量、上下文、截断标记 |
| `ls` / 小输出 | 透传或极简摘要 |
| unstructured 长日志 | head/tail/signal lines + evidence_ref |

### 7.2 模型可见与原始输出分轨

- Phase 2 只修改本地 dispatch 路径的 `prompt_text` / `ConversationItem`。
- ACP、UI、hooks 继续拿 `result.output` 原始输出。
- CCO（远程/gRPC `TypedToolOutput` 轨）保持原始，不在本轮 A/B 范围。
- 增加钉住测试：reducer 开关开/关时，CCO 字节不变。

### 7.3 evidence store

- raw blob 放 session/content-addressed store，key 为 sha256。
- 稳定 `evidence_id = ev_<hash>`。
- 元数据：tool、session、byte/line ranges、completeness、created_at、hash。
- 与 `cf-memory` 共用 chunker/FTS 代码，但使用**独立 evidence 库**；`--no-memory` 下必须可用。
- 定义 retention 与总容量上限；raw blob 仅本地存储，敏感内容按 `cf-secrets` 或明确访问控制处理。
- 归档写失败不阻塞工具：标记 `evidence_unavailable`，保留 legacy 输出。

### 7.4 有界读取

```text
read_evidence(evidence_id, start, end, max_bytes)
search_evidence(query, top_k, max_bytes)
```

- `read_evidence` 默认 8KB、硬上限 32KB。
- `search_evidence` top_k ≤5、总预算 ≤16KB。
- 返回 `shown/total/next_range`，禁止静默截断。
- 不把原始路径/hash/omitted ranges 默认塞进 prompt，只给稳定 evidence id。
- `read_evidence` / `search_evidence` / `list_dir.view` 必须过 7000/8500 schema/prefix 预算门；优先在存在 evidence 时懒暴露工具，避免全体会话固定前缀增长。

### 7.5 Phase 2 验收

- 摘要漏关键错误一票否决：signal 行保留 + evidence fallback + 低置信透传。
- evidence read 次数与平均读取字节纳入指标。
- 增加第二任务族：修复一个失败 `cargo test` 并产出 diff；AGENTS.md 任务与失败测试任务分别设门。
- A/B 按 `reducer_decision` 分桶，单列每个 reducer 的命中次数、token 节省、signal 保留率。
- 目标：总 token 下降 ≥20%，模型调用不升，错误召回不降。

## 8. Phase 3：停止条件与最终 consolidation

实验开关：`QIDI_TASK_CONSOLIDATION` / `[features] task_consolidation`，默认 false；关闭时保持 legacy 结束行为。

### 8.1 证据充分停止

普通任务增加轻量停止判据：

- 连续两轮搜索没有新增候选路径/符号/证据（机械可判定）。
- “每个验收项至少有一手锚点”作为 consolidation 后 validator 的终检，不作为前置触发器。

满足停止判据后进入 consolidation，不再广泛探索。`/goal` 的 no-progress 与 closing summarizer 可复用设计，但不要求用户进入 goal 模式。

### 8.2 同会话 consolidation

- 默认同会话完成：连续两轮无新证据后，在末轮注入 consolidation 指令，不额外 spawn、不额外增加模型调用。
- 输入只含已收集证据与当前草稿，不重新读取全仓。
- 输出契约：任务特定 cap；AGENTS.md 任务 ≤150 行。
- 必须包含：文档入口、关键命令、红线、常见任务入口。
- 禁止把沙箱缺件、临时探针、未验证推测写成事实。
- consolidation 失败 fail-open，保留原草稿。

### 8.3 确定性 validator

对文档类任务增加可跑检查：

- 行数/字节 cap；
- 引用的路径存在；
- 无 `probe`/临时文件残留；
- 关键章节存在；
- 可选：每个命令能在配置文件/脚本中找到来源。

### 8.4 Phase 3 验收

- 产物 ≤150 行且质量不低于基线。
- 模型调用 ≤ baseline +1，且 token/轮次净收益为正；默认路径不增加调用。
- 单独 A/B，避免与 reducer 归因混杂。

## 9. P0 依赖：权限效果边界

权限线已拆为独立规格：`docs/fix-plans/2026-12-01-permission-effect-boundary-p0-spec.md`。

本效率规格不把 userland 权限规则当安全边界，也不以效率 A/B 作为权限修复的前置条件。P0 必须独立覆盖 ApplyPatch、直接工具路径变体、terminal 解释器、子代理 Ask、全平台 sandbox fail-closed 与审计事件。

## 10. 实验与发布

### 10.1 分臂 A/B

同一模型、prompt、沙箱，每次只开一个变量：

1. baseline
2. repo map
3. special-file caps（Phase 1.5）
4. tool reducers + evidence
5. consolidation

实验按“臂 × 任务族”矩阵执行：

| 任务族 | 主要验收 |
|---|---|
| 仓库分析 / AGENTS.md | 调用 ≤15、工具 ≤30、总 token ≤80 万、产物 ≤150 行 |
| 失败测试修复 + diff | 修复成功率、diff 正确性、调用/token 不升、signal 保留 |

15 对起步；记录 mean/median/p95，不只报单点。

Phase 0 的 prune gate 修正作为所有臂共同前置基线，不单独作为一个实验臂；A/B 报告必须注明基线 commit。

### 10.2 指标

- total tokens、model requests、interaction rounds、tool calls；
- wall time、TTFB、TTLB；
- cache hit、fixed prefix tokens；
- raw/model-visible/saved bytes；
- evidence read 次数与平均读取字节；
- success/rework、error-window 召回率、产物行数/字节。

### 10.3 Go / No-Go

Go 条件：

- 仓库分析任务门：调用 ≤15、工具 ≤30、总 token ≤80 万、产物 ≤150 行。
- 失败测试修复任务门：修复成功、diff 正确、调用/token 不升、错误 signal 不丢。
- §7.5 的 token 下降 ≥20% 按任务族与 `reducer_decision` 分桶分别评估。
- 成功率/返工不降，错误召回不降。
- 墙钟中位数 ≤+5%。
- P0 规格验收矩阵内无已知绕过，且无安全/错误检测回归；userland 效果检查不宣称绝对边界。

任一安全/错误检测回归一票否决。No-Go 则保持 opt-in 或整体回退，不“先默认再观察”。

## 11. 测试矩阵

| 层 | 必测 |
|---|---|
| repo map | golden、gitignore、hidden、large dir、truncation、Windows 路径、非 git |
| read_files | 总预算、逐文件错误、行号、有界并发、部分成功 |
| reducer | cargo test/git diff/grep/ls fixtures、低置信透传、signal 保留、失败降级 |
| evidence | hash 稳定、range 正确、shown/total/next_range、写失败 fail-open、访问控制 |
| request builder | prune gate 包含 since-model、最近轮/错误证据保护、disabled 兼容 |
| consolidation | 行数 cap、路径存在、无临时残留、失败 fail-open |
| permission | 由独立 P0 规格验收；本规格只验证效率改动不削弱既有规则 |
| schema/prefix | 新工具/参数过后预算门；list_dir tree 模式字节兼容 |

## 12. 风险与回退

| 风险 | 控制 |
|---|---|
| 摘要漏关键错误 | signal 行 + evidence fallback + 低置信透传 |
| 模型回读证据导致轮次反增 | 有界 read/search；摘要必须含决策所需信息 |
| repo map 过期/噪声 | 每请求生成、不依赖 mtime、明确 truncated |
| 权限误拦 | scoped approval、只读命令证明、审计告警 |
| Windows 无真实 sandbox |  transitional fail-closed；不宣称 userland 规则是安全边界 |
| 复杂度失控 | 分阶段、独立开关、独立 A/B、可整体回退 |

## 13. 待定问题

1. repo map 验证收益后，是否默认开启，还是继续按 agent/task 类型 opt-in？
2. `read_files` 是新工具还是扩 `read_file` 数组参数？建议先测 repo map，再决定。
3. consolidation 的通用 cap 如何按任务类型配置？建议 agent frontmatter + 任务级覆盖。
4. P0 敏感路径写 broker 已定为独立权限 actor；具体接口由 P0 规格评审确定。

## 14. Definition of Done

- Phase 0 为 always-on 观测 + bug fix；Phase 1–3（含 1.5）每阶段有独立开关、测试、A/B 报告与回退路径。
- 基准任务达到 §2 目标，且质量/安全不回归。
- P0 权限矩阵按独立规格全绿；Windows 不再静默以“strict/read-only”名义 unsandboxed 运行。
- 迭代文档与证据目录同步更新。
