# T1 返工单 R3 — compaction 无事件观测零

## 背景

P0 15 个有效 u2-flash E0 run 的 collector 唯一剩余缺失字段是 6 个 compaction 字段：任务未触发 compaction，但 collector 将“无事件”当成缺失。需要按 P0 的零/缺失口径补闭环。

## 必须做

1. `run_e0.sh` 的 `run-env.txt` 增加 `compaction_instrumentation=complete-v1`。
2. `collect_e0.py`：
   - 定义 `COMPACTION_INSTRUMENTATION_COMPLETE = "complete-v1"` 与 `COMPACTION_USAGE_SOURCE_NONE = "none"`。
   - `collect_run` 从 `run-env.txt` 读取并传入 `extract_trace`。
   - `apply_compaction_metrics` 在无 compaction detail 时，仅当以下条件全部满足才输出观测零：
     - 存在合法 sampler detail；
     - `sampler_events["errors"]` 为空；
     - `compaction_instrumentation == "complete-v1"`。
   - 观测零字段：
     - `compaction_request_count=0`
     - `compaction_tokens_estimated=0`
     - `compaction_parent_missing_count=0`
     - `compaction_failure_count=0`
     - `legacy_compaction_shape=false`
     - `compaction_usage_source="none"`
     - `compaction_round_accounting=observed`
     - `task_totals_with_compaction` 等于可用 base totals，provenance 的 `compaction_event_ids=[]`。
   - 不满足条件时保持现有 `null + miss`，不得伪造零。
3. 新增/更新测试：
   - 合法 sampler + 无 compaction + gate → 观测零且 task_totals_with_compaction=base；
   - 缺 gate → compaction 字段 null/miss；
   - 无 sampler → null/miss；
   - sampler + 损坏 JSONL → null/miss；
   - 真实 15-run evidence 重聚合后 15/15 无 missing_fields。
4. 重跑完整 `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_collect_e0*.py' -v`。

## 禁止

- 不得改生产 Rust、既有证据、docs、模型配置。
- 不得碰 external_otlp_* / src/external/**。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
