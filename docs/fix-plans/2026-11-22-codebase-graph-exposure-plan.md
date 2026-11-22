# cf-codebase-graph 暴露方案 v1.1（2026-11-22，codely-core 审计修订）

> **修订记录**：v1.1 = v1 + codely-core 审计（`01a202b2`，身份实证 codely-core-222，18 次调用）RETURN FOR REVISION 修订。二审席（codely-flash）因平台 model 回落+用户观测异常作废，用户裁定不等二审（v1 阻塞 1 已由指挥官自行验证解决，见下）。**修订要点：闸门改文件数判据（v1 墙钟阈值不可操作）、Phase 1 补三 crate 接线规格与缓存路径强制约束、Phase 0 升级为生死项（GrokWeb 门大发现）、竞品引用附实证。**
> **立案背景**：本仓已有 tree-sitter 代码图谱 crate `cf-codebase-graph`（workspace 正式成员），能力含索引管理/增量/goto-def/作用域图/多语言，被 cf-shell（code_nav）与 cf-workspace 内部使用——**但 cf-tools/cf-agent 零引用：从未暴露为模型工具**（已实证）。同日竞品实证：AtomCode（AtomGit 生态直接竞品，本机装机 5.2.8）以 8 个 tree-sitter 图谱工具 + `GRAPH_MAX_FILES` 规模闸门把同一路线产品化；ADM 无仓库级符号索引；rust-analyzer 在本仓实测 6.8GB 已判死（`2026-11-22-lsp-ai-control-roadmap.md` §九）。
> **本方案目标**：把已有引擎挂成模型工具，补竞品验证过的契约与闸门。**不是新建索引。**

## 一、现状核实（2026-11-22，codely-core 审计复核）

| 项 | 事实 |
|---|---|
| crate 位置 | `crates/codegen/cf-codebase-graph/`（src：lib.rs 102 行门面 + index_manager/navigation/scope_graph/interner/languages/manager/bin） |
| workspace 成员 | 是（根 `Cargo.toml:11`） |
| 现有消费者 | cf-shell（`agent/mvp_agent/code_nav.rs:32`、`session/fs_watch.rs:91-181`）+ cf-workspace（`workspace_ops.rs:956`、`handle.rs:2245`、`fs_notify.rs:7`、`file_system/codebase_index.rs:87`） |
| 模型工具面引用 | **0**（cf-tools/cf-agent grep 零命中） |
| **⚠️ 启动资格门（v1 漏的关键前提）** | `code_nav.rs:60-75`：Gate 1 要求 `ClientType::GrokWeb`——**本地 CLI 会话当前根本不启动索引**；`.goto_index.bin` 在本仓根不存在（实证）。挂载工具后 CLI 会话从“从不建图”变“常态化建图”，16GB 机器上全仓索引内存**第一次真实暴露**——Phase 0 必测项 1 因此是**生死项**，不是例行项 |
| find_references 精度 | `index_manager.rs:406/480/918`；按名匹配 + `find_references_smart` 启发消歧，**非位置语义解析**——工具输出标注“近似级” |
| 磁盘缓存 | `codebase_index.rs:23-29`：`grok_home()/indexes/<urlencoded>/goto_index.bin`（**C 盘**）；**陷阱**：`cache.rs:49` 默认 `get_cache_path` = **repo root**/.goto_index.bin 且 `.gitignore` 未排除——新工具接线若误用默认配置 = 往仓库根写散文件（违反 §1）+ 误提交面。**Phase 1 规格强制复用 `get_index_cache_path`** |
| 增量链路 | fs_watch 后台 + git status 轮询（`fs_watch.rs:158-181` 解析 'A'/'D'）+ git head change 后 refresh；**隐藏前提**：`fs_watch.rs:474` `on_change` 只对**已存在索引**发事件（`get()` 为 None 即丢弃）——Phase 0 测增量必须先手动 spawn |
| 多会话并发 | **引擎已解，非缺口**：`IndexManager::spawn` 全局去重 + `CodebaseIndexManager` 按 cwd Weak/Arc 复用 + session pin（`code_nav.rs:32-49`）——同仓多会话共享单 actor |
| 损坏恢复 | `cache.rs:60-78` 有 `LegacyFormat→rebuild` 路径，低风险 |
| 语言支持 | `languages/` 下 **5 语言源文件在场**（rust/golang/javascript/python/ts），启用度需 Phase 0 实测 |
| crate 自带设施（v1 漏） | **`bench_index <path>`**（全仓建图墙钟，mimalloc）+ **`code-graph` CLI**（`index/definition/references/stats` 子命令、`--symbol` 按名查询、`--cache` 自定义路径）——**Phase 0 必测项 1/3/4 无需新写探针**，与“不改生产代码”禁令零冲突 |

## 二、竞品基准（引用均已附实证）

| 来源 | 抄什么 | 实证 |
|---|---|---|
| **AtomCode**（本机 `atomcode 5.2.8`，48.5MB） | ① 8 工具面：`list_symbols / read_symbol / find_references / trace_callers / trace_callees / trace_chain / file_deps / blast_radius`；② **`GRAPH_MAX_FILES` 闸门**：git 跟踪的可索引源文件超限则卸载图谱工具退 grep-only（O(repo) 建图烧 wall-clock、无实测质量收益） | 指挥官 `grep -ac atomcode.exe`：GRAPH_MAX_FILES **1 处**、list_symbols 16、blast_radius 10、trace_callers 13、find_references 12、tree-sitter 9（codely-core 初判“零命中”系 rg 跳过二进制之误，已复议澄清） |
| **ADM**（`admAgent 0.4.7`，CLI 实证） | ① **clamp+note**：展示类参数越界钳制+首行 `[note: … clamped to N (allowed a-b)]`，语义参数才硬错；② 枚举值写进 JSON Schema；③ 降级路径绝不放大失败（3 nudge/5 熔断）；④ 错误必须带纠正方向 | `G:\adm\doc\admAgent-server.md:40` 原文逐项吻合 |
| 重名率 15.3% | fn 声明 54,404 / 唯一名 46,087 | 魔搭 deepseek 席（`01a20287-3e0e`）rg 实测（v1 未附出处，本版补） |

## 三、Phase 0：实测（半天，生死项）

**禁令**：不改任何生产代码；只读运行 crate 自带设施（`bench_index`/`code-graph` CLI/既有 tests `incremental_memory.rs`/`memory_integration.rs`），探针落 `target/tmp/`。

必测项（v1.1 修订：用自带设施、增缓存观测、明确 spawn 前提）：
1. **【生死项】全仓建图**：`bench_index G:\qidicode` 的墙钟时间与**峰值内存**（本仓 2346 个 .rs/137 万行）。判读线：峰值 >4GB → 默认不挂载，转“显式开启+按需”形态；>6GB → 本仓图谱路线整体重估；
2. **增量重建**：单文件变更后的重索引耗时——**前提**：先手动 spawn 索引（fs_watch 只对已存在索引发事件）；
3. **覆盖率**：`code-graph stats` + 抽 20 个已知符号（用今天 LSP 探针同款锚点：`LspManager`/`FileDiagnostics`）验 goto-def/find_references 命中；
4. **【新增】缓存体积**：建图后 `grok_home()/indexes/` 下 bin 尺寸——C 盘 20GB 纪线相关；
5. **语言清单**：5 语言模块的注册启用完整度。

**派工单追加纪律**：`RUSTC_WRAPPER=''` 起手（§11.16 sccache 禁用）；跑 `bench_index` 期间监控 RSS，>4GB 即中止并报告（这台机器今天卡死过一次）。

**产出**：数据表（时间/内存/覆盖率/增量/缓存体积）+ 挂载策略建议（全挂 / 文件数闸门挂 / 显式开启才挂）。

## 四、Phase 1：工具挂载（1–2 天）

**接线规格（v1.1 新增，codely-core 阻塞 3 的修法）**——symbol_* 工具照 LspBackend 的**三 crate 链路**复刻：
1. `cf-tools/src/registry/types.rs:324` 定义 ctx 字段（`Option<Arc<dyn SymbolBackend>>` 形态待定，或直接注入 IndexManager 句柄）；
2. `cf-agent/src/builder.rs:95` 传递（`with_lsp` 同款加 `with_symbols`）；
3. `cf-shell/src/agent/mvp_agent/agent_ops.rs:3350` 注入实现——**此处必须做 GrokWeb 门对齐决策**（见 §七 拍板项 1）；
4. **缓存路径强制**：接线只用 `get_index_cache_path`（grok_home 下），**严禁默认 `get_cache_path`**（repo root 散文件+误提交面）。

**闸门（v1.1 重写，codely-core 阻塞 2 的修法）**：v1 的“建图墙钟 > N 秒”**不可操作**（索引 lazy spawn，注册期无墙钟可测；缓存命中后墙钟骤变，阈值被缓存寿命污染）。改为 AtomCode 同款**文件数判据**：
- 注册期 `git ls-files` 数可索引源文件（O(1)、与缓存无关）；
- 超阈值（Phase 0 数据定初值）→ **工具不注册**，且在工具不存在时通过既有渠道说明原因（工具描述/AGENTS.md 记录“为什么这个仓库没有符号工具”）；
- 与**后台首次建图 + 未就绪降级**组合成完整门控：首次查询触发后台建图，未就绪期间查询返回“索引构建中+建议用 grep”（契约 3），不静默空手。

**工具面**（照 AtomCode 8 件裁剪）：

| 工具 | 底子 | 说明 |
|---|---|---|
| `symbol_outline` | index_manager | 单文件符号骨架 ~300 token，**替代 25K 整读**（核心价值） |
| `symbol_find` | navigation | 跨仓按名→file:line，重名给歧义列表（15.3% 重名率实测） |
| `symbol_references` | IndexManager::find_references | 标注近似级（按名+smart 消歧） |
| `symbol_implementations` | scope_graph 或 rg 兜底 | “谁实现了 trait”，Phase 0 验可行性 |
| `file_symbols`/`file_deps` | 视 Phase 0 取舍 | 低优先 |

**硬性契约**（ADM 四缺口全补）：① 输出契约：候选列表（file:line+种类）+歧义原因+下一步建议，不空手而归不静默失败；② 参数契约：`limit/depth` clamp+note、`kind` 语义参数硬错、枚举进 schema；③ 降级契约：索引不可用→明示+建议，**不许静默空**（ADM“无 LSP 只报错”是我们不抄的缺陷）；④ 失效/并发：编辑后 freshness（重建期间旧索引+stale 标记 or 拒绝，Phase 0 数据定）+ 重建 job 化（后台/进度/可取消，抄 ADM install job）；⑤ 只读性：全部 `is_read_only: true`。

## 五、Phase 2：契约收尾（0.5 天）

失败冷却（连续失败不放大）；观测指标（建图耗时/命中率/降级率——供 LSP 自治路线 Phase 1 的 status 操作）；文档落点（**v1 的“AGENTS.md §8”指针失实——§8 是 Skills 节**；落点改 §9 派工规范附近或新建工具说明节，随 AGENTS.md 下次维护时一并落）。

## 六、门禁与派工

- 每工具带单测（锚点命中/歧义列表/降级路径/clamp 行为）；
- `cargo test -p cf-tools --lib symbol`（四工具全带 symbol 前缀，filter 恰好全命中；**这是完成门禁不是开工门禁**——开工时还没有 symbol 测试可跑）+ `cargo check --workspace` 0 errors；不增既有失败（12 项 terminal flake 家族除外，见 AGENTS.md §5）；
- Phase 0 探针禁起重型进程（禁 cargo check 全量、禁起 rust-analyzer）；
- 派工纪律：≤20 次工具调用切片；回执按 `docs/orchestra/回执规范.md`；禁 commit。

## 七、决策记录与待拍板

**已拍板（2026-11-22 用户）**：
1. **【GrokWeb 门对齐】symbol 工具走"显式开启才建"**（用户选 3）：默认不挂载/不建图；开启路径与 LSP 自治同一形态（flag/config，默认关）。理由与今日全部实测一致：**重活不默认常驻**（rust-analyzer 6.8GB 判死、机器卡死前车之鉴）。默认态零内存零建图成本；Phase 0 生死项数据决定"开启态"成本（>4GB 则开启态加二次确认/限额，>6GB 开启态也不提供——仅留 rg 兜底）；
2. Phase 0 不达标时：接受"闸门降级+rg 兜底"（细化待 Phase 0 数据）。

**待拍板**：
3. 工具命名：AtomCode 式（`list_symbols`）还是 `qidi_build` 命名空间风格？
4. Phase 2 观测指标是否并进 LSP 自治路线 Phase 1（status 操作）一起做？

## 八、Phase 0 派工单（待派，下一会话直接 dispatch）

**席位**：general-purpose + `capability_mode="all"`；模型按当日探活选（2026-11-22 状态：`deepseek-v4-1-flash-1017-ms-222` luyou 池额度耗尽、`r4-*` 已废；备选 `qwen3.8-flash-next-ms-222`/`codely-flash`）；**派后 30 秒内验 `summary.json` 的 `current_model_id`，不符即杀**（平台有 model 回落前科，11-22 实证两次）。

**任务**：按本方案 §三 跑 Phase 0 实测，产出数据表 + 挂载策略建议。要点：
1. `RUSTC_WRAPPER=''` 起手；跑 `bench_index G:\qidicode` 期间每 15s 采一次 RSS，**>4GB 自动中止并报告已得数据**；
2. 用 crate 自带设施：`bench_index`（建图墙钟+内存）、`code-graph stats`（覆盖率）、`code-graph definition/references --symbol`（20 个锚点符号抽验，锚点见 §三-3）；
3. 增量：先手动 spawn 索引再测单文件变更重索引（fs_watch 只对已存在索引发事件）；
4. 缓存体积：建图后量 grok_home 对应 indexes 目录下 bin 尺寸；
5. 语言：核 5 语言模块注册启用度；
6. 禁起重型进程（禁 cargo check/test 全量、禁起语言服务器）；禁改任何生产代码；探针产物落 `target/tmp/graph-phase0/`；
7. 回执按 `docs/orchestra/回执规范.md`（六态+可验证物+未验证项）；禁 commit。


**工作量合计**：Phase 0 半天 + Phase 1 1–2 天 + Phase 2 半天 ≈ **2–3 天**（引擎复用省掉的是“新引擎正确性验证链”，不是天数）。

---

**审计结论存档**：codely-core（身份实证）RETURN FOR REVISION，3 阻塞——①AtomCode 引用（指挥官复议解决：grep -ac 全部命中， auditor 的 rg 零命中系二进制跳过之误）；②闸门墙钟判据不可操作（已改文件数判据+后台建图+未就绪降级）；③Phase 1 缺接线规格（已补三 crate 链路+缓存路径强制+GrokWeb 门决策项）。大发现（GrokWeb 门/CLI 从不建图）已并入 §一与拍板项 1。适用 rubric：R-002、R-006、R-009、R-014、R-016。
