# DeepSeek Flash 最终独立审计与闭环报告

- 审计模型：`deepseek-flash-ago-222`（apigoto 直连，1M 上下文）
- 审计方式：assertion-checker 只读取证，六字段回执
- 最终判定：**PASS**

## 首轮 REJECT 摘要

首轮 DeepSeek Flash 审计认可生产 U-4/U-5/U-6，但拒绝证据链：

1. 新 binary 仍挂旧 `E0-BASE` arm，collector 判 `binary_drift`；
2. 手写 `p0-final-summary.json` 与 collector `run_status=invalid` 矛盾；
3. collector 不接受 compaction `usage_source=null` / `cancelled`；
4. T-SYMBOL 依赖人工 `SYMBOL_DECISION=PASS`；
5. repo guard 会误报 harness 自己并发写 evidence。

## 返工

- T5：新增 `E0-P0` arm 与正确 baseline；三处白名单放行；钉死 `QIDI_BIN`；repo porcelain 排除 evidence/target；新增确定性 `verify_symbol_answer.py`；新增自动 finalizer。
- T5 R1：修复 Windows 绝对路径、`crate\` 前缀、Markdown 表格 path+line 解析。
- T5 R2：T-SYMBOL definition/caller/readonly/manual_rc 全部来自确定性 review，旧字面 probe 仅溯源。
- T5 R3：调整顺序，先产生 answer-key/manifest/tree.diff/fixture hash，再运行 verifier。
- T6：collector 接受 estimate/null usage 的 error/cancelled，`ok+null` 仍 fail-closed；混合 usage_source 正确。

## 最终 PASS 证据

1. **arm/hash**：`E0-P0/binary.sha256` 与 15 run 均为 `3c91d399…83512dc`；collector 15 行 `run_status=valid`、`block_reason=null`。
2. **summary**：`p0-final-summary.json` 由 `finalize_e0_p0_arm.py` 自动生成；重放 `--out summary.repro.json` 与现有文件 diff 为 0。
3. **T-SYMBOL**：最终 5 个 run 均 `deterministic-answer-key-v1 / PASS`；活跃 harness 无 `SYMBOL_DECISION` 门。
4. **compaction**：null usage error/cancelled 与 estimate cancelled 合法；null usage ok 仍拒绝；混合聚合正确。
5. **repo guard**：evidence/target 不产生 porcelain 假阳性，普通源码变化仍检测；manifest 仍包含 evidence。
6. **样本集**：最终 15 个 run 固定为 T-TEST r1–r5、T-SYMBOL r6–r9+r12、T-FEATURE r1–r5；无效/被取代 run 未进入。
7. **生产回归**：U-4/U-5/U-6 三个 tracked 文件跨返工窗口哈希不变，内容与 `95afaf78` 生产 diff 一致。

## Closure 证据

- `audit-closure/finalize.exitcode=0`
- `audit-closure/finalize.diff.exitcode=0`
- `audit-closure/harness-tests.log`：151 tests，OK
- `audit-closure/task-metrics-recompute.json`：`matches_summary=true`
- `audit-closure/production-diff.sha256`：`ce4843fd38afdacba4ae6fbfe9cff8db6045e047218056a8901f5c2742ef570e`

## 残留风险

- 审计席自身无 shell，未独立执行 cargo/unittest；动态验收由指挥官复跑并落盘。
- 非 Windows 平台未实跑。
- 旧 `E0-BASE` r22–r26 仍保留为 binary-drift 无效证据，不参与最终基线。
