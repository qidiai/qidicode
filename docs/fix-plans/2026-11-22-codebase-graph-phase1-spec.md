# Phase 1 规格：symbol 工具挂载（2026-11-22）

> 上位：《cf-codebase-graph 暴露方案 v1.1》（`docs/fix-plans/2026-11-22-codebase-graph-exposure-plan.md`）。输入：Phase 0 实测数据（codely-flash 席，608s，可复现命令见其回执）+ 用户拍板（显式开启才建）。
> 本规格是**编码席的实现依据**：工具 schema、接线路径、契约、测试、门禁全在此；规格内未决项标注【待拍板】，不许编码席自行发挥。

## 一、Phase 0 数据（设计依据，全部实测）

| 数据 | 值 | 对设计的约束 |
|---|---|---|
| 峰值 RSS | 97–118MB | 内存非约束；无需限额形态 |
| 建图墙钟 | 冷 64.1s / 暖 14.65s | 首建必须后台化，查询不得阻塞 |
| 缓存加载 | 425ms 冷 / 118ms 暖 | “构建中”降级契约必要 |
| 覆盖率 | 2370/2370 文件（100%），105,556 defs / 891,259 refs | 文件级满覆盖 |
| 锚点 | definition 21/21，references 20/21 | 定义可信；**引用有假阴性**（load_servers refs=0） |
| 缓存体积 | 10.4MB/全仓 | 无压力 |
| 增量 | **CLI 无增量**（单文件 touch 仍全量 47.9s）；`IndexManager::reindex_file` 有单文件增量（index_manager.rs:1100-1140） | **后端必须 in-process，严禁 CLI 子进程** |
| 重名 | `new` 558 个定义 | **歧义列表是必需特性** |
| 内建名污染 | Top-10 被 assert/Some/new/unwrap 占据 | 输出按 kind 过滤/标注 |

## 二、架构决策（规格级，不可推翻）

1. **后端形态**：in-process `IndexManager` actor（crate 已有：spawn 去重 + 按 cwd 复用 + session pin + reindex_file 增量 + staleness 检测）。**工具运行路径严禁 spawn `code-graph` CLI**（每查 1.4s、绕过增量、全量重扫）。
2. **接线三 crate 链路**（复刻 LspBackend 形态）：
   - `cf-tools/src/registry/types.rs`（LspBackend 字段附近，约 :324）加 `Option<Arc<dyn SymbolBackend>>`（trait 定义在 cf-tools，薄封装 IndexManager 句柄）；
   - `cf-agent/src/builder.rs`（约 :95 `with_lsp` 旁）加 `with_symbols`；
   - `cf-shell/src/agent/mvp_agent/agent_ops.rs`（约 :3350 LSP 装配旁）注入实现 + **资格门对齐**（见 3）。
3. **资格门（用户拍板：显式开启才建）**：新增 `resolve_symbol_tools()`（cf-shell/src/agent/config.rs，仿 `resolve_lsp_tools` 形态）：env `QIDI_SYMBOL_TOOLS=1` > config `[features] symbol_tools=true` > 默认 **false**。默认态：工具不注册、不建图、零内存零进程。开启态：首次查询触发后台建图。
4. **缓存路径强制**：接线只用 `get_index_cache_path`（grok_home 下）。**严禁 `IndexManager` 默认配置**（`cache.rs:49` 默认 repo root/.goto_index.bin——Phase 0 席已实测踩中：仓库根掉落散文件 + §1 违规 + 误提交面）。编码席必须在接线处加注释指向本条款。
5. **闸门（文件数判据）**：注册期 `git ls-files` 数可索引源文件（O(1)，与缓存无关）；**初值 8000**（Phase 0：本仓 2370 文件/64s，2–3 倍余量）；超限 → 工具不注册 + 在工具不存在处说明原因（AGENTS.md 记录“为什么没有符号工具”）。

## 三、工具规格（4+1 个；命名【待拍板： AtomCode 式 vs qidi_build 风格，暂用后者】）

通用：全部 `is_read_only: true`；错误信息必须带纠正方向（ADM 契约）；展示类参数 clamp+note、语义参数硬错、枚举进 JSON Schema。

### 1. `symbol_outline`（核心价值：替代 25K 整读）

- 参数：`file`（必填，workspace 相对路径）、`limit`（默认 200，clamp 到 1000）
- 输出：符号骨架表——每行 `kind name line [container]`（如 `struct LspManager 83 manager`）；顶部一行统计（`2370 files / 105556 defs` 级摘要可选）；超 limit 截断 + `[note: … clamped to N]`
- 降级：索引构建中 → `索引构建中（首次约 60s），建议先用 grep '^pub.*fn\|struct' <file> 或 read_file 行范围`；文件不在索引 → 明示+建议
- 测试：已知文件（manager.rs）outline 含 LspManager/FileDiagnostics；limit clamp；空文件/不存在文件路径

### 2. `symbol_find`（按名找定义）

- 参数：`name`（必填）、`kind`（可选枚举：fn/struct/enum/trait/impl/mod/const——**硬错不 clamp**）、`limit`（默认 20，clamp 100）
- 输出：**候选列表**（file:line + kind + 签名首行），**多条就是歧义——必须全列**（`new` 有 558 个是设计要求不是错误）；超 limit：前 N 条 + `… and M more (refine with kind=)`
- 降级：同 outline
- 测试：`LspManager` → 首条 manager.rs:83；`new` → 多候选+截断提示；kind 过滤生效；不存在名 → 空结果+建议（不静默）

### 3. `symbol_references`（近似级，必须标注）

- 参数：`name`、`file`（可选，收窄范围）、`limit`（默认 50，clamp 200）
- 输出：引用位置列表；**首行固定标注 `[approximate: name-based matching, may miss method-call forms; verify with rg]`**（Phase 0 实测 load_servers 假阴性）；给一条 rg 补查建议命令
- 降级：同 outline
- 测试：`LspManager` → ≥30 refs（实测 36）；标注行存在；file 收窄生效

### 4. `symbol_implementations`（谁实现了 trait）

- 参数：`trait`（必填）、`limit`（默认 50）
- 输出：`impl <Trait> for <Type>` 列表（file:line）；标注近似级（scope_graph 或 rg 兜底——**实现时先验 scope_graph 能否答，不能则用 `rg 'impl .* for'` 兜底并在描述里写明**）
- 测试：已知 trait（如 `LspBackend`/`Tool`）→ 列出 impl；不存在的 trait → 空+建议
- 【待拍板：若 scope_graph 验证成本高，本工具可降级为 P2，先上 1–3】

### 5. `file_deps`（低优先，【待拍板】）

- 参数：`file`；输出：该文件 import/依赖的文件列表（若引擎现成则做，否则砍）

## 四、 staleness / 并发 / 降级契约

1. **staleness**：工具调用前查 mtime/size（IndexManager 已有 staleness 检测）；过期 → 触发 `reindex_file`（单文件，毫秒级）再查；**重建期间不阻塞查询**（返回旧结果+`[stale: reindexing]` 标注 or 等待 ≤2s——实现时取前者，简单且无阻塞）；
2. **并发**：多会话共享 actor 引擎已解（spawn 去重+cwd 复用），工具层不另造锁；
3. **降级链**（不许静默空手）：索引构建中 → 明示+grep 建议；索引不可用（超时/损坏）→ 明示+建议；**任何降级输出都要带“下一步怎么做”**；
4. **失败冷却**：连续 3 次失败不重试放大（ADM 教训——本批工具是纯本地查询，此条主要为未来外部依赖预留，实现加注释即可）。

## 五、测试与门禁

- 每工具：正常路径 + 歧义/截断 + 降级路径 + clamp 行为，各 ≥1 测试；
- `cargo test -p cf-tools --lib symbol` 全绿（四工具全带 symbol 前缀，filter 恰好全命中——这是**完成门禁**）；
- `cargo check --workspace` 0 errors；不增既有失败（cf-tools 12 项 terminal flake 家族除外，AGENTS.md §5）；
- 测试用**内存态 IndexManager**（不起 CLI、不落盘或落 target/tmp），禁碰 grok_home 真实缓存；
- 编译纪律：`RUSTC_WRAPPER=''` 起手（§11.16）。

## 六、派工纪律

- 拆两个切片（可并行度由编码席自评，同文件必须串行）：**切片 A**= 接线+资格门+闸门（cf-shell/cf-agent/cf-tools registry 三处）+缓存路径；**切片 B**= 4 工具实现+测试。A 不完成 B 无法测——默认串行，A 先；
- 单次派工 ≤20 次工具调用，超了拆；进度笔记落 `target/tmp/symbol-p1-progress.md`；
- 回执按 `docs/orchestra/回执规范.md`（六态+可验证物+未验证项）；
- **禁 commit**；拿不准的设计点回执里提问，不许自行改规格。

## 七、规格未决项（编码席提问或用户拍板）

1. 工具命名风格（暂定 `symbol_*`，与 `lsp` 工具同级命名空间）；
2. `symbol_implementations` 的 scope_graph 可行性（实现时先验 30 分钟，不行回退 rg 兜底或砍到 P2）；
3. `file_deps` 做不做；
4. 开启态 UX：`QIDI_SYMBOL_TOOLS=1` 的会话里，首次查询触发建图——要不要在工具描述里写明“首次约 60s，之后 14s”（要，写进 symbol_find/outline 描述）。

---

## 勘误（2026-11-23，用户裁定：记勘误不改历史）

**Phase 1 三个编码席的实际运行模型与 commit 说明不符**：

| 提交 | 说明所写 | 实际运行（平台记录） | 证据 |
|---|---|---|---|
| `178ea634`（切片 B1） | codely-flash 席 | **step-5-preview-222**（主会话模型，平台静默回落） | 归档会话 `01a20353-9f17-7181-94ec-192dc1a505ed` 的 `summary.json: current_model_id` |
| `c050da1f`（切片 B2） | codely-flash 席 | **step-5-preview-222** | 归档会话 `01a203ec-8625-7883-9ced-c3feea0d9dae` 同上 |
| `c39e1a2f`（修复席） | codely-flash 席 | **step-5-preview-222** | 归档会话 `01a2041e-9a5b-72b0-adae-e49dbae38846` 同上 |

**工作质量不受影响**：三道门禁全绿（cf-tools symbols 50/50、cf-workspace symbol_backend 10/10、cf-codebase-graph lib 52/52 + --tests 编译 0 错误），且每项均由指挥官复跑验证；B2 席还主动交出了 B1 测试罩不住的 CWD 泄漏 bug（回执三要素第③项的价值实例）。

**教训与纪律修正**：
1. 平台对 spawn 的 model 参数**间歇性静默回落父模型**（本会话实证：`01a202ae` 双席回落被当场验杀、`01a202b2` 双席与 ADM 精读双席正常、本表三席回落未被及时发现）——AGENTS.md §9 已载该机制，本条补实证名单；
2. **派席后身份验证改走 `G:\qidi-sessions-archive\CATALOG.md`**（读平台记录，2026-11-23 建）或直接 grep 该席 `summary.json` 的 `current_model_id`——**不再用"追会话目录"方式**（当日多次失败浪费 token）；
3. Phase 0 实测席（`01a202db`，说明写 codely-flash）**未验身份**——其测量数据可复现（命令在回执中），但署名同样存疑，记录在案。
