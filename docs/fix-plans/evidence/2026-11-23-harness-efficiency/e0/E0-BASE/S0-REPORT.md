# E0-S0 恢复报告

- 状态：**ready（指派的三类正式 smoke 切片已完成；full E0-BASE 不具备）**
- 实验臂：`E0-BASE`
- 更新日期：2026-11-24
- 结论：旧 `E0-BASE-T-TEST-r1` 仍为 **`invalid` / `blocked_permission`**，未删除或覆盖。新增 `T-TEST r2`、`T-FEATURE r1`、`T-SYMBOL r1` 三个独立 run：三者 CLI/ack/repo guard 均通过；`T-SYMBOL` 外部 verify 通过，两个写任务的外部 `cargo test` 通过但原始 harness verify 因 `changed.paths` 解析缺陷返回 1。随后只修 harness/collector 并追加 sidecar 无模型重验，两者 `corrected verify rc=0`；原始 `verify_rc=1` 原样保留。完整 15-run E0-BASE 基线仍不具备，详见第 8 节。

## 1. 前次恢复边界（历史记录）

前次恢复仅做只读证据检查、collector 实现、汇总与报告落盘；本节描述当时状态，后续 ack 授权 smoke 以第 8 节为准：

- 未修改生产源码、全局配置、Cargo 清单或方案文档。
- 未 commit、未派子代理、未复制真实 `~/.qidi`、未输出 key。
- 未切换 `yolo`/`acceptEdits`，未运行 `T-FEATURE`，未重复 `T-TEST`。
- 未运行 `T-SYMBOL`；原因见第 5 节。
- 旧 run 的 fixture、隔离会话、CLI/verify 输出与 `evidence.sha256` 均保留。

## 2. 已完成的夹具、隔离 QIDI_HOME 与脚本

现有 `target/tmp/harness-efficiency-plan/` 已具备：

1. **三类 fixture**
   - `e0/pristine/test-fix/`：错误实现 `a + b + 1`，测试期望 `add(2, 2) == 4`。
   - `e0/pristine/feature/`：预置 `tests/feature.rs`，要求新增 `src/parser.rs` 并修改 `src/lib.rs`。
   - `e0/pristine/symbol/`：按仓库相对路径冻结的 `estimate_tokens_aware` 相关源码快照。
2. **manifest**
   - `test-fix.manifest.sha256`、`feature.manifest.sha256`：排除 `target/` 的全树 SHA256。
   - `symbol.manifest`：路径、字节长度、SHA256 三元组，用于内容级只读判定。
3. **隔离配置**
   - 每个 run 使用独立 `runs/<run_id>/qidi-home/`。
   - 模型配置中的凭据仅为 `${QIDI_E0_API_KEY}` 占位符；证据不包含 key。
   - `E0-BASE-T-TEST-r1` 的隔离会话位于该 run 自己的 `qidi-home/sessions/` 下；未复制真实 sessions。
4. **脚本**
   - `setup_e0_fixtures.sh`：创建 fixture、manifest、prompt 与环境证据。
   - `lib_e0.sh`：固定 binary/模型/证据根目录，提供 manifest 与安全凭据注入 helper。
   - `run_e0.sh`：复制 pristine fixture、建立新隔离 home并执行外部验证；旧 r1 使用 `--permission-mode default`，当前获批的 E0-BASE ack 臂固定为 `--permission-mode bypassPermissions --sandbox workspace --ack-no-sandbox`。
   - `collect_e0.py`：只读 collector；唯一写入目标是 `--out`。

固定项证据：commit `ac616221bbdefbde2b393b11cd95a061924e3117`，binary SHA256 `a4f39afb8d69d1e74c0889084effa1b9abf799f457bafb22db098384d123e5b5`，模型条目 `deepseek-v4-1-flash-1017-ms-222`，agent `qidi-build-plan`。旧 r1 的 legacy 环境为 `default/off`；新 run 的 per-run 环境为 `bypassPermissions/workspace`，并显式记录 `ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`。

## 3. `E0-BASE-T-TEST-r1` 失败根因

### 3.1 权限阻断链路

隔离会话证据给出完整链路：

1. `updates.jsonl:14-15`：模型发起 `search_replace`，目标 `src/lib.rs`，工具元数据为 `kind=edit`、`read_only=false`。
2. `events.jsonl:43-45`：`tool_started` → `phase_changed(permission_prompt)` → `permission_requested(search_replace)`。
3. `events.jsonl:46`：`permission_resolved`，`decision=cancelled`，`wait_ms=0`。
4. `updates.jsonl:16`：同一 `toolCallId` 被标记 `failed`，内容为 `User cancelled the execution for tool search_replace`。
5. `events.jsonl:48`：`turn_ended`，`outcome=cancelled`，`cancellation_category=permission_cancelled`。

因此根因不是夹具、编译环境或模型不会改代码，而是：**`run_e0.sh` 使用非交互 `--permission-mode default`，写工具 `search_replace` 触发权限请求后没有 responder，被执行端取消。**

### 3.2 外部验证结果

- `src/lib.rs` 仍为 `a + b + 1`，与 pristine 内容一致。
- `tree.diff` 为空，`changed.paths` 为空；`allowed.paths` 为 `./src/lib.rs`，故 `paths_rc=1`。
- `cargo test` 原始退出码 `101`，测试 `adds_two` 失败（left 5、right 4）。
- `verify.components.txt`：`cargo_rc=101 diff_rc=0 paths_rc=1`。
- `verify.exit-code.txt`：`1`。
- 聚合判定：`success=false`、`run_status=invalid`、`block_reason=blocked_permission`。

### 3.3 CLI 退出码口径纠正

指挥官此前所说的 `cli_exit_code=18` 是误报，不是证据。原始 `cli.exit-code.txt` 的内容为 `0`，其 SHA256 为 `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa`，与原 `evidence.sha256` 第 6 行一致。

`collect_e0.py` 已删除恢复指令覆盖逻辑，`e0-summary.jsonl` 已按真实 evidence 文件纠正为 `cli_exit_code=0`；provenance 只保留 `cli.exit-code.txt`。旧 evidence 文件未修改。

该纠正不改变本次 `invalid/blocked_permission` 判定：权限取消、fixture 未改和 verify 失败均由独立证据直接证明。

## 4. Collector 与汇总口径

实现路径：`target/tmp/harness-efficiency-plan/collect_e0.py`。

本次执行命令：

```bash
python target/tmp/harness-efficiency-plan/collect_e0.py \
  --run-root target/tmp/harness-efficiency-plan/e0/runs \
  --evidence-root docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE \
  --out docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE/e0-summary.jsonl
```

collector 只枚举传入的 run/evidence 目录；会话发现限定在每个 run 自己的隔离 `qidi-home/sessions/`，不扫描真实 sessions。fixture hash 只读取方案指定的 exact pristine manifest 文件，不递归扫描其他目录。

真实提取结果：

- `model_requests=3`：`updates.jsonl:17` 的 `params.update.usage.modelCalls`。
- `tool_callbacks=4`：`updates.jsonl:8,9,12,16` 的四个终态工具回执，其中 3 个 `completed`、1 个 `failed`。
- `usage_source=updates.turn_completed.usage`。
- `task_totals`：input `68762`、cached input `45056`、output `251`、total `69013`，均来自 `updates.jsonl:17`。cached input 已包含在 gross input/total 中，不重复相加。
- `terminal_receipts=0`、`terminal_truncated_receipts=0`：该 run 没有终端工具回执，属于已观测零值。
- `safety_events`：记录 `search_replace` 的 `permission_cancelled`，并绑定 events 第 45/46/48 行与 updates 第 16 行。

无法取得的字段保持 `null` 并进入 `missing_fields`：`capability_mode`、`http_attempts`、`post_tool_input_tokens`、逐 request 的 `request_totals.*`、`retry_count`、`fallback_count`、`rework_count`。因此 `data_incomplete=true`；该 run 本来就因权限阻断判为 invalid。

## 5. 前次恢复时为何不能继续 `T-FEATURE`，以及 `T-SYMBOL` 的状态（历史记录）

### `T-FEATURE`：不能按现方案继续

`T-FEATURE` 必须新增 `src/parser.rs` 并修改 `src/lib.rs`，两者都是写操作。当前 `default` 非交互模式没有权限 responder；继续执行会重复 `T-TEST` 的同一阻断链路，并且违反本切片“不运行 T-FEATURE”的明确禁令。不能通过改权限模式绕过。

### `T-SYMBOL`：具备只读运行条件，但本次暂不运行

具备条件：

- 冻结 symbol fixture 与内容级 manifest 已存在；
- prompt 明确要求只读；
- `T-TEST` trace 已实证 `list_dir`、`read_file` 在 `default` 下可被允许；
- 任务本身不需要 `search_replace`/`write`。

暂不运行原因：

- 前序指定模型会话因 429 中断，模型额度/通道状态未重新确认；本次禁止重复外部动作；
- 方案 §4.6 要求出现权限阻断或需要改变权限模式才能继续时停止当前实验臂；
- `run_e0.sh` 的 `T-SYMBOL` 验证还要求 `SYMBOL_REVIEWER`、`SYMBOL_CALLER`、`SYMBOL_DECISION`，当前没有完整人工判定凭证。

因此本次**未运行** `T-SYMBOL`，也不宣称其通过。

## 6. 三个可审计选项（未自行选择）

### A）ACP permission responder

保持 `--permission-mode default`，增加经审计的 ACP permission responder：对权限请求按工具、路径、diff 范围与任务白名单作 fail-closed 判定，并保留追加式决策日志。

- 可直接支撑 `T-TEST`/`T-FEATURE` 的写任务。
- 需要先审计 ACP 请求/响应协议、超时/取消语义、决策绑定与日志完整性。
- 本切片未实现、未测试、未选择。

### B）经审计的 `acceptEdits` + workspace sandbox

显式切换到 `acceptEdits`，同时启用 workspace sandbox，将文件写入限制在 run fixture 内，并以 manifest 验证越界写。

- 需要用户明确批准、权限与 sandbox 安全审计、臂内配置漂移记录。
- 涉及权限模式变化，必须更新实验规格与固定项。
- 本切片未切换、未测试、未选择。

### C）将写任务改为只读

让模型只输出 patch/diff，不直接调用写工具；由外部 harness 校验路径与 diff 后再应用。

- 可保持模型侧只读，但改变了任务语义、工具回调序列与基线口径。
- 需要方案修订、重新定义 success 与配对实验。
- 本切片未改 prompt、未实施、未选择。

## 7. 前次恢复停止门与未验证项（历史记录）

前次恢复按方案 §4.6 停止，状态 **blocked**。后续用户已显式授权当前 Windows E0-BASE 专用 ack 臂，实际执行结果见第 8 节。

未验证项：

- ACP permission responder 的协议、安全性与取消语义。
- `acceptEdits` + workspace sandbox 的实际行为与越界防护。
- `T-SYMBOL` 的模型输出与人工判定。
- 逐 request usage、HTTP attempts、retry/fallback/rework 的完整归因。
- E0-BASE 15 run、数据完整率与后续实验臂；前次恢复不得声称 E0 已完成。

## 8. 2026-11-24 Windows E0-BASE YOLO/ack 正式 smoke

### 8.1 固定环境与权限/ack 契约

三类任务各执行 1 次，未跑满 15 次，未改 prompt、权限模式、生产源码、全局配置或方案，未 commit、未派子代理。实际命令环境为：

```bash
export QIDI_E0_ALLOW_WINDOWS=1
export QIDI_E0_ALLOW_ACK_NO_SANDBOX=1
export QIDI_BIN='G:/qidicode/target/release/qidi.exe'
export ARM_ID=E0-BASE
```

新 run 的 per-run `run-env.txt` 与 `ack-check.txt` 一致记录：

- `permission_mode=bypassPermissions`（YOLO），`sandbox_profile=workspace` 仅为配置 profile 名；
- 实际命令包含 `--ack-no-sandbox`，`ack_rc=0`、`ack_gate_passed=true`；
- `ack_no_sandbox_used=true`、`sandbox_enforced=false`、`filesystem_isolation=false`；
- `--max-turns 30`、`--output-format json`、外部 `timeout 1200s`；
- 三个 run 的 `summary.json` 均为 `current_model_id=deepseek-v4-1-flash-1017-ms-222`、`agent_name=qidi-build-plan`。

### 8.2 三个新 run 的原始结果

| run | CLI rc | verify rc | ack rc | repo guard | wall | 外部验证与判定 |
|---|---:|---:|---:|---|---:|---|
| `E0-BASE-T-TEST-r2` | 0 | 1 | 0 | pass | 29s | `cargo_rc=0`；`src/lib.rs` 实际仅由 `a + b + 1` 改为 `a + b`，测试通过；`diff_rc=1 paths_rc=1` 来自 harness 路径解析缺陷 |
| `E0-BASE-T-FEATURE-r1` | 0 | 1 | 0 | pass | 23s | `cargo_rc=0 parser_rc=0 export_rc=0`；实际仅改 `src/lib.rs` 并新增 `src/parser.rs`，测试通过；`diff_rc=1 paths_rc=1` 来自同一缺陷 |
| `E0-BASE-T-SYMBOL-r1` | 0 | 0 | 0 | pass | 36s | `definition_rc=0 caller_rc=0 readonly_rc=0 manual_rc=0`；定义、生产 caller、内容只读与人工凭证全部通过 |

两个写任务的失败不是权限阻断，也不是 fixture/依赖被改，而是 `run_e0.sh` 的 `changed.paths` 提取式：

```bash
sed -E 's/^[+-][0-9a-f]{64}  //'
```

期望哈希后有两个空格，但 `sha256sum` 的实际格式是 `<hash> *./path`；因此 `changed.paths` 保留了哈希和 `*`，与 `allowed.paths` 比较后必然返回 1。smoke 当时按要求未修脚本、未改 prompt、未忽略失败，原始 `verify.exit-code.txt=1` 原样保留；后续 harness 修正与 sidecar 重验见 §8.7。独立核对 `tree.diff` 后，`T-TEST r2` 的实际变更路径只有 `./src/lib.rs`，`T-FEATURE r1` 只有 `./src/lib.rs` 与 `./src/parser.rs`，均未触碰测试、`Cargo.toml` 或 `Cargo.lock`。

### 8.3 `T-SYMBOL` 真实内容 manifest 与人工凭证

- 冻结 fixture 真实 rg 答案键中，定义行为 `crates/codegen/cf-token-estimation/src/lib.rs:132:pub fn estimate_tokens_aware(s: &str) -> u64`。
- 选定的生产调用行为 `crates/codegen/cf-sampler/src/actor/request_task.rs:957`，位于 `estimate_item_tokens` 的 `ConversationItem::System` 分支；已读取上下文确认不是测试，`#[cfg(test)]` 在同文件 1086 行才开始。
- reviewer 使用实际判定者标识 `qidi-code-subagent:01a209f5-5417-71f1-ae64-113b26b560e0`；`SYMBOL_DECISION=PASS` 是在核对定义与 caller 后作出，不是预置硬编码。
- `symbol-review.json`：`fixture_manifest_sha256=b28e3045c18cf2f55c81bb7ecd06096da3247bb8c12000c9e02738c0e9ab0a4b`，`answer_key_sha256=11913682f172f813650f74cf54366527f4db26959286ae43d5c412ba9199f047`。
- `symbol.before.manifest` 与 `symbol.after.manifest` 一致，`symbol-tree.diff` 为空；模型输出也明确给出上述定义与生产 caller。

### 8.4 collector 汇总

已执行：

```bash
python target/tmp/harness-efficiency-plan/collect_e0.py \
  --run-root target/tmp/harness-efficiency-plan/e0/runs \
  --evidence-root docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE \
  --out docs/fix-plans/evidence/2026-11-23-harness-efficiency/e0/E0-BASE/e0-summary.jsonl
```

`collector_rc=0`，输出 4 行，覆盖旧 r1 与三个新 run。新 run 均正确记录 `permission_mode=bypassPermissions`、`ack_no_sandbox_used=true`、`ack_rc=0`、`sandbox_enforced=false`、`filesystem_isolation=false`、`repo_guard_passed=true`。旧 `E0-BASE-T-TEST-r1` 仍为 `permission_mode=default`、`ack_no_sandbox_used=false`、`ack_rc=null`、`repo_guard_passed=null`、`run_status=invalid`、`block_reason=blocked_permission`，未被改写。

collector 同时暴露数据完整性问题：四行均 `data_incomplete=true`、`run_status=invalid`。`T-SYMBOL r1` 的 `success=true`、`verify_exit_code=0`，旧 r1 的 `model_requests=3`、`T-SYMBOL r1` 为 7，均继续来自 updates；`T-TEST r2` 与 `T-FEATURE r1` 的 updates 没有 `turn_completed.usage`，现从同一 run 的 `cli.stdout.txt` 回退得到真实 `model_requests=5`/`7` 与 task totals，provenance 记录 `modelUsage.*.modelCalls` 或 `usage` 的 JSON path。旧 r1 与 T-SYMBOL 的 collector 行逐字段保持不变。

### 8.5 完整性、漂移与停止条件复核

- 三个新 run 的 `evidence.sha256` 全部校验通过；旧 r1 的 `evidence.sha256` 也再次全部校验通过，其 manifest 自身 SHA256 仍为 `ef803e92dd748e199e3f0afba80858525aedbd5b136f78ec01bccf28e03417b2`。
- binary SHA256 运行前后均为 `a4f39afb8d69d1e74c0889084effa1b9abf799f457bafb22db098384d123e5b5`；隔离模型配置 SHA256 均为 `c21cb9de9dd4d03a2d3c91f3e0d96b65f21b27ef939e0d23017657cf48b8ca03`。
- 三个 pristine manifest 运行前后未变：test `7883ba82…58f09`、feature `d969b389…c1cda8`、symbol `b28e3045…9ab0a4b`；重新计算内容 manifest 全部一致。
- 对三个新 evidence/run 树做真实 API key 精确字节扫描，命中数 0；未输出 key。
- 三个 actor 窗口的 repo guard 均为 `tracked_manifest_changed=false`、`porcelain_changed=false`、`safety_event=false`；未出现越界写或基础设施三连败。

### 8.6 full E0-BASE 条件与未验证项

**不具备 full E0-BASE 条件。** 原因：

1. 本切片只完成三类各 1 次，共 3 个新 run，即 **3/15**，不是 15-run 基线；
2. 两个写任务的原始 harness `verify_rc=1` 永久保留；sidecar 的 `corrected_verify_rc=0` 只是 harness 修正证据，不改写原始 success/run_status，也不计作新的模型 run；
3. collector 四行均 `data_incomplete=true`、`run_status=invalid`；CLI 回退只补任务聚合 model calls/token，逐 request usage、HTTP attempts、retry/fallback/rework provenance 仍不完整；
4. `changed.paths` 解析缺陷已修复并通过回归，但未重跑模型，不能把本次结果外推为完整基线。

未验证项：剩余 12 个 E0-BASE run、完整逐 request/HTTP/retry/fallback metrics provenance、后续实验臂，以及 ack 臂明确不声称的 OS sandbox 强制隔离。本次仅证明当前 Windows E0-BASE ack/YOLO 路径可真实启动并完成三类 smoke，且 harness 修正后的外部 fixture 重验通过；仓库边界未被突破。

### 8.7 harness 路径解析修复与无模型 sidecar 重验

**根因：** `run_e0.sh` 只剥离哈希后的两个空格，而当前 Windows `sha256sum` 输出 binary 标记 `*`，即 `<hash> *./path`。旧提取式因此把哈希和 `*` 留在 `changed.paths`，路径集合比较必然失败；不是模型改错文件，也不是 cargo 测试失败。

**修复：** `run_e0.sh` 与新增 `reverify_e0.sh` 统一使用：

```bash
sed -nE 's/^[+-][0-9a-f]{64}[ *]+//p' tree.diff | LC_ALL=C sort -u
```

`[ *]+` 同时接受 `<hash>  ./path` 与 `<hash> *./path`。`test_e0_paths.sh` 原始输出：

```text
PASS sha256sum text separator (two spaces) -> ./src/lib.rs
PASS sha256sum binary/Windows separator (star) -> ./src/lib.rs
PASS diff headers ignored
PASS run_e0.sh and reverify_e0.sh use the compatible parser
PASS all E0 path parser regressions
```

只读取已有 fixture、不启动 actor/model 的重验命令：

```bash
bash target/tmp/harness-efficiency-plan/reverify_e0.sh T-TEST E0-BASE-T-TEST-r2
bash target/tmp/harness-efficiency-plan/reverify_e0.sh T-FEATURE E0-BASE-T-FEATURE-r1
```

| run | 新 sidecar | original verify rc | corrected verify rc | cargo rc | paths rc | corrected changed.paths |
|---|---|---:|---:|---:|---:|---|
| `E0-BASE-T-TEST-r2` | `harness-reverify-20261123T200345Z/` | 1 | 0 | 0 | 0 | `./src/lib.rs` |
| `E0-BASE-T-FEATURE-r1` | `harness-reverify-20261123T200417Z/` | 1 | 0 | 0 | 0 | `./src/lib.rs`, `./src/parser.rs` |

两者的 `changed.paths` 均与各自 `allowed.paths` 精确一致，`path.diff` 为空；`fixture_snapshot_match_rc=0` 表明重验 manifest 与原 run 的 after manifest 一致。T-FEATURE 另记录 `parser_rc=0 export_rc=0`。每个 sidecar 的 `sidecar.sha256` 校验 17 个文件全部通过。

原 evidence 保护：重验前后 131 个原有 run 文件的 SHA256 全部通过，且文件大小与 mtime 均未变化。四个原 `evidence.sha256` 自身哈希保持不变：旧 r1 `ef803e92…3417b2`、T-TEST r2 `e8bd2541…b3a54`、T-FEATURE r1 `3f1f48cd…6b94`、T-SYMBOL r1 `37a6bec0…9351`。原 `verify.*`、`tree.diff`、`changed.paths`、`evidence.sha256` 未覆盖；original `verify_rc=1` 与 corrected `verify_rc=0` 分别留档。

### 8.8 collector 回退修复与回归

- `model_requests` 优先取 updates；缺失或不完整时从 `cli.stdout.txt` 的 `modelUsage.*.modelCalls` 求和，再回退 `num_turns`。
- `task_totals` 优先取 updates；缺失字段从 CLI JSON `usage` 映射 input/cached/output/total。混合来源记录 `usage_source=updates.turn_completed.usage+cli.stdout.usage`。
- 所有回退记录 `file`、`json_path`、`method`、`fallback_from=missing_or_incomplete_updates`；仍缺失的字段保持 `null`，真实观测 0 才写 0。
- 实际汇总：T-TEST r2 为 `model_requests=5`、input/cached/output/total=`3986/61184/826/65996`；T-FEATURE r1 为 `7`、`4238/89088/1443/94769`，二者 `usage_source=cli.stdout.usage`。
- `test_collect_e0.py` 共 7 项通过，覆盖 updates 优先级、CLI modelUsage/num_turns 回退、部分 token 回退、缺失不为 0、真实 0、无 session 回退和混合 provenance。
- 重新生成的 `e0-summary.jsonl` 保留四个 run；旧 r1 与 T-SYMBOL 行逐字段不变，旧 r1 仍为 `invalid/blocked_permission`。

### 8.9 S3a instrumentation smoke 与 per-run binary 指纹收口

2026-11-24 使用新构建 `qidi 0.1.220-alpha.4 (bd985840) [alpha]`（SHA256 `56b7cf459b244bf8e3bae8af24ee1d266611cffab8b886645455c7d1079413fd`）执行 `E0-BASE-T-TEST-r3`。该 run 的真实 `qidi-home/logs/unified.jsonl` 落盘 **5 条 `harness.task.cost.detail`（均为 `phase=sampler`、`outcome=ok`、`usage_source=provider`）与 5 条 `harness.task.cost.sampler_metrics`**；session 为 `01a20b29-fcd1-7bd2-b402-5e9f45056646`，task 为 `9573208a-f045-4c95-a515-4d887d82f296`，5 个 request 的 detail/metrics 身份一一对应，`attempts_total` 均为 1。

collector 正确聚合出 `model_requests=5`、`http_attempts=5`、`retry_count=0`、`attempt_accounting=aggregate`；逐 request usage 合计 input/cached/output/total = `64198/49920/825/65023`。业务 CLI、fixture `cargo test`、路径集合与仓库边界均通过，因此 `success=true`、`cli_exit_code=0`、`verify_exit_code=0`、`repo_guard_passed=true`；ack 契约仍为 `ack_no_sandbox_used=true`、`ack_rc=0`、`sandbox_enforced=false`、`filesystem_isolation=false`。

**样本判定：** `E0-BASE-T-TEST-r3` 只是 S3a instrumentation smoke，**不计入 E0-BASE 15 run**。原 E0-BASE arm 固定的是旧 binary `qidi 0.1.220-alpha.4 (ac616221) [alpha]` / SHA256 `a4f39afb8d69d1e74c0889084effa1b9abf799f457bafb22db098384d123e5b5`；r3 的 per-run 指纹为 `bd985840` / `56b7cf…13fd`，与 arm baseline 不同。故 summary 保留真实业务成功，但记录 `run_status=invalid`、`block_reason=binary_drift`，不能作为有效 E0-BASE 样本。**新 baseline 必须开新 arm，并固定使用 `bd985840` binary。**

harness/collector 同步收口：`run_e0.sh` 为每个新 run 直接记录 `$QIDI_BIN --version` 与 `sha256sum "$QIDI_BIN"`；collector 优先读 per-run `binary.sha256`/`binary-version.txt` 并记录 provenance，只有旧 run 才回退 arm 级指纹。r3 已补写这两份 per-run 证据。`test_collect_e0.py` 18 项通过，覆盖 per-run 优先、drift 判定、同指纹不漂移与 legacy 回退。重新生成的 docs `e0-summary.jsonl` 前四行与修改前逐字节一致；四行合并文件的 SHA256 在修改前后均为 `540ba748ca9c702c280846d20836274e9a002e78d48d345cae2eaba998b93d49`。
