# 产品化执行状态

最后更新：2026-12-18

## 已完成并提交

| 项 | 提交 | 说明 |
|---|---|---|
| LSP 一期 | `0cab4352` | prepareRename / callHierarchy 只读 |
| 更新签名与测试 seam | `c66d189b` | 真实 Ed25519 公钥；测试 seam 仅 debug |
| managed 入口 | `e6a17344` | `~/.qidi/bin/qidi` 单入口，无 grok/agent |
| public 安装脚本 | `b90b1948` | GitHub Releases + `~/.qidi` + qidi-only |
| updater GitHub HTTP | `2fdcad34` | GitHub API/HTTP + Ed25519 `.sig`；生产 x.ai/GCS 清零 |
| release 流水线 | `aa18fddf` | `release.yml` + 版本 0.2.0 |
| enterprise 安装脚本 | `2500dc25` | 保留 `QIDI_DEPLOYMENT_KEY` + `/deployment/config`，改 GitHub/qidi |
| 状态/纠偏文档 | `966689b9` | productization 任务书纠偏 |
| terminal flake 修复 | `e48a6b5c` | `test_kill_reaps_process_tree` 5s 轮询，不再抢跑 |
| T-03 doctor | `fe16d8c7` | `qidi doctor [--json|--offline|--check-network]` |
| T-04 用户文档 | `fac58097` | 9 个 onboarding 文档，注册 docs.rs |
| T-05 Issue 表单 | `0116adb6` | 三个 Issue Forms + SECURITY 链接修复 |
| T-06 6.2 遥测 | `ad18799d` | `qidi telemetry status|on|off` + 09-privacy |
| T-06 6.5 红测试登记 | `c2582c93` + `19179e90` | 14 项带原因 ignore（terminal 10 + bash 3 + cf-shell `test_kill_reaps_process_tree` 1；新增 `CI-TEST-DEBT-03`） |
| T-06 6.4 macOS 定向测试 | `67bef5b8` + `c84950d7` + `69aeeebe` | `macos-build` 增 `cf-tools symbols` 25 项×3、`cf-shell doctor` 8 项×3；修 macOS 测试编译的 Windows shell 调用；job 超时 90 分钟 |
| T-06 6.3 CI 棘轮 | `cfc77f0d` + `605f8595` + `2743bc26` | `tools/ci-ratchet/{check.sh,collect.sh,normalize.py,README.md}` + 首版基线（fmt 1706 / clippy 1049 / deny 155）；`ci-ratchet` job 固定工具链且不挂 cargo cache |
| T-06 6.1 首启向导 | `48f07ce3` + `6b9ddcf7` | 两步终端向导（权限四档默认 default；上下文压缩/精简技能列表状态与每会话 15-25K token 说明）；`--no-onboarding`；`~/.qidi/onboarding_state` 记 `onboarding_seen`/`next_steps_seen`（兼容读取旧 `state` 文件，避免与 `state/` 目录冲突）；首次会话退出后打印一次下一步建议 |
| Release v0.2.1 | `8b4b5a1b` + `97b160b6` + `56897fbe` + `6004faee` | 版本 bump 0.2.1；Release 流水线修复：Linux x86_64 固定 ubuntu-22.04（避免 GLIBC_2.43）、linux-aarch64 固定 ubuntu-24.04（qemu-user-static）、aarch64 musl ioctl 常量 u32 字面量；4 平台资产发布 |
| 企业部署配置解析 | `00f20432` | 修复 `install-enterprise.sh` `json_get` 跨行 sed 崩溃；改 awk 解析并还原 JSON 转义；新增 `test_install_sh` 回归用例 |

v0.2.0 tag：`148cfe6d`（旧构建，缺 doctor/rebrand 等 44 个提交；Linux x86_64 依赖 GLIBC_2.43 无法在 Ubuntu 24.04 运行）。
v0.2.1 tag：`6004faee`；GitHub Release 已发布（linux-x86_64 / linux-aarch64 / windows-x86_64 / macos-aarch64 四资产 + `.sig` + `SHA256SUMS`）。

## 已验证

- `cf-update --lib` 134/0；`test_subprocess` 12/0；`test_network` 21/0
- Windows `test_install_internal` 2/0；`test_install_sh` 编译通过（Unix blitz 留 CI）
- v0.2.1 发布与 E2E（2026-12-18~20）：四平台资产与 `SHA256SUMS`/`.sig` 发布；Linux x86_64 在 Ubuntu 24.04 运行 `qidi 0.2.1 (6004fae)`，SHA256 + Ed25519 校验通过；Windows v0.2.1 资产 SHA256/Ed25519 校验通过并输出 `qidi 0.2.1 (6004fae)` + `doctor`；企业 `/deployment/config` 端到端经修复后的 `install-enterprise.sh` 写入 `managed_config.toml`/`requirements.toml`（hwcloud Ubuntu 24.04）；经 hwcloud SOCKS5 出口完成 Windows `v0.2.0 → qidi update → v0.2.1 → 回滚 v0.2.0`（两次 exit 0，`qidi.exe` SHA256 在 `a99915…` ↔ `052d3d…` 间正确切换，`.old` 备份正常）
- `cf-shell doctor` 8/0；`cf-pager telemetry_cmd` 7/0；`cf-pager docs` 19/0
- T-06 6.5：terminal 37/0/17 ignored；bash 2/0/3 ignored
- AGENTS §12 已回写 14 项预期 skip 基线（新增 `CI-TEST-DEBT-03`: cf-shell `test_kill_reaps_process_tree`，GitHub Windows WMI/CIM 变慢/挂起）
- T-06 6.4：GitHub CI run `49712633548`（commit `69aeeebe`）全绿；`macos-build` 成功跑完 symbols 25 项×3 与 doctor 8 项×3（此前 run `49702463330` 60 分钟超时卡在 doctor 编译，由 `69aeeebe` 放宽到 90 分钟）
- T-06 6.3：基线由 `ci-ratchet` job run `49714547877`（fmt/clippy/deny 采集）与 run `49716231733`（全量 clippy 1049 项）的 artifact 生成；冻结基线提交 `50efd654` 后 run `49725103399` 的 `CI ratchet` job 通过；`check.sh` 对当前清单 exit 0、注入一条新 clippy warning 后 exit 1（打印 `+ clippy|...`），单次比对约 0.8 秒
- T-06 6.1：`cf-pager --lib onboarding` 11/0（新增 10 项：向导交互、四档映射、跳过/EOF、状态读取、门控、`--no-onboarding`、state 标记与一次性下一步建议）；`cf-pager --lib docs` 19/0；`cargo clippy -p cf-pager --lib` 无 onboarding 新 warning；`tools/rebrand-guard/check.sh` OK；GitHub CI run `49732472812`（commit `6b9ddcf7`）全 8 个 job 绿（含 `CI ratchet`、`macos-build`、`test`）
- T-06 6.6：复核 `install.sh`/`install.ps1`/`install-enterprise.sh`/`install-enterprise.ps1` 已全部只写 `~/.qidi` 与 `qidi`，无 `.grok`/grok 安装路径（迁移提交 `2500dc25`）
- release YAML 解析通过；`cargo metadata` 0.2.0；OpenSSL 签名 64 字节
- GitHub secret `QIDI_UPDATE_SIGNING_KEY` 已设置（2026-12-15T11:20:23Z）
- C 盘曾清理至约 60.79GB 可用；无关脏文件未提交

## 尚未完成 / 未验证


2. **v0.2.1 Linux 端到端已完成**：`qidi-0.2.1-linux-x86_64` 在 hwcloud Ubuntu 24.04 上 `--version` 输出 `qidi 0.2.1 (6004fae)`；SHA256 与 Ed25519 `.sig` 校验通过；`install-enterprise.sh`（含部署 key）写入 `managed_config.toml`/`requirements.toml` 且输出 `Managed config applied` / `Requirements applied`；`qidi update --version 0.2.1 --force-reinstall` 成功下载、验签、替换 symlink。
3. **v0.2.0→升级/回滚不能在同一 Ubuntu 24.04 上做**：v0.2.0 Linux 资产即因 GLIBC_2.43 无法启动（已由 v0.2.1 修复构建基线）；需在 Windows 或可运行 v0.2.0 的环境补跑升级/回滚。
4. Gitee/CNB/GitCode 发布资产镜像未做；GitCode `master` 是独立历史（`89c8ec27`）未同步；Gitee/CNB/GitHub main 已同步。
5. 当前本机 `target/release/qidi.exe` 仍是旧构建 `0.1.220-alpha.4`。

## 任务书纠偏

- T-02：`install.ps1` / `install-enterprise.ps1` 早已存在，不应“新建”。
- T-04：用户文档正确落位是 `crates/codegen/cf-pager/docs/user-guide/`，由 `cf-pager/src/docs.rs` 打包。
- T-06 6.6：项目级代码已只扫 `.qidi`，不再扫 `.grok`；企业安装脚本迁移已在 `2500dc25` 完成，复核无 `.grok` 安装残留。
- T-06 6.1：仓库原本没有 provider 向导或 first_run 标记机制；新增独立两步终端向导落在 `cf-pager/src/onboarding.rs`，不依赖 TUI 原始模式，状态写入 `~/.qidi/onboarding_state`。
- README：`.github/workflows/` 只有 `ci.yml`，没有 `android-apk.yml`。

## 下一步顺序

1. Gitee/CNB 发布资产镜像 + 更新发布说明/下载文档；决定 GitCode 独立历史处理。
2. 首尔服务器不续费：确认到期时间与是否需要在到期前切换旧站点/DNS（资料已迁 hwcloud，临时 SSH 公钥已清理）。
3. 本机 release 二进制更新到 v0.2.1 并复测桌面主链路。
