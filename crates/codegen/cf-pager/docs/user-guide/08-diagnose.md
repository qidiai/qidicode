# 用 `qidi doctor` 诊断并提交问题

`qidi doctor` 输出一份**本地生成、自动脱敏**的诊断快照，用于自助排查和贴进 issue；默认不联网。

## 1. 用法

```bash
qidi doctor
qidi doctor --offline
qidi doctor --check-network
qidi doctor --json
```

Windows PowerShell 保存 UTF-8 JSON：

```powershell
qidi doctor --json | Out-File -Encoding utf8 qidi-doctor.json
```

## 2. 三个选项的准确行为

| 选项 | 网络行为 | 说明 |
|---|---|---|
| （无） | 不发起探测 | 默认即本地检查，`network.status=not_requested` |
| `--offline` | **绝不发任何网络请求** | 即使同时传 `--check-network` 也只标记 `skipped`，不会出站 |
| `--check-network` | 发送一次最小 GET | 探测 models list URL，不消耗模型 tokens；失败时退出码 3 |
| `--json` | 不改变网络行为 | 输出稳定 JSON（`schema_version=1`），可与 `--offline` / `--check-network` 组合 |

`--offline` 不会因传入 `--check-network` 而联网；需要探测时必须去掉 `--offline`。

## 3. 输出结构

- **A. Version & environment**：版本与 commit、平台、终端、shell、locale、`qidi_home`、`config_source`、加载的配置路径。
- **B. Config sources**：每个启用配置键的值与来源。
- **C. Model & connectivity**：provider、model、`base_url_host`、`api_key`（脱敏）、`context_window`、alias 解析、网络探测状态。
- **D. Permissions & security**：`permission_mode`、`yolo`、`sandbox_type`、`sandbox_active`、`sandbox_profile`、`dangerous_command_blocking`、`project_trusted`、hooks/plugins/MCP 数量。
- **E. Sessions & history**：`sessions_dir` 是否存在、会话数、最近会话、数据库日志可读性、最近崩溃记录。
- **F. Diagnostics**：日志路径与可读性、最近日志行、遥测与崩溃处理器状态、MCP 服务器列表。
- **Suggested next steps**：最多 3 条可执行建议（修复配置解析错误、重新登录、检查模型别名、网络失败后重试或使用 `--offline`）。

## 4. 退出码

| 退出码 | 含义 |
|---|---|
| `0` | 配置加载正常，且没有进行的网络探测失败 |
| `2` | 配置加载/解析错误 |
| `3` | 进行了 `--check-network` 探测且探测失败 |

## 5. 贴进 issue 的最小信息

```bash
qidi --version
qidi doctor --offline
```

需要判断网络/端点问题时再附 `qidi doctor --check-network`，并说明操作系统与终端、复现步骤、期望与实际结果，以及最近改动过的配置片段（删除密钥后再贴）。doctor 会屏蔽密钥（如 `sk-****abcd`）并过滤认证头与 URL 凭据，但输出仍包含本机路径与配置键值，分享前请再检查。

常见症状与修复命令见 [07-troubleshooting.md](07-troubleshooting.md)。
