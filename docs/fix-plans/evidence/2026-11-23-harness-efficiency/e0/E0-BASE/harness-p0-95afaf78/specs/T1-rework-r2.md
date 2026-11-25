# T1 返工单 R2

## 冻结部分

- R1 已闭环的 capability、terminal、legacy gate、零值 provenance 全部保留，不得回退。

## 唯一必须修

- `collect_e0.py::apply_fallback_metrics` 入口统一检查 `sampler_events["errors"]`：只要相关 unified JSONL 存在任何解析/语义错误，`fallback_count`、`rework_count`、`fallback_kinds` 全部 `null + miss`，不得进入零值或非零分支。
- 新增反例测试：合法 fallback detail + 损坏 JSON 行 → 三字段均 null/miss。
- 重跑完整 `python -m unittest discover -s target/tmp/harness-efficiency-plan -p 'test_collect_e0*.py' -v`。

## 禁止

- 不得改生产 Rust、既有证据、docs、模型配置。
- 不得碰 external_otlp_* / src/external/**。
- 不得 commit/push、清理磁盘、杀进程。

## 回执

六态之一 + 改动文件 + 真实命令输出 + 未验证项；以 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP` 结尾。
