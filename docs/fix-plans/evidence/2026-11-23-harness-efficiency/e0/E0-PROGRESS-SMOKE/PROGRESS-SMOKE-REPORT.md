# Verified Progress 真实 Smoke

- 日期：2026-11-24
- binary：`qidi 0.1.220-alpha.4 (21b49a2d) [alpha]`
- SHA256：`17d9aaa3ea58cbc49a26119000a9d3b0b3bd2d258bfcf0c6e9c6c401d18f4449`
- actor：`step-5-preview-222`
- run：`E0-PROGRESS-SMOKE-T-TEST-r1`

## 业务验证

- CLI exit：0
- 外部测试：通过
- repo guard：通过
- tracked manifest / porcelain：无变化
- 仅修改 fixture 的 `src/lib.rs`

## 真实 Progress 事件

来源：隔离 home 的 `logs/unified.jsonl`。

```text
progress events: 4
distinct progress rounds: 3
kinds:
  novel_receipt: 2
  artifact_write: 1
  verification_passed: 1
```

| kind | tool | round |
|---|---|---|
| novel_receipt | list_dir | round:850e4487-0ccd-4111-90a7-d36d0b816649 |
| novel_receipt | read_file | round:850e4487-0ccd-4111-90a7-d36d0b816649 |
| artifact_write | search_replace | round:43c0d5f2-c1d4-4edb-89a4-e963acd8f7fa |
| verification_passed | run_terminal_command | round:1c218428-156d-4a2e-a603-8c6140d1765d |

断言全部通过：

- `interaction_round_id == "round:" + parent_request_id`；
- evidence_hash 为 64 位 hex；
- 事件不含 command/path/content/receipt 原文；
- 同一 round 可有多个进展事件，但重复证据不会重复记账。

## Collector 聚合

```json
{
  "success": true,
  "model_response_rounds": 5,
  "interaction_rounds": 4,
  "round_accounting": "proposed_observed",
  "progress_event_count": 4,
  "progress_kinds": {
    "artifact_write": 1,
    "novel_receipt": 2,
    "verification_passed": 1
  },
  "verification_progress_count": 1,
  "rounds_with_progress": 3,
  "rounds_without_progress": 1,
  "progress_accounting": "observed"
}
```

`fallback_count` 与 `compaction_request_count` 为 null，因为本次 smoke 未触发对应路径；不伪造 0。

## 回归

- Rust cost events：44/44
- client hooks：7/7
- collector：67/67
- `cargo check -p cf-shell`：0 errors
- release build：成功，15m41s

## 未验证项

- 未跑完整 15-run baseline；
- fallback/compaction 尚无真实触发证据；
- `data_incomplete=true` 仍来自本切片外字段（capability_mode、terminal receipts 等）；
- `rounds_without_progress=1` 是工具进展口径，不代表最终任务失败。
