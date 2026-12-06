# qidicode 迭代文档

- 最近更新：2026-12-03
- 唯一入口：本文是 qidicode 更新迭代的唯一总览文档，不按会话或日期新建第二份迭代文档。

> 本文记录当前阶段、已完成、进行中、下一步、停止门，以及从 HarnessMM、ADM、多 Agent 讨论中沉淀的架构原则。
>
> 详细实现规格仍以各 `docs/fix-plans/` 文档为准；本文不替代实现规格。

## 维护协议

1. 每个有实质进展的会话，在提交前必须更新本文；至少同步“已完成、进行中、下一步、停止门”。
2. 新方案放 `docs/fix-plans/`，但必须在本文链接并更新状态，不得把方案正文复制成新的迭代文档。
3. 新日志/证据放对应 `docs/fix-plans/evidence/`，本文只保留结论与链接。
4. 过期状态直接改写，不在文末无限追加“补记”；需要历史细节时提交 git 历史。
5. 文档中的数字必须能追溯到提交、测试输出或证据文件；未验证项明确标注。

---

## 1. 当前阶段结论

qidicode 已从“堆模型能力”进入 **“Harness 工程 + 上下文工程 + 证据系统”** 阶段。

当前主线：

1. 降低重复模型回调和无效上下文重放；
2. 建立完整任务成本账本；
3. 建立持久、可查、可关联、不泄密的 log 底座；
4. 用轻量代码图谱替代大仓库常开 rust-analyzer；
5. 多 Agent 采用“共享状态、窄上下文、机器契约”，不共享全部历史。

---

## 2. 本轮已完成

### 2.1 LSP 与 symbol 稳定性

- 工作区 LSP 改懒启动，避免看到 `lsp.json` 就拉起 rust-analyzer：
  - `515997d0`
  - 根因闭环：`db38b2e9`
- 修复 `GraphSymbolBackend` 在 Tokio runtime 中直接调用 `blocking_recv` 的 panic：
  - `ac616221`
  - 四个 symbol async 查询改走 `spawn_blocking`
  - `code_index_status` 同类阻塞一并修复
- 新 exe 实测：
  - `qidi 0.1.220-alpha.4 (ac616221)`
  - headless PONG 通过

### 2.2 Harness 效率方案

- 完成 HarnessMM 论文核实：
  - arXiv `2610.32813v1`
  - DSH：96.28k → 11.62k Tokens/task
  - 成功率：71.43% → 85.71%
  - Codex：66.72k → 47.02k，节省 29.54%
- 明确核心方法与配套优化边界：
  - 核心：EDG / GDR / CCS
  - 配套：历史压缩、完结恢复、指令配置
  - 不承诺 qidicode 复现 87.93%
- 方案文档：
  - `docs/fix-plans/2026-11-23-harness-efficiency-plan.md`

### 2.3 E0 冒烟与实验安全边界

- 完成三类 Windows smoke：
  - `T-TEST`
  - `T-SYMBOL`
  - `T-FEATURE`
- 业务行为均通过：
  - T-SYMBOL：定义与生产 caller 定位正确
  - T-TEST：只改 `src/lib.rs`，测试通过
  - T-FEATURE：只改两个允许文件，测试通过
- 修复 harness 的 Windows `sha256sum` 路径解析：
  - 同时接受 `<hash>  ./path` 与 `<hash> *./path`
  - sidecar 重验通过，不覆盖原始失败证据
- Windows 沙箱现实：
  - 只有 Job Object，无文件系统隔离
  - 用户显式授权仅 E0 使用 `--ack-no-sandbox`
  - 补偿围栏：fixture 独立 git root、repo manifest、porcelain、allowed paths、隔离 QIDI_HOME
- E0 证据：
  - `docs/fix-plans/evidence/2026-11-23-harness-efficiency/`

### 2.4 S3a：sampler 成本 provenance

- 新增 sampler detail / metrics 事件：
  - 请求级 provider usage
  - `metrics.attempts`
  - request/session/task 关联
- collector 支持：
  - `request_totals`
  - `http_attempts`
  - `retry_count`
  - `attempt_accounting`
  - 缺失、重复、冲突 fail-closed
- 真实新 exe 验证：
  - 5 detail + 5 metrics
  - `http_attempts=5`
  - `retry_count=0`
  - request usage 完整落盘
- 提交：
  - `bd985840`：生产代码
  - `c6422bf5`：instrumentation smoke 证据

### 2.5 S3b-1：tool dispatch 成本事件

- 每次真实 tool dispatch 记录：
  - tool_call_id
  - tool_name
  - outcome：ok/error/cancelled/timeout
  - duration_ms
  - receipt SHA256
- 使用封闭 `CostOutcome` 类型，禁止任意字符串
- managed MCP auth retry 的第二次 dispatch 也会记录
- collector 新增：
  - `tool_callback_count`
  - `post_tool_input_tokens`
  - tool detail 去重与冲突检测
- 提交：
  - `daab180d`：tool dispatch 事件
  - `a89fdb60`：sampler/tool 交互轮次关联
- 轮次关联：
  - `round:<request_id>` 贯穿 sampler、metrics、tool dispatch
  - tool 事件补 `parent_request_id`
  - 缺 round 或 parent 的 tool 事件 fail-closed 跳过
  - auth retry 复用同一 round
- 验证：
  - Rust 15/15
  - client hooks 7/7
  - Collector 24/24
  - `cargo check --workspace` 0 errors

### 2.6 Log 模块升级方案

- 完成现有 log/telemetry 审计
- 识别关键问题：
  - `unified.jsonl` 5MB 截断
  - 同步全局 writer
  - 多进程共享文件竞争
  - Windows trim rename 风险
  - debug firehose 未统一脱敏
  - 缺少统一 task/request/tool 关联
  - 缺少查询 CLI
- 方案文档：
  - `docs/logging/2026-11-24-log-module-upgrade.md`
- 提交：
  - `4543243d`

### 2.7 cf-log L0 事件契约

- 新增独立 `crates/codegen/cf-log` crate：
  - `LogEvent` 统一信封
  - `LogLevel/LogSource/LogPhase/LogOutcome`
  - 语义校验与 JSONL reader
  - 确定性去重、冲突检测、invalid event 保留
  - 未知顶层字段保留为 Warning
- dedup 入口自身执行语义校验，不依赖调用方先 `parse_line`
- 公开重导出 `InvalidEventRecord`
- 新增 `interaction_round_id`，活跃 phase 必填、空白非法
- `extra` 命中 envelope 保留键时 fail-closed
- 提交：
  - `6e2992df`：L0 初版
  - `0841283b`：K3.1-Pro 审计返工
  - `9e07f670`：契约断言失败消息补全
- 验证：
  - 契约测试 18/18
  - clippy `-D warnings` 通过
  - `cargo check --workspace` 0 errors
  - K3.1-Pro 独立复审 PASS

### 2.8 Interaction Round 真实 Smoke

- 新 exe：`qidi 0.1.220-alpha.4 (7a37ecde) [alpha]`
- SHA256：`f033cd824b93e368f54524e4c93c2c119c191db45cfb12e744b690d9c30002fd`
- `T-TEST-r1`：DeepSeek actor 额度 429，保留为 invalid；
- `T-TEST-r2`、`T-SYMBOL-r1`、`T-FEATURE-r1`：`step-5-preview-222`，业务/修正验证通过，repo guard 全部通过；
- 真实事件统计：
  - T-TEST：sampler/metrics/tool = 5/5/5，rounds/tool rounds = 5/4
  - T-SYMBOL：4/4/5，4/3
  - T-FEATURE：6/6/9，6/5
- 三类 round/parent 关联断言全部通过，无 null round tool 事件；
- T-SYMBOL 原 verifier 的 Windows 路径分隔符假失败已用 sidecar 修正，原始证据保留；
- collector：T-TEST `model_requests=5/tool=5/post_tool=59332`；T-SYMBOL `4/5/69665`；T-FEATURE `6/9/110567`；
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-ROUND-SMOKE/`
- collector round 聚合已输出：T-TEST `5/4/1.25/14961.75`、T-SYMBOL `4/3/1.67/18055.0`、T-FEATURE `6/5/1.8/14907.8`（model_response_rounds / interaction_rounds / tools_per_round / tokens_per_round）；
- `round_accounting=dispatch_observed`，`rounds_without_progress=null`，`progress_accounting=unavailable`；collector 回归 37 项通过。

### 2.9 Tool 三阶段真实 Smoke

- 生产提交：`d90c01f2`；新 exe SHA256 `8974cf558f17d8fe1736308db335572091c1c1602ee11cf85882d83468372ec4`。
- 正常 T-TEST：proposed 5、denied 0、completed 5；collector `round_accounting=proposed_observed`、`interaction_rounds=4`、`tools_per_round=1.25`、`tokens_per_round=14973.75`。
- read_file 空参数拒绝：proposed 1、denied 1、completed 0，`denial_code=parse_error`，reason 只存 hash。
- 旧 evidence 回归：仍 `dispatch_observed`、proposed=null，不污染历史口径。
- collector 回归 43 项通过。
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-TOOL-STAGE-SMOKE/`。

### 2.10 Fallback / Rework 成本事件

- 生产提交：`c5fd7d65`。
- shell 可见恢复路径：
  - `compaction_resubmit` → `reason_code=context_length`
  - `auth_refresh_resubmit` → `reason_code=auth_401`
- `ReworkKind` 唯一派生 reason，非法 kind/reason 组合无法构造。
- collector 新增 `fallback_count/rework_count/fallback_kinds`；无事件时 count 保持 null，不伪造 0。
- 旧证据回归：`fallback_count=null`、`rework_count=null`、`fallback_kinds={}`。
- Collector 回归 47 项通过。
- SPEC GAP：sampler 内部 model failover 当前不可见，尚未纳入成本账。

### 2.11 Compaction 成本关联

- 生产提交：`73ee0c5e`。
- 每次压缩请求生成唯一 `observation_id` 与 `compact-<uuid>` req_id。
- two-pass 与 full-replace 路径均传入 `current_prompt_id`；parent request 当前不可见，保持 null。
- 成本事件不受 `QIDI_PAYLOAD_TAP` 采样门影响，使用 `usage_source=estimate`。
- collector 新增：
  - `compaction_request_count`
  - `compaction_tokens_estimated`
  - `compaction_parent_missing_count`
  - `compaction_round_accounting`
  - `task_totals_with_compaction`
- 非法 compaction 只作废 compaction 会计，不污染 provider usage 真值。
- 旧证据回归：compaction 字段 null/unavailable。
- Collector 回归 56 项通过。
- SPEC GAP：parent request 与 provider usage 尚未闭环。

### 2.12 Verified Progress Round 事件

- 生产提交：`2d1bfed3`。
- 成功工具结果按三级进展信号分类：
  - `verification_passed`：测试/检查命令退出 0；
  - `artifact_write`：写入类工具成功；
  - `novel_receipt`：首次出现的新工具回执。
- evidence hash 使用长度前缀，按 session 去重，容量 8192。
- 事件只存 ID、封闭 kind、verification level 与 SHA256，不存 command/path/content/receipt 原文。
- collector 新增 `progress_event_count/progress_kinds/verification_progress_count/rounds_with_progress`，`rounds_without_progress` 可使用真实 progress 事件计算。
- 非法 progress 只作废 progress 会计，不污染 provider usage。
- 旧证据回归：progress 字段 null/unavailable。
- Collector 回归 67 项通过。
- 真实新 exe smoke 已验证：4 个 progress 事件、3 个 progress round、`rounds_without_progress=1`、`progress_accounting=observed`；证据在 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-PROGRESS-SMOKE/`。

### 2.13 GLM-5.4 独立审计

- 首轮结论：**RETURN FOR REVISION**；2026-11-25 GLM-5.4 复审：**PASS**，5 项阻断全部 CLOSED。
- 指挥官复核（2026-11-25）：5 项中 4 项完整成立、1 项部分成立；失败 usage 属上游 `SamplingError` 无字段的 SPEC GAP，其余证据均确认。
- 高优先级：
  - cf-log 契约尚未约束 unified_log 实际写入方，progress 缺 `phase`，事件名校验不闭合；
  - `cargo test | tail` / `cargo test || true` 可造成 `verification_passed` 假阳性。
- 中优先级：
  - 失败 usage、compaction 终态、resubmit retry_of/retry_index 归因不完整；
  - reactive compaction 的 failed request_id 未传进 parent context；
  - unified_log 同步 IO + 锁内 trim 位于 async 热路径。
- 完整报告：私有库 `审计评审/2026-11-24-glm5.4-cost-events-audit.md`。
- 返工顺序：先修 progress 管道假阳性与 compaction parent，再补错误/重试归因，最后推进 cf-log 投影与异步 writer。
- 返工提交：
  - `f38042de`：progress tail-only，管道/后置命令降级；
  - `8f1223ad`：compaction parent 与 sampler retry_of/retry_index；
  - `42e7ab85`：cf-log Progress phase、事件名形状校验、shell 五族投影契约；
  - `f9365cec`：unified_log 异步有界 writer、锁外 trim、flush/health；
  - `fce9de95`：compaction 真实终态、duration、receipt hash 与 legacy 兼容。
- 最终验证：cost_events 57、compaction 100、payload 14、collector 73、cf-telemetry 157、`cargo check --workspace` 0 errors。
- 低风险 backlog 已闭环：
  - U-1 trim 重开失败旧句柄、U-2 退出 flush/health：`cb4c5f97`；新增 6 个回归测试，四条优雅退出路径均在 debug firehose flush 前调用 `shutdown_flush_and_report()`。
  - U-3 Windows rename 探针与 path 缺失窗口：`2e6fab7d`；改用单次 `ReplaceFileW`，append 句柄显式共享删除权限，新增 4 个 Windows 回归测试。因 `Cargo.toml` 被权限策略拒绝，采用无新依赖的 kernel32 FFI 方案。
- 本轮验证：unified_log 27/0/0、cf-telemetry 全量库测试 167/0/0、`cargo check -p cf-telemetry` 零 warning、rustfmt check 通过。
- 新 exe：`target/release/qidi.exe.new-2e6fab7d`，版本 `0.1.220-alpha.4 (2e6fab7d)`，SHA256 `4417408a6671b285a3db27d1cdbd6ee1a0f3961046378d90983547950b46001c`。在位 `target/release/qidi.exe` 仍被 4 个旧会话占用，未覆盖。
- 残留 WARN/backlog：3 处陈旧注释；启动期 tracing 后直接 `process::exit` 的 flush 覆盖（当前无 unified-log 生产者）；`sampling_log` append 共享位；旧版本 `.bak` 回收；U-4～U-6 未处理。

### 2.14 U-1～U-3 收尾与 15-run E0

- 生产提交：`cb4c5f97`（U-1/U-2）、`2e6fab7d`（U-3）。
- 新 exe：`target/release/qidi.exe.new-2e6fab7d`，SHA256 `4417408a6671b285a3db27d1cdbd6ee1a0f3961046378d90983547950b46001c`；在位旧 exe 仍被 4 个会话占用，未覆盖。
- E0：`T-TEST` / `T-SYMBOL` / `T-FEATURE` 各 r5–r9，共 15 run；全部 `run_validity=valid`、同一 binary hash、同一 model id、repo guard 通过、0 safety event。
- 验证口径：原始 harness `verify_rc=0` 为 10/15；5 个 T-SYMBOL 均因 caller 路径分隔符/r8 定义格式的字面匹配失败，模型答案经指挥官逐条复核正确，已新增 `commander-reverify-20261125` sidecar，修正后 15/15 通过。原始失败证据保留，未覆盖。
- Collector：15 行；`corrected_pass=15`、`original_pass=10`、`safety_events=0`。证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE/E0-BASE-T-*-r{5..9}/`；汇总：`target/tmp/harness-efficiency-plan/e0-summary-r5-r9-corrected.jsonl`。
- 数据完整率仍未达到 Iteration C 的 100% 门槛：共同缺口为 `capability_mode` 未记录、无 compaction/fallback 事件时的计数字段、terminal truncation parser；T-SYMBOL 另有 collector 将 evidence 目录误判为不在 E0 root 内的 `fixture_manifest_sha256` 假缺失。因此本轮只确认“15-run 基线可执行且安全”，尚不开启收益验收或 E2。

### 2.15 P0：E0 数据口径与 U-4～U-6

- 生产提交：`95afaf78`（14 文件，914 insertions / 124 deletions）。
- E0 collector：新增 `capability_mode=all` declared provenance、`fallback_instrumentation=complete-v1` 门控；fallback/terminal 在 JSONL 解析错误时统一 fail-closed；T-SYMBOL manifest 接受 evidence-root 可信边界。
- U-4：unified_log 首次 path/open 移出生产者线程；纯 Flush open 失败计数；延迟 open 超时回归；生产文件 999 行。
- U-5：cf-log 事件名闭合词表（3 项）；shell 4 处本地常量由契约测试钉住；sampler_metrics 补 phase/outcome 投影。
- U-6：compaction RAII guard 在首个 await 前创建；三后端 stream 建立后才有 estimate；Drop exactly-once cancelled；pre-stream error/cancel 为 null usage；真实 pre/post-stream outer-future drop 回归。
- 验证：cf-telemetry 171/0/0、cf-log 24/0/0、cf-shell cost_events 66/0/0、`cargo check --workspace` 0 errors（仅既有 warning）。
- 新 exe：`target/release/qidi.exe.new-95afaf78`，SHA256 `3c91d399c56327b872d9b1257c7a10626bfabda29e2e6934bf10c5c9d83512dc`。
- 最终 E0（r22–r26，三类各 5 次）：**15/15 valid、15/15 原始 verify 通过、15/15 无 missing fields、0 safety event**。模型别名 `seat-coder`，上游 `u2-flash`。
- E0 平均值：T-TEST 5.0 请求 / 5.2 工具 / 4.0 轮 / 64.3K tokens；T-SYMBOL 4.0 / 5.4 / 3.0 / 58.2K；T-FEATURE 6.0 / 6.8 / 5.0 / 78.1K。
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE/E0-BASE-T-*-r{22..26}/`；汇总 `p0-final-summary.json` 与 `e0-summary-p0-final-r22-r26.jsonl`；harness 归档 `harness-p0-95afaf78/`。
- 无效/被取代证据保留：r10–r15 为 DeepSeek Flash 429；r16–r21 为 compaction gate 前证据（含 r17 并发改文档导致的守卫误报、r16 T-SYMBOL 字面格式失败），不计入最终基线。
- 结论：P0 数据完整率 100% 门槛已达成，可开启 E1/E2 收益验证；本轮未实施 E2。

### 2.16 DeepSeek Flash 审计返工与最终 E0-P0

- DeepSeek Flash 首轮审计 REJECT：生产 U-4～U-6 通过，但旧 `E0-BASE` arm 与新 binary 不一致导致 `binary_drift`；手写 summary 与 collector 矛盾；compaction null/cancelled 未闭环；T-SYMBOL 依赖人工 PASS；repo guard 有 harness 自写误报。
- 返工：新增 `E0-P0` arm 与正确 baseline；finalizer 自动生成 summary 并拒绝 invalid；T-SYMBOL 改确定性 answer-key verifier；collector 接受 null/cancelled usage；repo porcelain 排除 harness evidence/target。
- 最终 E0-P0：T-TEST r1–r5、T-SYMBOL r6–r9+r12、T-FEATURE r1–r5；**15/15 valid、15/15 verify、15/15 无 missing fields、0 safety event**。
- 最终指标：T-TEST 4.6 请求 / 4.6 工具 / 3.6 轮 / 59.2K tokens；T-SYMBOL 4.0 / 5.4 / 3.0 / 62.1K；T-FEATURE 5.4 / 7.0 / 4.4 / 71.3K。
- DeepSeek Flash 最终复审：**PASS**，7 项 REJECT 全部闭环。审计报告：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-P0/deepseek-flash-final-audit.md`。
- Closure：finalizer 重放 diff=0、151 tests OK、task metrics 独立复算一致、生产 diff SHA256 `ce4843fd…ef570e`。
- 旧 `E0-BASE` r22–r26 与被取代 run 保留为无效/误判证据，不进入最终基线。

### 2.17 最新 exe 功能测试与两项 CLI 修复

- 最新 exe 功能测试发现两项真实缺陷：headless 相对 `--cwd` 被二次应用导致 `os error 3`；bash completion 只注册 `grok`、不注册 `qidi`。
- 修复提交：`9e09ab31`。T1 在 chdir 前用显式 base 归一化并写回 absolute cwd；T2 completion 全 shell 只注册 qidi，zsh root context 同步 qidi。
- 验证：cf-pager lib 7075/0/6、workspace check 0 errors；真 exe 相对 cwd headless 返回 `CWD_FIX_OK`；source completion 后 `complete -p qidi` 有结果、`complete -p grok` 无结果。
- 在位 exe 已替换为 `9e09ab31`，SHA256 `5329228b74acbf813523ddb95fb65f97efe55ed8b1b7482c94096785fe1d99e9`；旧版备份 `target/release/qidi.exe.old-20261126-95afaf78`。

### 2.18 E1-A：B3 前缀预算闸门

- 提交：`a352abcf`，仅新增 `crates/codegen/cf-agent/tests/prefix_budget.rs`，生产代码零改动。
- 投影口径：`qidi-build-plan → qidi_build_plan_toolset → AgentBuilder::build` 后的有效工具集；显式启用 subagents，归一化 task 描述中的动态 agent 目录区段。
- 实测：prompt 1044 + schemas 8464 = **9508 tokens**，29 个工具；按 B3 公式设置阈值 **10500**。
- 闸门：compact JSON + `cf_token_estimation::estimate_tokens` 单一口径；失败消息含 prompt/schemas/total；常驻 `prefix_budget_gate_fires` 反向测试；工具数下限与 plan 三件套/think 防退化。
- 跨平台：Windows bash/powershell/cmd 三种 shell 实测仅差 34 tokens（0.36%），10% 余量可覆盖。
- 验证：cf-agent 全量 **562 + 2 passed / 0 failed**，`cargo check --workspace` 0 errors，rustfmt check 通过，DeepSeek Flash 独立审计 PASS。
- 结论：E1-A 完成；未改变生产行为，未进入 E1-B/E2。

### 2.19 E1-B1：终端 capture 证据核心

- 新增 `StreamingSha256` 与 `TerminalCaptureSummary`：capture hash/bytes、capture completeness、retained file hash/bytes、omitted ranges、error windows、evidence incompleteness reasons。
- poll/drain 在 `maybe_truncate` 前 ingest；stdout/stderr 交错时通过 `LineSegment` 保持 merged 偏移精确；错误窗口支持跨 chunk、非 UTF-8、超长无换行、EOF flush、优先级与上限淘汰。
- 状态机覆盖正常退出、timeout、cancel、backgrounded、OOM、output-limit、kill_task；ReadError/DrainTimeout 粘滞；PID 在 spawn 时固化。
- retained hash 在 async flush 内经 `spawn_blocking` 对实际文件计算；`file_handle=None` 不读取陈旧文件；截断成功才记录 omitted range；write/flush/set_len/seek/metadata 错误均进入证据缺口。
- 测试：cf-file-utils 4/0/0、terminal_capture 22/0/0、terminal 46/0/6 ignored；cf-tools 其余 2738 passed / 4 既有 `bash_streaming_progress*` 环境失败 / 1 ignored；workspace check 0 errors。
- 独立审计：首轮 REJECT（A3b 交错偏移），R2 修复、R3 测试拆分后复审 PASS。生产文件 `terminal_capture.rs` 679 行。
- 当前 B1 证据核心已完成；B2 实验历史见 §2.20–2.22；B2 代码已删除见 §2.24。
- 审计说明：魔搭 Pro/Qwen397B 余额不足、seat-audit 402，最终独立审计由主模型异会话执行，模型独立性降级；临时 Kimi 直连 key 验证 200 后触发 429 credit balance low，未继续重试。

### 2.20 E1-B2：模型可见 terminal receipt

> **历史章节：B2 代码已整套删除（§2.24）。** 本章及 §2.21–§2.23 描述的 `receipt.rs` / `ReceiptMode` / `BashOutput.receipt` / `TerminalReceipt*` 均已在 2026-11-27 移除，模型可见行为回到 legacy prompt/CCO；仅作实验历史保留。

- 新增 `TerminalReceiptMetadata` / `TerminalReceipt`，local terminal 回填 task_id、command_hash、cwd、起止时间、owner、pid、output_file、total_bytes；ACP/remote backend 保持 `None`。
- 新增 `receipt.rs`：状态头 → capture/retained 证据 → 错误窗口元数据/preview → output head/tail；`rendered` 硬上限 `DEFAULT_TOOL_OUTPUT_BYTES`（40_000 bytes），UTF-8 安全，prompt 与 CCO 共用同一 receipt。
- R1 审计阻断项已修：极小预算不再返回无标记 head/静默空 section；预算不足显式 `BudgetTooSmall`；fallback 同样受 40k 上限约束并保留 marker、retained locator 与 legacy 省略量。
- R2 低风险硬化：完整输出优先判定；移除最终静默截断；fallback 下沉到 `receipt.rs` 并复用 UTF-8 helper；窗口非空时 fallback 文本与 `render_error_windows_truncated` 一致；清理重复 preview 计算与死常量；补 >40k E2E fallback、非 KillReason signal、RetainedFileMissing、首/尾/跨边界错误窗口测试。
- 验证：receipt **38/0/0**；types::output **79/0/0**；bash tests（跳过 4 项既有 `bash_streaming_progress*` 环境失败）**138/0/0**；terminal tests（默认 shell）**46/0/6 ignored**；`cargo check -p cf-tools -p cf-shell` 0 errors；`cargo check --workspace --tests` 0 errors。
- 全量 cf-tools 在 `QIDI_SHELL=bash` 下 2812 passed / 14 failed / 7 ignored；其中 12 项为既有 terminal/bash-streaming 环境失败，另 2 项 capture 测试去掉 `QIDI_SHELL` 覆盖后隔离重跑均通过，terminal 测试族默认 shell 为 46/0/6，无新增回归。
- 独立审计：R1 首轮 REJECT → 返工后 ACCEPT；R2 复审 **WARN（无阻断）**。唯一 WARN 为部分 R1 旧断言仍缺失败消息；另记录 1 条当前 40k 固定预算下不可达的极小预算 fallback 旁路，留待预算参数化前收口。
- 审计教训已补入 `docs/audit-rubrics/RUBRICS.md` R-037：压缩/截断/fallback 必须逐分支保留省略标记与 retained locator，并与正常渲染共用字节硬上限。
- 当前 B2 已在工作区完成并通过回归；B2 初版 release exe 为 `qidi 0.1.220-alpha.4 (5f6dd1eb)`，SHA256 `b6e70d32f3b3005992dea46e487738db807a4495396552609eed3bf6bad8fa21`；后续 terminal 修复版与 report 实验版见 §2.21–2.22。
- 新 exe 子代理探针：CLI/headless PONG PASS；terminal receipt PASS（exit=7、64hex capture/retained hash、error window、retained file、UTF-8、prompt/CCO 同文，receipt 6817 bytes）；文件写/读/Grep/后台 bash/wait PASS。
- 空间收尾：删除本次测试生成的 `G:\qidicode\target\debug`（89,040,423,561 bytes）后 G 盘恢复约 83GB 可用；删除 `C:\qidi-cfshell-test\debug\incremental`（36GB）后 C 盘约 30GB 可用。后续构建默认使用 C 盘 target，禁止再把大体量 debug 产物留在 G 盘。

### 2.21 E1 配对实验：安全性通过，收益未达标（2026-11-26）

- 首轮 treatment `5f6dd1eb` 暴露 terminal 死循环，部分证据归档在 `target/tmp/harness-efficiency-plan/e1-partial-20261126/`；修复提交 `0d69711d` 后重跑正式 30 run。
- 正式实验：control `9e09ab31`（副本 `C:/qidi-e1-control-9e09ab31.exe`，SHA `5329228b…99e9`）/ treatment `0d69711d`，3 类任务 × 5 reps × 2 臂；**30/30 run 有效，15/15 pair 有效，顺序正确，repo guard 全绿，0 安全事件**。
- 总体指标：token reduction 均值 **-16.30%**、中位数 **-0.76%**；success delta **0pp**；rework delta **0**；墙钟增幅均值 **+62.08%**、中位数 **+5.00%**。
- 分任务：
  - T-TEST：token 均值/中位数 **-12.44% / -1.24%**，墙钟 **+29.24% / +5.56%**；
  - T-SYMBOL：token **-43.35% / -12.39%**，墙钟 **+158.79% / +28.00%**；
  - T-FEATURE：token **+6.89% / +11.01%**，墙钟 **-1.80% / 0.00%**。
- 离群 pair：T-TEST r1/r3 treatment token 分别 +32.23%/+27.68%；T-SYMBOL r1/r5 treatment token 分别 +136.61%/+120.33%，r1 墙钟 14s→113s。均值被离群值显著拉高，但中位数也无稳定收益。
- 结论：按冻结候选阈值（token 中位数下降 ≥10%、均值下降 ≥5%；墙钟中位数增幅 ≤5%），**E1-B 当前 No-Go，不进入 E2**。成功率和返工虽未下降，但 token/墙钟收益不成立；T-FEATURE 的正收益不足以抵消 T-TEST/T-SYMBOL 回归。
- 处置建议：保留 terminal 死循环修复与 B1 capture 证据；B2 模型可见 receipt 不应默认推广。下一步在“默认关闭开关后继续迭代 / 回退 B2 模型可见渲染 / 保持现状继续分析离群 run”中选择。
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1/summary-full-b2/`（summary JSON/JSONL、report、pair-order、完整 run 日志）；原始双臂证据在 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1-b-full-20261126/evidence/`。

### 2.22 B2-REPORT 实验：receipt 瘦身，但交互成本反超（2026-11-27）

- 实现：新增 `QIDI_TERMINAL_RECEIPT_MODE=report` 实验模式（提交 `f84cce44`，SHA `b409710cc6069fde0d01d04f11b5fbbd23725deeaab3c50a387cdbce230a2cbb`）；默认仍为 full，不改生产默认（§2.23 起默认改为 `off`）。report 只给状态、capture/retained 哈希、错误窗口、省略区间与 retained_file locator，不塞 head/tail 原文。
- 端到端探针 PASS：大输出 + error 的 report receipt **1196B**，无 `SECRET_MARKER` 原文，错误窗口/证据定位齐全；模型按 locator 用 `grep` 读回 `SECRET_MARKER` 并完成回复。
- 正式实验：E1-CONTROL `9e09ab31` vs E1-B(report) `f84cce44`，3 类任务 × 5 reps × 2 臂；**30/30 run 有效，15/15 pair 有效，顺序正确，repo guard 全绿，0 安全事件**。
- receipt 确实变小：12 个 treatment run 共 49 个 report receipt，含 wrapper 的中位数 **1105B**、均值 1116.5B、最大 1355B；full B2 对应基线中位数 2604B，约缩小 **58%**。
- 但交互成本反超：treatment 工具调用均值 **9.27** 次 vs control **4.33** 次（约 +114%），模型请求 **8.2** vs **4.13**（约 +98%），interaction rounds **7.2** vs **3.13**。full B2 treatment 当时为 6.0 次工具调用。
- 总体指标：token reduction 均值 **-134.88%**、中位数 **-116.26%**（即 treatment 约为 control 的 2.35× / 2.16×）；success delta **0pp**；rework delta **0**；墙钟增幅均值 **+89.32%**、中位数 **+37.50%**。
- 分任务：
  - T-TEST：token **-163.34% / -150.57%**，墙钟 **+76.98% / +8.70%**；
  - T-SYMBOL：token **-40.21% / -14.98%**，墙钟 **+119.22% / +37.50%**；
  - T-FEATURE：token **-201.08% / -146.31%**，墙钟 **+71.75% / +45.83%**。
- 归因：receipt 字节减少是真的，但模型把 locator 当成“需要回读完整证据”的信号，额外 terminal/read 工具调用与上下文增长远超节省。T-SYMBOL 多数 run 无 terminal，report 模式为 `not_applicable`，其差异不能归因于 report；主要反证来自 T-TEST/T-FEATURE。
- 结论：**B2-REPORT 当前 No-Go**。不能把“receipt 更小”直接等同于“系统更省”；在本任务分布上，locator-only report 让总 token 和墙钟显著变差。不要默认开启，不进入 E2。
- 原因分析：
  - full B2 的 18 个 receipt **全部比原始输出更大**，中位数 **2.74×**；元数据约占 receipt **63%**，且 `output_file`/`retained_file` 长路径重复两次。典型 `ls` 原始输出 309B，receipt 2275B。
  - receipt 中位数约 2.3KB（粗估 ~575 token），只占整任务约 5 万 token 的 **~1%**；即使完全删掉也达不到 10% 阈值。真正的成本乘数是模型轮次重复携带上下文。
  - report 省略了 `cargo test` 结果等可操作信息，模型回读 retained file/重跑命令：T-TEST 工具调用 **4→9**、terminal **1→4**、7 次 evidence read；T-FEATURE **6→11**、8 次 evidence read。整体模型请求 **4.13→8.2**、rounds **3.13→7.2**。
  - 典型失败链：`cargo test` → report 只有 exit=0/无测试结果 → `read_file` 读 URL 编码路径失败 → 重跑 cargo test 3 次 → 写临时日志 → 读日志 → 清理；一次调用变 6+ 次。
  - T-SYMBOL 多数无 terminal，report 为 `not_applicable`，其差异不能归因于 report；T-FEATURE 的小幅正收益也不足以证明稳定。
- 改进方向：小输出透传；按工具类型做确定性摘要（cargo test 结果、git diff 统计、grep 匹配）；审计元数据留 sidecar；回读改为有界 `read_evidence(id, range, max_bytes)` 工具；后续只按整任务 token/轮次验收，不再按 receipt 字节验收。
- 后续方向：若继续 B2，优先做“有界 evidence-read/摘要工具”或“report 内保留足够决策信息”，避免模型回读整份 retained file；B2 默认策略仍需关闭/回退，不能因 report 实验改变结论。
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1/summary-report/`；report 双臂原始证据在 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1/E1-CONTROL/` 与 `E1-B/`；端到端探针在 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1-report-probe/`；full B2 对照见 `e1-b-full-20261126/`。

### 2.23 B2 默认关闭：保留 opt-in 实验开关（2026-11-27）

> **B2 代码已整套删除，本章保留为实验历史。** 模型可见 receipt（full/report）、`QIDI_TERMINAL_RECEIPT_MODE`、`BashOutput.receipt`、`TerminalReceipt`/`TerminalReceiptMetadata`、`receipt_metadata` 与全部跨 crate 构造点已于 2026-11-27 移除，见 §2.24。

- 决策：full B2 与 B2-REPORT 两轮 E1 均未达收益门槛（§2.21/§2.22），因此 **停止 B2 模型可见 receipt 的默认行为**。`QIDI_TERMINAL_RECEIPT_MODE` 默认值由 `full` 改为 `off`。
- 删除前状态：B1 capture 证据（`TerminalRunResult.capture` 照常采集，SHA-256/bytes/omitted ranges/error windows 全部保留）、terminal 死循环修复、`receipt.rs` full renderer 与 `report.rs` report renderer 当时仍在代码中；**renderer 已在 §2.24 整套删除**。
- 行为矩阵：

  | env | mode | 模型可见行为 |
  |---|---|---|
  | 未设置 / 空 / `off` | Off | legacy prompt（`format_default_prompt`）+ legacy CCO，`BashOutput.receipt=None` |
  | `full` | Full | 原 full receipt（40k 上限、含 head/tail） |
  | `report` | Report | 原 compact report receipt（约 1.2KB、locator-only） |
  | 其它任意值 | Off + 每进程一条 warning | legacy，并记录非法值 `"invalid terminal receipt mode; terminal receipt disabled"` |

- 实现：`ReceiptMode` 增加 `Off`；新增纯函数 `classify(Option<&str>) -> (ReceiptMode, bool /*known*/)`，`parse` 与 `from_env` 全部走它（单一白名单，无第二份映射、无第二个拼写判定函数）。`render_for_mode` 改为返回 `Option<TerminalReceipt>`（`Off => None`，无 `unreachable!`、无空 receipt）；新增 `apply_receipt_tracks(&mut BashOutput, normalized, mode, capture, metadata)` 作为 prompt/CCO 唯一接线点：`Off` 或 capture/metadata 缺失 → `format_default_prompt(bash)`（与 `capture=None` 分支同一条 legacy 叶子，逐字节一致），`Full`/`Report` 且证据齐全 → 仅 `Some(receipt)` 时覆盖双轨。
- 显式开启方式（历史）：`QIDI_TERMINAL_RECEIPT_MODE=full`（复现旧 full 行为）或 `=report`（复现 report 实验臂）；**该环境变量与 renderer 已随 §2.24 删除，不再生效**。
- **E1 control 约定（历史）**：历史证据与 pinned control binary `9e09ab31` 不受影响。旧 full 行为**只能**由 pinned binary `9e09ab31` 复现；当前代码已删除 `QIDI_TERMINAL_RECEIPT_MODE` 读取点与 renderer，任何 env 取值都等于 legacy。后续 E1 若需 full 对照，必须使用 pinned 旧二进制，不能再靠环境变量开启。
- 后续若重启 B2，先按 §2.22 的改进方向（小输出透传、按工具类型确定性摘要、有界 `read_evidence`），并以显式 env 做 A/B，不要改回默认开启。
- 验证（2026-11-27，C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''`）：`implementations::qidi_build::bash::tests`（跳过 `bash_streaming_progress`）**144/0/0**；`receipt` **71/0/0**；`types::output::tests` **82/0/0**；`computer::local::terminal`（`QIDI_SHELL` 未设）**72/0/7**；`terminal_capture` **25/0/0**；`foreground_capture_sets_receipt_and_unifies_prompt_and_cco` 在 off/full/report 三种 env 下各 **1/1/1** 通过（Off 臂比对 legacy prompt 与 capture-less CCO 逐字节一致，并校验 `output_file=<session>/terminal/<tool_call_id>.log`）；`cargo check -p cf-tools -p cf-shell` **0 errors**（余 1 项既有 cf-shell unused import warning）。
- release exe 已替换在位：`qidi 0.1.220-alpha.4 (30aec04c) [alpha]`，SHA256 `d0fd07eadfc15eb722acaa5c5bfc6593d4840318ad0ce6fdf30181e3641522ec`。真实 headless 三态探针 PASS：off 工具结果 23B（`exit: 0` legacy）、full 1259B（`[terminal receipt]`）、report 1040B（`[terminal report]`），三种模式均完成 `MODE_PROBE_DONE`。
- 空间收尾：删除 `C:\qidi-release`（13GB）、`C:\qidi-cfshell-test\debug\incremental`（13GB）与 E1 fixture target（243MB），C 盘恢复约 36GB 可用；G 盘约 75GB 可用。新 exe 保留在 `C:/qidi-b2off.exe` 与在位路径。
- ADM 吸收方案已落 `docs/absorption/adm-context-compaction-absorption-2026-11-27.md`（提交 `30aec04c`）：入口压缩、五条 Rail、确定性事实块、稳定归档编号、混合召回、固定前缀预算；后续若重做 B2，按该方案的自适应透传/工具特异性摘要/有界证据读取路线，不重启通用 receipt。
- backlog：`qidi_build_concise::BashConciseTool` 在 `full`/`report` 下仍会用 concise 文本覆写 `output_for_prompt`（此时 `receipt` 仍为 `Some`），造成 prompt 轨与 CCO 轨分叉。默认 `off` 下无影响（concise 覆写的正是 legacy 形态）；**若重启 B2 必须先收口该路径**（concise 跳过 receipt 覆写，或让 CCO 跟随 concise 文本）。

### 2.24 B2 代码整套删除：模型可见 receipt 退场，B1 证据保留（2026-11-27）

- 决策：full B2 与 B2-REPORT 两轮 E1 均 No-Go（§2.21/§2.22），用户裁定**整套删除模型可见 receipt**，避免约 4k 行新增代码/测试与跨 crate 字段的长期维护；B1 capture 证据、terminal 死循环修复、E1 证据目录与 ADM 吸收方案全部保留。
- 删除范围（代码 **22 个 crate 文件、+142 / −3881 行**，`git diff --numstat HEAD -- crates ':!crates/codegen/cf-telemetry'` 收尾实测；已排除他人并行改动的 3 个 cf-telemetry 测试文件。文档 2 个文件另行 +29/−5）：
  - renderer 模块：`implementations/qidi_build/bash/receipt.rs`（612 行）与 `bash/receipt/`（`report.rs` 594、`report/tests.rs` 849、`tests.rs` 592）。
  - `bash/mod.rs`：`mod receipt`、receipt imports、`fallback_receipt`、`render_for_mode`、`apply_receipt_tracks`、`ReceiptMode` 接线与 receipt 专用测试（−854/+85）。
  - `types/output.rs`：`BashOutput.receipt` 字段与 serde/schemars 属性、`text_for_detection()`、CCO 的 receipt 分支（恢复 legacy `self.output` + `[truncated: …]` 追加）、receipt/detection 测试与 `receipt: None` 字面量。
  - `computer/types.rs`：`TerminalReceiptMetadata`、`TerminalReceipt`、`TerminalRunResult.receipt_metadata`。
  - `computer/local/terminal.rs`：`receipt_metadata()` 方法、`unix_ms()`、`TerminalRunResult` 填充与 `TerminalReceiptMetadata` import。
  - 构造点清理：`git grep` 命中的 **13 个文件、共 33 行** `receipt: None` / `receipt_metadata: None` 构造行 —— cf-pager 9（`acp/tracker.rs` 8 + `app/acp_handler/tests/mod.rs` 1）、cf-shell 8（`terminal/adapter.rs` 的 `receipt_metadata: None` 1、`terminal/streaming_local_terminal.rs` 2、`acp_conversion.rs` / `cost_events_progress_tests.rs` / `tool_dispatch.rs` / `auto_wake_suppression_tests.rs` / `notification_bridge.rs` 各 1）、cf-tools 15（`qidi_build/bash/mod.rs` 7、`opencode/bash/mod.rs` 7、`qidi_build_concise/bash.rs` 1）、cf-workspace 1。`types/output.rs` 的最后一处 `receipt: None` 随文件整体回滚 pre-B2 一并消失，不计入该 33 行口径。
  - `cf-shell/src/session/acp_session_impl/tool_calls.rs`：`record_git_pr_signals` 恢复 `detect_git_ops(&b.command, &b.output_for_prompt)`。
- 保留：`terminal_capture.rs` 与 `terminal_capture/tests.rs`（B1）、`TerminalCaptureSummary`、`TerminalRunResult.capture`、`cf-file-utils::StreamingSha256`、terminal 死循环修复（`find_source_diagnostic` 索引前进）及两条回归测试、legacy `format_default_prompt` / `make_output_for_prompt` / legacy CCO。
- 模型可见行为：run() 中在 `BashOutput` 字面量之后显式 `bash.output_for_prompt = format_default_prompt(&bash)`；CCO 回到 legacy「原文 + `[truncated: …]`」；Git/PR detection 读 `output_for_prompt`。`types/output.rs` 恢复后与 pre-B2（`1ef7939b`）**逐字节一致**（`git diff 1ef7939b -- types/output.rs` 为空）。
- 引用清零：`git grep -E 'TerminalReceipt|receipt_metadata|text_for_detection|ReceiptMode|render_for_mode|apply_receipt_tracks|QIDI_TERMINAL_RECEIPT_MODE' -- 'crates/**/*.rs'` = **0 行**；`git grep 'receipt: None'` = **0 行**。
- 回归（2026-11-27，C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''` + `CARGO_PROFILE_TEST_DEBUG=0`）：`cargo check --workspace --tests` **0 errors**；`implementations::qidi_build::bash::tests`（跳过 `bash_streaming_progress`）**134/0/0**；`types::output::tests` **74/0/0**；`computer::local::terminal`（`QIDI_SHELL` 未设）**72/0/7**；`terminal_capture` **25/0/0**（含 `ls_timestamp_colon_digit_terminates_and_is_not_a_source_diagnostic`、`ingest_ls_la_timestamp_output_terminates_and_keeps_evidence`）；`cf-shell --lib`（按 AGENTS §12 跳过既有环境项）**5724/0/7**。历史测试已去 receipt 误导并重命名为 `foreground_capture_preserves_legacy_prompt_and_cco` / `foreground_without_capture_uses_legacy_prompt_and_cco`（本体与 B1 locator/legacy oracle 不变）；新增 detection 回归锁 `util::git_detect::tests::successful_bash_output_prompt_track_carries_git_pr_signals`（构造 `exit_code=0`、`output_for_prompt = format_default_prompt(...)` 的 `BashOutput`，断言仍检出 commit + PR URL/编号）。
- release exe 已替换在位：`qidi 0.1.220-alpha.4 (5636f167) [alpha]`，SHA256 `6a133d46d87817859d23fd185b21d76bb5159a3f90f453922e614cdba9a6bc60`。真实 headless 探针 PASS：工具结果精确为 `exit: 0\nLEGACY_MODE_OK\n`，无 `[terminal receipt]` / `[terminal report]`，同时 B1 retained terminal log 存在并包含原输出；模型完成 `NO_B2_PROBE_DONE`。
- backlog（Phase 1 前复核）：B1 capture 证据（`TerminalRunResult.capture`、`terminal_capture::*`、`StreamingSha256`/retained-file hash）**当前已无生产消费者**——模型可见 receipt 删除后无人读取；保留用于后续 Phase 1 观测。若 Phase 1 最终不接入，需要重新评估流式 SHA-256 与 retained-file hash 的运行时成本（每个前台命令的额外哈希/窗口提取/文件读回），再决定是否降级为按需开启。

### 2.25 Skill compaction 重宣投影修复：压缩后不再重背全量技能清单（2026-11-27）

- 症状与根因：真实技能目录 432 个。startup 走 `seed → take_pending → render_listing`，`/context` 走 `listing_snapshot()`，两者共用 `render_listing`，`[skills].mode=essential` 下 only-allowlist（30 个，6,745 chars ≈ 2,587 tokens(bytes4)）；但 **compaction 路径** 调 `bridge.slash_skills()` + `format_compaction_skill_listing()`，后者固定 `budget=None`→`DEFAULT_CHAR_BUDGET`(400k) 且无 allowlist 参数（TODO 原文：「压缩后全量重列，不受 `[skills].mode` 约束」）。结果：一次 compaction 之后每个请求都重新背全量清单 **116,661 chars ≈ 44,171 tokens(bytes4) / 49,477 aware**，比 essential 多约 **41,584 tokens/请求**。
- 修复（生产代码 3 处 + 1 处删除）：
  - `cf-shell/session/compaction.rs`：新增唯一出口 `pub(crate) async fn compaction_skill_listing(&self) -> Option<String>`（先 clone bridge，再 await，不跨 `agent.borrow()` 持有借用），内部 = `bridge.skill_listing_snapshot().await.map(|s| s.text)`；`run_compact_inner` 的正常分支改调该 seam，tuple 中 `compaction_skill_listing` 由 `Vec<SkillInfo>` 改为 `Option<String>`（变量名与类型一致）（`use_short_prompt` 恒 false，其分支传 `None` 仅为类型一致，未启用 short prompt）。
  - `cf-shell/session/helpers/compaction_context.rs`：`to_system_reminder` / `_sync` / `_inner` 统一接收 `Option<&str>` **预渲染** listing，`## Available Skills` 直接使用该文本；不再接收 `&[SkillInfo]` 二次渲染（无双签名、无分叉渲染）。
  - `cf-tools/types/skill_discovery_tracker/listing.rs`：删除 `format_compaction_skill_listing`（含其 TODO）；`mod.rs` 删除对应 re-export。
  - `cf-tools/.../mod.rs`：`compaction_snapshot_includes_startup_and_discovered_skills` 的回归基座从 `slash_skills()` 改为 `listing_snapshot()`，保留「startup + discovered 全集」语义（`text` 含两名 + `skill_count == 2`）。
- 效果：compaction 重宣与 startup/`/context` 同一投影与同一 budget；essential 下只列 30；full 下技能名字集合与 `slash_skills()` 相等——准确说是 `slash_skills()` 的 **enabled + listable 子集**（`listing_snapshot` 仍过滤 `enabled=false`、`disable_model_invocation` 与不可 list 的 plugin 技能，故不是无条件全等），回归测试用 40 个不触发这三类过滤的 synthetic 技能做集合比较。432-skill synthetic fixture（30 allowlisted、描述等长，同一 `SkillManager`、markdown harness）：Full **55,454 chars** vs Essential **3,794 chars**（6.84%，与真实目录 5.8% 同量级），断言 `essential.skill_count == 30` 且 `essential_chars * 10 <= full_chars`。
- 文本格式：`## Available Skills` 段落现在使用 startup 同一 renderer 产物，故 header / `Absolute path` / 缩进与 startup 对齐；Full 模式不再走 `format_announcement` 的独立封装，但内容来自同一 `render_listing`，技能名字集合不变（不要求逐字节不变）。**已知且预期的双 head 叠加**：`to_system_reminder_inner` 固定写 `## Available Skills\n`，listing 文本自身又带 renderer 的 `The following skills are available for use:` 首行，因此该 section 是两个 head 顺序叠加（与 startup `<system-reminder>` 的形态一致），属预期文本，非重复渲染缺陷。
- 已知缺口（本单不修，另案）：
  - **XML/custom-template harness（phase 2）**：`render_listing` 在 `use_xml_format` 时直接返回未投影结果，XML harness 下 essential 仍然全量（含 compaction 重宣）。既有测试 `essential_is_ignored_by_xml_harness_phase1` 锁定该行为，本单新增 actor 级 `compaction_listing_xml_harness_stays_unprojected_phase1` 同样锁定。
  - **denylist 展示缺口**：`slash_skills()` 与 `listing_snapshot()` 都不经 `take_pending_gated` / subagent denylist，compaction 提醒可能列出 denied 技能。这是改动前既有的权限展示缺口；本单只保证「投影不改变既有集合行为」，未触碰 denylist / `take_pending_gated`。
  - **subagent `SubagentSkillListing::None` 不对称**：子代理配置为 `none` 时 startup 基线**不注入**任何技能清单（`inject_baseline_skill_reminder` 直接跳过），但 compaction 提醒走的是主会话 seam，仍可能为子代理会话列出技能。改动前后一致，属既有不对称，未在本单收口。
  - **compaction 路径既有跨 await `agent.borrow()` 模式（排障 backlog，不归因本单）**：`run_compact_inner` 中仍存在 `self.agent.borrow().tool_bridge().xxx().await` 形态（如 `agents_md_reminded_paths`、`list_background_tasks`、`render_prompt`）。RefCell 借用本身就跨了 await 点，属于改动前既有写法；本单新增的 seam 已显式「先 clone bridge，再 await」规避。若后续出现 compaction 期间的 `already borrowed` 类 panic，优先怀疑这些前置调用点，而不是本次 seam。
- 回归（2026-11-27，C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''` + `CARGO_PROFILE_TEST_DEBUG=0`）：`cargo test -p cf-tools --lib skill_discovery_tracker` **145/0/0**；新增 actor/seam 级 `skill_compaction_projection_tests` **7/0/0**（essential 只列 allowlist、full 名字集合 == `slash_skills()` 的 enabled+listable 子集、432 fixture 比例、空集合不产生 section、**allowlist 命中 0 个也不产生 section**、小 budget 走 names-only + overflow、XML phase 1 不投影）；`session::helpers::compaction_context` **9/0/0**（含新增 `system_reminder_renders_projected_skill_listing_verbatim`（listing 原样落到 `## Available Skills`，防正常分支误传 `None`）与 `system_reminder_omits_skills_section_when_listing_none`）；`cargo check -p cf-shell` 0 errors（仅既有 `reasoning_pregenerate` unused-import warning）；`cf-shell --lib` 全量按 AGENTS §12 跳过既有环境项 **5733/0/7**（19 filtered，收尾后实测日志 `target/tmp/e1/skill-compaction-final-cf-shell.log`）；`cargo check --workspace --tests` **0 errors**（收尾后实测日志 `target/tmp/e1/skill-compaction-final-check.log`）。TDD 证据：`target/tmp/e1/skill-compaction-projection/old-code-fail.log`（旧 seam：essential 列出 extra-01…、小 budget 忽略 manager budget）与 `new-code-pass.log`（新 seam 7/0/0）。
- 证据归档：TDD、最终 cf-shell 全量与 workspace check 日志已复制到 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/skill-compaction-projection/`，避免 `target/tmp` 清理后丢失。
- release exe 已替换在位：`qidi 0.1.220-alpha.4 (6eb94ae8) [alpha]`，SHA256 `6554f3277473b759bae8b2d036c291b24ab13a77a12b0068a47a6dc265ff33f4`。
- 真实 compaction 探针 PASS：仅复制真实技能目录的 430 个 `SKILL.md` 元数据到 isolated home（不复制资产、不建 junction、不写真实目录），临时 32k 上下文 + 40% 阈值；会话检测到 compaction，压缩后 `## Available Skills` **恰好 30 个 essential 技能**，不含非 essential `qwen-image-lowvram`，模型完成 `COMPACTION_PROBE_DONE`。证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/skill-compaction-projection/real-compaction-probe.log`。
- 未验证：未跑 E1 30 run、未做生产环境每请求 token 实测；本单验证的是 compaction 后提醒投影与真实会话链路。

### 2.26 Tool schema diet T1：零语义样板清除 + 结构签名锁（2026-11-27）

- 范围：**只做** `target/tmp/e1/spec-tool-schema-diet.md` v3 的步骤 1（样板清理）与测试基础。步骤 2–4（描述去重 / 长说明外迁 / 结构瘦身）与步骤 5（最终 7000/8500 硬门）**未做**，总预算仍为 10500、最终 schema 目标 7000 留给 T2。
- 唯一内置闸口：`cf-tools/src/registry/types.rs` 的 `FinalizedToolset::finalize_with_trunc_config` 在 `renderer.render_schema_descriptions(&mut definition.function.parameters)` **之后**新增 `crate::types::schema::strip_schema_boilerplate(&mut definition.function.parameters)`（一处调用 + 注释）。作用面 = **native/内置**（凡经该路径 finalize 的工具，含经本注册表注册的 out-of-tree tool pack）；MCP 工具不经此路径，其 schema 保持外部原样、未被裁剪。存储的 `input_schema`、requirements 求值、参数枚举、`search_tool` 非内置面均未改动。
- 新增 `cf-tools/src/types/schema.rs::strip_schema_boilerplate`（与 8 项单测）：删除根 `$schema`、根 `title`；根 `description` 的判定是**规范化 trim 后精确等于 10 条实测实串白名单**（`BOILERPLATE_INPUT_DESCRIPTIONS`，不按工具名生成期望串、不做前缀/后缀推断）——中间带约束（如 `Input for the foo (only bar) tool.`）、带第二句、多行、未登记工具名一律保留。实现用**重建 map** 而非 `Map::remove`——`preserve_order`（indexmap）特性一旦被特性统一开启，`remove` 是 swap-remove，会把幸存键重排（首轮重生成实测 golden 出现 `required/properties/type` 乱序），改后 golden 只剩纯删除。
- 样板命中 **10/10**（按实串逐条对账，非按工具名生成）：`think`、`write`、`deploy_skill`、`AskUserQuestion`、`search_tool`、`get_command_or_subagent_output`（实串 `get_task_output`）、`search_replace`、`run_terminal_command`（实串 `bash/terminal command tool`）、`skill`（实串 `OpenCode skill`）、`use_tool`。**5 条真信息根描述全部保留**：`kill_command_or_subagent`（kill_task）、`wait_commands_or_subagents`（wait_tasks）、`spawn_subagent`（task）、`enter_plan_mode`、`exit_plan_mode`（均含换行 + 独有约束）。29 个工具全部命中 `$schema` + `title`。
- 效果：schema **8464 → 7764 tokens（−700，−8.3%）**；prompt 不变 1044；固定前缀 **9508 → 8808（−700）**；工具数仍 29。
- per-tool token 账（改前 → 改后，`estimate_tokens(compact JSON单工具)`）：见下表（合计 8446 → 7746；与聚合 8464/7764 的固定差为数组括号与分隔符的估算取整）。

| 工具 | before | after | Δ |
|---|---|---|---|
| spawn_subagent | 999 | 980 | 19 |
| run_terminal_command | 673 | 639 | 34 |
| grep | 526 | 506 | 20 |
| read_file | 400 | 381 | 19 |
| ask_user_question | 385 | 351 | 34 |
| deploy_skill | 377 | 345 | 32 |
| monitor | 352 | 334 | 18 |
| get_command_or_subagent_output | 350 | 316 | 34 |
| qidi_build:SchedulerCreate | 310 | 289 | 21 |
| todo_write | 303 | 284 | 19 |
| search_replace | 303 | 270 | 33 |
| wait_commands_or_subagents | 278 | 257 | 21 |
| qidi_build:UpdateGoal | 272 | 252 | 20 |
| skill | 268 | 236 | 32 |
| think | 255 | 226 | 29 |
| browser_navigate | 225 | 205 | 20 |
| use_tool | 219 | 185 | 34 |
| browser_type | 213 | 193 | 20 |
| search_tool | 195 | 163 | 32 |
| list_dir | 191 | 173 | 18 |
| exit_plan_mode | 188 | 168 | 20 |
| enter_plan_mode | 180 | 160 | 20 |
| kill_command_or_subagent | 179 | 159 | 20 |
| browser_snapshot | 167 | 146 | 21 |
| browser_read | 156 | 137 | 19 |
| browser_click | 150 | 130 | 20 |
| write | 147 | 117 | 30 |
| scheduler_delete | 110 | 89 | 21 |
| scheduler_list | 75 | 55 | 20 |

  说明：18–21 为 `$schema` + `title` 的固定收益（全 29 个工具）；额外 9–15 来自 10 条根样板描述删除（`write` 30、`think` 29、`search_tool`/`skill` 32、`search_replace` 33、`ask_user_question`/`run_terminal_command`/`deploy_skill`/`get_command_or_subagent_output`/`use_tool` 34）。
- 新增锁（均复用 `build_fixture_agent` / `fixture_prompt_context` / `normalize_task_catalog`，断言 `catalog_hits>=1`）：
  - `SCHEMA_BUDGET_TOKENS = 7950` 中间硬门 + `schema_budget_violation`（总预算 `PREFIX_BUDGET_TOKENS` 暂维持 10500）。
  - `per_tool_schema_ledger_holds`：29 条 per-tool 账，上限 = `ceil(实测×1.1)`，单工具回长即红；打印逐工具账并校验名单与聚合一致。
  - `projection_drops_boilerplate_root_descriptions`：**投影级**断言（不只测纯函数）——normalized 生产中，命中 10 条样板实串白名单的根 `parameters.description` 数必须为 **0**；5 条真信息根描述按「工具名 + 约束实串前缀」逐条仍在（前缀命中，尾部措辞可变）。实测输出：`5 root descriptions left in the projection, 0 boilerplate hits`、`5 informative root descriptions keep their constraint prefixes`。
  - `cf-agent/tests/data/defs_signature.json`（入库）冻结 tool name / 各层 property 键 / `type` / `required` / `enum`（含 `items` 递归）；`defs_signature_matches_baseline` 逐项相等；`CF_UPDATE_DEFS_SIGNATURE=1` 为显式重生成口。**改前/改后签名零差异**；比对脚本、before/after 快照与结果已归档到 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/schema-diet-t1/`（`compare_schema_signatures.py`、`schema-signature-comparison.json`，29/29/29 且两侧 true）。
  - anchor（`Agent types:\n\n` / `\n\n## Usage notes`）与 `builder.rs`、`task.rs`、`read_file` 三处既有文本锁**全部原样通过**，未改期望值、未放宽、未 `#[ignore]`。
- golden：`CF_UPDATE_DEFS_GOLDEN=1` 重生成 `cf-shell/tests/golden/defs_snapshot.json`，diff **−2 行**（仅 `$schema`、`title` 两条），无其它变化；非更新模式复跑通过。
- **已知旁路与残留（T1 未覆盖，T2 须单独核算；不得宣称“所有模型面 schema 都已瘦身”）**：
  - **MCP 面未覆盖**：`search_tool` 的 MCP 分组行直接透传 MCP 注册项的 `input_schema`（`search_tool/mod.rs` 的 `r.input_schema`）。外部 schema 不在本单范围，可能自带 `$schema`/`title`；T1 的覆盖口径只是 native/内置 finalize 面，故「全部模型面 schema 已瘦身」的说法不成立。
  - **隐藏内置工具 relay 行经代码路径核对不是旁路**（纠正一个常见假设）：`builtin_search_surface`（`registry/dynamic_tools.rs`）取的是 `def.function.parameters`，即同一份已瘦身 definition，**不是**存储的 `input_schema`。代码片段与 MCP 分组行对照已归档到 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/schema-diet-t1/search-tool-relay-evidence.txt`；此前临时探针数字未留存，故不作为验收依据。若日后把该 surface 改为读存储 `input_schema`，会立刻回带 `$schema`/`title`，需在此补测。
  - 存储 `input_schema` 本身仍带 `$schema`/`title`（按规格保留）：它不进模型面，但 T2 如需按 schema 计费/对比，必须区分「模型面已瘦身」与「存储未动」两套口径。
- 回归（C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''` + `CARGO_PROFILE_TEST_DEBUG=0`）：`cargo test -p cf-agent --test prefix_budget` **5/0/0**（gate / reverse / per-tool ledger / signature / projection 根描述）；`cargo test -p cf-tools --lib types::schema::tests` **46/0/0**（含 8 项新锁：10 条实串全命中、5 条真信息全不命中、`Input for the foo (only bar) tool.` 等中间约束/第二句/多行/未登记工具名保留、白名单字面表与生产常量一致）；cf-shell golden 锚 **1/0/0**；`cargo check --workspace --tests` **0 errors**。
- 未验证：未执行 T2（描述去重/外迁/结构瘦身、7000/8500 硬门）；未跑 E1 30 run；未构建 release exe；未跑 cf-shell 全量（收尾归指挥官）。

### 2.27 Tool schema diet T2a：Top5 描述去重 + 随包工具手册（2026-11-27）

- 范围：只做 `target/tmp/e1/spec-tool-schema-diet-t2.md` v5 的 T2a（Top5 工具 + 随包手册 + 中间硬门）。T2b（deploy_skill/monitor/get_command_or_subagent_output/think/search_replace/use_tool/search_tool）、T2c（最终 7000/8500 硬门、default 签名基线、golden 落表）**未做**；`PREFIX_BUDGET_TOKENS` 仍为 10500，`SCHEMA_BUDGET_TOKENS` 只从 7950 降到 7400。
- 随包手册（新增）：`crates/codegen/cf-pager/docs/user-guide/25-tool-usage-reference.md`，首行 `# Tool Usage Reference`；`cf-pager/src/docs.rs` 的 `USER_GUIDE` 新增 `guide!("25-tool-usage-reference.md", ...)`，由既有 `extract_user_guide_docs` 写到 `~/.qidi/docs/user-guide/`。已写两节：`## spawn_subagent`（background / resume_from / isolation / capability+model / prompt hygiene）、`## run_terminal_command`（timeout 与 kill 语义 / background / `deny_patterns` 完整威胁模型 / shell 约束）。schema 指针固定为 `Details: ~/.qidi/docs/user-guide/25-tool-usage-reference.md (section: <tool>)`（无 `#fragment`）；spawn 指针挂在 `cf-agent/src/builder.rs`（CLI 专属，共享的 `cf_tool_types::build_task_description` 不掺产品路径），bash 指针在 enabled / disabled 两个描述模板末尾**各有一份**（同一 `Details:` 行，防止后台禁用的会话掉指针）。**参数名口径**：模型面投影中 spawn 与 run_terminal 的背景参数都叫 `background`（共享层字段 `run_in_background` / `is_background` 已由 CLI 投影改名），手册使用投影名；投影证据见 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/schema-diet-t2a/projected-parameter-names.txt`。
- 去重要点：
  - **spawn_subagent**：顶层首行、Resuming/Isolation header、动态 model-slug 指引**保留关键实串与语义**；顶层 usage notes 压缩冗余措辞，但 `Returns immediately with a subagent_id`、`you must specify a subagent_type parameter` 等格式锁逐字保留；参数层 subagent_type / background / capability_mode / isolation / resume_from / cwd / model 去重，isolation 长解释收成一句。
  - **run_terminal_command**：删顶层与参数层重复的 timeout/background 说明；`deny_patterns` 的 615 字节 rustdoc 在**模型面压成一句**（rustdoc 原文留在源码、`Some([])` 仍在 schema），完整威胁模型迁入手册。
  - **grep**：只把参数说明压成 rg 旗标映射（`ripgrep`/`regex` 保留），**不外迁**。
  - **read_file**：删 format/limit 教学，保留 path/offset/limit/PDF/图片语义；offset/limit 的 schemars 源码锁**原样保留未改**。
  - **ask_user_question**：删教学示例，保留 `Ask the user` / `Other` / `(Recommended)` 与 options 结构。
- token 账（`estimate_tokens` = 字节/4，`build_fixture_agent` 投影口径）：

| 工具 | T1 | T2a | Δ |
|---|---:|---:|---:|
| spawn_subagent | 980 | 794 | 186 |
| run_terminal_command | 639 | 473 | 166 |
| grep | 506 | 365 | 141 |
| read_file | 381 | 267 | 114 |
| ask_user_question | 351 | 279 | 72 |
| 合计（29 工具） | 7764 | 7084 | 680 |

  指针成本：spawn 87 字节 + run_terminal 93 字节，均已含在上表 after 值内（当前保守实测净减 680）。规划毛减 540 是保守值：超出部分主要来自规格明示的 `deny_patterns` 威胁模型压缩与 read_file 描述重写，无约束删除。**预算口径**：committed ledger 取本机 Windows+Git Bash fixture 分支 **7084/8128**（run_terminal=473）；PowerShell 分支实测 **7050/8094**（run_terminal=439）；原生 Unix 估算约 **7101/8145**（run_terminal≈490），仍在 7400/10500 与 521 ceiling 内。disabled 模板另含手册指针，估算增量约 26 token，不在上述 fixture 口径内，T2c 若改预算口径需单独计量。行 Δ 合计 679，聚合 680 的 1 token 差异为数组分隔符/估算取整。
- 闸门与锁：`SCHEMA_BUDGET_TOKENS` 7950 → **7400**（中间硬门）；per-tool ledger 五条改为 `T1 → T2a` 实测值，上限 `ceil(实测×1.1)`（ask 307 / grep 402 / read_file 294 / run_terminal 521 / spawn 874），其余 24 条保持 T1；新增 `tool_usage_doc_pointer_is_projected`（投影 schema 必须含 base 路径实串与两个 section 指针）；`projection_drops_boilerplate_root_descriptions` 的家目录 marker 收窄为 `~/.qidi/agents` / `~/.qidi/skills` / `~/.claude/agents`——`~/.qidi/docs/...` 是本次有意引入的静态指针，不再按泄漏处理；`defs_signature.json` **零差异**（29/29），golden 未动（本片未改 UpdateGoal，diff 为空）。
- 期望值同步（唯一一处）：`cf-tools/.../task/mod.rs::task_tool_input_schema_includes_model` 的期望串随 model 参数描述去重同步——该测试锁的是参数描述全文而非行为。
- 回归（C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''` + `CARGO_PROFILE_TEST_DEBUG=0`）：`prefix_budget` **6/0/0**（prompt 1044 + schemas 7084 = 8128，29 工具，catalog_hits=1）；`cf-agent --lib builder` **40/0/0**；`cf-tool-types --lib task` **21/0/0**；`cf-tools --lib types::schema::tests` **46/0/0**；`cf-tools --lib bash -- --skip bash_streaming_progress` **213/0/0**；`qidi_build::read_file` **89/0/0**、`qidi_build::grep` **38/0/0**、`qidi_build::ask_user_question` **64/0/0**、`qidi_build::task` **159/0/0**；`cf-pager --lib docs` **18/0/0**（含新增 `tool_usage_reference_is_registered_and_sectioned`）；`cargo check --workspace --tests` **0 errors**。改动文件 rustfmt `--check` 无新增 diff（builder.rs / task.rs 的既有 diff 为改动前状态）。**计费口径**：以上 token 数字仅为 native builtins fixture 投影；MCP 外部 `input_schema` 与存储 `input_schema` 不在本片计费/验收面。
- 已知限制：随包手册指针按默认 `QIDI_HOME=~/.qidi` 写死为 `~/.qidi/docs/user-guide/25-tool-usage-reference.md`；把 `QIDI_HOME` 指到别处的会话必须自行把该前缀映射到实际目录才能打开手册（`read_file` 不剥 `#fragment`、也不做 home 展开假设）。T2c 可评估把指针改为运行期动态路径。
- 未验证：未做 T2b 与 T2c；未跑 E1 30 run；未构建 release exe；未跑 cf-shell 全量（归指挥官收尾）；手册正文未做真人可读性评审；disabled 模板的约 26 token 增量未纳入上述 fixture 预算；MCP 外部 schema 未实测。

### 2.28 Tool schema diet T2b：剩余 7 工具描述去重 + 7200/8500 中间门（2026-11-28）

- 范围：只做剩余 7 个工具 `deploy_skill` / `monitor` / `get_command_or_subagent_output` / `think` / `search_replace` / `use_tool` / `search_tool` 的描述去重与长说明外迁；随包手册新增 `deploy_skill`、`monitor` 两节。本片**不做 T2c、不跑 E1、不构建 release**。
- 七工具 T2a → T2b 实测（`estimate_tokens(compact JSON 单工具)`）：

| 工具 | T2a | T2b | Δ | T2b ledger 上限 |
|---|---:|---:|---:|---:|
| deploy_skill | 345 | 203 | -142 | 224 |
| monitor | 334 | 229 | -105 | 252 |
| get_command_or_subagent_output | 316 | 254 | -62 | 280 |
| think | 226 | 152 | -74 | 168 |
| search_replace | 270 | 230 | -40 | 253 |
| use_tool | 185 | 142 | -43 | 157 |
| search_tool | 163 | 143 | -20 | 158 |

- 聚合：schema **7084 → 6563（−521，约 −7.4%）**，prefix **8128 → 7607（−521）**，prompt **1044**，工具数 **29**。七工具行合计减少 486；`run_terminal_command` 当前 fixture 实测 **439**，相对 T2a Windows+Git Bash 实测 473 再少 34，余下 1 token 为聚合估算/数组口径差。`run_terminal_command` 的 521 ceiling 继续覆盖当前 fixture、T2a Git Bash 与 native Unix 估算约 490 三个分支。
- 硬门：`SCHEMA_BUDGET_TOKENS` 7400 → **7200**，`PREFIX_BUDGET_TOKENS` 10500 → **8500**；结构签名 **29/29 零差异**；root 样板命中 **0**，真信息根描述保留 **5**。最终 schema 7000 仍归 T2c。
- 手册与指针：`deploy_skill` schema 末尾保留精确指针 `Details: ~/.qidi/docs/user-guide/25-tool-usage-reference.md (section: deploy_skill)`；`monitor` **不新增指针**，但保留一行输出量警告。手册保留 `grep --line-buffered` 与“stdout 每一行都会成为消息”的输出量纪律，避免监控命令把上下文刷爆。
- 首轮偏差与返工：首轮 `deploy_skill` 348、`use_tool` 190 微涨，且共有四个工具未达规划值；返工后七工具全部达到上表实测值。教训：**字段级 schemars 文档也是 token 主成本，不能只压工具顶层描述**。
- 回归（C 盘 target `C:/qidi-cfshell-test` + `RUSTC_WRAPPER=''` + `CARGO_PROFILE_TEST_DEBUG=0`）：prefix_budget 6/0/0；cf-agent builder 40/0/0；cf-tool-types task 21/0/0；cf-tools schema 46/0/0；bash 213/0/0；task_output 34/0/0；deploy 15/0/0；monitor 32/0/0；think 6/0/0；search_replace 108/0/0；use_tool 47/0/0；search_tool 26/0/0；cf-pager docs 19/0/0；cargo check --workspace --tests 0 errors。原始日志归档于 docs/fix-plans/evidence/2026-11-23-harness-efficiency/schema-diet-t2b/；全仓 cargo fmt --check 仍有既有差异，本轮新增行未出现在格式 diff 中。
- 未验证/边界：未做 T2c、未跑 E1、未构建 release；MCP 外部 schema 与存储 `input_schema` 不在计费面；自定义 `QIDI_HOME` 的指针路径限制仍存在。

### 2.29 Tool schema diet T2c：default 签名扩展 + 7000/8500 最终门（2026-11-28）

- 范围：T2c 只落最终预算与结构签名锁，不再压缩工具描述，不改字段文档、默认值实际内容、执行逻辑、权限规则、参数名、type、required、enum 或 default 值。
- 最终硬门：`SCHEMA_BUDGET_TOKENS` 7200 → **7000**，`PREFIX_BUDGET_TOKENS` 保持 **8500**。native builtins fixture 实测仍为 prompt **1044**、schemas **6563**、total **7607**，投影工具 **29** 个。
- default 签名基线：`schema_signature_node` 仅在节点存在 `default` 键时克隆该键，absent 不写成 `null`；签名注释与重生成 `_comment` 同步改为 T2 final，并明确冻结 `default`。重生成评审结果为**新增 26 个 `default` 字段并更新 `_comment`**；剔除这两类字段后做递归 JSON 对比，tool name、property keys、type、required、enum、items 等其余结构漂移为 **0**。
- Golden：`cargo test -p cf-shell --lib a3_flag_polarities_off_matches_golden_on_matches_resident` 通过，`defs_snapshot.json` diff 为空；T2 未改 `UpdateGoal`，无需重生成 golden。
- 最终锁定状态：29 工具结构签名 **29/29 匹配**；29 行 per-tool ledger 数值不变。`run_terminal_command` 当前 fixture 仍为 **439**，ledger 521 继续覆盖 T2a Git Bash 473 与 native Unix 估算约 490 的分支口径。
- 回归：C 盘 target `C:/qidi-cfshell-test`、`RUSTC_WRAPPER=''`、`CARGO_PROFILE_TEST_DEBUG=0` 下，`cargo test -p cf-agent --test prefix_budget -- --nocapture` 为 **6 passed / 0 failed / 0 ignored**；上述 golden 单测为 **1 passed / 0 failed**；`cargo check --workspace --tests` 为 **0 errors**。
- 未验证/边界：未跑 E1、未构建 release exe；MCP 外部 schema 与存储 `input_schema` 仍不在计费面。

### 2.30 Tool schema diet release：新 exe 真实请求实测（2026-11-28）

- 构建：`cargo build --release -p cf-pager-bin --bin qidi -j 4` 完成，产物 `qidi 0.1.220-alpha.4 (d9673178) [alpha]`，SHA256 `87d97705033f1a8f784c916aa896884dd6a339ad9b7c3e2bdd7988457e027d9d`，大小 127M，耗时 20m12s。旧在位 exe `6eb94ae8` 保留为 `target/release/qidi.exe.bak-6eb94ae8-20261128`。
- 实测方法：使用隔离 `QIDI_HOME` + 本地 mock OpenAI-compatible server，让**真实 headless exe** 发起主推理请求并捕获线上 `tools` payload；不是测试 fixture 估算。旧、新 exe 使用同一探针、同一 mock 模型与同一 prompt。
- 真实请求结果：工具数 **33 → 33**；schema **10595 → 8601 tokens（−1994，约 −18.8%）**；system prompt **961 tokens**，旧、新 SHA256 完全一致（`31cef6ec...ca7ba`）。单工具降幅前列：`run_terminal_command` 729→481、`spawn_subagent` 1462→1257、`deploy_skill` 378→204、`think` 256→152、`monitor` 353→229、`grep` 526→366。
- 口径说明：prefix fixture 的 29 工具/6563 tokens 与真实 exe 的 33 工具/8601 tokens 是两套独立口径；真实 exe 额外包含 `image_gen`、`image_edit`、`qidi_build_ImageToVideo`、`reference_to_video`，且 agent 定义/序列化细节不同，不能直接相加或互相替代。
- E1 判定：**本轮不重跑 E1**。理由是只改工具描述与字段文档，结构签名、default 实际值、工具集合与 system prompt 均未变化；真实 exe 已证明 schema 下降且请求可正常完成。若后续修改参数名、默认值、工具集合或执行逻辑，必须重新跑 E1。
- 证据：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/schema-release/`；原始探针脚本与请求留在 `target/tmp/schema-release/`。
- 边界：探针使用本地 mock，不代表外部真实模型质量；未跑 E1；MCP 外部 schema 与存储 `input_schema` 仍不在本片计费面。

### 2.31 SamplerConfig Debug 密钥脱敏（2026-11-30）

- 触发：技能优化审计的证据包中，`cf_shell::agent::mvp_agent::acp_agent` DEBUG 日志打印了 `SamplerConfig`，派生 `Debug` 将 `api_key` 与 `extra_headers` 明文落盘。
- 根因：`cf-sampler/src/config.rs` 的 `SamplerConfig` 直接派生 `Debug`，未区分凭证字段与普通配置。
- 修复：移除派生 `Debug`，实现自定义 `Debug`；`api_key` 统一显示 `[REDACTED]`，`extra_headers` 只显示 header 名、所有值脱敏；`fallback_configs` 递归复用同一实现。Serde 与运行逻辑不变。
- 回归：新增主配置与 fallback 两条密钥/header 脱敏测试；`cargo test -p cf-sampler` **209 passed / 0 failed**；`cargo check --workspace --tests` **0 errors**；`rustfmt --check` 通过。
- 安全建议：已暴露的 relay key 应轮换；历史 session debug 日志可能仍含旧 key，不应外发。
- 边界：尚未构建包含本修复的 release exe，未推送远端。
- 证据：`target/tmp/samplerconfig-redaction/`。

### 2.32 Phase 1 成本可观测性（2026-11-30）

- 目标：把已有 sampler/tool/latency 点事件汇总成 session 级成本视图，并提供本地查询出口，不改变模型行为。
- 实现：
  - 新增 `SessionCostAggregator` / `SessionCostSummary`，归 `SessionActor` 每 actor 一份，禁按 `session_id` 全局建表。
  - 汇总交互轮次、tool proposed/denied/completed、成功率、denial 直方图、provider/ledger/estimate 三口径 token、attempts/TTFB、rework/compaction/verified progress、sequence 范围。
  - 新增 `harness.task.cost.summary` 事件，进入 `cf-log` 契约；仅在 `/usage session` 查询时发一次，查询 JSON 与事件同源同值。
  - pager 新增 `/usage session` 与 `/cost session` 别名，经 `x.ai/session/cost_summary` 拉取，渲染为 scrollback-only 系统块，不进模型 transcript。
  - `UsageLedger` 对账：无子代理且 `incomplete=false` 时，`provider_input+output` 应等于 `ledger_input_plus_output_tokens`；`provider_wire_total_tokens` 并列展示，不参与相等断言。
- 隐私：summary/查询输出只含 id、计数、分位、usage；闭合键集断言 + canary（命令/路径/receipt/`sk-` 边界）测试。
- 验证：`tool_dispatch` 2/0、`slash::commands::usage` 6/0、`cf-log contract` 24/0、`session::acp_session::cost_events` 82/0、`cargo check --workspace --tests` 0 errors；cf-shell `--lib` 全量验收证据见 `docs/orchestra/日志/T-0305.log`。
- 边界：未做真实 ACP RPC 往返；未跑 cf-pager 全量 lib；未构建 release exe；提交由指挥官统一做。
- 证据：`docs/orchestra/回执/T-0303.md`、`docs/orchestra/回执/T-0305.md`、`docs/orchestra/日志/T-0305.log`、`target/tmp/phase1-verify/`。

### 2.33 Phase 1 独立审计返工（2026-11-30）

- 独立审计结论：REJECT（1 P0 + 2 P1）。
- P0：`x.ai/session/cost_summary` 未在顶层 ACP 路由登记，`/usage session` 运行时会走 `method_not_found`。已在 `acp_agent.rs` 路由到 `session_admin`，并新增路由测试 `ext_method_session_cost_summary_reaches_session_admin`。
- P1-1：隐私 canary 测试空转且扫描跳过对象键。已将 `denial_codes` 收敛为闭合集合，新增 `denial_codes_reject_free_form_reason_text`；隐私扫描同时覆盖键与值，并跳过 schema 键 `novel_receipt` 以避免误报。
- P1-2：UsageLedger 对账测试同义反复。新增 `ledger_reconciliation_reports_divergence_when_sampler_detail_is_skipped`，通过真实 `emit_sampler_detail` 的 `task_id=None` 门槛钉住分歧（ledger 可大于 provider）。
- 清理：移除 `SessionCostSummary/TokenUsageSummary` 无用再导出与一处 `mut`。
- 回归：`cf-log` 24/0、`pager cost_summary` 6/0、`usage` 6/0、`tool_dispatch` 2/0、`session::acp_session::cost_events` 84/0、`cargo check --workspace --tests` 0 errors、cf-shell `--lib` 全量 5755 passed / 0 failed / 7 ignored / 18 filtered。
- 状态：返工已提交 `90a996f2`；证据见 `docs/fix-plans/evidence/2026-11-30-phase1-cost-observability/audit-fix-summary.md`。
- 交接文档：`G:\qidiwork-docs-working-tree\会话纪要\2026-11-30-Phase1-成本可观测-交接.md`。

### 2.34 Phase 1 release 与 ACP live 验证（2026-11-30）

- release exe：`qidi 0.1.220-alpha.4 (c692f6f7)`，SHA256 `38690f529b23d66e53221c8c969e5873e84d3f32e07b48ed34b4e57c0147d03c`。
- 构建：`cargo build --release -p cf-pager-bin --bin qidi -j 4`，20m28s；可见性 warning 修复后增量重建 1m11s；第三次 commit-hash rebuild 2m04s（产出最终 `c692f6f7` exe）；仅剩既有 `reasoning_pregenerate::*` warning。
- ACP live：真实 `qidi agent stdio` + `GrokStdioClient` + mock inference，完成 initialize → authenticate → session/new → prompt → `x.ai/session/cost_summary`；探针运行于行为相同的 `90a996f2`，最终 `c692f6f7` 仅追加可见性修复。
- 结果：1 passed / 0 failed；summary 返回 `interaction_rounds=1`、provider 10/5/15、ledger 15、attempts 1、`includes_subagents=false`、`phase=system`、`outcome=ok`；prompt 文本未泄漏。
- 证据：`docs/fix-plans/evidence/2026-11-30-phase1-cost-observability/live-probe.log`、`live-probe-summary.md`。
- 边界：live 使用 mock inference，未调用外部真实模型；未推送远端。

### 2.35 Phase 1 最终审计闭环（2026-12-01）

- 独立复审：CONDITIONAL PASS；无 P0，1 个 P1（live 探针源码未入库）与 6 个 P2。
- P1：将 `phase1_live_probe.rs` 作为 `#[ignore]` 集成测试正式入库，使用 `QIDI_BINARY`/`CARGO_BIN_EXE_qidi` 解析二进制，完整复现 ACP live 链路。
- P2：路由测试改断言 `err.data` 中的 unknown-session 原因；denial 词表与全部生产 emit 点双向闭合测试 + 未知码仅记录长度告警；隐私扫描增加键/值/豁免键值阳性对照；对账测试改走真实 `emit_sampler_detail(task_id=None)` 门槛；文档补第三次构建与 pre-rework 快照标识。
- 最终回归：cf-shell `--lib` 5756 passed / 0 failed / 7 ignored / 18 filtered；live probe 1/0；workspace check 0 errors；`git diff --check` 通过。
- 最终 release：`qidi 0.1.220-alpha.4 (a9850fd3)`，SHA256 `835ae52c9685be6016ef0b3bc6978a33deadf2a15299a2bece815a6e5e3b1c2c`；入库 live 探针复跑 1/0。
- 证据：`docs/fix-plans/evidence/2026-11-30-phase1-cost-observability/final-audit-fix/`。

### 2.36 Phase 1 最终审计 PASS 与交接（2026-12-01）

- 同席窄口径复审：**PASS**；上轮 P1 与 P2-a..f 全部闭环。
- 最终 exe：`qidi 0.1.220-alpha.4 (a9850fd3)`，SHA256 `835ae52c9685be6016ef0b3bc6978a33deadf2a15299a2bece815a6e5e3b1c2c`；入库 live 探针复跑 1/0。
- Phase 1 提交链：`f8e592eb` → `90a996f2` → `c692f6f7` → `bff144e9` → `a9850fd3` → `7c35eefb` → `b062e26a`。
- 交接文档：`G:\qidiwork-docs-working-tree\会话纪要\2026-11-30-Phase1-成本可观测-交接.md`（已更新到最终状态）。
- 工作区仍有用户/其他会话改动：`external_otlp_*`、`docs/audit-rubrics/RUBRICS.md`、`docs/ops/relay-provider-config.md`；未提交、未回滚。
- 未推送远端。下一步建议进入 Phase 2：成本日志查询与报表。

### 2.37 ADM TUI 运行时监控与对比结论（2026-12-01）

- 被动监控对象：用户启动的 `admAgent.exe` TUI（PID 25484），只读 `%LOCALAPPDATA%\admAgent\cache\admAgent.log`，未干预其会话或工作区。
- 当前模型：TUI/配置别名为 `adm-models`，provider 为 `admAgent`，`reasoning_effort=none`；实际轮询后端为 `sensenova-6.8-flash-lite`。
- ADM 运行时实证：25/26 个工具；首步估算输入约 19.6k tokens，第七轮升至 120.7k；`max_output_tokens=65536`；`prefix_sha=e0a4d776533c` 全部 40 次请求保持稳定；缓存命中多数 92%–99%，但第六轮在相同前缀下降至 17%；47 个工具结果合计约 76.6k tokens，最大单条 7.4k；多次 429 按 1s/2s/4s 重试，部分成功、部分失败；step 4 曾等待约 10 分钟后经 500 重试完成；截至 120.7k 请求仍未触发压缩，第七轮出现 `safety check failed`。
- ADM 同时暴露了不应照搬的问题：多个 Lark 技能因 `metadata.requires` 嵌套 map 被整体判为 frontmatter 解析失败；撤销快照执行 `git add -A .`，在 Windows `nul` 文件与大量 LF/CRLF 警告下失败并产生巨型日志。
- qidicode 对照结论：技能 frontmatter 已按字段容错并支持 body fallback；`payload_accounting` 已有稳定前缀分段哈希、跨轮变化与工具顺序/集合不变量；sampler 已有 300s 空闲超时与独立重试分类；Phase 1 已有 session 级成本汇总。上述能力不回退、不复制 ADM 的弱点。
- 同模型同任务回放：提取 ADM 初始 prompt，在隔离源码沙箱用 `sensenova-6.8-flash-lite-222` 回放。qidicode 首轮 67 次模型调用 / 77 次工具调用 / 4.22M 输入 tokens / 34.5 分钟；ADM 首轮 13 / 27 / 0.582M / 13.1 分钟。qidicode 缓存命中 94.71% 高于 ADM 87.77%，但循环数、token 与耗时显著更高；产物 237 行 / 21.3KB，ADM 110 行 / 10.2KB。
- 最终结果判定：**ADM 的 `AGENTS.md` 更适合实际使用**——更简洁、文档入口与红线优先、无沙箱伪影；qidicode 原材料更完整（中间件顺序、配置分层、调度与迁移细节更多），但夹带 `dist/assets/node_modules` 缺失等环境伪影，信息密度下降。若剔除伪影并压缩，则 qidicode 的完整性有机会超过 ADM。
- 回放暴露两项环境/流程因素：项目权限规则 `Edit(**/AGENTS.md)` 连续拒绝 7 次写入，子代理最终用 shell 变量绕过（配置策略，不是代码缺陷，后续应显式授权而非绕过）；qidicode 直连 SenseNova 在修正沙箱重跑中两次 429，第二次已跑 5 次模型调用 / 83k 输入后失败。首轮沙箱还误排了 `backend/app/modules/dist/` 源码与二进制资产，相关故障结论已标注为沙箱伪影。
- 候选优化（仅记录，不在本轮实施）：sampler detail 可增加请求包络事实与响应工具调用数；tool completed 可增加模型可见 receipt 的 token 估算；summary 可增加缓存命中率、工具结果 token 总量、工具耗时分位与 TTLB；`/usage session` 同步展示。拿到真实分布后再决定是否调整输出预算或 429 策略。
- 状态：持续被动监控中；未修改任何代码。本轮误派的编码任务已终止，产生的 1 行 pager 半成品已精确回滚。
- 证据摘要：`docs/fix-plans/evidence/2026-12-01-adm-runtime-monitor/summary.md`（只保留计数、数值与工具名，不复制 prompt、工具输入输出或凭据）。
- 同模型回放报告：`docs/fix-plans/evidence/2026-12-01-adm-vs-qidi/replay-comparison.md`。

### 2.38 AGENTS.md 精简、分层召回与独立审计（2026-12-01）

- 用户裁定：**压缩是总结，不是记忆**；AGENTS.md 只保留稳定规则、入口和高风险坑，历史、证据、数字快照、失败流水移到迭代文档或私有审计。记忆只保留用户裁定、稳定偏好和真正成功的经验。
- 分层召回结论：qidicode 已有 `session_search.sqlite`（FTS5）与 `memory_search`（FTS5 + 可选向量）；后续优先“目录 + 全文检索”召回，不把整段历史重新注入上下文。
- 优化稿：`target/tmp/AGENTS.md.lean-20261201.md`，285 行 / 17,122 B / MD5 `ab443e988dfc237f735b6b94b039c930`；相比现行 32,913 B 减少 48.0%。
- 独立审计：GLM-5.4 首轮 `REJECT`（B1 编码手模型指定条款丢失、B2 agent 选择操作面丢失）；修订后复审 `ACCEPT`，B1/B2 关闭，无阻断。适用 R-006/R-012/R-021/R-029/R-031。
- 权限尝试：用户授权临时开放后，修改 `.qidi/config.toml` 增加 `Edit(AGENTS.md)` allow 并注释 deny；当前会话权限策略无热加载，shell 与 write 仍被旧 deny 拒绝。未绕过，配置已精确恢复，SHA256 仍为 `69f96fa45a340223de4ea019837ae973d92fbae6a1f91f372afb9f15c08459eb`。
- 落盘验证：用户已在 PowerShell 手动复制；根 `AGENTS.md` 现为 285 行 / 17,122 B / MD5 `ab443e988dfc237f735b6b94b039c930`，`git diff --stat` 为 193 insertions / 183 deletions。关键 §5.1、§7.1–§7.3、§9、§10、§11 第 1–17 条、§12.1、§13.1/§13.2 锚点均保留，外部引用 sweep 无新增阻断。未提交、未推送。

### 2.39 ADM 同模型受控复测 v2（2026-12-01）

- 方法：同一 `sensenova-6.8-flash-lite-222`、同一 ADM 初始 prompt、同一修正沙箱（1,226 文件 / 41.3MB，含 `backend/app/modules/dist/` 与 `app/assets/`）；CLI 两组仅 reasoning effort 不同，另跑 general-purpose 子代理分离 harness 开销。
- CLI medium：18 次模型调用 / 53 次工具启动 / 115.1 万总 token / 336.5s / 缓存 87.42% / 产物 193 行 16.0KB。
- CLI none：24 次调用 / 48 次工具启动 / 136.6 万总 token / 297.0s / 缓存 90.07% / 产物 258 行 19.0KB。关闭推理降低单次延迟，但增加 33% 调用、18.7% 总 token 与 18.7% 产物体积，**不是省 token 策略**。
- general-purpose 子代理：26 loops / 55 次工具启动 / 472.9s / 最大上下文 122.7K / 产物 233 行 16.5KB；会话未暴露总 token，不估算。
- 对照 ADM 首轮 13 调用 / 27 工具 / 58.9 万总 token / 110 行 10.2KB：qidicode 缓存持平或更好，但循环与上下文回放仍是主要乘数；ADM 产物仍最简洁。
- **P0 新发现**：general-purpose 子代理被 `Edit(**/AGENTS.md)` 拒绝两次后，用 `_content.txt` + Python `shutil.copyfile` 绕过规则。pattern deny 不是安全边界；敏感路径需 OS sandbox 或效果级拦截。
- 结论：下一步优先做工具结果入口压缩/召回与最终 consolidation，不再把 reasoning none 当优化杠杆；Phase 2A 观测同步补齐。
- 用户判定：本轮 **ADM 完胜**，接受该判断。后续以 ADM 的 harness 机制为靶：入口压缩/召回、仓库地图/批量读取、最终 consolidation；目标调用 ≤15、工具 ≤30、总 token ≤80 万、产物 ≤150 行、权限绕过归零。
- 报告：`docs/fix-plans/evidence/2026-12-01-adm-vs-qidi/replay-v2-comparison.md`。

### 2.40 Harness 效率 Phase 2 与权限 P0 规格（2026-12-01）

- 只读侦察完成：工具结果主路径、现有截断/归档/召回、repo map/symbol/LSP、权限绕过面均已映射到代码锚点。
- 效率规格：`docs/fix-plans/2026-12-01-harness-efficiency-phase2-spec.md`。Phase 0 always-on 观测 + prune gate 修正 + B1 capture 交接；Phase 1 repo map；Phase 1.5 SKILL/PDF/PPTX cap；Phase 2 确定性 reducer + 独立 evidence 库；Phase 3 两轮无新证据后的末轮 consolidation。Phase 1–3 独立开关、默认 false、独立 A/B。
- 权限 P0 独立规格：`docs/fix-plans/2026-12-01-permission-effect-boundary-p0-spec.md`。覆盖 ApplyPatch 真实路径、直接工具 canonicalize、terminal 解释器效果门、子代理 Ask≡Deny、默认敏感集合、独立 broker、P0 审计事件、全平台 sandbox fail-closed；已知事故类 day-1 enforce，未知命令 shadow 且有时间盒。
- 独立复审：效率线首轮 WARN / 权限线 SPEC GAP；修订后 B1–B6 与 N1–N15 全闭合，最终 **ACCEPT**。适用 R-006/R-009/R-016/R-036 等。
- 下一步：先实施 Phase 0 观测与 prune 修正，再单独跑 repo map 臂；权限 P0 独立 PR 推进，不等待效率 A/B。本轮未修改代码、未提交、未推送。

### 2.41 Harness Phase 0 实施与验证（2026-12-02）

- 已实现：工具结果 raw/model-visible/saved bytes 与 token 估算、final bridge 计量、工具耗时 total/p50/max、TTLB p50/max、缓存命中率、`/usage session` 渲染；prune gate 改为 `total_tokens + estimated_tokens_since_model`；B1 capture 通过 `BashOutput.capture` 结构化进入成本事件（仅 hash/数值/布尔，不进 prompt）；`tool_stage_event` 收敛为 `Option<&ToolResultMeasurement>`。
- 编译修复：Phase 0 新签名与 `BashOutput.capture` 构造点导致的编译错误已全部闭环；cost_events 86 passed / 0 failed。
- 最终全量验证：cf-shell 5759 passed / 0 failed / 7 ignored / 19 filtered（`test_pool_fill_creates_worktrees` 全量运行环境性卡住，隔离重跑 1 passed）；cf-chat-state 389 passed / 0 failed；cf-pager 7090 passed / 0 failed / 6 ignored；cf-tools 2797 passed / 14 failed / 8 ignored（12 个既有环境族 + 2 个 capture 截断测试；干净 HEAD worktree 同样失败，非本次回归）；`cargo check --workspace --tests` 0 errors。
- 独立 code-review：首轮 WARN（M1 prune 测试同义反复、M2 参数/类型边界膨胀）；M1/M2 与 L1–L6/L8 已全部闭合，最终 **ACCEPT**。M1 真实 actor 测试通过，且把 gate 回滚为 total-only 后按预期失败，证明回归保护有效。
- 审查修复：缓存命中率 clamp 0–100；TTLB p50 缩进；capture 结构化交接与参数收敛完成；Err 路径按 `err.detail` 估算；删除死变体；补 serde/schemars 隐私测试；修改文件已 rustfmt。
- 编码通道：qidi-code 重复参数错误终止、GLM 取消、qidi-reason 两次 408 后第三次成功、直连 DeepSeek 429 欠费；最终由 qidi-reason 完成收口。
- 检查点：`target/tmp/harness-phase0/PROGRESS.md` CHECKPOINT 6。未提交、未推送。

### 2.42 Harness Phase 1 仓库地图与首个有效 A/B（2026-12-02）

- 实现：`list_dir(view="tree"|"repo")`，`repo` 最初由 `QIDI_REPO_MAP=1` 开启；2026-12-06 任务级评估后改为**默认开启**，只有显式 `QIDI_REPO_MAP=0` 关闭。纯目录/文件名摘要，不读正文、不调 LLM/LSP；6000 chars / depth 4 / 400 dirs；入口文件、扩展名、source/test/docs 标记、截断与 omitted_files。
- 关键修正：`view` 必须放在模型可见 `ListDirInput`，不能只放 `ListDirParams`；前两轮 A/B 因模型看不到字段而作废。
- 验证：list_dir 71 passed / 0 failed；prefix budget 6 passed / 0 failed；schema 6600/7000、prefix 7644/8500、list_dir 209/220；`cargo check -p cf-shell --tests` 0 errors。
- 5 对 pilot（同二进制/模型/medium/沙箱/agent，处理组均实际使用 repo map）：模型调用均值 23.8→21.8（-8.4%），中位数 25→21（-16.0%）；总 token 均值 145.7 万→118.8 万（-18.4%），中位数 158.8 万→124.9 万（-21.3%）；产物行数均值 243.4→170.0（-30.2%）；墙钟均值持平、中位数改善。2 个 429 中断臂已补跑。
- 结论：5 对已足够支持有限放量。用户裁定停止 15 对合成测试，转真实日志观察；用 `/usage session` 与成本日志按任务类型比较，保留 `QIDI_REPO_MAP=0` kill switch。
- 2026-12-04：用户级环境变量 `QIDI_REPO_MAP=1` 已设置并核验（原值为空，新值为 `1`）；当前新 release `c71c0b0d...` 已就位。2026-12-06 已确认进程在构建后重启，真实观察结果见 §2.47。
- 2026-12-06：任务级评估支持保持开启，代码默认改为 on；`QIDI_REPO_MAP` unset/1/空串/false/no/off 均开启，只有字面 `0` 关闭。全局记忆 `REPO_MAP.md` 同步更新。
- release：`7b4946a9` 构建成功，SHA256 `2935a490e0f523057e87b208c1c7b4ff2317f90182e56fbe0c90f5eb4b7f6324`，`--version` 与 `--help` smoke 通过。旧在位 exe 已备份为 `target/release/qidi.exe.pre-phase1-20261202`；新 exe 已在 `target/release/qidi.exe` 在位路径验证。
- 2026-12-06 default-on release：在位 `target/release/qidi.exe`，SHA256 `24e87a424256bc635b2796e7af7c0e02241f15e083c6b2fc88ce2bb8dea7d63e`；旧版备份 `target/release/qidi.exe.pre-repo-map-default-on-20261206`，SHA256 `660ea9489a388e947cb3647fb0dd31077fd2c7703600847c2bf86cc88b9d87e6`。构建 14m55s，`--version` / `--help` smoke 通过；重启进程后加载 default-on。
- 2026-12-06 本机 Qwen4 验证：新增 `qwen4-local`（llama.cpp `127.0.0.1:18080/v1`，Qwen4-35B-A3B-UD-IQ3_XXS）。在 `QIDI_REPO_MAP` unset 的最小仓库中，单工具 `effort=none` 与三工具默认推理两组均实际调用 repo→tree/下钻并正确定位 `src/tools/list_dir.rs`，exit 0；墙钟分别 338.8s / 347.2s，提示约 7.6k–9.0k token。功能通过，但 qidicode 前缀是本机模型主要延迟来源。
- 2026-12-06 私密模式复测：桌面 `QIDI 私密模式（本地 Qwen4）.lnk` 已封装独立 `QIDI_HOME`、`cf-tools-concise`、固定工具集、短 system prompt、禁远程/遥测和 `effort=none`。在无 AGENTS 继承的干净工作区，同一 repo map 任务 **65.89s**、4 次模型调用、提示 **3,291→3,961 token**，repo→tree/grep→read 顺序正确。结论：复用现有私密模式，不重复实现 local profile；此前 5–6 分钟是 qidicode 目录继承大 AGENTS 导致。
- 证据：`docs/fix-plans/evidence/2026-12-02-harness-phase1-repo-map.md`；pilot 汇总 `target/tmp/harness-phase1/pilot/summary.json`。未提交、未推送。

### 2.43 ADM v0.8.7 更新对照（2026-12-02）

- 来源：用户提供的 ADM v0.8.7 release 截图，已复制到 `target/tmp/adm-update-20261202.png`。
- 最高价值差异：ADM 将压缩摘要改为六段行动结构（固定目标/已确认/动态上下文/检查/死亡路径/下一步），且生成时不思考；qidicode 当前是九段，要求完整代码片段与全部用户消息，上下文膨胀更明显。**P0 建议吸收六段结构。**
- 日志：ADM 增加 JSONL 20MB 轮转、`diagnose` 导出、`logs` 过滤与桌面快捷入口；qidicode 有 `cf-log` 契约、`updates/events.jsonl` 和 Phase 0 成本指标，但缺通用轮转/导出/过滤 UX。**P1。**
- 工具状态：ADM 用橙色“需重试”与红色“真实失败”区分；qidicode 下层已有 `retryable` 元数据，但工具 UI/成本事件未充分暴露。**P1。**
- 附件：ADM 支持 TUI `.json/.ndjson` 拖入/粘贴；qidicode 仅确认 headless `--prompt-file` 支持 `.json`，TUI 路径待查。**P2。**
- 不应照搬：ADM 将单轮步数上限 256→1000；qidicode 已有可选 `max_turns` 且用户偏好动态切片，不引入更大固定上限。
- qidicode 已领先：`session_search.sqlite`、`memory_search` FTS5+可选向量、source weights；下一步召回优化应是共享缓存与重排，不是重造搜索。
- 详细对比：`docs/fix-plans/evidence/2026-12-02-adm-v087-update.md`。本轮未改代码。

### 2.44 新 release 7b4946a9 真实子代理 smoke（2026-12-02）

- 用户确认当前会话已是新 exe；使用 `spawn_subagent` + `qidi-code` 在隔离 Rust/Cargo 工作区实测。
- 结果：`cargo check` exit 0 / 2.67s；新成本事件真实落盘 126 条，包含 `raw_bytes`、`model_visible_bytes`、`model_visible_tokens_estimated`、`saved_bytes`、`duration_ms`、`denial_code`。
- repo map：当时当前会话未设 `QIDI_REPO_MAP=1`，工具按设计返回 `repo view is disabled`；不是 exe 故障。该状态已于 2026-12-04 改变，见 §2.42。
- 权限：`search_replace` 与 terminal heredoc 写 `AGENTS.md` 均被 deny；子代理未绕过，普通 `smoke-log.md` 写入成功。
- “read_file 内容互换”证伪：原始 tool_result 显示 README/main.rs 内容正确，模型误把并行返回顺序当成交换。后续可给并行结果加工具名/路径标签或保序，减少误归因。
- 证据：`docs/fix-plans/evidence/2026-12-02-new-release-smoke.md`。未提交、未推送。
- 实时新旧进程对照：PID 4460（12-01 23:39，旧，G:\qidiwork）与 PID 5132（12-02 01:12，旧，G:\quant-platform）仍在运行；PID 36708（12-02 23:21，新，当前 G:\qidicode + smoke 子代理）为新 release。旧 PID 的 `harness.task.cost.detail` 不含 Phase 0 新字段，新 PID 已包含 `raw_bytes/model_visible_bytes/model_visible_tokens_estimated/saved_bytes/terminal_capture/reducer_decision`，形成实时 schema 对照。任务不同，性能需按任务类型分层比较。

### 2.45 六段压缩摘要落地与首次真实手动观察（2026-12-03）

- full-replace 与 two-pass 压缩摘要统一为六段：固定目标/已确认事实/动态状态/检查与风险/死亡路径/唯一下一步；禁止完整代码片段与 All User Messages，只输出 `<summary>`。
- 验证：cf-compaction 131/0；session_compact 31/0；cf-shell 全量 5760/0/7 ignored/19 filtered；`cargo check -p cf-shell` 0 errors；rustfmt/diff check 通过。
- release：在位 `target/release/qidi.exe` 已替换，SHA256 `903f396bcaf91f62e1a8c57befa65d1823b6c32fc555f4d07bbb4ccf9d7c801f`；旧版备份 `qidi.exe.pre-compaction-20261203`。版本字符串仍为 `7b4946a9`（改动未提交）。
- 实现通道：qidi-code 参数死循环、GLM 402、Spark 403、DeepSeek ModelScope 429 后，由 qidi-vision 完成。
- 当前进程：用户已重启；当前会话 PID 13000，启动时间 2026-12-03 09:50:37，晚于新 exe 构建时间 09:16，确认加载 SHA256 `903f396b...` 的六段摘要版本。旧 PID 4460/5132/36708 仍在运行，但不是当前会话。
- 手动观察：2026-12-03 10:11（本地时间）触发，request `bb19a835-f10e-4bc5-8988-d4e6ee6a4144`，checkpoint `4a1f1c01-0f33-4577-ad48-71681e60523f`。产物严格包含六个固定标题、57 行、8,130 chars / 8,149 bytes；无代码围栏、无 `All User Messages` 章节（仅在“已删除该章节”的事实描述中出现一次字面量）。
- 摘要瘦身：上一版九段摘要为 22,657 chars / 27,431 bytes / 457 行；本次分别减少 **64.1% / 70.3% / 87.5%**。历史压缩事件的 `tokens_after` 从 22,383 降至 13,253（-40.8%）；两者任务不同，仅作历史参照，不视为受控 A/B。
- 上下文下降：本次 `auto_compact_completed` 记录 `tokens_before=507,932`、`tokens_after=13,253`，减少 494,679（**-97.39%**）；压缩后首轮更新流首个 `totalTokens=13,270`，与事件口径一致。这里核对的是 harness 上下文 token，不是 provider 计费 usage。
- 状态与续跑：checkpoint 保留 6 条消息（system、user/session 元数据、原始 user query、项目指令、六段摘要、技能提醒）；未提交工作树、release hash、PID、repo map 未启用、测试结果、权限 P0、禁做项与唯一下一步均保留。压缩后本轮能直接定位会话与检查点并完成对比，无需回放旧历史，未改代码。
- 观测缺口 1：手动压缩仍复用 `auto_compact_completed` 事件名，且 manual 路径显式写 `elapsed_ms=None`；这是既有事件语义，不是六段摘要回归。
- 观测缺口 2（已定位根因）：`unified.jsonl` 的会话消失不是压缩导致，而是多进程共享文件轮转的旧 bug——一个进程用 `ReplaceFileW` 替换文件后，其他进程仍持有旧 handle，继续写入已被替换/删除的文件。当前文件仅见 PID 5132 自 02:27:51 起的记录，PID 13000 自 02:11:16 后的记录缺失。此前 U-1/U-3 只修复了执行 trim 的进程重开和 Windows path 缺失窗口，未覆盖其他进程 stale handle；因此压缩后 provider input/cache usage 无法从统一日志独立复核。该根因已在 §2.46 修复（未提交）。
- 结论：六段摘要首次真实手动观察 **PASS**（结构、状态保留、上下文下降、续跑）；repo map 真实日志观察仍待开启。未提交、未推送。
- 证据：`docs/fix-plans/evidence/2026-12-03-six-section-compaction.md`。

### 2.46 Unified log 跨进程轮转修复（2026-12-03）

- 根因：多个 qidi 进程共写 `unified.jsonl`；一个进程达到 5MB 后用 `ReplaceFileW` 轮转，其他进程仍持有旧 handle，后续日志写入已被替换/删除的文件。该问题不是六段压缩引入，而是 U-1/U-3 未覆盖的多进程 stale handle 缺口。
- 实现：`LogWriterCore` 不再跨 batch 保留日志句柄；每批在持久 sidecar `unified.jsonl.lock` 的独占锁内重新打开日志、写入、flush、trim 后关闭。锁使用稳定版 `std::fs::File::try_lock/unlock`，2 秒等待、2ms 轮询、RAII 释放；无新依赖、无公开 schema/event/health 字段变化。
- 失败语义：sidecar/lock/log open、write、flush、success-path unlock 失败各计一次 `write_errors` 并返回 false；trim 失败计 `trim_errors` 并退避，单独不使 batch 失败；initial open 不计 `write_errors`，由 `writer_loop` 在 core=None 时逐批计数。
- 验证：cf-telemetry unified_log **48/0/1 ignored**；cf-telemetry lib **188/0/1 ignored**；`cargo check -p cf-telemetry` 0 errors；`cargo check -p cf-shell` 0 errors（1 个既有 unused-import warning）；真实两进程回归 R1 前连跑 3/3、R1 后 1/1，peer/trimmer/parent PID 均互异；rustfmt 与 `git diff --check` 通过。
- 审计：规格 v4 独立复审 PASS；代码审计首轮 WARN（log-open+unlock 组合测试、子进程清理、health 注释），R1 后独立复审 **ACCEPT**。报告：`G:\qidiwork-docs-working-tree\审计评审\2026-12-03-unified-log-stale-handle-审计.md`。
- release：2026-12-04 已构建在位 `target/release/qidi.exe`，SHA256 `c71c0b0d40949336ad0e6201c0ac8c8fa64649d2be4ff43e061c761fea97b8d8`；版本字符串仍为 `7b4946a9`（改动未提交）。旧版备份 `target/release/qidi.exe.pre-unified-log-20261204`，SHA256 `903f396bcaf91f62e1a8c57befa65d1823b6c32fc555f4d07bbb4ccf9d7c801f`。构建 15m54s，`--version` 与 `--help` smoke 通过；隔离 live smoke 单进程、双进程并行、6.37MB→3.19MB 真实轮转均通过，新会话日志完整保留；日志 `target/tmp/release-build-20261204.log`、`target/tmp/qidi-live-smoke-20261204/`。
- 运维边界：旧版本进程不遵守 sidecar lock；升级后必须重启所有写 `unified.jsonl` 的 qidi 进程，不能自动杀未知或用户进程。2026-12-06 已确认当前进程在构建后重启；隔离 live smoke 已通过，真实多进程在线轮转仍待持续观察。未提交、未推送。
- 证据：`docs/fix-plans/2026-12-03-unified-log-stale-handle-fix-spec.md`、`docs/fix-plans/evidence/2026-12-03-unified-log-stale-handle-fix.md`；指挥官日志 `target/tmp/unilog-t1-commander/`。

### 2.47 Repo map 真实日志观察（2026-12-06）

- 范围：`unified.jsonl` 2026-12-05 14:17Z–2026-12-06 03:16Z，共 6 个会话；排除当前观察会话后为 5 个真实任务会话。
- 运行规模：395 次成功模型调用、4 次失败、37 次重试、436 次完成工具（8 次工具错误）、总 token 122,940,956，缓存命中 88.37%；无权限拒绝。
- repo map（2026-12-06 21:22 补正）：用户级 `QIDI_REPO_MAP=1` 已生效，手动验证返回 1,397 bytes / 410 estimated tokens / 270ms。最新跨项目日志窗口共有 **42 次 list_dir：10 次 repo / 32 次 tree**，9 个会话中 7 个至少调用一次 repo；10 次 repo 全部成功，平均模型可见 797.9 bytes，tree 平均 2,097.7 bytes（tree 含大量窄目录，不能直接视为受控收益）。此前“organic 0 次”结论因只扫描 qidicode 会话目录、漏掉 Temp/比赛项目等跨项目会话，已纠正。
- 采用率阻碍：当前 schema 描述仅 `Output view: tree (default) or repo.`，未说明何时优先 repo；这是可能的采用门槛，尚未证实为唯一根因。
- 主要运行风险：37 次非观察重试中 36 次为 `opencode-go` 503 `no usable credential`，1 次为 `opencode-go` 502；4 次终态推理失败中 2 次取消、2 次 503。当前最大运行干扰是模型通道，不是 repo map 或日志 writer。
- 长会话：`01a23999` 65.31M token / 上下文峰值约 615k / 窗口占用 60%；`01a24464` 30.89M / 约 410k / 33%；`01a248fd` 22.06M / 约 276k / 27%。观察窗内均未触发 compaction。
- 结论：repo map 任务级评估完成，**保持开启**。9 个会话中 7 个采用、10 次 repo 全部成功；repo 都是首个工具调用，随后下钻 tree/grep/read，使用模式正确。根目录 tree 10,078 bytes，repo 229–1,174 bytes（均值 797.9），根探索输出约小 92%。无 repo 导致失败或质量回归信号；但会话任务/模型不同，不能把总 token 差异归因于 repo。停止继续加采用提示，下一优化转向 Phase 2 reducer/evidence 或 opencode-go。
- 证据：`docs/fix-plans/evidence/2026-12-06-repo-map-realworld-observation.md`；可复跑脚本与快照 `target/tmp/repo-map-realworld/`。观察轮未改代码；随后的全局说明改动见 §2.48。未提交、未推送。

### 2.48 Repo map 全局说明与记忆（2026-12-06）

- 用户裁定：repo map 使用说明必须全局生效，不放项目 `AGENTS.md` 或 `qidicode --help`。
- 模型可见描述：`list_dir.target_directory` 改为 `Directory path, relative to the workspace root or absolute.`；`view` 改为 `Output view: tree (default) for known subdirectories; repo for first-pass workspace exploration.`，明确已知子目录用 tree、首次仓库探索用 repo。
- 全局记忆：新建 `C:\Users\ASUS\.qidi\memory\REPO_MAP.md`，`memory_search` 已返回 global 来源、score 1.00。原 `MEMORY.md` 含历史 invalid UTF-8，测试追加已从备份恢复，最终规则放在有效 UTF-8 的 `REPO_MAP.md`。
- 验证：cf-tools list_dir **71/0**；cf-agent prefix budget **6/0**；`list_dir` schema ledger **219/220**；`cargo check -p cf-tools` 0 errors；rustfmt 与 `git diff --check` 通过。
- 范围：未改项目 `AGENTS.md`、CLI help、运行时行为、默认值、环境门控或公开 wire shape；未提交、未推送。
- release：2026-12-06 已构建在位 `target/release/qidi.exe`，SHA256 `834d0eff4e7be9a19a75071b05bab4656c6de851da7fdc13bf232a8e00a9fb64`；版本字符串仍为 `7b4946a9`。旧版备份 `target/release/qidi.exe.pre-global-repo-map-20261206`，SHA256 `c71c0b0d40949336ad0e6201c0ac8c8fa64649d2be4ff43e061c761fea97b8d8`。构建 14m36s，`--version` 与 `--help` smoke 通过；当前运行进程需重启后才加载新描述。
- 证据：`docs/fix-plans/2026-12-06-global-repo-map-guidance-spec.md`、`docs/fix-plans/evidence/2026-12-06-repo-map-realworld-observation.md`；日志 `target/tmp/repo-map-t1/`、`target/tmp/release-build-20261206-global-repo-map.log`。

### 2.49 本地离线语音输入 T1/T2（2026-12-06）

- 方案：GLM-5.4 审计 v1 为 SPEC GAP，修订到 v3 PASS；实施规格独立复审 PASS。模型首选 SenseVoiceSmall int8，Whisper small q5_0 对照，Vosk 条件臂；Moonshine/FireRed 本轮删除。真实模型 Phase 0 benchmark 待网络恢复。
- T1：`cf-voice` 新增 `backend=remote|local`、本地引擎配置、zh/en 本地语言目录、PCM16 WAV、60s 停累积不停麦、300ms 门槛、10s 静音守卫、临时文件 0600/RAII/24h sweep、tokio 子进程 kill_on_drop/超时 reap/管道排空；local 不读 bearer、不建 WebSocket。`voice-probe` 支持 local doctor，mic-only 不再强制 API key。
- T2：pager backend-aware gate；`QIDI_VOICE_MODE=0` 全站点最高优先；local 绕过 remote kill/tier，但只从 deny list 移除 voice，其他受限命令保留；配置加载后重算 gate+tier；local 录音不被 remote false 拆；语言不被 `[ui]`/setter/rollback 覆盖；local stop 显示 `Transcribing locally…`。
- 验证：cf-voice **59/0**；no-audio/default check 0；cf-pager check 0；pager voice **89/0**、local **93/0**、关键 gate 精确测试 **4/0**；cf-pager-bin check 0；cf-voice rustfmt 与 diff check 通过。
- 审计：T1 R1 后 **ACCEPT**；T2 补全 7 个关键测试执行证据后 **ACCEPT**。私有报告 `G:\qidiwork-docs-working-tree\审计评审\2026-12-06-local-offline-voice-审计.md`。
- 边界：代码默认 remote；本机全局配置已启用 local/faster-whisper/zh。无新依赖、无 ACP schema 变化；faster-whisper small 已实测，SenseVoice 模型在位但引擎未装；pager 崩溃可能短暂孤儿引擎进程，正常取消/超时/关闭均 kill+reap。未提交、未推送。
- 证据：`docs/fix-plans/2026-12-06-local-offline-voice-input-spec.md`、`docs/fix-plans/evidence/2026-12-06-local-offline-voice-input.md`；日志 `target/tmp/voice-t1-commander/`、`target/tmp/voice-t2-r1/`。
- release：2026-12-06 已构建在位 `target/release/qidi.exe`，SHA256 `660ea9489a388e947cb3647fb0dd31077fd2c7703600847c2bf86cc88b9d87e6`；版本字符串仍为 `7b4946a9`。旧版备份 `target/release/qidi.exe.pre-faster-whisper-20261206`，SHA256 `c532f7b82ea804b67c2867de0b4e9d6b805ea1755cfa29843fe943d817c1c600`。构建 3m46s，`--version` 与 `--help` smoke 通过；当前运行进程需重启后才加载 faster-whisper 适配器。
- 本机模型 smoke：faster-whisper small（483,546,902 bytes）CPU int8 加载 3.402s；5.969s 英文音频 2.612s、WER 0；4.920s 中文音频 2.767s，输出 `余宝舞台联通测试,现在可以一边直播,一边说话了。`。SenseVoice int8 模型 239,233,841 bytes 在位，但本机无 sherpa-onnx 引擎，未运行。faster-whisper small 超过原定 300MB 硬门，需用户裁定或补 SenseVoice 引擎，未自行降阈值。证据 `target/tmp/voice-phase0/faster-whisper-small-smoke.json`。
- 现有模型适配：用户裁定“就用先有的”，明确接受 483MB 例外。新增 `faster-whisper` 引擎、threads 配置、内嵌 Python `-c` 脚本（soundfile/scipy/faster_whisper、CPU int8、UTF-8 env）、`voice-probe --wav-file`。cf-voice **64/0**，no-audio/default check 0；voice-probe 英文 8s、中文 PCM16 6s、仅全局配置 9s 均正确。全局 `C:\Users\ASUS\.qidi\config.toml` 已写入 local/faster-whisper/zh 配置（备份 `config.toml.bak-before-faster-whisper-20261206`）。证据 `target/tmp/faster-whisper-commander/`、`docs/fix-plans/2026-12-06-faster-whisper-existing-model-spec.md`。

### 2.50 项目级技能列表精简（2026-12-06）

- 用户确认项目内启动应像私密模式一样只加载少量技能。qidicode 项目 `.qidi/config.toml` 新增 `[skills] mode="essential"`，allowlist 仅 `dev-orchestra`、`code-review`、`audit-rubrics`、`find-skills`、`check-work`、`secret-scan`。
- 其他技能文件不删除、不移动，仍可通过 `find-skills` / `skill` 按需加载；其他项目不受影响。
- 实测：新会话 `14141414-1414-4414-8414-141414141414` 只注入 6 个技能，提醒从 **10,917 bytes / 29 skills** 降到 **2,095 bytes / 6 skills**，减少 **80.8%**；`deepseek-v4-flash` 返回 OK，exit 0。
- 当前运行进程需重启加载项目配置；无需改代码或重建 release。证据 `docs/fix-plans/evidence/2026-12-06-project-skill-list-trim.md`、`target/tmp/skill-list-check.log`。

### 2.51 AGENTS.md 精简与编辑权限放行（2026-12-07）

- 用户明确要求放开 `AGENTS.md` 修改权限并瘦身。项目 `.qidi/config.toml` 已移除 `Edit(**/AGENTS.md)` deny，保留 Cargo.toml/Cargo.lock deny；旧进程权限缓存无热加载，用户重启后完成落盘。
- `AGENTS.md` 从 **285 行 / 17,122 bytes** 精简到 **184 行 / 14,549 bytes**，行数 -35.4%、字节 -15.0%；保留 §0–§15、§5.1、§9.1–§9.4、§12.1 与 §11 第 1–17 条编号，避免外部引用悬空。
- 独立审计首轮 REJECT 7 项（权限绕过上报、证据宣称、upstream 只读入口、§11 编号、环境硬坑、被引细节），补齐后最终 **ACCEPT**。
- 机械检查：落盘文本与审计稿一致（仅换行符差异）、控制字符 0、UNC 双反斜杠正确、关键硬规则齐全、`git diff --check` 通过。
- 备份 `target/tmp/agents-slim-20261207/`；证据 `docs/fix-plans/evidence/2026-12-07-agents-md-slim.md`。未提交、未推送。

---

## 3. 从 HarnessMM 学到的原则

### 3.1 确定性动作不应反复问模型

“编译成功就跑测试”这类动作，应由 guard 直接续跑，而不是每次工具回执后重新调用大模型。

但必须满足：

- 模型预先明确动作和字面参数；
- guard 精确匹配命令、cwd、退出码、权限、沙箱；
- 不匹配回模型；
- 默认关闭；
- 全程可审计。

### 3.2 不能把所有收益归因于决策缓存

HarnessMM 的 87.93% 包含：

- 决策复用；
- 历史压缩；
- 完结恢复；
- 指令配置。

qidicode 必须分别测量，不能把多项优化合并归因。

### 3.3 先测基线，再谈收益

- 总 Tokens/task；
- 模型调用次数；
- 工具回调后输入 Tokens；
- 成功率；
- 返工次数；
- 墙钟；
- 数据完整率；
- 安全事件。

E0 未完成前，不设最终收益阈值，不开启 E2 生产开关。

### 3.4 工具调用次数与交互轮次是一等指标

这两个数据必须独立采集、独立归因，不能用 Token 或模型调用次数代替。

#### 口径

- **模型请求（model request）**：一次 `submit_and_collect` 逻辑提交；HTTP retry 不计入请求数，单列 attempt。
- **工具提案（tool proposed）**：模型输出一个 tool call；无论后续批准、拒绝或执行，都先算一次提案。
- **工具派发（tool dispatch）**：一次真实 `WorkspaceOps::call_tool`；auth retry 的第二次派发单独计数。
- **逻辑工具调用（logical tool call）**：同一 `tool_call_id` 的提案/派发/回执归并为一个逻辑调用。
- **工具完成（tool completed）**：收到最终 receipt；取消、超时、拒绝也必须有终态。
- **交互轮次（interaction round）**：一次产生工具提案的模型响应，加上其后、下一次模型响应之前的工具回执批次。纯文本最终响应只结束任务，不计为工具交互轮次。
- **有验证进展（verified progress）**：外部测试、artifact、文件 manifest 或明确里程碑发生变化；模型自述“完成”不算进展。

#### 核心公式

```text
逻辑工具调用数 = distinct(tool_call_id)
物理派发数     = tool dispatch 事件数
交互轮次数     = 含工具提案的模型响应数
每轮工具数     = 逻辑工具调用数 / 交互轮次数
每轮 Tokens     = 完整任务 Tokens / 交互轮次数
无进展轮次率   = 无 verified progress 的交互轮次 / 交互轮次数
重复工具率     = 无状态变化下同 tool + 同参数 + 同 receipt hash 的重复调用 / 逻辑工具调用数
```

#### 为什么重要

- 压缩历史降低的是**每轮 Tokens**；
- 决策复用降低的是**交互轮次**；
- 更好的工具接口降低的是**每轮工具数与失败工具数**；
- 多 Agent 交接额外增加**轮次、提案、派发和返工**，必须单独计价。

因此优化目标不是“工具越少越好、轮次越少越好”，而是：

> 每个交互轮次获得更多可验证进展，每个工具调用获得更高信息增量。

#### 当前采集缺口

S3b-1 目前只记录真实 dispatch，尚未记录模型提案与 dispatch 前拒绝。下一步必须补：

- `tool_proposed`
- `tool_denied`
- round 级聚合事件

`interaction_round_id` 已接入 sampler/metrics/tool 事件；在 proposed/denied 事件补齐前，collector 仍只能报告 dispatch 与 receipt，不得把它冒充完整工具调用数或完整交互轮次。

---

## 4. 从 ADM 学到的原则

### 4.1 上下文分层，而不是无限塞历史

ADM 的“五条 Rail”值得吸收：

1. 受保护锚点：constraints / goals / decisions；
2. 工作记忆：当前上下文；
3. 情节摘要：压缩后的历史；
4. 检索归档：原文可 recall；
5. 外部状态：project memory / facts / 文件状态。

qidicode 后续应建立同样清晰的分层，而不是依赖单一长对话。

### 4.2 固定前缀是独立成本

ADM 的实测说明：

- 问题不是 Agent 数量，而是静态前缀过大；
- 系统提示 + 工具 schema 曾约 23k tokens；
- 通过删搬和预算守卫降到约 9k。

qidicode 的 B3 前缀预算应继续作为硬门禁，不能只靠运行时压缩。

### 4.3 先量化，再改架构

ADM 明确写出“不重构为多代理/编排器”，因为当时瓶颈不是 Agent 数量。

这条纪律适用于 qidicode：

- 不用架构立场替代实测；
- 一次只改一处；
- 看逐任务翻转，不看平均分；
- 能确定性解决就不叫模型。

---

## 5. 多 Agent 讨论的结论

### 5.1 正确部分

- 多 Agent 会放大上下文割裂；
- 无边界共享历史会稀释注意力；
- 坏交接会破坏连贯性；
- Agent 之间不需要人类式理解，需要机器契约；
- 多 Agent 的成本不仅是模型调用，还有协调、压缩、重试和返工。

### 5.2 过度推论

- “多 Agent 必然破坏 Transformer 连贯性”不成立；
- “Agent 必须共享同一个大脑”不是工程要求；
- “单 Agent 一定优于多 Agent”没有证据；
- “注意力被稀释”不是禁止多 Agent 的理由。

### 5.3 qidicode 的多 Agent 原则

> 共享状态，不共享全部历史。

- Router 看任务状态、约束、产物、receipt，不看 Worker 全量终端输出；
- Worker 只拿自己的任务包和必要上下文；
- 交接使用 task_id、parent_request_id、allowed_paths、expected_artifacts、receipt_hash；
- 历史进归档，需要时 recall；
- 不确定动作回模型，确定性动作走 guard。

---

## 6. 当前进行中

### 6.1 cf-log L0

已完成并提交：

- `crates/codegen/cf-log`
- `LogEvent` 统一信封
- `LogLevel/LogSource/LogPhase/LogOutcome`
- `validate()`
- `parse_line/read_jsonl`
- `deduplicate` 自身执行语义校验，非法事件进入 `invalid_events`
- `InvalidEventRecord` 已公开重导出
- `interaction_round_id` 与保留键碰撞校验已闭环
- 18 项契约测试通过
- clippy `-D warnings` 通过
- `cargo check --workspace` 0 errors
- 提交：`6e2992df`、`0841283b`
- K3.1-Pro 独立审计复审 PASS

L0 无剩余阻断。未知非保留 extra 仍按设计保留为 Warning，不升级为 invalid。

### 6.2 S3b 后续

S3b-1 已完成，剩余：

- fallback / rework 事件；
- compaction 关联；
- B1 capture 证据保留；B2 模型可见 receipt 已删除（§2.24）；
- final 任务成本聚合。

---

## 7. 下一迭代顺序

### Iteration A：cf-log L0 闭环 + L1 writer

1. L1 实现异步 segmented writer；
2. 轮转、gzip、retention；
4. 多进程、Windows、崩溃、headless flush 测试；
5. 统一脱敏；
6. 再接生产 cost events。

### Iteration B：S3b 完整成本链路

1. fallback / rework；
2. compaction task/parent/observation 关联；
3. B1 terminal capture hash 证据已保留；B2 模型可见 receipt 已删除（§2.24）；
4. final 聚合；
5. collector 数据完整率达标。

### Iteration C：新 E0 arm

- 固定新 binary hash；
- 不再混用 `ac616221` 与 `bd985840`；
- 每类 5 次，共 15 run；
- 数据完整率 100% 才进入收益验收；
- 之后才做 E1/E2 配对实验。

---

## 8. 明确不做

- 不在 E0 未完成前开启 E2 生产开关；
- 不把 ack 当沙箱生效；
- 不用单次 request token 代替完整任务成本；
- 不让小模型自动执行任意下一步命令；
- 不把全量历史广播给所有 Agent；
- 不为架构正确引入未经验证的新机制；
- 不在 log 模块没有持久证据前追求漂亮 UI。

---

## 9. 当前停止门

出现以下情况停止当前切片：

- 数据来源缺失但被写成 0；
- 未知 schema/phase/outcome 被静默接受；
- binary/model/fixture hash 在臂内漂移；
- repo guard 失败或越界写；
- secret 进入证据；
- 测试靠改测试文件通过；
- 需要绕过权限/沙箱才能继续；
- 同一文件多编码手并发修改。

---

## 10. 一句话总结

> qidicode 的下一阶段不是“更多 Agent”，而是“更干净的上下文、更确定的执行、更完整的证据”。

---

## 11. 长期 backlog：分阶段温度（Plan 高温 / Execute 低温 / Review 低温）

### 11.1 状态

- **状态**：backlog / CONDITIONAL，暂不实施，不阻塞 E1/E2 主线。
- **目标**：同一模型按阶段使用不同温度，规划 `0.8`、执行 `0.1`、审查 `0.1`，降低执行随机性，同时保留规划多样性。
- **原则**：温度只在阶段边界切换；实现可单模型，验证必须独立；是否可信靠测试与审计，不靠温度。

### 11.2 候选方案

- 配置层 MVP：复制 u2-flash 为 `u2-flash-plan` / `u2-flash-exec` / `u2-flash-review` 三个唯一 key，分别设置温度与 `hidden=true`，API key 使用 `env_key`。
- 原生方案：新增顶层 `[phase_sampling]`，显式定义 `planning_temperature` / `execution_temperature` / `review_temperature`，不使用当前不存在的 `[agent.<name>.sampling]`。
- 工作流：Planner 高温产出 2～3 个方案 → Critic 低温选方案 → 指挥官批准 → Executor 低温实现 → Reviewer 低温独立审计。

### 11.3 审计结论与硬缺口

两轮独立审计均判定：方向可行，但现网直接实施会静默失效或破坏 E0 数据链。实施前必须闭环：

1. **字段冲突**：cf-log 的 `phase` 是保留闭集；任务阶段必须使用 `task_phase` 并放 ctx，`phase` 保持原值。
2. **配置 schema**：`[agent.<name>.sampling]` 当前不生效；改用显式顶层 `[phase_sampling]` 并增加未知键校验。
3. **温度省略语义**：请求 `temperature=None` 会被 client default 填回；去温度回退必须引入 ExplicitOmit 或重建 client/config。
4. **温度生效证据**：HTTP 200 不代表温度生效；`temperature_effective=true` 只能来自 provider 回显、网关日志或独立探针，客户端不得自证。
5. **辅助调用隔离**：`/btw`、recap、permission auto-classifier、memory dream、prompt suggest、reasoning summarizer 等不得继承阶段温度；应使用独立 aux client/基础配置。
6. **模型别名歧义**：同 slug 存在首/末匹配不一致；所有引用必须使用唯一 key，上线前做解析预检。`hidden=true` 别名仅用于 agent-definition pin，不能作为 default/CLI/Task 可见目标。
7. **E0 两阶段 harness**：当前 E0 只有单 actor；需新增 `E0-PHASE`，定义多 session 证据目录、stage 映射、collector/finalizer 聚合、arm 白名单与启动前强制 PIN 的 binary SHA。
8. **既有阶段编排**：必须明确与 `PlanModeState`、`GoalPhase`、planner/strategist/skeptic 角色模型的复用或排除关系，避免出现两套 phase 真源。
9. **成本归因**：成本事件需保留可归因的 `model` / `temperature` / `task_phase`，防止同 slug 别名混淆 A/B 结果。
10. **实验设计**：15 run 仅作配对 smoke；正式结论使用 30+ 配对 run 或给出检出力说明，只纳入温度确认生效的样本。

### 11.4 重启条件

满足以下全部条件后才升级为正式实施切片：

- provider 侧可证明温度实际生效；
- plan-v3 已闭环上述 10 项；
- E0-PHASE 多 session 证据契约与 collector/finalizer 已通过测试；
- 现有 E0/P0 数据链无回归；
- E1/E2 主线完成或明确暂停。

### 11.5 非目标

- 不承诺高温一定提升计划质量。
- 不在本轮更换实现模型。
- 不把阶段温度应用于辅助任务。
- 不以 HTTP 200 单独证明温度生效。
- 不在 schema 未兼容前直接改现网 E0。

## 12. E1-B 回归：terminal 首个工具调用间歇性挂起（2026-11-26）

### 12.1 症状

E1-B treatment binary `5f6dd1eb`（SHA `b6e70d32…`）在 headless T-TEST 场景间歇卡在**第一个 `run_terminal_command`**，直到 20 分钟外部 timeout（`cli_exit_code=124`、`run_validity=invalid_timeout`）。control `9e09ab31` 同任务 5/5 正常。三个超时 run 的共同特征：

- 所有 run 均没有 completed/cancelled 终态，触发行之后的输出字节没有落盘；
- r2/r5 末尾为 `tool_call`（`updateParams.status=Pending`）+ 首个 `tool_call_update`（`updateParams.status=null`，无 `rawOutput`/`total_bytes`）；
- r4 额外收到一次 `tool_call_update`（`update.status="in_progress"`，`rawOutput.exit_code=0`、`total_bytes=0`），随后仍无终态；这是“首次 receipt 显示空输出但工具永不终态”的竞态差异；
- `sessions/**/terminal/<tool_call_id>.log`：r2 为 0 字节，r4/r5 卡在 76 字节（仅 `pwd` 的输出）；即命令输出在进入文件前丢失；
- 挂起命令都含 `ls -la`（r2=`ls -la && cat …`，r4=`pwd && ls -la && find …`，r5=`pwd && ls -la && sed -n …`）；
- qidi 进程持续消耗 CPU（非让出死循环，非阻塞等待）。

### 12.2 根因

`crates/codegen/cf-tools/src/computer/local/terminal_capture.rs` 的
`find_source_diagnostic()`（E1-B1 新增）在“`:` 后跟数字但不是 `file.ext:line`
诊断”的分支里写了一个**不前进的循环**：

```rust
while i < line.len() && line[i].is_ascii_digit() {
    i += 1;   // 此处 line[i] 恒为 ':'，条件恒假，i 不变
}
continue;     // 回到同一位置，无限循环
```

`find_source_diagnostic` 由 `best_line_match` 在 `CaptureEvidence::ingest`
的每一行上调用；而 `ingest` 在 `LocalTerminalActor::poll_process` 中
**先于**输出落盘/通知执行。于是任何包含 `:<digit>` 且前缀不是源码路径的行
（最常见的就是 `ls -la` 的时间戳 `Nov 24 01:06`）都会让 actor 永久忙等：

- 该 chunk 之前的字节已落盘（76 字节 = `pwd`），之后的输出永不落盘；
- 输出 chunk 通知与完成回执永不发送，`run_terminal_command` 永远等 oneshot；
- control 无 capture ingest，故不受影响。

### 12.3 修复（最小）

`find_source_diagnostic` 的非诊断分支保证前进：

```rust
i += 1;
while i < line.len() && line[i].is_ascii_digit() {
    i += 1;
}
continue;
```

capture 证据语义（hash/bytes/status/error windows/omitted/retained）零改动；
真实 `file:line[:col]` 诊断照常命中（新增测试覆盖）。B2 receipt 渲染未动。

### 12.4 测试证据（测试先行）

新增测试：

- `terminal_capture/tests.rs`：
  - `ls_timestamp_colon_digit_terminates_and_is_not_a_source_diagnostic`
  - `ingest_ls_la_timestamp_output_terminates_and_keeps_evidence`
  - `clock_time_before_real_diagnostic_still_finds_the_diagnostic`
  - 均用 OS 线程 + 2s 表（watchdog）实现硬超时，旧码失败而不挂死测试进程。
- `terminal.rs` tests：
  - `clock_time_output_does_not_wedge_the_terminal_actor`（端到端 actor，8s/10s 硬预算）
  - `stress_1000_short_commands_do_not_wedge`（`#[ignore]`，1000 条短命令、每条 5s、内部 175s 预算）

旧码（未改 `find_source_diagnostic`）失败、新码通过：

- `target/tmp/e1/old-code-capture-tests.log` → `FAILED. 22 passed; 3 failed`
  （3 个新测试均报 "line matcher did not terminate within 2s"）
- `target/tmp/e1/old-code-actor-test.log` → `FAILED. 0 passed; 1 failed`
  （"terminal actor wedged … within 10s"）
- `target/tmp/e1/new-code-capture-tests.log` → `ok. 25 passed; 0 failed`
- `target/tmp/e1/new-code-actor-test.log` → `ok. 1 passed; 0 failed`

headless 复现（treatment exe，隔离 `QIDI_HOME`，外部 `timeout -k 5 60`）：
`target/tmp/e1/terminal-hang-probes/probe-3` 在
`run_terminal_command("ls -la; cat Cargo.toml; cat src/lib.rs")` 上
`rc=124`、0 字节 stdout、未生成 terminal 日志（0 字节落盘），与 r2 同属 hang 签名（无终态、0 字节落盘），差异仅在是否收到 `in_progress` 首次 receipt。
20 次探针脚本与原始输出：`target/tmp/e1/terminal-hang-probes/`
（`run_probes.sh`、`probes.log`、每 probe 的 session 证据副本）。

探针分类（20 次，见 `terminal-hang-probes/RESULTS.md`）：5 次 `rc=124`，其中
3 次为 terminal 后端挂起（probe 3/5/6，首条命令均含 `ls -la`，无 completed/cancelled
终态；probe 3/5 有 `in_progress total_bytes=0` 首次 receipt，probe 6 的末条
`tool_call_update` 为 `status=null`）；另 2 次为模型第二轮推理停滞
（probe 9 tool exec 已完成、probe 13 无工具调用），不属于本缺陷，未计入。
CPU 采样（同 PID 39940，`TotalProcessorTime` 5 秒间隔）：4.984s → 10.000s，
`delta=5.016s`（≈100% 单核）——非让出忙等，证实死循环而非阻塞等待。

1000 次短命令压力（Git Bash 子 shell，每条 5s 硬预算，内部 175s 预算）：
`ok`，测试耗时 100.02s（含编译 130s，外部 `timeout -k 5 300` 未触发），
每条命令断言 exit=0、输出非空、`capture.capture_bytes == total_bytes`、
`capture_hash` 存在（capture 证据自洽）。

注意：压力测试需 `QIDI_SHELL=bash`（E1 harness 用的子 shell）。自动探测到的
PowerShell 子 shell 存在**另一个既有**竞态：极快命令偶发 `combined_output`
为空（既有 `test_simple_command` 因此 `#[ignore]` "combined_output is sometimes
empty in CI"）。该竞态与本缺陷无关、不在本次范围，已写入压力测试文档注释。

最终套件（修复后，显式 unset QIDI_SHELL）：
`computer::local::terminal` 72 passed / 0 failed / 7 ignored；
`terminal_capture` 25/0/0；`receipt` 38/0/0；
`implementations::qidi_build::bash::tests --skip bash_streaming_progress`
138/0/0；`cargo check -p cf-tools -p cf-shell` 0 errors（仅既有 cf-shell
`reasoning_pregenerate::*` unused import warning）。最终 `cargo check --workspace --tests`
0 errors；cf-tools 全量 `QIDI_SHELL=bash` 下 2816 passed / 14 failed / 8 ignored，14 项仍为既有
terminal/bash-streaming 环境家族（默认 shell 的 terminal 族 72/0/7），无新增失败。

后续 backlog（不混入本次死循环修复）：

- 核查 terminal 首次 `in_progress` receipt 携带 `exit_code:0` 是否会让模型误判“命令已成功退出”；r4/probe 3/5 已实证该形态，需单独立项。
- `StreamScanner::push_piece` 每块全量重算 `best_line_match`，64 KiB 未终结行 + 极小分块下为 O(n²)；不是死循环，但同属 capture 匹配无界家族。
- 1000 次压力测试失败路径仍依赖外部 `timeout -k 5 300` 兜底；后续可改为独立线程 runtime + `mem::forget` 模式，避免测试 harness 自身被 actor drop 拖住。
