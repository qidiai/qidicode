# T1 — E0 collector 数据完整率四项缺口

## 背景

用户批准 P0：“修 E0 四个数据缺口；修 U-4～U-6；补回归测试；重跑 15-run E0，确认数据完整率 100%”。当前 15-run E0 的 `data_incomplete=true`，共同缺口为 `capability_mode`、无 fallback 事件时的零计数、terminal truncation parser、T-SYMBOL fixture manifest 路径假缺失。

## 改动范围

允许修改：

- `target/tmp/harness-efficiency-plan/run_e0.sh`
- `target/tmp/harness-efficiency-plan/collect_e0.py`
- `target/tmp/harness-efficiency-plan/test_collect_e0.py`
- 新增 `target/tmp/harness-efficiency-plan/test_collect_e0_completeness.py`

明确不要动：

- 任何 `crates/**` 生产 Rust 代码
- `docs/fix-plans/evidence/**` 既有证据
- `docs/ops/qidicode-迭代文档.md`
- 模型配置、根目录文件

## 功能规格

### E0-1 capability_mode

- `run_e0.sh` 的 `run-env.txt` 增加：
  - `capability_mode=all`
  - `capability_mode_source=declared_top_level_e0_actor`
  - `fallback_instrumentation=complete-v1`
  - `compaction_instrumentation=complete-v1`
- 语义：E0 actor 是顶层 headless 进程，不是子代理；`all` 是实验臂声明值，不代表运行时沙箱强制。provenance 必须保留 `declared` 来源说明。
- collector 从 `run-env.txt` 读取，按闭集 `read-only|read-write|execute|all` 校验；非法值保持 `null` 并 miss，fail-closed。
- legacy 证据没有该字段时保持缺失，不得从 `summary.json` 臆测。

### E0-2 无 fallback 事件 = 观测零

- 当满足以下全部条件时，`fallback_count=0`、`rework_count=0`、`fallback_kinds={}`：
  1. 至少观测到一条合法 `phase="sampler"` detail；
  2. 相关 unified JSONL 没有任何解析错误；
  3. 没有 fallback detail；
  4. `run-env.txt` 声明 `fallback_instrumentation=complete-v1`（新 harness 门控，旧证据不得重标）。
- 不满足条件时保持 `null + miss`，不得把“未观测”或“解析损坏”填成零。
- provenance 记录具体 sampler line、event_id、request_id，以及“sampler detail observed; both recovery paths instrumented”。

### E0-2b compaction 无事件 = 观测零

- 当存在合法 sampler detail、相关 unified JSONL 无解析错误、`run-env.txt` 含 `compaction_instrumentation=complete-v1` 且没有 compaction detail 时：
  - `compaction_request_count=0`
  - `compaction_tokens_estimated=0`
  - `compaction_parent_missing_count=0`
  - `compaction_failure_count=0`
  - `legacy_compaction_shape=false`
  - `compaction_usage_source="none"`
  - `compaction_round_accounting="observed"`
  - `task_totals_with_compaction` 等于可用 base totals，`compaction_event_ids=[]`。
- 缺门控、无 sampler 观测或 JSONL 有错误时保持 `null + miss`，不得伪造零。
- provenance 记录具体 sampler line/event_id/request_id 与 instrumentation gate。

### E0-3 terminal truncation parser

- 对每个 `run_terminal_command` receipt 判定截断三元值：
  1. 优先结构化 `params.update.rawOutput.truncated` 布尔值；
  2. 回退文本标记 `... (output truncated) ...` 或 `\n... (truncated)`；
  3. 两者都没有 → 不可判定。
- 只要有一个 terminal receipt 不可判定，`terminal_truncated_receipts=null + miss`；全部可判定才输出计数。
- `updates.jsonl` 存在任何解析错误时，`terminal_receipts` 与 `terminal_truncated_receipts` 都必须保持 `null + miss`，不得输出部分计数或伪零。
- 零 terminal receipt 且 updates 无解析错误时，保持已观测零值 `0`。
- provenance 按 receipt 记录 `tool_call_id`、判定来源（`raw_output_flag` / `output_marker` / `line_count_marker`）。

### E0-4 T-SYMBOL fixture manifest 路径

- T-SYMBOL 的 `symbol.before.manifest` 位于 `evidence_dir/`，应接受 `evidence_dir` 作为可信根。
- 必须同时满足 `fixture_manifest.is_file()` 与 `is_within(fixture_manifest, evidence_dir)`；run tree 仍保留原 `is_within(..., e0_root)` 逻辑。
- provenance 记录 `within_root="evidence_root"`。
- 位于两个可信根之外的文件仍缺失，不得删除隔离闸门。

## 问题定性

- 点问题：四项均为 E0 采集/判定缺陷，不泛化到其它实验字段。
- 数据口径变化仅限 collector 与 harness；生产事件协议不变。

## 被否方案

- 在生产 Rust 中新增顶层 `capability_mode` 概念：E0 顶层 headless 本无子代理能力模式，会引入错误语义。
- 无 fallback 事件直接填零：无法区分“未观测”和“真零”，违反 fail-closed。
- terminal 只匹配一种标记：`rawOutput` 与文本标记覆盖不同路径，会继续误报缺失。
- 删除 `is_within`：会破坏证据隔离边界。

## 约束

- 只使用 Python 标准库与现有 unittest；不新增依赖。
- 不修改既有证据文件；新测试使用临时目录。
- 禁止 `git commit`、`git push`、清理磁盘、杀进程。
- 每约 15 次工具调用更新 `target/tmp/p0/T1-progress.md`；输出超 40 行只贴 `tail -20`。

## 验收标准

- [ ] `run-env.txt` 新增 `capability_mode=all` 与 `capability_mode_source=declared_top_level_e0_actor`，collector 闭集校验并记录 declared provenance。（回溯：用户批准 P0“修 E0 四个数据缺口”）
- [ ] 有合法 sampler detail、无 fallback detail、JSONL 无解析错误且新 harness 门控存在时两个计数为 0；否则保持 null。（回溯：用户批准 P0“修 E0 四个数据缺口”）
- [ ] terminal receipt 支持结构化 flag 与两类文本标记；不可判定或 updates 解析错误时 fail-closed；零 receipt 且无解析错误为 0。（回溯：用户批准 P0“修 E0 四个数据缺口”）
- [ ] 新增反例测试：合法 sampler + 损坏 JSON 行 → fallback 三字段 null；损坏 updates → terminal 两字段 null；有效 receipt + 损坏行 → 不得部分计数。（回溯：独立审计 T1-3/T1-5 反例）
- [ ] compaction 无事件且新 harness 门控存在时输出观测零与 base totals；缺门控/无 sampler/解析错误时保持 null。（回溯：P0 15-run E0 实际剩余缺口）
- [ ] T-SYMBOL manifest 在 evidence root 内可哈希，根外仍拒绝。（回溯：用户批准 P0“修 E0 四个数据缺口”）
- [ ] `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_collect_e0*.py' -v` 通过，原始输出可复现。（回溯：用户批准 P0“补回归测试”）
- [ ] 主动声明未验证项：未跑新 15-run E0、未改生产 Rust、未处理 U-4～U-6。（回溯：乐团回执规范“主动声明未验证项”）
