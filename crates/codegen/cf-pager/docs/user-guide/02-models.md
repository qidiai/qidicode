# 模型与 Provider 配置

## 1. 登录与凭据

```bash
qidi login
qidi login --device-auth
qidi logout
```

`qidi login` 用于本机浏览器登录，`--device-auth` 用于远程/无浏览器环境，`qidi logout` 清除缓存凭据；凭据保存在 `~/.qidi/auth.json`。解析优先级（代码行为）：模型条目的 `api_key` / `env_key` > 会话登录令牌 > 环境变量 `XAI_API_KEY`（全局回退来源）。

## 2. 配置分层

- 用户级：`~/.qidi/config.toml`；项目级：`<项目根>/.qidi/config.toml`
- 管理员强制层：`~/.qidi/managed_config.toml`、`~/.qidi/requirements.toml`；Unix 系统级配置目录 `/etc/qidi/`（仅当该目录存在时才加载）；macOS 另有 MDM 强制偏好
- `QIDI_HOME` 可覆盖 `~/.qidi`

管理员强制层优先于普通用户配置，用户不能覆盖。普通配置中项目级与用户级都参与合并，实际生效值与来源以 `qidi inspect` 及 `qidi doctor` 的 `B. Config sources` 为准。

## 3. 查看与切换模型

```bash
qidi models
qidi -m <模型ID> -p "ping"
```

TUI 内 `/model` 切换会话模型；`--reasoning-effort <low|medium|high|xhigh|max>` 或 `/effort` 调整推理强度。默认模型可写入：

```toml
[models]
default = "<模型ID>"
```

## 4. 自定义 base_url 与新增模型

```toml
[model."my-model"]
model = "my-model"
base_url = "http://127.0.0.1:9800/v1"
api_backend = "chat_completions"   # chat_completions | messages | responses
auth_scheme = "bearer"             # bearer | x_api_key
env_key = "MY_MODEL_TOKEN"
context_window = 128000
fallback_models = ["backup-model"]
```

- `[model.<id>]` 与内置模型同名时覆盖默认，新 ID 为新增模型。
- `QIDI_LLM_BASE_URL_<模型ID大写下划线化>` 可临时覆盖 `base_url`，优先级 ENV > config.toml > 内置默认。
- 对 `chat_completions`：去除末尾斜杠；缺路径自动补 `/v1`；误贴完整 `/v1/chat/completions` 会剥回基址。

## 5. fallback 链

主请求遇到连接错误、超时、HTTP 5xx 且重试耗尽后，按 `fallback_models` 顺序切换到下一模型（使用该模型自己的 `base_url` 与凭据）。4xx 认证/参数错误不转移；不存在的 ID 跳过并告警；重复/成环自动去重；只展开一层，不递归 fallback 的 fallback；标题摘要等辅助请求不参与。配置后主请求可转移失败最多重试 2 次即切换（`QIDI_FAILOVER_MAX_RETRIES` 可调）；全局上限仍为 `QIDI_MAX_RETRIES`，取较小值。

## 6. 成本与状态检查

- 自定义模型准确声明 `context_window`，避免上下文估算失真。
- 为昂贵或易限流的主模型配置 `fallback_models`，避免坏端点耗尽重试。
- 检查当前模型与凭据来源（密钥脱敏）：

```bash
qidi doctor --offline
```

- TUI 内 `/context`、`/usage`、`/compact` 观察与压缩上下文；详见 [06-context-and-cost.md](06-context-and-cost.md)。
- 企业部署设置 `QIDI_DEPLOYMENT_KEY` 触发 `/deployment/config` 并写入 `managed_config.toml` / `requirements.toml`，详见 [01-install.md](01-install.md)。
