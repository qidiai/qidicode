# 产品化执行状态

最后更新：2026-12-16
v0.2.0 tag：`148cfe6d`；已 push/merge 到 `origin/main`，GitHub Release 已发布。

## 已完成并提交

| 项 | 提交 | 说明 |
|---|---|---|
| 更新签名公钥 | `c66d189b` | `cf-update/trusted_pubkey.bin` 为真实 Ed25519 公钥；测试 seam 仅 debug 生效 |
| managed 入口 | `e6a17344` | `~/.qidi/bin/qidi` 单入口；不再创建 `grok`/`agent` |
| public 安装脚本 | `b90b1948` | `install.sh`/`install.ps1` 改 GitHub Releases + `.qidi` + qidi-only |
| updater GitHub HTTP | `2fdcad34` | GitHub API 版本发现、HTTP 下载、Ed25519 `.sig` 校验；x.ai/GCS 生产常量清零 |
| release 流水线 | `aa18fddf` | `.github/workflows/release.yml`；`cf-pager`/`cf-pager-bin` 升到 `0.2.0` |
| enterprise 安装脚本 | `2500dc25` | 保留 `QIDI_DEPLOYMENT_KEY` + `/deployment/config`；改 GitHub Releases + qidi-only，去掉 x.ai/.grok |

## 已验证

- `cf-update --lib`：134 passed / 0 failed
- `test_subprocess`：12 passed / 0 failed
- `test_network`：21 passed / 0 failed
- Windows `test_install_internal`：2 passed / 0 failed
- `test_install_sh`：Windows 编译通过，4 项 Unix blitz ignored
- T-06 6.5-B（2026-12-16，worktree `ad18799d`）：cf-tools 13 项环境失败测试已用 `#[ignore = "CI-TEST-DEBT-01/02: ..."]` 登记（terminal 10 + bash 3），单跑 `terminal::tests` 37 passed/0 failed/17 ignored、`bash_streaming_progress` 2 passed/0 failed/3 ignored；AGENTS §12 已回写为 13 项预期 skip 基线
- release YAML：PyYAML 解析通过
- `cargo metadata`：`cf-pager`/`cf-pager-bin` 均为 `0.2.0`
- 临时 Ed25519 key 用 OpenSSL 3.5.5 签名：输出 64 字节
- Unrelated dirty files kept; no `git checkout .`

## 尚未完成 / 未验证

1. GitHub secret `QIDI_UPDATE_SIGNING_KEY` 已设置（2026-12-15T11:20:23Z，来自 `qidi-ed25519-private.pem`）。
2. 尚未打 tag `v0.2.0`、未跑真实 Release、未验证 `qidi update` 真实升级/回滚。
3. Unix-only 集成测试未在本机运行，需 Ubuntu CI。
4. 企业实体已注册（安徽省启艾同辉科技有限公司），enterprise 不废弃；脚本已迁移（`2500dc25`），但真实企业 `/deployment/config` 响应、`managed_config.toml`/`requirements.toml` 写入和 Unix blitz 尚未在线验证。
5. T-03 `qidi doctor`、T-04 用户文档、T-05 Issue 表单、T-06 信任闭环尚未实施。
6. 当前 `target/release/qidi.exe` 仍是旧构建 `0.1.220-alpha.4`；需重新构建或用 release workflow 产出。

## 任务书纠偏

- **T-02**：`install.ps1` / `install-enterprise.ps1` 早就存在；public 两个已迁移，enterprise 两脚本后置，不要再“新建 install.ps1”。
- **T-04**：本任务书中的 `docs/user-guide/` 指 `crates/codegen/cf-pager/docs/user-guide/`；直接写根目录不会被 `cf-pager/src/docs.rs` 的 `include_str!` 打包到 `~/.qidi/docs`。
- **T-06 6.6**：项目级代码（`project_config.rs` / `compat.rs` / `hooks.rs`）已经只扫 `.qidi`，不再扫 `.grok`；真实 `.grok` 残留是 enterprise 安装脚本等，6.6 应重写为安装迁移。
- **README 快照**：`.github/workflows/` 当前只有 `ci.yml`，没有 `android-apk.yml`。

## 下一步顺序

1. 把 feature 分支 push/merge 到 `main`（当前领先 23 个提交，11 个其它会话脏文件不要一并提交）。
2. 在 `main` 打 `v0.2.0` tag，触发 release workflow，验证 Windows 安装、GitHub 下载、`.sig` 校验和 `qidi update` 升级/回滚。
3. 在 Ubuntu CI/WSL 跑 Unix 安装 blitz 与真实企业 `/deployment/config` 端到端。
4. T-03 doctor → T-04 用户文档（正确路径）→ T-05 Issue 表单 → T-06 信任闭环。
