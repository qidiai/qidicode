# 云端模型目录同步（2026-11-10）

> 背景：用户报告「云端的 ling-3.2-flash 模型没有添加进来，云端还有很多模型和渠道没有在本级 qidicode 里面添加」。
> 本文记录根因、实测证据、配置变更与复测方法。结论以当日实测为准。

## 1. 根因

`.qidi/config.toml` 顶层长期存在一行（各备份可追溯至 2026-09-17 之前）：

```toml
[endpoints]
models_base_url = "https://api.agnes-ai.cn/v1"
```

它在代码里触发两个后果（`cf-shell/src/agent/`）：

1. `EndpointsConfig::has_custom_endpoint()` 返回 true → `resolve_model_list()` **整体跳过内置目录**（`crates/codegen/cf-models/default_models.json`，200 条，含 luyou 云端 17 个渠道 179 个 relay 条目，每条带 name/description/context_window/group/`env_key = CODELY_PROXY_API_KEY`）。
2. 启动时 `prefetch_models()` 改为从 `https://api.agnes-ai.cn/v1/models` 拉取列表——但该 key 已失效（实测返回 `无效的令牌`）→ 拉取失败 → 最终目录 = **仅 config.toml 里 45 条手写 `[model.*]` 条目**。

即：云端模型不是"没添加"，是**被一行过期配置挡在门外**。内置目录里 `relay-antling-Ling-3-2-flash` 一直都在，release 二进制（2026-11-10 00:33 构建）也已编译进去。

## 2. 实测证据（2026-11-10 09:54–10:05）

方法：对 `https://luyou.qidiai.ltd:8443/v1/chat/completions` 发最小请求（`max_tokens=4`，prompt=ping），86 + 12 复测 + 4 补测，脚本与日志在 `target/tmp/model-sync/`（临时区，`cargo clean` 即失，方法见 §5）。

| 渠道 | 探针结果 | 处置 |
|---|---|---|
| codely-pool | 15/15 OK（含 MiniMax-M3.1-Flash、KIMI-K3.1-Pro(-Highspeed)、Tencent-Hy4、Doubao-Seed-2.1-pro/lite、GLM-5.3-FLASHX） | 全上 |
| amd | 22 条目中 MiMo/Qwen3.8-27B/Gemma(复测OK)/GLM/DeepSeek 等 OK；d3、d3-flash 为系统模型（400）；MinerU2.5-Pro 为文档解析（400）；OmniVoice 为语音 | 上，非 chat 模态隐藏 |
| kimi-ai | k3.1-pro 系 503 配额冷却（模型存在，等窗口）；kimi/k3 429 周限额；k3-256k 同冷却 | 上（临时限流不隐藏） |
| modelscope | Qwen3.5 系、Intern-S2-Preview、GLM-5.2 OK；stepfun 系/longcat/DeepSeek-V4-Pro 400 无 provider；Intern-S1、InternVL 401 token 过期；Kimi-K3.1-Pro 429 余额不足；GLM-4.7-Flash 429 过载（临时） | 可用的上，账号/渠道死的隐藏 |
| antling | **Ling-3.2-flash / Ling-3.1-flash / Ling-2.6-1T / Ling-3.0-tiny 全部 OK**（用户点名诉求达成） | 全上；Ming-3.0-asr-tiny 为 ASR 隐藏 |
| apigoto | 19/19 OK（gpt-5.6-sol、gpt-6-sol、claude-fable-5.1、grok-4.7、gemini-3.8-flash 等） | 全上 |
| openrouter | deepseek/deepseek-chat OK；xingchen:free 复测 OK；minimax:free 已退休（404） | 上，退休的隐藏 |
| sensenova | 6.8-flash(-lite) OK；u1.5-lite 404 | 上，不存在的隐藏 |
| agnes（relay） | agnes-3.0-flash OK；agnes-2.5-pro-beta 403 额度耗尽 | 上，耗尽的隐藏；image/video 生成模态隐藏 |
| intern | 14 条目全 OK（intern-s2、Agents-A1、Sage-A1.5、Atria-Dawn 等） | 全上 |
| opencode | 11 条目全 503（opencode serve bridge 连接拒绝） | 整渠道隐藏 |
| npu | qwen3.8-27b-npu 502 连接拒绝 | 整渠道隐藏 |
| unisound | u2-med OK；u2 404 | 上，不存在的隐藏 |
| r4 | glm-5.3、deepseek-v4.1-flash、r4/kimi-k3 OK；claude-opus-5/sonnet-5/kimi-k3.1-pro 404 | 上，已下架的隐藏 |
| smtell | nemotron-3-ultra 502 | 整渠道隐藏 |
| 52duck | deepseek-v4.1-flash 403 余额不足 | 整渠道隐藏 |
| stepplan | step-5-preview 回归 OK | 上 |
| **go / gs（本地旧条目）** | 全部 404：`go/*` 9 条、`gs/*` 6 条，路由器清单里也没有这两个渠道 | **从 config 删除** |

## 3. 配置变更（`.qidi/config.toml`，gitignore 本地文件）

变更前备份：`.qidi/config.toml.bak-20261110-modelcatalog`。

1. **删除 `[endpoints] models_base_url`**（根因修复）——内置目录恢复加载；本机无 auth.json、无 `XAI_API_KEY`，不会触发 prefetch（`ModelFetchAuth::resolve` 落到 Session，`prefetch_models` 条件不成立）。
2. `allowed_models`：删 `go-*`、`gs-*`，增 `relay-*`（内置 relay 条目的 catalog key 均为 `relay-<渠道>-...`，glob 匹配 key 或 model id）。
3. 删除 15 条死渠道 `[model.*]` 条目（go 9 + gs 6）。
4. 新增 `hidden_models`（30 条 glob）：实测已死/已下架/额度耗尽/非 chat 模态——picker 不可见，`-m` 仍可强制指定（渠道恢复后删对应行即恢复）。

效果（`qidi models` 实测）：可选模型 **45 → 163**；默认模型 `step-5-preview-cloud` 不变。

## 4. 验证

- `qidi models`：163 条，17 渠道齐全，`relay-antling-Ling-3-2-flash` 在列；隐藏项（opencode/npu/smtell/52duck/Ming/OmniVoice/MinerU/kimi-k3-moonshot）均不可见。
- 端到端：`qidi -p "只回复两个字：正常" -m relay-antling-Ling-3-2-flash --ack-no-sandbox` → 返回「正常」。
- `python3 .qidi/ops/validate_config.py` 报 FAIL 为**存量问题**（备份同样 FAIL）：`fallback_models = ["glm-5.3"]` 按 key 校验但实际按 model id 解析（脚本误报）；`192.168.1.222` 为 dev-orchestra 编码手 LAN 端点，有意保留。

## 5. 遗留与复测方法

**遗留（需用户/路由运营侧关注）**：

- `kimi-k3-cloud`（model `KIMI-K3`）两次探针均 `upstream_401`——该上游账号已不可用；继任者 `KIMI-K3.1-Pro`（codely-pool）实测 OK，暂未替写配置，待用户决定。
- config 内 `agnes-2.0-flash` / `agnes-2.5-flash`（api.agnes-ai.cn 官方直连）所用 key 已失效（`无效的令牌`）。
- opencode / npu / smtell / 52duck 四渠道整体宕机；kimi-ai 处于配额冷却；modelscope 部分账号token 过期。

**复测方法**（探针脚本在临时区，按需重建）：

```bash
source ~/.bashrc   # 载入 CODELY_PROXY_API_KEY
# 对 /v1/models 清单逐条发 max_tokens=4 的 chat 探针，OK=在役；
# 404/400(no provider)/401(token)=持续死 → hidden_models；
# 429/503(cooldown)=临时限流 → 保留可见，等窗口复测
```

每次云端渠道变动后：探针 → 更新 `hidden_models` → 本文回写（AGENTS.md §0 维护协议）。
