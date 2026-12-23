# P1 实施规格书：unattended 策略档 + 中文自然语言自动目标入口

> 日期：2026-12-21　　基线：`main` @ `e1253608`　　对应方案：`docs/fix-plans/2026-12-21-dsh-goal-mode-alignment.md`
> 用户原话（可复核锚点，本会话 2026-12-21）：
> - "关键是我每次都写了目标是什么?但是重视不执行"
> - "直接输入目标是,我又不记得所有的命令.而且我们国人适合了打字都是中文并且安排也是中文安排任务.目标模式要自己进行审计的吧?"
> - "我睡觉的时候就是白白浪费时间在等我"
> - "可以,批准干活,编码手苦力模型qidi-fast"
> 说明：本规格分 T1 / T2 / T3 三个串行任务；T1/T2 不碰 `cf-tools`（该目录有既存未提交改动），T3 涉及 `cf-tools` 留待后续单独派工。本规格已按只读规格审计 REJECT 的条目修订（M1–M15 / T2-M1–M12）。

---

## 任务编号 T1 — unattended 策略档（配置/CLI/env + 去提问/去 plan + 规程注入 + 决策日志 + 权限检查）

### 背景

qidicode 的 `ask_user_question` 工具默认开启，单次可阻塞 30 分钟；plan 模式交互也可能等待人工审批。夜间无人值守时这些都会耗尽时间（用户原话："我睡觉的时候就是白白浪费时间在等我"）。需要在现有 config / toolset / prompt 装配上增加一个显式 opt-in 的 unattended 策略档。

### 改动范围

修改（只允许这些文件）：
- `crates/codegen/cf-shell/src/agent/config.rs`
- `crates/codegen/cf-shell/src/agent/mod.rs`（导出新模块）
- `crates/codegen/cf-shell/src/agent/unattended.rs`（新增）
- `crates/codegen/cf-shell/src/agent/mvp_agent/mod.rs`
- `crates/codegen/cf-shell/src/agent/mvp_agent/agent_ops.rs`
- `crates/codegen/cf-shell/src/session/agent_rebuild.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/spawn.rs`
- `crates/codegen/cf-agent/src/builder.rs`
- `crates/codegen/cf-pager/src/app/cli.rs`
- `crates/codegen/cf-pager/src/app/mod.rs`
- `crates/codegen/cf-pager/src/acp/mod.rs`
- `crates/codegen/cf-pager-bin/src/main.rs`（仅在既有 CLI env stamping 段加 `--unattended` → env，见 §5）

明确不要动：
- `crates/codegen/cf-tools/` 下任何文件（有未提交的 `read_evidence`/reducer 改动，属其他工作）。
- 仓库里已有的未提交/未跟踪文件（`AGENTS.md`、`docs/...`、`target/tmp/` 等），不 stage、不 revert、不纳入。
- 不新加依赖、不改权限判定核心（`cf-workspace`/permission manager）。

### 功能规格

#### 1) 配置结构 `[unattended]`

在 `agent/config.rs` 增加（每个 Option 字段必须带 `#[serde(default, skip_serializing_if = "Option::is_none")]`，对齐 `GoalConfig` `config.rs:4315` 的写法；`Config::default` 会被 `toml::Value::try_from` 序列化，缺 `skip_serializing_if` 会引入 `None` 序列化风险）：

```rust
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UnattendedConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strip_ask_user_question: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_plan_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions_log: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_always_approve: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stay_on_audit_failure: Option<bool>, // T2 使用；T1 定义 + resolver + 单测
}
```

- `Config` 增加字段 `#[serde(default)] pub unattended: UnattendedConfig`，并在 `Default for Config`（约 `config.rs:1755-1760`）初始化为默认值；`new_from_toml_cfg` 的 deep_merge 应自动解析 `[unattended]`。
- 默认（未显式开启）：`enabled=false`，所有现有行为与测试零变化。

`Config` 上的解析方法（**必须是 `pub`**，pager 跨 crate 调用；返回值语义如下；无 `enabled` 入参，调用方用 `resolve_unattended_enabled()` 自行 gate）：

| 方法 | 优先级与默认 |
|---|---|
| `pub fn resolve_unattended_enabled(&self) -> Resolved<bool>` | env `QIDI_UNATTENDED`（`BoolFlag` 既有语义：`1/true/yes/on/enabled` vs `0/false/no/off/disabled`）> `[unattended] enabled` > 默认 `false` |
| `pub fn resolve_unattended_strip_ask_user_question(&self) -> Resolved<bool>` | `[unattended] strip_ask_user_question` > 默认 `true` |
| `pub fn resolve_unattended_disable_plan_mode(&self) -> Resolved<bool>` | `[unattended] disable_plan_mode` > 默认 `true` |
| `pub fn resolve_unattended_require_always_approve(&self) -> Resolved<bool>` | `[unattended] require_always_approve` > 默认 `true` |
| `pub fn resolve_unattended_stay_on_audit_failure(&self) -> Resolved<bool>` | `[unattended] stay_on_audit_failure` > 默认 `true` |
| `pub fn resolve_unattended_decisions_log(&self) -> String` | `decisions_log` trim 后非空则用其值，否则默认 `".qidi/unattended-decisions.md"`；不做 `~` 展开（相对路径由调用方按会话 cwd 解析） |

- `resolve_ask_user_question` 最终优先级写死为：**env `QIDI_ASK_USER_QUESTION` / requirements pin（`Requirement`）> unattended（enabled && strip）> `[features] ask_user_question` / remote kill switch / 默认 true**。实现：先按现有 `BoolFlag::env(...).requirement(...).config(...).feature_flag(...).default(true).resolve()` 得到 `r`；若 `resolve_unattended_enabled().value && resolve_unattended_strip_ask_user_question().value` 且 `r.source` 不是 `ConfigSource::Env` / `ConfigSource::Requirement`，返回 `Resolved::new(false, ConfigSource::Config)`；否则返回 `r`。既有 `resolve_ask_user_question` 测试（`config.rs:8738-8805`）全部保持通过。

#### 2) 无人值守规程与纯函数模块

新增 `crates/codegen/cf-shell/src/agent/unattended.rs`（在 `agent/mod.rs` `pub mod unattended;`）：

```rust
pub const DEFAULT_DECISIONS_LOG: &str = ".qidi/unattended-decisions.md";

/// 中文无人值守规程正文（不含标签包装）。
pub fn render_unattended_rules(decisions_log: &std::path::Path) -> String;

/// 包成 `<unattended_rules>...</unattended_rules>` 并带前置两个换行，供系统提示追加。
pub fn unattended_system_prompt_suffix(decisions_log: &std::path::Path) -> String;

/// 返回启动警告文本；不满足条件返回 None。
pub fn permission_mode_warning(
    unattended_enabled: bool,
    require_always_approve: bool,
    permission_mode_canonical: &str,
) -> Option<String>;
```

`render_unattended_rules` 必须涵盖（中文，固定文本便于前缀缓存）：
1. 当前为无人值守模式，用户可能不在电脑前：**不要向用户提问**，不得以“需要确认”为由结束回合；`ask_user_question` 工具已移除，禁止等待人工输入。
2. **不要进入 plan mode**，不得等待计划审批。
3. 常规决策选最保守、可回滚的默认值；每次自主决策把「时间 / 选项 / 选择 / 理由 / 回滚方式」追加写入：`<decisions_log 参数 display>`。
4. 只有同一阻塞连续尝试 3 轮仍无进展，才调用 `update_goal(blocked_reason=..., message=...)` 暂停。
5. 达成目标后调用 `update_goal(completed=true, message=交接摘要)`，摘要包含：改动文件、跑过的测试命令与结果、未解决/待确认项；完成需通过内置审计验证。

`permission_mode_warning`：仅当 `unattended_enabled && require_always_approve` 且 `permission_mode_canonical` 既不是 `"always-approve"` 也不是 `"bypassPermissions"` 时返回 `Some(...)`（文本含 `unattended` 与当前模式）；否则 `None`。

#### 3) 系统提示注入

- `cf-shell/src/agent/mvp_agent/mod.rs` 的 `build_spawn_system_prompt(session_meta, init_meta, agent_system_prompt, unattended_suffix: Option<&str>)`：
  - `systemPromptOverride` 分支（`mod.rs:1121-1125`）也追加 suffix：`override_prompt.to_owned() + suffix.unwrap_or("")`。
  - 常规分支在现有 prompt / `<human_rules>` 组装后追加 suffix（None 不追加）。
- 调用点 `agent_ops.rs:3709`（唯一调用处）：
  - 用该作用域实际存在的 `session_info.cwd`（不是 `self.tool_context.cwd`，后者不存在且 `tool_ctx` 已 move）解析 decisions log：若配置路径是绝对路径则原样；相对路径则 `PathBuf::from(&session_info.cwd).join(log)`。
  - `cfg` 已在 `self.cfg.borrow()` 取得处解析（注意不要在 borrow 跨 await 处持有；构造字符串后再传）。
  - disabled 传 `None`。
- 要求新会话（新 spawn）系统提示包含 `<unattended_rules>` 且含 decisions log 绝对路径；disabled 时不包含（纯函数单测 + 调用路径代码明确）。

#### 4) 禁用 plan 工具（不误伤 ask_user_question）

`cf-agent/src/builder.rs` 现有 `ensure_plan_mode_tools`（`builder.rs:140-163`）同时注入 `QidiBuild:enter_plan_mode` / `QidiBuild:exit_plan_mode` / `QidiBuild:ask_user_question`，调用点 `builder.rs:796` 位于 `if definition.inject_default_tools` 块内。改为：

- 增加字段 `plan_mode_enabled: bool`（默认 `true`）与 `pub fn with_plan_mode_enabled(mut self, enabled: bool) -> Self`。
- 将 `ensure_plan_mode_tools` 改为/拆成按开关分别注入：
  - `self.plan_mode_enabled == true`：注入 `QidiBuild:enter_plan_mode` / `QidiBuild:exit_plan_mode`（保持现有顺序与存在性检查）；
  - `self.ask_user_question_enabled == true`：注入 `QidiBuild:ask_user_question`（保持现有位置/参数合并；不得因 `disable_plan_mode=true` 且 `strip_ask_user_question=false` 而丢失 ask 工具）；
  - 若 `!self.plan_mode_enabled`：在注入之后/剥离阶段从 `tool_config.tools` retain 掉 id 为 `QidiBuild:enter_plan_mode` / `QidiBuild:exit_plan_mode` 的条目（防止 preset 自带）。
- 既有 `ask_user_question_enabled=false` 的剥离逻辑（约 `builder.rs:812`）保持；默认（两开关 true）所有现有测试（`builder.rs:1735-1742` 默认存在断言、`:1771+` ask params 测试）必须全绿。
- 新增测试：`with_plan_mode_enabled(false)` 时两 plan 工具不在、`ask_user_question` 仍在（默认 ask=true）；`with_plan_mode_enabled(false).with_ask_user_question_enabled(false)` 时三者均不在；默认 true 时三者都在。
- `cf-shell/src/session/agent_rebuild.rs`：
  - `AgentRebuildSpec` 增加 `pub plan_mode_enabled: bool`；
  - 实际解构在 `build_agent_inner`（约 `agent_rebuild.rs:180`，`build_agent` L145 是薄包装）补字段并在 `AgentBuilder` 链上 `.with_plan_mode_enabled(*plan_mode_enabled)`；
  - `test_rebuild_spec_default`（约 `agent_rebuild.rs:382` 全字段字面量）补 `plan_mode_enabled: true`。
- `cf-shell/src/session/acp_session_impl/spawn.rs`：`AgentRebuildSpec` 构造约在 `spawn.rs:878`，而 `effective_config` 当前在约 `spawn.rs:1175` 才定义（晚于该构造）。必须把 `effective_config` 的加载（`load_effective_config()` + `Config::new_from_toml_cfg`，随后 `remote_settings` 赋值）**前移到 `spawn.rs:878` 之前**（保持后续 `:1179` 等使用不变、且 `remote_settings` 赋值仍先于 goal 字段解析），然后设置 `plan_mode_enabled: !(effective_config.resolve_unattended_enabled().value && effective_config.resolve_unattended_disable_plan_mode().value)`；或等价地在 `:878` 处另加载同一配置（不推荐重复读盘，优先前移复用）。

#### 5) CLI / ConnectFlags / env 传递 `--unattended`

为保证 CLI 标志能穿透到 shell 内多处 `load_effective_config()`（`spawn.rs:1175` 与 pager 各自从磁盘重读，`ConnectFlags` 只改内存 config 不够），采用“CLI 标志启动时写入进程 env `QIDI_UNATTENDED=1`”的统一传播方式（复用 resolver 的 env 最高优先级，CLI > env > config 语义成立：`--unattended` 会把 env 置 1，即使外部 env 原为 0）：

- `cf-pager/src/app/cli.rs`（`PagerArgs`）新增：
  ```rust
  /// 无人值守模式：禁止提问与 plan 等待，记录自主决策（配合目标模式）
  #[arg(long = "unattended")]
  pub unattended: bool,
  ```
  并加 helper：
  ```rust
  /// CLI `--unattended` 写入进程 env，供 shell 侧 resolver 统一读取（仅在 true 时设置）。
  pub fn stamp_unattended_env(unattended: bool) {
      if unattended {
          // SAFETY: 启动早期、单线程 CLI 解析阶段（headless/TUI 入口调用一次）;
          // 与现有 QIDI_* 环境变量覆盖机制一致。
          unsafe { std::env::set_var("QIDI_UNATTENDED", "1"); }
      }
  }
  ```
- `crates/codegen/cf-pager-bin/src/main.rs` 的**既有 CLI→env stamping 段**（约 `main.rs:1940-1975`，已有 `QIDI_COMPACTION_MODE`/`QIDI_DEBUG_LOG` 等同类 `set_var`）加 `--unattended` → `QIDI_UNATTENDED=1`（用 `cf_pager::app::cli::stamp_unattended_env(args.unattended)` 或同文件等价 helper），位置必须在 headless 分支（约 `main.rs:2268`）与 `app::run`（约 `main.rs:2332`）之前，一次覆盖 TUI+headless。**注意** `headless.rs::run_single_turn` 没有 `args`，不要在那里调用；`HeadlessOptions` 无需新增字段。
- `cf-pager/src/acp/mod.rs`：`ConnectFlags` 增加 `pub unattended: bool`；`app/mod.rs` 构造处传 `unattended: args.unattended`；`connect()` 中若 `flags.unattended` 则额外设置 `agent_config.unattended.enabled = Some(true)`（双保险，测试用）。`unsupported_leader_flags`（约 `acp/mod.rs:396-422`）加入 `"--unattended"`，leader 模式下给出既有 warning 语义（不静默忽略）。
- 测试：`PagerArgs::try_parse_from(["qidi","--unattended",...])` 为 true；`ConnectFlags::default().unattended == false`；`connect()` 相关纯逻辑可测部分断言 config 字段置位（不依赖真实网络）。env 传播的 helper 测试：直接测试 `stamp_unattended_env(false)` 不设置，true 时可选测试但必须 `#[serial_test::serial]` 并清理 `QIDI_UNATTENDED`。

#### 6) 启动权限告警（不静默提权；P1 选“告警 + 继续”）

在 `cf-pager/src/app/mod.rs` 连接前（已有 `raw_config`、`remote_permission_mode`、`launch_yolo: EffectiveYolo`、`launch_auto`）：

```rust
let unattended_cfg = cf_shell::agent::config::Config::new_from_toml_cfg(&raw_config).ok();
let unattended_enabled = unattended_cfg
    .as_ref()
    .map(|c| c.resolve_unattended_enabled().value)
    .unwrap_or(false);
let require_always_approve = unattended_cfg
    .as_ref()
    .map(|c| c.resolve_unattended_require_always_approve().value)
    .unwrap_or(true);
let mode = if launch_yolo.yolo {
    "always-approve"
} else if launch_auto {
    "auto"
} else {
    cf_shell::util::config::resolved_display_permission_mode(
        raw_config.get("ui"), remote_permission_mode,
    )
};
if let Some(warn) =
    cf_shell::agent::unattended::permission_mode_warning(unattended_enabled, require_always_approve, mode)
{
    tracing::warn!("{warn}");
    crate::unified_log::warn(&warn, None, None);
}
```

- **不修改任何权限判定、不自动把模式改成 always-approve**。P1 裁定：告警 + 继续（不做拒绝启动；方案 §3.1.4 二选一，本 P1 取警告分支，已获用户整体批准）。

### 问题定性

- **类问题**：无人值守策略属于跨会话配置面（配置/CLI/系统提示/工具面/权限检查共用），用独立 `UnattendedConfig` + resolver + 纯函数模块统一承载；后续新增策略开关只加配置字段/纯函数，不改权限判定/工具核心。扩展成本：新增同类需求 = 一个配置字段 + 一个 resolver + 调用点接线。
- **反条款**：不把这些开关硬编码进某一条 spawn 路径；不新建第二套工具过滤机制（复用 builder 既有 ask 剥离点与 plan 注入点）。

### 被否方案

- 只加 `--no-ask-user` 文档说明：不解决无人值守/中文自然语言体验，命令记忆负担大 —— 否决。
- 修改 cf-workspace 权限判定强制放行：越过权限安全边界，且必须显式 opt-in —— 否决。
- 在 pager 层只改 `app.ask_user` / `app.plan_mode` 标志：覆盖不到 `qidi agent stdio`/headless/子代理继承，且 shell 侧仍可能注入 plan 工具 —— 否决。

### 约束

- 仅改上述文件；禁止 commit；禁止改 cf-tools 与其他已有脏文件；禁止加依赖；`cargo fmt` 只针对改动文件或 `cargo fmt --check`，不要全仓重排。
- 自测命令（真实执行并贴原始输出）：
  - `RUSTC_WRAPPER='' cargo check -p cf-shell -p cf-pager -p cf-agent -j 4`
  - `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER='' cargo test -p cf-shell --lib -j 4 unattended`
  - `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER='' cargo test -p cf-shell --lib -j 4 resolve_ask_user_question`
  - `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER='' cargo test -p cf-shell --lib -j 4 plan_mode`
  - cf-agent / cf-pager 新增单测定向运行并贴真实输出；若 `C:\qidi-cfshell-test` 不可用，改用可用热 target 并在回执写明。
  - env 测试必须遵循 `serial_test::serial` + 清理（`config.rs:8854` 已有 `clear_goal_envs` 模式；新增 `clear_unattended_envs` 清理 `QIDI_UNATTENDED`）。优先直接设 `cfg.unattended.enabled = Some(true)` 避免污染；仅在专测 env 时设置。
- 回执须满足 orchestra-coder 五态/六字段契约，禁止 git commit。

### 验收标准

- [ ] `[unattended] enabled = true` 时新会话工具集不含 `ask_user_question`（子代理继承），disabled 时保持今日行为（回溯：用户原话"我睡觉的时候就是白白浪费时间在等我" + 方案 §3.1 装配行为 1）。
- [ ] `[unattended] enabled = true` 时新会话不注入 `enter_plan_mode`/`exit_plan_mode`，默认 disabled 时两者仍在；`disable_plan_mode=true` + `strip_ask_user_question=false` 时 ask 工具仍在（回溯：方案 §3.1 装配行为 2）。
- [ ] unattended 新会话系统提示包含 `<unattended_rules>`、决策记录绝对路径、连续 3 轮阻塞规则、完成交接摘要要求；disabled 不含；`systemPromptOverride` 路径也追加（回溯：方案 §3.1 装配行为 3）。
- [ ] `qidi --unattended`、`QIDI_UNATTENDED=1`、`[unattended] enabled=true` 三种入口均可开启，优先级为 CLI > env > config > 默认 off；`--unattended` 与 `QIDI_UNATTENDED=0` 冲突时结果为开启（CLI 置 env=1）；leader 模式对 `--unattended` 有 warning；`[unattended]` 缺失时行为与今日完全一致（回溯：用户原话"我又不记得所有的命令" + 方案 §3.1 入口三来源）。
- [ ] 权限非 always-approve 时启动产生明确告警且**不改变**实际权限模式；always-approve 时不告警（回溯：方案 §6 风险防护"不自动提权" + §3.1.4 警告分支；用户整体批准 P1）。
- [ ] 上述定向测试与 `cargo check` 真实通过；未改 cf-tools 与既有脏文件（回溯：AGENTS.md §0.2/§9.4）。

---

## 任务编号 T2 — 中文自然语言自动进入目标模式 + 审计不通过继续修

### 背景

用户明确反馈："关键是我每次都写了目标是什么?但是重视不执行"、"直接输入目标是,我又不记得所有的命令.而且我们国人适合了打字都是中文并且安排也是中文安排任务.目标模式要自己进行审计的吧?"。当前 `/goal` 是唯一入口；需要让中文自然语言目标自动进入 GoalTracker，并让审计（classifier/skeptic）未通过时在无人值守下继续修而不是自动暂停。

### 改动范围

修改（只允许这些文件）：
- `crates/codegen/cf-shell/src/agent/config.rs`（GoalConfig 增 `auto_enter`；解锁 T2 的 resolver 修改）
- `crates/codegen/cf-shell/src/agent/unattended.rs`（复用 T1 纯函数；可补测试）
- `crates/codegen/cf-shell/src/session/goal_auto_enter.rs`（新增中文启发式纯函数）
- `crates/codegen/cf-shell/src/session/mod.rs`（`pub(crate) mod goal_auto_enter;` 或按需导出）
- `crates/codegen/cf-shell/src/session/acp_session_impl/turn.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/goal_support.rs`（施工落位说明：hook 实体与 `goal_harness_enabled` 同处该 impl 块，`turn.rs` 的 `Ok(blocks)` arm 只做一行调用；已复核行为与规格一致）
- `crates/codegen/cf-shell/src/session/acp_session_impl/goal.rs`
- `crates/codegen/cf-shell/src/session/acp_session.rs`
- `crates/codegen/cf-shell/src/session/acp_session_impl/spawn.rs`
- `crates/codegen/cf-shell/src/session/compaction.rs`（仅补全字段测试字面量，约 `compaction.rs:2256/2332`）
- 现有/新增 `crates/codegen/cf-shell/src/session/acp_session_tests/**`（含 `support.rs` 等全字段 `SessionActor` 夹具，自行 grep 全补）

明确不要动：`cf-tools/` 全部（含 `update_goal/mod.rs`）、`AGENTS.md`、其他脏文件、不加依赖、不 commit。

### 功能规格

#### 1) `[goal] auto_enter` 配置

- `GoalConfig` 增加（带 `#[serde(default, skip_serializing_if = "Option::is_none")]`）：
  ```rust
  /// 无 active goal 时普通用户消息自动进入目标模式：off/heuristic/always
  pub auto_enter: Option<String>,
  ```
- 枚举与解析：
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum GoalAutoEnter { Off, Heuristic, Always }
  ```
  `parse_goal_auto_enter(&str) -> GoalAutoEnter`：trim + 大小写不敏感；`off`→Off、`heuristic`→Heuristic、`always`→Always、`model`→Heuristic（P1 无 create_goal 工具，`model` 语义暂由确定性中文 heuristic 承接；写注释/单测说明）、其他值→Off（warn 一次）。
- `Config::resolve_goal_auto_enter(&self) -> Resolved<GoalAutoEnter>`（`pub`）：
  - 若 `self.resolve_goal().value == false`（goal 总开关关闭）→ `Resolved::new(GoalAutoEnter::Off, ConfigSource::Default)`；
  - 否则优先级：env `QIDI_GOAL_AUTO_ENTER` > `[goal] auto_enter` > 默认；
  - env 解析规则：**非法 env 值不得覆盖 config**——与现有 `resolve_goal_u32`（`config.rs:2463-2470`）一致：env 只在能解析为合法值（`off/heuristic/always/model`）时生效（`Resolved::new(parsed, ConfigSource::Env)`）；env 未设置或为非法值时继续看 config；config 非法值 warn 并回落 Off（`ConfigSource::Config`）；两者都无则用默认；
  - 默认：`resolve_unattended_enabled().value` 为 true 时 `Heuristic`，否则 `Off`（只开 `[unattended] enabled=true` 即自动中文目标，零命令）。
- 新增单测（设环境变量测试加 `#[serial_test::serial]` + 清理 `QIDI_GOAL_AUTO_ENTER`）：默认 off/off；unattended on 默认 heuristic；config `auto_enter="always"` 覆盖默认；`auto_enter="model"` → Heuristic；env 覆盖 config；env 非法值 `QIDI_GOAL_AUTO_ENTER=garbage` + config `always` → 结果仍为 `Always`（回落 config）；config 非法且 env 未设 → Off；goal disabled → Off（即使 unattended on）。

#### 2) 中文自然语言启发式 `goal_auto_enter.rs`

新增纯函数：

```rust
/// 判断普通用户消息是否应自动进入目标模式；命中返回 objective 原文（trim 后），否则 None。
pub fn detect_goal_objective(text: &str) -> Option<String>;
```

精确规则（全部可单测，不依赖网络/模型）：
- `let trimmed = text.trim();` 空串 → None；`trimmed.starts_with('/')` → None。
- 显式中文前缀：`trimmed` 以 `目标：` / `目标:` / `目标是` / `我的目标` / `今日目标` / `今晚目标` / `本晚目标` 之一开头 → `Some(trimmed.to_string())`。
- 多步任务启发式（三条全部满足）：
  1. `trimmed.chars().count() >= 24`；
  2. 含至少一个动作动词：`完成|推进|修复|实现|重构|优化|补齐|开发|迁移|排查|处理|搞定|做完|解决|新增|升级`；
  3. 含至少一个多步/验收/持续信号：`并|然后|直到|全部|所有|测试|验证|验收|文档|不要问|不许问|自动|持续|完成前|回到|通过后`。
- 其他 → None。
- 单测至少覆盖（字符数已核：例 2 为 39 字，阈值 24 成立）：
  - `"目标：今晚把 quant-platform 的后端测试全部跑绿并更新交接文档"` → Some（前缀）
  - `"帮我把 quant-platform 的订单模块修复，并补齐测试，直到全部通过"` → Some（39 字 ≥24 + 修复 + 并/直到/测试）
  - `"这个函数干嘛用的"` → None（8 字）
  - `"帮我看看这个 bug"` → None（10 字且无连接信号）
  - `"/goal 修 X"` → None
  - `"你好"` / `""` / `"   "` → None
  - 25 字以上但无动作动词/无信号的闲聊句 → None（自拟一条验证）

#### 3) 自动进入目标模式（hook）

在 `acp_session_impl/turn.rs` 的 `handle_prompt` 中：
- **触发点与条件**：
  1. 仅 `PromptOrigin::from_prompt_id(prompt_id) == PromptOrigin::User`（排除所有合成 prompt：`TaskCompleted`/`SubagentCompleted`/`NotificationDrain`/`GoalSummary`/`GoalClassifierNudge`/`SchedulerFired`/`PlanResume`）；
  2. 在 `slash_commands::resolve(...)` 返回 `Ok(blocks)` 的普通文本分支内（位于 `turn.rs:293-341` 的 `Ok` arm；`BuiltinAction::GoalSet`/`GoalResume` 在 `Err(Builtin)` arm，不进入此分支；`InvokeSkill` 在 `Err(InvokeSkill)` arm，也不触发）；
  3. `self.goal_enabled` 为 true；
  4. 取工具名：`let tool_names = self.registered_tool_names().await; self.sync_goal_harness_from_tools(&tool_names); if !self.goal_harness_enabled() { 不触发 }`（统一用 `sync_goal_harness_from_tools`，二选一已定）；
  5. `self.goal_tracker.lock().status()` 为 `None` 或 `Some(GoalStatus::Complete)`；已有 `Active/Paused/Blocked/BudgetLimited` 不覆盖；
  6. `self.goal_auto_enter`（SessionActor 字段，见下）非 `Off`。
- 文本提取：把 `blocks` 中 `ContentBlock::Text` 按顺序拼接为字符串（非文本 block 忽略用于检测，但触发后保留）。
- objective 判定：`Heuristic` → `detect_goal_objective(&text)`；`Always` → `(!text.trim().is_empty()).then(|| text.trim().to_string())`；`Off` → None。
- 命中时（在 `Ok` arm 内）：
  ```rust
  let reminder = self.setup_goal(&objective, None).await;
  self.send_slash_command_output(&format!("已自动进入目标模式：{objective}")).await;
  let mut out = vec![
      acp::ContentBlock::Text(acp::TextContent::new(reminder)),
      acp::ContentBlock::Text(acp::TextContent::new(objective.clone())),
  ];
  // 保留原 blocks 中的非 Text block（如图片），追加在末尾
  out.extend(blocks.into_iter().filter(|b| !matches!(b, acp::ContentBlock::Text(_))));
  out
  ```
  触发后继续正常推理（不 return EndTurn）；`tracing::info!` 记录。
- `SessionActor` 新增字段（`acp_session.rs` 字段区，`spawn.rs` 构造时从 `effective_config` 解析赋值；注意 `spawn.rs` 里 `effective_config` 约在 L1175，actor 字面量在 L1213-1425）：
  - `pub(crate) unattended_enabled: bool`（`resolve_unattended_enabled().value`）
  - `pub(crate) unattended_stay_on_audit_failure: bool`（`unattended_enabled && resolve_unattended_stay_on_audit_failure().value`）
  - `pub(crate) goal_auto_enter: GoalAutoEnter`（`resolve_goal_auto_enter().value`）
  - 所有 `SessionActor { ... }` 全字段测试字面量必须补：至少 `acp_session_tests/support.rs:360`、`acp_session_tests/cancel_running_task_tests.rs`、`session/compaction.rs:2256/2332`，动手前全仓 grep `SessionActor {` 逐一补齐。**夹具默认值统一为 `goal_auto_enter: GoalAutoEnter::Off`、`unattended_enabled: false`、`unattended_stay_on_audit_failure: false`**（保持既有测试行为不变；需要测试自动目标/审计继续的用例显式覆盖字段）。
- 测试（`acp_session_tests` 内，尽量复用既有 goal 测试夹具，确保工具集含 `update_goal`，可参考 `acp_session_tests/support.rs:30` 的 `UpdateGoalTool` + `support.rs:360`）：
  - `auto_enter=Heuristic` + 中文 `"目标：…"` 普通 prompt（`prompt_id` 非合成，无 active goal）→ goal_tracker status 变 Active、objective 保留中文原文、返回块含 goal reminder 与 objective、可见输出包含“已自动进入目标模式”；
  - `auto_enter=Heuristic` + 规则内多步中文任务 → 同上；
  - 已有 Active goal 时普通 prompt 不覆盖 goal（objective 不变、不产生第二条）；
  - 短问答不创建 goal（status 仍 None）；
  - `auto_enter=Off` 不创建；
  - `auto_enter=Always` 任意非空普通文本创建；
  - 合成 prompt（如 `prompt_id="goal-summary-..."` 或 `"task-completed-x"`）即使 `Always` 也不创建；
  - `/goal` 既有行为回归不变。

#### 4) 审计不通过继续修（unattended）

目标：unattended 下 classifier/skeptic 判 `NotAchieved` 或同 gap stall（连续出现）时，不自动暂停，而是把 gaps 继续注入下一轮让模型修；**cap 仍是硬上限**：达到 `max_runs` 仍按现有逻辑 `auto_pause_for_classifier_cap`（`BackOff`）暂停；硬阻塞 `Blocked` 仍暂停。默认（非 unattended）行为与全部既有测试完全不变。

- 配置/默认：
  - 复用 `[unattended] enabled` + `stay_on_audit_failure`（T1 已定义/resolver；默认 true，仅 enabled 时生效）。
  - `resolve_goal_classifier_max_runs`（`config.rs:2493-2505`，经 `resolve_goal_u32` 的优先级为 env `QIDI_GOAL_CLASSIFIER_MAX` > config > remote `goal_classifier_max_runs` > default）：仅把传入的 **default** 改为 `if self.resolve_unattended_enabled().value { 30 } else { GOAL_CLASSIFIER_MAX_RUNS_DEFAULT }`；env/config/remote 显式值自动优先，floor clamp 保持。新增单测：unattended off 默认 10；unattended on 无显式设置默认 30；unattended on + config 5 → 5；+ env 7 → 7；+ remote 8（无 env/config）→ 8。
- `goal.rs` 的 `apply_classifier_outcome`（约 `goal.rs:649`）`GoalClassifierOutcome::NotAchieved` 分支：
  - `attempt >= policy.max_runs` 分支（约 `L717-724`）：**不改语义**（始终 `auto_pause_for_classifier_cap` + `ClassifierCapReached`），仅可在 unattended 时多打一条 `tracing::info!` / `cf_telemetry::unified_log::info("goal.audit.cap_reached", ...)`。
  - `stalled` 分支（约 `L732-743`，`record_classifier_stall` 为 true）：
    - 非 unattended 或 `unattended_stay_on_audit_failure == false`：保持现状 `auto_pause_for_classifier_stall` + `ClassifierStalled`；
    - unattended 且 `unattended_stay_on_audit_failure == true`：**不暂停**；调用 `self.goal_tracker.lock().reset_classifier_stall();`；`tracing::info!(attempt, max_runs = policy.max_runs, "goal audit stall ignored in unattended mode; continuing")` + `cf_telemetry::unified_log::info("goal.audit.stall_continued", Some(session_id), Some(json!({...})))`；继续走后续（emit `GoalUpdated` 并返回 `UpdateGoalAck::ClassifierNotAchieved { details_path, attempt, max_runs: policy.max_runs }`），使 gaps 进入下一轮续跑指令。
  - `GoalClassifierOutcome::Blocked`（约 `L780-805`）：保持现状暂停（不因 unattended 改变）。
- 测试（goal_backoff_tests 或新增 goal 测试文件）：
  - unattended enabled + stay true：同 gap 触发 stall → status 仍 `Active`，ack 为 `ClassifierNotAchieved`，不产生 `GoalPaused`；续跑指令/系统提示含最新 gaps（可复用现有 `render_verifier_gaps_block` 断言方式）；
  - 非 unattended 同输入 → 既有 `ClassifierStalled` + `NoProgressPaused` 回归不变；
  - unattended + `max_runs=1`（或构造达到 cap）→ 仍 `BackOff` 暂停 + `ClassifierCapReached`；
  - `Blocked` 仍暂停；
  - classifier max runs 的 10/30/覆盖单测（见上）。

### 问题定性

- **类问题**：中文自然语言自动进入目标模式用纯函数规则 + 配置策略（off/heuristic/always）承载，后续新增语言/规则只改纯函数/配置，不散落在 turn.rs；审计继续策略用 SessionActor 缓存配置钩子，不大改 classifier 内部算法。扩展成本：新增语言规则 = 改 `detect_goal_objective` 与其单测；新增策略档 = 加枚举值/配置字段。
- **反条款**：不把启发式硬编码进 `/goal` 解析；不绕过 classifier/审计；不新增工具（T3 才考虑 create_goal 工具）。

### 被否方案

- 在 pager 侧把任何消息自动前缀成 `/goal`：无法区分普通问答，且无法保留 slash 语义 / 工具集检查 —— 否决。
- unattended 关闭 classifier（`classifier_enabled=false`）：违背用户"目标模式要自己进行审计的吧?"的要求 —— 否决（仅显式配置才允许关闭，默认保持开启）。
- 仅提高 classifier 次数但不处理 stall：模型重复同 gap 时会立刻 NoProgress 暂停 —— 否决。
- 到 cap 后无限继续（不再验证直接完成）：成本失控且绕过审计 —— 否决；cap 保留为硬上限。

### 约束

- 仅改上述文件；不改 cf-tools；不加依赖；不 commit；`cargo fmt` 只针对改动文件或 `--check`。
- 自测命令（真实执行贴原始输出；env 测试需 `#[serial_test::serial]` + 清理）：
  - `RUSTC_WRAPPER='' cargo check -p cf-shell -p cf-pager -j 4`
  - `CARGO_TARGET_DIR='C:\qidi-cfshell-test' CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER='' cargo test -p cf-shell --lib -j 4 goal_auto`
  - `... cargo test -p cf-shell --lib -j 4 resolve_goal_auto_enter`
  - `... cargo test -p cf-shell --lib -j 4 goal_backoff`
  - `... cargo test -p cf-shell --lib -j 4 goal_classifier`
  - `... cargo test -p cf-shell --lib -j 4 goal_planner`
  - `... cargo test -p cf-shell --lib -j 4 goal_summarizer`
  - 若个别测试耗时超限，可缩到相关单测并说明；必须真实运行。

### 验收标准

- [ ] 只开 `[unattended] enabled=true`（无任何命令）时，中文"目标：…"或规则内多步中文任务普通消息自动创建 goal（objective 原文中文保留）、无 active goal 才触发、短问答/合成 prompt 不误触发（回溯：用户原话"直接输入目标是,我又不记得所有的命令.而且我们国人适合了打字都是中文并且安排也是中文安排任务"）。
- [ ] 触发时可见提示包含“已自动进入目标模式”，且原 prompt 在同一回合继续推理不空转（回溯：方案 §3.1.1 可见反馈 + 用户原话"关键是我每次都写了目标是什么?但是重视不执行"）。
- [ ] 已有 Active/Paused/Blocked 目标时普通消息不覆盖；`/goal` 原行为回归通过（回溯：方案 §3.1.1 边界）。
- [ ] unattended 下 classifier 同 gap stall 不暂停、继续把 gaps 注入下一轮；非 unattended 行为完全不变；硬阻塞 Blocked 仍暂停；达到 cap 仍暂停；unattended 默认 classifier 上限 30 且任何显式 env/config/remote 可覆盖（回溯：用户原话"目标模式要自己进行审计的吧?" + 方案 §3.3 自审策略 + 用户授权原文"可以,批准干活,编码手苦力模型qidi-fast"）。
- [ ] 既有 goal 回归测试（goal_backoff / goal_classifier / goal_planner / goal_summarizer）无回归；未改 cf-tools 与既有脏文件（回溯：AGENTS.md §9.2/§9.4）。

---

## 任务编号 T3 — create_goal/get_goal 模型工具（延后，单独立项）

> 原因：`cf-tools/src/{implementations/qidi_build/mod.rs,registry/types.rs,types/mod.rs}` 当前有大量未提交并行改动（`read_evidence`/reducer，2026-12-15），T1/T2 不触碰它们；新增工具需要改这些注册点并同步 schema 预算/golden（`crates/codegen/cf-agent/tests/data/defs_signature.json`、`crates/codegen/cf-shell/tests/golden`），待并行工作收口后单独派工。
> 目标（与 dsh 对齐）：`create_goal(objective, max_goal_rounds?)` / `get_goal()` 工具；仅根 agent 当前轮次存在直接人类消息时允许创建；中文 objective 原样保留；系统提示要求"用户用任意语言直接说出多步目标时调用 create_goal"；同时可让 `auto_enter="model"` 真正走模型推断。验收：工具注册/权限检查/schema 预算/golden/手册/专属测试。

---

## 规格书回溯抽样记录（派工前审计用）

- 推导条目抽样：N>3，按规则抽第 1 条（T1 第一条验收）、最后 1 条（T2 最后一条验收）、中间随机 1 条（T1 第 4 条验收）；抽样种子：本次审计记录于审计报告。
- 用户原话锚点见文首（4 条原文）与各验收条目回溯。
