# QIDI Code

> AI 驱动的命令行编码助手，原生支持 Windows / macOS / Linux。

QIDI Code 是一个基于 Rust 构建的终端 AI 编码工具，支持多模型 Provider（OpenAI、Anthropic、xAI Grok 等），提供代码生成、重构、审查、调试、自动化工作流等能力。

## 🐋 品牌角色：小启

小启是 QIDICode 的原创卡通角色：一个爱笑、好奇、充满行动力的橙衣代码少年。黑色短发、橙色球衣、紫色领口和比耶手势，让技术品牌更亲切、更有活力。

[查看角色总览](crates/codegen/cf-pager/assets/mascot/qidi-mascot-board.png) · [阅读设计规范](docs/branding/qidicode-mascot.md)

## ✨ 核心特性

- **多 Provider 支持**：OpenAI、Anthropic 等，可插拔切换，支持自定义 `base_url` 与 fallback 链
- **原生 Windows 支持**：不依赖 WSL，直接在 Windows 终端 / PowerShell / CMD 中运行
- **交互式 TUI**：基于 ratatui 的终端界面，支持 Markdown 渲染、Mermaid 图表、语法高亮
- **任务工作流**：支持子会话、Best-of-N、多步骤任务编排
- **工具集成**：内置 20+ 工具（文件读写、bash 执行、代码搜索、git 操作等）
- **MCP 协议**：支持 Model Context Protocol，可扩展外部工具
- **会话管理**：会话持久化、恢复、导出 Markdown
- **记忆系统**：跨会话记忆，支持 `.md` 笔记
- **沙箱执行**：可选的进程沙箱。Unix 用 Landlock/Seatbelt（内核级文件/网络限制）；Windows 用 Job Object（约束较 Unix 弱，主要提供进程组 kill-on-close，无等价的文件系统 deny）；部分构建平台可能降级为 stub
- **可配置**：分层配置（requirements > managed > user > project），TOML 格式

## 📦 安装

从 GitHub Releases 安装（脚本校验 `SHA256SUMS`（发布时）并在 Unix 冒烟执行 `qidi --version`；Ed25519 `.sig` 由 `qidi update` 校验）：

Windows PowerShell：

```powershell
irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 | iex
```

macOS / Linux / Git Bash：

```bash
curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash
```

安装到 `~/.qidi/bin/qidi`（Windows：`%USERPROFILE%\.qidi\bin\qidi.exe`）。指定版本：`bash install.sh 0.2.0` / `.\install.ps1 -Version 0.2.0`。校验、更新、企业部署与卸载见 [安装指南](crates/codegen/cf-pager/docs/user-guide/01-install.md)。

从源码构建（Rust 1.85+、protoc 27.5+）：

```bash
git clone <repo-url>
cd qidicode
set PROTOC=<path-to-protoc.exe>   # Windows
cargo build --release
```

## 🚀 快速开始

**1. 安装** — Windows PowerShell：

```powershell
irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 | iex
```

macOS / Linux / Git Bash：

```bash
curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash
```

**2. 登录并开始**：

```bash
qidi --version
qidi login
qidi doctor --offline
qidi
```

**3. 首个任务**：`qidi -p "解释这个仓库的目录结构"`。

**遇到问题**：[07-troubleshooting.md](crates/codegen/cf-pager/docs/user-guide/07-troubleshooting.md) · [08-diagnose.md](crates/codegen/cf-pager/docs/user-guide/08-diagnose.md)

**文档**：[00-quickstart.md](crates/codegen/cf-pager/docs/user-guide/00-quickstart.md) · [01-install.md](crates/codegen/cf-pager/docs/user-guide/01-install.md) · [02-models.md](crates/codegen/cf-pager/docs/user-guide/02-models.md) · [03-permissions.md](crates/codegen/cf-pager/docs/user-guide/03-permissions.md) · [04-sandbox.md](crates/codegen/cf-pager/docs/user-guide/04-sandbox.md) · [05-sessions.md](crates/codegen/cf-pager/docs/user-guide/05-sessions.md) · [06-context-and-cost.md](crates/codegen/cf-pager/docs/user-guide/06-context-and-cost.md)

## 📖 命令参考

```bash
qidi                          # 启动交互式 TUI（默认）
qidi -p "提示词"              # 单轮非交互运行
qidi inspect                  # 查看当前目录的配置
qidi login                    # 登录
qidi logout                   # 登出并清除凭证
qidi models                   # 列出可用模型
qidi sessions                 # 管理会话
qidi export <session-id>      # 导出会话为 Markdown
qidi update                   # 检查/安装更新
qidi version                  # 打印版本信息
qidi doctor                   # 输出脱敏诊断快照
qidi completions <shell>      # 生成 shell 补全脚本
qidi worktree                 # 管理 git worktree
qidi mcp                      # 管理 MCP 服务器配置
qidi plugin                   # 管理插件
qidi memory                   # 管理跨会话记忆
```

### 自动批准（YOLO）与沙箱

`--yolo`（等价 `--always-approve`）让 agent 自动批准工具调用，适合 CI 等无人值守场景。

- **全开 YOLO 请配合沙箱**：`qidi -p "..." --sandbox=readonly --yolo`。全开 YOLO 且沙箱未激活时无任何 OS 层防护，应显式确认风险后再用。
- **工具白名单收敛风险**：权限层支持 YOLO 工具白名单（`cf-workspace` 的 [`YoloMode`](crates/codegen/cf-workspace/src/permission/yolo.rs)），仅放行选定工具（如 `read_file`、`grep`）自动批准，其余照常审批；无沙箱时优先用白名单而非全开。

## 🏗️ 项目结构

```
qidicode/
├── crates/
│   ├── codegen/              # 核心代码生成与 Agent 逻辑
│   │   ├── cf-config/           # 配置加载（原 xai-grok-config）
│   │   ├── cf-tools/            # 工具实现（原 xai-grok-tools）
│   │   ├── cf-workspace/        # 工作区管理（原 xai-grok-workspace）
│   │   ├── cf-pager/            # TUI 界面（原 xai-grok-pager）
│   │   ├── cf-shell/            # Agent 运行时（原 xai-grok-shell）
│   │   └── ...
│   ├── common/               # 共享库
│   └── build/                # 构建工具（proto 编译等）
├── third_party/              # 第三方依赖
└── Cargo.toml                # Workspace 根配置
```

## 🔧 开发

```bash
# 编译检查（快速）
cargo check --workspace

# 完整构建
cargo build --workspace

# 运行测试
cargo test --workspace

# 构建 release
cargo build --release
```

### Windows 开发注意事项

- 需要 `PROTOC` 环境变量指向 `protoc.exe`
- 使用 `rsproxy.cn` 镜像加速依赖下载（已配置在 `.cargo/config.toml`）
- 某些 Unix 专有功能（Landlock 沙箱、jemalloc）在 Windows 上自动禁用

## 📄 许可证

Apache-2.0

> **抵制 Anthropic 声明 / Boycott Anthropic**：本项目作者明确拒绝并抵制Anthropic公司(包括其关联公司、子公司及任何代表其行事的主体)以任何形式使用本项目的源代码、二进制文件、文档或衍生作品，用于模型训练、微调、蒸馏、数据采集或评测(包括但不限于Claude系列模型)。任何上述使用行为均视为对本项目作者意愿的违背。完整声明见 [LICENSE](./LICENSE)。
>
> The authors of this project explicitly refuse and boycott Anthropic (including its affiliates, subsidiaries, and any entity acting on its behalf) from using this project's source code, binaries, documentation, or derivative works in any form for model training, fine-tuning, distillation, data collection, or evaluation (including but not limited to the Claude series models). Any such use is deemed a violation of the authors' intent. See [LICENSE](./LICENSE) for the full statement.

## 🙏 致谢

QIDI Code 基于 grok-build 开源项目改造，感谢原始项目的贡献者。

## 🧭 诊断与排障

- `qidi doctor [--json] [--offline] [--check-network]` — 输出脱敏诊断快照；默认不联网，`--offline` 禁止任何网络请求，`--check-network` 只发一次最小连通性探测（不消耗模型 tokens）。
- 12 条常见故障：[07-troubleshooting.md](crates/codegen/cf-pager/docs/user-guide/07-troubleshooting.md)
- `qidi doctor` 用法与 issue 贴法：[08-diagnose.md](crates/codegen/cf-pager/docs/user-guide/08-diagnose.md)
- 隐私与遥测（默认关闭，`qidi telemetry status|on|off`）：[09-privacy.md](crates/codegen/cf-pager/docs/user-guide/09-privacy.md)

## 💬 反馈与支持

报 bug 之前请先跑一条诊断命令收集脱敏快照（**默认已脱敏**，不会带出 API key / token）：

```bash
qidi doctor --offline   # 禁止任何网络请求；常规环境也可用 qidi doctor --json
```

- 🐛 [报 Bug](https://github.com/qidiai/qidicode/issues/new?template=bug.yml) — 必填 `qidi doctor --json` 输出
- ✨ [功能建议](https://github.com/qidiai/qidicode/issues/new?template=feature.yml) — 场景 / 现状 / 期望
- 🛠 [配置求助](https://github.com/qidiai/qidicode/issues/new?template=config-help.yml) — 目标 / 诊断输出 / 已尝试
- 🔒 安全漏洞**不要**发公开 Issue：走 [SECURITY.md](SECURITY.md) 的私密渠道，或直接提交 [GitHub Security Advisory](https://github.com/qidiai/qidicode/security/advisories/new)

报告前请先看 [07-troubleshooting.md](crates/codegen/cf-pager/docs/user-guide/07-troubleshooting.md)；粘贴配置或日志时请自行删除 API key / token。
