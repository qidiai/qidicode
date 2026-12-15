# 权限与批准模式

权限决定**是否允许调用工具**，沙箱决定**调用能触达哪些资源**（见 [04-sandbox.md](04-sandbox.md)）。

## 1. 四种用户可见模式

配置键为 `[ui] permission_mode`；TUI 内 `/settings` 查看，`/always-approve`、`/auto`、`/plan` 切换对应状态。

| 模式值 | 名称 | 行为 | 适用 |
|---|---|---|---|
| `default` | Default | 按权限规则与提示逐项决定，未命中时询问 | 日常默认 |
| `ask` | Ask | 显式固定为每次询问 | 审查不可信仓库/首次运行 |
| `auto` | Auto | 非快速路径工具交分类器判断，`yolo_mode` 仍为 false | 减少重复确认但保留自动拦截 |
| `always-approve` | Always Approve（YOLO） | 自动批准所有工具动作 | 仅限可信任务，高风险 |

## 2. 启动参数 `--permission-mode`

| 取值 | 含义 |
|---|---|
| `default` | 默认行为，未命中规则时询问 |
| `acceptEdits` | 自动接受文件编辑类操作，其余按规则处理 |
| `auto` | 非快速路径工具由后台分类器评审 |
| `dontAsk` | 未预批准的工具静默拒绝 |
| `bypassPermissions` | 绕过权限检查（高风险 YOLO 语义） |
| `plan` | 计划模式，先产出计划，不执行写入类工具 |

```bash
qidi --permission-mode acceptEdits
qidi --permission-mode plan -p "分析这个仓库的测试缺口"
```

## 3. YOLO 风险与更安全用法

- `--always-approve`、`--yolo`（别名 `--dangerously-skip-permissions`）自动批准所有工具。
- 无活跃 OS 沙箱时，无限制 YOLO 默认拒绝启动，除非显式 `--ack-no-sandbox`（接受无 OS 层防护的风险）。
- 优先用工具白名单，只自动批准指定工具：

```bash
qidi --yolo --yolo-tools read_file,grep
```

- Linux/macOS 可配合沙箱：`qidi --sandbox=read-only --yolo`；**Windows 沙箱不会标记为 active**，不能依赖它放行 YOLO（见 [04-sandbox.md](04-sandbox.md)）。
- 查看当前状态：

```bash
qidi doctor --offline
```

`D. Permissions & security` 显示 `permission_mode`、`yolo`、`dangerous_command_blocking`、`project_trusted`、沙箱状态。

## 4. 权限规则与项目信任

`~/.qidi/config.toml` 或项目 `.qidi/config.toml` 支持 `[permission]` 规则：`action`（`allow`/`deny`/`ask`，省略默认 `deny`）、`tool`（`any`/`bash`/`edit`/`read`/`grep`/`mcp`/`webfetch`）、可选 `pattern`、`pattern_mode`（`glob` 默认或 `domain` 按 URL 主机匹配）。启动时也可传单次规则：

```bash
qidi --allow "Read" --deny "Bash(rm -rf *)"
```

首次在某文件夹运行会询问是否信任；未信任时项目级 hooks、MCP、LSP 条目被门控，不自动启用。`qidi doctor --offline` 的 `project_trusted` 可确认状态。
