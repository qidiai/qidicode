# 外部 provider 429 处理修正：直接报错，不做换 key 重试与跨模型降级

- 日期：2026-11-09
- 状态：待实施
- 影响面：`/opt/codely-relay`（云端中转，生产）

---

## 1. 问题

### 1.1 上游约束（官方文档实证）

`https://developer.ant-ling.com/zh-CN/docs/api-reference/api-guide/queries-per-second/`：

> **QPS：每秒钟 2 次请求上限**，超出将提示 `429 - Rate limit reached for requests`
> **Timeout：同步调用存在 90s 的超时时间**

`chat/openai` 页另有一条：`thinking.type` 默认 `enabled`（3.0/3.1/3.2 系列默认开深度思考）。

### 1.2 限流维度实测（2026-11-09，服务器侧）

| 实验 | 来源 IP | 操作 | 结果 |
|---|---|---|---|
| A | 服务器 | key#1 连打 3 发（0.2s 间隔） | 429 ×3 |
| B | 服务器 | key#1/2/3 各 1 发（0.2s 间隔） | 429 ×3 |
| D | 服务器 | 等 8s 后 key#1/2/3 各 1 发 | 429 ×3 |
| E | 服务器 | 等 8s 后 key#1 间隔 1.2s 两发 | 200 / 200 |
| **F** | **笔记本（另一 IP）** | **key#1 连打 3 发（0.2s 间隔）** | **200 / 200 / 200** |
| G | 笔记本 | 间隔 1.2s 两发 | 200 / 200 |

结论：**限额按调用方 IP 计**（同一把 key 同样打法，服务器出口被限、笔记本出口全过）。间隔 1.2s（<2 QPS）即正常。

### 1.3 我们的设置如何放大问题

`routes/proxy.py`：

```python
retryable = {401, 402, 403, 429}          # L3086
_FALLBACK_TRIGGER_STATUS = frozenset({401, 402, 403, 429, 503})   # L3444
```

外部 provider 一次请求的最坏上游调用数：

```
客户端 1 个请求
  → key#1 → 429
  → 换 key#2 → 429          （L3194 流式 / L3360 非流式）
  → 换 key#3 → 429
  → _forward_with_fallbacks 命中 429 → 跨模型降级（L3465）
  = 最多 4 次上游调用，且全部落在同一个已超限的时间窗内
```

`proxy.log` 末 400 行相关记录中 **429 出现 305 次**。越限流越重试、越重试越限流。

---

## 2. 方案

### 2.1 摘掉 429 的两种"自动重打"，改为直接报错

| 位置 | 现在 | 改为 |
|---|---|---|
| L3086 `retryable` | 含 429 → 换 key 重试 | 429 不再触发换 key |
| L3444 `_FALLBACK_TRIGGER_STATUS` | 含 429 → 跨模型降级 | 429 不再触发降级 |

效果：上游 429 时**立即把上游原文返回客户端**（`_openai_error` 已带上游 message），客户端能看到 "Rate limit reached for requests" 及 request id，从而知道是限流而非模型故障。

### 2.2 per-provider 可配置（不能全局一刀切）

modelscope 的 3 把 key 是 3 个独立账号，某把日配额耗尽时换一把**确实有用**。因此新增配置：

```json
"provider_retry_status": {
  "antling": [401, 402, 403]
}
```

- 语义：该 provider 的"换 key 重试"状态集；未配置的 provider 用默认 `[401, 402, 403, 429]`（**行为不变**）。
- 读取加 5 秒 TTL 缓存，避免每请求读盘（`load_config()` 本身不缓存）。
- 跨模型降级（`_FALLBACK_TRIGGER_STATUS`）**全局**去掉 429——理由：限流时换模型只是把压力转嫁给另一个上游，且用户明确要求直接报错。若个别模型确需保留降级，用 `model_fallbacks` 里该模型不配降级链即可（已是现状能力）。

### 2.3 明确不动

| 位置 | 机制 | 为什么不改 |
|---|---|---|
| L355 / L480 / L513-515 / L1661-1671 | 主账号池按 `Retry-After` 在预算内等待重发 | 另一套成熟机制，主池不走外部 key 池 |
| L3289 / L3382 | provider 级"全 key 配额耗尽"冷却 | 好机制，保留 |
| L2137 / L2491 | cline / minicode 自己的 429 冷却 | 不同代码路径 |
| L822 / L2988 | 流式 peek 判负 / affinity 解绑归类 | 与本次无关，且 429 归"软失败"是正确的 |
| L1218 | Retry-After 头透传 | 客户端需要这个信息 |

### 2.4 不在本期做（记录待立项）

- 出口令牌桶限流（per-provider QPS 排队）：先看摘掉重试放大后的实测数据再决定。若 429 仍频繁，再立项——它有线程排队风险，需要单独设计。
- 非流式超时对齐上游 90s（现为 120-300s）。
- antling key 数调整（3 把 = 3 账号，限额按 IP，保留即是有效容灾）。
- modelscope billing 探针 404 空转（每 3 分钟一次 `/dashboard/billing/*`）。

---

## 3. 兼容性与回滚

| 维度 | 说明 |
|---|---|
| 未配置的 provider | 行为逐字节不变（默认集含 429） |
| 配置后 | 热加载生效，无需重启 |
| 回滚 | 删掉 `provider_retry_status.antling` 配置项，或把该项改回 `[401,402,403,429]` |
| 客户端可见变化 | antling 遇 429 时**立即报错**（原来要等 3 次重试 + 可能的降级），延迟大幅下降，错误信息含上游原因 |

---

## 4. 测试要求

落 `/opt/codely-relay/tests/test_429_direct_error.py`，标准库 unittest，覆盖：

1. `provider_retry_status` 未配置 → 默认集含 429（回归保护）；
2. 配置 `antling: [401,402,403]` → 429 **不**在重试集内；
3. `_FALLBACK_TRIGGER_STATUS` 不含 429、仍含 401/403/503；
4. TTL 缓存：配置变更在 5 秒内生效、缓存命中时不重复读盘；
5. 上游 429 时 `_forward_external` 只调用一次 `pick_key`（用 mock 计数，证明不再放大）。

---

## 5. 验收

上线后 2 小时与上线前对比（`proxy.log` + `token_stats.json`）：

| 指标 | 预期 |
|---|---|
| antling 429 次数 | 显著下降 |
| 单次请求的上游调用数 | 从最多 4 降到 1 |
| antling 成功请求的 p50 延迟 | 下降（不再等 3 次重试） |
| 其他 provider 错误率 | 不变（回归保护） |

---

## 6. 代码锚点

| 文件 | 行 | 内容 |
|---|---|---|
| `routes/proxy.py` | 3086 | `retryable = {401, 402, 403, 429}` |
| `routes/proxy.py` | 3194 / 3360 | 流式 / 非流式的 `not in retryable` 判断 |
| `routes/proxy.py` | 3444 | `_FALLBACK_TRIGGER_STATUS` |
| `routes/proxy.py` | 3465 / 3486 | 降级触发判断 |
| `routes/proxy.py` | 3049 | docstring 里的 401/402/403/429 说明（需同步更新） |
| `routes/proxy.py` | 3328 | 注释"401/402/403/429 换下一个"（需同步更新） |
| `routes/proxy.py` | 3439 | 注释"402/429 额度耗尽"（需同步更新） |

---

## 7. 实施记录（2026-11-09）

### 7.1 上线过程

| 步骤 | 结果 |
|---|---|
| 本地改动 + 测试 | 86/86 通过（原 80，新增 6） |
| 首次部署脚本 | **PowerShell 解析内联 Python 失败，脚本在第 2 步中止，生产未动**——无半成品 |
| 拆分重跑 | 成功：代码 + 配置 + 测试一起上，服务重启，`active` |
| 配置写入 | 文本级外科手术（config.json pricing 节有大小写折叠重复键，不能整文档 dump），三重闸门：可解析 / 重复键数量不变 / 顶层成员不丢 |
| 生效验证 | `antling → [401,402,403]`、`modelscope → [401,402,403,429]`、`fallback → [401,402,403,503]` |

### 7.2 审计（codely-flash，81 次工具调用，含变异实验与生产 tar 逐行核对）

裁定：**已上线，核心行为正确，不需回滚**；生产实测 0.2s 连打 3 发 → 每发只打 1 次上游，100-160ms 直接回 429，"换下一个 key"日志 0 次（改动前最坏 4 次/请求）。

抓到 3 中 5 低，全部已修：

| 编号 | 严重度 | 问题 | 修法 |
|---|---|---|---|
| D-1 | 中 | **流式 429 不带上游原因**（流式占请求 98%），客户端只看到 `upstream returned 429`，无法区分限流与模型故障 | 新增 `_safe_upstream_detail()`：提取 `error.message`、压成一行、**剥 request id**、截断 300 字符，拼进错误体 |
| D-2 | 中 | **冷却语义漂移**：429 不再重试 → 首把 key 的 429 就走到"全 key 配额耗尽"判定，一次 0.5 秒能恢复的 QPS 限流会冻 provider 15 分钟 | 两处判定加 `and 429 in retryable` 守卫——只有真试完全部 key 才冷却 |
| D-3 | 中 | 关键测试**靠异常通过**：假响应缺 `.content` → 装配处抛错 → 被 except 吞 → 只剩计数断言 | 补全假 Client（`build_request`/`send`/`content`/`headers`）+ mock `providers.get_client`；断言 `status==429` 且正文含上游原因；异常一律算失败 |
| D-4 | 低 | 视觉回落链仍把 429 当换模型条件 | 同步摘掉，只留 500/502/503 |
| D-5 | 低 | `provider_retry_status: {"p": []}` 空列表静默回退默认 | 改为显式"空集"语义，补用例 |
| D-6 | 低 | 非流式 429 丢 `Retry-After` | 白名单透传 |
| D-8 | 低 | 503 降级测试不断言返回状态 | 已补 |

### 7.3 挖出的一个真问题：本地测试环境原本不完整

修 D-3 时发现**本地暂存区缺 15 个 relay 模块**（`atomcode`/`opencode`/`anthropic`/`auth`/`db`/`classify_failure`/`redact`/`seedguard`/`media_budget`/`routes.media`/`main.py` 等），`import routes.proxy` 早失败。补齐后流式路径才第一次真正执行，随即暴露假 Client 缺 `build_request`、未 mock `providers.get_client` 两个问题。

**教训**：此前"80/80 通过"的含金量要打折扣——有一部分测试根本没跑到目标代码。现在的 86/86 中，流式与非流式两条路径都真实跑通。

### 7.4 修 D-3 时定位到的代码事实（复用价值）

- `routes/proxy.py:3118` 与 `:3307`：`client = providers.get_client(pname, prov.get("proxy_url"))`——**client 不是 `httpx.Client` 直接构造**，mock 它拦不到，必须 mock `providers.get_client`。
- 流式分支用 `client.build_request(...)` + `client.send(req, stream=True)`；非流式用 `client.post(...)`。
- 流式错误走 `_openai_error(...)` → 内部 `jsonify` → **需要 Flask app context**；app 对象在 `main.py`（`routes.proxy` 只持有 blueprint）。
- `_openai_error` 返回 `(body, status)` **tuple**，非流式返回 `Response` 对象——测试断言要兼容两种形态。

### 7.5 验收状态

- 上线至今生产未自然出现 antling 429（下午时段请求量低），§5 的量化验收（429 次数、p50 延迟）**待窗口数据**。
- 客户端侧风暴风险已评估：qidicode `is_retryable()` 含 429，但有 `RATE_LIMITED_RETRY_THRESHOLD=2` 上限、退避 2s→4s 封顶 30s，且 `is_failover_error` 只认 5xx，不会因 429 换模型。

### 7.6 回滚

| 方式 | 操作 |
|---|---|
| 配置回滚 | 删 `config.json` 顶层 `provider_retry_status`（热加载，秒级，恢复"429 也重试"旧行为） |
| 代码回滚 | `routes/proxy.py.bak-auditfix-20261109-*`（审计修复前）/ `.bak-429fix-20261109-110001`（最初版） |
