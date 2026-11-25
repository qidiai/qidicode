# T5 返工单 R1 — T-SYMBOL verifier 解析误判

## 背景

E0-P0 T-SYMBOL r1/r2/r3/r5 的模型答案均正确，但确定性 verifier 因路径格式/表格格式解析失败而拒绝；r4 通过。禁止修改原始模型输出或手工把 FAIL 改 PASS。

## 必须修

1. `verify_symbol_answer.py` 在提取前规范化文本：
   - 反斜杠转 `/`；
   - 去 Windows 绝对前缀 `G:/qidicode/`；
   - 去 fixture 前缀 `crate/`；
   - 去 Markdown backtick 与 `**`。
2. 支持至少三类 path+line 格式：
   - 连续：`crates/.../request_task.rs:957`；
   - 标签分离：`文件：...request_task.rs` … `行号：**957**`；
   - Markdown 表格：`| crates/.../request_task.rs | **957** |`（行号 cell 可取首个整数）。
3. caller 命中仍须来自排除定义文件后的 answer-key；定义行不能自证。
4. 新增回归测试，直接使用真实失败样本的等价文本：
   - Windows 绝对路径 + 标签分离；
   - `crate\crates\...` + 表格；
   - 正确表格 caller `acp_types.rs:421`；
   - 错误 caller 仍 FAIL。
5. 用修好的 verifier 复验现有 5 个 E0-P0 T-SYMBOL raw run，确认 r1–r5 全部 PASS；将复验结果写到各 run 的 `deterministic-reverify/` sidecar，不覆盖原 `symbol-review.json`。
6. 新增 `finalize_e0_p0_arm.py` 对 T-SYMBOL 的 RUN_IDS 改为 r6–r10（T-TEST/T-FEATURE 仍 r1–r5），因为将用修好的 verifier 重跑 5 个 T-SYMBOL；最终 15-run 不使用 r1–r5。
7. 重跑全部 `test_*.py`。

## 禁止

- 不得改生产 Rust、collector、既有 raw evidence、docs/ops、模型配置。
- 不得手工修改原始 `symbol-review.json` 或模型输出。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
