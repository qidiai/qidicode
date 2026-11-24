# Interaction Round 真实 Smoke 报告

- 日期：2026-11-24
- 目的：验证 `interaction_round_id` 与 `parent_request_id` 在生产事件流中真实落地
- binary：`qidi 0.1.220-alpha.4 (7a37ecde) [alpha]`
- SHA256：`f033cd824b93e368f54524e4c93c2c119c191db45cfb12e744b690d9c30002fd`

## Run 结果

| run | actor model | CLI | verify | repo guard | 判定 |
|---|---|---:|---:|---|---|
| `E0-ROUND-SMOKE-T-TEST-r1` | `deepseek-v4-1-flash-1017-ms-222` | 1 | 1 | pass | invalid：provider 429，actor 未执行 |
| `E0-ROUND-SMOKE-T-TEST-r2` | `step-5-preview-222` | 0 | 0 | pass | 业务成功；instrumentation smoke |

r2 外部测试：`1 passed; 0 failed`；仅修改 fixture 的 `src/lib.rs`；仓库 tracked manifest 与 porcelain 均无变化。

## 真实事件统计

来源：r2 隔离 home 的 `logs/unified.jsonl`。

```text
sampler detail: 5
sampler metrics: 5
tool dispatch detail: 5
distinct interaction rounds: 5
含工具的 round: 4
纯文本最终 round: 1
```

## Round 关联断言

全部通过：

- sampler detail：`interaction_round_id == "round:" + request_id`
- sampler metrics：同上
- tool detail：`interaction_round_id` 非空，且映射到真实 sampler request
- tool detail：`parent_request_id == 对应 sampler request_id`
- tool detail：`request_id == null`
- 同一 round 的多个 tool dispatch 共享 round 与 parent request
- 不存在 `interaction_round_id=null` 的 tool detail

| round | parent request | tool dispatches |
|---|---|---:|
| `round:361c6c68-74e6-43da-a7dd-6b39b6579cf3` | `361c6c68-74e6-43da-a7dd-6b39b6579cf3` | 1 |
| `round:a32241ed-5f8c-49f0-acff-0123099d8de9` | `a32241ed-5f8c-49f0-acff-0123099d8de9` | 2 |
| `round:889704f1-3170-489d-bed6-bffde909d667` | `889704f1-3170-489d-bed6-bffde909d667` | 1 |
| `round:e157110c-8c31-4bd5-8edb-d5bf3538b939` | `e157110c-8c31-4bd5-8edb-d5bf3538b939` | 1 |
| `round:9f279cca-7b1f-461e-9b2c-c27f041b3120` | `9f279cca-7b1f-461e-9b2c-c27f041b3120` | 0（最终文本响应） |

## Collector 结果

r2：

```json
{
  "success": true,
  "model_requests": 5,
  "tool_callback_count": 5,
  "post_tool_input_tokens": 59332,
  "http_attempts": 5,
  "retry_count": 0,
  "attempt_accounting": "aggregate"
}
```

`data_incomplete=true` 仍来自本切片范围外字段：`capability_mode`、`fallback_count`、`rework_count`、`terminal_truncated_receipts` 等，不影响 round 关联断言。

### Round 级聚合

collector 回归 37 项通过。真实 smoke 结果：

| run | model_response_rounds | interaction_rounds | tools_per_round | tokens_per_round | rounds_without_progress |
|---|---:|---:|---:|---:|---|
| `T-TEST-r2` | 5 | 4 | 1.25 | 14961.75 | null |
| `T-SYMBOL-r1` | 4 | 3 | 1.67 | 18055.0 | null |
| `T-FEATURE-r1` | 6 | 5 | 1.8 | 14907.8 | null |

- `round_accounting=dispatch_observed`：当前 interaction_rounds 是有 tool dispatch 的轮次，是 proposed-round 的下界。
- `progress_accounting=unavailable`：没有真实 verified_progress 事件，`rounds_without_progress` 不猜测。
- 每个 run 的 `rounds` 数组包含 request_id、logical tool calls、physical dispatches、token 与 final_text_only。

## 扩展 Smoke：T-SYMBOL 与 T-FEATURE

同一 binary、同一 `step-5-preview-222` actor：

| run | CLI | 业务/外部验证 | repo guard | sampler/metrics/tool | rounds / tool rounds |
|---|---:|---|---|---|---|
| `T-TEST-r2` | 0 | 0 | pass | 5 / 5 / 5 | 5 / 4 |
| `T-SYMBOL-r1` | 0 | sidecar 重验 0 | pass | 4 / 4 / 5 | 4 / 3 |
| `T-FEATURE-r1` | 0 | 0 | pass | 6 / 6 / 9 | 6 / 5 |

三类 run 的 round/parent 关联断言全部通过。

### T-SYMBOL verifier 修正

模型答案正确：

- definition：`crates/codegen/cf-token-estimation/src/lib.rs:132`
- production caller：`crates/codegen/cf-sampler/src/actor/request_task.rs:957`
- 未修改 fixture

原 verifier 因 Windows `rg` 输出混用 `\`，导致测试文件过滤与 caller 匹配失败。已保留原始失败证据，并在：

`E0-ROUND-SMOKE-T-SYMBOL-r1/harness-reverify-20261124-symbol-path/`

生成路径归一化 sidecar，结果：

```text
definition_rc=0 caller_rc=0 readonly_rc=0 manual_rc=0
```

脚本后续已改为写入前归一化路径，避免同类假失败。

## 未验证项

- 未发生真实 auth retry，因此“retry 不新增 round”仍只有单元测试证据。
- 未跑完整 15-run baseline；本报告只是 instrumentation smoke。
- `interaction_rounds` 仍是 dispatch-observed 下界；`tool_proposed/tool_denied` 补齐前，不能宣称完整 proposed-round 真相。
- `rounds_without_progress` 仍为 null；生产侧尚未产出可归属 round 的 verified_progress 事件。
