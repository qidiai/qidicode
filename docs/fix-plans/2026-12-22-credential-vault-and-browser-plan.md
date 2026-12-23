# 凭证库（cf-vault）+ 内置浏览器持久化 + Rust 原生按需加载方案

> 日期：2026-12-22
> 版本：**v2**（按审计报告 `qidiwork-docs/审计评审/2026-12-22-凭证库与内置浏览器方案-审计.md` 修订：4 项阻断 + 8 项建议，见 §8）
> 范围：QIDI Code（`G:\qidicode`）
> 目标：把"账号密码/TOTP 凭证库"做成 qidicode 的 Rust 原生配套模块（**不做 MCP**），配合内置浏览器做到"登录一次、以后复用 / 需要时自动填账号密码"，并按需加载、可运行时开关（Rust 层热插拔）。
> 参考调研：OpenAI Codex `secrets/`、台式机 dsh-account-vault、NVIDIA/NOCA credential-storage、Claude Code / AtomCode / Grok Build 插件与工具搜索、GitCode agent-development 频道（AAS / superpowers / reverse-api-engineer 等）。

---

## 0. 结论摘要

- **不做 MCP server**。凭证库是一个编译进 qidicode 的 Rust crate + 内置工具族，进程内调用，没有子进程/协议/schema 拷贝。
- **三层拆分**：
  1. `cf-vault`（新 crate）：加密账号库（账号/密码/TOTP/网址/说明）、OS keyring 主密钥、锁定/解锁状态机、审计与脱敏；
  2. `cf-tools/src/implementations/vault/`：`vault_list_accounts`、`vault_run` 两个内置工具；**占位符注入** `{{vault:<账号>.<字段>}}` 在宿主侧解析（宿主侧、权限之后，模型看不到明文）；
  3. `computer/local/browser.rs`：内置浏览器 **持久 profile** + **headed 开关**（配合凭证库自动登录；也支持用户手动登录一次）。
- **按需加载 + 热插拔**（纯 Rust）：`[features] vault` 默认 `false`（不注册工具、零 schema 成本，仅留一行能力提示）；开启后走**原生 tool_config 注入**（`cf-agent/src/builder.rs` 条件 push），运行中切换走既有 **`workspace.update_tool_config` RPC**（**回合边界生效**，mid-turn 会被拒——不是 `FinalizedToolset::register_tool`，那是 MCP 动态工具路径）；首次使用时才初始化/解密。
- **分期**：T1 `cf-vault` 存储层 → T2 vault 工具 + 注册/开关 → T3 占位符注入 + 脱敏/审计 → T4 内置浏览器持久 profile + headed → T5 管理入口（`qidi vault` CLI 或 `/vault` 斜杠命令）+ 全量回归 + 审计。
- **不做**：MCP、Rust 动态库热加载（dylib/ABI）、明文兜底、绕过验证码/风控。

---

## 1. 现状（代码实证）

| 事实 | 位置 |
|---|---|
| 内置浏览器 launch 用 `tempfile::TempDir` 临时 profile | `crates/codegen/cf-tools/src/computer/local/browser.rs:677-679`（`launch`） |
| `Inner._user_data: tempfile::TempDir` | `browser.rs:90` |
| Chromium 启动配置只有 headless（注释称 0.9 未导出 HeadlessMode） | `browser.rs` `build_browser_config_with_executable` |
| chromiumoxide 0.9.1 **有** `BrowserConfigBuilder::with_head()` | `chromiumoxide-0.9.1/src/browser/config.rs:176` |
| 内置 browser 工具 5 个：navigate/snapshot/click/type/read | 注册点 `crates/codegen/cf-agent/src/builder.rs:753-760`（默认注入）；`cf-tools/src/registry/types.rs:849-853` |
| `FinalizedToolset::register_tool` **是 MCP 动态工具路径**（写死 `namespace: ToolNamespace::MCP` + `ToolInput::MCPTool`），**不用于**原生工具热插拔 | `cf-tools/src/registry/types.rs:2010-2068`（impl block `:1429`） |
| 原生工具热更路径：`update_tool_config`（hub RPC `workspace.update_tool_config`，**回合边界生效**，mid-turn 被拒） | `cf-workspace/src/handle.rs:813`；测试 `:5106` `update_tool_config_rejects_mid_turn_then_succeeds_at_boundary` |
| 惰性注册范例（按需注册） | `cf-tools/src/registry/types.rs:2078`（`ensure_read_evidence_registered`） |
| 动态工具管线（常驻段/按需段） | `cf-tools/src/registry/dynamic_tools.rs`、`resident_set.rs`；开关 `[features] dynamic_tools` 默认 false（`cf-shell/src/agent/config.rs:2886 resolve_dynamic_tools`） |
| 会话工具调用顺序：parse args(:978) → `send_tool_call_start`(:1096) → `PreToolUse` hook(:1126) → permission(~:1150+) → `PreparedToolCall{raw_arguments, parsed_args}`(:1558) → `dispatch_tool` 用 `parsed_args`（`tool_dispatch.rs:47`） | `cf-shell/src/session/acp_session_impl/tool_calls.rs`、`tool_dispatch.rs` |
| 工具按 `ToolConfig.kind` 做 capability 过滤 | `cf-workspace/src/capability.rs:42-56`（`CapabilityMode::filter`） |
| features→builder 的注入范例（web_search / web_fetch / lsp 按 config `is_enabled()` / `is_some()` 条件 push） | `cf-agent/src/builder.rs:769-781` |
| QIDI_HOME 解析 | `crates/codegen/cf-dirs`（`qidi_home` / `default_qidi_home`） |
| workspace members 显式列表 | 根 `Cargo.toml:5` `members = [` |
| 依赖现状 | `zeroize` 已有（cf-agent/cf-shell/cf-auth/cf-telemetry/cf-workspace 的 Cargo.toml；Cargo.lock 有）；`hmac`/`sha1`/`sha2`/`base64`/`rand` 已有；**缺** `scrypt`/`aes-gcm`/`keyring`/`age`（Cargo.lock 0 条） |
| CI `cargo-deny` | `.github/workflows/ci.yml:76-88` —— **advisory-only**（`continue-on-error: true`），不硬卡；`deny.toml` 有 license allow-list，新依赖仍须跑 `cargo deny check` 人工核对 |
| 现在没有任何账号库/凭证存储 | 全仓无 `vault`/secret store 实现（`rg -il vault crates/codegen --glob '*.rs'` 仅命中无关文本） |

---

## 2. 架构总览

```
                 ┌─────────────────────────────┐
                 │  cf-vault (new crate)        │
                 │  · 加密文件 vault.json       │
                 │  · OS keyring 主密钥         │
                 │  · TOTP / 锁状态 / 脱敏      │
                 └──────────────┬──────────────┘
                                │ 库调用
┌───────────────────────────────▼──────────────────────────────┐
│ cf-tools/src/implementations/vault/                           │
│  vault_list_accounts / vault_run（ToolKind: Read / Execute）  │
└───────────────┬──────────────────────────────────────────────┘
                │ 原生 tool_config 注入（builder.rs 条件 push）
                │ 运行中切换：workspace.update_tool_config（回合边界）
┌───────────────▼──────────────────────────────────────────────┐
│ cf-shell 会话工具注册表（[features] vault 开关，热插拔）       │
│  PreparedToolCall 构造时解析 {{vault:<账号>.<字段>}}          │
│  （权限之后；raw_arguments/hooks/权限/UI 只见占位符）          │
└───────────────┬──────────────────────────────────────────────┘
                │ 仅 parsed_args 携带解析值
      browser_type / run_terminal_command / 任意工具
                │
┌───────────────▼──────────────────────────────────────────────┐
│ cf-tools/computer/local/browser.rs                           │
│  持久 profile（~/.qidi/browser-profile，单实例锁）+ headed    │
└──────────────────────────────────────────────────────────────┘
```

---

## 3. 详细设计

### 3.1 `cf-vault` crate（`crates/codegen/cf-vault/`）

**文件结构**
```
src/lib.rs        # 公开 API：VaultStore trait + Vault + VaultState + 错误码
src/model.rs      # AccountRecord / VaultFile / SecretField
src/crypto.rs     # scrypt 派生 + AES-256-GCM 加解密（版本化信封）
src/keyring.rs    # KeyringStore trait + OS keyring 实现（Windows Credential Manager）
src/store.rs      # 文件路径、原子写、文件锁、指纹缓存
src/totp.rs       # Base32 解码、RFC 6238（SHA-1/30s/6 位，用已有 hmac+sha1）
src/sanitize.rs   # 明文变体收集与输出替换
```

**依赖清单（新增需过 `cargo deny check` 与 `deny.toml` allow-list）**
- 新增：`scrypt`（KDF）、`aes-gcm`（AEAD）、`keyring`（OS keyring 适配）。
- 复用已有：`zeroize`（清零）、`hmac`/`sha1`/`sha2`（TOTP 与指纹）、`base64`、`rand`。
- `KeyringStore` 抽象为 trait + 测试用 Mock（Codex 的 `MockKeyringStore` 模式）；Linux/无头 keyring 失败时 fail-closed（报错），单测不依赖真实 keyring。

**数据模型**
```rust
const VAULT_VERSION: u8 = 1;

struct VaultFile {
    version: u8,
    records: Vec<AccountRecord>,   // 或 BTreeMap<id, AccountRecord>
}

struct AccountRecord {
    id: String,                    // uuid/短 hash
    name: String,                  // 唯一，如 "小红书主号"
    platform: Option<String>,
    url: Option<String>,
    username: String,
    password: String,
    totp_secret: Option<String>,   // Base32 或 otpauth://
    notes: Option<String>,         // 使用说明 / 备注
}
```
- 整份 `VaultFile` 加密后落盘：**`<qidi_home>/vault/vault.json`**（固定命名：外层为密文 JSON 信封 `{version,kdf,salt,params,nonce,ciphertext}`），权限 `0600`。
- 明文结构只在内存；对外只暴露 `VaultMeta`（不含 password/totp_secret）。

**主密钥与加密（照 Codex `secrets/local.rs`）**
- 主密钥：`OsRng` 生成 32 字节 → base64 → 存 OS keyring；`service="qidi"`，`account = "vault|" + sha256(canonical(qidi_home))[:16]`；生成后 `wipe_bytes` 抹掉临时 buffer。
- keyring 不可用 / 缺失而文件存在 → **直接 `key_missing` 报错，无明文兜底**（NOCA/Codex 原则）。
- 加密：`scrypt(passphrase, salt)` 派生 32 字节 → `AES-256-GCM`（随机 nonce 12B）；信封记录 `version/kdf/salt/params/nonce/ciphertext`；`version` 高于支持值拒绝。
- 解密缓存：`Cached { path, ciphertext_hash, key_hash, file: Arc<VaultFile> }`，命中需三者全等（照 Codex `CachedSecrets`）；持锁解密避免并发重复 scrypt。
- 原子写：同目录临时文件 `.<name>.tmp-<pid>-<nanos>`（`create_new`）+ `sync_all` + `rename`；Windows 目标存在时 remove-then-rename 兜底。
- **多进程写保护**：`<qidi_home>/vault/vault.lock` 独占文件锁（新增 `fs4` 或 `fd-lock` 之类，或手写 `create_new` lockfile + pid 校验）；写前读最新文件，防 lost update。

**锁定/解锁状态机**
```rust
enum VaultState {
    LockedUntilUnlock,              // 会话级锁存：不自动解锁，须显式 /vault unlock
    Unlocked(Arc<UnlockedVault>),
}
```
- 解锁：新会话首次使用可**默认 keyring 自动解锁**（`/vault unlock` 也可显式触发）；若后续提供主密码模式，则解锁需用户输入。
- 上锁：`/vault lock` 或闲置超时（默认 15 分钟，可配置 0=关闭）→ 进入 **`LockedUntilUnlock`** 并丢弃 `Arc<UnlockedVault>`、zeroize；**不再自动从 keyring 解锁**，必须用户显式 `/vault unlock`（或开新会话）。
- 操作时间戳记录在 UnlockedVault 内，后台定时器或每次访问检查是否超时。

**TOTP**：`decode_base32` / `totp_code(secret, now)`（SHA-1、30s、6 位，已有 `hmac`/`sha1`），与标准实现一致。

**错误码**：`key_missing / decrypt / deserialize / version_check / keyring_load / keyring_create / key_generate / directory_create / file_write / file_sync / file_replace / lock_busy / locked / account_not_found / ambiguous_account`。

**脱敏（sanitize.rs）**
- `collect_variants(account)`：password、当前 TOTP（username 不遮，模型需要可见），覆盖明文 / base64 / base64url / hex / URL 编码；
- `redact(text, &variants)` → `[已隐藏的凭据]`；用于工具输出与日志。

**审计**
- `<qidi_home>/vault/audit.jsonl`（0600）：`unlock/lock/auto_lock/list/use/run/add/update/delete`，每条 `{ts, action, account, tool, ok, detail}`，**不含明文**；超过阈值轮转（保留最近 N 条）。

### 3.2 工具层（`cf-tools/src/implementations/vault/`）

| 工具 | 输入 | 行为 |
|---|---|---|
| `vault_list_accounts` | `{}` | 返回元数据列表（id、name、platform、url、username、notes、has_totp）。**不含 password/totp_secret**。锁定/关闭时报错提示。 |
| `vault_run` | `{account, command}` | 用账号执行命令：环境变量注入 `VAULT_USERNAME / VAULT_PASSWORD / VAULT_TOTP / VAULT_URL / VAULT_PLATFORM / VAULT_ACCOUNT_NAME`（dsh `account_vault_run` 同款）；输出经 `redact`；走既有审批/权限。 |

- **ToolKind / capability 语义**（`cf-workspace/src/capability.rs:42-56` 按 `ToolConfig.kind` 过滤）：
  - `vault_list_accounts` → `ToolKind::Read`（ReadOnly 子代理可见/可用；不新增 kind，避免动 `ALL_TOOL_KINDS` 穷尽表）；
  - `vault_run` → `ToolKind::Execute`（ReadWrite 模式无 Execute → 被过滤，仅 Execute/All 子代理与主会话可用；受现有 shell 权限约束）。
- **注册点**（修正：不用 `FinalizedToolset::register_tool`，那是 MCP 路径）：
  - 默认注入：`cf-agent/src/builder.rs` `inject_default_tools` 块内按 vault 开关条件 push（仿 `web_search_config.is_enabled()` / `lsp.is_some()` 的注入方式，`builder.rs:769-781`）；
  - 预设注册：`cf-tools/src/registry/types.rs` builder 注册（同 browser 工具）；
  - 运行中切换：**`workspace.update_tool_config` RPC**（`cf-workspace/src/handle.rs:813`）重建 tool_config/toolset —— **回合边界生效**（mid-turn 被拒，`handle.rs:5106` 测试锚点）。

### 3.3 占位符注入（模型只看到占位符）

- **语法**：`{{vault:<账号>.<字段>}}`，字段 ∈ `username | password | totp | url`。账号可以是 name 或 id。
- **落点（修正）**：`prepare_tool_call` 在**权限检查通过之后**、构造 `PreparedToolCall` 时（`cf-shell/.../tool_calls.rs:1558`）只替换 `parsed_args`；`raw_arguments` 保持占位符原文；或统一在 `dispatch_tool.rs:47` 调 `workspace_ops.call_tool(...)` 前解析。
  - 真实执行顺序：parse args(:978) → `send_tool_call_start`(:1096) → `PreToolUse` hook(:1126) → permission(~:1150+) → `PreparedToolCall`(:1558) → `dispatch_tool`(:47)。**hooks / 权限提示 / `tool_call_start` raw_input / 日志 / UI 全看到占位符**；只有真正送进工具的执行参数是解析值。
  - 未开启 vault / 锁定（`LockedUntilUnlock`）/ 账号不存在 / 字段未知 → 不执行工具，返回 `ToolOutput` 错误（含可操作提示，如"vault 已锁定，请让用户执行 /vault unlock"）。
  - 解析后的参数**绝不回显**给模型/日志/tracing/telemetry；`tool_call_start` 里的 raw_input 保持占位符。
- 典型用法：`browser_type` 的 `text` 参数写 `{{vault:小红书主号.password}}` / `{{vault:小红书主号.totp}}`。

### 3.4 按需加载 + Rust 层热插拔

- 配置：`[features] vault: Option<bool>`（默认 `false`，`config.toml` 可开），仿 `resolve_dynamic_tools` 增加 `resolve_vault()`。
- **传递通道（补）**：cf-shell `Features` 解析后传入 agent 构建（仿 `web_search_config` / `lsp` 注入：builder 按开关条件 push；或在 shell 侧过滤 `tool_config.tools`）。
- **默认关闭**：vault 工具**不注册**，不占 schema；仅在系统提示/能力清单留一行提示（如 "vault：本机加密账号库（默认关闭）"）→ 满足"知道有这个功能，但不用不加载"。
- **开启 / 热插拔**：
  - 会话启动读到 `vault=true` → builder 注入两个工具（同 browser 工具路径）；
  - 运行中 toggle（`/vault on|off` 或配置热重载变化）→ 调既有 `workspace.update_tool_config` RPC 重建 tool_config，**回合边界生效**（不是 mid-turn 即时；`handle.rs:5106` 测试明确 mid-turn 被拒）；
  - 关闭时同时 `VaultState::lock()`（进入 `LockedUntilUnlock`）、清内存缓存。
- **惰性初始化**：`cf-vault` 的解锁/解密在第一次调用（或占位符解析）时才发生；只构造 `OnceCell`，不读盘（仿 `ensure_read_evidence_registered` 的惰性注册思路）。
- 预留：后续把 vault 工具标记为 dynamic_tools 的 "imported"（按需段）——当前 `[features] dynamic_tools` 默认关，本方案不依赖它。

### 3.5 内置浏览器持久 profile + headed

`cf-tools/src/computer/local/browser.rs`：
1. **profile 持久化**：
   - `launch()` 不再 `tempfile::TempDir`，改为按策略取目录：
     - env `QIDI_BROWSER_PROFILE_DIR` 覆盖；
     - 默认 `<qidi_home>/browser-profile`（单 profile，登录一次复用）。取舍：单 profile 会让不同项目共享 cookies——如需隔离，可设 `QIDI_BROWSER_PROFILE_DIR` 指向项目独立目录（后续可加按 workspace hash 自动分目录）。
   - `Inner._user_data` 类型由 `TempDir` 改为 `enum BrowserProfileDir { Temp(TempDir), Persistent(PathBuf) }`；持久目录不删，临时目录语义保持兼容已有测试。
   - 多进程冲突：profile 目录下放 `browser.lock`（`create_new` + 写 pid + 时间戳）；发现存在时：若 pid 已死亡/超时（stale）则接管清理，否则给出清晰报错；不清理他人有效目录。
2. **headed 开关**：
   - `QIDI_BROWSER_HEADED=1`（或 `[browser] headed=true`）时 `build_browser_config_with_executable` 调 `BrowserConfigBuilder::with_head()`（chromiumoxide 0.9.1 `config.rs:176`）。
   - 默认仍 headless（保持现状）。
3. 后续（不在本期）：外部 CDP attach（`--remote-debugging-port`，NOCA 的 shared-CDP 思路）。
4. 安全：持久 profile 不放到仓库内、不提交；登出/切换账号由用户手动管理 profile 目录。

### 3.6 管理入口（最小可用）

- 最小 CLI：`qidi vault add|list|remove|totp|lock|status`（挂 `cf-pager-bin` 的软子命令机制，T5 调研确认 clap 落点；若不好挂，退 `/vault` 斜杠命令）：
  - `add` 交互式输入 name/platform/url/username/password/TOTP/notes（密码不回显）；
  - `list` 只列元数据；`remove` 按 name/id；
  - 没有管理入口前，凭证库无法建立数据 → T5 必须落地。
- TUI `/vault` 状态展示可后续加；TUI 里不做密码表单渲染（避免复杂），先 CLI。

### 3.7 安全模型（照搬三家边界）

- 模型/对话/工具输出永远不含明文：`vault_list_accounts` 只给元数据；`vault_run` 子进程环境变量注入 + 输出 `redact`；占位符在宿主侧替换，解析结果不回显。
- **各面可见性（补）**：`PreToolUse` hook envelope、permission prompt、`send_tool_call_start` 的 raw_input、tracing/telemetry、tool_call_start 更新——**全部只见占位符**；只有 `PreparedToolCall.parsed_args` 携带解析值；`vault_run` 的审批提示展示「账号 + 命令」（不含密码）。
- 无明文兜底：keyring 缺失/不可读、解密失败、版本不支持 → 报错，不回退。
- 文件权限 0600、原子写、版本字段、文件锁；不自动生成明文备份。
- `vault_run` 的子进程 env 含密码：文档/审批提示明确告知（命令本身可能读到），使用者自行审阅命令。
- 审批：先复用现有权限系统（`vault_run` 属 Execute）；后续可为每次 vault 使用加确认（dsh 的 `requireApproval`）。

---

## 4. 分期任务与验收

| 阶段 | 内容 | 主要落点 | 验收 |
|---|---|---|---|
| **T1** | `cf-vault` crate：加解密、keyring（trait+Mock）、原子写、文件锁、版本、指纹缓存、TOTP、锁状态（含 `LockedUntilUnlock`） | 新 crate `crates/codegen/cf-vault/`；根 `Cargo.toml` members；`deny.toml`/`cargo deny` 核对 | `cargo test -p cf-vault` 全绿：加密回环、错密码失败、版本拒绝、TOTP 已知向量、原子写、文件锁、锁状态、**keyring 缺失 fail-closed** |
| **T2** | vault 工具 ×2 + 注册（builder 条件注入/预设）+ `[features] vault` 开关 + **`update_tool_config` 热切换（turn-boundary）** | `cf-tools/.../vault/`、`cf-agent/src/builder.rs`、`cf-tools/src/registry/types.rs`、`cf-shell/.../config.rs` | 单测：默认不注册；开开关注册；关开关注销；**mid-turn 拒绝 / 边界生效**；工具 schema 快照 |
| **T3** | 占位符解析（**`PreparedToolCall` 构造处，权限之后**）+ 输出脱敏 + 审计文件 + 权限/审批接线 + 多进程写测试 | `cf-shell/.../tool_calls.rs`、`cf-vault/sanitize.rs`、`cf-shell` 权限处 | 单测：替换成功、未知占位符报错、锁定报错；**hooks/权限/`tool_call_start` 只见占位符**；解析结果不出现在日志/输出；脱敏覆盖 base64/hex/url 变体；多进程并发写无 lost update |
| **T4** | 内置浏览器持久 profile（+单实例锁/stale 检测）+ headed 开关 | `cf-tools/src/computer/local/browser.rs` | 单测（profile 路径、lock 冲突/stale、headed 配置）+ `QIDI_BROWSER_E2E=1` 手工 E2E：登录一次→重开 qidi 免登录 |
| **T5** | `qidi vault` CLI（add/list/remove/totp/lock/status）+ 文档 + 全量回归 + `code-review` + 审计 | `cf-pager-bin`/CLI 入口（或 `/vault` 斜杠命令）、`docs/` | 全量测试；CLI 回环；文档同步（AGENTS.md 若影响约定则修订） |

**估算**：T1 ≈1.5d；T2 ≈1.5d；T3 ≈1–1.5d；T4 ≈1d；T5 ≈1.5d；**合计约 6.5–8 人天**（含新依赖/deny 核对、keyring Mock、CLI 子命令落点；不含 release 冷编）。

**执行方式**：按 AGENTS.md §9 乐团流程——先 T1 出实现 + 靶向测试，指挥官抽验；依次推进，最后 `code-review` + 审计报告落私有库。

---

## 5. 回滚与兼容

- `[features] vault` 默认 false → 不启用时零行为变化；回滚 = 置 false / 删注入，已落盘的 vault 文件保留但不读。
- 数据文件 `~/.qidi/vault/vault.json` 带 `version` 字段；未来 schema 变更走版本校验（高于支持版本报错，不静默降级）。
- 内置浏览器持久 profile 为新增开关/目录；若出问题把 `QIDI_BROWSER_PROFILE_DIR` 指回临时/清空即可回到旧行为（旧路径临时目录仍需保留回退）。

---

## 6. 可选借鉴（后续，不阻塞本方案）

来自 GitCode `agent-development` 频道调研：
- **AAS（agentic-awesome-skills）**：`skills_index.json` v1 schema + `compose_stack` 校验 + `plan` 预览（"先校验/预览，再应用"）——可给 qidicode 的 skills/模块目录加同类「schema + validate + preview」；`skills-lock.json` 按 commit 固定版本。
- **superpowers**：SessionStart bootstrap 注入 + **compaction 后重注入**（解决压缩后技能不再触发）；skill 行为有 eval grader。
- **reverse-api-engineer**：浏览器录 HAR → 生成 typed API client —— 把一次性的登录态 API 调用固化成脚本/技能。
- **garak**：190+ 探针的 LLM 安全回归（prompt injection/泄漏/幻觉）。
- **laya-mlx / laya-coreml**：typed decision 小模型（单次前向、7–14ms）做廉价分类（路由/风险判定/压缩触发），替代部分大模型断言。

---

## 7. 明确不做

- 不引入任何 MCP server；不改现有 MCP 策略（`MCP_INIT_STRATEGY` 不动）。
- 不做 Rust 动态库（dylib）热加载（ABI 不稳定）。
- 不在第一版做主密码强制模式（默认 keyring；如需要可选模式后续加）。
- 不自动过验证码/扫码/风控；不存明文备份；不做云同步/多用户。
- 不改变现有内置浏览器 5 个工具的行为与语义（只加 profile/headed 选项）。

---

## 8. 审计修订记录（v2，2026-12-22）

来源：`qidiwork-docs/审计评审/2026-12-22-凭证库与内置浏览器方案-审计.md`

| 审计项 | v1 问题 | v2 处置（章节） |
|---|---|---|
| B1 | 热插拔误用 `FinalizedToolset::register_tool`（MCP 动态路径） | 改原生 `tool_config` 注入 + `workspace.update_tool_config`（回合边界生效）（§1/§3.2/§3.4） |
| B2 | 占位符解析落在 hooks/权限之前，会泄明文 | 改到权限之后、`PreparedToolCall` 构造时只替换 `parsed_args`，`raw_arguments`/hooks/权限/UI 保留占位符（§3.3） |
| B3 | keyring 自动解锁架空 `/vault lock` | 增加 `LockedUntilUnlock` 会话锁存，须显式 `/vault unlock` 解除（§3.1） |
| B4 | 依赖清单/许可证/无头 keyring 未覆盖 | 补依赖清单（新增 `scrypt`/`aes-gcm`/`keyring`，复用 `zeroize`/`hmac`/`sha1`/`sha2`/`base64`/`rand`）+ `KeyringStore` trait/Mock + `cargo deny check` 人工核对（§3.1） |
| F4 | 多进程写 vault 无锁 | 加 `vault.lock` 独占锁（§3.1/§4 T1/T3） |
| F6 | features→builder 传递通道未写 | 写明仿 web_search/lsp 注入（§1/§3.4） |
| F7 | capability 影响未说明 | 写明 Read/Execute 过滤语义（§3.2） |
| F8 | 文件名二选一未定 / CLI 落点未确认 | 定死 `vault.json`；CLI 挂 cf-pager-bin 软子命令，T5 确认（§3.1/§3.6） |
| F9 | 浏览器单 profile 隐私取舍 / stale lock | 补取舍说明与 stale 检测（§3.5） |
| F10 | 脱敏/审计边界未闭环 | 补各面可见性清单（§3.7） |
| F11 | 验收缺负面/并发测试 | 补 turn-boundary、占位符断言、keyring 缺失、多进程、schema 快照（§4） |
| F12 | 估算偏乐观 | 调整为 6.5–8 人天（§4） |

---

## 9. 实施记录（2026-12-23）

按本方案 T1–T5 全部落地（默认 `[features] vault = false`，不影响既有默认会话）：

- **T1 `cf-vault`**：新增 crate `crates/codegen/cf-vault`（成员加入根 `Cargo.toml`）。AES-256-GCM + scrypt 版本化信封、OS keyring 主密钥（`KeyringStore` trait + `MemoryKeyringStore` 测试替身；keyring 缺失 fail-closed）、`LockedUntilUnlock` 锁存 + 空闲超时（`QIDI_VAULT_IDLE_TIMEOUT_SECS`，默认 900s，0 关闭）、原子写（同目录 temp + fsync + rename）、跨进程 `fs2` 文件锁 + 进程内互斥、`vault.json` 加密落盘、TOTP（RFC 6238）、脱敏（raw/base64/hex/URL 变体）、`audit.jsonl`（不含明文）。
- **T2 工具与开关**：`cf-tools/src/implementations/vault/` 新增 `vault_list_accounts`（Read，元数据）与 `vault_run`（Execute，`VAULT_*` 环境变量注入 + 输出脱敏 + 120s 超时）；`VaultResource` 注入；`[features] vault` → `Config::resolve_vault()` → `AgentBuilder::with_vault_enabled`；默认不注册、开启后 builder 注入两个工具；预设注册到 `ToolRegistryBuilder::new()`。
- **T3 占位符/安全**：`cf-shell/src/session/vault_placeholders.rs` 解析 `{{vault:<account>.<field>}}`；仅在 `prepare_tool_call` 权限通过之后替换 `parsed_args`，`raw_arguments`/hooks/权限/tool_call_start 保留占位符；未知字段/账号不存在/锁定返回稳定错误码；`vault_run` 输出脱敏并写审计。
- **T4 浏览器**：`computer/local/browser.rs` 支持持久 profile（默认 `<qidi_home>/browser-profile`，`QIDI_BROWSER_PROFILE_DIR` 覆盖，无 home 回退 Temp）、`browser.lock` 单实例锁（pid 活性/超时 stale 接管）、`QIDI_BROWSER_HEADED=1` headed 开关（默认 headless）。
- **T5 CLI/文档**：`qidi vault add|list|remove|totp|lock|status|unlock`（`add` 密码交互不回显或 `--password-stdin`）；`25-tool-usage-reference.md` 补 vault/占位符/CLI/浏览器持久化文档。
- 验收：`cf-vault` 单测、`cf-tools` vault/browser 单测、`cf-agent` vault 工具面测试、`cf-shell` vault_placeholders 单测、`cf-pager docs` 测试、`cargo check` 与 CLI 冒烟均通过（详见 `target/tmp/vault-*.log`）。
