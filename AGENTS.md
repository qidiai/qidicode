# AGENTS.md — qidicode 工作区约定

> 只放稳定规则、入口和高风险坑。证据、历史、数字快照、失败流水放 `docs/ops/qidicode-迭代文档.md` 或私有审计档案。
> 裁决顺序：**实测事实 > 本文件 > 会话习惯**。发现不符，先修本文件再继续。
> 项目立项须建立项目文档与框架进度文件；每次改动及时更新，同一项目多个会话尽量只维护一份文档。

## 0. 新会话入口与红线

1. 读 `docs/ops/qidicode-迭代文档.md` 的 §1、§2 最新小节、§6/§7；日期最新者优先。
2. `git status --short`，不覆盖、回滚或擅自纳入用户已有改动。
3. 确认任务类型：观察/对比/方案不改代码；修复/实现才进入 §9 乐团流程。
4. 代码任务按 §9；文档与证据按 §1–§5。
5. 不确定落位、授权或风险时，先问用户。

**红线**
- 不在仓库根新建散文件/散目录（白名单见 §1）；办公/研究/个人文档不进公开仓库。
- 未授权不 push、不部署正式网；首次推送前做 §10 可见性闸门。
- **不绕过权限策略**。deny 主要拦截 Edit 工具，shell/Write 路径靠纪律；生效时停手请用户授权或代改，发现绕过立即停手上报。
- 清理前先列内容；不递归扫 `target/`、`sessions/`；不杀未知进程。
- 子代理禁止 commit；指挥官只在用户要求提交时统一提交。生产工具先证据后改动；每项修复必须有对应测试。

## 1. 文件放置

| 内容 | 位置 |
|---|---|
| 源码 / 测试 | `crates/<crate>/src/`、`.../tests/` |
| 技术设计 / 评审 / 证据 | `docs/<主题>/` |
| 构建产物 | `target/`，cargo 管理 |
| 临时脚本 / 日志 / 沙箱 | `target/tmp/<主题>/` 或 `%TEMP%` |
| 办公 / 审计 / 纪要 | 私有库 `G:\qidiwork-docs-working-tree\` |

**根目录白名单**：`README.md`、`AGENTS.md`、`Cargo.toml`、`Cargo.lock`、`.gitignore`、`build_release.ps1` 及既有目录 `crates/ docs/ third_party/ tools/ bin/ prod/`。白名单外只出不进。

`qidiwork-docs/`、`MEMORY_SCOPE.md` 不得重新进入本仓库；自检 `git ls-files qidiwork-docs/ MEMORY_SCOPE.md` 应为 0 行。

## 2. 编程项目

- 遵循现有 Cargo workspace，不新造顶层目录；`docs/` 只收与代码演进直接相关的技术内容。
- 研究、标书、纪要、业务交付物不进公开仓库；竞品 checkout：ADM `G:\adm`；DeepSeek Super-Agent 原型 `G:\dsh-super-agent`；吸收方案见 `docs/absorption/`。

## 3. 办公项目

- 私有库 `github.com/qidiai/qidiwork-docs`（Private），本地 `G:\qidiwork-docs-working-tree\`；一个项目/主题一个子目录，中间稿也进去。
- 方案/标书放 `方案标书/<项目名>/`，审计/评审放 `审计评审/`，资料放 `资料/<主题>/`，交接放 `会话纪要/`。
- 文档 git 工作流在私有库进行；**文档不参与本仓库双推**。

## 4. 临时文件

一次性脚本、探针、日志放 `target/tmp/<主题>/` 或 `%TEMP%`；需要保留的证据按 §2/§3 归位。临时文件不进仓库根，不进私有库提交面。

## 5. 文档与记忆

- qidicode 立项、迭代进展、最终结论统一更新 `docs/ops/qidicode-迭代文档.md`；专项技术设计/证据按 §2 归位。
- **压缩是总结，不是记忆。** 记忆只保留用户裁定、稳定偏好和真正成功的经验；失败尝试进审计错题本。
- 优先用 `session_search.sqlite` 与 `memory_search` 召回，不把整段历史重新注入上下文；结论即时落文档，大型任务当日内交接，审计/交付当日落私有库。
- 换会话前有未沉淀结论先 `/flush`；`cargo clean` / `git clean` 不影响 `C:\Users\ASUS\.qidi\`。

### 5.1 测试基线入口

历史文档中的“§5 基线”统一指向 §12 与迭代文档最新实测；本文件不维护易腐数字；cf-tools 环境债 skip 名单（13 项）见 §12。

## 6. target 与清理

- `target/tmp/` 可能含用户脚本、草稿、沙箱和备份，全部在 `cargo clean` 销毁半径内；未核对归属前不得清理。
- 清理写 `cargo clean -p <crate>`；删目录前先列内容，清理前确认无 cargo 在跑；编码手清理指令必须带排除清单。
- 根目录历史遗留（`tmp_relay/`、`review_tmp/`、`audit-*`、`gen_*.py`、`patch*.py` 等）只出不进。

## 7. 模型 / agent

- 切模型 `/model <名> [effort]`；推理强度 `/effort <low|medium|high|xhigh> [--save]`；启动覆盖 `qidi --reasoning-effort <level>`；查看 `/session-info`、`/context`。`max` 是 `xhigh` 的 CLI 别名，frontmatter `Effort::Max` 独立。
- **7.1 agent 选择**：initialize 时定型，用 `qidi --agent <名或绝对路径>`、`$env:QIDI_AGENT` 或 `[agent] name`；`--agent-profile` 只属 `qidi agent`。不存在名字不会解析期报错。只认 `summary.json` 的 `agent_name/current_model_id`，能跑不代表生效。
- **7.2 模型条目**：项目级 `[model.*]` 不进目录，per-model 设置写全局 `~/.qidi/config.toml`；项目级 `[permission]` 仍加载。`-ms-222` 不代表直连，看 `base_url`；可用性不硬编码，派活前探活。Ling 按 IP 2 QPS，多 key 无效，编码手勿选；429 直报，不换 key 重试。
- **7.3 静默回落**：frontmatter 解析失败会回落兜底 agent；稳定别名见 `docs/ops/2026-11-28-stable-model-aliases.md`。

## 8. Skills

- 技能库 `C:\Users\ASUS\.qidi\skills\`；`/<技能名>` 或自然语言触发；创建/修改用 `/create-skill`。frontmatter 可带 `effort:` / `model:`。
- 子代理用 skill 工具 + Essential 投影；危险技能默认拒 `qwen-image-lowvram`、`pdf-to-word-ocr`、`seal-extractor`、`bid-*`、`wecom-*`。
- `capability_mode="read-write"` 不含终端，需要命令时用 `capability_mode="all"`；新增预设从 default 派生后 push delta，不手抄工具清单；技能内不写死具体模型名。

## 9. 子代理编排（乐团模式）

**总原则**：质量优先于成本；允许并行但按限流控制；工具调用动态切片，不设固定硬上限。编码手模型由指挥官指定或继承；派工一律 `spawn_subagent`。

### 9.1 角色与回执
- 指挥官管规格、审计、质检、提交，不写实现；编码手按规格实现、靶向自测、禁止 commit。
- 回执三要素：可复现命令+原始输出、改动摘要、未验证项。五态 `DONE/CONTINUE/SPEC GAP/BLOCKED/REJECTED`；`DONE` 必须六字段回执+可验证物，否则降 `BLOCKED`。
- 派工单给合法出口：没做完报 `CONTINUE` + 剩余项/检查点。指挥官只在回执与可验证物支持时才宣称修复；审计结论 `ACCEPT/WARN/REJECT/SPEC GAP`。

### 9.2 验证
1. 自证：全部任务交回执三要素。
2. 抽验：指挥官重跑 2–3 条关键命令，不读实现。
3. 独立验证：中高风险另派只读席。低风险只第1层，中风险1+2，高风险三层全上+影子环境+亲读关键diff。

### 9.3 派工纪律
- 输出超40行只 `tail -20`；全量测试每轮最多一次 `tail-5`；大文件只读行范围。编码手只跑靶向，全量由指挥官收尾。
- 阶段边界/长命令/限流前落笔记；审计席给精确行域和证据包，不漫游全仓；连败3次停手，429退避/降并发/换通道。
- 有文件交集串行；序列化/截断失败不得原样重试；重派前查新目录+`summary.json` 确认旧会话真死（`task not found` 不等于已退出），带 recovery note；429瞬断仅旧会话存活时 `resume_from`。
- `ai-bridge dispatch` 是外部委派，task写单行指针，派后核 `git status`，`task_status=done` 不可信。完整派工细则见 `docs/orchestra/派工.md`。

### 9.4 铁律
- 每项修复必须有测试；代码提交前必须 `code-review`。
- 审计按 `audit-rubrics`：先自由审查后≤5条清单，报告落私有库 `审计评审/`。
- Router：不写实现计划、不把短请求演绎成工作计划、路由阶段不读实现细节（审计/高风险例外）、不替worker做技术决策、不跟随上下文引用自己调查阻塞。

## 10. Git 提交与推送

| 项 | 约定 |
|---|---|
| 远程 | `origin`（GitHub）、`gitee`、`upstream`（SMB基线）、`cnb`。origin/gitee均为 **PUBLIC**；`cnb`默认不推送 |
| GitHub网络 | 代理 `socks5://127.0.0.1:1080`；隧道任务 `QidiSeoulProxy`，掉线修复 `Start-ScheduledTask -TaskName "QidiSeoulProxy"` |
| 默认推送 | **双推 origin + gitee（仅代码）**；worktree分支推 `feat/xxx:main` |
| 可见性闸门 | 会话首次推送前、远程配置变更后，跑 `curl.exe -s https://api.github.com/repos/qidiai/qidicode` 与 `curl.exe -s https://gitee.com/api/v5/repos/xuchangming/qidicode`；private或消失则停止 |
| 提交权 | 子代理禁止commit；指挥官质检通过后统一提交 |
| 提交信息 | `<类型>: <摘要>` + 正文列要点 |
| 密钥扫描 | 当轮核 `git config --get core.hooksPath`；敏感提交前复跑 `secret-scan` |

并行会话可能同分支落commit，推送前 `git log` 核对，勿revert他人提交。`core.hooksPath` 生效后 `.git/hooks/` 整体失效，4个Git LFS钩子勿误删。

## 11. 环境硬约束

1. `rg` 已装；`git grep` 只搜已跟踪文件，查“某处没调用”慎用。
2. 工具层 shell 是 Git Bash；只有显式 `QIDI_SHELL=powershell` 才用 PS 规则。
3. 禁止递归扫 `target/`、`mem-log/`、`tmp_relay/`、`C:\Users\ASUS\.qidi\sessions\`。压缩阈值默认 85%（env > 用户 config > 服务端 > 默认）；归档由 `QidiSessionArchive` 管理，脚本 `C:\Users\ASUS\.qidi\tools\session-archive\archive_inactive.py` 用 `E:\qidi-sessions-archive`，修改前读脚本。
4. `Format-Table` 输出可能错位；重要判断看具体值/行号。
5. `read_file` 只能读 workspace 内文件；C 盘日志用终端 `-Encoding UTF8`。
6. 不擅杀 python/node/未知进程。
7. `G:\quant-platform\` 是独立项目，勿动其文件或进程。
8. 后台任务输出常延迟/丢失；以日志文件为准。
9. GPU 服务不自启；OCR/出图前确认端口，用完跑 stop 脚本。
10. 远控唯一入口是自建 RustDesk；台式机 ID 用 `rustdesk --get-id` 实况获取。
11. Intel 核显驱动版本以当轮设备管理器/`dxdiag` 为准；蓝屏先查 `C:\Windows\Minidump\`。
12. ant-ling 按 IP 2 QPS，多 key 无效；429 直报，不换 key 重试；编码手勿选。
13. 台式机 GTX 660 + 1366x768 模拟线用工厂时序 `1360x768_60.00`；1366 会被拒。
14. upstream 是 SMB 浅克隆基线，直读 `git --git-dir='\\...\grok-build-upstream\.git' log/diff`；非合并目标。
15. 浏览器工具用完只精确清理 `qidi-browser-*` 进程与 `%TEMP%\qidi-browser-*`，勿按 `msedge.exe` 乱杀；MCP Playwright 与内置 `browser_*` 是隔离上下文，勿混用。
16. 长编译起手在 Git Bash 设 `RUSTC_WRAPPER=''`（PowerShell 用 `$env:RUSTC_WRAPPER=''`），防 sccache 污染 target 缓存。
17. `run_terminal_command` 会回收常驻/GUI 子进程；`nohup`/`&`/`Start-Process` 无效，用 `[WMIClass]'root\cimv2:Win32_Process'` 在 Job 外创建并跨调用探活；WMI 继承不到当前 shell 环境变量，路径写绝对路径。


### 11.1 Linux 本机硬约束（2026-12-16 合并线）

1. **仓库路径**：`/media/qidiai/1C8834DF8834B8DA/程序开发/qidicode/qidicode-portable-windows-x64/qidicode-portable`（外置盘挂载、路径含中文，shell 命令一律加引号）；集成工作树 `/home/qidiai/qidicode-laptop`。
2. **全局命令**：`~/.local/bin/qidi`（wrapper：`export QIDI_HOME="$HOME/.qidi"` 后 exec）；配置/会话根 `~/.qidi/`，缺失会导致启动不正常。
3. **云端路由/模型目录**：`luyou.qidiai.ltd:8443`；内置 catalog `crates/codegen/cf-models/default_models.json`（合并后 323 条 / 22 渠道）+ `config.toml` 的 `[model.*]` 覆盖；`allowed_models`/`hidden_models` 用 glob；API key 在 `~/.bashrc` 的 `CODELY_PROXY_API_KEY`；**勿在 `[endpoints]` 加 `models_base_url`**（会绕过内置目录）。详见 `docs/ops/cloud-model-catalog-sync.md`。
4. **构建**：`cargo build --release -p cf-pager-bin --bin qidi -j 4`；`cargo check --workspace`；无 OS 沙箱时 headless 自测需 `--ack-no-sandbox`。
5. **`rg`**：不在 PATH；用 `git grep`/`find` 或 vendored `~/vendor/rg-15.0.0/rg`。
6. **内存 32GB**：跑 cf-shell/cf-tools 测试前先 `free -g`；吃紧时 `CARGO_PROFILE_DEV_DEBUG=0` 并把 `CARGO_TARGET_DIR` 指到空余盘。
7. **sccache 污染 target**：出现 `E0460` 用 `RUSTC_WRAPPER=''` 重编，仍报错再 `cargo clean -p <crate>`；清理遵守「先列内容、只精准清 crate」铁律。
8. **其他会话常驻进程**：绝不擅杀。

其他环境细节与脚本路径见 `docs/ops/qidicode-迭代文档.md` 与既有 runbook，不在本文件复制。

## 12. 构建与测试

| 操作 | 命令 |
|---|---|
| release | `RUSTC_WRAPPER='' cargo build --release -p cf-pager-bin --bin qidi -j 4` |
| cf-shell | `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER='' cargo test -p cf-shell --lib -j 4 -- --skip <清单>` |
| cf-memory | `cargo test -p cf-memory --lib` |
| cf-token-estimation | `cargo test -p cf-token-estimation` |
| cf-chat-state | `cargo test -p cf-chat-state --lib` |
| cf-pager | 同cf-shell热target方案，加 `QIDI_FORCE_LEGACY_CONSOLE=0` |
| playwright | MCP Playwright与内置 `browser_*` 双上下文隔离；工具数以当次discovery为准；用完按 §11.15 清理 |
| 全局校验 | `RUSTC_WRAPPER='' cargo check --workspace` |

- release冷编30–90分钟，先改名运行中exe，长构建用WMI；完成后 `qidi --version` 与SHA256双核验。macOS走 `.github/workflows/ci.yml`，依赖cfg不得窄于代码使用面。
- cf-shell环境失败族skip串见 `docs/orchestra/派工.md`，`--skip` 必须用 `--`；测试基线是历史快照，回归判断先在当前HEAD复跑。C盘热target低于约20GB先精准清 `incremental/`，不动deps。
- **环境债 skip 基线（2026-12-16 实测，14 项）**：`cf-tools` terminal 10 项（`CI-TEST-DEBT-01`）+ `bash_streaming_progress` 3 项（`CI-TEST-DEBT-02`）+ `cf-shell test_kill_reaps_process_tree` 1 项（`CI-TEST-DEBT-03`，GitHub Windows WMI/CIM 变慢/挂起），均已 `#[ignore = "CI-TEST-DEBT-0x: ..."]` 登记；原因是 real-process 退出码/流式输出在 CI/Windows 不稳定，属**预期 skip 名单，不是产品回归，不得静默放过**。`bash_streaming_progress_includes_final_drain` 通过、不 ignore；terminal 历史 7 个 `#[ignore]` 保留。复跑：`cargo test -p cf-tools --lib 'computer::local::terminal::tests'` 与 `cargo test -p cf-tools --lib bash_streaming_progress`。

### 12.1 Windows 进程树测试三事实
1. `/proc/<pid>/cmdline` 只匹配第一段，特征串挂最终exec进程argv。
2. Windows不能从Rust直接 `read_dir("/proc")`，经Git Bash。
3. kill后进程表0ms消失，幸存判定只认杀前已存在的pid，≤2s足够。

## 13. 工具链

- **13.1 工具状态**：`git gh python node cargo rustc tar tree ssh scp docker kubectl`；缺失工具以当次 `command -v` 为准。
- **13.2 shell/PATH**：`QIDI_SHELL` 可选 `bash/gitbash/pwsh/powershell/cmd`；Git Bash已设 `MSYS_NO_PATHCONV=1`、`MSYS2_ARG_CONV_EXCL=*`。`curl` 写 `curl.exe`，裸 `bash` 落WSL，`setx PATH` 有截断风险；整目录入PATH会带进 `link.exe`，只用精选 `.shims`。视觉任务只让视觉席转录像素文字与缺陷，一致性回到脚本级字符串比对。

## 14. 常见任务入口

| 任务 | 入口 |
|---|---|
| 新会话/继续 | §0读迭代文档 → `git status` → 确认任务类型 |
| 修bug | 复现证据 → §9派编码手 → 靶向 → 指挥官全量/抽验 → `code-review` → 更新迭代文档 |
| 改工具/schema | 同步schema预算、结构签名/golden、随包手册与专属测试 |
| 模型/agent不生效 | §7查全局config、启动参数、`summary.json`；别名见 `docs/ops/2026-11-28-stable-model-aliases.md` |
| 跑测试/出release | §12；旧exe先改名，版本与SHA256双核验 |
| 审计/清理 | `audit-rubrics` 报告落私有库；清理先列内容再 `cargo clean -p <crate>` |
| 监控竞品 | 只读日志/进程，不干预；结论落迭代文档与证据目录 |
| 更新文档 | 迭代进展只更新 `docs/ops/qidicode-迭代文档.md`；办公/审计/纪要进私有库 |

## 15. 维护协议

- 本文件只放稳定规则与入口；历史、证据、数字快照、失败流水不进。
- 环境/命令、测试基线、模型/技能机制、远程/推送、文件落位、审计返工变化必须触发修订；过期信息直接删改，不打补丁堆积。
- 涉及§10推送策略语义变化先经用户确认；涉及§0–§15结构变化时同轮sweep全仓 `AGENTS.md §` 引用，修复悬空指针。修订提交信息注明 `AGENTS.md 维护: <触发原因>`。
