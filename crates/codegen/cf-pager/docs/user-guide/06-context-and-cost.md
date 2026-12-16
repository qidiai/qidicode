# 上下文、技能列表与成本观测

## 1. 精简技能列表（默认 essential）

模型每轮只看到投影进系统提示的技能列表。默认模式 `essential` 只列出核心编程技能，避免把全部技能目录塞进上下文；需要完整目录时切为 `full`。

```toml
[skills]
mode = "essential"          # 默认；full 列出所有已发现技能
# essential_allow = ["skill-a", "skill-b"]   # 可选：覆盖内置 essential 白名单
subagent_listing = "essential"              # essential | full | none（默认 essential）
```

- 未显式设置 `mode` 时解析为 `essential`；`essential_allow` 只在 essential 模式下生效，未设置时使用内置核心编程技能白名单。
- 相比完整技能列表，默认 `essential` 投影每会话约少用 15-25K token。
- `subagent_listing` 控制子会话启动时的技能列表基线，默认 `essential`。
- 子会话默认屏蔽高风险技能族（内置拒绝名单）；用 `subagent_denied_skills` 调整，空数组关闭该门控。
- 命令行 `--minimal` 是界面渲染模式（写入 `[ui] screen_mode = "minimal"`），不是技能列表或上下文策略。

## 2. 查看与压缩上下文

TUI 内：`/context` 查看当前占用与模型窗口；`/compact` 手动压缩；`/model` 切换模型。上下文接近模型窗口时会自动压缩；长任务阶段切换前可主动 `/compact`。自定义模型的窗口在 `[model.<id>] context_window` 声明，配置错误会导致估算偏差，可用：

```bash
qidi doctor --offline
```

查看 `C. Model & connectivity` 中的 `context_window`。

## 3. 用量观测

TUI 内执行 `/usage` 查看当前会话用量。`qidi doctor --offline` 只输出本机配置与运行状态，不读取 token 账单；用量以 `/usage` 与 provider 账单为准。

## 4. 成本控制做法

- 日常使用默认 `essential` 技能列表；需要冷门技能时再切 `full`。
- 为自定义模型准确设置 `context_window`。
- 长会话阶段完成后用 `/compact` 或 `/new` 控制上下文增长。
- 为易故障/易限流的主模型配置 `fallback_models`，避免坏端点反复重试（见 [02-models.md](02-models.md)）。
- 按任务需要调整 `--reasoning-effort`；高强度推理会增加 token 消耗。
- 排查网络与凭据用 `qidi doctor --offline` 或 `--check-network`（一次最小 GET，不消耗模型 tokens）。
