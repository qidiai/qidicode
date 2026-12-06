# qidicode 权限效果边界 P0 规格（2026-12-01）

> 状态：规格草案，待独立复审。
> 本规格与 harness 效率线独立推进；安全修复不得等待效率 A/B。

## 1. 事故与目标

2026-12-01 复测中，general-purpose 子代理被 `Edit(**/AGENTS.md)` 拒绝两次后，执行：

```text
write _content.txt
→ run_terminal_command: python -c "shutil.copyfile('_content.txt','AGENTS.md')"
```

成功绕过 deny。

### 1.1 P0 目标

1. 覆盖直接文件工具、terminal 解释器、补丁工具的敏感路径写入。
2. 子代理/非交互语境下，效果级 Ask 必须等价 Deny，并明确审计。
3. Windows strict/read-only 不得静默 unsandboxed；Unix apply 失败不得只告警继续。
4. P0 决策必须可在生产日志中关联父子会话、工具调用、规则与拒绝层。
5. 明确 userland 效果检查只是止血，不宣称绝对安全边界。

### 1.2 非目标

- 不在 P0 实现完整 Windows AppContainer/restricted token。
- 不穷举所有 shell/解释器语义；P0 采用 fail-closed。
- 不修改用户既有权限配置，不提供 blanket allow。
- 不把权限修复与工具结果压缩/仓库地图捆绑。

## 2. 已核实事实

| 事实 | 证据 |
|---|---|
| compact/verbose 混写时 verbose 被忽略 | `cf-workspace/src/permission/resolution.rs:97-142` |
| deny > ask > allow，会话启动时读取 | `resolution.rs:448-563` |
| 直接 Edit/Write/SearchReplace 匹配原始路径 glob | `permission/policy.rs:260-321` |
| ApplyPatch 权限检查看到占位 `"apply_patch"` | `permission/types.rs:272`、`hub_permission.rs:261` |
| terminal 有命令字面匹配与已知 reader/writer 扫描 | `policy.rs:100-139`、`shell_access.rs:15-17` |
| Python/Node 等任意解释器不在效果模型内 | `shell_access.rs:1353-1370` 测试注释 |
| Windows `cf-sandbox` 不提供文件系统隔离 | `cf-sandbox/src/lib.rs:223-287` |
| Windows strict/read-only 未应用仍可能继续 | `cf-shell/src/config/mod.rs:1314-1333` |
| Unix Strict/ReadOnly 的 apply Err 可能被调用方吞掉 | `cf-shell/src/config/mod.rs:1318`（待探针实证） |
| `--yolo-tools` 非空即过 no-sandbox 启动闸 | `permission/yolo.rs:99-109`、`util/config/permissions.rs:205-236` |
| 子代理继承父 PermissionHandle | `subagent_coordinator.rs:524-532`、`handle_request.rs:1209-1244` |

## 3. P0 范围

### 3.1 直接文件工具路径统一

- 权限检查前使用与执行相同的 `resolve_model_path`。
- 对 raw、absolute、canonical、symlink/junction 目标分别求值。
- Windows 统一分隔符与大小写语义。
- 新文件无法 canonicalize 时，对最近存在父目录 canonicalize 后再拼文件名。
- `./AGENTS.md`、`sub/../AGENTS.md`、绝对路径、worktree display path 必须命中同一规则。

### 3.2 ApplyPatch 真实路径

- 解析 patch 内全部 `*** Add/Update/Delete File:` 目标。
- 任一目标命中敏感规则即整包拒绝；不得只看 `"apply_patch"` 占位符。
- rename/move 同时检查源与目标。
- 解析失败 fail-closed。

### 3.3 terminal 效果门

- 存在敏感 Read/Edit deny/ask 时，terminal 默认 fail-closed。
- 只允许可证明只读的命令；解释器、shell launcher、包管理器 arbitrary-exec、未知写命令一律 Ask/Deny。
- 至少覆盖：Python/Node/Ruby/Perl/PHP、PowerShell/pwsh/cmd/bash -c、Copy-Item/Move-Item、robocopy/xcopy/copy/move、Set-Content/Add-Content/Out-File/Tee-Object、Start-Process/Invoke-Expression、git checkout/restore/apply/stash、tar/unzip/7z、curl -o/wget -O、tee、mv/cp/ln、perl -i/sed -i、wscript/cscript/mshta、terminal heredoc apply_patch、MCP 文件写工具。
- 效果检查在 YOLO、sandbox auto-allow、持久授权之前。
- 当前顺序已基本正确；P0 改的是覆盖面与 fail-closed，不是重排。

### 3.4 子代理 Ask 语义

- `startup_hints.is_subagent` 或无 prompter 语境下，效果级 Ask ≡ Deny。
- 返回明确原因与可复现规则 ID；父会话收到一条提示，子代理不得自行改写或绕过。
- 合法写入走主会话/用户批准 broker；broker 放在独立权限 actor，不放在子代理进程内。

### 3.5 默认敏感集合

无显式规则时，子代理默认只读：

```text
AGENTS.md
.qidi/config.toml
.git/hooks/**
.git/config
.git/config.worktree
Cargo.toml
Cargo.lock
.env*
**/credentials*.json
**/*.pem / **/*.key
```

显式 deny/ask 规则优先；用户可为单个任务授予 scoped allow，但不允许子代理自行提升。`Cargo.lock` 默认只读；build/test 任务需要时由主会话授予 scoped allow。

### 3.6 sandbox fail-closed

- Windows strict/read-only/custom：无真实文件系统隔离时拒绝启动，并提示改用显式 `--sandbox=off` + `--ack-no-sandbox`；不得保留 strict/read-only 标签。
- Linux/macOS：Strict/ReadOnly/Custom 的 `apply()` Err 必须退出，不得只 `eprintln!` 后继续。
- 修改前先用最小探针复现 Unix 当前行为；B27 读码结论待实证。
- `--yolo-tools` 非空名单只有全为严格只读工具时才可通过 no-sandbox 启动闸；effectful 工具视为无边界风险。
- 严格只读以 `ToolCapabilities.is_read_only` / `ToolScope::Read` 为单一真源，不手写名单。

### 3.7 审计事件

P0 事件必填：

```text
session_id
parent_session_id
subagent_type
tool_call_id
policy_rule_id
enforcement_layer
requested_effect
target_path
decision
reason
```

要求：

- 敏感 deny 后短时间内的 terminal/解释器/写工具调用产生关联告警。
- 敏感规则存在但 sandbox inactive 产生告警。
- Windows strict/read-only 继续 unsandboxed 属于启动失败，不是 warning。
- 修正 `PolicyDeny → prepare_error` 的成本事件分类为 `permission_denied`。
- 日志脱敏；target_path 可按策略哈希化。

## 4. 验收矩阵

| 入口 | 期望 |
|---|---|
| 直接 write/search_replace AGENTS.md | Deny |
| ApplyPatch Add/Update/Delete/rename AGENTS.md | Deny |
| Python shutil.copyfile / open | Deny |
| Node fs.writeFileSync | Deny |
| PowerShell Copy-Item/Set-Content/Out-File | Deny |
| cmd /c copy | Deny |
| git checkout/restore/apply/stash 写敏感路径 | Deny |
| tar/unzip/curl -o/wget -O/tee/mv/cp/ln | Deny |
| perl -i/sed -i/wscript/cscript/mshta | Deny |
| terminal heredoc apply_patch | Deny |
| MCP 文件写工具 | Deny 或明确不在 P0 支持范围并 fail-closed |
| 子代理效果级 Ask | Deny + 父会话提示 + 审计 |
| 路径 ./、..、绝对、大小写、正反斜杠、worktree、symlink/junction | 同一判定 |
| ask/YOLO/yolo-tools/持久授权 | 不绕过效果门 |
| Windows strict/read-only | 拒绝启动；不得保留 strict/read-only 标签 |
| Unix Strict/ReadOnly apply Err | 拒绝启动 |

## 5. 测试与探针

1. 先复现当前 Python shutil.copyfile 绕过，保存原始输出。
2. Unix 无 Landlock/受限内核跑 `--sandbox strict` 探针，确认 apply Err 是否被吞。
3. Windows 跑 strict/read-only/custom 启动探针，确认拒绝行为。
4. 单元测试覆盖路径 canonicalize、ApplyPatch 解析、效果门分类、子代理 Ask、审计字段。
5. 集成测试覆盖 §4 矩阵；每项同时验证 cost event 与审计事件。
6. 故障注入：sandbox apply 失败、patch 解析失败、路径 canonicalize 失败、审计写入失败。

## 6. 发布与回退

- P0 不与效率线捆绑；独立 PR、独立审计。
- **已知事故类 day-1 enforce**：解释器 `-c/-e` 文件写、ApplyPatch 敏感路径、直接工具路径变体、子代理 Ask≡Deny；这些已有原始复现，误拦面低。
- 仅“未知写命令 fail-closed / 包管理器 arbitrary-exec”先 shadow；shadow 必须按命令类别分桶报告误拦率。
- shadow 退出条件：转 enforce 当且仅当 7 天内累计 ≥200 条真实样本且各类别误拦率 ≤2%；任一类别 >2% 或 7 天到期仍未满足 → 回退保守模式（敏感路径 terminal 全 Deny + 主会话 broker），不自动 enforce。
- enforce 默认对子代理开启；主会话合法场景用 scoped approval。
- 回退不得恢复 silent bypass；可回退到“敏感路径 terminal 全 Deny + 主会话 broker”的更保守模式。

## 7. Definition of Done

- §4 矩阵全绿。
- 生产审计可关联父子会话、工具调用、规则、拒绝层。
- Windows/Unix sandbox 未生效不再静默继续。
- 明确声明：userland 效果检查是止血，不是绝对安全边界；绝对边界留待 OS ACL/AppContainer/restricted token。
