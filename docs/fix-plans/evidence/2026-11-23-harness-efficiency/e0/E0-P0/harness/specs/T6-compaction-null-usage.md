# T6 — collector 接受 compaction 的 null usage 与 cancelled

## 背景

DeepSeek Flash 审计 R3：U-6 允许 stream 建立前失败/取消时 `usage_source=null`、`request_usage` 全 null；stream 建立后取消为 `estimate+cancelled`。collector 当前不接受这两种合法形态。

## 改动范围

允许修改：

- `target/tmp/harness-efficiency-plan/collect_e0.py`
- `target/tmp/harness-efficiency-plan/test_collect_e0.py`
- `target/tmp/harness-efficiency-plan/test_collect_e0_completeness.py`

明确不要动：

- 任何 `crates/**` 生产 Rust
- `run_e0.sh`、`lib_e0.sh`、finalizer、symbol verifier（T5 负责）
- 既有 raw evidence、docs/ops、模型配置
- `external_otlp_*` / `src/external/**`

## 功能规格

### 1. 词表

- `COMPACTION_OUTCOMES` 增加 `cancelled`。
- `estimate + cancelled` 合法：input=total 非负整数，cached/output 为 null。
- 同步修改 `test_collect_e0.py` 中把 `"cancelled outcome"` 当非法的旧断言，新增 `estimate+cancelled` 正例。

### 2. `compaction_semantics_error` 合法分支

- `usage_source=="estimate"`：保持现有约束。
- `usage_source is None`：仅允许 `outcome in {"error","cancelled"}`，`request_usage` 为全 null 对象或所有 token 字段为 null。
- null 分支**只放开 usage 块**；request_id/observation_id 非空、duration_ms 非负整数、receipt_hash 64 位小写 hex、parent/round、retry/tool 字段全 null等其它约束与 estimate 分支完全一致。
- `outcome=="ok" + null usage` 仍非法，必须 fail-closed。

### 3. `apply_compaction_metrics` 聚合

- estimate 事件：累计 `estimated_total`，provenance `estimated_tokens` 记录整数。
- null usage 事件：仍计入 `compaction_request_count`，跳过 token 累加，provenance `estimated_tokens=null`、`usage_source=null`、`request_usage` 保留全 null 对象。
- null usage + error 计入 `compaction_failure_count`；cancelled 不计失败。
- 顶层 `compaction_usage_source`：
  - 全部 estimate → `"estimate"`；
  - 全部 null → `"none"`；
  - 混合 → `"mixed"`。
- 不得对 null usage 触发 `assert estimated_tokens is not None`。

### 4. 测试

- estimate error 通过；
- estimate cancelled 通过；
- null usage error 通过且 failure_count+1；
- null usage cancelled 通过且 failure_count 不增加；
- null usage ok 失败；
- malformed estimate 失败；
- 混合 estimate + null usage 聚合 request 数正确、tokens 只累计 estimate、usage_source=mixed；
- legacy/legacy-shape 既有回归保持不变。

## 验收标准

- [ ] null usage error/cancelled 与 estimate cancelled 不再触发 compaction missing。（回溯：DeepSeek Flash 审计 R3/T6-2）
- [ ] null usage ok 仍 fail-closed，其它语义约束不放宽。（回溯：U-6 成功请求必须有 estimate）
- [ ] 混合聚合 request/failure/token/usage_source 均正确。（回溯：审计 T6-3/T6-4/T6-6）
- [ ] `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_collect_e0*.py' -v` 通过。（回溯：审计要求可复现）
- [ ] 主动声明未验证项：未跑新 15-run、未改生产 Rust、未处理 T5。（回溯：乐团回执规范）
