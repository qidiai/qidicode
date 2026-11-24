# qidicode Log 模块升级方案

- 日期：2026-11-24
- 状态：方案稿，尚未实现
- 目标：把 log 从“多个诊断文件”升级为 AI 开发系统的**持久证据底座**

> 当前工作树还有 S3b-1 的未提交半成品（tool cost events）。本方案实施前必须先完成或隔离 S3b-1，不能多编码手同时改 `cf-shell` 会话模块。

---

## 1. 为什么必须做

AI 开发系统的核心不是“打印了多少日志”，而是能否回答：

1. 这次任务为什么失败？
2. 模型在哪一次 request 开始偏航？
3. 哪个 tool receipt 触发了错误决策？
4. token 花在哪一步？
5. 权限、沙箱、取消、重试实际发生了什么？
6. 换一台机器能否复现？

当前 log 模块能记录一部分事件，但无法稳定回答这些问题。

---

## 2. 现状审计

| 模块 | 当前职责 | 主要问题 | 证据 |
|---|---|---|---|
| `unified_log` | shell/pager/desktop 结构化 JSONL 日志 | 全局单文件、同步写、5MB 截断、多进程竞争、Windows rename 风险 | `crates/codegen/cf-telemetry/src/unified_log.rs:27,139-240,255-300` |
| `debug_log` | 可选 per-session tracing firehose | 纯文本、无统一脱敏、每 session 常驻 fd、格式与 unified 不一致 | `crates/codegen/cf-telemetry/src/debug_log.rs:131-168,236-318` |
| `sampling_log` | `sampling_log` target → `sampling.jsonl` | 独立 writer/guard，复用 unified 的 trim，仍受 5MB 限制 | `crates/codegen/cf-telemetry/src/sampling_log.rs:19-69` |
| `hooks_log` | hooks/plugins 文本日志 | 独立 writer/guard、纯文本、无统一事件模型 | `crates/codegen/cf-telemetry/src/hooks_log.rs:39-109` |
| `memory_log` | memory 文本日志 | 独立 writer/guard、feature gate、无统一事件模型 | `crates/codegen/cf-telemetry/src/memory_log.rs:41-109` |
| `appender` | 非阻塞文件 writer 与 guard 注册表 | 已有正确方向，但只覆盖部分 logger，无轮转/压缩/丢弃指标 | `crates/codegen/cf-telemetry/src/appender.rs:14-45` |
| `external` / `otel_layer` | OTLP、脱敏、外部 telemetry | 与本地日志双轨，关联字段不统一 | `crates/codegen/cf-telemetry/src/external/`、`otel_layer/` |
| `cf-config::grok_home` | 日志根目录与 Unix 权限 | Windows 目录 ACL 未覆盖；日志文件权限需单独保证 | `crates/codegen/cf-config/src/paths.rs:35-63` |

### 2.1 严重问题

#### P0-A：长会话证据会被主动截断

`unified.jsonl` 达到 5MB 后读取整个文件、丢弃前半段。AI 任务恰好需要早期 request/tool 证据，这与诊断需求相反。

#### P0-B：热路径同步 I/O

`write_lines` 持有全局 `std::sync::Mutex` 并直接 `write_all`。在 Tokio 线程调用时可能造成阻塞，违反 R-040 的 async 边界原则。

#### P0-C：多进程共享同一文件

每个进程独立维护 `written` 计数，多个 qidi 进程同时 append/trim 同一路径。没有跨进程锁、segment 或 manifest，存在截断和丢日志风险。

#### P0-D：Windows trim 可能失败

`trim_file` 使用 `fs::rename(tmp, path)` 覆盖已存在文件；Windows 语义与 POSIX 不同，可能失败并持续重试。

#### P0-E：debug firehose 不脱敏

`format_event` 直接把 message/fields 写入文本文件，没有经过 `cf_secrets::redact_secrets`。调试日志可能包含 prompt、参数、路径或错误中的 secret。

#### P1-A：关联模型不统一

现有 `LogEntry` 只有 `sid`，没有统一的 `task_id/request_id/tool_call_id/event_id/sequence/schema_version`。成本事件只能把字段塞进 ad hoc `ctx`。

#### P1-B：没有查询面

只能 `snapshot_log` / `snapshot_session_log` 全量读取当前文件；没有 tail、filter、export、event show、doctor。

#### P1-C：logger 生命周期分裂

unified 同步 writer、debug/sampling/hooks/memory 各自 guard，flush 行为不一致，headless 短进程可能丢尾部日志。

---

## 3. 目标架构

### 3.1 推荐：提取依赖轻量的 `cf-log` crate

不要继续把所有本地日志塞进 `cf-telemetry`。

```text
cf-log
  ├─ event schema / IDs / sequence
  ├─ redaction adapter
  ├─ async segmented writer
  ├─ rotation / compression / retention
  ├─ query API
  └─ flush / health metrics

cf-telemetry
  ├─ product events
  ├─ Mixpanel / Sentry / OTLP
  └─ adapters → cf-log
```

理由：

- 本地日志不应依赖 Mixpanel、Sentry、OTLP、身份网络等重依赖；
- `cf-shell` 成本事件只需要稳定本地事件流；
- 可以独立测试轮转、崩溃、并发、脱敏；
- 外部 telemetry 成为消费者，而不是本地日志的入口。

### 3.2 统一事件信封

所有本地结构化日志使用同一 envelope：

```json
{
  "schema_version": 1,
  "event_id": "req:<request_id>:sampler:<sequence>",
  "ts": "2026-11-24T10:00:00.123Z",
  "level": "info",
  "source": "shell",
  "pid": 1234,
  "boot_id": "<uuid>",
  "binary_version": "0.1.220-alpha.4",
  "session_id": "<uuid>",
  "task_id": "<prompt/task uuid>",
  "request_id": null,
  "tool_call_id": null,
  "interaction_round_id": null,
  "sequence": 42,
  "event": "harness.task.cost.detail",
  "phase": "sampler",
  "outcome": "ok",
  "ctx": {}
}
```

约束：

- `event_id` 稳定、可重放去重；
- `sequence` 在 `(session_id, task_id)` 内单调；
- `interaction_round_id` 将同一模型响应及其工具回执批次归为一个轮次；sampler/tool proposed/tool receipt 必须带同一 round id；
- 未知字段保留但进入 `unknown_values`，不得静默 coercion；
- prompt、完整 tool output、auth、memory 不进入默认日志；
- 所有字符串在写入前统一脱敏。

### 3.3 存储布局

推荐 per-process segment + per-session manifest，避免多进程抢同一文件：

```text
~/.qidi/logs/
  sessions/
    <session_id>/
      manifest.json
      segments/
        <pid>-<boot_id>-000001.jsonl
        <pid>-<boot_id>-000002.jsonl.gz
  process/
    <role>-<pid>-<boot_id>.jsonl
  debug/
    <session_id>.txt              # legacy，保留只读兼容
  archive/
    <session_id>-<timestamp>.tar.gz
```

- 每个进程只写自己的 segment；
- session manifest 记录 segment 列表、hash、起止时间、event 数；
- 查询时按 `ts/sequence` 合并；
- 旧 `unified.jsonl` 保留只读迁移入口。

### 3.4 Writer

- 使用有界 mpsc + 批量写线程；
- 热路径只做 envelope 构造和入队，不做文件 I/O；
- 队列满时：关键事件（error/cost/safety）优先，普通 debug 可丢但必须计数；
- 提供 `queued/dropped/written/flush_failed` 指标；
- 退出、panic、headless 完成时 flush；
- 单 segment 默认 16MB，超过后原子切换新 segment；
- 旧 segment 异步 gzip；
- 默认保留 7 天或每 session 512MB，全局保留上限可配置。

### 3.5 脱敏

- 统一调用 `cf_secrets::redact_secrets`；
- debug firehose 也必须脱敏；
- 增加字段级策略：`prompt/tool_args/full_output` 默认禁止，显式 gate 才允许；
- 记录 `redaction_version`；
- canary secret 测试覆盖 msg、ctx、tool args、error chain、debug firehose、OTLP。

### 3.6 查询 CLI

```bash
qidi logs tail --session <sid> --follow
qidi logs query --session <sid> --task <tid> --event harness.task.cost.detail
qidi logs query --request <rid> --tool <tool_call_id>
qidi logs show <event_id>
qidi logs export --session <sid> --out <dir>
qidi logs doctor
```

`doctor` 至少检查：

- 日志根目录权限；
- segment/manifest 完整性；
- 未知 schema 数量；
- 丢弃/写入失败计数；
- 脱敏 canary 是否泄漏；
- 磁盘占用与保留策略。

### 3.7 一等指标视图

log 查询层必须原生提供以下聚合，不能只靠外部脚本临时拼：

- `model_requests`
- `tool_calls_proposed`
- `tool_calls_logical`
- `tool_dispatches`
- `tool_calls_completed`
- `interaction_rounds`
- `tools_per_round`
- `tokens_per_round`
- `rounds_without_progress`
- `verification_rounds`
- `post_tool_input_tokens`
- `redundant_tool_call_rate`

轮次聚合规则：

1. sampler detail 开始一个候选 round；
2. 其后同一 `interaction_round_id` 的 tool proposed/receipt 归入该 round；
3. 下一个 sampler detail 开始新 round；
4. 纯文本最终响应不计入工具交互轮次；
5. auth retry 只增加 physical dispatch，不增加 round；
6. 无外部 verified progress 的 round 计入 `rounds_without_progress`。

---

## 4. 与成本事件的关系

当前 S3a 的 `harness.task.cost.detail/sampler_metrics` 是 `cf-log` 的第一个消费者。

迁移顺序：

1. `cf-log` envelope 与 writer 落地；
2. cost events 改写入 `cf-log`；
3. collector 优先读 session segments，旧 unified 仅回退；
4. tool/fallback/compaction events 直接使用新 envelope；
5. E0 证据 manifest 增加 segment hash 列表。

不允许同时维护“新事件一套、旧日志一套”的长期双写；双写只能存在于一个迁移版本，并带开关和退出日期。

---

## 5. 实施切片

### L0：事件契约与只读查询模型

- 新增 `cf-log` crate 的 `LogEvent`、IDs、sequence、schema validation；
- 不改生产 writer；
- 提供内存/JSONL reader；
- 测试未知字段、重复 event、冲突 payload、缺失必填 ID。

**验收**：纯契约测试通过；现有日志无需迁移即可读取。

### L1：异步 segmented writer

- 有界 channel、批写、segment 轮转、gzip、retention；
- flush/drop 指标；
- Windows/POSIX 原子替换测试；
- 多进程并发写测试。

**验收**：长会话写入 >100MB 不丢早期事件；热路径无同步文件 I/O；崩溃后 manifest 可恢复。

### L2：统一脱敏

- unified/debug/sampling/hooks/memory 全部接入统一 redactor；
- debug firehose canary 测试；
- 字段级 gate。

**验收**：所有 logger 原始字节扫描 secret=0；正常诊断字段保留。

### L3：迁移 unified 与 cost events

- `unified_log` 变成 `cf-log` adapter；
- 旧 `unified.jsonl` 只读兼容；
- S3a/S3b cost events 写入 session segments；
- collector 支持新格式。

**验收**：旧测试不回退；新 E0 run 能从 segments 重算完整成本。

### L4：查询 CLI 与 doctor

- tail/query/show/export/doctor；
- JSON 输出；
- session manifest 校验。

**验收**：给定 session/request/tool 能定位完整事件链；doctor 能识别损坏 segment 和 secret canary。

### L5：统一其余 logger

- sampling/hooks/memory/debug 改为 `cf-log` 的不同 target/view；
- 删除重复 writer/guard；
- 保留环境变量兼容。

**验收**：行为兼容；文件句柄和线程数不随 session 数无限增长。

### L6：诊断产品化

- token/cost 汇总；
- tool latency/retry/error hotspot；
- “任务失败时间线”导出；
- OTLP 使用同一 IDs。

**验收**：一次失败任务能自动生成可读时间线，不需要人工 grep 多个文件。

---

## 6. 测试矩阵

| 场景 | 必须验证 |
|---|---|
| 长会话 >5MB / >100MB | 早期事件仍可查，segment 轮转正确 |
| 多进程同 session | 不丢行、不交叉损坏、manifest 可合并 |
| Windows rename | 不使用会失败的覆盖 rename；原子切换有测试 |
| 进程崩溃 | 最后完整 JSONL 行可恢复，半行隔离 |
| headless 退出 | flush 后事件可读 |
| 队列满 | drop 计数准确，关键事件优先 |
| secret canary | msg/ctx/args/error/debug/OTLP 均无泄漏 |
| 未知 schema | 进入 unknown_values，不静默转换 |
| 重复 event | 同 payload 去重，冲突判无效 |
| task/request/tool 关联 | 单调用链可完整还原 |
| 旧 unified.jsonl | 只读兼容，不被新 writer 覆盖 |
| 权限 | Unix 0700；Windows 文件 ACL 有实证 |

---

## 7. 迁移与回滚

- 第一阶段不删除旧文件、不改变环境变量；
- 新 writer 默认写到 `logs/v2/`，稳定后再切默认；
- 回滚开关：`QIDI_LOG_ENGINE=legacy|v2`；
- 至少保留一个版本的只读旧格式支持；
- 不在 `cargo clean` 半径内保存唯一证据；
- 迁移脚本必须幂等、可预览、可校验 hash。

---

## 8. 风险

| 风险 | 缓解 |
|---|---|
| 新日志系统本身拖慢 agent | 有界异步 writer、基准测试、关键事件优先 |
| 日志量爆炸 | segment/gzip/retention/全局上限 |
| 脱敏误伤诊断信息 | 字段分级、可审计 redaction version、canary 回归 |
| 多进程查询顺序错误 | boot_id + sequence + ts 联合排序 |
| 迁移期双写失真 | 单版本迁移、明确退出日期、collector 去重 |
| 过度设计 | L0-L2 先落地，CLI 和诊断产品化后置 |

---

## 9. 待拍板项

1. 是否同意提取独立 `cf-log` crate；
2. 默认 segment 大小（建议 16MB）；
3. 默认保留周期（建议 7 天 + 每 session 512MB + 全局上限）；
4. 是否允许 debug firehose 记录 prompt/tool args（建议默认禁止）；
5. `QIDI_LOG_ENGINE` 迁移开关保留多久；
6. 是否把 `qidi logs` 作为公开 CLI 能力。

---

## 10. 推荐第一步

先做 **L0 + L1**：

- 统一事件信封；
- 异步 segmented writer；
- 轮转、压缩、保留；
- 多进程与 Windows 测试。

不要先做漂亮 UI，也不要先把所有 logger 一次性搬完。先把“写得进、丢不了、查得到、不泄密”这四件事做实。
