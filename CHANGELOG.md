# Changelog

All notable changes to QIDI Code will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.1] - 2026-12-18

### Added
- `qidi doctor` 脱敏诊断命令（支持 `--json` / `--offline` / `--check-network`）
- 首次启动两步向导、`qidi telemetry status|on|off`、9 篇用户上手文档与 GitHub Issue Forms
- 手机远程能力：自动批准开关、旧会话预览与删除、切窗口保活、AI 形象 P1、语音与附件上限对齐
- 发布流水线纳入 linux-aarch64 资产；CI 增加 fmt/clippy/deny 棘轮与 macOS 定向测试

### Fixed
- 手机 WebSocket 扩展方法补齐 ACP `_x.ai/*` 前缀，修复会话列表、删除与自动批准通知
- 手机会话删除二次确认菜单点击不再被全局点击监听器提前关闭
- 修复 leader/测试、bwrap 断言、浏览器单测与部署脚本路径回归

## [Unreleased]

### Changed
- Headless (`qidi -p`) 默认改用 MCP 延迟初始化：未用到 `search_tool` / `use_tool` / MCP 工具时不启动已配置的 MCP 服务（可用 `MCP_INIT_STRATEGY=lazy|progressive|blocking` 覆盖）

### Added
- headless 新增 `--timeout <SECS>` 总超时（默认 1800 秒，0 关闭），超时后中止后台任务/子代理并输出错误 JSON

## [0.2.2] - 2026-12-20

### Fixed
- 首启向导状态改存 `~/.qidi/onboarding_state`，修复 `~/.qidi/state` 为目录时标记写入失败导致每次启动重复向导
- 同步 `cf-version` crate 版本（此前停在 `0.2.0-dev`），修复更新器把 0.2.1 当前版本识别为 `0.2.0-dev`、每次启动都提示更新并重复下载同一版本的问题；发布流水线校验 `cf-version` 版本并注入 `QIDI_VERSION`

### Changed
- `/model` 恢复旧版按渠道商折叠行为：分组内模型只在折叠行展开后显示，不再在“按模型”区域平铺

### Added
- 新增 `/update` 斜杠命令（等同 Ctrl+U 应用已检测到的更新并重启），启动升级提示也接受 `/update`

### Fixed
- `install-enterprise.sh` 的 `/deployment/config` JSON 字段解析改用 awk 并正确还原转义字符，修复 `managed_config.toml` / `requirements.toml` 未写入的问题

### Added
- Built-in browser tool family (`browser_navigate` / `browser_snapshot` / `browser_click` / `browser_type` / `browser_read`) over a lazily-launched headless Edge/Chrome/Chromium backend (chromiumoxide, CDP). `browser_snapshot` lists interactive elements as numbered refs; `browser_click`/`browser_type` accept refs or CSS selectors; non-ASCII text is inserted via `insertText` (native key events cannot type CJK)

### Security
- Browser permission semantics (fail-closed): `browser_click`/`browser_type` map to a new `AccessKind::BrowserAct` and prompt under the default ask policy (same gravity as shell execution); `browser_navigate` rides the `web_fetch` domain gate and only accepts http/https (no `file:`/`data:` origins through the tool surface)

### Changed
- System prompt identity changed from "Grok released by xAI" to "QIDI Code"
- TUI menu items and status bar localized to bilingual (Chinese + English)
- Provider switched to intern-s1 (InternLM/书生大模型) via OpenAI-compatible API

### Security
- Four rounds of security audit completed (62 findings total: 15 Critical, 15 High, 30 Medium, 5 Low)
- 44 findings fixed across security dimensions including:
  - Ed25519 signing fail-closed
  - Credential Debug redact + zeroize
  - Path boundary checks (LocalFs)
  - Session files 0o600/0o700 permissions
  - Plugin git clone https-only + --no-hooks
  - Bash deny-list (sudo/dd/mkfs/curl|sh)
  - Subagent max_concurrent=10 enforcement
  - MCP bridge input_schema validation
  - Circuit breaker registry key length limits
  - Crash file O_NOFOLLOW + 0o600
  - Clone URL validation (bypass fix)
  - Subagent concurrent limit wired into handle_subagent_request
  - Plan mode tool namespace prefix fix

### Fixed
- Subagent spawn failed in <1s for every agent type ("enabled_background=true requires get_task_output and kill_task"): at `MAX_SUBAGENT_DEPTH` the task tool was stripped and `prune_orphaned_background_task_tools` misclassified the background-capable bash tool by its stale legacy id (`cf_tools::run_terminal_cmd` vs the real `QidiBuild:run_terminal_cmd`), so the lifecycle companions were wrongly pruned while bash remained; the matcher now keys on the short tool name (QidiBuild/QidiBuildConcise/legacy cf_tools:: + OpenCode:bash)
- Compilation warnings: unreachable pattern, hidden lifetime, unused import, dead code
- Ensure plan mode tools uses correct namespace prefix
- TOML model ID with dots parsed as nested table (config.toml)

### Added
- GitHub Actions CI/CD workflow (ci.yml)
- This CHANGELOG.md

### Known Issues
- 18 remaining Medium/Low security findings (rate limiting, static encryption, HMAC, MCP tool override, hooks trust model, LLM truncation)
- Fork residue: ~269 files still contain `grok_build`/`GrokBuild` references
- ~29K unwrap/expect calls (majority in test code)
- 178 files contain unsafe code (mostly FFI and platform-specific)
- 217 TODO/FIXME markers
- No real test coverage measurement (tarpaulin/llvm-cov not yet run)

## [0.1.220-alpha.4] - 2026-07-22

### Initial Fork
- Forked from grok-build as QIDI Code
- Renamed workspace crates from `xai-grok-*` to `cf-*`
- Native Windows support (no WSL required)
- 72 crates, ~2,140 source files
- Supports OpenAI/Anthropic/xAI providers via chat completions API
- ratatui-based TUI with 32MB stack thread for Windows debug builds
- Config directory: `~/.qidi/`
