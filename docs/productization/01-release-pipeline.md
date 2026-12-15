# T-01 · 发布流水线（tag → GitHub Release）

> **2026-12-15 状态**：`release.yml` 与 `0.2.0` 版本 bump 已提交 `aa18fddf`；真实 secret、tag、GitHub Release 与 `qidi update` 端到端尚未验证。

- 依赖：无
- 预估：1.5 天
- 分支：`feat/t01-release-pipeline`

## 1. 要解决的问题

当前用户拿到的二进制来自 CI **artifact**（默认保留 90 天、需登录 GitHub 下载、无版本语义）。后果：

1. 用户无法判断"我装的是哪一版"，报 bug 时无法对齐
2. 无历史版本 → 出问题**不能回滚**
3. `cf-update` 的升级链没有可信的"正式版本来源"
4. CHANGELOG 只存在于仓库内，对外不可见

## 2. 目标（可验收）

发一次版，产出一个 GitHub Release，包含：

| 资产 | 说明 |
|---|---|
| `qidi-windows-x64.zip` | 含 `qidi.exe` + `LICENSE` + `THIRD-PARTY-NOTICES` |
| `qidi-macos-arm64.tar.gz` | 含 `qidi` + 同上 |
| `qidi-linux-x64.tar.gz` | 同 macOS（若 Linux 暂不对外，标 `prerelease` 或省略，见 §3 决策点） |
| `SHA256SUMS` | 覆盖上述全部资产 |
| `qidi-<ver>.sig`（如 `cf-update` 现网需要） | 与 `trusted_pubkey.bin` 对应的签名产物 |

Release 正文 = `CHANGELOG.md` 中该版本段落 + 升级说明。

## 3. 前置核实（必须逐条实测）

1. `cf-update/src/signing.rs` + `trusted_pubkey.bin`：现网升级**到底校验什么签名、对哪个文件、什么格式**。这决定 Release 必须产哪些资产，做错等于升级链断裂。
2. `cf-update/src/auto_update.rs`：版本发现走哪个 URL（GitHub API？自建 manifest？），是否已有约定的 asset 命名。
3. `cf-update/src/minimum_version.rs`：最低版本策略从哪读。
4. `cf-update/tests/test_downgrade_matrix.rs`：降级/回滚的既有语义，避免 Release 设计与测试冲突。
5. `crates/codegen/cf-pager/scripts/install.sh`：它**从哪个 URL 下载、期望什么文件名和目录布局**。Release asset 命名必须与之对齐（或同步改 install.sh，但需保留兼容）。
6. `build_release.ps1`：现有本机构建发布流程（PROTOC、crt-static、musl 加固等），CI 版本应与之等价。
7. Linux 是否在对外范围内——**不要自己决定**，把现状（`check` 矩阵是否含 linux、有无 linux 安装脚本）写进回执，按"Windows + macOS 先行，Linux 标 prerelease"处理。

## 4. 实施步骤

1. 新建 `.github/workflows/release.yml`：
   - 触发：`push: tags: ['v*']` + `workflow_dispatch`（输入 version，仅供演练）
   - 矩阵：`windows-latest`（x64）、`macos-15`（aarch64）
   - 步骤：checkout → 工具链 → 缓存（复用 `ci.yml` 的 key 规则）→ `cargo build --release -p cf-pager-bin --bin qidi --locked` → 打包 → 生成 SHA256 → 上传
   - 签名产物若需要：按 §3.1 核实结果生成
   - 最后一步：`gh release create` 或 `softprops/action-gh-release`，`prerelease` 由版本号是否含 `-` 自动判定
2. 版本号策略（写进 README，不改代码逻辑）：
   - 现行 `0.1.220-alpha.4` 保留为内部迭代号
   - **首个对外版本定为 `0.2.0`**，之后按 SemVer：`0.2.x` 修 bug，`0.3.0` 加能力
   - tag 格式 `vX.Y.Z`，预发布 `vX.Y.Z-alpha.N`
3. `CHANGELOG.md`：确认已有 `[Unreleased]` 段（已存在），发版时把 `[Unreleased]` 落为 `[0.2.0] - YYYY-MM-DD` 并新开 `[Unreleased]`；release workflow 只**读取**该段落，不自动生成
4. 打第一个 tag `v0.2.0`（在 T-01 验收通过后，由主理人执行，AI 不要自己 push tag 到 main）

## 5. 验收标准

| # | 验收 | 方法 |
|---|---|---|
| A1 | Release 资产齐全且命名固定 | 下载全部 asset，比对 §2 表 |
| A2 | `SHA256SUMS` 校验通过 | `sha256sum -c SHA256SUMS`（Win 用 `Get-FileHash` 对照） |
| A3 | 跨平台可跑 | Windows 解压后 `qidi version` 输出 `0.2.0`；macOS 同（arm64） |
| A4 | 升级链存活 | 装 `v0.2.0` 后 `qidi update` 能识别并升级到下一版（可用 `workflow_dispatch` 发一个 `v0.2.1-alpha.1` 演练） |
| A5 | 回滚可用 | 旧版本 asset 仍在，`qidi update` 不因旧版本存在而报错 |
| A6 | CI 不退化 | `ci.yml` 6 个 job 仍全绿 |

## 6. 风险与回滚

| 风险 | 处置 |
|---|---|
| 签名与 `trusted_pubkey.bin` 不匹配 → 全部用户升级失败 | **先做 A4 演练再发正式版**；签名逻辑只读复用，不重写 |
| asset 命名与 `install.sh` 契约冲突 | 先改 install.sh 并保留旧名兼容（`test_install_sh.rs` 必须仍绿） |
| macOS 产物未签名/未公证 → 用户打不开 | 本轮先出 `tar.gz`（非 `.app`），在 Release 正文标注 `xattr -d com.apple.quarantine`；公证单独立项 |
| Release 正文泄漏内部信息 | 只取 CHANGELOG 的该版本段；发版前人工过一眼 |

回滚：删除错误 Release 的 `latest` 指向（`gh release edit --latest=false`），tag 保留不动，重新发布更高 patch 版本。

## 7. 交付物

- `.github/workflows/release.yml`
- `docs/productization/回执/T-01-<日期>.md`
- README 中的「版本策略」小节
- （若需要）修正后的 `install.sh` 与新增测试
