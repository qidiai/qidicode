# T2b2b — systemd 与隧道部署加固

## 背景

T2b2a 已提供 `/health`、`/ready` 和优雅退出，但部署层仍只检查 TCP 端口，systemd 缺少加固，隧道只验证 SSH 登录、不验证远端转发真实建立。本任务只改部署脚本、unit 与 runbook，不改 Rust、手机端或 CI。

## 改动范围

### 新增

- `tools/deploy/linux/wait-ready.sh`
- `tools/deploy/linux/wait-remote-forward.sh`
- `docs/mobile/i0-t2b2b-deploy-hardening.md`

### 修改

- `tools/deploy/linux/qidi-remote.service`
- `tools/deploy/linux/qidi-remote-web.service`
- `tools/deploy/linux/qidi-remote-tunnel.service`
- `tools/deploy/linux/install.sh`
- `tools/deploy/linux/rotate-secret.sh`
- `tools/deploy/linux/README.md`

### 明确不要动

- `crates/**`
- `mobile/**`
- `android/**`
- `.github/workflows/**`
- `/etc/systemd/system/**`（只修改仓库内部 unit，不执行系统级安装）
- 任何无关工作区文件

## 功能规格

### 1. 通用等待脚本

#### `wait-ready.sh`

- 用法：`wait-ready.sh <url> [attempts]`，默认 attempts=60。
- 每秒执行一次 `curl -fsS --max-time 2 <url>`，成功退出 0。
- 全部失败退出非 0，并打印 url 与尝试次数。
- 不输出响应体，不打印 secret。

#### `wait-remote-forward.sh`

- 用法：`wait-remote-forward.sh <ssh-host> <remote-port> [attempts]`，默认 attempts=30。
- 每秒通过 `ssh -o BatchMode=yes -o ConnectTimeout=5 <host> "ss -ltn | grep -q '127.0.0.1:<port>'"` 检查远端监听。
- 成功退出 0；全部失败退出非 0。
- 必须以服务用户运行，复用其 `~/.ssh/config` 与密钥。

### 2. systemd 加固

三个 unit 均加入以下指令（按服务性质保持最小必要）：

- `NoNewPrivileges=true`
- `PrivateTmp=true`
- `ProtectSystem=full`
- `ProtectHome=read-only`
- `ProtectKernelTunables=true`
- `ProtectKernelModules=true`
- `ProtectControlGroups=true`
- `RestrictSUIDSGID=true`
- `LockPersonality=true`
- `PrivateDevices=true`
- `RemoveIPC=true`

约束：

- `qidi-remote` 需要写 QIDI_HOME（位于 `/media/...`）与 `/var/log/qidi-remote.*`，`ProtectSystem=full` 不阻断这些路径。
- `qidi-remote-tunnel` 需要只读访问 `/home/qidi/.ssh`，`ProtectHome=read-only` 必须保留可读性。
- 不添加 `MemoryDenyWriteExecute`、`SystemCallFilter` 等可能破坏 Rust/SSH/Python 的高风险选项。

### 3. 主服务 readiness

`qidi-remote.service`：

- 将 `StartLimitBurst=5` 从 `[Service]` 移到 `[Unit]`，并增加 `StartLimitIntervalSec=60`。
- `TimeoutStartSec=90`。
- 增加：
  - `ExecStartPost=/usr/bin/bash <repo>/tools/deploy/linux/wait-ready.sh http://127.0.0.1:2419/ready 60`
- `Restart=always` 保持不变。

### 4. Web 服务健康检查

`qidi-remote-web.service`：

- 增加：
  - `ExecStartPost=/usr/bin/bash <repo>/tools/deploy/linux/wait-ready.sh http://127.0.0.1:8419/ 30`
- `Restart=always` 保持不变。

### 5. 隧道真实转发检查

`qidi-remote-tunnel.service`：

- 增加：
  - `ExecStartPost=/usr/bin/bash <repo>/tools/deploy/linux/wait-remote-forward.sh seoul 24190 30`
- `Restart=always` 保持不变。
- 若 `ExecStartPost` 失败，systemd 必须把启动视为失败并按 `Restart=always` 重试，不能出现“unit active 但远端 24190 不存在”。

### 6. install.sh

- 保留现有 root、env 文件 600、端口占用、SSH 登录预检。
- `enable --now qidi-remote qidi-remote-web` 后，显式调用：
  - `wait-ready.sh http://127.0.0.1:2419/ready 60`
  - `wait-ready.sh http://127.0.0.1:8419/ 30`
- 任一失败：`die` 并打印 `systemctl status` / `journalctl` 排查命令。
- 隧道 `enable --now` 后调用 `wait-remote-forward.sh seoul 24190 30`：
  - 成功才打印“公网遥控已启用”；
  - 失败则 `systemctl disable --now qidi-remote-tunnel`，降级为局域网可用并打印明确告警。
- 更新注释：T2a 后 serve 不再把 secret 写入 stderr；日志 600 仍保留，但不要继续声称日志含 secret。
- 保留安装/轮换时一次性打印配对链接的行为，但 README 必须明确“仅终端一次性输出，勿截图/外传”。

### 7. rotate-secret.sh

- `systemctl restart qidi-remote` 后调用 `wait-ready.sh http://127.0.0.1:2419/ready 60`。
- readiness 失败时退出非 0，并提示排查；不得继续打印“轮换成功”。
- 保留新密钥的一次性终端输出与 600 root:root 校验。

### 8. README

更新 `tools/deploy/linux/README.md`：

- 增加 `/health`、`/ready` 说明。
- 说明 systemd 加固项与 `ProtectHome=read-only` 的原因。
- 说明隧道 `ExecStartPost` 会验证首尔 24190 真实监听。
- 删除“serve 启动把 secret 打到 stderr / 日志含 secret”的过时描述。
- 更新安装验收：从“端口监听”改为“`/ready` 返回 200”。
- 更新已知边界：relay 单槽、标准 session close、iOS、设备令牌仍属后续。

## 约束

- 只使用 bash、curl、ssh、ss、systemd 已有能力，不引入新依赖。
- 不执行 `sudo`、不安装 unit、不启动/停止系统服务。
- 不改 Rust 行为，不改 `.qidi/config.toml`。
- 遵守现有脚本风格与 `set -euo pipefail`。

## 验收标准

- [ ] `bash -n tools/deploy/linux/*.sh` 通过。
- [ ] `systemd-analyze verify tools/deploy/linux/qidi-remote.service tools/deploy/linux/qidi-remote-web.service tools/deploy/linux/qidi-remote-tunnel.service` 通过。
- [ ] 三个 unit 均包含规定的 hardening 指令；`StartLimitBurst` 位于 `[Unit]`。
- [ ] `wait-ready.sh` 对临时 `/ready` 服务返回 0；对关闭端口在少量 attempts 后返回非 0。
- [ ] `wait-remote-forward.sh` 使用临时 fake `ssh` 分别验证成功/失败分支。
- [ ] `install.sh` / `rotate-secret.sh` 明确调用 `/ready` 等待，不再仅用 `ss` 判断就绪。
- [ ] 隧道启用后必须通过真实远端转发检查，否则禁用并告警。
- [ ] README 不再声称 serve 日志包含 secret。
- [ ] `git diff --check` 通过，无越界文件。

## 返回格式

- 改动清单
- 自测命令与真实输出摘要
- 风险/假设
- 结尾必须是 `CODER RESULT: DONE` 或 `CODER RESULT: SPEC GAP`


## R1 返工单（2026-11-29）

1. 修正 `TimeoutStartSec`，必须覆盖探针最坏耗时：`qidi-remote=240`、`qidi-remote-web=120`、`qidi-remote-tunnel=240`；同步更新 unit 注释与 README 表格。
2. `install.sh` 的 `systemctl enable --now qidi-remote qidi-remote-web` 必须放入显式失败分支；失败时打印 `systemctl status` / `journalctl` 后 `die`，不能被 `set -e` 提前裸退。
3. `rotate-secret.sh` 的 `systemctl restart qidi-remote` 同样增加显式失败分支与排查提示。
4. 将“60 秒内 / 30 秒内”等文案改为“60 次 / 30 次尝试内”，避免忽略 curl/ssh 单次超时造成的实际最长耗时。
5. 冻结其余已验收部分：11 项 hardening、StartLimit 位置、真实转发检查、降级逻辑、helper 脚本、README 安全口径。
