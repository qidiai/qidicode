# QIDI Code 手机遥控服务（Linux 长驻）— Runbook

手机远程指挥这台电脑上的 qidi 改代码：电脑端跑 `qidi agent serve`（ACP over WebSocket），
手机浏览器打开 `mobile/` 的 PWA 连上来。本目录把它固化成 **systemd 系统级常驻服务 + 权限策略 + 可机器验证的验收脚本**。

## 0. 结构

| 文件 | 作用 |
| --- | --- |
| `qidi-remote.service` | 主服务：`qidi agent serve --bind 0.0.0.0:2419` |
| `qidi-remote-web.service` | 静态托管 `mobile/`（`python3 -m http.server 8419`），手机从这里打开页面 |
| `qidi-remote-tunnel.service` | 公网 wss 反向隧道（`ssh -R` 到首尔 24190 → 本地 2419） |
| `qidi-remote.env.example` | `/etc/qidi-remote.env` 的样例（密钥 + 模型 key） |
| `wait-ready.sh` | 等 HTTP 端点返回 200：`wait-ready.sh <url> [attempts]`（默认 60 次，每秒一次） |
| `wait-remote-forward.sh` | 等远端真实监听：`wait-remote-forward.sh <ssh-host> <remote-port> [attempts]`（默认 30 次） |
| `install.sh` | 一条命令安装（建 env、装 unit、enable --now、等 `/ready`、打印连接链接） |
| `rotate-secret.sh` | 轮换 legacy secret、重启服务、打印新的 `qidi://pair#` 一次性配对链接 |
| `uninstall.sh` | 停服务 + 删 unit / env / 日志 |
| `README.md` | 本文件 |

验收脚本在 `scripts/acceptance/mobile_remote_accept.mjs`（Node ≥ 22，零依赖）。

## 1. 安装

```bash
sudo -E bash deploy/linux/install.sh
```

`-E` 不可省：`install.sh` 会把当前 shell 里已设置的模型 key（`CODELY_PROXY_API_KEY` 必需，
`ANTHROPIC_API_KEY` / `MOONSHOT_API_KEY` / `OPENAI_API_KEY` 有则带上）复制进
`/etc/qidi-remote.env`；`sudo` 默认清空环境，会报 “CODELY_PROXY_API_KEY 未设置” 并退出。

`install.sh` 会做：

1. 校验 `/home/qidiai/.local/bin/qidi` 与 `mobile/index.html` 存在；
2. 检查 `2419`/`8419` 未被占用（占用则打印占用者并退出——重装前先 `sudo systemctl stop qidi-remote qidi-remote-web`）。
   **注意：若这两个端口被旧版 `mobile/start-server.sh` 拉起的进程占着，`install.sh` 会按设计直接拒绝安装**，
   需先停掉旧进程再装（本机 2026-11-21 实况即如此：`qidi` pid 781275 占 2419、`python3` pid 788539 占 8419）。
   核对占用者：`ss -tlnp | grep -E '2419|8419'`；确认是自己拉起的旧服务再 `kill <pid>`（别误杀别的会话的进程，见 AGENTS.md §9.14）；
3. 生成 `/etc/qidi-remote.env`（`QIDI_AGENT_SECRET=$(openssl rand -hex 24)`，已有文件则复用），**校验 600 root:root**；
4. `touch` 并 `chmod 600` 四个日志文件（属主 `qidiai`，服务进程要能写）；
5. 安装两个 unit 到 `/etc/systemd/system/`、`daemon-reload`、`enable --now`；
6. 等**真正就绪**而不是"端口在监听"：`wait-ready.sh http://127.0.0.1:2419/ready 60`
   与 `wait-ready.sh http://127.0.0.1:8419/ 30` 都必须返回 200；任一失败即中止安装，
   并打印 `systemctl status` / `journalctl` 排查命令；
7. 打印手机连接链接（**一次性配对码**的 `qidi://pair#` 深链接，局域网/公网各一个独立 `p=` 码，
   扫码直接唤起已安装的 App）、浏览器兜底地址 `http://<LAN_IP>:8419/`（不含配对码/密钥）、
   ufw 提示、运维命令。

> **配对码链接只在终端一次性输出**：安装与轮换都会把含 `p=<配对码>` 的深链接打到终端
> （不落文件、不进日志）。配对码 **5 分钟有效、单次使用，扫码即消耗**；legacy secret
> 仅保存在 `/etc/qidi-remote.env`（600 root:root）作为**逃生口**，任何脚本都不打印它的值。
> 请当场扫码/复制，**勿截图、勿外传、勿提交进 git**（本仓库是公开仓库）。

## 2. 日常运维

```bash
systemctl status qidi-remote qidi-remote-web
journalctl -u qidi-remote -f            # 主服务日志（systemd 单元日志）
journalctl -u qidi-remote-web -f        # 静态托管日志
tail -f /var/log/qidi-remote.err        # serve 的 stderr（600；T2a 后不再含 secret）
```

| 日志 | 内容 |
| --- | --- |
| `/var/log/qidi-remote.log` | serve 的 stdout |
| `/var/log/qidi-remote.err` | serve 的 stderr（600；T2a 后启动横幅不再打印 secret，权限保留为纵深防御） |
| `/var/log/qidi-remote-web.log` / `.err` | 静态托管输出（Python 默认不进 access log） |

### 2.1 探针：`/health` 与 `/ready`

serve 在**同一个 2419 端口**上提供两个探针（实现见 `cf-shell/src/agent/server.rs`）：

| 端点 | 语义 | 响应 |
| --- | --- | --- |
| `GET /health` | **存活**：进程还能应答就是 200，不依赖 agent | `200 {"status":"ok"}`（不泄露密钥/路径/会话） |
| `GET /ready` | **就绪**：常驻 agent 线程持有活的 `MvpAgent` 才是 200 | `200 {"status":"ready"}`；未起来（或线程死了）是 `503 {"status":"starting"}` |

```bash
curl -fsS http://127.0.0.1:2419/health          # 存活
curl -i  -s http://127.0.0.1:2419/ready         # 就绪（看状态码，不要只看端口）
```

**判据已全面切到 `/ready`**：unit 的 `ExecStartPost`、`install.sh`、`rotate-secret.sh` 都不再
用"2419 在监听"当成功——端口能 accept 时 agent 可能还没起来，那是假绿。

重启 / 停止：

```bash
sudo systemctl restart qidi-remote      # 改完 .qidi/config.toml 后需要重启
sudo systemctl stop qidi-remote qidi-remote-web
```

服务配置要点：`User=qidiai`（系统级 unit，避免 `systemctl --user` 的 linger 问题）；
`Environment=QIDI_HOME=<repo>/.qidi`（不设会落到 `~/.qidi`，缺 `[permission]` 与会话历史）；
`StandardInput=null`（脱离终端的 serve 会阻塞在 stdin，这是必须的兜底）；
`Restart=always` / `RestartSec=3`；重启风暴上限 `StartLimitIntervalSec=60` + `StartLimitBurst=5`
**写在 `[Unit]`**（systemd 只认 `[Unit]` 里的；写在 `[Service]` 会被忽略且告警），
超限后 unit 进 `failed`，需人工 `sudo systemctl reset-failed qidi-remote` 再启动。

### 2.2 启动即验证（`ExecStartPost`）

| unit | `ExecStartPost` | 含义 |
| --- | --- | --- |
| `qidi-remote` | `wait-ready.sh http://127.0.0.1:2419/ready 60` | agent 真正可服务才算启动成功（`TimeoutStartSec=240`） |
| `qidi-remote-web` | `wait-ready.sh http://127.0.0.1:8419/ 30` | PWA 首页返回 200 才算启动成功（`TimeoutStartSec=120`） |
| `qidi-remote-tunnel` | `wait-remote-forward.sh seoul 24190 30` | 首尔 `127.0.0.1:24190` **真实监听**才算启动成功（`TimeoutStartSec=240`） |

**`TimeoutStartSec` 必须大于探针最坏耗时**（探针每次都带单次超时）：
`60 次 × (curl 2 秒 + sleep 1 秒) ≈ 180 秒` → 主服务留 240 秒；
`30 次 × (curl 2 秒 + sleep 1 秒) ≈ 90 秒` → web 留 120 秒；
`30 次 × (ssh ConnectTimeout 5 秒 + sleep 1 秒) ≈ 180 秒` → 隧道留 240 秒。
若沿用 systemd 默认的 90 秒，systemd 会先于探针超时把 unit 判失败——那是**假失败**，
不是服务真的起不来。

`ExecStartPost` 返回非 0 时，systemd 把整个 unit 判为**启动失败**（unit 不会停在 `active`），
随后由 `Restart=always` 接管重试——所以不会出现"`systemctl status` 说 active、但远端 24190 不存在"
或"端口通了但 agent 没起来"这类假绿。隧道这一条尤其重要：ssh **登录**成功不等于 `-R` 转发成功
（端口被占、`ExitOnForwardFailure` 触发、另一条隧道把槽位顶掉都会失败）。

### 2.3 systemd 加固

三个 unit 都带同一套最小必要加固（不加 `SystemCallFilter` / `MemoryDenyWriteExecute` 这类
会打断 Rust/SSH/Python 运行时的高风险项）：

| 指令 | 作用 |
| --- | --- |
| `NoNewPrivileges=true` | 禁止通过 exec 提权（setuid/setcap 全部失效） |
| `PrivateTmp=true` | 私有 `/tmp`，与系统及其它服务隔离 |
| `ProtectSystem=full` | `/usr` `/boot` `/etc` 只读（`/media` 上的 QIDI_HOME 不受影响，可写） |
| `ProtectHome=read-only` | `/home` `/root` `/run/user` 只读但**可读**（见下） |
| `ProtectKernelTunables=true` / `ProtectKernelModules=true` / `ProtectControlGroups=true` | 屏蔽 `/proc/sys`、内核模块、cgroup 写入口 |
| `RestrictSUIDSGID=true` | 禁止创建 setuid/setgid 文件 |
| `LockPersonality=true` | 锁死 personality（禁止切到非原生 ABI） |
| `PrivateDevices=true` | 私有 `/dev`，只剩 pseudo 设备（无磁盘/GPU 节点） |
| `RemoveIPC=true` | 服务退出时清掉该用户的 SysV/POSIX IPC 对象 |

**`ProtectHome=read-only` 的原因**：三个服务都只需要 *读* home——
主服务的 wrapper 在 `/home/qidiai/.local/bin`、隧道要读 `~/.ssh/config` 与 `~/.ssh/qidi_seoul`，
web 根本不需要 home。可写没有任何必要，收紧后"服务进程写坏用户文件 / 篡改 `~/.ssh`"的攻击面直接消失。
注意 **只读 ≠ 不可读**：隧道仍能正常读密钥完成认证（`known_hosts` 已存在，无需写）。

> 日志路径（`/var/log/qidi-remote*`）由 systemd 在**启动服务进程之前**打开，
> 因此 `ProtectSystem=full` 不影响写日志；QIDI_HOME 在 `/media/...`，同样不在保护范围内。

## 3. 密钥轮换

```bash
sudo bash deploy/linux/rotate-secret.sh
```

重生成 `QIDI_AGENT_SECRET`（保持 env 文件 600 root:root）→ `systemctl restart qidi-remote` →
`wait-ready.sh http://127.0.0.1:2419/ready 60` 确认 serve 真就绪 → 为局域网/公网各生成一个新的
**一次性配对码**（`qidi agent pairing create`），打印 `qidi://pair#` 深链接 + 浏览器兜底
`http://<LAN_IP>:8419/`——**不打印 secret 值**。
legacy secret 轮换**不影响已配对设备**：它们持有的是配对时兑换的每设备令牌，轮换后照常连接；
只有还在用旧 secret 直连的老客户端才需要换新链接。

若 readiness 失败，脚本**退出非 0 且不打印新链接**（避免把不可用的链接发出去），
并给出 `systemctl status` / `journalctl` 排查命令；修好后 `sudo systemctl restart qidi-remote`
或重跑本脚本即可。链接同样只在此刻的终端一次性输出：**勿截图、勿外传**。
密钥严禁写进 unit 的 `ExecStart --secret`（会出现在 `ps` 里）；本方案只走
`EnvironmentFile=/etc/qidi-remote.env`。

## 4. 手机连接

1. **扫码（推荐）**：安装/轮换脚本打印的二维码内容为 `qidi://pair#...` 深链接，用手机系统相机/
   扫码器扫一下即**直接唤起已安装的 QIDI App**（`com.qidicode.remote`，Manifest 注册了 `qidi`
   scheme + `pair` host），打开即兑换配对码并自动连接，无需手填三项；
2. **浏览器兜底**：脚本另外打印 `http://<LAN_IP>:8419/`（**不含配对码/密钥**）——未装 App 或
   在电脑上调试时用它打开页面，手填服务器地址/密钥/项目路径；
3. **Safari**：分享 → “添加到主屏幕”，即以 App 形式打开（`manifest.webmanifest` + `icon-180/512.png` 已就绪）；
4. 深链接格式（安装脚本已打印，`go=1` 打开即自动连接）：

   ```
   qidi://pair#u=ws%3A%2F%2F<LAN_IP>%3A2419%2Fws&p=<配对码>&c=<repo绝对路径>&go=1
   ```

   `u`=WS 地址（URL 编码），`p`=**一次性配对码**（`qidi agent pairing create` 生成，
   5 分钟有效、单次使用，扫码即消耗），`c`=会话目录（URL 编码的绝对路径），`go=1`=自动连接。
   App 原生层把 `#` 之后的 fragment（没有 fragment 时用 query）拼到页面地址的 hash 上再加载，
   页面侧 `parseDeepLink` 读的仍是 `location.hash`。
   该链接**包含一次性配对码**：勿截图外传、勿提交进 git。legacy `k=` 深链接手机仍兼容，
   但**任何脚本都不再生成/打印**。
5. 权限弹窗：手机端会弹出「工具权限请求」底部面板，点允许/拒绝即可。

## 5. 公网遥控（复用首尔 wss 中转）

局域网之外（4G / 公司网络）走既有首尔中转，**复用 `bin/remote/` 的成熟架构**；本机只多一个隧道守护 unit。

### 5.1 架构

```
手机 ──(公网 TLS)──▶ wss://ba.qidiai.ltd/ws
     ──(首尔 nginx location = /ws 反代)──▶ 首尔 127.0.0.1:24190
     ──(ssh -R 反向隧道, qidi-remote-tunnel)──▶ 家里 127.0.0.1:2419
                                              └─ qidi agent serve（与局域网是同一个进程）
```

- 家里 **2419 不直接暴露公网**：连接由本机**主动出站**发起到首尔，`-R` 让首尔侧监听 24190；
- 首尔 nginx 站点是**一次性既有配置**（`location = /ws` 反代 + WebSocket Upgrade 头 + 长 read timeout），本目录不碰服务器侧。

### 5.2 手机连接

```text
wss://ba.qidiai.ltd/ws
```

深链接（打开即自动连接；`c` = 仓库绝对路径，`p` = 公网专用的另一个独立一次性配对码）：

```text
qidi://pair#u=wss%3A%2F%2Fba.qidiai.ltd%2Fws&p=<配对码>&c=<仓库绝对路径>&go=1
```

- **扫码直接进 App**（与局域网同一条 scheme，只换 `u=`）；未装 App 时用安装脚本打印的
  浏览器兜底 `http://<LAN_IP>:8419/` 手填；
- **与局域网共用同一个 serve**——换网不用重启任何东西，只换 WS 地址；局域网与公网
  **各用一个独立配对码**（同一码不能两处同时用）；
- 配对码由 `qidi agent pairing create` 生成（5 分钟、单次）；legacy secret 只在
  `/etc/qidi-remote.env` 里作逃生口，脚本不打印它的值。

### 5.3 安全须知

- **TLS 加密**（`wss://`），不像局域网那样是明文 `ws://`；深链接的 `p=` 配对码在 URL
  **fragment** 里（`#` 之后），不会作为 query 发给首尔 nginx 的 access log；且配对码本身
  5 分钟即过期、单次使用——自用服务器、沿原设计接受，日志不要外发；
- 家里 2419 **只监听局域网**，不要在路由器上做 2419 端口映射；
- 隧道进程以 `qidiai` 用户运行（用其 `~/.ssh/qidi_seoul`），不要改成 root（root 没有该密钥）。

### 5.4 运维

```bash
systemctl status qidi-remote-tunnel        # 隧道是否在跑
journalctl -u qidi-remote-tunnel -f        # 隧道日志（ssh 报错都在这里）
ssh seoul "ss -tln | grep 24190"           # 首尔侧监听是否建立（有输出=通）
```

`Restart=always` + `RestartSec=5` 即 watchdog（等价 `bin/remote/qidi_tunnel.bat` 的 5 秒循环重连），不引入 autossh。

**真实转发检查（T2b2b）**：unit 的
`ExecStartPost=/usr/bin/bash <repo>/deploy/linux/wait-remote-forward.sh seoul 24190 30`
会在启动后以 `qidiai` 身份反复确认首尔 `127.0.0.1:24190` 是否在监听（远端 `ss -ltn | grep`，
最多 30 次尝试，每次 ssh 另带 `ConnectTimeout=5`，故 unit 的 `TimeoutStartSec=240`）。
检查不过 → systemd 判 unit 启动失败 → `Restart=always` 重连；
**不会出现 unit active 但远端 24190 不存在**的假绿。

`install.sh` 在同一判据上更硬：`enable --now` 后跑 `wait-remote-forward.sh seoul 24190 30`，
失败就 `systemctl disable --now qidi-remote-tunnel`，**降级为局域网可用**并打告警。
所以"公网遥控已启用"这句话只在首尔 24190 确认监听后才打印。
手工复验：`runuser -u qidiai -- ssh seoul "ss -ltn | grep 24190"`。

### 5.5 已知限制

- **隧道断线期间手机连不上**（`wss` 握手失败）；隧道恢复后手机重连即恢复，无需重启 serve；
- **relay 单槽**：同一 serve 上第二个客户端会抢走通知流（审计 H6），按"一台手机一个客户端"使用；
- 带宽 / 多路复用未评估，别拿它传大文件。

### 5.6 隧道预检失败排查

`install.sh` 预检失败会**跳过隧道安装但不中断局域网部署**（只 warn），按三步查：

1. **密钥是否存在**：`ls -l ~qidiai/.ssh/qidi_seoul` 须存在、`600`、属主 `qidiai`；
2. **手动 ssh 是否通**：`runuser -u qidiai -- ssh -o BatchMode=yes seoul true`（与 install.sh 预检同一条）；不通就看 `ssh -v seoul true` 卡在哪个认证阶段；
3. **服务器 sshd**：首尔 `ubuntu@43.155.167.164` 是否允许该公钥登录（`PubkeyAuthentication` / `AllowUsers`），以及 fail2ban 是否封了本机出口 IP。

`~/.ssh/config` 的 `Host seoul` 已提供 HostName / User / IdentityFile / `ServerAliveInterval 30` / `ServerAliveCountMax 3` / `ExitOnForwardFailure yes` / `ConnectTimeout 15`，unit 里因此**不重复**这些参数（单一真源）。

## 6. 权限策略（`.qidi/config.toml` 的 `[permission]` 段）

定位：**电脑端默认全允许，只有关键操作才审判**。

| 类别 | 行为 |
| --- | --- |
| 读文件 / 搜代码（`read_file` / `grep`） | 自动（服务端 yolo 白名单） |
| 改文件（`search_replace`） | 自动（服务端 yolo 白名单） |
| 只读命令（`ls`/`cat`/`git status`/`cargo check|build|test` …） | 自动（`allow` 列表） |
| `git commit/push/reset/...`、`rm`、`sudo`、安装依赖、`curl/wget`、`ssh`、`systemctl`、`docker` … | **弹手机审批**（`ask` 列表） |
| `rm -rf /`、`mkfs`、`dd of=/dev/*`、`shutdown`、`chmod -R 777 /`、读 `.ssh`/`.aws`/`.env`/`.qidi/auth.json` | **硬拒绝**（`deny` 列表，压过 YOLO） |

机制依据（代码实测）：

- `deny` 先判、永远生效，压过 YOLO / always-approve —— `cf-workspace/src/permission/manager.rs` 的 policy deny 分支；
- `ask` 置 `shell_forced_prompt`，同样压过 YOLO 白名单，必然弹窗；
- `run_terminal_command` **不在** `--yolo-tools` 白名单里，所以每个命令都要过 `[permission]` 规则；
- Bash 匹配是 `cmd.starts_with(pattern) || glob(pattern, Freeform)`（`policy.rs::pattern_matches`），
  所以 `Bash(git status*)` 同时覆盖 `git status` 与 `git status -s`。

该配置是 `QIDI_HOME` 全局配置，**电脑上的交互式 qidi 同样生效**（合预期：关键操作在电脑上也弹）。

### 回滚权限配置

```bash
cp .qidi/config.toml.bak-phase0-20261121 .qidi/config.toml
sudo systemctl restart qidi-remote        # 服务侧立即生效
# 交互式 qidi 会话：退出重开（或 /permissions 重载）后生效
```

## 7. 防火墙建议

脚本**不改**防火墙规则，只提示。若 `ufw` 已启用：

```bash
sudo ufw allow from 192.168.1.0/24 to any port 2419,8419 proto tcp   # CIDR 换成你的局域网段
```

`install.sh` 会按实际 LAN IP 打印对应命令。**不要**把 2419 映射到公网（无 TLS、无速率限制）。

## 8. 安全须知

- **明文 `ws://`，无 TLS**：链路上的密钥、代码、对话全部不加密 → **仅限可信局域网**；
  公网使用走 §5 的 wss 反向隧道（**不要**把 2419 直接映射到公网）。
- **密钥 = 这台电脑的完整遥控权**：`/etc/qidi-remote.env` 必须 600 root:root；
  `rotate-secret.sh` 会重新校验；怀疑泄露立刻轮换。
- **secret 不再落日志**（T2a 起）：serve 启动横幅只打印 bind 地址/会话路径，**不打印** WebSocket
  URL 与 secret（旧版 `print_serve_startup_info` 的行为已废弃）。`/var/log/qidi-remote*` 仍保持
  **600** 作为纵深防御（日志里有会话内容），仍然不要贴进 issue / 提交进 git。
- **一次性配对码只在安装/轮换那一刻于终端输出**（深链接含 `p=<配对码>`，5 分钟过期）：
  **勿截图、勿外传**；
- 手机拿到配对码后兑换成**每设备令牌**存在浏览器 localStorage（浏览器 WebSocket 不能自定义
  header）；共享设备用完请清除站点数据；
- 静态托管端口 8419 只服务 `mobile/` 目录，不含仓库其它文件；即便如此也不要把 8419 暴露到公网；
- 本仓库为公开仓库：**任何含 `p=<配对码>` 或 legacy `k=<secret>` 的链接/截图/二维码都不得提交**。

## 9. 卸载

```bash
sudo bash deploy/linux/uninstall.sh
```

会先打印将要删除的路径（两个 unit、`/etc/qidi-remote.env`、四个日志），再删除并 `daemon-reload`；
不动仓库文件与 `[permission]` 配置（回滚见 §6）。

## 10. 验收（机器可验证）

```bash
# 1) 静态检查（三个 unit 都要过）
bash -n deploy/linux/*.sh
systemd-analyze verify deploy/linux/qidi-remote.service \
  deploy/linux/qidi-remote-web.service deploy/linux/qidi-remote-tunnel.service
node --check scripts/acceptance/mobile_remote_accept.mjs

# 2) 安装验收 = /ready 返回 200（不再以"端口在监听"为准）
bash deploy/linux/wait-ready.sh http://127.0.0.1:2419/ready 60   # 退出 0 才算过
bash deploy/linux/wait-ready.sh http://127.0.0.1:8419/ 30        # 静态托管首页
curl -i -s http://127.0.0.1:2419/ready | head -1                 # 期望 HTTP/1.1 200 OK

# 3) 隧道验收 = 首尔侧真实监听
runuser -u qidiai -- bash deploy/linux/wait-remote-forward.sh seoul 24190 30

# 4) 起一个临时 serve（不碰 2419），跑四用例
QIDI_HOME="$PWD/.qidi" QIDI_AGENT_SECRET=test-secret-123456 \
  qidi agent --yolo-tools read_file,grep,search_replace serve --bind 127.0.0.1:24199 &
node scripts/acceptance/mobile_remote_accept.mjs \
  --url ws://127.0.0.1:24199 --secret test-secret-123456 --cwd /tmp/qidi-accept
kill %1
```

四个用例：A 自动执行（`echo ... > auto.txt` 不弹窗）、B 批准（`rm -f dummy.txt` 弹窗→allow_once→文件被删）、
C 拒绝（`rm -f keep.txt` 弹窗→cancelled→文件仍在）、D 会话恢复（断线重连 `session/load` 有 replay）。
任一失败脚本 exit code 非零。

> 用例需要真实模型回合，会消耗云端额度；429（共享额度被挤占）时等窗口重试。

## 11. 已知边界（后续阶段）

- **relay 单槽**：同一 serve 上第二个客户端会抢走通知流（审计 H6），按"一台手机一个客户端"使用；
- **标准 `session/close`**：服务端会话积累（客户端断开后会话不回收）尚未处理；
- **iOS 工程**：未补齐（当前是 Android + PWA）；
- **设备令牌**：由一次性配对码兑换生成（每设备独立）；legacy secret 轮换不影响已配对设备。

已不在边界内：公网 wss / ssh 反向隧道（见 §5，含首尔 24190 真实转发检查）；
Android 签名分发不属于本目录交付范围。
