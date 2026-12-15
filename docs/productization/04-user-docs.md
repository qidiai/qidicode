# T-04 · 用户向文档（10 分钟跑通）

> **落位纠偏（2026-12-15）**：本文所有 `docs/user-guide/` 均指 `crates/codegen/cf-pager/docs/user-guide/`。根目录 `docs/user-guide/` 不会被 `cf-pager/src/docs.rs` 的 `include_str!` 打包到 `~/.qidi/docs`，除非同时改打包代码。

- 依赖：T-03（要引用 `qidi doctor`）
- 预估：1.5 天
- 分支：`docs/t04-user-guide`

## 1. 要解决的问题

`docs/` 下现在是 `absorption/`、`audit-rubrics/`、`orchestra/`、`token-optimization/`、`fix-plans/`——**全是内部工程档案**。外部用户打开仓库后的第一感受是"这不像给我用的"。已有 `crates/codegen/cf-pager/docs/user-guide/`（运行时打包到 `~/.qidi/docs`），但内容未针对新用户重排。

## 2. 目标（可验收）

1. 新用户按文档 **10 分钟内**完成：安装 → 配模型 → 跑通第一个任务
2. 遇到问题能自助：常见故障 **12 条**，每条给出"症状 → 原因 → 命令"
3. `README.md` 有一个 30 行以内的"快速开始"，其余全部指向用户文档
4. 文档与 `qidi doctor` 输出互相引用（文档教用户"贴 doctor 输出"，doctor 输出提示"见 docs/user-guide/..."）

## 3. 前置核实

1. `crates/codegen/cf-pager/docs/user-guide/` 现有文件清单与内容质量（哪些可复用、哪些过期）。
2. `cf-shell/bundle.rs` 的文档打包机制：改完是否需要重新打包/是否需要同步到别处。
3. 权限模式的真实语义（default / acceptEdits / plan / manual）与命令名——**以代码为准**，不要照 README 旧文案。
4. 极简模式（skill 白名单 28/95）的**用户可见名称与开关**：这是本项目 token 优势的核心卖点，用户不知道等于没做。确认它在 UI/配置里的确切叫法与默认值。
5. 配置分层四级的**真实优先序**与各层文件路径（`requirements.toml` / `managed_config.toml` / `~/.qidi/config.toml` / `<project>/.qidi/config.toml`；注意：项目级目录目前仍可能扫 `.grok/`，见 T-06 的兼容收口项，文档先写实际生效的那个）。
6. 沙箱在 Windows/macOS/Linux 的真实能力差异（Windows 是 Job Object，无文件系统 deny）——**不能写成一视同仁**，这是用户信任的关键。

## 4. 文档结构（固定目录）

```
docs/user-guide/
├── 00-quickstart.md          # 安装 → 配置 → 第一个任务（10 分钟）
├── 01-install.md             # Windows / macOS / Linux 分别写；含校验、卸载
├── 02-models.md              # provider 配置、自定义 base_url、fallback 链、成本控制
├── 03-permissions.md         # 四档权限模式对照表 + 什么时候用哪档 + YOLO 风险
├── 04-sandbox.md             # 三平台沙箱能力矩阵（诚实标注 Windows 限制）
├── 05-sessions.md            # 会话恢复、worktree、撤销
├── 06-context-and-cost.md    # 极简模式、compaction、token 观测（用户向表述，不出现内部代号）
├── 07-troubleshooting.md     # 12 条：症状 → 原因 → 命令
└── 08-diagnose.md            # qidi doctor 用法 + 如何把输出贴进 issue
```

## 5. 写作规则（硬性）

- **不出现内部术语**：`Phase C`、`tap`、`P0-x`、`R11`、`审计矩阵`、`六方`、`对账` 一律不写；对外只说"上下文压缩""用量观测"
- 每条命令**可整段复制**，不写占位符混排（如必须用占位符，统一用 `<...>` 并在同段说明）
- 每个故障条目**必须给一条可执行命令**，不允许只写"请检查配置"
- 平台差异用表格，**不写"同理"**
- 不夸大：Windows 沙箱的弱化必须明写
- 每条涉及数字的地方（省多少 token、提升多少）**只写有实测出处的**，否则删掉

## 6. 实施步骤

1. 先写 `07-troubleshooting.md`（用真实历史问题反推 12 条：配置层踩空、provider 401/429、权限拒绝、沙箱阻止、历史会话丢失、终端乱码、CJK 输入、粘贴多行、PATH 未生效、代理/网关、模型不存在、升级失败）
2. 再写 `00-quickstart.md`，严格控制长度（≤120 行），保证 10 分钟路径最短
3. 然后补 01–06、08
4. 改 `README.md`：保留项目定位、能力要点、许可与来源声明；把"快速开始"压缩到 30 行并链到 `docs/user-guide/00-quickstart.md`；新增"遇到问题"段指向 `07`/`08`
5. 与 `bundle.rs` 对齐：确认打包路径与解压逻辑无需改动（若需要，改完跑相关测试）
6. 死链自检：写个一次性脚本放 `target/tmp/productization/T-04/`，检查 `docs/user-guide/` 内相对链接全部可达（脚本不入库）

## 7. 验收标准

| # | 验收 | 方法 |
|---|---|---|
| D1 | 10 分钟路径成立 | 在干净沙箱照 `00-quickstart.md` 走一遍，记录实际耗时（写进回执） |
| D2 | 故障条目可执行 | 12 条逐条跑命令，确认输出与文档描述一致 |
| D3 | 无内部术语 | 对 `docs/user-guide/` grep 黑名单词，0 命中 |
| D4 | 平台差异诚实 | 4 沙箱能力矩阵与代码行为一致（对照 `cf-sandbox` 实现） |
| D5 | 与 doctor 闭环 | `08-diagnose.md` 里的命令能直接跑；`qidi doctor` 输出中的建议指向的文档路径真实存在 |
| D6 | README 不臃肿 | README 快速开始 ≤30 行 |
| D7 | 门禁 | 无 Rust 改动则只需 `cargo check --workspace` 通过；改了 bundle 相关需跑对应测试 |

## 8. 风险

| 风险 | 处置 |
|---|---|
| 文档承诺与代码不符（最常见） | 每条命令现场跑一遍，输出贴回执；不确定的删掉不写 |
| 用户按文档建 `.qidi/` 但代码读 `.grok/` | 以**实测生效路径**为准写文档，并把该不一致登记进 T-06（`旁路发现`） |
| 文档过长导致没人看 | 00 严格 ≤120 行，其余按需查阅 |

## 9. 交付物

- `docs/user-guide/` 九个文件
- 精简后的 `README.md`
- 回执（含 D1 实测耗时、D2 逐条验证结果、`旁路发现` 列表）
