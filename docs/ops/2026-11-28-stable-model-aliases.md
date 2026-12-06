# 稳定模型别名方案（qidi-*）

> 日期：2026-11-28
> 目标：本地 `qidicode` 只保留稳定的 `qidi-*` 模型名；以后上游模型新增、改名或换 provider，只修改云端中转的映射即可。
> 涉及仓库：`G:\qidicode`（本地模型配置/文档）、`G:\qidi-relay`（中转全局别名解析）

## 1. 结论

当前 provider 级 `model_aliases` 已支持按配置文件 mtime 热加载，但只能在同一个 provider 内把别名重写成上游模型名，无法跨 provider 热切换。

为满足“以后只改云端对应关系”的目标，采用**中转全局稳定别名层**：

```json
{
  "stable_model_aliases": {
    "qidi-code": {
      "provider": "modelscope",
      "model": "deepseek-ai/DeepSeek-V4.1-Flash-1017"
    }
  }
}
```

本地 `qidicode` 固定请求 `qidi-code`；中转按配置解析到指定 provider 和模型，再执行现有 provider 级别名重写与转发。

## 2. 初始别名

| 本地稳定 ID | 用途 | 初始 provider | 初始上游模型 | 本地 context_window |
|---|---|---|---|---:|
| `qidi-code` | 编码主力 | `modelscope` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | 1048576 |
| `qidi-fast` | 快速轻量 | `modelscope` | `Qwen/Qwen3.8-Flash-Next` | 1048576 |
| `qidi-reason` | 复杂推理 | `modelscope` | `deepseek-ai/DeepSeek-V4-Pro-0813` | 1048576 |
| `qidi-vision` | 视觉 | `modelscope` | `OpenGVLab/InternVL3_5-241B-A28B` | 32768 |
| `qidi-long` | 长上下文 | `modelscope` | `MiniMax/MiniMax-M3` | 1048576 |

初始映射集中在 `modelscope`，后续可在云端配置中改成任意已启用 provider。

### 2.1 本地配置状态（2026-11-29）

已在 `~/.qidi/config.toml` 新增 `qidi-code`、`qidi-fast`、`qidi-reason`、`qidi-vision`、`qidi-long` 五个条目，统一 `group = "qidi"`，请求名与稳定别名相同。云端真实模型由用户在中转前端下拉选择，因此本地条目不绑定具体上游模型。

### 2.2 云端部署状态（2026-11-29）

- 中转新增 ` Channels → 稳定模型别名` 面板；最终合并生产 v64 基线后升至 `app.js v=65`。
- `GET/POST /api/stable-model-aliases` 已上线；下拉目录当前包含 16 个启用 provider、286 个可选目标。
- 保存采用文本级定点更新，保留 `config.json` 其他字节与重复键；失败自动回滚。
- 生产原有 Key 生成/调整、模型刷新/选择、provider 管理功能全部保留；公开前端已验证 `panel-keys`、`generateApiKey`、`refreshProviderModels`、`loadAllModels` 与稳定别名面板同时存在。
- 测试：全量 510 passed、生产回归 86 passed、关键复验 60 passed；部署后服务 `active`、健康检查正常。
- 当前 `stable_model_aliases` 为空，等待用户在前端为五个稳定别名选择真实模型。

### 2.3 部署事故与修正（2026-11-29）

首次部署误用本地旧仓库整文件覆盖生产新版本，导致 Key 管理/模型刷新面板回归。已先恢复生产 v64 前后端，再以生产版本为基线合并稳定别名功能，发布 v65。教训写入 `docs/audit-rubrics/RUBRICS.md` R-041：部署前必须比对生产现存文件，生产更新时以生产为基线合并，禁止旧本地文件整文件覆盖。

## 3. 语义与约束

1. 别名精确匹配、大小写敏感。
2. 稳定别名优先级高于 role alias、media/economic 重写和 provider 名匹配。
3. 解析成功时显式使用配置指定的 provider，不能再调用 `providers.match(target_model)`，避免同名模型被第一个 provider 抢占。
4. 目标模型必须属于该 provider 的 `models` 或 provider 级 `model_aliases`。
5. 不允许稳定别名链式指向另一个稳定别名。
6. provider 不存在、被禁用、目标未登记或配置非法时，响亮返回 404/配置错误，禁止静默回落到账号池或 `codely-core`。
7. 保持现有 provider 内 key/channel failover；稳定别名不提供跨模型、跨 provider 的静默故障转移。
8. 别名映射通过严格配置读取每次请求解析；配置无法读取或解析时 fail closed，不得沿 legacy 路由继续。首次部署需要重启服务加载新代码，之后改映射不需要重启。
9. provider 级别名重写后，effort/Cline 免费通道等策略检查必须使用最终上游模型名，不能使用 provider 别名。

## 4. 接口行为

- `POST /v1/chat/completions`、`POST /v1/responses`：在 `_proxy_chat()` 前解析稳定别名。
- `POST /v1/messages`：稳定别名优先于 `anthropic_model_aliases`。
- `GET /v1/models`：先移除所有已配置的稳定别名 ID（含无效/禁用条目），再追加有效稳定别名；碰撞时以稳定别名元数据为准，确保列表与最高优先级路由一致。
- 响应中的 `model` 字段保持现有上游透传行为，本方案不额外改写。

## 5. 测试门

1. resolver 单测：有效、未知、 malformed、provider 缺失/禁用、目标未登记、大小写、禁止链式解析。
2. 显式 provider 选择：两个 provider 声明同一模型时，稳定别名只能命中配置指定的 provider。
3. 请求体重写：流式/非流式上游均收到目标模型。
4. 热加载：修改映射并更新 mtime 后，下一次请求使用新目标，无需重启。
5. fail-closed：非法/禁用目标不能进入账号池、`codely-core` 或其他 provider；配置损坏时即使别名与 legacy 模型碰撞也不能失效开放。
6. `/v1/models`：有效碰撞条目显示稳定别名元数据，无效碰撞条目不展示，有效别名只出现一次。
7. 回归：现有 role alias、provider alias、media/economic 路由、guard 404、provider key failover。
8. 协议：`/v1/responses` 行为不变；`/v1/messages` 稳定别名优先。
9. 策略模型：稳定别名指向 provider 级别名时，effort 守卫与 Cline 免费通道门控使用最终上游模型名。

## 6. 发布与回滚

- 部署前备份 `/opt/codely-relay/config.json` 与相关代码文件。
- 代码部署需要重启 `qidi-relay.service`，会打断在跑请求，必须由用户确认后执行。
- 配置映射修改通过现有 mtime 热加载生效。
- 回滚代码或配置后重启服务；配置回滚本身可热加载。

## 7. 未覆盖项

- 不自动推断/同步模型能力元数据（上下文窗口、视觉、推理档位仍由本地配置声明）。
- 本轮增加中转管理前端的稳定别名卡片：每个稳定别名提供真实模型下拉选择与保存；不再只支持手改 JSON。
- 不覆盖 `/v1/embeddings`。
