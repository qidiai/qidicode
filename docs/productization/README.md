# 产品化任务书（P0/P1）

> **执行状态/纠偏**：见 [STATUS.md](STATUS.md)（2026-12-15）。本目录仍为原始任务书，部分前提已过时；以 STATUS 的纠偏和实测为准。

> 背景：2026-10-17/18 出现第一个外部用户（见 `docs/ops/milestone-first-user.md`）。该里程碑文档列出的 4 项产品化候选（反馈通道 / onboarding 文档 / 更新分发 / 计量）至今仍未落地，而工程侧仍在推进 token 优化线。
>
> 本目录把这 4 项 + 交付管道缺口拆成**可由 AI 编码手独立执行、可机械验收**的任务书。

## 任务索引

| 编号 | 文档 | 一句话 | 依赖 | 预估 |
|---|---|---|---|---|
| T-01 | [01-release-pipeline.md](01-release-pipeline.md) | 建立 tag → GitHub Release 流水线 | 无 | 1.5 天 |
| T-02 | [02-windows-install-and-update.md](02-windows-install-and-update.md) | Windows 安装器 + `qidi update` 端到端 | T-01 | 1.5 天 |
| T-03 | [03-qidi-doctor.md](03-qidi-doctor.md) | `qidi doctor` 一键诊断快照 | 无 | 1 天 |
| T-04 | [04-user-docs.md](04-user-docs.md) | 用户向文档（10 分钟跑通） | T-03 | 1.5 天 |
| T-05 | [05-feedback-channel.md](05-feedback-channel.md) | Issue 模板 + 反馈入口 | T-03 | 0.5 天 |
| T-06 | [06-p1-trust-loop.md](06-p1-trust-loop.md) | 首启 / 遥测 / CI 棘轮 / macOS 测试 / 环境性红测试 | T-01..05 | 5 天 |

**建议顺序**：`T-01 → T-03 → T-02 → T-04 → T-05 → T-06`
（T-03 提前是因为 T-04/T-05 都要引用 doctor 输出，先有工具再写文档不会返工。）

## 执行协议（每个任务都必须遵守）

### 1. 开工前（强制）

1. 读 `AGENTS.md` 全文，尤其 §0 活文档协议、§1 文件放置、§2 落位、§12 测试基线。
2. 读本任务的「前置核实」清单，**逐条用实测确认**，把结论写进回执。核实结果与本文档冲突时：**以实测为准，并同步修订本文档**（注明 `productization 维护: <触发原因>`）。
3. 建独立分支，一个任务一个分支：`feat/t01-release-pipeline` 等。

### 2. 门禁（完工前必须全绿）

- `cargo check --workspace --locked` → 0 error
- 受影响 crate 的 `cargo test` 结果**不得低于 `AGENTS.md` §12 基线**（基线数字以该文件当日快照为准，不要凭本文件）
- 不得引入 rebrand 残留（`tools/rebrand-guard/check.sh` 必须绿）
- 改了 `crates/codegen/cf-agent/templates/*.md` 必须在该目录跑 `python scripts/encrypt_templates.py`（否则 CI `prompt-template-drift` 必红）
- 变更涉及的 workflow YAML 必须能被 `actionlint` 或 GitHub 语法校验通过

### 3. 硬约束（违反即返工）

- 禁止在仓库根新建文件/目录；临时脚本、日志、沙箱 → `target/tmp/productization/<任务号>/`
- 禁止 `std::fs::canonicalize` / `tokio::fs::canonicalize`，一律 `dunce::canonicalize`
- 不新增 `unwrap`/`expect`/`panic`（lints 已 warn，新增会抬高噪声）
- 不动 `third_party/`
- 不把 CI 现有 advisory 项（fmt/clippy/deny）直接改硬门——那是 T-06 的范围，且必须走棘轮
- 用户可见字符串中不得出现 `grok` / `xAI` / `SuperGrok`（rebrand-guard 会拦）
- 对外产物（安装包、Release notes、用户文档）不得包含内部术语：`Phase C`、`tap`、`P0-x`、`审计矩阵` 等

### 4. 收尾（强制）

- 回执写到 `docs/productization/回执/<任务号>-<YYYY-MM-DD>.md`，模板见下
- 若任务改变了用户可见行为，同步更新 `CHANGELOG.md` 的 `[Unreleased]` 段
- 提交信息用现有 conventional commits 风格（`feat(release): ...` / `feat(cli): ...` / `docs(user-guide): ...`）

### 5. 回执模板

```markdown
# <任务号> 回执

- 日期：YYYY-MM-DD
- 分支：feat/t0x-...
- 结论：完成 / 部分完成 / 阻塞

## 前置核实结果
（逐条：核实项 → 实测值 → 与文档是否一致）

## 改动文件
（路径 + 一句话作用）

## 验证命令与输出
（贴关键输出：cargo check 结果、测试计数、CI job 名与结论）

## 未做的部分与原因
（阻塞项写清缺什么、需要谁决策）

## 旁路发现（不本次修）
（发现但超出本任务范围的问题，写明位置与建议）

## 风险与回滚
（出问题怎么退回）
```

## 不在本目录范围（明确不做）

- 桌面端 GUI、Android 真机打磨、插件市场扩张
- 企业策略下发（MDM/GPO/OIDC）
- 对标 200+ provider 的广度扩张
- token 优化线（走 `docs/token-optimization/` 与进度表原序，不要被本目录打断）

## 现状快照（2026-12-14 实测，供任务书引用）

| 项 | 值 |
|---|---|
| 版本 | `cf-pager-bin` = `0.1.220-alpha.4` |
| tag / Release | **0 个**（`git tag` 为空，无 GitHub Release） |
| 远端 workflow | `ci.yml`（`rebrand-guard` / `check` / `prompt-template-drift` / `test` / `test-install-sh` / `macos-build`）；2026-12-15 实测没有 `android-apk.yml` |
| 已存在的更新基建 | `cf-update`：`signing.rs` + `trusted_pubkey.bin` + `minimum_version.rs` + `auto_update.rs` + 11 个测试（含 `test_downgrade_matrix`、`test_install_sh` blitz） |
| 安装脚本 | `crates/codegen/cf-pager/scripts/install.sh`、`install-enterprise.sh`（**无 Windows 对等物**） |
| CLI 命令枚举 | `crates/codegen/cf-pager/src/app/cli.rs`（`pub enum Command`），分发在 `crates/codegen/cf-pager-bin/src/main.rs` |
| 已有相关命令 | `inspect`（配置视图，可作 doctor 的落位参照）、`completions`、`update`、`version`、`sessions` |
| 用户文档落位 | `crates/codegen/cf-pager/docs/user-guide/`（由 `cf-pager/src/docs.rs` 的 `include_str!` 打包并写入 `~/.qidi/docs`；不是 `bundle.rs`） |
| issue 数 | 0（用户反馈无落点） |
