# Goal 私有共享黑板（轻量版本 + 分支合并）设计方案

> 日期：2026-12-24
> 状态：已批准，待实施
> 目标：给 goal 模式的多个智能体提供项目内共享黑板，借用 git 的版本/分支/合并语义；goal 彻底完成后黑板自动失效，不写入全局记忆。

## 1. 背景与动机

当前多智能体协作是星形主从：

- 主智能体通过 `spawn_subagent` 派生子智能体，子智能体之间没有直接通信；
- 已有 `/flush` + 记忆库是**异步、全局/工作区级**的共享记忆，内容是模型摘要，范围过大、有损耗，不适合做 goal 内的精确交接；
- goal 验证阶段（skeptic/verifier panel）靠父级把 `prior_gaps` 拼进 prompt，并约定读 `implementer_scratch_dir`，缺少结构化共享状态。

问题：并行子代理重复探索、中间结论随子代理结束丢失、验证者拿不到实现者完整证据、主智能体反复把上下文抄进每个 prompt。

## 2. 目标与非目标

### 目标

1. goal 内所有主/子智能体共享一块**结构化黑板**（key→条目）。
2. 黑板带轻量版本控制：追加事件日志、子代理分支、三方合并、diff、回滚。
3. 并行写入冲突显式暴露，不静默覆盖。
4. 黑板生命周期绑定 goal：goal 彻底完成后自动删除，不污染全局记忆。
5. 复用现有基础设施：goal scratch 目录、工具注册与权限、子代理 coordinator、goal 面板。

### 非目标

- 不引入真实 git 仓库或外部 git 进程。
- 不做实时消息通道/强同步等待（黑板是异步共享状态）。
- 不自动写入 `~/.qidi/memory/`，不进入全局记忆索引。
- 不存放大文件，只存路径指针。
- 首版不做 UI 实时推送；可视化可后续复用 goal 面板。

## 3. 生命周期与隔离

- 黑板根目录：`<goal_scratch_root>/blackboard/`，与 `implementer/`、`skeptic-<idx>/` 并列。
- 隔离键：每个 goal 有自己的 `verifier_id` / `goal_id`，`goal_scratch_root(verifier_id)` 天然按 goal 隔离；新建 goal 得到空黑板。
- 创建：goal 创建或从快照恢复时，随 `ensure_goal_scratch_root()` 一起建立（目录权限与 scratch root 一致，仅属主可访问）。
- 暂停/恢复：`GoalStatus` 的 paused 变体（`UserPaused` / `BackOffPaused` / `NoProgressPaused` / `InfraPaused` / `Blocked`）保留黑板内容；恢复后继续使用。
- 完成：`GoalTracker::complete()` 调用 `remove_scratch_root()`，整个黑板随 goal scratch 目录删除，实现“goal 完成即失效”；`GoalTracker::budget_limit()` 与 `GoalTracker::clear()` 同样调用 `remove_scratch_root()`，黑板一并失效（终端态，不可恢复）。
- 不写入全局记忆；如需沉淀最终结论，由主智能体在 goal 完成后手动 `/flush` 提炼。

现有代码锚点：

- `crates/codegen/cf-shell/src/session/goal_tracker.rs`
  - `goal_scratch_root()` / `ensure_goal_scratch_root()`：scratch 根目录与属主校验；
  - `implementer_scratch_dir()` / `skeptic_scratch_dir()`：现有共享/私有产物目录约定；
  - `GoalTracker::complete()`：完成时 `rescue_classifier_details()` + `remove_scratch_root()`；
  - `goal_dir()`：`<session_dir>/goal/`，存 `plan.md`、`plan.baseline.md`、`strategy.md`（不用于黑板）。
- `crates/codegen/cf-shell/src/agent/subagent/handle_request.rs`：子代理派生、prompt 组装、memory scope 注入。

## 4. 数据模型

### 4.1 事件（追加写）

每条写入是日志中的一行 JSON：

| 字段 | 类型 | 说明 |
|---|---|---|
| `rev` | string | 本分支内单调递增版本号（如 `0007`）或 `seq:hash` |
| `parent_rev` | string | 前一个版本号；分支首条指向基点 rev |
| `branch` | string | 分支 id：`main` 或子代理分支 id |
| `author` | string | 写入者会话 id / 子代理 id / 角色 |
| `ts` | string | UTC 时间戳 |
| `op` | enum | `set` / `delete` / `resolve` / `merge` |
| `key` | string | 条目唯一键，支持覆盖更新 |
| `kind` | enum | `finding` / `decision` / `todo` / `evidence` / `risk` / `gap` |
| `status` | enum | `open` / `verified` / `resolved` / `stale` |
| `body` | string | 简短结论（有长度上限） |
| `refs` | string[] | 关联 key 或文件路径（大产物只存指针） |

合并事件额外携带 `merge_base`、`merged_branch`、`result`（`clean` / `conflicts`）等字段。

### 4.2 当前状态

- 当前黑板状态 = 重放主分支事件日志得到的 `key → entry` 映射。
- 子代理视角 = 分支基点的主分支快照 + 自己的分支事件。
- 删除/解决也是事件，不物理删除历史。

### 4.3 条目约束

- `key` 建议按所有者命名空间：`impl/...`、`skeptic-0/...`、`main/...`，减少冲突。
- 单条 `body` 上限 **4096 字节**，单分支条目上限 **500 条**，总大小上限 **1 MiB**（集中常量定义）；超限时拒绝写入并返回明确错误，提示合并/清理。
- 大文件、日志、截图、报告写入 `implementer/` 或 `skeptic-N/`，黑板只存路径。

## 5. 存储布局

```
<goal_scratch_root>/blackboard/
  main.jsonl               # 主分支事件日志
  branches/<branch_id>.jsonl
  meta.json                # 分支基点、各分支 head、创建时间
```

- 每个分支只有一个写入者：`main` 只有主智能体写，子代理分支只有该子代理写，天然无并发写。
- 合并、回滚由主智能体在锁内执行（文件锁），防止跨进程/线程交错。
- 崩溃恢复：重放时忽略最后一行不完整/损坏记录；若 `meta.json` 缺失，可从日志重建 head。
- 目录沿用 scratch root 的安全校验（拒绝预置符号链接、文件占位、`..` 路径）。

## 6. 版本、分支与合并

### 6.1 分支创建

- `spawn_subagent` 成功时，记录当前 `main` head 为分支基点，创建 `branches/<branch_id>.jsonl` 并在 `meta.json` 登记。
- 分支 id 与子代理 id 绑定，便于追溯作者。

### 6.2 三方合并算法

合并 `branch` 到 `main` 时：

- `base` = 分支基点对应的 main 状态；
- `mine` = 当前 main 状态；
- `theirs` = 分支最终状态（base + 分支事件重放）。

逐 key 比较：

| 情况 | 处理 |
|---|---|
| 仅 mine 变更 | 保留 mine |
| 仅 theirs 变更 | 采用 theirs |
| 两边都变更为相同内容 | 视为无冲突，采用该内容 |
| 两边都变更为不同内容 | 冲突：保留双方值，返回冲突列表 |
| 一边删除、另一边修改 | 冲突：保留修改值与删除意图，返回冲突列表 |
| 两边都删除 | 删除 |

- 无冲突：自动应用并追加一条 `merge` 事件，更新 main head。
- 有冲突：**不自动覆盖**；冲突项进入返回结果，由主智能体选择保留哪边、重新 `write` 或显式解决。
- 合并结果包含：已合并条目数、跳过条目数、冲突列表（key、mine、theirs、base）。

### 6.3 diff 与回滚

- `blackboard_diff(branch)`：列出分支相对基点的新增/修改/删除/状态变化。
- `blackboard_rollback(rev)`：追加反向事件把 main 恢复到指定历史版本，不删除历史。
- 回滚只对主智能体开放。

## 7. 工具面与权限

### 7.1 子代理可用

- `blackboard_write`：写入/更新自己分支的 key；
- `blackboard_read`：读取 key（分支视角）；
- `blackboard_list`：列索引（key、kind、author、ts、status），支持按 kind/status 过滤；
- `blackboard_search`：按关键词查。

### 7.2 仅主智能体可用

- `blackboard_merge`：合并指定分支到 main，返回结果与冲突；
- `blackboard_diff`：查看分支差异；
- `blackboard_rollback`：回滚 main 到历史版本；
- 冲突解决：由主智能体在 main 上重新 `write` 或显式选边。

### 7.3 权限与限制

- 黑板工具注册在默认 toolset（含 concise / hashline 等派生 preset），但**每轮工具定义投影**（`cf-shell/src/session/acp_session_impl/sampler_turn.rs` 的 `turn_tool_defs`）按 `BlackboardHandle` 是否持有有效 access 过滤：无活跃 goal 的主会话、非 goal 子代理都看不到这些工具。`goal_enabled` 默认 true，不能仅靠它做可见性门控。
- `cf-agent/src/builder.rs` 增加 audience 兜底：`Subagent` audience 不暴露 `merge` / `diff` / `rollback`；`Primary` 保留。
- 子代理派生时在 `definition.tool_config` 补入黑板读写工具（若缺失），经 capability mode 过滤；只读子代理只能读。
- 权限校验在工具处理器内按 `BlackboardRole` 执行：`Main` 可写主分支并 merge/diff/rollback；`Subagent{branch}` 只能读写自己的分支，调用 merge/diff/rollback 返回明确错误。
- 路径校验复用 scratch root 的所有权与符号链接检查。
- 新增工具需落入 `ToolKind` 能力表：`cf-workspace/src/capability.rs` 的 `ALL_TOOL_KINDS` / `kind_allowed`、`cf-tools/src/registry/resident_set.rs`、`cf-tools/src/tool_taxonomy.rs`，保持编译期穷尽断言通过。

## 8. 与现有系统的集成

1. **Goal 创建/恢复**
   - 创建 goal 时建立 `blackboard/` 与空 `main.jsonl`、`meta.json`，并把 `BlackboardHandle` 的 access 设为 `Main { goal_id, root }`；
   - 从快照恢复时只创建缺失目录/文件，**保留已有黑板内容**；paused 状态恢复后保持可写；
   - `BudgetLimited` 与 `clear` 同样会删除 scratch root，黑板随 goal 失效、handle access 清为 `None`；
   - `GoalTracker::complete()` 删除 scratch 后把 handle access 清为 `None`。

2. **派生子代理（统一入口）**
   - 分支创建放在 `handle_subagent_request`，覆盖模型 `task` 派生与 `goal_classifier` 的 harness 直接 spawn（skeptic/verifier），确保两者都拿到自己的分支；
   - 通过 `ToolContext` 把 `BlackboardHandle(Subagent{branch_id})` 传入子会话，并在 `spawn_session_actor` 注册为 Resource；
   - 派工时自动注入黑板索引（key、kind、status、author 摘要，不含完整 body）到子代理 prompt；
   - 告诉子代理可用 `blackboard_*` 工具、自己的分支名和命名空间约定；
   - 子代理按需 `read`/`search` 获取细节。

3. **子代理结束**
   - 在 `handle_subagent_request` 组装 `SubagentResult` 前自动合并子代理分支到主分支；
   - 无冲突自动应用；有冲突时把结构化冲突列表追加到回传结果/通知，父方可见并处理；
   - 子代理未写任何内容时合并为空操作。

4. **验证阶段（skeptic/verifier）**
   - `goal_classifier.rs` 的 `ChannelSpawner` 在渲染验证 prompt 时注入黑板摘要（实现者证据路径、上一轮 gaps、关键 decision）；
   - skeptic 拿到自己的分支（可写发现），读主分支证据；
   - 实现者产物目录 `implementer_scratch_dir` 继续保留，黑板存其路径引用；
   - 逐步替代把全部缺口手工塞进 prompt 的做法。

5. **Goal 完成**
   - `GoalTracker::complete()` 的 `remove_scratch_root()` 自动删除黑板，并清空 handle access；
   - 确保不产生全局记忆写入或索引残留。

6. **全局记忆**
   - 黑板模块不调用 `MemoryStorage` / memory index；
   - 需要沉淀时由主智能体显式 `/flush`。

## 9. 防污染与安全

- 每条记录带 `author` 与 `status`，区分已验证/待验证结论。
- 冲突不静默覆盖；过期/已解决状态显式标记。
- 限制单条长度、条目数、总大小；超限拒绝或提示清理。
- 黑板仅在 goal scratch 目录内，goal 完成删除；不进入全局记忆、不跨 goal 可见。
- 不在黑板里写入密钥/凭据；大文件只存路径。
- 路径处理沿用 scratch root 的 `verify_owned_real_dir` / 拒绝预置符号链接等防护。

## 10. 测试清单

1. 新建 goal → 黑板目录存在且为空；两个 goal 的黑板互相隔离。
2. 主分支写入/读取/列表/搜索正确；覆盖更新产生新事件、历史可重放。
3. 分支创建：子代理从基点读 main 快照，只看到自己的修改。
4. 三方合并：
   - 两边改不同 key → 自动合并；
   - 两边改同一 key 相同值 → 无冲突；
   - 两边改同一 key 不同值 → 报冲突，双方值保留；
   - 一边改一边删 → 报冲突；
   - 两边都删 → 删除。
5. `diff` 正确列出分支相对基点的变化。
6. `rollback` 能恢复到历史版本，且历史仍可追溯。
7. 并发/锁：合并期间写入被正确串行化。
8. 崩溃恢复：截断/损坏的末行被忽略，状态可重建。
9. 限制：超长 body、超条目数被拒绝并给出明确错误。
10. Goal 完成 → 黑板目录随 scratch root 被删除；恢复旧 goal 不读到已删黑板。
11. 非 goal 会话不可见黑板工具；子代理不能写 main 或回滚。
12. 黑板写入不产生 `~/.qidi/memory/` 文件或全局索引条目。

## 11. 实施阶段

### 阶段 1：存储与版本内核（最小闭环）

- 黑板事件日志读写、重放、head/meta 管理；
- 分支创建、三方合并、冲突结果、diff、rollback；
- 崩溃恢复与限制；
- 单元测试覆盖第 10 节 1–10 项；
- 接入 goal 创建/恢复/完成的目录生命周期。

### 阶段 2：工具与权限

- 注册 `blackboard_write/read/list/search/merge/diff/rollback`；
- 仅 goal 模式暴露；按能力模式限制读写；
- 路径安全校验与错误提示。

### 阶段 3：接入派工与验证

- `spawn_subagent` 注入黑板索引与分支信息；
- 子代理回执写回/合并；
- skeptic 验证阶段读取黑板证据与缺口。

### 阶段 4：可选增强

- goal 面板只读黑板视图；
- 条目可信度/过期自动收敛；
- 条目引用项目 git commit（仅引用，不嵌套仓库）；
- 可配置开关与配额。

## 12. 待确认与后续

- 条目默认上限、body 长度、总大小配额的具体数值；
- 子代理回执自动写回黑板的粒度（全量回执 vs 仅结论）；
- 是否需要 goal 完成后把最终摘要归档到 `<session_dir>/goal/`（默认不归档，随黑板删除）；
- UI 展示形式与是否需要实时通知；
- 与现有 `implementer_scratch_dir` 约定长期是替代还是并存。

## 13. 参考代码位置

| 模块 | 位置 |
|---|---|
| goal scratch 与生命周期 | `crates/codegen/cf-shell/src/session/goal_tracker.rs` |
| goal 状态机与验证阶段 | `crates/codegen/cf-shell/src/session/acp_session_impl/goal.rs`、`goal_support.rs`、`goal_classifier.rs` |
| 子代理派生与 prompt 组装 | `crates/codegen/cf-shell/src/agent/subagent/handle_request.rs` |
| 子代理协调与回执 | `crates/codegen/cf-shell/src/agent/subagent/coordinator_*.rs` |
| 工具注册与子代理控制 | `crates/codegen/cf-tools/src/implementations/qidi_build/` |
| goal 面板 | `crates/codegen/cf-pager/src/`（goal 相关视图） |

## 14. 审计修订记录（2026-12-24）

审计报告：`G:\qidiwork-docs-working-tree\审计评审\2026-12-24-goal-blackboard-design-audit.md`（结论：有条件通过，已按下列修订落实）。

1. **工具可见性**：改为每轮 `turn_tool_defs` 按 `BlackboardHandle` access 过滤，并保留 builder audience 兜底；`goal_enabled` 默认 true，不能作为可见性门控。
2. **角色传递**：明确 `BlackboardHandle` 经 `ToolContext`/Resources 传入主/子会话，`Main` 与 `Subagent{branch}` 两种角色，处理器内校验。
3. **harness 子代理**：分支创建/合并统一放在 `handle_subagent_request`，覆盖 `goal_classifier` 的 skeptic；验证 prompt 注入黑板摘要。
4. **生命周期细节**：恢复时只建缺失文件、保留已有黑板；`complete()` / `budget_limit()` / `clear()` 都会删 scratch root，黑板随之失效并清空 handle access。
5. **并发/合并**：明确分支基点快照、base/mine/theirs 三方合并、回滚追加反向事件、合并/回滚加锁；子代理成功结束后自动合并，冲突结构化追加到回传结果。
6. **容量常量**：body 4096 字节、单分支 500 条、总 1 MiB。
7. **ToolKind 能力表**：新增工具同步 `ALL_TOOL_KINDS` / `kind_allowed` / `resident_set` / `tool_taxonomy`。
