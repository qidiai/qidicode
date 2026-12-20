# 快速开始：10 分钟跑通

适用于 Windows 10/11、macOS、Linux。命令可整段复制；`<...>` 需替换为实际值（如 `<你的项目目录>`）。

## 1. 安装

Windows PowerShell：

```powershell
irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 | iex
```

macOS / Linux / Git Bash：

```bash
curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash
```

脚本从 GitHub Releases 安装到 `~/.qidi/bin/qidi`（Windows 为 `%USERPROFILE%\.qidi\bin\qidi.exe`）并尝试加入 PATH。重开终端验证：

```bash
qidi --version
```

安装校验 `SHA256SUMS`（发布时）并在 Unix 冒烟执行 `--version`；Ed25519 `.sig` 由 `qidi update` 校验。详见 [01-install.md](01-install.md)。

## 2. 登录或配置模型

```bash
qidi login
qidi login --device-auth
```

第一条用于本机浏览器登录，第二条用于远程/无浏览器环境；也可按 [02-models.md](02-models.md) 配置 provider 与 API Key。

## 3. 自检

```bash
qidi doctor --offline
```

`--offline` 不发网络请求，确认版本、配置来源、模型与沙箱状态；需要一次最小连通性探测再加 `--check-network`（不消耗模型 tokens）。字段说明见 [08-diagnose.md](08-diagnose.md)。

## 4. 第一个任务

```bash
cd <你的项目目录>
qidi
```

在输入框描述任务，例如：`解释这个仓库的目录结构，并指出入口文件`。也可单轮非交互运行：

```bash
qidi -p "解释这个仓库的目录结构"
qidi -m <模型ID> -p "列出构建脚本"
```

模型列表：`qidi models`；TUI 内切换模型：`/model`。

## 5. 默认值与后续阅读

- 默认权限模式会询问工具调用；自动接受编辑用 `--permission-mode acceptEdits`（[03-permissions.md](03-permissions.md)）。
- 首次启动会出现两步向导（权限模式、上下文压缩/精简技能列表）；可用 `qidi --no-onboarding` 跳过，向导结果记在 `~/.qidi/onboarding_state`。
- 沙箱默认关闭，按需 `--sandbox=workspace`；Windows 隔离弱于 Unix（[04-sandbox.md](04-sandbox.md)）。
- 会话自动保存，`qidi --continue` 或 `/resume` 继续（[05-sessions.md](05-sessions.md)）。
- TUI 内 `/context`、`/compact`、`/usage`、`/multiline`；默认只注入核心技能列表（[06-context-and-cost.md](06-context-and-cost.md)）。
- 遇到问题先跑 `qidi doctor --offline`，再查 [07-troubleshooting.md](07-troubleshooting.md)。
