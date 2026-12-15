# T-03 · `qidi doctor` 诊断快照

- 依赖：无（T-04/T-05 依赖本任务）
- 预估：1 天
- 分支：`feat/t03-doctor`

## 1. 要解决的问题

项目已有 `tap` 载荷观测层、`cf-crash-handler`、`cf-telemetry`、`cf-log`、`inspect`——**全是给作者用的内部设施**。外部用户遇到问题时：

- 不知道该看哪个配置文件（分层配置 `requirements > managed > user > project` 四层，容易踩空）
- 无法判断是模型连通性、权限模式、沙箱、还是版本问题
- 只能截图或口述，定位一轮要来回五六次

## 2. 目标（可验收）

新增顶层命令：

```
qidi doctor            # 人类可读，带颜色分级
qidi doctor --json     # 稳定 JSON，供反馈粘贴/脚本消费
qidi doctor --offline  # 不发起任何网络请求
```

输出一份**可整段粘贴**的诊断快照，覆盖下方六组字段。默认脱敏。

## 3. 前置核实（必须逐条实测）

1. `crates/codegen/cf-pager/src/app/cli.rs` 的 `Command` 枚举结构 + `crates/codegen/cf-pager-bin/src/main.rs` 中 `Command::Inspect` / `Command::Completions` 的分发写法（照抄这个模式，不要自创）。
2. `cf_shell::inspect::inspect(&cwd, json)` 的实现：它已经覆盖了"配置来源"到什么程度？能直接复用的部分复用，避免重复造。
3. `cf-config` 的配置加载顺序与来源标记（是否已能报告"这一项来自哪个文件"）。
4. `cf-secrets` / `cf-auth`：现有 API key 的读取与掩码能力，是否有现成 redact 实现（安全审计里做过 `Credential Debug redact + zeroize`，优先复用）。
5. `cf-sandbox`：如何查询"当前平台沙箱是否激活、是哪一种"（Landlock / Seatbelt / Job Object / stub）。
6. `cf-crash-handler`：崩溃文件落在哪、格式如何、如何列出最近 N 个。
7. `cf-update`：如何在不联网的情况下报告"当前版本 / 是否有更新"。
8. `cf-models` / provider 配置：**列出模型但不发请求**的 API；如果只有发请求才能验证连通性，必须单独设计成 `--check-network` 显式开关。

## 4. 字段设计（这是本任务的核心交付）

| 组 | 字段 | 说明 |
|---|---|---|
| **A 版本与环境** | `version`、`commit`、`build_target`、`os`、`arch`、`terminal`、`shell`、`locale`、`qidi_home`、`config_paths[]` | 版本要能对到 tag |
| **B 配置来源** | 每个生效配置项的 `key` / `value(脱敏)` / `source`（`requirements`/`managed`/`user`/`project`/`default`） | **这是最有价值的一组**；至少覆盖 provider、model、base_url、权限模式、沙箱、极简模式、compaction 开关 |
| **C 模型与连通性** | `provider`、`model`、`base_url_host`（只留 host，去掉路径与 query）、`api_key`（`sk-****abcd` 形式 + 来源枚举名）、`context_window`、`fallback_models[]`；**网络探测默认关闭**，`--check-network` 才发一次最小请求，并在输出标注"消耗 tokens: yes/no" |
| **D 权限与安全** | 权限模式（default / acceptEdits / plan / manual）、YOLO 是否开启及白名单、沙箱类型与是否激活、危险命令拦截是否启用、hooks/plugins 信任状态 | 直接回答"为什么它不让我跑这条命令" |
| **E 会话与历史** | 会话目录、会话数、最近会话的 `id`/时间/大小、DB/journal 是否可读、最近 N 次崩溃摘要（文件路径 + 首行） | 支撑"我历史丢了"这类问题 |
| **F 诊断证据** | 最近日志文件路径与最后 N 行（脱敏）、`tap` 是否开启、telemetry 是否开启、扩展到位的 MCP server 列表与状态 | 给出下一步动作建议 |

**输出末尾必须有「建议下一步」3 条以内**，按检测到的异常生成（例如：`config_paths` 有 4 层时提示"你要改的是 <project> 层，不是 user 层"）。

## 5. 实施步骤

1. §3 核实后决定落位：优先 **在 `cf-shell` 内新增 `doctor` 模块**（与 `inspect` 同层），避免为新命令新建 crate；若依赖过多则新建 `crates/codegen/cf-doctor`（需在 `Cargo.toml` 的 members 注册，注意 `AGENTS.md` §2 的目录规则）。
2. `Command::Doctor { json: bool, offline: bool, check_network: bool }` + `main.rs` 分发。
3. JSON 输出：用 `serde_json` 序列化稳定结构体，**字段名一旦发布就是契约**，加 `schema_version: 1`。
4. 脱敏层单点收口：写一个 `redact()` 模块，所有输出必须经过它；加单测断言"任何 API key 样式字符串都不会原样出现"。
5. 人类可读输出：分组标题 + 每项 `OK / WARN / FAIL` 前缀（用项目已有的 glyph 降级机制，参照 `cf-pager-render` 的 legacy console 处理，Windows 老控制台不能崩）。
6. 测试：
   - 单测：redact、JSON schema 字段完整性、`--offline` 下不产生网络调用（可用注入的 fake transport 断言 0 调用）
   - 集成：在临时 `QIDI_HOME` 下跑 `qidi doctor --json`，断言可解析且必填字段齐全
7. 文档：在 T-04 的故障排查章节引用本命令。

## 6. 验收标准

| # | 验收 | 方法 |
|---|---|---|
| C1 | 命令可用 | `qidi doctor` 在无配置的干净 `QIDI_HOME` 下也能输出完整结构（不 panic、不中断） |
| C2 | JSON 稳定 | `qidi doctor --json \| jq .` 成功；`schema_version` 存在；字段与 §4 表一致 |
| C3 | 零泄漏 | 用带真实 key 的配置跑，`--json` 输出中 grep 不到明文 key（单测覆盖） |
| C4 | 离线安全 | `--offline` 时无任何出站请求（单测断言） |
| C5 | 有行动建议 | 人为造成一个异常（如 provider 名写错），输出末尾给出指向具体文件的建议 |
| C6 | 门禁 | `cargo check --workspace` 0 error；新增测试绿 |

## 7. 风险与回滚

| 风险 | 处置 |
|---|---|
| 泄漏密钥 → 用户把 doctor 输出贴到 issue | 脱敏单点收口 + C3 单测；`--json` 默认也脱敏，不提供"完整"开关 |
| `--check-network` 消耗用户额度 | 默认关闭；开启时在输出中显式打印"将消耗约 X tokens" |
| Windows 控制台编码/字形导致乱码 | 复用现有 legacy console 检测，禁用花哨 glyph |
| 与 `inspect` 功能重叠 | 明确分工：`inspect` = 配置视图（已有），`doctor` = 状态体检 + 建议；复用实现但不要合并命令 |

回滚：命令级删除即可（不改变任何既有行为），无数据格式风险。

## 8. 交付物

- `qidi doctor` 实现（含 `--json` / `--offline` / `--check-network`）
- 脱敏模块 + 单测
- 回执（含 §4 字段最终表，作为后续 JSON 契约基线）
