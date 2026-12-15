# T-02 · Windows 安装器与 `qidi update` 端到端

> **纠偏（2026-12-15）**：Windows `install.ps1` / `install-enterprise.ps1` 早已存在，不是“无对等物/新建”。public `install.sh`/`install.ps1` 已迁移到 GitHub Releases + `~/.qidi` + qidi-only（`b90b1948`）；enterprise 两个脚本仍待迁移。

- 依赖：T-01（需要 Release 作为下载源）
- 预估：1.5 天
- 分支：`feat/t02-windows-install`

## 1. 要解决的问题

`install.sh` 有完整 blitz 测试（CI `test-install-sh` job），**Windows 侧没有任何对等物**——而 Windows 原生支持是本项目最核心的卖点。现状：用户必须拿到 zip 手工解压、自己加 PATH。

## 2. 目标（可验收）

1. 一条命令装好：`irm <url> | iex`（PowerShell）
2. 一条命令升级：`qidi update`
3. 装完 `qidi version` 可跑、`qidi doctor` 可用（T-03）
4. 卸载路径明确（`qidi uninstall` 或文档给出步骤）

## 3. 前置核实（必须逐条实测）

1. `cf-update/src/auto_update.rs` 在 **Windows 上的自替换策略**。关键难点：Windows 不能覆盖正在运行的 `.exe`。确认现有实现是 `rename-then-replace`、`MoveFileEx` 延迟替换，还是靠外部进程——**这决定 `qidi update` 是否已经能用，还是需要重写这一段**。
2. `cf-update/tests/test_install_sh.rs` 的测试结构（如何去掉了真实网络/如何起 artifact server），照它的模式写 PowerShell 版测试。
3. `crates/codegen/cf-pager/scripts/install.sh` 的完整行为：装到哪（`~/.qidi/bin`？）、是否改 PATH、是否校验签名、失败如何回滚。
4. `cf-update/src/signing.rs` + `trusted_pubkey.bin`：PowerShell 侧能否复用同一套校验（Rust 内已有，安装脚本是否走 Rust 二进制校验，还是脚本自己校验）。
5. Windows PATH 修改方式：`[Environment]::SetEnvironmentVariable` 用户级 vs 注册表；确认不污染系统级、不需要管理员权限。

## 4. 实施步骤

1. 新增 `crates/codegen/cf-pager/scripts/install.ps1`：
   - 行为对齐 `install.sh`：架构检测（x64/arm64）→ 下载对应 asset → SHA256 校验 → 签名校验（按 §3.4 结论）→ 解压到与 Unix 一致的目录 → 用户级 PATH 追加（幂等）→ 打印下一步命令
   - 参数：`-Version <v>`、`-Prefix <dir>`、`-NoPath`、`-DryRun`
   - 失败必须**不留半装状态**（先解压到临时目录，再原子移动）
2. 新增 `crates/codegen/cf-update/tests/test_install_ps1.rs`：
   - 用 `#[cfg(windows)]` 门控，照 `test_install_sh.rs` 的模式起本地 artifact server
   - 覆盖：正常安装、校验失败中止、已安装幂等、PATH 不重复追加、`-NoPath` 生效、断网报错信息可读
3. CI：在 `ci.yml` 的 `test` job（windows-latest）中跑 `cargo test -p cf-update --test test_install_ps1`；若耗时过长，单开一个 `test-install-ps1` job（参照 `test-install-sh` 的结构）
4. 打通 `qidi update`：按 §3.1 结论，如果 Windows 自替换不可靠，实现 `qidi.exe` → `qidi.exe.old` 的重命名替换 + 下次启动清理陈旧 `.old`（并在 `cf-update` 加对应测试）
5. `winget` / `scoop` 清单：**本轮只出清单文件与说明，不提交到上游仓库**（上游收录需 PR 审核，周期不可控）。放在 `docs/productization/` 或 `prod/` 下，标注"待提交"。
6. 文档：安装段落在 T-04 里引用本脚本，不在这里写用户文档。

## 5. 验收标准

| # | 验收 | 方法 |
|---|---|---|
| B1 | 干净环境一条命令装上 | 新建 Windows 沙箱（无 `~/.qidi`、PATH 无 qidi），跑 `irm ... \| iex`，然后新开 shell `qidi version` 成功 |
| B2 | 无管理员权限可用 | 普通用户会话下完成 B1 |
| B3 | 升级可用 | 装 `v0.2.0` 后 `qidi update` 升到 `v0.2.1-alpha.1`，`qidi version` 变更，`qidi.exe.old` 被清理 |
| B4 | 幂等 | 重复执行安装脚本两次，PATH 只有一条、版本不变 |
| B5 | 校验失败安全中止 | 篡改 artifact 的 SHA256 后安装 → 明确报错、目录无残留 |
| B6 | 测试进 CI | 新增测试在 windows-latest 上绿 |

## 6. 风险与回滚

| 风险 | 处置 |
|---|---|
| Windows 自替换失败 → 用户升级后二进制损坏 | 必须做"新 exe 先落临时名 → 校验能跑 → 再替换"；保留 `.old` 一个版本 |
| PATH 写入破坏用户环境 | 只写用户级、只追加一条、写入前做包含判断 |
| PowerShell 执行策略阻止 `iex` | 文档给出 `-ExecutionPolicy Bypass -Scope Process` 的写法，脚本内不尝试改全局策略 |
| 杀软误报（下载即执行） | Release 正文给出 SHA256 与校验命令；不做静默自更新 |

回滚：用户可手动删 `~/.qidi/bin` 与 PATH 条目；脚本提供 `-DryRun` 便于排查。

## 7. 交付物

- `crates/codegen/cf-pager/scripts/install.ps1`
- `crates/codegen/cf-update/tests/test_install_ps1.rs` + CI 接线
- （按需）`cf-update` 的 Windows 自替换实现与测试
- `winget` / `scoop` 清单草稿
- 回执
