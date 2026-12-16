# I4-A3 — 二维码全面切换到一次性配对码

- 日期：2026-12-01
- 状态：Implemented（Mobile/Linux Deploy/Acceptance 已完成并通过验收）
- 目标：所有用户可见的二维码/深链接改为 `p=<一次性配对码>`，不再出现长期 `k=<secret>`。
- 非目标：删除 legacy secret（仍是逃生口）、iOS Keychain、release 签名。

## 1. 冻结契约

### 1.1 深链接

新格式（唯一推荐）：

```text
http://<lan-ip>:8419/#u=ws%3A%2F%2F<host>%3A2419%2Fws&p=<pairCode>&c=<urlencoded-cwd>&go=1
```

- 公网：`u=wss://ba.qidiai.ltd/ws`
- 不再生成 `k=` 链接。
- 旧 `k=` 深链接仍由手机兼容，但**任何脚本都不得再打印**。

### 1.2 配对码来源

- 统一调用：`qidi agent pairing create --json [--device-name NAME]`
- 解析 JSON 的 `code` 字段；`expiresAt` 用于提示 TTL。
- 生成后有效 5 分钟、单次使用；扫码即消耗。
- 局域网与公网链接**各用一个独立配对码**（同一码不能两处同时用）。

### 1.3 输出约束

- 脚本输出**禁止**出现 `QIDI_AGENT_SECRET` 的值、`&k=` 链接、`server-key=<secret>`。
- 可以提示：“legacy secret 仍保存在 /etc/qidi-remote.env（600），仅作逃生口，不要外传”。
- 配对码本身只打印一次，附过期时间。

## 2. Workstream Mobile

### 文件

- `mobile/start-server.sh`
- `mobile/start-server.ps1`
- `mobile/README.md`

### 要求

1. `start-server.sh`
   - 新增 `--link-only`：只生成配对码并打印链接/二维码，不启动 serve/web；用于验收和无服务预览。
   - 新增 `--device-name NAME`（可选）。
   - 启动 serve 后（或 link-only 时直接）调用 `qidi agent pairing create --json`，解析 `code`/`expiresAt`。
   - 链接使用 `p=${code}`，删除 `k=${SECRET}`。
   - 不再打印 secret 值；保留 `SECRET` 仅用于 serve 的 legacy escape hatch。
   - 二维码继续调用 `make-qr.mjs "$LINK"`。
2. `start-server.ps1`
   - 同样调用 `qidi agent pairing create --json`，`ConvertFrom-Json` 取 code。
   - 链接使用 `p=`；不打印 secret。
3. `mobile/README.md`
   - 更新深链接格式、`--link-only` 用法、配对码 TTL/单次、legacy `k=` 仅兼容。

## 3. Workstream Linux Deploy

### 文件

- `tools/deploy/linux/install.sh`
- `tools/deploy/linux/rotate-secret.sh`
- `tools/deploy/linux/README.md`

### 要求

1. `install.sh`
   - serve 起来并 `/ready` 后，用 `as_service_user /home/qidi/.local/bin/qidi agent pairing create --json --device-name ...` 生成配对码。
   - 局域网链接用 `p=`；公网链接（若 tunnel_ready）用**另一个** `p=`。
   - 输出不再包含 secret 值/`&k=`/`server-key=`。
   - 若 pairing create 失败：不要打印任何 `k=` 链接；给出明确命令让用户手动生成。
   - `/etc/qidi-remote.env` 仍保留 legacy secret（600），只提示路径。
2. `rotate-secret.sh`
   - 保留 legacy secret 轮换 + 重启 + `/ready` 检查。
   - 重启后为局域网/公网各生成新配对码，打印 `p=` 链接；不打印 secret 值。
   - 明确提示：已配对设备令牌不受 legacy secret 轮换影响。
3. `tools/deploy/linux/README.md`
   - 更新所有示例链接为 `p=`；说明“配对码 5 分钟单次、legacy secret 仅逃生口”。

## 4. Workstream Acceptance

### 文件

- 新增 `tools/acceptance/pairing_link_accept.sh`

### 要求

1. `bash -n` 覆盖 `start-server.sh`、`install.sh`、`rotate-secret.sh`、验收脚本自身。
2. `node --check mobile/make-qr.mjs`。
3. 静态检查：
   - `mobile/start-server.sh`、`start-server.ps1`、`install.sh`、`rotate-secret.sh` 中不存在生成 `&k=` 或 `server-key=${secret}` 的代码；
   - 存在 `agent pairing create` 与 `p=`。
4. 动态检查 `start-server.sh --link-only`：
   - 用临时 PATH 放一个 fake `qidi`，对 `agent pairing create --json` 输出固定 JSON；
   - 运行 `bash mobile/start-server.sh --link-only --device-name "Test Phone"`；
   - 断言输出含 `p=pair_test...`、含 `go=1`、不含 `&k=`、不含 fake secret。
5. 退出码非 0 即失败；CI/本地可重复运行。

## 5. 共同约束

- 不修改 Rust 生产代码（CLI `pairing create` 已实现）。
- 不修改 `mobile/make-qr.mjs` 的入参协议（仍接收完整链接）。
- 编码手不得 git commit、不得派子代理。
- 每个结论附真实命令输出。
