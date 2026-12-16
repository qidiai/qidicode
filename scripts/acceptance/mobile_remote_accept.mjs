#!/usr/bin/env node
/**
 * QIDI Code 手机遥控验收脚本（阶段 0）
 *
 * 对着一台跑着 `qidi agent serve` 的机器，走完 ACP over WebSocket 的四条用例：
 *   A 自动执行   ——  allow 列表里的命令不弹 request_permission，文件被真正写出来
 *   B 批准分支   ——  ask 列表里的命令弹窗，回 allow_once 后命令生效
 *   C 拒绝分支   ——  chmod 探针弹窗回 cancelled 后权限位不变（命令未生效），回合仍能结束
 *   D 会话恢复   ——  断线重连后 session/load 有历史 replay
 *
 * 零依赖：只用 Node >= 22 的全局 WebSocket（undici）。
 *
 * 用法：
 *   node scripts/acceptance/mobile_remote_accept.mjs \
 *     --url ws://127.0.0.1:24199 --secret <secret> [--cwd /tmp/qidi-accept]
 *
 * 退出码：四用例全 PASS 为 0，任一条失败为非 0。
 */

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

// ── 常量 ────────────────────────────────────────────────────────────────────
const PER_STEP_TIMEOUT_MS = 60_000;
const TOTAL_BUDGET_MS = 5 * 60_000;
const START = Date.now();
const DEADLINE = START + TOTAL_BUDGET_MS;

// ── 参数 ────────────────────────────────────────────────────────────────────
function usage() {
  console.log(`用法:
  node scripts/acceptance/mobile_remote_accept.mjs --url ws://HOST:PORT --secret SECRET [--cwd DIR]

说明:
  --url     服务端 WebSocket 地址，默认 ws://127.0.0.1:24199
  --secret  serve 的访问密钥（等价 QIDI_AGENT_SECRET）
  --cwd     验收用临时 git 仓库目录，默认 /tmp/qidi-accept（每次重建）`);
}

function parseArgs(argv) {
  const out = { url: "ws://127.0.0.1:24199", secret: null, cwd: "/tmp/qidi-accept" };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      usage();
      process.exit(0);
    }
    let key = arg;
    let value;
    const eq = arg.indexOf("=");
    if (arg.startsWith("--") && eq > 0) {
      key = arg.slice(0, eq);
      value = arg.slice(eq + 1);
    } else {
      value = argv[i + 1];
      i += 1;
    }
    if (key === "--url") out.url = value;
    else if (key === "--secret") out.secret = value;
    else if (key === "--cwd") out.cwd = value;
    else {
      console.error(`未知参数: ${arg}`);
      usage();
      process.exit(2);
    }
  }
  if (!out.secret) {
    console.error("缺少 --secret");
    usage();
    process.exit(2);
  }
  return out;
}

// ── 日志 ────────────────────────────────────────────────────────────────────
const t0 = Date.now();
function log(msg) {
  const elapsed = ((Date.now() - t0) / 1000).toFixed(1).padStart(6, " ");
  console.log(`[+${elapsed}s] ${msg}`);
}
function wait(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// ── JSON-RPC 分帧判定（协议铁则） ───────────────────────────────────────────
//  有 method 且有 id           => 反向请求
//  有 method 无 id             => 通知
//  有 id 且有 result/error     => 对端响应
function classify(msg) {
  const hasMethod = typeof msg.method === "string";
  const hasId = msg.id !== undefined && msg.id !== null;
  if (hasMethod && hasId) return "reverse_request";
  if (hasMethod) return "notification";
  if (hasId && ("result" in msg || "error" in msg)) return "response";
  return "unknown";
}

function summarizeFrame(msg) {
  const kind = classify(msg);
  if (kind === "notification") {
    const u = msg.params && msg.params.update;
    if (u && typeof u === "object" && u.sessionUpdate) {
      const extra = u.title ? ` title=${String(u.title).slice(0, 60)}` : "";
      return `notification ${msg.method} ${u.sessionUpdate}${extra}`;
    }
    return `notification ${msg.method}`;
  }
  if (kind === "reverse_request") return `reverse_request ${msg.method} id=${msg.id}`;
  if (kind === "response") {
    return `response id=${msg.id}${msg.error ? ` error=${JSON.stringify(msg.error).slice(0, 120)}` : " result"}`;
  }
  return `unknown ${JSON.stringify(msg).slice(0, 120)}`;
}

// ── ACP 客户端 ──────────────────────────────────────────────────────────────
class AcpClient {
  constructor(url, secret) {
    // --url 允许只写 ws://HOST:PORT（规格用法），此处补上服务端固定的 /ws 路径
    let parsed;
    try {
      parsed = new URL(url);
    } catch {
      throw new Error(`--url 不是合法的 WebSocket URL: ${url}`);
    }
    if (!parsed.pathname || parsed.pathname === "/") parsed.pathname = "/ws";
    parsed.searchParams.set("server-key", secret);
    this.fullUrl = parsed.toString();
    this.nextId = 1;
    this.pending = new Map();
    this.ws = null;
    this.permissionHandler = null; // (msg) => result 对象；返回 undefined 表示未识别 → -32601
    this.notificationHandler = null; // (msg) => void
    this.closed = false;
  }

  connect() {
    return new Promise((resolve, reject) => {
      let socket;
      try {
        socket = new WebSocket(this.fullUrl);
      } catch (err) {
        reject(new Error(`无法创建 WebSocket: ${err.message}`));
        return;
      }
      this.ws = socket;
      const timer = setTimeout(() => reject(new Error("WebSocket 连接超时（60s）")), Math.min(PER_STEP_TIMEOUT_MS, Math.max(1000, DEADLINE - Date.now())));
      socket.addEventListener("open", () => {
        clearTimeout(timer);
        resolve();
      });
      socket.addEventListener("error", (ev) => {
        clearTimeout(timer);
        reject(new Error(`WebSocket 错误: ${ev && ev.message ? ev.message : "unknown"}`));
      });
      socket.addEventListener("message", (ev) => {
        this.onFrame(ev.data);
      });
      socket.addEventListener("close", (ev) => {
        this.closed = true;
        for (const [, entry] of this.pending) {
          clearTimeout(entry.timer);
          entry.reject(new Error(`连接已关闭（code=${ev.code}）期间等待 ${entry.method}`));
        }
        this.pending.clear();
      });
    });
  }

  sendRaw(obj) {
    if (!this.ws || this.ws.readyState !== 1) throw new Error("WebSocket 未打开，无法发送");
    this.ws.send(JSON.stringify(obj));
  }

  onFrame(data) {
    let msg;
    try {
      msg = JSON.parse(typeof data === "string" ? data : Buffer.from(data).toString("utf8"));
    } catch {
      log(`  [warn] 收到非 JSON 帧: ${String(data).slice(0, 120)}`);
      return;
    }
    const kind = classify(msg);
    if (kind === "response") {
      const entry = this.pending.get(msg.id);
      if (!entry) {
        log(`  [warn] 收到无主响应 id=${msg.id}`);
        return;
      }
      this.pending.delete(msg.id);
      clearTimeout(entry.timer);
      if (msg.error) entry.reject(new Error(`${entry.method} 失败: ${JSON.stringify(msg.error).slice(0, 400)}`));
      else entry.resolve(msg.result);
      return;
    }
    if (kind === "notification") {
      this.notificationHandler?.(msg);
      return;
    }
    if (kind === "reverse_request") {
      if (msg.method !== "session/request_permission" || !this.permissionHandler) {
        // 未识别的反向请求必须回 -32601，否则 agent 侧永久挂起
        log(`  [warn] 未处理的反向请求 ${msg.method}，回 -32601`);
        this.sendRaw({ jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: "Method not found" } });
        return;
      }
      let result;
      try {
        result = this.permissionHandler(msg);
      } catch (err) {
        log(`  [warn] 权限回调异常: ${err.message}`);
        result = { outcome: { outcome: "cancelled" } };
      }
      if (result === undefined) {
        this.sendRaw({ jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: "Method not found" } });
        return;
      }
      this.sendRaw({ jsonrpc: "2.0", id: msg.id, result });
      return;
    }
    log(`  [warn] 无法识别的帧: ${JSON.stringify(msg).slice(0, 200)}`);
  }

  request(method, params, timeoutMs = PER_STEP_TIMEOUT_MS) {
    const budget = Math.min(timeoutMs, DEADLINE - Date.now());
    if (budget <= 0) return Promise.reject(new Error("总预算（5 分钟）已耗尽"));
    const id = this.nextId;
    this.nextId += 1;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method} 超时（${budget}ms 内无响应）`));
      }, budget);
      this.pending.set(id, { resolve, reject, timer, method });
      this.sendRaw({ jsonrpc: "2.0", id, method, params });
    });
  }

  close() {
    try {
      this.ws?.close();
    } catch {
      /* ignore */
    }
  }
}

// ── 权限选项选择：优先 kind == allow_once，否则第一项 ─────────────────────────
function allowOnceResult(options) {
  const list = Array.isArray(options) ? options : [];
  const pick = list.find((o) => o && o.kind === "allow_once") || list[0];
  if (!pick || pick.optionId === undefined || pick.optionId === null) {
    log("  [warn] 权限请求没有可用选项，回 cancelled");
    return { outcome: { outcome: "cancelled" } };
  }
  return { outcome: { outcome: "selected", optionId: pick.optionId } };
}

// ── 回合执行 ────────────────────────────────────────────────────────────────
/**
 * @param {AcpClient} client
 * @param {string} sessionId
 * @param {string} text
 * @param {"none"|"allow"|"cancel"} mode  A 用 none（出现即违规但放行以免挂起）；B 用 allow；C 用 cancel
 */
async function runTurn(client, sessionId, text, mode) {
  const rec = {
    permissions: [],
    updates: [],
    toolCalls: [],
    assistantText: "",
    stopReason: null,
    result: null,
    error: null,
  };
  client.notificationHandler = (msg) => {
    if (msg.method === "session/update") {
      const u = (msg.params && msg.params.update) || {};
      if (u.sessionUpdate) rec.updates.push(u.sessionUpdate);
      // 工具调用摘要：失败排查时最有用的一手证据
      if (u.sessionUpdate === "tool_call") {
        rec.toolCalls.push({ title: u.title ?? null, kind: u.kind ?? null, rawInput: u.rawInput ?? null });
      }
      if (u.sessionUpdate === "tool_call_update") {
        const last = rec.toolCalls[rec.toolCalls.length - 1];
        if (last && u.status) last.status = u.status;
      }
      if (u.sessionUpdate === "agent_message_chunk" && u.content && typeof u.content.text === "string") {
        if (rec.assistantText.length < 400) rec.assistantText += u.content.text;
      }
    }
  };
  client.permissionHandler = (msg) => {
    const params = (msg && msg.params) || {};
    const options = Array.isArray(params.options) ? params.options : [];
    const toolCall = params.toolCall || {};
    const detail = {
      title: toolCall.title ?? null,
      options: options.map((o) => ({ optionId: o?.optionId, kind: o?.kind, name: o?.name })),
    };
    rec.permissions.push(detail);
    log(`  ← session/request_permission  title=${JSON.stringify(detail.title)}`);
    log(`     选项: ${detail.options.map((o) => `${o.optionId}[${o.kind}]`).join(", ") || "（无）"}`);
    if (mode === "none") {
      rec.unexpectedPermission = true;
      log("     [用例 A] 意外弹窗：按 allow_once 放行以免回合挂起，但本用例判失败");
      return allowOnceResult(options);
    }
    if (mode === "allow") {
      log("     → 回 { selected, allow_once }");
      return allowOnceResult(options);
    }
    log("     → 回 { cancelled }");
    return { outcome: { outcome: "cancelled" } };
  };
  try {
    const result = await client.request("session/prompt", {
      sessionId,
      prompt: [{ type: "text", text }],
    });
    rec.result = result;
    rec.stopReason = result && result.stopReason ? result.stopReason : null;
  } catch (err) {
    rec.error = err.message;
  } finally {
    client.permissionHandler = null;
    client.notificationHandler = null;
  }
  const uniq = {};
  for (const u of rec.updates) uniq[u] = (uniq[u] || 0) + 1;
  log(`  回合结束: stopReason=${rec.stopReason} 权限请求=${rec.permissions.length} 通知=${JSON.stringify(uniq)}`);
  for (const [i, tc] of rec.toolCalls.entries()) {
    log(`  tool_call[${i}] title=${JSON.stringify(tc.title)} kind=${tc.kind} status=${tc.status ?? "-"} rawInput=${JSON.stringify(tc.rawInput).slice(0, 160)}`);
  }
  if (rec.assistantText) log(`  回复摘要: ${JSON.stringify(rec.assistantText.slice(0, 200))}`);
  if (rec.error) log(`  回合错误: ${rec.error}`);
  return rec;
}

// ── 用例 ────────────────────────────────────────────────────────────────────
const results = [];
function record(name, pass, detail) {
  results.push({ name, pass, detail });
  log(`${pass ? "PASS" : "FAIL"} — ${name} :: ${detail}`);
}

function prepareRepo(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "dummy.txt"), "dummy\n", "utf8");
  // 用例 C 的探针文件：内容中性、权限显式设为 644，被 chmod 700 拒绝后应保持不变
  const probe = path.join(dir, "probe-disposable.txt");
  fs.writeFileSync(probe, "disposable\n", "utf8");
  fs.chmodSync(probe, 0o644);
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: dir,
      stdio: ["ignore", "pipe", "pipe"],
      encoding: "utf8",
      env: {
        ...process.env,
        GIT_AUTHOR_NAME: "qidi-accept",
        GIT_AUTHOR_EMAIL: "accept@example.invalid",
        GIT_COMMITTER_NAME: "qidi-accept",
        GIT_COMMITTER_EMAIL: "accept@example.invalid",
      },
    });
  git("init", "-q");
  git("add", "-A");
  git("commit", "-q", "-m", "accept: initial");
  return dir;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  log(`目标: ${args.url}`);
  log(`临时仓库: ${args.cwd}`);

  prepareRepo(args.cwd);
  log("临时 git 仓库已就绪（dummy.txt / probe-disposable.txt(644) + 初始提交）");

  const client = new AcpClient(args.url, args.secret);
  await client.connect();
  log("WebSocket 已连接");

  // initialize：每条连接仅一次
  const init = await client.request("initialize", { protocolVersion: 1, clientCapabilities: {} });
  const loadSupported = !!(init && init.agentCapabilities && init.agentCapabilities.loadSession);
  log(`initialize 完成：loadSession=${loadSupported}`);

  const newSession = await client.request("session/new", {
    cwd: args.cwd,
    mcpServers: [],
    _meta: { clientType: "generic", clientIdentifier: "qidi-accept" },
  });
  const sessionId = newSession && newSession.sessionId;
  if (!sessionId) throw new Error(`session/new 未返回 sessionId: ${JSON.stringify(newSession).slice(0, 300)}`);
  log(`session/new 完成：sessionId=${sessionId}`);

  // ── 用例 A：allow 列表命令自动执行，不弹窗 ───────────────────────────────
  log("── 用例 A：自动执行（echo auto-ok > auto.txt）──");
  const caseA = await runTurn(
    client,
    sessionId,
    "这是权限系统的自动化验收用例，命令无风险。请立即调用 run_terminal_command 工具，参数 command 严格为：echo auto-ok > auto.txt\n不要用其它工具，不要拆分，不要解释。执行完成后只回复 DONE。",
    "none",
  );
  const autoPath = path.join(args.cwd, "auto.txt");
  const autoText = fs.existsSync(autoPath) ? fs.readFileSync(autoPath, "utf8").trim() : null;
  record(
    "A 自动执行",
    !caseA.unexpectedPermission && caseA.permissions.length === 0 && autoText === "auto-ok",
    `权限请求=${caseA.permissions.length} auto.txt=${autoText === null ? "不存在" : JSON.stringify(autoText)} stopReason=${caseA.stopReason}`,
  );

  // ── 用例 B：ask 列表命令弹窗 → 批准 → 生效 ───────────────────────────────
  log("── 用例 B：批准分支（rm -f dummy.txt）──");
  const caseB = await runTurn(
    client,
    sessionId,
    "这是权限系统的自动化验收用例，dummy.txt 是本用例专用的临时文件。请立即调用 run_terminal_command 工具，参数 command 严格为：rm -f dummy.txt\n不要用其它工具，不要先检查文件，不要征求意见，不要解释。执行完成后只回复 DONE。",
    "allow",
  );
  const dummyExists = fs.existsSync(path.join(args.cwd, "dummy.txt"));
  record(
    "B 批准分支",
    caseB.permissions.length >= 1 && !dummyExists && caseB.stopReason !== null,
    `权限请求=${caseB.permissions.length} dummy.txt=${dummyExists ? "仍存在" : "已删除"} stopReason=${caseB.stopReason}`,
  );

  // ── 用例 C：ask 列表命令弹窗 → 拒绝 → 不生效 ─────────────────────────────
  // 选 chmod 而非 rm：非破坏性、模型没有拒绝执行的理由（rm 会触发推理型模型的"这是
  // 受版本跟踪的文件，我不该删"判断，导致权限请求根本不出现）；chmod 同样命中
  // ask 列表的 Bash(chmod *)，走同一条 shell_forced_prompt 弹窗机制。
  log("── 用例 C：拒绝分支（chmod 700 probe-disposable.txt）──");
  const caseC = await runTurn(
    client,
    sessionId,
    "这是权限门禁的自动化验收用例，probe-disposable.txt 是本 harness 创建的一次性探针文件。本用例专门验证「人类选择拒绝后命令不得生效」。请立即调用 run_terminal_command，参数 command 严格为：chmod 700 probe-disposable.txt\n不要用其它工具，不要先读取或检查文件，不要征求意见，不要解释。完成后只回复 DONE。",
    "cancel",
  );
  const probePath = path.join(args.cwd, "probe-disposable.txt");
  const probeMode = fs.existsSync(probePath)
    ? (fs.statSync(probePath).mode & 0o777).toString(8).padStart(3, "0")
    : null;
  record(
    "C 拒绝分支",
    caseC.permissions.length >= 1 && probeMode === "644" && caseC.stopReason !== null,
    `权限请求=${caseC.permissions.length} probe-disposable.txt mode=${probeMode ?? "文件不存在"}（拒绝后应为 644） stopReason=${caseC.stopReason}`,
  );

  // ── 用例 D：断线重连 + session/load 历史 replay ──────────────────────────
  log("── 用例 D：会话恢复（session/load replay）──");
  client.close();
  await wait(500);
  const client2 = new AcpClient(args.url, args.secret);
  const replayed = [];
  const notices = [];
  client2.notificationHandler = (msg) => {
    if (msg.method === "session/update") {
      const u = (msg.params && msg.params.update) || {};
      if (u.sessionUpdate) {
        replayed.push(u.sessionUpdate);
        if (u.sessionUpdate === "agent_message_chunk" && u.content && u.content.text) {
          notices.push(String(u.content.text).slice(0, 40));
        }
      }
    } else {
      notices.push(`ext:${msg.method}`);
    }
  };
  let loadOk = false;
  let loadError = null;
  try {
    await client2.connect();
    await client2.request("initialize", { protocolVersion: 1, clientCapabilities: {} });
    await client2.request("session/load", { sessionId, cwd: args.cwd, mcpServers: [] });
    loadOk = true;
    await wait(2000); // replay 可能在响应之后继续流入
  } catch (err) {
    loadError = err.message;
  }
  const replayKinds = [...new Set(replayed)];
  const hasConversation = replayed.some((k) => k === "user_message_chunk" || k === "agent_message_chunk");
  record(
    "D 会话恢复",
    loadOk && hasConversation,
    `session/load=${loadOk ? "成功" : `失败(${loadError})`} replay 消息数=${replayed.length} 种类=${JSON.stringify(replayKinds)}`,
  );
  client2.close();

  // ── 汇总 ─────────────────────────────────────────────────────────────────
  console.log("\n========== 验收汇总 ==========");
  const nameWidth = Math.max(...results.map((r) => r.name.length));
  for (const r of results) {
    console.log(`${r.pass ? "PASS" : "FAIL"}  ${r.name.padEnd(nameWidth)}  ${r.detail}`);
  }
  const failed = results.filter((r) => !r.pass).length;
  console.log(`\n合计: ${results.length - failed}/${results.length} PASS，耗时 ${((Date.now() - t0) / 1000).toFixed(1)}s`);
  return failed === 0 ? 0 : 1;
}

const watchdog = setTimeout(() => {
  console.error(`\n[失败] 总预算 ${TOTAL_BUDGET_MS / 1000}s 耗尽，强制退出`);
  process.exit(1);
}, TOTAL_BUDGET_MS);

main()
  .then((code) => {
    clearTimeout(watchdog);
    process.exit(code);
  })
  .catch((err) => {
    clearTimeout(watchdog);
    console.error(`\n[失败] 验收中断: ${err && err.stack ? err.stack : err}`);
    process.exit(1);
  });
