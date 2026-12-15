# 隐私与遥测

QIDI Code 的遥测（使用分析）**默认关闭**。本页说明它采集什么、不采集什么、怎么查看开关、怎么关掉，以及哪些设置会覆盖你的选择。

## 默认状态

没有任何设置时，遥测模式是 **Disabled**：不发送任何出站事件，也不初始化发送客户端。

三种模式：

| 模式 | 行为 |
|---|---|
| `Disabled` | 什么都不发送（默认） |
| `SessionMetrics` | 只发送会话生命周期元数据（会话 ID、轮次序号等），不带消息内容 |
| `Enabled` | 发送产品分析事件（会话生命周期 + 功能使用事件） |

## 命令

```bash
qidi telemetry status   # 显示实际生效的模式与来源
qidi telemetry on       # 开启：写入用户配置 [features] telemetry = true
qidi telemetry off      # 关闭：写入用户配置 [features] telemetry = false
```

- `status` 显示的是**实际生效**的模式，以及决定它的来源（`requirement` / `env` / `config` / `remote` / `default`），不是只看配置文件。
- `on` / `off` 只改用户配置 `~/.qidi/config.toml` 里的 `[features] telemetry` 一项，其它配置原样保留。
- 如果更高优先级的层（管理员要求或环境变量）仍在决定实际模式，`on` / `off` 会明确提示"实际仍被覆盖"，不会谎称已开启或已关闭。
- 这三条命令都不会打印任何 API key 或 token。

## 优先级

从高到低：

1. `requirements.toml` 中的管理员要求（`requirement`）
2. 环境变量 `QIDI_TELEMETRY_ENABLED`（`env`）
3. 配置文件 `[features] telemetry`（`config`），取值 `true` / `false` / `"session_metrics"`
4. 远端下发的设置（`remote`）
5. 内置默认 `Disabled`（`default`）

也就是说：如果来源是 `env` 或 `requirement`，只改配置文件不会改变实际行为。

## 采集什么

每个事件都带一组公共属性：会话/设备标识（`agent_id`，登录后为 `user_id`）、`session_id`、可选 `team_id` / `deployment_id`、版本信息（`shell_version`、`client_type`、`client_version`）、订阅档位（`subscription_tier`）、事件名、时间戳、界面语言与国家、客户端名（`app_name`）。

- **`SessionMetrics`**：只发送会话生命周期事件——`session_started`、`session_ended`，以及每轮的 `turn` / `turn_completed`（会话 ID + 轮次序号）。该模式下仍会发送的元数据事件只有 trace 上传结果（上传方式、成功/失败类别）与 doom-loop 恢复统计（重采样次数、触发标签、模型名；源码注明"只带触发标签，从不带生成内容"）。
- **`Enabled`**：在上面基础上发送产品分析事件，例如登录/授权流程、权限提示结果、斜杠命令使用、上下文压缩、插件/技能/Hook、MCP、会话与用户反馈。每条事件包含哪些字段，定义在 `crates/codegen/cf-telemetry/src/events.rs` 对应结构体中。

### 事件发到哪里

- 产品事件：POST 到配置的 events 端点；API key 只放在请求头（`x-api-key`），不写进正文。
- 分析服务：配置了 Mixpanel 时发送到 `https://api.mixpanel.com/track`，并同步一份用户档案到 `/engage`。
- 两个通道在发送前都会对字符串值做密钥脱敏（看起来像 token / key 的内容会被替换）。

## 不采集什么

- `Disabled` 模式：不发任何事件。
- `SessionMetrics` 模式：不发消息内容（模式定义就是 "metadata-only lifecycle events, no content"）。
- 遥测事件不含你的模型 API key / 服务 token；`qidi telemetry` 命令本身也不会打印任何凭据。

## 数据用途

这些事件用于回答"哪些功能真的在被使用、哪里容易卡住"：例如登录流程是否走通、上下文压缩是否触发、权限提示被允许还是拒绝、各类错误的发生次数。用途是改进产品与排障，不用于投放。

## 会话 trace 上传

除了上面的统计事件，还有一个独立的会话 trace 上传通道，由 `[telemetry] trace_upload` 和 `QIDI_TELEMETRY_TRACE_UPLOAD` 控制。它的默认值跟随遥测模式（遥测为 `Enabled` 时默认开启）。如果你不需要 trace 上传，显式写 `[telemetry] trace_upload = false`，或直接把遥测关掉。

## 本地日志 ≠ 遥测

- 本地日志写在 `~/.qidi/logs/unified.jsonl`（`qidi doctor` 只读取末尾几行做脱敏诊断）。它留在本机，**不会因为你开启遥测就被上传**。
- 遥测是出站网络事件，只有在模式为 `SessionMetrics` 或 `Enabled` 时才会发生；`telemetry off` 不会停止本地日志。

## 如何彻底关闭

1. `qidi telemetry off`（写入 `[features] telemetry = false`）。
2. `qidi telemetry status` 看 `Source:`：如果显示 `env` 或 `requirement`，还要去掉对应的覆盖（取消 `QIDI_TELEMETRY_ENABLED`，或让管理员改 `requirements.toml`）。
3. 如果之前开过 `Enabled` 且不需要 trace 上传，同时设 `[telemetry] trace_upload = false`。
4. 再跑一次 `qidi telemetry status`，确认显示 `Telemetry mode: Disabled`。

## 数据保留

本仓库的代码只负责"发不发、发什么"，不定义也不控制服务端的保留期限，所以这里不做任何留存时长的承诺。如需完全不留出站数据，按上面的步骤把遥测关到 `Disabled` 即可，本地日志仍然可用。
