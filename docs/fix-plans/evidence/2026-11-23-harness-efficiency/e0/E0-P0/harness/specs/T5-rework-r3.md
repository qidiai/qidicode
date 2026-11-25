# T5 返工单 R3 — verifier 运行顺序

## 背景

E0-P0 T-SYMBOL r11 的 definition/caller 已通过，但 verifier 在 `symbol-tree.diff` 生成前运行，导致 readonly=false、verify_rc=1。r6–r9 已通过，最终需再补 1 个有效 run。

## 必须修

1. `run_e0.sh` T-SYMBOL 分支调整为严格顺序：
   1. 生成 `symbol-answer-key.txt`；
   2. 生成 `symbol.after.manifest` 与 `symbol-tree.diff`；
   3. 生成 `fixture-manifest.sha256`；
   4. **最后**调用 `verify_symbol_answer.py`；
   5. 从 review 派生 definition/caller/readonly/manual_rc。
2. 旧 literal probe 仍只作 provenance，不参与 verify。
3. 增加顺序回归测试：构造临时 evidence，确认 verifier 运行时 `symbol-tree.diff` 已存在；或静态断言调用行号晚于 diff 生成行号并动态执行 verifier。
4. `finalize_e0_p0_arm.py` 的 T-SYMBOL RUN_IDS 改为 `r6,r7,r8,r9,r12`（r10 旧门控假失败、r11 顺序 bug，均保留为原始证据）。
5. 重跑全部 `test_*.py`。

## 禁止

- 不得改生产 Rust、collector、原始 raw evidence、docs/ops、模型配置。
- 不得手工改 r10/r11 原始 verify 文件。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
