# Tool 三阶段成本事件真实 Smoke

- 日期：2026-11-24
- binary：`qidi 0.1.220-alpha.4 (d90c01f2) [alpha]`
- SHA256：`8974cf558f17d8fe1736308db335572091c1c1602ee11cf85882d83468372ec4`
- actor：`step-5-preview-222`
- 生产提交：`d90c01f2`

## 正常执行：T-TEST-r1

- CLI exit：0
- 外部测试：通过
- repo guard：通过
- 事件统计：
  - proposed：5
  - denied：0
  - completed：5
  - distinct interaction rounds：4
- 生命周期断言：
  - 每个 completed 都有同 tool_call_id 的 proposed；
  - proposed outcome=ok，duration/receipt/denial 均为 null；
  - completed denial_code=null，duration 与 receipt_hash 非空；
  - round/parent 关联一致。
- collector：
  - `round_accounting=proposed_observed`
  - `model_response_rounds=5`
  - `interaction_rounds=4`
  - `tool_calls_proposed=5`
  - `tool_calls_denied=0`
  - `tool_calls_completed=5`
  - `tool_dispatches=5`
  - `tools_per_round=1.25`
  - `tools_per_round_lower_bound=false`
  - `tokens_per_round=14973.75`

## 拒绝执行：read_file 空参数

独立隔离 home/crate，提示模型必须调用 `read_file` 且参数为 `{}`。

- CLI exit：0
- 事件统计：
  - proposed：1
  - denied：1
  - completed：0
- denied 字段：
  - `tool_name=read_file`
  - `outcome=error`
  - `denial_code=parse_error`
  - `duration_ms=null`
  - `receipt_hash` 非空
- 断言通过：proposed → denied，未产生 completed。

证据目录：`denial-read-file-empty-args/`。

## Collector 回归

- 43 项测试全部通过；
- 旧 `E0-ROUND-SMOKE` 真实证据仍为 `dispatch_observed`，`tool_calls_proposed=null`；
- 新三阶段证据为 `proposed_observed`，不再使用 dispatch 下界；
- proposed 重复去重、冲突、非法 stage/字段组合均 fail-closed。

## 未验证项

- permission/hook/cancel/followup/batch_cancelled 拒绝路径只有单元测试证据，未逐一真实触发；
- 未跑完整 15-run baseline；
- `rounds_without_progress` 仍为 null，生产侧尚无 verified_progress round 事件。
