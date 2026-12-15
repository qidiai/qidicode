# 常见故障排查（12 条）

每条格式为 **症状 → 原因 → 可执行命令**。`<...>` 请替换为实际值；完整诊断见 [08-diagnose.md](08-diagnose.md)。

## 1. 配置改了不生效，或启动报 TOML 解析错误

**症状**：修改 `~/.qidi/config.toml` 后行为没变；启动报 config parse error。  
**原因**：多层配置覆盖，或 TOML 语法错误，或改错了文件。  
**命令**：

```bash
qidi inspect
qidi doctor --offline
```

`B. Config sources` 显示每个键的来源；建议节会指出解析错误的文件。

## 2. 认证失败（401）或请求被限流（429）

**症状**：401 unauthorized，或 429 rate limit / 上游繁忙。  
**原因**：未登录、凭据过期、密钥环境变量不匹配；或提供商限流/并发超限。  
**命令**：

```bash
qidi logout
qidi login
qidi doctor --offline
qidi -m <可用模型ID> -p "ping"
```

确认是 429 时先等待限流窗口并换模型验证；不要立即重复同一请求。

## 3. 工具调用被拒绝或一直等待批准

**症状**：命令/编辑被策略拒绝，或 TUI 长时间停在批准提示。  
**原因**：处于 `default`/`ask` 询问模式、`dontAsk` 静默拒绝、规则 `deny`，或 YOLO 因无活跃沙箱拒绝启动。  
**命令**：

```bash
qidi doctor --offline
qidi --permission-mode default
qidi --permission-mode acceptEdits -p "列出当前目录"
```

TUI 内可用 `/always-approve`、`/auto`、`/plan` 切换模式；详见 [03-permissions.md](03-permissions.md)。

## 4. 沙箱阻止启动或文件操作

**症状**：提示 sandbox not supported / fail-closed，或写入被沙箱拒绝。  
**原因**：Linux/macOS 上 `read-only`/`strict` 在不支持环境拒绝启动；`deny` 命中；Windows 沙箱不提供文件隔离也不会标记 active。  
**命令**：

```bash
qidi --sandbox=workspace
qidi doctor --offline
```

`D. Permissions & security` 显示 `sandbox_type`、`active`、`profile`；详见 [04-sandbox.md](04-sandbox.md)。

## 5. 历史会话找不到

**症状**：上次会话不在列表里，`/resume` 看不到。  
**原因**：换了工作目录；非交互任务会话被隐藏；记错会话 ID；`QIDI_HOME` 指向别处。  
**命令**：

```bash
qidi sessions list -n 50
qidi sessions search "<关键词>"
qidi --resume <会话ID>
```

`qidi -p` 会话 kind 默认为 `subagent_headless`，不进入常规浏览列表但可搜索/按 ID 恢复；可用 `qidi sessions hide --headless --dry-run` 检查。

## 6. 终端界面乱码、错位或滚动异常

**症状**：边框/颜色错乱，alt screen 下内容错位或滚动异常。  
**原因**：终端对 alternate screen、颜色或键盘协议支持不一致，locale 异常。  
**命令**：

```bash
qidi --no-alt-screen
qidi doctor --offline
```

TUI 内执行 `/terminal-setup` 查看终端能力与按键探测结果。

## 7. 中文/CJK 输入法候选异常或重复字符

**症状**：中文输入法组合过程中出现重复字符、候选窗错位或提交异常。  
**原因**：终端 IME 组合输入与全屏 TUI 刷新/按键协议兼容问题。  
**命令**：

```bash
qidi --no-alt-screen
```

TUI 内执行 `/terminal-setup` 检查终端识别；仍异常时换用 Windows Terminal / iTerm2 等较新终端。

## 8. 粘贴多行直接发送或换行失败

**症状**：粘贴多行文本被当提交，或 `Shift+Enter` 不能换行。  
**原因**：终端不支持 Kitty keyboard protocol（如 VS Code 集成终端），或未开多行模式。  
**命令**：

```text
/multiline
```

TUI 内 `/multiline` 切换多行输入模式；VS Code 等 xterm.js 终端用 `Alt+Enter` 换行；`/terminal-setup` 的 `newline` 行显示可用按键。

## 9. 安装后提示 `qidi` 命令找不到

**症状**：新终端执行 `qidi` 提示 command not found。  
**原因**：当前终端未重载 PATH，或安装器改的是别的 shell 配置，或 `QIDI_BIN_DIR` 未加入 PATH。  
**命令**（PowerShell）：

```powershell
& "$env:USERPROFILE\.qidi\bin\qidi.exe" --version
$env:Path -split ';' | Select-String '\.qidi\bin'
```

**命令**（Git Bash）：

```bash
"$HOME/.qidi/bin/qidi" --version
echo "$PATH" | tr ':' '\n' | grep -F ".qidi/bin"
```

重开终端；必要时手动把 `~/.qidi/bin`（Windows：`%USERPROFILE%\.qidi\bin`）加入 PATH。

## 10. 网络连接失败、代理或网关超时

**症状**：请求超时、连接被拒绝、网关 5xx，或怀疑离线模式误开。  
**原因**：外部网络/代理/DNS 不通，自定义 `base_url` 不可达，或代理未配置。  
**命令**：

```bash
qidi doctor --check-network
qidi doctor --offline
```

`--check-network` 只发一次最小 GET 且不消耗模型 tokens；`--offline` 完全不发网络请求。核对 `[model.<id>] base_url` 与 doctor 的 `base_url_host`。

## 11. 模型不存在 / alias 无法解析

**症状**：提示模型或 alias 未找到，或 doctor 标记模型不可用。  
**原因**：`[models] default` 写了不存在的 ID；`fallback_models` 拼写错误；自定义 `[model.<id>]` 未定义。  
**命令**：

```bash
qidi models
qidi doctor --offline
qidi -m <模型ID> -p "ping"
```

`C. Model & connectivity` 列出 alias 解析结果与原因；修正 `~/.qidi/config.toml` 或项目 `.qidi/config.toml` 对应条目。

## 12. 升级失败或仍显示旧版本

**症状**：`qidi update` 报错、校验失败，或更新后 `qidi --version` 仍是旧版本。  
**原因**：签名/校验失败（缺 `<资产>.sig` 或公钥未生效）、Windows 旧进程占用可执行文件、渠道或版本不存在。  
**命令**：

```bash
qidi update --check
qidi update --force-reinstall
qidi --version
```

`qidi update` 用内置公钥验证 Ed25519 `.sig`，失败时保留旧版本；Windows 上升级前先退出所有正在运行的 `qidi` 终端再重试。
