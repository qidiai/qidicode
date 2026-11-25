# T5 返工单 R2 — run_e0.sh 旧字面门控

## 背景

E0-P0 T-SYMBOL r10 的确定性 verifier 已 PASS（manual_rc=0），但 run_e0.sh 仍以旧 `rg -F 'path:132'` 的 definition_rc=1 参与 verify_rc，造成假失败。

## 必须修

1. `run_e0.sh` T-SYMBOL 分支先调用 `verify_symbol_answer.py`，再从 `symbol-review.json` 读取：
   - `definition_rc` ← `checks.definition`
   - `caller_rc` ← `checks.production_caller`
   - `readonly_rc` ← `checks.readonly`
   - `manual_rc` ← verifier exit code
2. 删除或降级旧 `rg -F` definition/caller 字面检查，不再用它们决定 verify_rc；可保留为 provenance。
3. 更新测试，确保“verifier PASS + 旧字面不匹配”时 verify_rc=0。
4. `finalize_e0_p0_arm.py` 的 T-SYMBOL RUN_IDS 改为 r7–r11（r6–r9 已通过，r10 为旧门控假失败，r11 用新门控补跑）。
5. 重跑全部 `test_*.py`。

## 禁止

- 不得改生产 Rust、collector、原始 raw evidence、docs/ops、模型配置。
- 不得手工改 r10 原始 verify 文件。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
