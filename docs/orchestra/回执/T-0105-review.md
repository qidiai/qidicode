# T-0105 独立代码审查报告 — cli.rs bin name 归一化修复

- 审查席：独立只读审查（code-review 标准）
- 审查对象：`git diff crates/codegen/cf-pager/src/app/cli.rs`（docs/orchestra 两文档不在范围）
- 工具调用预算内完成，未改动任何文件

## 1. 审查过程与证据

### 1.1 改动全貌
- `git diff`：提取 `resolve_bin_name`（cli.rs:784-805，纯函数，17 行）+ 11 处文档串 grok→qidi + 2 个新测试（cli.rs:939-983）+ 41 处测试 argv[0] 占位符 `"grok"`→`"qidi"`。
- 原实现（diff 删除侧）：`std::env::args().next()` → `Path::file_name()` → `filter(|n| *n == "grok" || *n == "agent")` → `unwrap_or("grok")`。兜底写死 `"grok"`，且不过滤 `.exe` 后缀 → Windows 上 argv[0]=`qidi.exe` 两个条件同时落空 → `Usage: grok`。

### 1.2 根因与意图考证（规则 2 前置）
- `git log -S '== "grok" || *n == "agent"' -- .../cli.rs` → 唯一条目 `fb70db6c Initial QIDI Code fork from grok-build`：归一化逻辑自上游 grok-build 继承，**是 deliberately 设计**（上游真实发货 `grok`/`agent` 两个 bin 名，需把改名/别名调用收敛到规范名），不是疏漏。据此判断：不能简单"让 clap 直接用 argv[0]"——那会把任意调用名（复制品、wrapper、改名副本）回显进 usage，改变既有契约。
- 交叉验证根因：`crates/codegen/cf-pager/src/app/mod.rs:1700-1701` 预存测试 `assert_eq!(PagerArgs::command().get_name(), "qidi")` 与 `:1713` 的 `"Usage: qidi [OPTIONS] [PROMPT] [COMMAND]"` 表明 **derive 层名字早已是 qidi**；真实 invocation 显示 grok 的唯一通道就是 `parse_from` 首个元素覆写的 parse 期 bin_name。**修复打的是根因，且是唯一根因。**

### 1.3 resolve_bin_name 桌面推演（规则 3，fn 在 cli.rs:791-805）
| 输入 | 推演 | 结果 | 判定 |
|---|---|---|---|
| `None` | let-else 直接返回 | `"qidi"` | ✓ |
| `"qidi.exe"` | file_name→`qidi.exe`，剥 `.exe`→`qidi` | `"qidi"` | ✓ 修复核心 |
| `"C:\\Users\\me\\qidi.exe"` | Windows 路径 file_name 正确 | `"qidi"` | ✓（测试 :943 已覆） |
| `"./qidi"` / `"qidi/"` | file_name→`qidi` | `"qidi"` | ✓ |
| `"grok"` / `"grok.exe"` / `"agent"` / `"agent.exe"` | 剥后缀后精确匹配 compat 臂 | `"grok"`/`"agent"` | ✓ 兼容语义保留且**优于旧代码**（旧代码遇 `.exe` 兼容名也跌落 grok） |
| `"weird"` / `""` / `".."` / `"/"` | file_name 为 None 时 unwrap_or(raw) 回落原串，最终 `_` 臂 | `"qidi"` | ✓ 空串不 panic（`Path::new("").file_name()==None`→`""`→`_` 臂） |
| `"QIDI.EXE"` / `"Grok"` | 大小写敏感不匹配 | `"qidi"` | ✓ 可接受（发货名恒定 `qidi.exe`），且 doc 注释 :789-790 明确声明 case-sensitive，诚实 |
| `"qidi.exe.exe"` | 剥一次→`qidi.exe`→`_` 臂 | `"qidi"` | ✓ |
- 潜在边界（**预存、非本次引入**）：入口用 `std::env::args()` 而非 `args_os()`，非 UTF-8 argv[0] 会 panic——旧代码同样如厮，行为零变化，不计本次发现。

### 1.4 测试最终形态核对（工作区文件，非 diff）
- 单测 cli.rs:939-950：覆 None/`qidi.exe`/`./qidi`/Windows 全路径/grok/agent/weird 共 7 断言，无恒真空洞。
- help 测试 cli.rs:952-983：`try_parse_from(["qidi","--help"])` → `err.render()` → 手写 CSI 剥离循环（:958-971，正确消费 `ESC [ params final-byte`，clap 只用 SGR 终字节 `m`，非 tty 测试环境下 clap 本就默认无色，剥离器是保险）→ 断言 `contains("Usage: qidi")` 且 `!contains("Usage: grok")`。

### 1.5 误伤与重复排查（规则 6/7）
- `git grep 'Usage: grok' -- '*.rs'`：全仓仅剩 cli.rs 新测试的负断言（:980）+ **mcp_cmd.rs:294,352 两条运行时错误串**（`Usage: grok mcp add ...`，手写字符串，非 clap 渲染，不在本 diff 文件内）。
- `grep get_bin_name`：cf-pager/cf-shell 无任何消费 clap bin_name 的代码；clap 的 bin name 仅影响 usage/help/报错的**显示**，不参与解析匹配 → 改名零解析影响。
- `screen_mode_relaunch.rs:234` 用 `current_exe()` 自重投，不经 bin name；其测试里的 `"grok"` 只是 argv 占位符（:445 等），无契约依赖。
- `grep strip_suffix(".exe")` 全 crates 仅 cli.rs:799 一处——**无既有等价辅助函数被重复造轮子**。
- `[[bin]]` 核对：cf-pager-bin 仅 `qidi` 一个目标；测试注释"grok/agent are still shipped/aliased binaries"（:944）在本仓无 bin 目标佐证（属上游历史口径），但保留 compat 臂与 fork 意图一致，且零成本，可接受。

## 2. 发现（按严重级）

### F1［低-中｜遗留同类缺陷，建议后续小修］`Usage: grok` 残留在邻文件未被覆盖
`crates/codegen/cf-pager/src/app/mcp_cmd.rs:294` 与 `:352` 仍向用户输出 `Usage: grok mcp add ...`。与 T-0105 修复的是**同一用户可见症状、同一 rebrand 缺陷类**，仅因不在 cli.rs 而漏网。非本次回归、零风险，但说明 T-0104 普查的"覆盖面"结论不完整。建议单独两行修复（含把测试里的 `"grok-pager"` 占位符 mod.rs:1723 一并换掉）。

### F2［低｜测试质量］help 测试不经过真实运行时路径
cli.rs:953 的 `try_parse_from(["qidi", ...])` 显式喂 bin name，钉住的是"derive 层无 `#[command(name/bin_name)]` 覆写 + clap 会渲染所喂名字"，**不经 `std::env::args() → resolve_bin_name` 的真实链路**。真正的回归防线是 :940 纯函数单测。该测试作为 derive 层 tripwire 有价值、不会恒真，但读者不应误以为它覆盖了集成路径。另 :980 的负断言与 :976 正断言重复（前者被后者蕴含），属冗余无害。

### F3［低｜测试质量］`.exe` 剥离对 compat 臂无用例
:941-943 只验了 `qidi.exe` 的剥后缀；`grok.exe`/`agent.exe`（剥后缀+ compat 匹配的**组合路径**，正是本次相对旧行为的行为变更点）与空串 `""` 均未覆。补 2-3 条断言成本极低，建议顺手补（不阻塞）。

### F4［文件大小｜预存问题，非本次造成］
cli.rs 现状 **1323 行**（`wc -l`），改动前 `git show HEAD:...` = **1258 行**——1000 行红线在 fork 时即已越过，本 diff 净增 +65 行（+5.2%）使其更胖但**不是越线原因**。建议后续把 `mod tests` 拆为 `cli/tests.rs` 子模块或拆分 PagerArgs 定义，不阻塞本次。

### 明确"无"的类别
- **结构回归（规则 1）：无。** 新增为 17 行纯函数 + 单一 `match`，无新分支循环、无特例堆积；调用点从 8 行链式收成 1 行，复杂度净下降。
- **柔道机会（规则 2）：无。** "删掉归一化让 clap 直接用 argv[0]"经 git log 考证会破坏 fork 时的 deliberate 契约（改名/别名调用收敛规范名）；当前修法最小且保意图。返回 `&'static str` + 调用点 `.to_owned()` 是与 `env::args()` 迭代器拼接的最小代价写法，无更简路径。
- **下游契约破坏（规则 6）：无。** clap bin name 纯显示用途，全仓无 `get_bin_name` 消费者；mod.rs:1700 预存测试证明 derive 名早已是 `qidi`，无任何既有测试/代码依赖 `Usage: grok` 渲染结果。
- **重复造轮子（规则 7）：无。** 全 crates 仅此一处 `.exe` 剥离逻辑。
- **可读性：无问题。** doc 注释 :784-790 准确说明 None/未知名/.exe/case-sensitive 语义，与实现一致。

## 3. 最终裁定

# APPROVE

理由：根因判断正确且经 git 历史 + mod.rs 预存测试双重实证；修复最小、保住了 fork 时 deliberate 的归一化契约；`resolve_bin_name` 各边界推演全部正确；无结构回归、无下游误伤、无重复轮子；测试钉住了核心行为。F1（mcp_cmd 两条 `Usage: grok`）是预存的同类残留、不在本 diff 文件面且零风险，应另开小修而非阻塞；F2/F3 为测试增强建议；F4 为预存文件大小问题。四项均不构成"必须修项"，可进入构建。
