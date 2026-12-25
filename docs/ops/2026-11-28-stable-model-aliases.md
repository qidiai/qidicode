# 稳定模型别名（qidi-*）

> 日期：2026-11-28（2026-12-24 清理过时映射）
> 目标：本地 `qidicode` 只保留稳定的 `qidi-*` 模型名；上游模型新增、改名或换 provider 时只改云端中转映射。
> 涉及仓库：`G:\qidicode`（本地模型配置/文档）、`G:\qidi-relay`（中转全局别名解析）

## 1. 结论

provider 级 `model_aliases` 只能在同一个 provider 内重写模型名，无法跨 provider 热切换。因此采用**中转全局稳定别名层**：

```json
{
  "stable_model_aliases": {
    "<alias>": { "provider": "<provider>", "model": "<model>" }
  }
}
```

本地固定请求别名；中转按配置解析到指定 provider 和模型，再执行现有 provider 级别名重写与转发。

## 2. 当前映射

**具体映射不写进文档**，由用户在中转前端 `Channels → 稳定模型别名` 维护，随时可能变化。需要确认时以线上为准：

```bash
# owned_by 形如 stable→<provider>:<model>
curl.exe -s https://luyou.qidiai.ltd:8443/v1/models \
  -H "Authorization: Bearer <KEY>" \
  | python -c "import sys,json;[print(m['id'],'->',m.get('owned_by')) for m in json.load(sys.stdin)['data'] if m.get('id','').startswith('qidi-')]"
```

也可发一条最小请求，看响应 `model` 字段（上游名透传）。

### 2.1 本地配置状态

- `~/.qidi/config.toml` 有 `qidi-code`、`qidi-fast`、`qidi-reason`、`qidi-vision`、`qidi-long` 五个条目，统一 `group = "qidi"`，请求名与别名相同，不绑定上游模型。
- 推理档位是**本地声明**，不由中转同步：`chat_completions` 条目必须手写 `supports_reasoning_effort = true` 才会出现 `/effort` 档位菜单（当前 `qidi-reason`、`qidi-code`、`qidi-long` 已开）；中转 `/v1/models` 不返回该字段。
- 修改 `config.toml` 由热加载 watcher 推送 `x.ai/models/update`，**无需重启 qidicode**。

### 2.2 云端部署状态

- 中转前端已上线稳定模型别名面板；`GET/POST /api/stable-model-aliases` 可用，保存采用文本级定点更新，失败自动回滚。
- 映射改动通过 config.json mtime 热加载生效，**无需重启服务**。
- 部署事故与教训见 `docs/audit-rubrics/RUBRICS.md` R-041（禁止本地旧文件整文件覆盖生产）。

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

## 7. 能力边界

- 不自动推断/同步模型能力元数据（上下文窗口、视觉、推理档位仍由本地配置声明）。
- 不覆盖 `/v1/embeddings`。
