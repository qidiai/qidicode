# 沙箱与平台能力

沙箱在进程启动时应用，限制文件系统访问，并对部分 profile 限制子进程网络。**三平台能力不同**：Unix 使用内核级沙箱，Windows 只有 Job Object 级进程约束。

## 1. 启用与查看

沙箱默认关闭；通过 `--sandbox`、环境变量 `QIDI_SANDBOX` 或配置 `[sandbox] profile = "<名称>"` 启用：

```bash
qidi --sandbox=workspace
qidi --sandbox=read-only
qidi doctor --offline
```

`qidi doctor` 的 `sandbox_type`（`landlock` / `seatbelt` / `job_object` / `stub`）、`active`、`profile` 是判断是否真正生效的依据。

## 2. 内置 profile

| Profile | 文件系统 | 子进程网络限制 |
|---|---|---|
| `workspace`（默认 profile 名） | 读写工作区，其余按基础能力约束 | 否 |
| `devbox` | 开发容器/开发机基础能力集 | 否 |
| `read-only` | 只读；Unix 无法应用时拒绝启动（fail-closed） | 是 |
| `strict` | 更严格；Unix 无法应用时拒绝启动（fail-closed） | 是 |
| `off` | 关闭 | 否 |

自定义 profile 写在 `~/.qidi/sandbox.toml` 或项目 `.qidi/sandbox.toml`；项目只能新增名称，不能重定义全局已有自定义 profile。字段：`extends`、`restrict_network`、`read_only`、`read_write`、`deny`。

## 3. 三平台能力矩阵

| 能力 | Linux | macOS | Windows |
|---|---|---|---|
| 文件系统限制 | Landlock 内核级 | Seatbelt 内核级 | **无**文件系统隔离；仅 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`） |
| 网络限制 | `read-only`/`strict` 限制子进程网络 | 同左 | 沙箱层不提供文件系统/网络隔离 |
| 严格 profile 失败策略 | `read-only`/`strict` 应用失败时拒绝启动（fail-closed） | 同左 | Job Object 能力校验后继续，但**不标记 active** |
| 进程清理 | 进程组约束 | 进程组约束 | 每个子进程由 ProcessGroup 挂入各自 Job，退出即整组 kill |
| 运行期 `active` | 成功应用后 true | 成功应用后 true | **保持 false**（避免伪造防护导致 YOLO 自动批准 bash） |

## 4. Windows 限制（必须知晓）

Windows 当前没有 Landlock/Seatbelt 等价的文件系统 deny，也没有内核级网络隔离。`cf-sandbox` 只创建并校验带 kill-on-close 限制的 Job Object，随后立即关闭句柄；真正的子进程约束由每个子进程的 `ProcessGroup` Job 完成。因此：

- `qidi doctor` 在 Windows 显示 `sandbox_type=job_object`、`active=false`，这是预期行为。
- 不要依赖 Windows 沙箱阻止文件写入或网络访问；路径安全依赖上层路径检查与权限规则。
- 因 `active=false`，YOLO 的 bash 自动批准不会因沙箱启用；无限制 YOLO 仍需 `--ack-no-sandbox`。
- 需要强隔离时请在 Linux/macOS 或虚拟机/容器中运行。

## 5. 常见行为

- Linux/macOS 上 `read-only`/`strict` 在不支持或应用失败时拒绝启动，错误会建议显式改用 `--sandbox=workspace` 或 `--sandbox=off`。
- `workspace`/`devbox` 在 Unix 不支持时告警并继续。
- 自定义 profile 的 `deny` 列表在支持的平台由内核执行；项目级同名覆盖被忽略。
