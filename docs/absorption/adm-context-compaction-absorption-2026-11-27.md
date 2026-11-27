# ADM 上下文与工具输出处理吸收方案（2026-11-27）

> **2026-11-27 更新：B2 代码已整套移除。** 模型可见 terminal receipt（full/report renderer、`QIDI_TERMINAL_RECEIPT_MODE`、`BashOutput.receipt`、`TerminalReceipt*` 类型、`receipt_metadata`）已从代码删除，模型可见行为回到 legacy prompt/CCO；B1 capture 证据（`TerminalRunResult.capture`、`terminal_capture`、`StreamingSha256`）与 terminal 死循环修复保留。本文后续路线（入口压缩、分层事实、有界证据读取、工具特异性摘要）仍为权威方向，文中对 B2 receipt 的描述仅作历史背景。

## 0. 结论

ADM 的做法不是“给 terminal 输出套一个结构化 receipt”，而是**工具结果入口压缩 + 分层上下文 + 确定性事实 + 可寻址归档 + 混合召回 + 固定前缀预算**。qidicode 的 B2 full/report 两轮 E1 已证明通用 receipt 路线不达标；本方案吸收 ADM 的分层思想，但明确不复制其全部复杂度。

## 1. ADM 的关键机制（文档级证据）

来源：

- `G:/adm/doc/admAgent-context-compaction-flow.md`
- `G:/adm/doc/admAgent-fact-block-and-recall-refs-plan.md`
- `G:/adm/doc/admAgent-server.md`
- `G:/adm/doc/admAgent-prefix-budget-plan.md`

本地 checkout 缺 `admAgent/` 源码，以下为文档级实证，未修改 ADM。

### 1.1 工具结果入口压缩

- 每个工具结果超过阈值（上下文窗口 6%，夹 2k–12k token）立即压缩。
- 保留 head 25 行 + tail 25 行 + 最多 50 行 error/warning/stack 信号行；只有中段送 LLM 摘要。
- 摘要失败、取消、超时（90s）或收益不足（未缩到原 90% 以下）→ 确定性截断，原始大输出不进历史。
- 一次性摘要调用关闭 thinking，避免浪费延迟/token。

### 1.2 分层上下文

五条 Rail：

1. protected anchors（约束/目标/决策）；
2. working memory（当前未压缩消息）；
3. episodic summary（滚动摘要）；
4. retrieval archive（SQLite，带稳定 `#N`）；
5. externalized state（事实块、项目记忆）。

被压缩消息只标记，不删除；完整 transcript 仍保留。

### 1.3 确定性事实块

- 代码从 ToolCall/ToolResult 抽 Modified/Created/Commits/Archived，模型不参与。
- 整块 ≤600 字符，每类 10 条，路径裁最长公共前缀。
- 禁止 JSON/tag 形状，避免弱模型在普通对话里模仿。
- 跨压缩“渲染 → 回解析 → 剥离 → 合并”，不重复累积。

### 1.4 可寻址归档与混合召回

- `#N` 为会话内稳定消息序号；归档条目永不回收编号。
- `recall query`：n-gram + 实体 + 可选向量 + LLM query rewrite，RRF 融合。
- `recall range`：20 条/页；`expand`：≤5 条；单条/总预算有硬上限。
- 诚实截断：写明 shown/total/page、缺失编号的最近区间、下一步怎么读。
- 被动召回有严格门槛与配额；向量只是可选一路，不是唯一检索器。

### 1.5 固定前缀与轮次预算

- 系统提示 + 工具 schema 每轮重发，实测约 9.4k token，并用单测硬限制。
- 长脚本/机械细节从工具描述搬进 skill；同一规则不在多处重复。
- 统一 CJK-aware token 估算，并用 provider `prompt_tokens` 锚定校准。
- 压缩有冷却、无进展熔断、明确错误；所有丢弃先归档。

### 1.6 子代理契约

`task.md.tpl` 明确：子 agent 输出回给调用方而不是 CLI；要求给路径与片段，去掉“one word answers”。子代理结果仍走同一套工具结果入口压缩/归档。

## 2. qidicode B2 的实测教训

- full B2：18/18 receipt 比原始输出更大，中位数 2.74×；元数据约占 63%，长路径重复两次。
- report：receipt 降到约 1.1KB，但模型回读 retained file/重跑命令；工具调用 4.33→9.27、模型请求 4.13→8.2、token 中位数约 2.16×、墙钟 +37.5%。
- 结论：receipt 字节不是主要成本；轮次与重复上下文才是乘数。通用 receipt 路线暂停，B2 默认关闭（§2.23）。

## 3. 吸收原则

1. **默认关闭**：任何新的模型可见压缩都必须是 opt-in，实验证明收益后再默认。
2. **小输出透传**：不为 46B–1KB 输出套 KB 级模板。
3. **确定性优先**：常见工具先做规则摘要，LLM/向量只处理真正 unstructured 的长内容。
4. **决策层与证据层分离**：模型只看摘要；raw output、hash、range、chunk 进 sidecar/archive。
5. **稳定 evidence id**：不给模型 URL 编码原始路径；提供有界 `read_evidence`。
6. **混合检索**：BM25/n-gram/实体 + 可选 S5 向量；S5 不单独承担长日志检索。
7. **整任务验收**：看总 token、轮次、墙钟、成功率/返工，不看 receipt 大小。
8. **真实收益判定**：摘要没显著变小就回退透传/确定性截断，禁止“假压缩”。

## 4. 建议架构

```text
tool result
  ├─ small? ───────────────────────────────→ legacy passthrough
  └─ large?
      ├─ deterministic extractor (cargo test/git diff/grep/ls/...)
      │    └─ high confidence & meaningful gain? → decision summary + evidence refs
      ├─ unstructured long text
      │    ├─ head/tail/signal lines
      │    ├─ optional LLM middle summary (timeout + gain check)
      │    └─ evidence store: raw + hash + ranges + chunks
      └─ retrieval: BM25/n-gram/entity + optional S5 embedding (hybrid)
```

模型可见 schema 保持小而稳定：

```json
{
  "schema_version": 1,
  "status": "ok|error|timeout|partial",
  "summary": "...",
  "key_findings": ["..."],
  "errors": [{"message": "...", "evidence_ref": "ev#12"}],
  "artifacts": [{"kind": "test_result|diff|matches", "evidence_ref": "ev#12"}],
  "confidence": 0.0,
  "truncated": false
}
```

审计元数据（完整路径、session/pid、hash、byte ranges）只进 evidence store/日志，不进 prompt。

## 5. 分阶段实施建议

### Phase 0（已废弃）：B2 默认关闭

> 2026-11-27 更新：B2 模型可见 receipt 代码已整套删除，`QIDI_TERMINAL_RECEIPT_MODE` 不再存在；本节仅记录当时的过渡决策，后续以本吸收方案的 Phase 1 起继续。

### Phase 1：只加观测，不改行为

- 记录每个工具结果 raw bytes/tokens、最终进入 prompt 的 bytes/tokens、工具调用数、模型请求数、interaction rounds、固定前缀 token。
- 建立“节省/新增”账本，确认主要成本到底在哪一层。

### Phase 2：自适应透传 + 工具特异性摘要

优先实现：

- `cargo test`：test result、失败用例、退出码；
- `git diff`：文件列表、统计、关键 hunk；
- `grep`：匹配行/数量；
- `ls`/小输出：透传。

每个摘要器必须输出 `confidence` 与 `evidence_ref`；低置信度直接透传。

### Phase 3：证据层与有界读取

- raw output content-addressed 存储；
- 稳定 `evidence_id`、byte/line ranges、chunk；
- `read_evidence(id, range, max_bytes)`；
- `search_evidence(query, top_k, max_bytes)`，BM25 + 可选 S5；
- 空 chunk/重复 chunk/纯模板 chunk 过滤；向量 int8 量化。

### Phase 4：可选 LLM 中段摘要

- 只对 unstructured 长文本；
- head/tail/signal 保留；
- 90s 超时、thinking disabled；
- 收益不足 10% 即回退；
- 摘要失败不阻塞主回路。

### Phase 5：E1 复验

- 同一 harness、同一任务、15 对起步；
- Go：token 中位数下降 ≥10%、均值下降 ≥5%，成功率/返工不降，墙钟中位数 ≤+5%；
- 任何安全/错误检测回归一票否决。

## 6. 明确不做

- 不重启通用 receipt 默认开启。
- 不做向量唯一检索。
- 不把原始路径/审计元数据塞回 prompt。
- 不为小输出调用 LLM/embedding。
- 不在没有真实日志 benchmark 前上线 S5 检索。
- 不复制 ADM 的全部压缩参数；参数必须按 qidicode 实测重新标定。

## 7. 风险与回退

| 风险 | 控制 |
|---|---|
| 摘要漏掉关键错误 | signal 行保留 + evidence fallback + 低置信度透传 |
| 模型回读证据导致轮次反增 | 有界 read_evidence + 摘要必须含决策所需信息 |
| S5 极性/对立词区分弱 | 与 BM25/实体/规则混合，不做唯一排序器 |
| 复杂度失控 | 分阶段、每阶段独立开关与 E1 门禁 |
| 固定前缀继续膨胀 | 前缀预算单测 + 工具描述去重/skill 化 |

## 8. 验收指标

- 整任务 total tokens（mean/median）；
- model requests / interaction rounds / tool calls；
- wall time；
- success / rework；
- error-window 与 PR/commit signal 召回率；
- evidence read 次数与平均读取字节；
- 固定前缀 token；
- 所有新路径的 fallback 覆盖率。

## 9. 证据路径

- qidicode E1 full B2：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1/summary-full-b2/`
- qidicode E1 report：`docs/fix-plans/evidence/2026-11-23-harness-efficiency/e1/summary-report/`
- B2 根因审计：`G:/qidiwork-docs-working-tree/审计评审/2026-11-27-B2收益未达标原因审计.md`
- 白泽 S5 评估：`G:/qidiwork-docs-working-tree/审计评审/2026-11-27-白泽S5向量模型评估.md`
- ADM 文档：上述 `G:/adm/doc/` 四份。
