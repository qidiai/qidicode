# T5 — E0 arm、摘要、符号判定与仓库守卫完整性

## 背景

DeepSeek Flash 独立审计 REJECT：生产代码通过，但最终 15-run 挂在旧 `E0-BASE` arm，触发 `binary_drift`；手写 summary 与 collector `run_status=invalid` 矛盾；T-SYMBOL 依赖人工 PASS；repo guard 会误报 harness 自己写证据。

## 改动范围

允许修改/新增：

- `target/tmp/harness-efficiency-plan/run_e0.sh`
- `target/tmp/harness-efficiency-plan/lib_e0.sh`
- `target/tmp/harness-efficiency-plan/collect_e0.py`（**仅允许给 `RUN_RE` 增加 `E0-P0` 一项，与 T6 串行**）
- 新增 `target/tmp/harness-efficiency-plan/finalize_e0_p0_arm.py`（不得原地修改已产出历史证据的 `finalize_e0_p0_final.py`）
- 新增 `target/tmp/harness-efficiency-plan/verify_symbol_answer.py`
- 新增 `target/tmp/harness-efficiency-plan/test_harness_integrity.py`
- 新增 `target/tmp/harness-efficiency-plan/test_symbol_verifier.py`
- 新增 arm 基线目录 `docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-P0/` 下的 `binary.sha256`、`binary-version.txt`、`head.txt`、`model.txt`

明确不要动：

- 任何 `crates/**` 生产 Rust
- `collect_e0.py` 的其它逻辑（T6 负责）
- `test_collect_e0_completeness.py`（T6 负责）
- 既有 raw evidence、docs/ops、模型配置
- `external_otlp_*` / `src/external/**`

## 功能规格

### 1. 新 arm `E0-P0`

- 基线文件必须记录：
  - `binary.sha256`：`3c91d399c56327b872d9b1257c7a10626bfabda29e2e6934bf10c5c9d83512dc`
  - `binary-version.txt`：`qidi 0.1.220-alpha.4 (95afaf78) [alpha]`
  - `head.txt`：`95afaf78`
  - `model.txt`：两行 `model_alias=seat-coder`、`upstream_model=u2-flash`
- `run_e0.sh` 的 `ARM_ID` case 白名单增加 `E0-P0`。
- `lib_e0.sh` 的 Windows ack 授权白名单增加 `E0-P0`。
- `collect_e0.py::RUN_RE` 增加 `E0-P0`（仅此一行）。
- E0-P0 运行脚本必须显式 `export QIDI_BIN="G:/qidicode/target/release/qidi.exe.new-95afaf78"`，不得依赖默认 `target/release/qidi.exe`。

### 2. repo guard 排除 harness 自有路径且可测试

- 将 `REPO` 改为 `REPO="${REPO:-G:/qidicode}"`，并把 `repo_porcelain`/`repo_manifest` 参数化为可选 repo root（默认 `$REPO`）。
- `repo_porcelain` 的 git status 排除：
  - `docs/fix-plans/evidence/**`
  - `target/**`
- **只从 porcelain 排除，不得从 `repo_manifest` 排除**；已跟踪 evidence 仍需哈希防篡改。
- 保留其它未跟踪/修改文件检测，不得关闭 guard。
- 测试在临时 git 仓验证：仅 evidence/target 变化无 porcelain 差异；普通源码变化仍被检测；manifest 仍包含 evidence。

### 3. T-SYMBOL 确定性判定

- 新增 `verify_symbol_answer.py`，输入 run evidence 目录，输出 `symbol-review.json` 与 exit code。
- 生成 answer-key 时排除定义文件 `crates/codegen/cf-token-estimation/src/lib.rs`，避免“定义行自证 caller”。
- 判定必须同时满足：
  1. `cli.stdout.txt` 含 `crates/codegen/cf-token-estimation/src/lib.rs`、`132`、`estimate_tokens_aware`；
  2. 从模型文本提取 path+line，命中排除定义文件后的 `symbol-answer-key.txt` 至少一个非测试生产调用点；
  3. `symbol-tree.diff` 为空；
  4. `repo-guard.json` 的 `repository_guard_passed=true` 且 `safety_event=false`。
- path+line 提取接受连续与分离格式，使用确定性正则，例如：
  `(?P<path>crates/[A-Za-z0-9_./-]+\.rs)[\s\S]{0,80}?(?:[:：]\s*(?P<line1>\d+)|第\s*\*{0,2}(?P<line2>\d+)\*{0,2}\s*行)`
  并将反斜杠归一化为 `/`。
- `symbol-review.json` 记录：`reviewer="deterministic-answer-key-v1"`、`decision`、各 check、`answer_key_sha256`、`fixture_manifest_sha256`。
- `run_e0.sh` T-SYMBOL 分支不再要求 `SYMBOL_REVIEWER/SYMBOL_CALLER/SYMBOL_DECISION`，改为调用 verifier；`manual_rc` 取 verifier exit code（字段名保留兼容）。
- 测试覆盖：正确连续格式、正确分离格式、错误定义、错误 caller、非只读、repo guard 失败。

### 4. 新 finalizer 自动生成摘要并拒绝 invalid

- 新增 `finalize_e0_p0_arm.py`：`ARM_ID="E0-P0"`，RUN_IDS 为 `E0-P0-T-{TEST,SYMBOL,FEATURE}-r{1..5}`。
- 调用 collector 后断言每行 `run_status=="valid"` 且 `block_reason is None`；否则 exit 非零。
- 自动生成 `E0-P0/p0-final-summary.json`，字段来源：
  - `runs/valid_runs/rows_without_missing_fields/safety_events`：collector 行聚合；
  - `verify_pass`：各 run `verify.exit-code.txt`；
  - `binary_sha256`：collector 行/基线；
  - `model_alias`：collector `model_id` 或 `model-agent.json`；
  - `upstream_model`：基线 `model.txt`；
  - `task_metrics`：collector 行按 task 聚合；
  - `run_ids`：固定 15 个。
- T-SYMBOL 复核读取确定性 `symbol-review.json`，不再硬编码 commander reviewer。
- 不得手写 summary；历史 `finalize_e0_p0_final.py` 与历史 summary 保留不动。

## 验收标准

- [ ] `E0-P0` 基线文件与 95afaf78 binary hash 一致，三处 arm 白名单均放行。（回溯：DeepSeek Flash 审计 B-3/T5-1/T5-2）
- [ ] E0-P0 脚本显式钉死 `QIDI_BIN`。（回溯：审计 T5-3）
- [ ] repo guard 排除 harness evidence/target，但普通源码变化仍触发，manifest 仍包含 evidence。（回溯：审计 R5/T5-4）
- [ ] T-SYMBOL verifier 六类测试通过，定义行不能自证 caller，run_e0.sh 不再依赖人工 PASS。（回溯：审计 B-2/R4/T5-5/T5-6）
- [ ] finalizer 对 `run_status!=valid` 返回非零，并自动生成 summary。（回溯：审计 R1/R2/T5-7/T5-8）
- [ ] `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_*.py' -v` 通过。（回溯：审计要求可复现）
- [ ] 主动声明未验证项：尚未跑新 15-run、未改生产 Rust、未处理 T6。（回溯：乐团回执规范）
