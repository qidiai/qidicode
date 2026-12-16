# I4-A2 — 一次性配对码与 Android Keystore

- 日期：2026-11-30
- 状态：Implemented（配对核心/Android Keystore/手机兑换已完成并通过集成审计）
- 目标：
  1. 服务端生成**一次性、短 TTL** 配对码；二维码/深链接不再携带长期 secret。
  2. 手机用配对码兑换设备令牌，令牌存 Android Keystore（Web/PWA 回落 localStorage）。
- 非目标：正式 release keystore、二维码图片生成、iOS Keychain、设备撤销即时踢线（I4-A 已实现撤销）。

## 1. 冻结契约

### 1.1 配对码

- 格式：`pair_` + 32 hex（128-bit CSPRNG），总长 37。
- TTL：默认 **300 秒**，CLI 可 `--ttl` 覆盖（60–3600）。
- 单次使用：`/pair` 成功兑换后立即失效；失败不消耗（错误码不消耗）。
- 服务端只存 `sha256(code)`，不存明文；比较 constant-time。
- 存储：`~/.qidi/agent_pairing.json`，0600，原子写；结构：

```json
{
  "codes": [
    {
      "id": "pair_01J...",
      "code_sha256": "…64 hex…",
      "created_at": "2026-11-30T17:00:00Z",
      "expires_at": "2026-11-30T17:05:00Z",
      "used_at": null
    }
  ]
}
```

### 1.2 CLI

```text
qidi agent pairing create [--ttl 300] [--device-name "Pixel 8"] [--json]
```

- 打印配对码、过期时间；`--json` 输出 `{code, expiresAt, deviceName}`。
- 明文 code 只打印一次，不写日志。
- 不要求 serve 正在运行；serve 每次 `/pair` 按 mtime 重读配对表。

### 1.3 `/pair` HTTP 端点

- `POST /pair`，`Content-Type: application/json`
- 请求：`{ "code": "pair_…", "deviceName": "Pixel 8" }`（deviceName 可选）
- 成功 200：`{ "token": "qdi_…", "deviceId": "dev_…" }`
- 失败：
  - 400 `invalid_request`（缺字段/格式错）
  - 401 `invalid_or_expired_code`（未知/过期/已用；不区分，防探测）
  - 429 `rate_limited`（按 IP 5 次/60s）
  - 500 `pairing_failed`（写设备表失败；配对码不消耗）
- CORS：允许 `POST, OPTIONS`，`Access-Control-Allow-Origin: *`，`Access-Control-Allow-Headers: content-type`；处理 OPTIONS 204。
- 成功时原子完成：验证 code + 未过期 + 未使用 → 创建设备记录/令牌 → 标记 used → 返回 token。
- token 明文只出现在响应体，不写日志、不进 URL。
- 不要求已有 `--secret`；`/pair` 与 legacy secret 相互独立。

### 1.4 手机深链接

- 新格式：`#u=<wsUrl>&p=<pairCode>&c=<cwd>&go=1`
- 手机解析 `p` 后：
  1. 由 `u` 推导配对端点：`ws://`→`http://`、`wss://`→`https://`，去掉 `/ws`，追加 `/pair`。
  2. `fetch(pairUrl, {method:"POST", headers:{"content-type":"application/json"}, body: JSON.stringify({code:p, deviceName: navigator.userAgent})})`
  3. 成功取 `token`，存入安全存储；失败显示可读错误，不建立 WS。
  4. 立即 `history.replaceState(null,"",location.pathname+location.search)` 清掉 hash 中的 `p`。
  5. 用 token 作为 `server-key` 建立 WS。
- 兼容旧 `k=<secret>`：仍可用，但不再由新二维码生成。
- 手机连接页保留“访问密钥”输入，可用于手动填设备令牌。

### 1.5 Android Keystore 桥

JS 全局对象（MainActivity 注入）：

```js
window.QidiSecureStore = {
  getToken(): string | null,
  saveToken(token: string): boolean,
  clearToken(): void
}
```

- 实现：AndroidKeyStore AES/GCM/NoPadding，SharedPreferences 只存 `ivBase64:ciphertextBase64`。
- Key alias：`qidi_device_token_v1`。
- Key 失效/解密失败：清空并返回 null，不崩溃。
- `MainActivity` 在 `loadUrl` 前 `addJavascriptInterface(SecureStoreBridge(this), "QidiSecureStore")`。
- 不引入新依赖（使用 `javax.crypto` + `android.security.keystore`）。
- 页面 JS 优先用 `window.QidiSecureStore`；不存在时回落 `localStorage["qidiPhone.secret"]`。
- 旧 localStorage secret 在首次成功读取安全存储后清理。

## 2. 改动范围

### 2.1 Pairing Core（Rust）

- 新增 `crates/codegen/cf-shell/src/agent/pairing_store.rs`
- 修改 `crates/codegen/cf-shell/src/agent/server.rs`：`/pair` 路由、CORS、限流、PairingStore 接线
- 修改 `crates/codegen/cf-shell/src/agent/mod.rs`
- 修改 `crates/codegen/cf-pager/src/app/cli.rs`：`agent pairing create`
- 修改 `crates/codegen/cf-pager-bin/src/main.rs`：分发
- 新增 `crates/codegen/cf-shell/tests/test_pairing.rs`

### 2.2 Android Keystore

- 新增 `android/app/src/main/java/com/qidicode/remote/SecureStore.kt`
- 修改 `MainActivity.kt`
- 修改 `android/app/src/main/AndroidManifest.xml`（如 allowBackup 需要收紧）
- 修改 `android/README.md`

### 2.3 Mobile

- 修改 `mobile/app.js`、`mobile/index.html`、`mobile/style.css`、`mobile/test/app.integration.test.js`
- 可选新增 `mobile/lib/qidi-pairing.js` + `mobile/test/pairing.test.js`

三组文件零重叠。

## 3. 验收标准

### Pairing Core

- [ ] `qidi agent pairing create` 输出 `pair_` + 32 hex，落盘只含 sha256。
- [ ] 配对表 0600、原子写、损坏文件 fail-closed。
- [ ] `/pair` 成功返回 token，WS 用该 token 可 101。
- [ ] 同一 code 第二次兑换 401。
- [ ] 过期 code 401。
- [ ] 未知 code 401，且不区分未知/过期/已用。
- [ ] 写设备表失败时 code 不被消耗（可用注入失败测试）。
- [ ] OPTIONS 204 + CORS 头。
- [ ] 日志不含 code 明文或 token 明文。
- [ ] `cargo test -p cf-shell --test test_pairing` 通过。

### Android

- [ ] `assembleDebug` 编译通过。
- [ ] `SecureStore.saveToken/getToken/clearToken` 往返正确（Kotlin 单测可用 Robolectric 或纯逻辑抽取；至少编译 + 真机手测步骤写入 README）。
- [ ] MainActivity 注入 `QidiSecureStore`，页面可访问。
- [ ] 解密失败返回 null 并清理。

### Mobile

- [ ] 深链接 `p=` 触发 `/pair`，成功后用 token 连接，不发 `k=`。
- [ ] 兑换失败显示错误，不建立 WS、不覆盖旧 token。
- [ ] 成功后 hash 中 `p` 被清除。
- [ ] 优先用 `QidiSecureStore`，无桥时回落 localStorage。
- [ ] 安全存储有 token 时启动自动预填。
- [ ] `node --test mobile/test/*.test.js` 全绿（现有 197 条不得回退）。

## 4. 共同约束

- 不新增 Rust/Android 依赖。
- 编码手不得 git commit、不得派子代理。
- 每个数字/结论附真实命令输出。
- 两处 Linux 基线修复仅用于测试，不得进入提交。
