# 外部 provider key 池接入会话粘性（护 prompt cache）· v2

- 日期：2026-11-08（v2 为审计后修订版，**以此版为准**）
- 状态：待实施
- 影响面：`/opt/codely-relay`（云端中转，生产）
- 上游文档：v1 方案 + k3.1 独立审计报告（裁定"需修改后实施"）

---

## 1. 问题与实测证据

### 1.1 现象

同一会话的连续请求在外部 provider 的多把 key 之间轮换，导致上游 prefix cache 反复 miss，输入按全价计费。

`token_stats.json` 实测（2026-11-08 21:00 快照，审计席独立复算一致）：

| 通道 | key 数 | 各 key 命中率 | 实际整体 |
|---|---|---|---|
| `antling` / Ling-3.2-flash | 4 | 10.11% / 0% / 0% / 45.40% | **10.7%** |
| `modelscope` / Qwen3.8-Flash-Next | 3 | 30.4% / 20.1% / 13.2% | **23.1%** |
| `r4` / deepseek-v4.1-flash | 1 | — | **49.2%** |
| `kimi-ai` / k3.1-pro | 1 | — | **49.1%** |
| `stepplan` / step-5-preview | 1 | — | 48.4% |
| `apigoto` / deepseek-flash | 1 | — | 46.9% |

单 key 通道稳定在 **46–49%**；多 key 通道被稀释到 **10–30%**。
注意：49% 是**当前观测参照**，不是保证可达的理论上限（不同 provider/模型不可直接类比）。

### 1.2 折算缺口

| 通道 | 实际命中 | 参照 49% | 少命中 tokens |
|---|---|---|---|
| Ling-3.2-flash | 10.7% | 49% | 591,956 |
| modelscope Qwen3.8-Flash-Next | 23.1% | 49% | **341,952,065** |

缺口部分按**全价输入**计费而非缓存价。全量统计中 `cache_write_tokens` 恒为 0，即上游不单独计缓存写入费，成本全部体现在命中/未命中的输入价差上。

### 1.3 中转自身无内容缓存（排除"缓存越堆越大"的误解）

`proxy_core` 内 cache 类实现共 5 处，均非 prompt/response 缓存：

| 位置 | 内容 | 上限 |
|---|---|---|
| `keystore.ApiKeyCache` | 上游账号 token | 50min TTL，按 uid 覆盖 |
| `affinity` 内存表 | 会话 → 账号/key 绑定 | 512 条 LRU + 24h 过期 |
| `providers._cache` | config.json 按 mtime | 单份 |
| `proxy._models_agg_cache` | 模型列表聚合 | TTL 击穿 |
| `admin._provider_cache` | 面板数据 | TTL 击穿 |

所以问题**不是存储增长，是命中率稀释**。

---

## 2. 根因

`providers.pick_key()`（`proxy_core/providers.py:478-515`）选号只做：过滤 `disabled`/`weight<=0`/`exclude`，再按"在途请求数 / weight"取最低、同负载轮转。**完全不看会话**。

`proxy_core/affinity.py` 已实现完整会话粘性，auto 档策略正是为保护缓存设计：

> turn 内必粘；跨 turn 仅当 `last cache_read≥1024` 且距今 <300s。

但其 docstring（`affinity.py:1-6`）明确限定作用域：

> 只覆盖主账号池选号路径……cline/minicode/**external 三外部通道各有独立 pick，列二期**。

即：防缓存打散的能力早已存在，只是从未接到外部 key 池上。

---

## 3. 方案（v2 修订后）

### 3.1 `providers.py`：`pick_key` 加 `prefer_label` + 新增 `usable_key_count`

```python
def pick_key(prov: dict, exclude: set = None, prefer_label: str = None) -> dict | None:
def usable_key_count(prov: dict) -> int:   # 非 disabled 且 weight>0 的 key 数
```

- `prefer_label` 为**新增关键字参数，默认 `None`**，`routes/admin.py:3216`（注水探针）等现有调用方行为不变；
- 生效位置：必须在 `disabled`（`:494`）→ `weight<=0`（`:497`）→ `exclude`（`:498-499`）→ 空池/单 key 早退（`:500-503`）**之后**、负载计算（`:504-515`）**之前**。顺序不可调，否则能复活停用 key；
- 命中且仍在可用集合内 → 返回该 key（有意覆盖负载/轮转结果）；
- 未命中（停用/权重 0/被 exclude/池外 label）→ 落回现有负载选择，与现状逐字节一致；
- `usable_key_count` 不看 `exclude`（exclude 是每请求的），并补 0/1/多 key/全停用四种情形测试。

### 3.2 `affinity.py`：新增 `pick_prefer_external`（**必须改 affinity**）

**v1 的"不改 affinity"限制已作废**——审计 D-01 证明绕不开：

`pick_prefer()` 内部走 `_account_state(uid)`（`:170-195`），把 uid 当主账号池 `user_id` 查状态。外部 key label 不在主池 → 绑定恒判 `cold` → **粘性一次都不生效**。

```python
def pick_prefer_external(session_key: str, turn: bool) -> tuple:
    """外部 provider key 池的粘性偏好：不查主账号池状态。

    key 是否真的可用由 providers.pick_key 的 disabled/weight/exclude
    过滤最终裁决。turn 语义与 why 码与 pick_prefer 一致。
    """
```

- 复用 `_TABLE` / LRU / TTL / 落盘，**不新建存储**；
- 内部**不读** `features.affinity`（见 3.5，避免主池开关反向卡外部通道）；
- 同时把 `_extract_cache_read`（`:250-265`）的字段表扩展到与 `stats.py:27-56` 同源（补 `prompt_cache_hit_tokens`、顶层 `cached_tokens`），否则外部通道跨 turn 恒判 `no-data`；保留"字段缺失"与"显式为 0"的区别。

### 3.3 `_forward_external`：计算命名空间会话键并注入 prefer

`routes/proxy.py:2914`。在进入选号循环前：

```python
ext_skey = None
ext_prefer = None
ext_turn = True
if _feature_external_key_affinity() and providers.usable_key_count(prov) > 1:
    base_skey = affinity.session_key(
        data, request.headers, getattr(g, "api_key_label", None), request.remote_addr)
    ext_skey = "ext:%s|%s" % (prov["name"], base_skey)   # 命名空间隔离
    ext_turn = not affinity.is_turn_continuation(data)
    ext_prefer, ext_why = affinity.pick_prefer_external(ext_skey, ext_turn)
```

要点：

1. **命名空间必须带 provider 名**：affinity 表是 `session_key → uid` 单层映射（`:99-104`），不加前缀会和主池绑定互相顶掉；
2. **仅在建站 key 数 > 1 时计算**：单 key provider 选号结果与现状完全相同，零行为变化，也省掉加锁开销；
3. `session_key()` 四级 fallback 与 `is_turn_continuation()` 双协议判定**沿用主池实现，不得自造**；
4. 两处选号点（`:3041` 流式、`:3191` 非流式）改为 `providers.pick_key(prov, exclude=tried or None, prefer_label=ext_prefer)`；
5. `model_fallbacks` 降级时会重新进入 `_forward_external()`（`:3288`、`:3309-3311`），`ext_skey` 按新 `prov["name"]` 重新生成——**不得跨 provider 传递旧 ext_skey**（否则串绑定），并补一条 A→B 降级隔离测试。

### 3.4 成功 / 失败记录

**成功（仅成功）**：

- **非流式**：在 usage 落账处（`:3228-3246`）以 `if ext_skey:` 守卫后调
  `affinity.record_success(ext_skey, entry["label"], model, usage, ext_turn)`。
  `record_success` 不拒绝空键，直接传 `None` 会写空键绑定，守卫是必须的。
- **流式**：`saw_done`/`usage_captured`/`entry` 都是 `_stream_body()`（`:856-1145`）与 `_open_stream()`（约 `:3007`/`:3041`）的局部变量，`_forward_external` **拿不到**。
  正确做法：在外部 `Response` 装配点（约 `:3161-3166`）给既有 `_stream_body()` 显式传
  `session_key=ext_skey`、`turn_boundary=ext_turn`、`record_uid=<选中 key label>`，
  复用其现成的 `if session_key and saw_done` 记录逻辑（`:1120-1122`）。
  - `_stream_body` 的 `record_uid` 为**新增参数，默认 `None`**（主池仍传账号 uid，行为逐字节不变）；
  - **不得**在 `_forward_external` 内再写一份 `record_success`，否则重复写绑定、重复计 turn；
  - 沿用"成功才记忆"：仅上游吐完 `[DONE]`（`saw_done`）后记录，截断流不得覆写；
  - 某条流式路径确实取不到 usage 时可传 `None`（turn 内粘性不受影响；跨 turn 因无 cache 证据判 `no-data`，符合 auto 档设计）。

**失败（硬失败解绑）**：

在 `:3041`/`:3191` 之后的失败分支，按类型分流：

- **硬失败**（401/402/403，凭证失效/无权限）→ `affinity.clear_binding(ext_skey)`，下次不再首撞这把；
- **软失败**（429/5xx/超时）→ 不动绑定（保留粘性等窗口恢复）。

覆盖三种收尾：非流式换 key、流式 peek 判负、最后一次尝试仍失败。
**本期不做** per-key cooldown（需新建状态存储，单独立项）。

### 3.5 独立特性开关

新增 `_feature_external_key_affinity()`，读 `features.external_key_affinity`，**缺省 True**（照 `_feature_affinity()` 风格，`:535-546`）。

- 外部路径**只**认这个开关；`pick_prefer_external` 内部不读 `features.affinity`——原方案存在反向耦合（`affinity.py:208-210` 硬编码读主开关），已修；
- 关闭时不算会话键、不传 prefer、不 record，客户端可见行为与现状逐字节一致；
- 必须补 `features.affinity × features.external_key_affinity` **四组合**测试。

### 3.6 200-error 信封不得记为成功

外部非流式只判 HTTP 200（`:3227-3253`），主池有 200-error 识别（`:1680-1700`）。最小要求：响应体是 error 对象（含 `error` 键 / `choices` 缺失）时**不得** `record_success`。是否补"换 key 重试"超出本期，明确不做。

---

## 4. 明确不做（防范围蔓延）

- 不改主账号池（`_proxy_chat` / `accounts.AccountManager` / `_stream_body` 主池路径）任何现有语义；
- 不改 `pick_key` 的负载/轮转/权重语义（只在前面加一个优先命中）；
- 不做 per-key cooldown / Retry-After 状态存储；
- 不做 200-error 的换 key 重试；
- 不引入分命名空间 LRU 配额（**接受**主池与外部共享 512 条，文档与面板注明即可）；
- 不动 `model_fallbacks`、`media`、`water`、`corpus`；
- 不做"按客户端 key 固定绑定上游 key"的人工映射（另立项）。

---

## 5. 兼容性与回滚

| 维度 | 说明 |
|---|---|
| 配置兼容 | `features.external_key_affinity` 缺省 True；`pick_key`/`_stream_body` 新参数均有默认值 |
| 行为兼容 | 单 key provider、开关关闭、`prefer_label` 未命中、admin 探针调用，四种情况均退化为现有逻辑 |
| 持久化 | 复用 `conversations.json`，键前缀 `ext:<provider>\|<skey>` 与主池键（`h:gs:`/`u:`/`h:`/`m:`/`k:`/`r:`/`anon`，见 `sessionkey.py:99-127`）不冲突；旧文件无此类键，天然兼容 |
| 容量 | 与主池共享 512 LRU + 24h TTL；外部绑定增多可能提前逐出主池绑定（已知并接受） |
| 回滚 | ① 配置关开关（秒级，mtime 热加载）② 代码回滚（`affinity.py` 删新函数、`providers.py` 删参数、`proxy.py` 还原两处调用） |
| 性能 | **未验证**。affinity 查询与记录共用一把 `_LOCK`（`:108`、`:211-245`、`:361-377`），后台线程持锁整份落盘（`:504-529`）。上线前必须记录 `/api/gate` p50/p99 与错误率基线，灰度后比差分 |

---

## 6. 测试要求

服务器现状（审计实测）：Python 3.12.3，**无 pytest**，`/opt/codely-relay/tests/` **不存在**，`httpx`/Flask 已装。

1. 语法：`python3 -m py_compile` 全覆盖；
2. 用标准库 `unittest`，测试落 `/opt/codely-relay/tests/test_external_key_affinity.py`；
3. 运行方式：`cd /opt/codely-relay && PYTHONPATH=/opt/codely-relay python3 -m unittest discover -s tests -v`（**显式设 PYTHONPATH**，不依赖偶然 cwd）；
4. **必须重定向 `settings.CONVERSATIONS_FILE` 到临时目录、隔离后台 worker、清理全局 `_TABLE`**——否则测试会写生产 `conversations.json`（原方案只保护 config.json，不够）；
5. 必覆用例：
   - `prefer_label` 命中可用 key → 返回该 key；
   - `prefer_label` 指向 `disabled` / `weight<=0` / `exclude` 中 / 池外 → **不得**返回，退化负载选择；
   - 多 key 且 prefer 未命中时的结果与改动前一致（固定 load 表断言）；
   - `ext:` 键与主池键共存（同 base_skey 下 `X` 与 `ext:antling|X` 是两条独立绑定）；
   - `pick_prefer_external` 在主池无同名 user_id 时仍返回外部 label（D-01 回归）；
   - `features.affinity × features.external_key_affinity` 四组合；
   - 流式 `[DONE]` / 截断流 / usage 缺失 / 不得重复记录；
   - 非流式 200 但 error 对象 → 不得记成功；
   - 最后一次尝试失败、流式 peek 判负、硬失败后解绑；
   - 缓存字段四种上游形态 + "字段缺失" vs "显式为 0"；
   - `usable_key_count` 的 0/1/多/全停用；
   - provider A 降级到 B 的 `ext_skey` 隔离；
   - admin 第三个 `pick_key` 调用（`admin.py:3216`）默认行为不变；
   - 共享 LRU 容量下主池绑定仍存活（容量回归）；
6. **不得**为跑测试改动生产 `config.json`。

---

## 7. 验收标准（前后快照差分）

| 指标 | 现状 | 目标 |
|---|---|---|
| `antling|Ling-3.2-flash` 整体命中率 | 10.7% | ≥ 40% |
| `modelscope|*` 各 key 命中率 | 13–30% | ≥ 40% |
| 单 key 通道（r4 / kimi-ai / stepplan） | 46–49% | 不下降（回归保护） |
| `/api/gate` p50/p99、错误率 | 上线前基线 | 差分无明显劣化 |

方法：

1. **上线前**保存 `token_stats.json` 顶层逐 `provider|label|model` 快照；
2. 24h 后取同一快照，按 key 做**前后差分**算命中率（**不读累计值**——旧数据会稀释新效果，modelscope 尤甚）；
3. 同时报告窗口内请求数（样本量）。

---

## 8. 代码锚点（实施前逐一定位，行号以当日文件为准）

| 文件 | 行 | 内容 |
|---|---|---|
| `proxy_core/providers.py` | 478-515 | `pick_key()`：改签名 + prefer 命中（插在 `:500-503` 早退之后） |
| `proxy_core/affinity.py` | 1-6 | docstring：作用域限定（external 列二期） |
| `proxy_core/affinity.py` | 99-104 | `_TABLE` 单层字符串键映射 |
| `proxy_core/affinity.py` | 170-195 | `_account_state()`：D-01 根因 |
| `proxy_core/affinity.py` | 208-210 | `pick_prefer` 硬编码读 `features.affinity`：D-05 根因 |
| `proxy_core/affinity.py` | 250-265 | `_extract_cache_read()`：字段表扩展 |
| `proxy_core/affinity.py` | 343-378 | `record_success()`：不拒绝空键，需调用方守卫 |
| `proxy_core/affinity.py` | 381-404 | `on_failure()`：default 档恒 off |
| `proxy_core/affinity.py` | 315-340 | `binding_of()` / `clear_binding()` |
| `routes/proxy.py` | 535-546 | `_feature_affinity()`：新开关照此风格 |
| `routes/proxy.py` | 856-1145 | `_stream_body()`：流式生成器，`saw_done:908`、`[DONE]:931-932`、usage `:958-960`/`:1068-1071`、记录 `:1120-1122` |
| `routes/proxy.py` | 1105-1122 | 主池 usage 落账 + `record_success` 范例 |
| `routes/proxy.py` | 1680-1700 | 主池 200-error 识别范例 |
| `routes/proxy.py` | 2914 | `def _forward_external(data, model, prov)` |
| `routes/proxy.py` | 3007 / 3041 | `_open_stream()` 内 `entry` 局部变量 + 流式选号点 |
| `routes/proxy.py` | 3161-3166 | 外部 `Response` 装配点（传参给 `_stream_body`） |
| `routes/proxy.py` | 3191 | 非流式选号点 |
| `routes/proxy.py` | 3227-3253 | 非流式 usage 落账 + 200 判定 |
| `routes/proxy.py` | 3288 / 3309-3311 | `_forward_with_fallbacks`：降级重入 `_forward_external` |
| `routes/admin.py` | 3216 | 第三个 `pick_key` 调用（注水探针），须保持默认行为 |
| `proxy_core/sessionkey.py` | 99-127 | 主池会话键前缀（确认不与 `ext:` 冲突） |

---

## 9. 提交纪律

- 编码手只改 `/opt/codely-relay` 下文件，改前必须备份（`.bak-extaff-<时间戳>`）；
- 编码手**不重启服务、不 commit、不改生产 config.json**；重启与验收由指挥官执行；
- 每处改动附单测，无测试不验收；
- 代码提交前按 `code-review` 技能做严格质量审查（重点：过滤顺序是否被破坏、单 key 路径是否被影响、是否只修表面）。


---

## 10. 实施记录与 QC 修订（2026-11-08）

### 10.1 编码手执行情况

- 编码手：`r4-deepseek-v4-1-flash-222`（bonsai-coder，120 次工具调用，831s）
- 前序失败：`ling-3.2-flash` 三次（TPM 429，47K 首轮必拒）、`qwen3.8-flash-next` 两次（工具调用 JSON 被 reasoning 挤占截断）
- 产出：`providers.py` 2 处、`affinity.py` 3 处、`proxy.py` 10 处、新建 668 行测试（59 例）
- 独立复跑：60/60 OK，`py_compile` OK

### 10.2 QC 修订一：撤掉 `usage_guard`（指挥官修订）

编码手自行加了 `usage_guard` 参数：usage 不含任何缓存字段时**不写绑定**。理由写的是"防止 provider 名与 key label 在同一 `ext:` 键上互顶"。

**该风险不存在**：`ext_skey` 仅在 `usable_key_count(prov) > 1` 时非空，而此时 `record_uid` 必然取 `key_label`（`n_keys > 1` 分支），永远不会写 provider 名。已用 AST 剥 docstring 复核确认。

**但该门有真实代价**：usage 不含缓存字段的 provider 将一次绑定都建不起来 → `pick_prefer_external` 恒返回 `WHY_COLD` → 粘性**静默完全不生效**。而验收指标只盯 Ling/modelscope（恰好都返回缓存字段），会漏掉这类 provider。

**处置**：生产接线不再传 `usage_guard`（`_stream_body` 参数保留，缺省 None = 主池零改动）；非流式成功条件由 `ext_skey and ext_ok_body and _ext_affinity_usage_has_cache(usage)` 改回 `ext_skey and ext_ok_body`。helper 函数与其单测保留（语义文档化）。新增回归 `test_external_records_without_cache_fields`。

### 10.3 QC 修订二：文档口径

- §3.4 的"usage 取不到可传 None"扩展为：**无 usage / 有 usage 无缓存字段，都照记**（turn 内粘性不依赖 usage；跨 turn 仍按 auto 档的 cache 证据判定）。
- `_peek_reason_status()` 对 `reason` 形态的解析（字符串 / `(kind, status)` 元组）**未针对真实 `_peek_stream` 返回值逐一验证**；判错的最坏结果是 peek 判负不解绑（按软失败处理），而 peek 判负多为空流/流内错误，本属软失败，风险可接受。上线后首次真实触发时核对一次。

### 10.4 上线前待办（指挥官执行）

1. 记录 `/api/gate` p50/p99 与错误率基线（§5 要求，编码手未做）。
2. 保存 `token_stats.json` 逐 `provider|label|model` 快照（§7 差分验收的前值）。
3. 部署三个文件到 `/opt/codely-relay/` + `tests/`，`py_compile` + 跑单测。
4. 重启 `qidi-relay`，观察 15 分钟错误率。
5. 灰度观察：先只对 `antling` 生效（其余 provider 的 `usable_key_count` 本就 >1，会同时生效——如需灰度，用 `features.external_key_affinity` 开关整体开/关）。
