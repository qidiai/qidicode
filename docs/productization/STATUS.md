# 产品化执行状态

最后更新：2026-12-16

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
| T-06 6.5 红测试登记 | `c2582c93` | 13 项带原因 ignore（terminal 10 + bash 3） |

v0.2.0 tag：`148cfe6d`；GitHub Release 已发布（Windows/macOS/Linux + `.sig` + `SHA256SUMS`）。

## 已验证

- `cf-update --lib` 134/0；`test_subprocess` 12/0；`test_network` 21/0
- Windows `test_install_internal` 2/0；`test_install_sh` 编译通过（Unix blitz 留 CI）
- `cf-shell doctor` 8/0；`cf-pager telemetry_cmd` 7/0；`cf-pager docs` 19/0
- T-06 6.5：terminal 37/0/17 ignored；bash 2/0/3 ignored
- AGENTS §12 已回写 14 项预期 skip 基线（新增 `CI-TEST-DEBT-03`: cf-shell `test_kill_reaps_process_tree`，GitHub Windows WMI/CIM 变慢/挂起）
- release YAML 解析通过；`cargo metadata` 0.2.0；OpenSSL 签名 64 字节
- GitHub secret `QIDI_UPDATE_SIGNING_KEY` 已设置（2026-12-15T11:20:23Z）
- C 盘曾清理至约 60.79GB 可用；无关脏文件未提交

## 尚未完成 / 未验证

1. 真实客户端安装 `v0.2.0`、SHA256/`.sig` 本地校验和 `qidi update` 升级/回滚未跑（本机 GitHub 下载带宽过低；Gitee/CNB/GitCode 发布资产镜像未做）。
2. Unix-only 安装 blitz 与真实企业 `/deployment/config` 端到端未跑。
3. T-06 剩余：6.1 onboarding、6.3 CI 棘轮（fmt/clippy/deny）、6.4 macOS 定向测试（本地过滤确认，待 CI）、6.6 仅需复核安装脚本迁移。
4. GitCode `master` 是独立历史（`89c8ec27`），未同步；Gitee/CNB/GitHub main 已同步到最新提交。
5. 当前本机 `target/release/qidi.exe` 仍是旧构建 `0.1.220-alpha.4`；GitHub 上是 0.2.0。

## 任务书纠偏

- T-02：`install.ps1` / `install-enterprise.ps1` 早已存在，不应“新建”。
- T-04：用户文档正确落位是 `crates/codegen/cf-pager/docs/user-guide/`，由 `cf-pager/src/docs.rs` 打包。
- T-06 6.6：项目级代码已只扫 `.qidi`，不再扫 `.grok`。
- README：`.github/workflows/` 只有 `ci.yml`，没有 `android-apk.yml`。

## 下一步顺序

1. 用浏览器/镜像下载 v0.2.0 Windows 资产，做安装、SHA256、Ed25519、升级/回滚 E2E。
2. 跑 Ubuntu CI/WSL 的 install blitz 与真实企业配置。
3. 完成 T-06 6.4（macOS CI 实跑）、6.1（onboarding）、6.3（CI 棘轮）。
4. 同步 GitCode（先决定合并/覆盖其独立历史）。
