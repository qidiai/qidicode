# 安装、更新与卸载

QIDI Code 通过 GitHub Releases 分发预编译二进制；公开安装脚本位于仓库 `crates/codegen/cf-pager/scripts/`，安装后只放置 `qidi` 命令。

## 1. 平台与资产

| 平台 | 资产名格式 | 说明 |
|---|---|---|
| Windows | `qidi-<版本>-windows-x86_64.exe` / `windows-aarch64.exe` | PowerShell、Git Bash、MSYS2 |
| macOS | `qidi-<版本>-macos-x86_64` / `macos-aarch64` | Intel 与 Apple Silicon |
| Linux | `qidi-<版本>-linux-x86_64` / `linux-aarch64` | 使用 `install.sh` |

WSL 用 Linux 二进制；Git for Windows / MSYS2 安装原生 Windows 二进制。

## 2. 安装

Windows PowerShell：

```powershell
irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 | iex
```

macOS / Linux / Git Bash：

```bash
curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash
```

安装位置：Unix/Git Bash 为 `~/.qidi/bin/qidi`，Windows 为 `%USERPROFILE%\.qidi\bin\qidi.exe`；`QIDI_BIN_DIR` 可覆盖二进制目录。安装器会尝试写入 PATH（Windows 用户 PATH；POSIX 符号链接或 shell 配置）。重开终端验证：

```bash
qidi --version
```

指定版本与渠道：

```bash
curl -fsSL https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.sh | bash -s 0.2.0
```

```powershell
irm https://raw.githubusercontent.com/qidiai/qidicode/main/crates/codegen/cf-pager/scripts/install.ps1 -OutFile install.ps1
.\install.ps1 -Version 0.2.0
```

渠道默认 `stable`；`QIDI_CHANNEL=alpha`（PowerShell：`$env:QIDI_CHANNEL='alpha'`）切到 alpha。版本号须为 `X.Y.Z` 或 `X.Y.Z-suffix`。

## 3. 完整性校验

- 发布提供 `SHA256SUMS` 时，安装器校验资产 SHA-256；缺失或未列出时警告并跳过。
- Unix 安装器替换前对临时文件执行一次 `--version` 冒烟；损坏文件被拒，旧安装保留。
- 下载写入临时文件后原子移动，失败不破坏现有安装。
- **安装脚本不验证 Ed25519 `.sig`**；`qidi update` 用编译进 CLI 的公钥验签，缺失或失败时拒绝替换。

## 4. 更新

```bash
qidi update --check
qidi update
qidi update --version <版本号>
qidi update --force-reinstall
qidi update --alpha
qidi update --stable
```

`qidi update --check --json` 输出机器可读结果；更新失败保留旧版本。

## 5. 企业部署

企业脚本为独立完整副本 `install-enterprise.ps1` / `install-enterprise.sh`（同一 `scripts/` 目录）。设置 `QIDI_DEPLOYMENT_KEY` 后：

```powershell
$env:QIDI_DEPLOYMENT_KEY="<部署密钥>"
.\install-enterprise.ps1
```

```bash
QIDI_DEPLOYMENT_KEY=<部署密钥> bash install-enterprise.sh
```

脚本以 Bearer 认证请求 `${QIDI_PROXY_URL:-https://api.qidiai.ltd/v1}/deployment/config`，把返回的 `managed_config` / `requirements` 写入 `~/.qidi/managed_config.toml` 与 `~/.qidi/requirements.toml`。密钥不打印；Unix 用权限 600 的临时请求头文件传递并清除。未设置密钥时仍安装二进制，但企业配置不应用。

## 6. 卸载

先列目录内容：

```bash
ls -la ~/.qidi
```

只删二进制：

```bash
rm -f "$HOME/.qidi/bin/qidi"
```

```powershell
Remove-Item "$env:USERPROFILE\.qidi\bin\qidi.exe"
```

从用户 PATH 移除：

```powershell
$bin = "$env:USERPROFILE\.qidi\bin"
[Environment]::SetEnvironmentVariable('Path', (([Environment]::GetEnvironmentVariable('Path','User') -split ';' | Where-Object { $_ -ne $bin }) -join ';'), 'User')
```

检查 shell 配置残留：

```bash
grep -n '\.qidi/bin' ~/.bashrc ~/.zshrc ~/.profile 2>/dev/null
```

同时清除凭据、会话和配置（不可恢复，确认内容后执行）：

```bash
rm -rf ~/.qidi
```
