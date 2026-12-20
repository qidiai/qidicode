# T-06 · P1 信任闭环（首启 / 遥测 / CI 棘轮 / 平台测试 / 红测试登记）

> **纠偏（2026-12-15）**：6.6 的“项目级仍扫 `.grok/`”前提不成立；`project_config.rs`、`compat.rs`、`hooks.rs` 当前只扫 `.qidi` 等新路径。真实 `.grok` 残留是 enterprise 安装脚本等；6.6 应重写为安装迁移，不要为此新增项目级 `.grok` 双扫。

- 依赖：T-01 ~ T-05
- 预估：5 天（可按子项拆分独立提交）
- 分支：每子项一分支（`feat/t06a-onboarding` 等）

本任务不是单点改造，而是六个**互相独立**的子项。每个子项都可单独验收、单独合并；按 6.1 → 6.6 顺序做，允许中途停。

---

## 6.1 首次启动路径（onboarding）

**问题**：首启只有 provider 向导，用户不知道权限模式、极简模式、沙箱意味着什么，第一小时最容易劝退。

**做法**
1. 首启向导增加两步（可跳过、可 `--no-onboarding` 关闭）：
   - 第 1 步：选权限档位（四档 + 一句话风险说明，默认 `default`）
   - 第 2 步：确认上下文压缩/极简模式状态（说明"这会让每会话少用 X token"，X 取 `docs/token-optimization/` 里有实测出处的数字）
2. 首次会话结束后打印一次"下一步建议"（不是每次都打，用 `~/.qidi/onboarding_state` 记一次性标记）
3. 所有文案来自 T-04 的 `docs/user-guide/`，不新造词

**验收**：干净 `QIDI_HOME` 启动能走完向导；`--no-onboarding` 直接进会话；二次启动不再出现；相关文案与用户文档一致（grep 校对）。

**前置核实**：首启判定逻辑在哪个 crate（`cf-config` / `cf-pager` startup），是否已有 `first_run` 标记机制。

---

## 6.2 遥测默认改 opt-in

**问题**：`cf-telemetry` + `cf-mixpanel` 已存在，默认行为未明示。对外用户这是信任风险——比任何功能缺失都致命。

**做法**
1. 确认当前默认值（`cf-telemetry` 的初始化路径与开关）
2. **默认改为关闭**；首启向导第 3 步（或独立一步）询问是否开启，说明采集字段与用途
3. 新增 `qidi telemetry status|on|off`，写入用户配置
4. 新增 `docs/user-guide/09-privacy.md`（或并入 08）：列出**确切**采集字段、不采集什么、如何关闭、事件落到哪
5. `qidi doctor` 的 F 组必须报告遥测状态（T-03 已预留）

**验收**：干净环境默认不发任何遥测（用 tap 或本地抓包断言 0 出站）；`telemetry off` 后无事件；文档字段与实际事件一致（逐字段核对）；改动不破坏既有 mixpanel 事件契约测试。

**风险**：mixpanel 事件契约有 CI 保护（rebrand-guard 的 exclusion list 提到过 Mixpanel event contract），改默认值前先确认契约测试在哪，避免误红。

---

## 6.3 CI 棘轮（fmt / clippy / deny 从 advisory 转可退化检测）

**问题**：`ci.yml` 中 fmt / clippy / deny 三项 `continue-on-error: true`。理由在注释里（fork 继承 1266 处 fmt diff、依赖树有 unmaintained、`-D warnings` 从来不是基线）——**这些理由成立，所以不能直接改硬门**，否则 CI 立刻全红，团队会学会无视它。

**做法（参照 `tools/rebrand-guard` 的成熟模式）**
1. 冻结基线：生成当前 fmt 差异清单、clippy warning 清单、deny 违规清单，落为 `tools/ci-ratchet/baseline/{fmt,clippy,deny}.txt`
2. 写 `tools/ci-ratchet/check.sh`（bash，零工具链依赖，必须秒级）：
   - 新出现的 fmt 差异 / 新 clippy warning / 新 deny 违规 → **红**
   - 已有基线项不阻塞
   - 允许通过改基线"减少"（只能减少不能增加，故称棘轮）
3. 在 `ci.yml` 加 `ci-ratchet` job（`ubuntu-latest`，无 cargo cache），把原三步保留为 advisory 但**不再作为唯一信号**
4. 在 `tools/ci-ratchet/README.md` 写清"如何合法更新基线"（只允许删除行，新增需 PR 说明理由）

**验收**：人为引入一个新 clippy warning → ratchet job 红（**必须做变异验证**，参照 rebrand-guard 的 `docs/orchestra/回执/T-0111.md`）；不改任何代码时 ratchet 绿；检查耗时 < 60s。

---

## 6.4 macOS 定向测试

**问题**：`macos-build` 只做 `cargo check` + `release build` + 两个 core crate 的 lib 测试，`cf-tools` / `cf-shell` 的核心路径在 macOS 上**零测试背书**。

**做法**
1. 先测出 macOS 上可稳定跑绿的 crate 清单（本地或 CI 试跑），从 `cf-tools` 里挑纯逻辑测试（非 PTY、非 glyph、非 shell 外呼）作为第一批
2. 在 `macos-build` job 增加一步定向测试（**不要** `cargo test --workspace`，PTY/glyph 是已知 macOS flake）
3. 若发现 macOS 真实失败 → 单独立项修，不要在本任务里掩盖

**验收**：macOS job 新增测试绿且稳定（连跑 3 次不 flake）；失败时能明确指向 crate 而非整个 workspace；job 总时长增加 < 10 分钟。

---

## 6.5 环境性红测试登记

**问题**：`cf-tools` 有 12 项在干净 HEAD 上也红（`computer::local::terminal::tests` 8 项 + `qidi_build::bash::tests::bash_streaming_progress*` 4 项），已定性为环境性既有失败。**新用户/贡献者第一次 `cargo test` 就是红的**，比没文档更劝退。

**做法（二选一，优先 A）**
- **A. 修**：把 real-process 流式计数改为可控时钟/注入式计数器，使其确定性
- **B. 登记**：加 `#[ignore = "CI-TEST-DEBT-0x: <一行原因 + 证据链接>"]`，并在 `AGENTS.md` §12 把"预期红名单"改为"预期 skip 名单"，CI 用 `--include-ignored` 单跑这批确认它们真的只是环境性

**验收**：干净环境 `cargo test --workspace` 全绿（A）或仅剩有理由的 ignored（B）；`AGENTS.md` §12 基线与实测一致；回执给出 12 项逐项结论。

---

## 6.6 项目级 `.grok/` 兼容收口

**问题**：用户级目录已迁 `~/.qidi`，但项目级仍扫 `.grok/`（`cf-tools/types/compat.rs` skills、`cf-shell/util/hooks.rs` hooks、`cf-workspace/project_config.rs` config.toml）。新用户照文档建 `.qidi/` 会不生效——这是**最容易被当成 bug 的体验问题**。

**做法**
1. 双扫：`.qidi/` 优先，`.grok/` 兜底，命中旧路径时输出一次性提示（可关闭）
2. 提供一个迁移提示：`qidi doctor` 检测到 `.grok/` 时建议改名
3. 一个 release 周期后再移除 `.grok/` 扫描（写进 CHANGELOG 的弃用说明）
4. 更新 T-04 文档为"`.qidi/`（旧版 `.grok/` 仍兼容）"

**验收**：项目级 `.qidi/skills` 能被加载；`.grok/skills` 仍能加载并打印提示；两者同名时 `.qidi` 优先（加测试）；文档与行为一致。

---

## 7. 本任务统一门禁

- 每个子项单独提交，提交信息 `feat(...)` / `fix(...)` / `ci(...)`
- 每子项完成即更新回执，不要攒到最后
- 任何子项若发现需要改 `third_party/` 或改变既有测试基线，**停下来写进回执等主理人决策**

## 8. 交付物

- 6 个子项的实现 + 6 份回执（或一份回执含 6 节）
- `tools/ci-ratchet/`（含基线与 README）
- `docs/user-guide/09-privacy.md`
- `AGENTS.md` §12 更新（若走 6.5-B）
