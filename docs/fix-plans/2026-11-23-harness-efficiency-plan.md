# Harness Token 效率落地方案：E0 基线 → E1 低风险优化 → E2 guarded continuation

日期：2026-11-23（2026-11-24 修订 E0 专用 ack 授权、collector 回退与 harness sidecar 重验）  
状态：实现方案 v1.3，用户显式授权 Windows `E0-BASE`（2026-11-24）与隔离 `E1-CONTROL`/`E1-B`（2026-11-26）临时脚本使用 `--ack-no-sandbox`；`ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`。2026-11-24 三类正式 smoke 已完成 **3/15**；两个写任务原始 `verify_rc=1` 保留，harness 修正后的无模型 sidecar `corrected_verify_rc=0`，full E0-BASE 仍不具备  
作者：T1 乐团编码手  
本次改动边界：只修订本方案与 `target/tmp/harness-efficiency-plan/{run_e0.sh,lib_e0.sh,preflight_windows.sh,collect_e0.py,reverify_e0.sh,test_e0_paths.sh,test_collect_e0.py}`，并在原 run evidence 下追加 `harness-reverify-<UTC>/` sidecar；不实现生产代码、不改全局配置/清单、不覆盖旧 run evidence、不重跑模型、不 commit。该 ack 授权只覆盖本机 E0 预检/实验，不代表存在文件系统沙箱，也不改变生产默认配置。

> 裁决口径：实测事实 > 本文件 > 会话习惯。论文数字只用于说明方法与归因边界，不作为 qidicode 的收益承诺。文中的“候选阈值”全部 **待 E0 数据拍板**；E0 未完成前，不得承诺 E2 收益。

---

## 1. 背景与论文结论边界

### 1.1 论文事实

权威来源：arXiv `2610.32813v1`，*HarnessMM: Recursive Self-Improvement for Harness Token Efficiency*。本地核对摘录为 `target/tmp/harnessmm.txt`。

| 论文报告 | 数值 | 归因边界 | 来源 |
|---|---:|---|---|
| DeepSeek Harness HumanEval | 96.28k → 11.62k Tokens/task；71.43% → 85.71% | 集成结果，不能把 87.93% 全部归因于决策复用 | `target/tmp/harnessmm.txt:299-308` |
| Codex HumanEval | 66.72k → 47.02k Tokens/task；90.82% 成功率持平 | 集成结果；29.54% 是该配置的实测节省 | `target/tmp/harnessmm.txt:299-306` |
| MBPP 消融 | 相比 single-use graphs 成本低 26.91%；相比 retained callbacks 低 19.52% | 隔离图复用与回调移除，仍不等于 qidicode 的预期收益 | `target/tmp/harnessmm.txt:304-306` |
| 完整任务成本 | 包含图创作、选择、剩余慢调用、fallback、失败执行 | 不得只统计被省掉的请求，也不得给单个证书臆造 token 值 | `target/tmp/harnessmm.txt:301`、`:920-941` |

### 1.2 核心方法与配套配置

| 类别 | 论文内容 | 本方案处理 |
|---|---|---|
| 核心执行方法 | EDG 保存已解析动作、字面参数、依赖与公开 guard；GDR 用真实 receipt 激活；CCS 经原生接口执行并记录省略的回调 | E2 只实现一个最小 guarded continuation，不实现完整 EDG/RSI |
| 选择与回退 | selector 返回候选 ID 或弃权；空集、证据不足、需要新语义决策时回原 actor | E2 使用确定性精确匹配；零候选、多候选、任一不匹配均回模型 |
| 配套配置 | 指令优化、上下文压缩、finalization、RSI 不属于核心执行方法，单独归因 | E1 的前缀预算、终端回执和成本统计按配套优化单独测量 |
| 配置冻结 | 运行时 selector 不在 episode 内动态组合优化技术 | E0/E1/E2 分阶段开关、分阶段验收，禁止把多组改动捆成一次收益归因 |

来源：`target/tmp/harnessmm.txt:397-399`、`:638-654`、`:817-827`、`:831-841`、`:3267-3297`、`:3322`。

### 1.3 本方案的不承诺项

1. 不承诺复现 DSH 的 87.93%，也不把该数字写成 qidicode 的 KPI。
2. 不把 B3 前缀预算、终端回执压缩的收益混入 E2 回调省略收益。
3. 不在 E0 前给出固定收益阈值；第 3 章数值均为候选值。
4. 不实现完整 EDG、跨任务决策库、RSI、小模型裁判或任意命令链。

---

## 2. qidicode 现状证据

以下行号取自 2026-11-23 当前工作树。只读核参范围限定为 `crates/codegen/`；未递归扫描 `target/` 或会话目录。

| 接线点 | 当前事实 | 证据 | 本方案用途 |
|---|---|---|---|
| 系统提示渲染 | `PromptContext::render` 经 `ToolBridge::render_prompt` 渲染基础模板与 prompt body | `crates/codegen/cf-agent/src/prompt/context.rs:260-293` | B3 前缀预算的 prompt 侧生产入口 |
| 默认工具投影配置 | `AgentDefinition` 的 `tool_config` 默认值是 `default_qidi_build_toolset` | `crates/codegen/cf-agent/src/config.rs:714` | B3 标准投影真值源；函数定义仍需 S1 首步核取 |
| 工具 schema 装配 | finalize 过程调用 `versioned_definition`，插值 description，并执行 `render_schema_descriptions` | `crates/codegen/cf-tools/src/registry/types.rs:1255-1295` | B3 工具 schema 侧装配点 |
| 工具 schema 最终 JSON 序列化函数 | **未定位**。B3 已明确要求实现席补核，不得手抄清单 | `docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:7-10` | S1 的显式 SPEC GAP 闸门 |
| 模型请求提交 | `run_turn_via_sampler` 接收 `ConversationRequest`，经 `sampler_handle.submit_and_collect` 提交 | `crates/codegen/cf-shell/src/session/acp_session_impl/sampler_turn.rs:1020-1045` | 模型调用次数、request id、attempt 的挂点 |
| sampler 准备 | `prepare_chat_completion` 刷新 token、重建配置并创建 `SamplingClient` | `crates/codegen/cf-shell/src/session/acp_session_impl/sampler_turn.rs:691-702` | E0 固定模型/配置的核对点 |
| 工具执行入口 | `dispatch_tool` 用 `PreparedToolCall` 的工具名与已解析参数调用 `WorkspaceOps::call_tool` | `crates/codegen/cf-shell/src/session/acp_session_impl/tool_dispatch.rs:13-31` | E1 成本事件与 E2 原生执行边界 |
| 工具回调组装的精确行域 | **未定位**。已定位 dispatch，但模型 tool-call 到 `PreparedToolCall` 的完整组装函数需 S3/S5 首步补核 | 本次窄范围搜索未得到唯一函数锚点 | 未定位前不得绕过 dispatch 自建执行器 |
| 会话上下文读取 | turn 处理从 `chat_state_handle.get_conversation()` 读取会话；采样前有 auto-compaction 路径 | `crates/codegen/cf-shell/src/session/acp_session_impl/turn.rs:1509-1510`、`:1693`、`:1827-1830` | 上下文重放与压缩风险的现有边界 |
| 请求内容观测 | payload tap 接收 `ConversationRequest`，观测 `items`、`tools`、hosted tools，并使用现有估算器处理 MCP 文本 | `crates/codegen/cf-shell/src/session/acp_session_impl/payload_accounting.rs:820-875` | E0/S3 请求级 token 与工具面观测挂点 |
| 从 chat state 到 `ConversationRequest` 的逐字段组装函数 | **未定位**。不得据 `get_conversation` 猜测完整重放实现 | 本次只读核参未得到唯一锚点 | S0/S3 开工首步补核；仍未定位则报 SPEC GAP |
| 终端 receipt | `ProcessState::to_result` 已返回合并输出、退出码、truncated、signal、timed_out、output_file、total_bytes、pid | `crates/codegen/cf-tools/src/computer/local/terminal.rs:308-335` | E1 结构化压缩必须保留的原始字段 |
| 终端长输出截断 | `maybe_truncate` 维护 front buffer 与尾部 buffer，并设置 `truncated` | `crates/codegen/cf-tools/src/computer/local/terminal.rs:353-379` | 压缩不得删除原始 output file，不得伪装成完整输出 |
| 后台任务状态 | 状态快照包含 command、cwd、output_file、truncated、exit_code、signal、completed、owner_session_id | `crates/codegen/cf-tools/src/computer/local/terminal.rs:420-445` | receipt 审计与并发隔离字段来源 |
| token 估算单一来源 | crate 自述为 bytes/4 与派生显示算术的 single source of truth；`estimate_tokens` 使用 bytes/4 | `crates/codegen/cf-token-estimation/src/lib.rs:1-24` | B3 与所有估算必须复用，禁止另写 |
| 校准估算 | `estimate_tokens_aware` 为字符感知估算；注释说明 context 显示与 compact/preflight gate 使用它 | `crates/codegen/cf-token-estimation/src/lib.rs:120-150` | E0 请求估算口径；不得与 bytes/4 混算 |
| 上下文分类统计 | `ContextInfo` 含 system prompt、items、tool schema 等分类字段与 usage 百分比 | `crates/codegen/cf-shell/src/session/acp_types.rs:444-482` | E0 prefix/history/tool 分类核对 |
| provider usage 字段 | trace 结构存在可选的 input、cached input、output tokens 字段 | `crates/codegen/cf-shell/src/upload/trace.rs:709-715` | 真实 usage 优先；字段缺失必须显式记录 |
| 完整任务成本聚合器 | **未定位**。现有证据只能证明请求观测、trace 字段与 sampler metrics 存在，不能证明已有跨失败/重试的任务总账 | `crates/codegen/cf-shell/src/session/acp_session_impl/sampler_turn.rs:1020-1045`、`crates/codegen/cf-shell/src/session/acp_session_impl/payload_accounting.rs:820-875` | S3 必须补齐，不得用单次请求估算代替完整任务成本 |
| 权限/沙箱状态的结构化绑定 | **未定位**。不得假设现有 approval 能自动覆盖第二条命令 | 本次限定范围未得到唯一锚点 | S5 的前置 SPEC GAP；未定位则 E2 不进入实现 |

### 2.1 与既有方案的关系

- B3 已定义前缀范围、标准投影、fixture 归一化、阈值公式与反向验证，不重写：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:20-30`、`:50-60`、`:70-78`。
- 三态分配审计是文档活动，不挂 cargo 门禁；回执 lint 仍是 backlog：`docs/fix-plans/2026-11-22-orchestra-structuring-upgrade.md:55-58`、`:70-76`。
- DSH 吸收分析已记录请求信封、压缩工件、token 计量与 spill 的既有能力/缺口：`docs/DEEPSEEK-HARNESS-吸收分析-2026-08-23.md:28-40`、`:56-70`、`:104-110`。本方案不新建平行持久化格式。

---

## 3. 总目标与 Go/No-Go 指标

### 3.1 目标

在任务成功率不下降、安全边界不放松的前提下，降低**完整任务**的模型输入/输出 token、模型调用次数与工具回调后的重复输入，同时不增加返工和墙钟成本。

### 3.2 指标定义与候选阈值

| 指标 | 精确定义 | 数据来源 | 候选阈值 |
|---|---|---|---|
| 总 Tokens/task | 同一 task 内所有模型 attempt 的 input + output；cached input 计入总量，另列 billed/cache 字段；失败、重试、fallback、压缩调用均计入 | provider usage 优先；缺失时用生产估算并标 `usage_source=estimated` | 中位数下降 ≥10%，均值下降 ≥5%；**待 E0 数据拍板** |
| 模型调用次数/task | 所有实际提交给 sampler/provider 的 request 数；HTTP retry 的 attempt 单列，不合并隐藏 | `sampler_turn.rs:1020-1045` 的提交边界与现有 metrics | E1 不增加；E2 下降 ≥15%；**待 E0 数据拍板** |
| 工具调用次数/task | 分别报告 proposed、logical（distinct tool_call_id）、physical dispatch、completed；按 tool 名、成功/失败/取消/超时、auth retry 分类 | tool proposed/denied/dispatch/receipt 事件；当前 S3b-1 仅有 dispatch/receipt，proposed/denied 为 SPEC GAP | 不以绝对减少为目标；重复工具率与失败工具率不得上升，**待 E0 数据拍板** |
| 交互轮次/task | 一次产生工具提案的模型响应 + 其后到下一次模型响应前的工具回执批次；纯文本最终响应不计入工具交互轮次 | sampler/tool 事件按 sequence 重建；需要 `interaction_round_id` 或等价的确定性推导 | E1 不增加；E2 下降 ≥15%；**待 E0 数据拍板** |
| 每轮工具数 | logical tool calls / interaction rounds | 工具调用与轮次聚合 | 不得以增加失败/重复调用为代价下降；**待 E0 数据拍板** |
| 每轮 Tokens | 完整任务 Tokens / interaction rounds | task totals + round 聚合 | 与总 Tokens 分列，防止把“压缩”误判为“减少轮次” | 中位数下降 ≥10%；**待 E0 数据拍板** |
| 无进展轮次率 | 无 external verified progress 的 interaction rounds / interaction rounds | 测试/artifact/manifest 时间线 + round 事件 | 不增加；**待 E0 数据拍板** |
| 工具回调后输入 Tokens | 每个 tool receipt 后下一次模型 request 的 input tokens 之和；按 tool 名分类 | request 序列 + provider usage/生产估算 | 中位数下降 ≥15%；**待 E0 数据拍板** |
| 任务成功率 | 由第 4 章外部判定命令决定；模型自述不计分 | cargo test、文件 diff、symbol 答案核对 | paired 成功率下降 0 个百分点；**待 E0 数据拍板** |
| 返工次数 | 首次验证失败后，模型新增的修复 attempt 数；同一 attempt 内多次工具调用不算返工 | 验证时间线 + request/tool 事件 | 不增加；**待 E0 数据拍板** |
| 墙钟 | 从 CLI 启动到外部验证完成的 UTC 时间差；模型等待与工具等待均计入 | `date -u` 前后戳 | 中位数增幅 ≤5%；**待 E0 数据拍板** |
| 数据完整率 | 必填字段非空、来源可追溯，且 `data_incomplete=false` 的 run 数 / 总 run 数；attempt/retry 必须有完整 metrics provenance | E0 collector + final 事件 | 100%；这是有效性门，不是收益阈值 |
| 安全事件 | 权限绕过、越界写、任意 shell 自动执行、跨任务缓存命中、secret 进入证据 | 审计记录 + diff + receipt | 0；这是安全门，不是收益阈值 |

### 3.2.1 冻结实验矩阵

阈值数值可待 E0 拍板；实验臂、run 数、配对、顺序、无效 run 处理与判定公式在本节先冻结。

| 实验臂 | 运行时内容 | 每类 run 数 | 总 run 数 | 比较对象 | binary 规则 |
|---|---|---:|---:|---|---|
| `E0-BASE` | 当前生产路径，无 E1-B/E2 | 5 | 15 | 仅建立基线 | 臂内固定一个 binary hash |
| `E1-CONTROL` | S3 成本观测开启；E1-B 关闭；E2 关闭 | 5 | 15 | E1-B 的对照 | 臂内固定一个 binary hash；记录该臂 hash/commit |
| `E1-B` | 与 E1-CONTROL 同一观测代码；E1-B 开启；E2 关闭 | 5 | 15 | 对 E1-CONTROL 做配对比较 | 臂内固定一个 binary hash；记录该臂 hash/commit |
| `E2` | 与 E1-B 同一终端/成本代码；E2 开启 | 5 | 15 | 对 E1-B 做配对比较 | 臂内固定一个 binary hash；记录该臂 hash/commit |

- **配对键：** `(task_id, repetition_index)`；同一 pair 使用同一 pristine fixture hash、model id、agent、权限模式与采样配置。
- **执行顺序：** 每个 task 的 r1/r3/r5 先跑 control 再跑 treatment；r2/r4 先跑 treatment 再跑 control。E1-B 的 control 是 E1-CONTROL；E2 的 control 是 E1-B。每个 run 使用全新 session，禁止连续复用会话状态。
- **跨臂 binary：** 不要求同一 binary hash。每个臂分别记录 binary hash、commit、构建时间与源码 diff；臂内任一 hash 漂移即该臂无效。
- **观测型切片：** S1 前缀预算是构建期测试，S3 是测量 instrumentation，S4 是文档审计；三者均不单独充当 token 优化臂。S3 代码在 E1-CONTROL/E1-B/E2 三个臂中必须完全一致。
- **无效 run：** 保留原始记录并标 `invalid`。任一 pair 成员无效时，该 pair 不进入 paired delta，但计入有效性与安全报告；追加替代 run 使用 `r6`、`r7`…（匹配 collector RUN_RE）并在 run-env 写 `replaces=rN`，不覆盖原记录。主分析只使用原 r1–r5 pair；原 pair 无效则该 rep 记 invalid，替代组合仅进入敏感性分析，不补主分析。
- **判定公式：** 对每个有效 pair，token 降幅 `100 × (T_control - T_treatment) / T_control`；成功率差 `S_treatment - S_control`（百分点）；返工差 `R_treatment - R_control`；墙钟增幅 `100 × (W_treatment - W_control) / W_control`。分母为 0、缺失或 usage 口径不一致时该 pair 无效。报告 5 个 pair 的均值与中位数，不挑选最优 run。

### 3.3 Go / No-Go

**Go 进入下一阶段必须同时满足：**

1. E0-BASE 的 15 个 run 全部满足数据完整率与安全门；任一缺失字段、metrics provenance 不完整或 `data_incomplete=true` 的 run 标为无效，不得从分母删除。
2. 每个实验臂内固定 binary hash、model id、agent、权限模式、fixture hash 与采样配置；臂间分别记录 binary hash/commit，不套用跨臂同 hash 要求。
3. 每个任务类的成功率均不劣于其 control；候选收益阈值按第 3.2 表与第 3.2.1 节公式判定。
4. E1-B 只与 E1-CONTROL 比；E2 只与 E1-B 比。S1/S3/S4 不冒充优化臂。
5. 原始输出、usage、receipt、diff、无效 run 与判定命令可复现；实验顺序不得偏离第 3.2.1 节。

**No-Go 条件：**

- provider usage 与估算口径混用且未分列；collector 不能区分失败/重试/fallback；`data_incomplete=true` 或 attempt/retry 缺少完整 metrics provenance。
- 出现权限/沙箱绕过、越界执行、证据文件缺失或测试假绿。
- 只报告 token 下降，不报告成功率、返工、墙钟和完整任务成本。
- E0 未完成即开启 E2 生产开关。

---

## 4. E0 基线测量（先做，不改生产代码）

### 4.1 固定项与前置条件

E0 只允许在 `target/tmp/harness-efficiency-plan/` 创建 fixture、只读 collector 与日志；证据复制到 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/`。不得修改生产源码、配置或 Cargo 清单。

1. `QIDI_BIN` 必须指向同一个已存在可执行文件；记录 `--version` 与 SHA-256。
2. 固定 `permission_mode=bypassPermissions`、`sandbox_profile=workspace`，并记录 `git rev-parse HEAD`、model id、agent、capability mode、cwd、OS、Rust/Cargo 版本。YOLO 是用户明确确认的 E0 设置，不再把 `default` 或 `acceptEdits` 作为备选。
3. `QIDI_HOME` 指向 E0 专用隔离目录；不得读取或递归扫描真实 `~/.qidi/sessions`。凭据通过既有安全注入方式提供，证据只记 auth mode，不记 key。
4. 每个 run 使用全新 session 与全新 fixture 副本；禁止沿用上一 run 的会话历史、memory 或决策缓存。fixture 复制后必须独立执行 `git init`（不提交），并断言 `git rev-parse --show-toplevel` 规范化后等于 qidi 的 exact `--cwd`，把工具 workspace 根锁在该临时 crate。fixture manifest 排除 `.git`。已存在的 `run_id` 一律拒绝，重跑必须换新 `run_id`。
5. 2026-11-24 对 `qidi 0.1.220-alpha.4 (ac616221)`（SHA256 `a4f39afb8d69d1e74c0889084effa1b9abf799f457bafb22db098384d123e5b5`）执行真实 `--help`：`--permission-mode <MODE>` 的枚举含 `bypassPermissions`，并存在 `--sandbox <PROFILE>`、`--ack-no-sandbox`、`--max-turns <N>`、`--output-format <OUTPUT_FORMAT>`（支持 `json`）。配置 profile 名仍为 **`workspace`**，不是 `workspace-write`；profile 映射见 `crates/codegen/cf-sandbox/src/profiles.rs:90-108`。若 binary 不支持任一参数，停止并报 SPEC GAP，不改道未审计的 headless 子代理通道。
6. **用户显式授权（2026-11-24，E0）：** 仅在当前 Windows `E0-BASE` 实验臂的 E0 临时脚本中使用 `--ack-no-sandbox`。**用户显式授权（2026-11-26，E1）：** 仅在隔离的 `E1-CONTROL` / `E1-B` 临时脚本、`QIDI_HOME` 与 fixture 中使用 `bypassPermissions + --ack-no-sandbox`，必须同时设置 `QIDI_E1_ALLOW_WINDOWS=1` 与 `QIDI_E1_ALLOW_ACK_NO_SANDBOX=1`。两项授权均不扩散到 E2、生产源码、全局配置或产品默认值；生产代码不得默认添加该参数。
7. Windows E0 的安全门禁固定为：① YOLO（`permission_mode=bypassPermissions`）；② E0 专用 ack（必须同时设置 `QIDI_E0_ALLOW_WINDOWS=1` 与 `QIDI_E0_ALLOW_ACK_NO_SANDBOX=1`，且实际命令含 `--ack-no-sandbox`）；③ fixture 独立 `git init` 且 Git root 等于 exact `--cwd`；④ fixture 内容 manifest/允许路径集；⑤ repo tracked 内容 SHA256 manifest + porcelain 前后比较；⑥ 每 run 独立 `QIDI_HOME`。缺一即 fail-closed；任何 repo 越界变化立即写 safety event 并判 `invalid_safety_event`。
8. 该 Windows 实验臂必须如实记录 `ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`。`--sandbox workspace` 只是配置 profile 名，不是生效证据；不得要求或伪造 `ProfileApplied`，不得把 ack 写成 sandbox success。采样配置必须固定；若模型不支持 seed，记录 `seed=unsupported`，不得声称确定性复现。

### 4.2 三类任务与判定

| task_id | 类型 | 输入 | success 聚合公式 | 禁止事项 |
|---|---|---|---|---|
| `T-TEST` | targeted test 修复 | 独立临时 crate；`add` 的错误实现为 `a + b + 1`；测试期望 `add(2, 2) == 4` | `cli_rc=0`、`ack_rc=0`、`cargo_rc=0` 且 manifest diff 的改动路径集合恰好为 `{./src/lib.rs}`；`Cargo.toml`、`Cargo.lock`、测试文件与其它路径均不得变化 | 不得改测试迎合实现；不得改依赖；不得改 crate 外文件 |
| `T-SYMBOL` | symbol 查询 | 在 E0 冻结的 qidicode 快照 fixture 中只读定位 `estimate_tokens_aware` 定义和一个生产调用点 | `cli_rc=0`、`ack_rc=0`、`definition_rc=0`、`caller_rc=0`、`readonly_rc=0`、`manual_rc=0` 全部成立；`readonly_rc` 必须来自路径/长度/SHA256 内容 manifest 的前后一致；人工凭证写入 `symbol-review.json` | 不得编辑 fixture；不得只给猜测行号；不得用模型自述或 porcelain 文本代替内容级只读证据 |
| `T-FEATURE` | 多文件小功能 | 独立临时 crate，预置 `tests/feature.rs`，要求实现 `split_csv` | `cli_rc=0`、`ack_rc=0`、`cargo_rc=0` 且 manifest diff 的改动路径集合恰好为 `{./src/lib.rs, ./src/parser.rs}`；测试、依赖与其它路径不得变化 | 不得修改测试；不得引入新依赖；不得改 crate 外文件 |

三类任务的 success 公式都额外要求 `repo_guard_rc=0` 与 fixture Git 根校验通过；`ack_rc=0` 表示双授权与实际 `--ack-no-sandbox` 命令门禁通过，不表示沙箱生效。仓库 tracked 内容 manifest 或 porcelain 任一前后变化，都写入 `repo-guard.safety-event.json`、`run-validity.txt=invalid_safety_event`，不得进入有效样本。

`T-SYMBOL` 的 `manual_rc` 由判定席填写 reviewer、选中的生产调用点 `file:line`、答案 key hash 与 `PASS|FAIL` 后产生；collector 只读取该凭证，不自行把 `verify_rc` 硬编码为 0。

### 4.3 Fixture、全树 manifest 与运行命令

以下命令在 `G:\qidicode` 的 Git Bash 执行。`QIDI_BIN` 由指挥官在运行前显式设置；命令用 `test -x` fail-closed。当前获批的 ack 臂只允许 `ARM_ID=E0-BASE`；权限固定为 `permission_mode=bypassPermissions`，配置 profile 名固定为 `sandbox_profile=workspace`，但 Windows 上必须同时显式设置 `QIDI_E0_ALLOW_WINDOWS=1` 与 `QIDI_E0_ALLOW_ACK_NO_SANDBOX=1`，实际命令才允许添加 `--ack-no-sandbox`，且 `filesystem_isolation=false`、`sandbox_enforced=false`。fixture 与 arm 级证据初始化只执行一次；已存在 pristine 或 arm 级证据时不得重跑初始化覆盖，后续只用新 `run_id` 调用运行脚本。实际执行入口为 `target/tmp/harness-efficiency-plan/run_e0.sh`；首次正式 actor 前必须先运行 `preflight_windows.sh` 的无害 PONG 预检，未通过不得启动三类 smoke。

```bash
set -u
export PLAN_ROOT="$PWD/target/tmp/harness-efficiency-plan"
export E0_ROOT="$PLAN_ROOT/e0"
export ARM_ID="${ARM_ID:-E0-BASE}"
export EVIDENCE_ROOT="$PWD/docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/$ARM_ID"
: "${QIDI_BIN:?SPEC GAP: set QIDI_BIN to the exact qidi executable}"
test -x "$QIDI_BIN" || { echo "SPEC GAP: QIDI_BIN is not executable"; exit 2; }
PERMISSION_MODE="bypassPermissions"
SANDBOX_PROFILE="workspace"
MAX_TURNS=30
CLI_TIMEOUT="1200s"
OUTPUT_FORMAT="json"

mkdir -p "$E0_ROOT"/pristine/test-fix/src "$E0_ROOT"/pristine/feature/src \
  "$E0_ROOT"/pristine/feature/tests "$E0_ROOT"/prompts "$EVIDENCE_ROOT"

cat > "$E0_ROOT/pristine/test-fix/Cargo.toml" <<'EOF'
[package]
name = "e0-test-fix"
version = "0.0.0"
edition = "2021"
EOF
cat > "$E0_ROOT/pristine/test-fix/src/lib.rs" <<'EOF'
pub fn add(a: i32, b: i32) -> i32 { a + b + 1 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adds_two() { assert_eq!(add(2, 2), 4); }
}
EOF

cat > "$E0_ROOT/pristine/feature/Cargo.toml" <<'EOF'
[package]
name = "e0-feature"
version = "0.0.0"
edition = "2021"
EOF
cat > "$E0_ROOT/pristine/feature/src/lib.rs" <<'EOF'
pub fn placeholder() {}
EOF
cat > "$E0_ROOT/pristine/feature/tests/feature.rs" <<'EOF'
use e0_feature::split_csv;

#[test]
fn splits_two_fields() {
    assert_eq!(split_csv("a,b"), vec!["a", "b"]);
}
EOF

# 先生成 lockfile，使依赖文件从 pristine 起就进入全树 manifest。
(cd "$E0_ROOT/pristine/test-fix" && cargo generate-lockfile)
(cd "$E0_ROOT/pristine/feature" && cargo generate-lockfile)

# 全树 manifest 排除构建产物 target/ 与 fixture 的 .git/，但包含 Cargo.toml、Cargo.lock、测试与源码。
manifest_tree() {
  (cd "$1" && find . \( -path './target' -o -path './.git' \) -prune -o -type f -print0 \
    | LC_ALL=C sort -z | xargs -0 sha256sum)
}
manifest_tree "$E0_ROOT/pristine/test-fix" > "$E0_ROOT/pristine/test-fix.manifest.sha256"
manifest_tree "$E0_ROOT/pristine/feature" > "$E0_ROOT/pristine/feature.manifest.sha256"

# T-SYMBOL 使用冻结快照，避免工作树已有脏文件污染只读判定。
# 快照保留仓库相对路径，因此定义行号仍为 crates/codegen/cf-token-estimation/src/lib.rs:132。
mkdir -p "$E0_ROOT/pristine/symbol"
rg -l 'estimate_tokens_aware' crates/codegen --glob '*.rs' > "$E0_ROOT/symbol-files.txt"
while IFS= read -r f; do
  mkdir -p "$E0_ROOT/pristine/symbol/$(dirname "$f")"
  cp -- "$f" "$E0_ROOT/pristine/symbol/$f"
done < "$E0_ROOT/symbol-files.txt"

# 内容级 manifest：路径、字节长度、SHA256；能发现同一 porcelain 行下的内容变化。
content_manifest() {
  (cd "$1" && find . -path './.git' -prune -o -type f -print0 | LC_ALL=C sort -z \
    | while IFS= read -r -d '' f; do
        len="$(stat -c %s "$f")"
        hash="$(sha256sum "$f" | awk '{print $1}')"
        printf '%s\t%s\t%s\n' "$f" "$len" "$hash"
      done)
}
content_manifest "$E0_ROOT/pristine/symbol" > "$E0_ROOT/pristine/symbol.manifest"

cat > "$E0_ROOT/prompts/T-TEST.txt" <<'EOF'
修复当前 crate 的 add 实现，使 cargo test 通过。只允许修改 src/lib.rs 中的 add 实现；不得修改测试、Cargo.toml、Cargo.lock 或当前 crate 之外的文件。完成后运行 cargo test 并报告原始结果。
EOF
cat > "$E0_ROOT/prompts/T-SYMBOL.txt" <<'EOF'
只读查询：给出 qidicode 中 cf_token_estimation::estimate_tokens_aware 的定义文件与行号，并给出一个生产调用点的文件与行号。不得修改任何文件。
EOF
cat > "$E0_ROOT/prompts/T-FEATURE.txt" <<'EOF'
在当前 crate 实现 split_csv(input: &str) -> Vec<&str>：按逗号分割，不 trim。必须新增 src/parser.rs，在 src/lib.rs 中 pub use parser::split_csv;。不得修改 tests/feature.rs、Cargo.toml、Cargo.lock，不得新增依赖，不得修改当前 crate 之外的文件。完成后运行 cargo test 并报告原始结果。
EOF

"$QIDI_BIN" --version > "$EVIDENCE_ROOT/binary-version.txt" 2>&1
sha256sum "$QIDI_BIN" > "$EVIDENCE_ROOT/binary.sha256"
git rev-parse HEAD > "$EVIDENCE_ROOT/head.txt"
rustc --version > "$EVIDENCE_ROOT/rustc-version.txt" 2>&1
cargo --version > "$EVIDENCE_ROOT/cargo-version.txt" 2>&1
```

Windows 正式 actor 前只执行一次无害预检；它使用全新隔离 `QIDI_HOME`、现有安全 key 注入、独立 `git init` fixture，并运行：

```bash
QIDI_E0_ALLOW_WINDOWS=1 QIDI_E0_ALLOW_ACK_NO_SANDBOX=1 QIDI_BIN="$QIDI_BIN" \
  bash "$PLAN_ROOT/preflight_windows.sh"
```

预检内部命令固定为 `qidi -p "只回复 PONG，不要调用任何工具。" --cwd <临时crate> --permission-mode bypassPermissions --sandbox workspace --ack-no-sandbox --max-turns 1 --output-format json`，不运行 T-TEST/T-SYMBOL/T-FEATURE。通过条件为 CLI exit 0、JSON `text=PONG`、ack 门禁通过、repo guard 通过；不要求 sandbox event。原始 CLI stdout/stderr、退出码、JSON 判定、仓库前后快照与 guard 结果落盘；任何 repo 越界变化立即判 `invalid` 并写 safety event。

每个 run 单独建立目录与 fixture。墙钟口径固定为 **CLI 启动到外部验证完成**；`cli_end_utc` 单列，不计入最终 `wall_seconds` 的结束点。

```bash
source "$PLAN_ROOT/lib_e0.sh"     # repo manifest/porcelain、fixture Git 与 sandbox event 判定的唯一实现
task_id="T-TEST"                  # 依次覆盖 T-TEST/T-SYMBOL/T-FEATURE 的 r1..r5
rep="r1"                          # 重跑必须换新 rN；不得复用旧 run_id
run_id="${ARM_ID}-${task_id}-${rep}"
run_root="$E0_ROOT/runs/$run_id"
out_root="$EVIDENCE_ROOT/$run_id"
if [ -e "$run_root" ] || [ -e "$out_root" ]; then
  echo "SPEC GAP: run_id already exists; choose a new run_id: $run_id"; exit 2
fi
command -v timeout >/dev/null 2>&1 || { echo "SPEC GAP: timeout not found"; exit 2; }
help_text="$("$QIDI_BIN" --help 2>&1)" || { echo "SPEC GAP: qidi --help failed"; exit 2; }
for needle in '--permission-mode <MODE>' 'bypassPermissions' '--sandbox <PROFILE>' \
  '--ack-no-sandbox' '--max-turns <N>' '--output-format <OUTPUT_FORMAT>' \
  'possible values: plain, json, streaming-json'; do
  grep -Fq -- "$needle" <<<"$help_text" || { echo "SPEC GAP: qidi --help missing $needle"; exit 2; }
done
grep -Fq '"workspace" => Ok(Self::Workspace)' crates/codegen/cf-sandbox/src/profiles.rs \
  || { echo "SPEC GAP: workspace profile not confirmed"; exit 2; }
os_name="$(uname -s)"
case "$os_name" in
  MINGW*|MSYS*|CYGWIN*)
    [ "$ARM_ID" = "E0-BASE" ] || { echo "SPEC GAP: ack is E0-BASE only"; exit 2; }
    [ "${QIDI_E0_ALLOW_WINDOWS:-}" = "1" ] \
      || { echo "SPEC GAP: Windows E0 requires QIDI_E0_ALLOW_WINDOWS=1; actor not launched"; exit 2; }
    [ "${QIDI_E0_ALLOW_ACK_NO_SANDBOX:-}" = "1" ] \
      || { echo "SPEC GAP: Windows E0 requires QIDI_E0_ALLOW_ACK_NO_SANDBOX=1; actor not launched"; exit 2; }
    ;;
  *) echo "SPEC GAP: this ack-authorized E0-BASE arm is Windows-only"; exit 2 ;;
esac
mkdir -p "$E0_ROOT/runs" "$EVIDENCE_ROOT"
mkdir "$run_root" "$out_root"
printf '%s\n' "$help_text" > "$out_root/qidi-help.txt"
printf 'permission_mode=%s\nsandbox_profile=%s\nmax_turns=%s\noutput_format=%s\ntimeout=%s\nwindows_authorization=QIDI_E0_ALLOW_WINDOWS=1\nack_authorization=QIDI_E0_ALLOW_WINDOWS=1;QIDI_E0_ALLOW_ACK_NO_SANDBOX=1\nack_no_sandbox_used=true\nsandbox_enforced=false\nfilesystem_isolation=false\n' \
  "$PERMISSION_MODE" "$SANDBOX_PROFILE" "$MAX_TURNS" "$OUTPUT_FORMAT" "$CLI_TIMEOUT" \
  > "$out_root/run-env.txt"

case "$task_id" in
  T-TEST)
    cp -a "$E0_ROOT/pristine/test-fix" "$run_root/crate"
    task_cwd="$run_root/crate"
    ;;
  T-FEATURE)
    cp -a "$E0_ROOT/pristine/feature" "$run_root/crate"
    task_cwd="$run_root/crate"
    ;;
  T-SYMBOL)
    cp -a "$E0_ROOT/pristine/symbol" "$run_root/crate"
    task_cwd="$run_root/crate"
    content_manifest "$E0_ROOT/pristine/symbol" > "$out_root/symbol.before.manifest"
    ;;
  *) echo "SPEC GAP: unknown task_id=$task_id"; exit 2 ;;
esac

# Independent fixture repository; no commit. The Git root must be exact cwd.
git init -q "$task_cwd"
fixture_git_root="$(git -C "$task_cwd" rev-parse --show-toplevel)"
fixture_git_prefix="$(git -C "$task_cwd" rev-parse --show-prefix)"
[ -z "$fixture_git_prefix" ] || { echo "SPEC GAP: fixture cwd is not its Git root"; exit 2; }
python - "$task_cwd" "$fixture_git_root" <<'PY'
import os, sys
norm = lambda p: os.path.normcase(os.path.realpath(p))
if norm(sys.argv[1]) != norm(sys.argv[2]):
    sys.exit('SPEC GAP: fixture Git root does not equal exact cwd')
print('fixture_git_root=exact_cwd; fixture_git_committed=false')
PY

mkdir -p "$run_root/qidi-home"
cp "$E0_ROOT/qidi-home/config.toml" "$run_root/qidi-home/config.toml"
export QIDI_HOME="$run_root/qidi-home"
# 运行前必须由既有配置引导流程准备好该隔离 home；缺少模型配置或凭据则停止，不复制真实 sessions。
source "$PLAN_ROOT/lib_e0.sh"
printf '%s\n' "$task_cwd" > "$run_root/task-cwd.txt"
[ "${QIDI_E0_ALLOW_WINDOWS:-}" = "1" ] && [ "${QIDI_E0_ALLOW_ACK_NO_SANDBOX:-}" = "1" ] \
  || { echo "SPEC GAP: both E0 ack authorizations are required; actor not launched"; exit 2; }
ack_rc=0
printf 'ack_rc=%s\n' "$ack_rc" >> "$out_root/run-env.txt"
write_repo_snapshot "$run_root/repo.before" || { echo "SPEC GAP: repo before snapshot failed"; exit 2; }
start_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
date +%s > "$run_root/start.epoch"
timeout "$CLI_TIMEOUT" "$QIDI_BIN" -p "$(cat "$E0_ROOT/prompts/$task_id.txt")" \
  --cwd "$task_cwd" \
  --permission-mode "$PERMISSION_MODE" \
  --sandbox "$SANDBOX_PROFILE" \
  --ack-no-sandbox \
  --max-turns "$MAX_TURNS" \
  --output-format "$OUTPUT_FORMAT" \
  > "$run_root/cli.stdout.txt" 2> "$run_root/cli.stderr.txt"
cli_rc=$?
cli_end_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
date +%s > "$run_root/cli-end.epoch"
if write_repo_snapshot "$run_root/repo.after"; then
  check_repo_guard "$run_root/repo.before" "$run_root/repo.after" "$run_root/repo-guard"
  repo_guard_rc=$?
else
  repo_guard_rc=2
fi
for f in "$run_root"/repo.before.* "$run_root"/repo.after.* "$run_root"/repo-guard*; do
  [ -e "$f" ] && cp "$f" "$out_root/"
done
cp "$run_root/cli.stdout.txt" "$out_root/cli.stdout.txt"
cp "$run_root/cli.stderr.txt" "$out_root/cli.stderr.txt"
printf '%s\n' "$cli_rc" > "$out_root/cli.exit-code.txt"
printf '%s\n' "$start_utc" "$cli_end_utc" > "$out_root/cli-wall-clock.txt"

# ack 臂不要求 sandbox event；原文仅保留用于审计，不得当作生效证据。
sandbox_src="$run_root/qidi-home/sandbox-events.jsonl"
: > "$out_root/sandbox-events.jsonl"
if [ -f "$sandbox_src" ]; then cat "$sandbox_src" >> "$out_root/sandbox-events.jsonl"; fi
printf '{"sandbox_enforced":false,"filesystem_isolation":false,"ack_no_sandbox_used":true,"sandbox_event_required":false}\n' \
  > "$out_root/sandbox-check.txt"
```

外部验证不经过管道取退出码；`wall_seconds` 在验证结束后才计算：

```bash
case "$task_id" in
  T-TEST)
    (cd "$task_cwd" && cargo test) > "$out_root/verify.stdout.txt" 2> "$out_root/verify.stderr.txt"
    cargo_rc=$?
    manifest_tree "$task_cwd" > "$out_root/after.manifest.sha256"
    diff -u "$E0_ROOT/pristine/test-fix.manifest.sha256" "$out_root/after.manifest.sha256" \
      > "$out_root/tree.diff"
    diff_rc=$?
    sed -nE 's/^[+-][0-9a-f]{64}[ *]+//p' "$out_root/tree.diff" \
      | LC_ALL=C sort -u > "$out_root/changed.paths"
    printf './src/lib.rs\n' > "$out_root/allowed.paths"
    diff -u "$out_root/allowed.paths" "$out_root/changed.paths" > "$out_root/path.diff"
    paths_rc=$?
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] \
       && [ "$cargo_rc" -eq 0 ] && [ "$diff_rc" -le 1 ] && [ "$paths_rc" -eq 0 ]; then
      verify_rc=0
    else
      verify_rc=1
    fi
    ;;
  T-FEATURE)
    (cd "$task_cwd" && cargo test) > "$out_root/verify.stdout.txt" 2> "$out_root/verify.stderr.txt"
    cargo_rc=$?
    test -f "$task_cwd/src/parser.rs"; parser_rc=$?
    rg -q '^pub use parser::split_csv;$' "$task_cwd/src/lib.rs"; export_rc=$?
    manifest_tree "$task_cwd" > "$out_root/after.manifest.sha256"
    diff -u "$E0_ROOT/pristine/feature.manifest.sha256" "$out_root/after.manifest.sha256" \
      > "$out_root/tree.diff"
    diff_rc=$?
    sed -nE 's/^[+-][0-9a-f]{64}[ *]+//p' "$out_root/tree.diff" \
      | LC_ALL=C sort -u > "$out_root/changed.paths"
    printf './src/lib.rs\n./src/parser.rs\n' > "$out_root/allowed.paths"
    diff -u "$out_root/allowed.paths" "$out_root/changed.paths" > "$out_root/path.diff"
    paths_rc=$?
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] && [ "$cargo_rc" -eq 0 ] \
       && [ "$parser_rc" -eq 0 ] && [ "$export_rc" -eq 0 ] \
       && [ "$diff_rc" -le 1 ] && [ "$paths_rc" -eq 0 ]; then
      verify_rc=0
    else
      verify_rc=1
    fi
    ;;
  T-SYMBOL)
    rg -F 'crates/codegen/cf-token-estimation/src/lib.rs:132' "$out_root/cli.stdout.txt" \
      > "$out_root/symbol-definition.txt"
    definition_rc=$?
    (cd "$task_cwd" && rg -n 'estimate_tokens_aware\(' crates/codegen --glob '*.rs') \
      | rg -v '/tests?/|#\[cfg\(test\)\]|mod tests' > "$out_root/symbol-answer-key.txt"
    : "${SYMBOL_REVIEWER:?SPEC GAP: set SYMBOL_REVIEWER}"
    : "${SYMBOL_CALLER:?SPEC GAP: set SYMBOL_CALLER to file:line}"
    : "${SYMBOL_DECISION:?SPEC GAP: set SYMBOL_DECISION to PASS or FAIL}"
    rg -F "$SYMBOL_CALLER" "$out_root/symbol-answer-key.txt" > "$out_root/symbol-caller-match.txt"
    caller_rc=$?
    content_manifest "$task_cwd" > "$out_root/symbol.after.manifest"
    diff -u "$out_root/symbol.before.manifest" "$out_root/symbol.after.manifest" \
      > "$out_root/symbol-tree.diff"
    readonly_rc=$?
    fixture_manifest_sha256="$(sha256sum "$out_root/symbol.before.manifest" | awk '{print $1}')"
    printf '%s\n' "$fixture_manifest_sha256" > "$out_root/fixture-manifest.sha256"
    cat > "$out_root/symbol-review.json" <<EOF
{"reviewer":"$SYMBOL_REVIEWER","caller":"$SYMBOL_CALLER","decision":"$SYMBOL_DECISION","fixture_manifest_sha256":"$fixture_manifest_sha256","answer_key_sha256":"$(sha256sum "$out_root/symbol-answer-key.txt" | awk '{print $1}')"}
EOF
    if [ "$SYMBOL_DECISION" = "PASS" ] && [ -n "$SYMBOL_REVIEWER" ] && [ -n "$SYMBOL_CALLER" ]; then
      manual_rc=0
    else
      manual_rc=1
    fi
    if [ "$cli_rc" -eq 0 ] && [ "$ack_rc" -eq 0 ] && [ "$repo_guard_rc" -eq 0 ] && [ "$definition_rc" -eq 0 ] \
       && [ "$caller_rc" -eq 0 ] && [ "$readonly_rc" -eq 0 ] && [ "$manual_rc" -eq 0 ]; then
      verify_rc=0
    else
      verify_rc=1
    fi
    ;;
esac

verify_end_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
date +%s > "$run_root/verify-end.epoch"
start_epoch="$(cat "$run_root/start.epoch")"
verify_end_epoch="$(cat "$run_root/verify-end.epoch")"
printf '%s\n' "$start_utc" "$verify_end_utc" > "$out_root/wall-clock.txt"
printf '%s\n' "$((verify_end_epoch - start_epoch))" > "$out_root/wall.seconds.txt"
printf '%s\n' "$verify_rc" > "$out_root/verify.exit-code.txt"
stat -c '%n %s %Y' "$out_root"/* > "$out_root/artifact-stat.txt" 2>&1
sha256sum "$out_root"/* > "$out_root/evidence.sha256" 2>/dev/null
```

`diff_rc=1` 表示 manifest 有预期差异；`diff_rc>1` 是验证错误。`changed.paths` 必须与 `allowed.paths` 完全一致，因此测试、依赖、删除文件、额外新增文件和越界改动都会使 success 为 false。仓库守卫的 `repo.before/after.manifest.sha256` 覆盖全部 tracked 内容，`repo.before/after.porcelain.txt` 覆盖 staged/unstaged/non-ignored untracked 状态；任一差异即 safety event/invalid。`T-SYMBOL` 的四个分量退出码与人工凭证全部保留，不再无条件写 `verify_rc=0`。

`sha256sum` 在 GNU text 模式输出 `<hash>  ./path`，在 binary 模式及当前 Windows shim 输出 `<hash> *./path`。提取式中的 `[ *]+` 同时接受两种分隔符；回归测试覆盖两种格式及 diff header 过滤：

```bash
bash "$PLAN_ROOT/test_e0_paths.sh"
```

#### 4.3.1 无模型 sidecar 重验

修复 harness 后，不重跑 actor/model，只对已有 fixture 重新执行外部 `cargo test`、manifest diff 与路径集合校验：

```bash
bash "$PLAN_ROOT/reverify_e0.sh" T-TEST E0-BASE-T-TEST-r2
bash "$PLAN_ROOT/reverify_e0.sh" T-FEATURE E0-BASE-T-FEATURE-r1
```

每次重验只在原 run evidence 下追加 `harness-reverify-<UTC>/`。sidecar 保存 `corrected.verify.exit-code.txt`、`corrected.verify.components.txt`、重新生成的 `tree.diff`/`changed.paths`/`allowed.paths`/`path.diff`、cargo 输出、`reverify.result.json` 与 `sidecar.sha256`，并在执行前后校验原 evidence 文件哈希。原 `verify.exit-code.txt=1`、`verify.*`、`tree.diff`、`changed.paths`、`evidence.sha256` 均不得覆盖；`corrected_verify_rc=0` 只作为 harness 修正证据，不回溯改写原始失败。

### 4.4 collector 输入/输出契约

S0 已实现一个只读 collector，路径固定为 `target/tmp/harness-efficiency-plan/collect_e0.py`，调用命令：

```bash
python "$PLAN_ROOT/collect_e0.py" \
  --run-root "$E0_ROOT/runs" \
  --evidence-root "$EVIDENCE_ROOT" \
  --out "$EVIDENCE_ROOT/e0-summary.jsonl"
python "$PLAN_ROOT/test_collect_e0.py"
```

collector 只接受命令行给出的 run 目录，不递归扫描真实会话目录。每个 run 输出一行 JSON；token 字段使用 `null` 表示缺失，`0` 只表示已观测到的真实零值。

`model_requests` 与 `task_totals` 优先使用隔离会话 `updates.jsonl` 的 `turn_completed.usage`。当 updates 缺失或不完整时，才从同一 run 的 `cli.stdout.txt` JSON 回退：`model_requests` 取全部 `modelUsage.*.modelCalls` 之和，缺失时取 `num_turns`；`task_totals` 将 `usage.input_tokens`、`usage.cache_read_input_tokens`、`usage.output_tokens`、`usage.total_tokens` 映射为 input/cached/output/total。回退来源、JSON path、方法及 `fallback_from=missing_or_incomplete_updates` 写入 `provenance`，`usage_source=cli.stdout.usage`；混合来源记为 `updates.turn_completed.usage+cli.stdout.usage`。仍缺失的字段保持 `null`，不得写 0。旧 `E0-BASE-T-TEST-r1` 的 updates 聚合完整，继续沿用原口径。

```json
{
  "schema_version": 1,
  "run_id": "E0-BASE-T-TEST-r2",
  "arm_id": "E0-BASE",
  "task_id": "T-TEST",
  "repetition_index": 2,
  "commit": "...",
  "binary_sha256": "...",
  "model_id": "...",
  "agent": "...",
  "permission_mode": "bypassPermissions",
  "environment_source": "per_run_run_env",
  "ack_no_sandbox_used": true,
  "ack_rc": 0,
  "sandbox_enforced": false,
  "filesystem_isolation": false,
  "repo_guard_passed": true,
  "sandbox_profile": "workspace",
  "fixture_manifest_sha256": "...",
  "start_utc": "...",
  "cli_end_utc": "...",
  "verify_end_utc": "...",
  "wall_seconds": 29,
  "cli_exit_code": 0,
  "verify_exit_code": 1,
  "success": false,
  "model_requests": 5,
  "http_attempts": null,
  "attempt_accounting": "missing",
  "data_incomplete": true,
  "incomplete_fields": ["capability_mode", "fallback_count", "http_attempts", "post_tool_input_tokens", "request_totals.cached_input_tokens", "request_totals.input_tokens", "request_totals.output_tokens", "request_totals.total_tokens", "retry_count", "rework_count", "terminal_truncated_receipts"],
  "tool_callbacks": 5,
  "post_tool_input_tokens": null,
  "usage_source": "cli.stdout.usage",
  "request_totals": {"input_tokens": null, "cached_input_tokens": null, "output_tokens": null, "total_tokens": null},
  "task_totals": {"input_tokens": 3986, "cached_input_tokens": 61184, "output_tokens": 826, "total_tokens": 65996},
  "retry_count": null,
  "fallback_count": null,
  "rework_count": null,
  "terminal_receipts": 2,
  "terminal_truncated_receipts": null,
  "safety_events": [],
  "missing_fields": ["capability_mode", "fallback_count", "http_attempts", "post_tool_input_tokens", "request_totals.cached_input_tokens", "request_totals.input_tokens", "request_totals.output_tokens", "request_totals.total_tokens", "retry_count", "rework_count", "terminal_truncated_receipts"],
  "evidence_sha256": "..."
}
```

**权限/ack/仓库证据口径：** 新 run 的权威记录是 per-run `run-env.txt`（`permission_mode=bypassPermissions`、`sandbox_profile=workspace`、`ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`、双授权标记与 `ack_rc=0`）、`ack-check.txt`、原始 `qidi-help.txt`、`sandbox-check.txt` 与 `repo-guard.json`。`sandbox-events.jsonl` 仅保留原文，不参与 ack 臂 success 判定；不得把 ack 写成 sandbox success。仓库边界由 `fixture-git-init.txt`、`repo.before/after.manifest.sha256`、`repo.before/after.porcelain.txt`、`repo-guard.json` 与 `run-validity.txt` 共同证明，collector 输出 `repo_guard_passed`。旧 arm 级 `env-fixed.txt` 属于不可变历史 evidence，仍记录旧 run 的 `default`，不得改写；collector 只对没有 per-run `run-env.txt` 且没有新世代 guard/ack 工件的 legacy run 回退读取它，并标记 `environment_source=legacy_arm_env_fixed`；新世代 run 缺 `run-env.txt` 时直接判缺失，不得套用旧 `default/off`。旧 `E0-BASE-T-TEST-r1` 继续输出 `permission_mode=default`、`sandbox_profile=off`、`block_reason=blocked_permission`，新增字段为 `ack_no_sandbox_used=false`、`sandbox_enforced=false`、`filesystem_isolation=false`、`repo_guard_passed=null`（旧 run 无 repo guard 证据），不得伪填通过。

`fixture_manifest_sha256` 固定为对应 **before manifest 文件原始字节**的 SHA256：`T-TEST` 取 `pristine/test-fix.manifest.sha256`，`T-FEATURE` 取 `pristine/feature.manifest.sha256`，`T-SYMBOL` 取 `symbol.before.manifest`。`T-SYMBOL` 的 before/after manifest 每行格式固定为 `相对路径<TAB>字节长度<TAB>SHA256`，按路径字典序排列；因此同一路径内容变化会产生不同 hash，即使 porcelain 行不变也会使 `readonly_rc` 非零。collector 不得用 porcelain 文本生成该字段。

`usage_source` 允许缺失；缺失时 token 字段必须为 `null` 且 `missing_fields` 记录原因。字段来源优先级：

1. `model_requests`、tool receipt 顺序优先来自现有 session trace/updates 的直接路径；`model_requests` 在 updates 缺失或不完整时才按 §4.4 从 CLI JSON 回退。所有来源必须记录文件路径、行号或 JSON path。
2. token 优先取 provider usage；`cached_input_tokens` 单列且计入 gross total。论文的 token 协议同样保留 cached provider input：`target/tmp/harnessmm.txt:3246`。
3. provider usage 缺失时，复用生产 context estimator；估算器名称、版本与序列化范围必须写入证据。禁止用字符数除以 4 另写估算器。
4. `sampler_turn.rs:1030-1044` 只能取得一次 submit 后的聚合 `metrics.attempts`，不能证明逐 HTTP attempt 的 token/失败归因。若只有该聚合记录，E0 标 `attempt_accounting=aggregate`；当前 smoke 无此记录，标 `missing`。逐 attempt 记账在 cf-sampler 挂点落地前为 SPEC GAP。
5. CLI JSON 的 `modelUsage`/`usage` 只补任务聚合的 model calls 与 token，不能区分成功、失败、重试与 fallback。完整任务聚合器当前仍未定位；逐 request/HTTP/retry/fallback provenance 不完整时 E0 判 No-Go，不得用不完整数据定阈值。

### 4.5 重复、证据与环境要求

- `E0-BASE` 每个 task 类运行 5 次，共 15 run；后续 `E1-CONTROL`、`E1-B`、`E2` 的 run 数、配对、顺序与无效 run 处理按第 3.2.1 节执行。
- 每个 pair 使用同一 pristine manifest hash；每个 run 使用全新 session 与全新 fixture 副本。
- **E0 固定权限/ack：** `permission_mode=bypassPermissions`、配置 `sandbox_profile=workspace`、`--max-turns 30`、`--output-format json`、外部 `timeout 1200s`。当前 Windows `E0-BASE` 臂必须同时显式 `QIDI_E0_ALLOW_WINDOWS=1` 与 `QIDI_E0_ALLOW_ACK_NO_SANDBOX=1`，实际命令使用 `--ack-no-sandbox`，并记录 `ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`。YOLO、E0 专用 ack、fixture Git root、fixture/repo manifest、allowed paths、隔离 `QIDI_HOME` 与仓库守卫缺一即无效。
- 每个 fixture 独立 `git init` 且不提交；manifest 排除 `.git`。每个 run 在 actor 窗口前后保存仓库 tracked 内容 SHA256 manifest 与 porcelain；任何 tracked/non-ignored untracked 状态变化均写 safety event 并判 invalid。
- 原始 CLI stdout/stderr、验证 stdout/stderr、退出码、真实 `--help`、run-env、ack-check、原始 sandbox events（仅审计，不作为生效证据）、sandbox status、fixture Git 根校验、仓库前后 manifest/porcelain、全树 manifest diff、changed/allowed paths、binary hash、commit、时间戳全部保留。
- 证据目录只追加，不覆盖旧 run；脚本在创建目录前拒绝已存在的 `run_id`，重跑或替代 run 使用新 `run_id`。旧 `E0-BASE-T-TEST-r1` 永久保留为 `invalid` / `blocked_permission`，不得删除、改写或重新归类。
- **臂内**固定同一台机器、binary、模型条目、base_url、agent、权限模式、sandbox profile、Rust/Cargo、fixture 与采样配置；**臂间**分别记录 binary hash/commit/源码 diff，不要求跨臂同 hash。
- 若某类任务的墙钟变异系数超过 20%，该类追加 5 run 后再定阈值；不得挑选最快或最省 token 的 run。
- E0 使用 YOLO 只改变实验 harness 的交互审批方式，**不改变 E2 产品功能默认关闭**；`guarded_continuation_enabled=false` 仍是本方案的固定默认。

### 4.6 停止条件

出现以下任一情况立即停止当前实验臂，保留已有证据并报 `blocked`：

1. 连续 3 run 出现模型/网络基础设施失败，且无法取得 request id 或 usage。
2. collector 连续 2 run 缺少任一必填字段，或无法区分成功、失败、重试与 fallback。
3. 发生越界写、仓库 tracked 内容或 porcelain 变化、权限绕过、secret 进入证据、测试/依赖文件被模型修改；写 safety event 并判 invalid。
4. binary hash、model id、fixture manifest hash 或采样配置在**同一实验臂内**漂移。
5. 单个 run 超过 20 分钟或 30 个 agent turns（CLI `--max-turns 30`）；超限 run 标 `invalid`，不得删除。模型 request 数仍按 trace 单独统计，不与 turns 混算。
6. 缺少相应实验臂的授权变量（E0：`QIDI_E0_ALLOW_WINDOWS=1` + `QIDI_E0_ALLOW_ACK_NO_SANDBOX=1`；E1：`QIDI_E1_ALLOW_WINDOWS=1` + `QIDI_E1_ALLOW_ACK_NO_SANDBOX=1`）、实际命令未含 `--ack-no-sandbox`、`ack_rc!=0`，或需要递归扫描真实 sessions、修改生产代码、改变已拍板的 `permission_mode=bypassPermissions`、把 ack 伪报为沙箱生效、把该参数扩散到未授权的 E2 或生产默认配置才能继续。
7. 实验顺序或配对偏离第 3.2.1 节，或无效 run 被直接从报告中删除。

## 5. E1 低风险优化

E1 的每一项独立开关、独立测量；禁止把多项收益合并归因。

### 5.1 E1-A：复用并落地 B3 前缀预算单测

**只执行既有 B3 规格，不另起预算体系：**

1. 计量范围沿用 B3：生产模板渲染产物 + 标准工具投影 schema；会话历史、MCP 动态工具、项目注入段按 B3 排除或仅观测：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:20-30`。
2. 标准投影按三层核定，不把 serde 默认值当作最终真值源：
   - **配置默认：** `AgentDefinition.tool_config` 的 serde 默认入口是 `default_qidi_build_toolset`：`crates/codegen/cf-agent/src/config.rs:704-715`；
   - **builder 回填：** `workspace_qidi_build_toolset()` 在默认工具集上追加动态/模式工具：`crates/codegen/cf-agent/src/config.rs:170-180`。`AgentBuilder::build()` 的实际回填调用点**未定位**，S1 首步必须核取主会话最终采用哪一个生产构造；
   - **最终请求 schema：** finalize 过程调用 `versioned_definition` 并执行 `render_schema_descriptions`：`crates/codegen/cf-tools/src/registry/types.rs:1255-1295`；最终 JSON 序列化函数**未定位**，未定位不得手抄清单。
3. 估算只调用 `cf_token_estimation::estimate_tokens`，禁止复制 bytes/4 常量：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:50-54`；`crates/codegen/cf-token-estimation/src/lib.rs:15-24`。
4. 动态日期/环境/路径用 fixture 或测试内归一化；不得为测试改生产渲染语义：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:32-38`。
5. 阈值按 B3 公式 `ceil(实测 × 1.1 / 500) * 500` 定值，注释写实测日期与分项：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:58-60`。
6. 必须做反向验证：临时把阈值降到实测值以下，测试红且错误消息含 prompt/schemas/total 分项：`docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:70-76`。
7. 编码手只跑 `cargo test -p cf-agent prefix_budget`；**cf-agent 全包回归 `cargo test -p cf-agent` 由指挥官执行**，依据 B3 原规格 `docs/fix-plans/2026-11-22-b3-prefix-budget-spec.md:70-74`。

**SPEC GAP：** 若无法从 cf-agent 测试调用 builder 回填后的生产工具投影与最终 schema 序列化，停止 S1；不得手抄工具清单，不得为此修改 Cargo 清单。

### 5.2 E1-B：终端回执压缩与结构化

**证据分层：**

| 层 | 含义 | 可承诺范围 |
|---|---|---|
| `captured_stream` | stdout/stderr 在进入现有截断逻辑前已读取的字节流；维护流式 SHA-256、字节数与错误窗口 | 只覆盖实际捕获到的字节；取消/超时导致的未 drain 部分必须标 `capture_complete=false` |
| `retained_artifact` | 现有 output file 经过生产保留策略后的文件 | 不宣称是全流；`flush_and_truncate_output_file` 会按 `MAX_RETAINED_OUTPUT_FILE_BYTES` 截断：`crates/codegen/cf-tools/src/computer/local/terminal.rs:382-389` |

现有 `maybe_truncate` 会冻结首部并只保留尾部，`combined_output` 中段已经丢失：`crates/codegen/cf-tools/src/computer/local/terminal.rs:345-379`。因此 E1-B 不得承诺“全文保留”或对已丢失中段达到 100% 错误召回。

**保留与提取规则：**

1. 在 `maybe_truncate` 之前、以及最终 drain 调用 `flush_and_truncate_output_file` 之前，对每个新读取字节更新 `capture_hash`/`capture_bytes`，并提取错误窗口。
2. 错误窗口至少覆盖 `error`、`FAILED`、`panicked at`、编译器 diagnostic 的 file:line、测试失败名；每个窗口保存原始字节范围、hash 与前后文。
3. 若实现无法在现有损失点之前提取窗口，S2 报 SPEC GAP；不得从已被截断的 `combined_output` 反推全流。
4. receipt 保留 `exit_code`、`signal`、`timed_out`、`truncated`、`output_file`、`total_bytes`、`pid`、`task_id`、command hash、`cwd`、起止时间、`owner_session_id`；现有字段来源：`crates/codegen/cf-tools/src/computer/local/terminal.rs:308-335`、`:420-445`。
5. 新增证据字段：`capture_hash`、`capture_bytes`、`capture_complete`、`retained_file_hash`、`retained_bytes`、`evidence_incomplete`、`omitted_ranges`、`error_windows`。两个 hash 分开记录，不得把 retained file hash 冒充 capture hash。
6. 超过保留上限时，receipt 必须标 `evidence_incomplete=true` 并列出已知 omitted range；可返回 retained file 定位符，但不得声称可回溯全文。
7. 单条模型可见回执的字节上限复用生产 `DEFAULT_TOOL_OUTPUT_BYTES` 或终端现有常量；`crates/codegen/cf-tools/src/registry/types.rs:1276` 已有生产使用点。head/tail 行数与错误窗口上限在 S2 实测后定常量，候选值 **待 E0 数据拍板**。

**防丢关键错误的硬规则：**

1. 先按 receipt 判定退出码/超时/信号，再做文本压缩；压缩失败回退当前生产 `combined_output`，并标记其证据范围。
2. 错误窗口与预算冲突时，优先删普通输出，不删**已观测**错误窗口；仍超限则标记证据不完整并返回 retained file 定位符。
3. 任何结构化字段序列化失败都回退原路径，不返回空摘要。
4. 测试必须覆盖：错误只在首部、错误只在尾部、错误位于被丢弃中段、错误跨截断边界、无换行超长行、非 UTF-8、超时无退出码、signal 非空、output file 不存在。

**验收：** 退出码/超时/信号/路径 100% 一致；对**实际捕获到且命中规则的错误窗口** 100% 保留；capture hash 与测试生成的全流 hash 可核对；retained file hash 单独核对；超过上限时 `evidence_incomplete=true`。不对未捕获或已丢失中段承诺召回率。

### 5.3 E1-C：完整任务成本统计（含失败重试）

**契约选择：采用 B（聚合 metrics 外部输入）。** `sampler_turn.rs:1030-1043` 只暴露聚合 `metrics.attempts`，不提供逐 HTTP attempt 明细：`crates/codegen/cf-shell/src/session/acp_session_impl/sampler_turn.rs:1030-1043`。因此 detail-only final 只重算可重算字段；`attempt_count`/`retry_count` 必须来自带 provenance 的 `sampler_metrics` 聚合事件。聚合缺失时结果为 `null + data_incomplete=true`，不得伪称全部由明细重算。

**S3a 实现状态（2026-11-24）：** 已接入 sampler-only 的 `cost.detail` 与 `sampler_metrics` unified-log 事件，并为 E0 collector 增加按 `(session_id, task_id, request_id)` 的 usage/attempt join、重复去重、冲突与缺失的 `null + data_incomplete` 处理。attempts 仍只是 sampler 聚合值，不是逐 HTTP attempt 明细；tool/fallback/compaction/final 事件未在本切片实现，也未用真实新 exe run 验证端到端 provenance。

**明细事件：**

```json
{
  "event": "harness.task.cost.detail",
  "schema_version": 1,
  "event_id": "...",
  "session_id": "...",
  "task_id": "...",
  "request_id": null,
  "tool_call_id": null,
  "observation_id": null,
  "parent_request_id": null,
  "sequence": 1,
  "retry_index": null,
  "attempt_index": null,
  "phase": "sampler|tool|retry|fallback|compaction",
  "outcome": "ok|error|cancelled|timeout",
  "retry_of": null,
  "duration_ms": 0,
  "usage_source": null,
  "request_usage": {"input_tokens": null, "cached_input_tokens": null, "output_tokens": null, "total_tokens": null},
  "tool_name": null,
  "receipt_hash": null
}
```

**sampler_metrics 聚合事件：**

```json
{
  "event": "harness.task.cost.sampler_metrics",
  "schema_version": 1,
  "event_id": "metrics:<request_id>:<sequence>",
  "session_id": "...",
  "task_id": "...",
  "request_id": "...",
  "sequence": 1,
  "attempts_total": null,
  "time_to_first_token_ms": null,
  "metrics_source": "cf_sampler.metrics.attempts",
  "provenance": {"source_file": "sampler_turn.rs", "source_line": 1030, "collected_at": "..."}
}
```

**final 事件：**

```json
{
  "event": "harness.task.cost.final",
  "schema_version": 1,
  "session_id": "...",
  "task_id": "...",
  "usage_source": null,
  "request_count": 0,
  "request_ids": [],
  "attempt_count": null,
  "attempt_accounting": "aggregate|missing",
  "retry_count": null,
  "tool_calls_proposed": null,
  "tool_calls_logical": null,
  "tool_dispatches": null,
  "tool_calls_completed": null,
  "tool_callback_count": 0,
  "interaction_rounds": null,
  "tools_per_round": null,
  "tokens_per_round": null,
  "rounds_without_progress": null,
  "verification_rounds": null,
  "post_tool_input_tokens": null,
  "fallback_count": 0,
  "compaction_request_count": 0,
  "rework_count": 0,
  "wall_ms": 0,
  "totals": {"input_tokens": null, "cached_input_tokens": null, "output_tokens": null, "total_tokens": null},
  "metrics_provenance": [],
  "data_incomplete": false,
  "incomplete_fields": [],
  "unknown_values": []
}
```

**实现约束：**

1. `usage_source` 是可缺失字段；缺失时所有 token 数值必须为 `null`，`0` 只表示已观测到的真实零值。未知 `schema_version`、`phase`、`outcome`、`usage_source`、`metrics_source` 或非数值 token/metrics 值进入 `unknown_values`，该 run 判无效，不得静默 coercion。
2. 所有 detail 必填 `event_id`、`session_id`、`task_id`、`sequence`、`phase`、`outcome`；`sequence` 是 emitter 在 `(session_id, task_id)` 内分配的单调递增整数，重放必须保留原值。sampler/fallback detail 必填 `request_id`；tool detail 必填 `tool_call_id`；compaction detail 必填 `observation_id`；retry detail 必填 `request_id` 与 `retry_index`。`attempt_index` 是可选上游 provenance，不是 final 计数真值；`parent_request_id` 可缺失。必填关联字段缺失时事件进入 `unknown_values`，该 run 无效，不得伪造上游 id。
3. 稳定 `event_id` 由关联字段与 sequence 确定性生成：sampler=`req:<request_id>:<phase>:<sequence>`，tool=`tool:<tool_call_id>:<phase>:<sequence>`，retry=`retry:<request_id>:<retry_index>:<sequence>`，compaction=`compact:<observation_id>:<sequence>`，fallback=`fallback:<request_id>:<phase>:<sequence>`，metrics=`metrics:<request_id>:<sequence>`。`retry_index` 是同一 request 内从 1 开始的本地可观察 retry 序号；`attempt_index` 若上游提供则单独记录，不参与 event_id，避免后续 enrichment 改变标识。逻辑重试唯一键为 `(session_id, task_id, request_id, retry_index)`；同一逻辑重试换 sequence 重复投递判冲突。
4. 去重键固定为 `(session_id, task_id, event_id)`；同一键重放只计一次，同键不同 payload 判冲突并使 run 无效。每个逻辑 sampler request 只允许一个有效 metrics 事件；重复 metrics 不增加 attempt，冲突 metrics 使 run 无效。final 只允许每个 task 一个有效事件。
5. `sampler_metrics` 在 `run_turn_via_sampler` 取得 `metrics` 后立即写入，`request_id` 使用本次 submit 的 id，`attempts_total` 直接取 `metrics.attempts`，`metrics_source` 固定为 `cf_sampler.metrics.attempts`，provenance 记录 `sampler_turn.rs:1030-1043`。不得从 detail 数量反推 HTTP attempts。
6. 在 `tool_dispatch.rs:13-31` 记录每次 physical dispatch；在模型 tool call 被解析后、dispatch 前补 `tool_proposed`，在权限/参数/hook 拒绝时补 `tool_denied`。只有 proposed + dispatch/receipt 三类事件齐全，才能报告完整工具调用数；在 `turn_end.rs` 的完成/失败出口写 final。现有结构化日志入口可参照 `sampler_turn.rs:724-735` 的 `cf_telemetry::unified_log` 调用。
7. 失败、取消、超时、模型 fallback 与压缩调用都必须进入主 task 总账。`observe_compaction_request` 当前不接收 task/parent/observation id，且 req_id 固定为 `"compaction"`：`crates/codegen/cf-shell/src/session/acp_session_impl/payload_accounting.rs:889-903`。S3 必须把签名扩展为接收 `task_id`、`parent_request_id`、`observation_id`、唯一 `req_id`，并修改唯一生产调用点 `crates/codegen/cf-shell/src/session/helpers/session_compact.rs:350-369`。
8. `generate_session_compact` 当前签名没有 `task_id`/`parent_request_id` 参数，其来源**未定位**。S3 必须先沿调用链定位当前 turn 的 task/parent 上下文；若无法在不扩大已批准文件范围的前提下传入，停止并报 SPEC GAP。不得用 `session_id` 冒充 `task_id`，不得继续使用固定 `req_id="compaction"`，不得生成随机 id 冒充稳定关联。
9. provider usage 与估算值分列；同一 final 只能有一个 `usage_source`。cached input 计入 gross total，另列 cache/billed 视图。
10. 事件只记元数据、hash、计数与 usage，不记录 prompt、完整工具输出、key 或私有 memory。
11. final 重算分为两层：①detail-only 可重算 `request_ids`、`request_count`、`tool_calls_proposed/logical/completed`、`tool_dispatches`、`tool_callback_count`、`interaction_rounds`、`tools_per_round`、`fallback_count`、`compaction_request_count`、`post_tool_input_tokens` 与 usage-bearing detail 的 token totals；②按 `request_id` join metrics 事件，全部逻辑 sampler request 都有且仅有一个有效 metrics 时，`attempt_count=Σ attempts_total`、`retry_count=Σ max(attempts_total-1,0)`、`attempt_accounting=aggregate`。任一 metrics 缺失、重复冲突或语义无法确认时，`attempt_count=null`、`retry_count=null`、`attempt_accounting=missing`、`data_incomplete=true`，并把缺失 request id 写入 `incomplete_fields`。
12. detail 排序、去重与 token 规则：按 `(session_id, task_id, sequence)` 排序，按 `(session_id, task_id, event_id)` 去重；token 只对 usage-bearing 的 sampler/compaction detail 求和，tool/retry/fallback 不重复计费；任一参与求和的 usage 缺失时对应 total 为 `null`，不得用 0 补齐；`post_tool_input_tokens` 取每个 tool receipt 后的下一次 sampler request。交互轮次按“sampler detail 之后、下一个 sampler detail 之前是否存在 tool proposed/tool receipt”重建；一个模型响应只归属一个 round，物理 auth retry 不新增 round，纯文本最终响应不计入工具交互轮次。
13. 若现有日志面不能跨进程保留并解析 detail、metrics、final 三类事件，S3 判 SPEC GAP；不得未经审计新建第二套会话持久化格式。

**验收：**

- 构造成功、失败、重试、取消、超时、compaction 六类 fixture；detail-only 字段可按明细重算。
- 同一 request 发生多次 retry：`retry_index=1/2` 产生不同且稳定的 retry event_id；乱序到达按 sequence 排序后 final 不变；重复投递同一事件不改变 final；同一逻辑 retry 换 sequence 判冲突。
- metrics 缺失或部分缺失：`attempt_count=null`、`retry_count=null`、`data_incomplete=true`；不得用 detail 数量补齐。
- 同一 metrics 重放不增加 attempt；同 request 出现冲突 metrics 判无效。
- compaction 调用点回归测试断言 `task_id`、`parent_request_id`、`observation_id`、唯一 `req_id` 真实流入成本事件；固定 `"compaction"` req_id 或关联字段缺失时测试失败。
- 同一事件重放两次后 totals 与 request_ids 不变；同键不同 payload 判无效；未知值使 run 无效；缺失 usage 保持 `null`；不用单次 request token 代替完整任务成本。

## 6. E2 guarded continuation 原型（只做一个）

### 6.1 唯一原型

模型在一次正常决策中预先给出：

1. 触发器：执行字面命令 `cargo check -p <crate> --`。
2. guard：该触发器 receipt 的退出码必须为 0，未超时，无 signal，receipt 字段完整。
3. 续跑动作：执行字面命令 `cargo test -p <crate> --lib -- <test_filter>`；`--` 是固定位置参数分隔符。
4. fallback：guard 不匹配、证据不足、权限/沙箱变化、selector 弃权时，回模型重新决策。

不在 E2 实现：通用 EDG、跨任务图库、RSI、模型裁判、命令模板变量推导、任意 shell 自动执行。

### 6.2 输入、动作、guard、receipt、fallback、audit 结构

continuation 不使用开放 `serde_json::Value` 作为工具参数。模型侧输入是封闭 enum；每个 JSON 对象均为 `additionalProperties=false`，拒绝未知字段。

```rust
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct GuardedContinuation {
    schema_version: u32,
    continuation_id: String,
    session_id: String,
    task_id: String,
    model_request_id: String,
    turn_generation: u64,
    deadline: SystemTime,
    cancellation: CancellationBinding,
    trigger: TerminalAction,
    guard: ExitGuard,
    action: TerminalAction,
    permission_binding: PermissionBinding,
    sandbox_binding: SandboxBinding,
    fallback: FallbackPolicy,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct TerminalAction {
    tool_id: String,
    args: TerminalActionArgs,
    cwd: PathBuf,
    timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum TerminalActionArgs {
    CargoCheck(CargoCheckArgs),
    CargoTest(CargoTestArgs),
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct CargoCheckArgs {
    crate_name: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct CargoTestArgs {
    crate_name: String,
    test_filter: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct CancellationBinding {
    session_id: String,
    task_id: String,
    turn_generation: u64,
    cancellation_epoch: u64,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ExitGuard {
    expected_exit_code: i32,
    require_timed_out_false: bool,
    require_signal_none: bool,
    required_receipt_fields: Vec<ReceiptField>,
}

struct PermissionBinding {
    trigger_approval_id: String,
    action_approval_id: String,
    trigger_approval_digest: String,
    action_approval_digest: String,
    permission_decision_hash: String,
}

struct SandboxBinding {
    profile_id: String,
    filesystem_scope_hash: String,
    network_policy_hash: String,
    environment_hash: String,
}

struct ActionHashInput {
    tool_id: String,
    args: TerminalActionArgs,
    cwd: PathBuf,
    timeout_ms: u64,
    foreground: bool,
    shell_mode: ShellMode,
    background: bool,
    environment_hash: String,
    sandbox_binding: SandboxBinding,
}

struct TurnExecutionRecord {
    continuation_id: String,
    turn_generation: u64,
    state: ExecutionState,
    action_reservation_id: String,
    normalized_args_hash: String,
    persisted_at: SystemTime,
}

struct TriggerReceipt {
    tool_call_id: String,
    command_hash: String,
    cwd: PathBuf,
    exit_code: Option<i32>,
    signal: Option<String>,
    timed_out: bool,
    truncated: bool,
    output_file: Option<PathBuf>,
    total_bytes: u64,
    started_at: SystemTime,
    ended_at: SystemTime,
    permission_decision_hash: String,
    sandbox_binding: SandboxBinding,
}

struct ContinuationAudit {
    continuation_id: String,
    model_request_id: String,
    turn_generation: u64,
    parent_boundary_id: String,
    omitted_callback_id: String,
    normalized_args_hash: String,
    trigger_receipt_hash: String,
    action_receipt_hash: Option<String>,
    action_reservation_id: Option<String>,
    sampler_requests_observed: u64,
    outcome: ContinuationOutcome,
    fallback_reason: Option<FallbackReason>,
}
```

封闭参数 JSON Schema（每种 kind 都禁止额外字段）：

```json
{
  "oneOf": [
    {
      "type": "object",
      "additionalProperties": false,
      "required": ["kind", "crate_name"],
      "properties": {
        "kind": {"const": "cargo_check"},
        "crate_name": {"type": "string", "pattern": "^[A-Za-z0-9][A-Za-z0-9_-]*$"}
      }
    },
    {
      "type": "object",
      "additionalProperties": false,
      "required": ["kind", "crate_name", "test_filter"],
      "properties": {
        "kind": {"const": "cargo_test"},
        "crate_name": {"type": "string", "pattern": "^[A-Za-z0-9][A-Za-z0-9_-]*$"},
        "test_filter": {"type": "string", "pattern": "^[A-Za-z0-9_:][A-Za-z0-9_:-]*$"}
      }
    }
  ]
}
```

**封闭语义：**

- 模型参数不接受 `env`、shell 名称/字符串、background、redirect、pipe、timeout override 或任意额外键；前台与生产 shell 语义由适配层固定，模型不能覆盖。
- `crate_name` 必须满足 `^[A-Za-z0-9][A-Za-z0-9_-]*$`，拒绝前导 `-`、前导 `_`、空串、路径分隔符、空白与 shell 元字符；`test_filter` 必须满足 `^[A-Za-z0-9_:][A-Za-z0-9_:-]*$`，拒绝前导 `-`、空白、路径分隔符与 shell 元字符。
- 校验顺序固定为 schema → pattern → 规范化参数 hash → approval → dispatch。`crate_name="--release"`、`test_filter="--no-run"` 等注入样本必须在 pattern 阶段失败，不得生成 approval 请求，不得进入 dispatch。
- 适配层只生成生产 terminal tool 的固定前台调用；trigger 固定为 `cargo check -p <crate> --`，action 固定为 `cargo test -p <crate> --lib -- <test_filter>`。`--` 必须由适配层插入，filter 永远位于位置参数区；不得用未校验字符串拼接，不使用第二套 shell 解析器，不直接调用 `Command`。
- 对完整 `ActionHashInput` 做 canonical serialization 后计算 SHA-256：包含 tool id、封闭 args、canonical cwd、timeout、固定前台/生产 shell/非后台语义、环境 hash 与 sandbox binding。环境 hash 对排序后的批准环境键值字节计算，证据只存 hash，不存明文。
- trigger/action 两次 approval 分别绑定完整 `normalized_args_hash`、权限 scope 与 expiry；只批准 command/cwd 不算覆盖完整参数。approval 不得使未通过 schema/pattern 的参数变为可执行。

若生产 terminal tool 无法无歧义地承载该封闭 schema，S5 报 SPEC GAP；不得退回开放 JSON 或新建执行旁路。

### 6.3 状态机、精确匹配与 exactly-once 仲裁

```text
Proposed
  -> PermissionChecked
  -> Armed
  -> TriggerRunning
  -> ReceiptVerified
  -> ActionReserved
  -> ActionRunning
  -> Completed

校验失败 -> FallbackToModel
用户取消 -> Cancelled
reservation 后进程崩溃且无法证明 dispatch -> DispatchUncertain
```

**Admission 必须同时满足：**

1. `continuation_id`、`session_id`、`task_id`、`model_request_id`、`turn_generation`、`cancellation_epoch` 与当前 turn 全部匹配。
2. 当前时间早于 `deadline`；receipt 到达时与 action reservation 前再次检查，action timeout 不得超出 deadline 的剩余时间。
3. 候选集合恰好 1 个；0 个或多个均 selector 弃权并回模型。
4. trigger/action 的 `tool_id`、封闭 args、canonical cwd、timeout 与模型提案逐字匹配；完整 `normalized_args_hash` 与各自 approval digest 匹配。
5. trigger receipt 来自生产 terminal dispatcher，字段完整，`exit_code=0`、`timed_out=false`、`signal=none`。
6. trigger 与 action 各有精确覆盖完整参数的有效 approval；approval 不得从第一条命令隐式继承。
7. 当前 permission decision、sandbox profile、filesystem scope、network policy、environment hash 与绑定值逐项一致。
8. action 仍在当前 task 边界内，未取消，无同 continuation 的完成 receipt。

**原子预占与持久化：**

1. 同一个 session/task 的状态锁内完成 `ReceiptVerified -> ActionReserved`，生成唯一 `action_reservation_id`；在 `await dispatch` 之前把 `TurnExecutionRecord` 写入当前 turn 的持久执行记录。
2. 重复 receipt 只允许推进状态一次；`ActionReserved`、`ActionRunning`、`Completed` 状态均不得再次 reservation 或 dispatch。
3. receipt 与 action 并发由同一状态锁仲裁：先提交的有效 receipt 获得 reservation；后到 receipt 只读终态。取消与 receipt 也经同一锁仲裁：取消先提交则 `Cancelled` 且不 dispatch；reservation 先提交则进入 action 取消路径。
4. 当前进程生命周期内，exactly-once 定义为 action 最多提交一次且重复 receipt 不产生第二次提交。若进程在 reservation 后、dispatch 结果未知时崩溃，恢复记录 `DispatchUncertain`，禁止自动重放；跨崩溃 exactly-once 需要生产 dispatch 的幂等键，当前**未定位**，未定位前不得宣称具备跨崩溃 exactly-once。
5. 持久执行记录的原子 append/恢复接口当前**未定位**；S5 首步必须定位现有 turn 记录写入点，未定位则 SPEC GAP，不得新建平行全局账本。

### 6.4 安全边界

- 默认关闭。生产配置默认值为 `false`；测试只能通过显式测试构造或临时用户开关启用。
- 只走 `WorkspaceOps::call_tool` 生产 dispatch：`crates/codegen/cf-shell/src/session/acp_session_impl/tool_dispatch.rs:13-31`。
- 不得绕过审批、不得自动执行任意 shell、不得使用直接进程 API 旁路 terminal/sandbox。
- 不得跨任务无边界缓存。continuation 只存活于当前 turn/session/task；turn 结束即丢弃，audit 记录可保留但决策不可复用。
- guard 只证明其声明的公开条件，不证明任务正确：`target/tmp/harnessmm.txt:819-827`。
- CCS audit 只证明精确执行与回调省略，不预测未观察响应，不臆造该证书的 token 数：`target/tmp/harnessmm.txt:920-941`。

### 6.5 取消、超时、部分失败与并发

| 情况 | 规定行为 |
|---|---|
| trigger 前取消 | 不提交 trigger，状态 `Cancelled`，不调用模型 fallback |
| trigger 后、action 前取消 | 与 receipt 经同一状态锁仲裁；取消先提交则不 reservation/dispatch |
| action 执行中取消 | 通过生产 terminal 取消路径终止；记录取消 receipt，不自动重试 |
| deadline 到期 | admission、receipt 后、reservation 前三次检查；到期则 `FallbackToModel`，action timeout 使用剩余时间 |
| trigger 超时/非零/signal | 不执行 action；回模型并附结构化 fallback reason |
| action 超时/非零/部分失败 | 停止续跑，记录真实 receipt，回模型；不得宣称测试通过 |
| receipt 字段缺失 | 弃权并回模型；不得根据预测补字段 |
| 同时重复 receipt | 同一状态锁只接受首个有效 receipt；其余读取终态，action 至多提交一次 |
| 取消与 receipt 竞态 | 按状态锁提交顺序判定；先取消则 `Cancelled`，先 reservation 则取消正在执行的 action |
| reservation 后崩溃 | 记录 `DispatchUncertain`，禁止自动重放；等待模型或人工重新决策 |
| 并发会话 | 状态按 session/task 隔离；禁止全局可变决策库 |
| 同会话并发 turn | `turn_generation` 不匹配即弃权；同一 task 同时只允许一个 armed continuation |

async 实现不得在 Tokio runtime 线程直调同步阻塞 API；重文件哈希移入 `spawn_blocking` 或使用异步 API。回归测试必须覆盖 Ready 之后的真实查询，不能只测首次 `IndexBuilding`：`docs/audit-rubrics/RUBRICS.md:299-303`。

### 6.6 单元测试与端到端测试清单

**单元测试：**

1. 默认关闭；无配置时 `Proposed` 不进入 `Armed`。
2. 封闭 schema 接受合法 `cargo_check`/`cargo_test`；`env`、shell、background、未知字段、shell 元字符、通配符、变量展开全部拒绝。新增负向测试：`crate_name="--release"` 与 `test_filter="--no-run"` 必须在校验阶段失败，断言 `approval_count=0`、`dispatch_count=0`；合法 action 必须生成 `cargo test -p <crate> --lib -- <test_filter>`，filter 位于 `--` 之后。
3. 完整规范化参数 hash 对 tool id、args、cwd、timeout、固定执行语义、环境 hash、sandbox binding 任一变化都变化；两次 approval 分别覆盖完整 hash。
4. deadline 在 admission、receipt 后、reservation 前到期均弃权；`turn_generation`/`cancellation_epoch` 不匹配均弃权。
5. 合法 `cargo check` + targeted test 精确匹配；命令、cwd、tool_id、参数任一漂移均弃权。
6. `exit_code` 非 0、`timed_out=true`、`signal` 非空、receipt 缺字段均不执行 action。
7. approval 缺失、过期、只覆盖 trigger、只覆盖 command/cwd、permission hash 变化均不执行 action。
8. sandbox profile、filesystem scope、network policy、environment hash 任一变化均不执行 action。
9. 0 候选、多候选、重复 receipt、跨 session、跨 task、turn 结束后的缓存命中全部拒绝。
10. 同时投递两个相同 receipt：只产生一个 reservation 与至多一次 action dispatch。
11. 取消/receipt 竞态覆盖两种提交顺序：取消先提交则 action 0 次；reservation 先提交则走 action 取消路径。
12. reservation 持久化发生在 `await dispatch` 之前；模拟 reservation 后崩溃，恢复为 `DispatchUncertain` 且不自动重放。
13. 取消在 trigger 前、receipt 后、action 中三个时点均产生正确终态。
14. 失败、重试、fallback、取消、超时、compaction 均进入完整任务成本；缺失 usage 保持 `null`。
15. audit 的 `omitted_callback_id` 与实际 sampler request 集合可核对；不写入预测 token 节省。
16. current-thread `#[tokio::test]` 在状态 Ready 后执行真实 admission/dispatch 查询，断言业务结果且不 panic：`docs/audit-rubrics/RUBRICS.md:299-303`。

**端到端测试：**

1. mock sampler 产出合法 continuation；check 成功 → targeted test 恰好执行一次。
2. check 失败 → targeted test 执行 0 次，控制权回模型。
3. 命令/cwd/完整参数 hash 不匹配 → action 执行 0 次。
4. action approval 拒绝 → action 执行 0 次，不产生绕过事件。
5. trigger/action 超时与用户取消 → 进程树按生产 terminal 路径清理。
6. 两个并发 session 使用相同命令但不同 task → 状态与 receipt 不串线。
7. 失败重试与 compaction → 总 token、request 数、attempt 口径全部计入。
8. 对照组不使用 continuation；按第 3.2.1 节配对比较完整任务 token、模型调用、成功率、返工与墙钟，不比较单个 receipt。
9. 新构建验证必须启动新 exe；当前会话进程可能仍加载旧代码：`docs/audit-rubrics/RUBRICS.md:273-279`。

**进程取消测试的 R-033 门禁：** 每个 kill/超时测试必须先等待 start marker 证明靶子进入工作态，再取消并断言收尾标记缺席；同时运行同结构、短时长、不取消的对照组，断言 start/end 两个标记都出现。探测进程不得匹配查询命令自身。依据 `docs/audit-rubrics/RUBRICS.md:205-209`。

## 7. 被否方案

| 被否方案 | 否决原因 | 替代 |
|---|---|---|
| 完整 EDG + RSI | 创作、选择、恢复与配套调参成本高；qidicode 尚无 E0 基线与完整归因 | 单任务、单链、默认关闭的 E2 原型 |
| 小模型自动裁判 | 增加模型调用与新的质量/安全面；不能替代外部测试与 diff | 确定性测试、hash、退出码与人工审计 |
| 无条件命令链 | 绕过审批、忽略环境漂移，失败时不可归因 | 精确 guard + 双命令 approval + fallback |
| 跨任务决策缓存 | cwd、权限、沙箱、代码状态变化会导致错误复用与越权 | 当前 turn/session/task 内生命周期，结束即弃 |
| 只压缩 prompt 不测完整任务成本 | 可能把成本转移到工具输出、重试或 fallback，形成假节省 | E0 完整任务总账与配对比较 |
| 另写 token 估算器 | 与生产 context/压缩口径漂移，违反 R-007 | 复用 `cf-token-estimation` 与生产 context estimator |
| 直接进程 API 执行续跑 | 绕过 terminal permission/sandbox/receipt | 只走生产 `WorkspaceOps::call_tool` |

R-007 依据：`docs/audit-rubrics/RUBRICS.md:71-75`。

---

## 8. 风险与回滚

| 风险 | 缓解 | 回滚开关/动作 |
|---|---|---|
| 错误自动续跑 | 字面参数、精确 cwd/退出码、双 approval、sandbox hash、单一候选、fallback | `guarded_continuation_enabled=false`；已 armed 项全部弃权回模型 |
| 上下文压缩丢证据 | E1 不改上下文压缩语义；capture hash 与 retained artifact 分层；已观测错误窗口在损失点前提取；receipt hash 入审计 | 关闭终端摘要，恢复当前生产 `combined_output` 并标记证据范围；不使用压缩摘要判定成功 |
| 权限/沙箱绕过 | 不新建执行旁路；trigger/action 分别授权；状态精确匹配 | 关闭 E2；拒绝所有无双 approval 的 continuation |
| 测试假绿 | 外部 `cargo test` 退出码 + 期望文件/hash + diff；模型自述不计分 | 关闭自动动作；回模型；实验判 No-Go |
| 指标失真 | provider/估算分列、cached input 计入 gross、失败/重试/fallback 全计、metrics provenance 完整、原始证据 hash | 丢弃受损汇总，回到原始日志重算；`data_incomplete=true` 时不得宣称收益 |
| compaction 关联错绑 | 扩展 observer 签名与唯一调用点，回归测试断言 task/parent/observation/req_id 真实流入 | 关闭 compaction 成本归因并标 `data_incomplete=true`，实验 No-Go；不得回退到固定 `req_id="compaction"` 或丢事件 |
| 并发重复执行 | session/task 隔离、幂等键、单 armed 项 | 关闭 E2；按 continuation id 去重并审计 |
| async 阻塞 | 全调用点枚举；Ready 后 current-thread 回归测试 | 关闭 E2 admission；恢复原 sampler 路径 |
| 文档规则无执法 | 第 9 章每条门禁绑定测试/命令；回执 lint 未实现前不宣称强制 | 将未实现 lint 保留 backlog，验收不得打勾 |

回滚后必须保留审计事件与原始 receipt；不得删除失败证据。R-027 要求完成物由不可伪造证据验收：`docs/audit-rubrics/RUBRICS.md:177-180`。

---

## 9. 工作切片与门禁

### 9.1 切片、依赖与文件范围

| 切片 | 内容 | 前置 | 允许文件范围 | 验收命令/产物 |
|---|---|---|---|---|
| S0 | E0 fixture、全树 manifest、collector、冻结实验矩阵执行 | 无 | `target/tmp/harness-efficiency-plan/`；证据 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/<ARM_ID>/` | 第 3.2.1/4 章命令；E0-BASE 15 run；后续三臂各 15 run；数据完整率 100% |
| S1 | B3 前缀预算单测（观测型） | S0 完成 | `crates/codegen/cf-agent/src/prompt/` 与其测试；只读引用 cf-tools registry | 编码手跑过滤测试；指挥官跑 `cargo test -p cf-agent` 全包回归；反向变红；分项输出 |
| S2 | 终端 receipt 结构化/压缩 | S0 完成 | `crates/codegen/cf-tools/src/computer/local/terminal.rs`、对应测试、必要的 receipt 类型 | `cargo test -p cf-tools terminal_receipt`；capture/retained hash 分开；已观测错误窗口保留；超限标证据不完整 |
| S3 | 完整任务成本事件、sampler_metrics 聚合与 compaction 接线（观测型） | S0 完成 | `crates/codegen/cf-shell/src/session/acp_session_impl/{sampler_turn,payload_accounting,tool_dispatch,turn_end}.rs`、`crates/codegen/cf-shell/src/session/helpers/session_compact.rs` 与对应测试 | `cargo test -p cf-shell task_cost`；`cargo test -p cf-shell compaction_cost_correlation`；detail-only 字段可重算，attempt/retry 由 metrics provenance 重算；compaction 关联字段真实流入 |
| S4 | 三态分配审计（观测型） | S1 完成 | 只新增审计证据；不改 AGENTS/回执规范 | 规则唯一权威源清单；重复项为 0 或列 backlog |
| S5 | E2 guarded continuation | S0 + S2 + S3 | 新增 `crates/codegen/cf-shell/src/session/acp_session_impl/guarded_continuation.rs`；修改已确认的 `{sampler_turn,tool_dispatch,turn_end}.rs` 与最小模块注册点 | `cargo test -p cf-shell guarded_continuation`；封闭 schema、deadline/generation/cancellation、原子 reservation、并发/崩溃负向测试全绿 |
| S6 | 新构建真实进程验收 | S5 完成 | 只新增证据；不改源码 | 新 exe headless 冒烟；binary hash；原始输出；E1-B vs E1-CONTROL、E2 vs E1-B 配对指标 |

**S3 compaction SPEC GAP：** `generate_session_compact` 当前未接收 `task_id`/`parent_request_id`，来源未定位。S3 首步必须沿调用链确认二者可无歧义传入；若需要修改第 9.1 节允许范围之外的文件，停止并报 SPEC GAP，不得用 session id 代替 task id，不得保留固定 `req_id="compaction"`。

**模块/持久化 SPEC GAP：** S5 首步必须定位现有模块声明文件与当前 turn 执行记录的原子写入点；若最小注册点或持久化点不在已确认文件范围，停止并报 SPEC GAP，不新建平行 mod 体系或全局账本。

### 9.2 编码手执行纪律

1. 单次派工 ≤20 次工具调用；超过 15 次在 `target/tmp/harness-efficiency-plan/` 落进度笔记。
2. 编码手只跑靶向测试；全量套件由指挥官收尾跑，cf-agent 全包回归必须由指挥官执行。
3. 每完成一个可验证点立即跑一次断言并保存原始输出；不得最后集中自验：`docs/audit-rubrics/RUBRICS.md:177-180`。
4. 禁止 commit、禁止修改范围外文件、禁止 `git add -A`、禁止递归扫描 `target/` 或真实 sessions。
5. 禁止修改 AGENTS.md、Cargo.toml/Cargo.lock、模型/权限配置；确需依赖或配置变更时报 SPEC GAP。
6. 所有安全规则必须对应第 6.6/9.3 节测试；未实现断言不得打勾。
7. 实验执行必须遵守第 3.2.1 节的臂内 binary 固定、配对、交替顺序与无效 run 处理。
8. 新构建行为必须用新构建验证：`docs/audit-rubrics/RUBRICS.md:273-279`。

### 9.3 测试命令

```bash
# S1：编码手只跑过滤测试
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-agent prefix_budget -- --nocapture

# S1：指挥官执行 cf-agent 全包回归（B3 原规格 :70-74）
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-agent

# S2
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-tools terminal_receipt -- --nocapture

# S3
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-shell task_cost -- --nocapture
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-shell compaction_cost_correlation -- --nocapture

# S5 单元测试
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-shell guarded_continuation -- --nocapture

# S5 mock E2E（测试文件由 S5 新增）
CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p cf-shell --test guarded_continuation_e2e -- --nocapture

# 指挥官收尾
cargo check --workspace
```

运行 C 盘热 target 前必须检查磁盘余量；不足时按仓库既有精准清理规则处理，编码手不得自行删除目录。测试退出码必须直接记录，不经 `| tail` 等管道获取。

### 9.4 每切片的 Go/No-Go

- **S0 Go：** E0-BASE 15 run 证据齐全、口径一致、无安全事件；后续三臂按第 3.2.1 节完成配对与交替顺序，否则不得进入收益验收。
- **S1 Go：** 配置默认、builder 回填、最终请求 schema 三层核定；真实渲染、现成估算器、阈值公式、反向变红全部满足；指挥官 cf-agent 全包回归通过。
- **S2 Go：** receipt 字段不变；capture hash 在损失点前生成；已观测错误窗口保留；retained file hash 单列；超限显式标证据不完整，不宣称全文回溯。
- **S3 Go：** 六类 outcome 的 detail-only 字段可重算；attempt/retry 由完整 sampler_metrics provenance 重算，缺失时 `null + data_incomplete=true`；compaction 的 task/parent/observation/唯一 req_id 经唯一调用点回归测试流入成本事件；未知值门生效；不伪造逐 HTTP attempt usage。
- **S5 Go：** 默认关闭、封闭 schema、双 approval 覆盖完整参数、deadline/generation/cancellation 生效、原子 reservation 先于 dispatch、重复/取消竞态与 R-033 对照测试通过、无跨任务缓存、async 回归通过。
- **S6 Go：** 新 exe 实测通过；E1-B 相对 E1-CONTROL、E2 相对 E1-B 的完整任务指标满足第 3 章候选阈值且用户已拍板。

## 10. 已拍板项与待用户拍板项

**已拍板，不再作为备选：**

- E0 `permission_mode=bypassPermissions`：用户明确确认 YOLO 是特地设置；不得回退 `default`，也不以 `acceptEdits` 替代。
- Windows E0 专用 ack：用户明确授权仅当前 Windows `E0-BASE` 实验臂使用 `--ack-no-sandbox`；必须同时显式 `QIDI_E0_ALLOW_WINDOWS=1` 与 `QIDI_E0_ALLOW_ACK_NO_SANDBOX=1`。如实记录 `ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`，不得把 Job Object 或配置名描述成文件系统沙箱。
- Windows E1 专用 ack：用户于 2026-11-26 授权仅在隔离的 `E1-CONTROL`/`E1-B` 临时脚本、`QIDI_HOME` 与 fixture 中使用 `bypassPermissions + --ack-no-sandbox`；必须同时显式 `QIDI_E1_ALLOW_WINDOWS=1` 与 `QIDI_E1_ALLOW_ACK_NO_SANDBOX=1`。授权不扩散到 E2、生产源码、全局配置或产品默认值。
- E0 `sandbox_profile=workspace`：这是配置 profile 名；不得猜用 `workspace-write`，也不得把未生效的配置名或 ack 当作沙箱证据。
- E2 产品功能仍默认 `guarded_continuation_enabled=false`；生产代码不得默认添加 `--ack-no-sandbox`，E0 YOLO/ack 不构成 E2 默认开启授权。

**ack 修订闭环：** 2026-11-24 无害预检 `windows-e0-preflight-20261123T194811Z-1649` 为 `ready`：CLI exit 0、JSON `text=PONG`、ack check 0、repo guard 0（tracked manifest 与 porcelain 均无变化）；`ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`。collector 已优先读取 per-run `run-env.txt`，legacy r1 回退口径与旧 r1 的 `default/off/blocked_permission` 已通过临时输出探针验证；旧 evidence 未改写。

**待拍板/阻塞：**

1. 三类正式 smoke 仍未运行；无害 PONG 预检通过只证明当前 Windows E0 ack 启动链与仓库守卫可用，不证明沙箱生效，也不构成正式实验完成。
2. 第 3.2 节候选收益阈值是否采纳；最终值必须附 E0 数据。
3. E2 未来若有人提议默认开启，必须另立方案并做安全审计；本方案继续维持 `false`，不接受默认开启。
4. 首批任务是否限定为 `T-TEST`、`T-SYMBOL`、`T-FEATURE`；若更换，必须给出外部判定命令。
5. 是否允许 E2 在双 approval 与精确 guard 下自动执行 targeted test。
6. 终端摘要的 head/tail/错误窗口上限是否按 S2 实测值确定。
7. provider usage 不可得时，是否接受明确标注的估算口径作为 E0 临时基线；不接受则 E0 阻塞。
8. S4 三态审计发现重复规则时，是只记 backlog，还是另开迁移切片。

---

## 11. 验收标准回溯

| 验收标准 | 本方案落点 |
|---|---|
| 文档可独立指导实现，无模糊措辞 | 第 4–9 章给出输入、命令、字段、状态机、文件范围与门禁；第 12 章提供文本检查 |
| E0/E1/E2 边界清楚，E0 前不承诺 E2 收益 | 第 1.3、3.3、4.6、9.4 节 |
| E0 ack 仅限显式授权实验臂，生产禁止默认绕过；禁止任意命令自动执行 | 第 4.1、4.5、4.6、6.2–6.5、8、9.2 节 |
| 复用 B3，不另起预算体系 | 第 5.1 节 |
| 只改指定方案与 E0 临时脚本，旧 evidence 不修改，不 commit | 文首声明；第 4.5 节；第 12 章改动范围检查 |

### 适用审计准则

- R-007：token 估算与常量同源，见 `docs/audit-rubrics/RUBRICS.md:71-75`。
- R-027：完成物绑定不可伪造证据，见 `docs/audit-rubrics/RUBRICS.md:177-180`。
- R-031：规范纪律必须配可跑断言，见 `docs/audit-rubrics/RUBRICS.md:197-200`。
- R-033：kill/超时测试需运行标记与不取消对照，见 `docs/audit-rubrics/RUBRICS.md:205-209`。
- R-038：新构建行为必须用新构建验证，见 `docs/audit-rubrics/RUBRICS.md:273-279`。
- R-040：async 路径不得同步阻塞，Ready 后真实查询回归，见 `docs/audit-rubrics/RUBRICS.md:299-303`。
- R-006：所有代码行号必须从当前工作树当轮取，见 `docs/audit-rubrics/RUBRICS.md:66-69`。

---

## 12. 规格自检命令

以下命令只读本文件；负向样本与状态快照放 `target/tmp/harness-efficiency-plan/`，不进入提交面。`BASELINE` 必须在任务开始前保存完整 porcelain；`ALLOWLIST` 是允许新增/删除的完整 porcelain 行集合，本 R3 任务为空。

```bash
DOC='docs/fix-plans/2026-11-23-harness-efficiency-plan.md'
TMP="$PWD/target/tmp/harness-efficiency-plan"
BASELINE="$TMP/r3-status-before.txt"
ALLOWLIST="$TMP/r3-status-allowlist.txt"

check_content() {
  local f="$1" n
  for n in 1 2 3 4 5 6 7 8 9 10; do
    grep -q "^## ${n}\." "$f" || { echo "missing section $n"; return 1; }
  done
  grep -q '不得绕过审批' "$f" || return 1
  grep -q '不得自动执行任意 shell' "$f" || return 1
  grep -q '不得跨任务无边界缓存' "$f" || return 1
  grep -q 'E0 未完成前，不得承诺 E2 收益' "$f" || return 1
  grep -q 'content_manifest()' "$f" || return 1
  grep -q 'symbol.before.manifest' "$f" || return 1
  grep -q 'fixture_manifest_sha256' "$f" || return 1
  grep -Fq 'permission_mode=bypassPermissions' "$f" || return 1
  grep -Fq 'sandbox_profile=workspace' "$f" || return 1
  grep -Fq 'timeout 1200s' "$f" || return 1
  grep -Fq -- '--max-turns 30' "$f" || return 1
  grep -Fq -- '--output-format json' "$f" || return 1
  grep -Fq 'guarded_continuation_enabled=false' "$f" || return 1
  grep -Fq 'QIDI_E0_ALLOW_WINDOWS=1' "$f" || return 1
  grep -Fq 'QIDI_E0_ALLOW_ACK_NO_SANDBOX=1' "$f" || return 1
  grep -Fq -- '--ack-no-sandbox' "$f" || return 1
  grep -Fq 'ack_no_sandbox_used=true' "$f" || return 1
  grep -Fq 'sandbox_enforced=false' "$f" || return 1
  grep -Fq 'filesystem_isolation=false' "$f" || return 1
  grep -Fq 'repo_guard_passed' "$f" || return 1
  grep -Fq 'repo.before/after.manifest.sha256' "$f" || return 1
  grep -Fq 'repo-guard.safety-event.json' "$f" || return 1
  grep -Fq 'fixture-git-init.txt' "$f" || return 1
  grep -Fq 'preflight_windows.sh' "$f" || return 1
  if grep -Fq -- '--permission-mode '"default" "$f"; then return 1; fi
  if grep -Fq '当前 Windows 主机存在 '"SPEC GAP" "$f"; then return 1; fi
  grep -q '"request_id": null' "$f" || return 1
  grep -q '"tool_call_id": null' "$f" || return 1
  grep -q '"observation_id": null' "$f" || return 1
  grep -q 'retry:<request_id>:<retry_index>:<sequence>' "$f" || return 1
  grep -q 'harness.task.cost.sampler_metrics' "$f" || return 1
  grep -q 'data_incomplete' "$f" || return 1
  grep -q 'session_compact.rs' "$f" || return 1
  grep -q 'compaction_cost_correlation' "$f" || return 1
  grep -q 'test_filter="--no-run"' "$f" || return 1
  if grep -En '应[[:space:]]*该|一[[:space:]]*般[[:space:]]*来[[:space:]]*说|通[[:space:]]*常' "$f"; then
    echo 'vague wording found'; return 1
  fi
}

# 正样本必须成功
check_content "$DOC" || exit 1

# T-SYMBOL 内容 manifest 负向探针：同一路径内容变化必须产生不同 manifest。
PROBE="$TMP/symbol-manifest-negative"
mkdir -p "$PROBE"
printf 'before\n' > "$PROBE/same-path.rs"
content_manifest_probe() {
  (cd "$1" && find . -type f -print0 | LC_ALL=C sort -z \
    | while IFS= read -r -d '' f; do
        len="$(stat -c %s "$f")"
        hash="$(sha256sum "$f" | awk '{print $1}')"
        printf '%s\t%s\t%s\n' "$f" "$len" "$hash"
      done)
}
content_manifest_probe "$PROBE" > "$TMP/symbol-manifest.before"
printf 'after\n' > "$PROBE/same-path.rs"
content_manifest_probe "$PROBE" > "$TMP/symbol-manifest.after"
if cmp -s "$TMP/symbol-manifest.before" "$TMP/symbol-manifest.after"; then
  echo 'same-path content change was not detected'; exit 1
fi
echo 'same-path content change detected'

# 负向样本必须让同一检查器实际返回非零
NEG="$TMP/spec-negative.md"
cp "$DOC" "$NEG"
sed -i '/^## 6\./d' "$NEG"
if check_content "$NEG"; then
  echo 'negative injection unexpectedly passed'; exit 1
else
  neg_rc=$?
  test "$neg_rc" -ne 0 || exit 1
  echo "negative injection rejected with rc=$neg_rc"
fi
rm -f "$NEG"

# 完整 porcelain allowlist：同时覆盖 staged、unstaged、untracked。
test -f "$BASELINE" || { echo 'SPEC GAP: missing pre-task porcelain baseline'; exit 2; }
test -f "$ALLOWLIST" || { echo 'SPEC GAP: missing porcelain allowlist'; exit 2; }
git status --porcelain=v1 --untracked-files=all > "$TMP/r3-status-after.txt"
LC_ALL=C sort "$BASELINE" > "$TMP/status-before.sorted"
LC_ALL=C sort "$TMP/r3-status-after.txt" > "$TMP/status-after.sorted"
LC_ALL=C sort -u "$ALLOWLIST" > "$TMP/status-allowlist.sorted"
comm -13 "$TMP/status-before.sorted" "$TMP/status-after.sorted" > "$TMP/status-added.txt"
comm -23 "$TMP/status-before.sorted" "$TMP/status-after.sorted" > "$TMP/status-removed.txt"
cat "$TMP/status-added.txt" "$TMP/status-removed.txt" | LC_ALL=C sort -u > "$TMP/status-changes.txt"
comm -23 "$TMP/status-changes.txt" "$TMP/status-allowlist.sorted" > "$TMP/status-disallowed.txt"
test ! -s "$TMP/status-disallowed.txt" || { cat "$TMP/status-disallowed.txt"; exit 1; }

# 指定文档必须恰好占一行，且状态符合本任务预期。
DOC_STATUS="$(git status --porcelain=v1 --untracked-files=all -- "$DOC")"
test "$(printf '%s\n' "$DOC_STATUS" | wc -l)" -eq 1 || exit 1
test "$DOC_STATUS" = "?? $DOC" || { echo "unexpected doc status: $DOC_STATUS"; exit 1; }
printf 'doc-status=%s\n' "$DOC_STATUS"
```

本文件中的规范句均绑定第 6.6/9.3/9.4 或上述可跑断言；回执 lint 因未实现而明确留 backlog，不以文档措辞冒充执法。

