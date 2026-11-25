# T1 返工单 R1

## 冻结部分（不得回退）

- E0-1 capability_mode 闭集校验与 declared provenance。
- E0-4 T-SYMBOL evidence-root 闸门。
- terminal 结构化 flag / 两类文本标记的正常路径与 per-receipt provenance。
- 现有 97 个测试。

## 必须修

1. `collect_e0.py` fallback 观测零：仅当相关 unified JSONL **完全无解析错误**、存在合法 sampler detail、无 fallback detail，且 `run-env.txt` 含 `fallback_instrumentation=complete-v1` 时才填 0；否则三字段保持 null/miss。
2. `run_e0.sh` 的 `run-env.txt` 增加 `fallback_instrumentation=complete-v1`。
3. fallback 零值 provenance 增加具体 sampler line、event_id、request_id。
4. `collect_e0.py` terminal：`updates.jsonl` 有任何解析错误时，`terminal_receipts` 与 `terminal_truncated_receipts` 必须 null/miss，禁止部分计数或伪零。
5. 新增反例测试：
   - 合法 sampler detail + 损坏 JSON 行 → fallback_count/rework_count/fallback_kinds 均 null；
   - 损坏 updates-only → terminal_receipts/terminal_truncated_receipts 均 null；
   - 有效 terminal receipt + 损坏行 → 两个 terminal 字段均 null，不输出部分计数；
   - 缺少 `fallback_instrumentation=complete-v1` 的 legacy run 不得把 fallback null 重标为 0。
6. 重跑完整 `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_collect_e0*.py' -v`。

## 禁止

- 不得改生产 Rust、既有证据、docs、模型配置。
- 不得碰 external_otlp_* / src/external/**。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
