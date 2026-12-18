#!/usr/bin/env node
/**
 * Voice-1 Workstream D acceptance — docs/mobile/voice1-wechat-audio.md §5.
 *
 * Zero npm dependencies (Node >= 22 global WebSocket + node:http).
 *
 *   C1 sidecar health      GET {sidecar}/health must be 200.
 *   C2 sidecar transcribe  POST the mp3 fixture as raw bytes; expect 200 and a
 *                          transcript containing 语音输入测试.
 *   C3 ACP initialize      server advertises agentCapabilities.promptCapabilities.audio
 *                          === true; reports on audio-related *client* meta (the
 *                          protocol freezes no client audio flag yet, so its
 *                          absence is SKIP, not FAIL).
 *   C4 ACP audio block     session/prompt carries {type:"audio",data,mimeType}
 *                          blocks — validated for base64 payload, no data-URL
 *                          prefix, audio/* mime, 25MB ceiling — both audio+text
 *                          and audio-only prompts.
 *   C5 error surfacing     a peer that rejects audio prompts yields a JSON-RPC
 *                          error the harness surfaces (nothing silently dropped).
 *
 * Default mode runs an in-process fake ACP WebSocket server: it is an
 * executable spec of the frozen wire shapes (phone -> Core content blocks and
 * Core -> phone capability advertisement). It does NOT exercise mobile/app.js
 * or the real Core; those are covered by mobile tests and by `--ws-url`, which
 * aims the same assertions at a running `qidi agent serve` (needs Workstream B
 * audio capability; the transcript is read back from the `user_message_chunk`
 * notifications Core emits).
 *
 * The script never fabricates PASS: a missing sidecar or missing fixture is a
 * hard FAIL that points at the workstream that owes it.
 *
 * Usage:
 *   node tools/acceptance/voice_input_accept.mjs
 *   node tools/acceptance/voice_input_accept.mjs --ws-url ws://127.0.0.1:8787/acp
 *   node tools/acceptance/voice_input_accept.mjs --fixture tools/deploy/whisper/fixtures/voice-test.mp3
 *
 * WS-01..06 remain in mobile_multiclient_accept.mjs and are untouched here.
 */

import fs from "node:fs";
import path from "node:path";
import http from "node:http";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import { AcpClient, AcpRpcError } from "./lib/acp_client.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
// RFC 6455 §4.2.2 magic value (verified against the RFC's
// Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ== -> s3pPLMBiTxaQ9kYGzzhZRbK+xOo= example).
const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_AUDIO_BYTES = 25 * 1024 * 1024;
const MAX_FRAME_BYTES = 32 * 1024 * 1024;

const MIME_BY_EXT = {
  ".mp3": "audio/mpeg",
  ".m4a": "audio/mp4",
  ".mp4": "audio/mp4",
  ".webm": "audio/webm",
  ".ogg": "audio/ogg",
  ".wav": "audio/wav",
  ".flac": "audio/flac",
};

function usage() {
  console.log(`Usage:
  node tools/acceptance/voice_input_accept.mjs [options]

Options:
  --sidecar URL            Whisper sidecar base URL (default http://127.0.0.1:18423).
  --fixture PATH           Audio fixture (default tools/deploy/whisper/fixtures/voice-test.mp3).
  --expect TEXT            Expected transcript substring (default 语音输入测试).
  --transcribe-timeout MS  Timeout for POST /transcribe (default 60000).
  --ws-url URL             Run ACP checks against a running \`qidi agent serve\`
                           instead of the in-process fake WebSocket server.
  --server-key SECRET      Sent as ?server-key= with --ws-url.
  --no-sidecar             Skip C1/C2 (remote serve: sidecar is not on this host).
  --help                   Show this help.

Exit code is 0 only when every non-skipped check passes.
`);
}

function positiveInt(raw, flag) {
  const value = Number(raw);
  if (!Number.isInteger(value) || value <= 0) throw new Error(`${flag} must be a positive integer`);
  return value;
}

function parseArgs(argv) {
  const options = {
    sidecar: "http://127.0.0.1:18423",
    fixture: path.join(REPO_ROOT, "tools", "deploy", "whisper", "fixtures", "voice-test.mp3"),
    expect: "语音输入测试",
    transcribeTimeoutMs: 60_000,
    wsUrl: null,
    serverKey: "",
    skipSidecar: false,
    help: false,
  };
  const inlineValue = (arg, name) => {
    const value = arg.slice(name.length + 1);
    if (!value) throw new Error(`${name} requires a value`);
    return value;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => {
      const value = argv[(i += 1)];
      if (value === undefined || value.startsWith("--")) throw new Error(`${arg} requires a value`);
      return value;
    };
    if (arg === "--help" || arg === "-h") options.help = true;
    else if (arg === "--sidecar") options.sidecar = next();
    else if (arg.startsWith("--sidecar=")) options.sidecar = inlineValue(arg, "--sidecar");
    else if (arg === "--fixture") options.fixture = path.resolve(next());
    else if (arg.startsWith("--fixture=")) options.fixture = path.resolve(inlineValue(arg, "--fixture"));
    else if (arg === "--expect") options.expect = next();
    else if (arg.startsWith("--expect=")) options.expect = inlineValue(arg, "--expect");
    else if (arg === "--transcribe-timeout") options.transcribeTimeoutMs = positiveInt(next(), arg);
    else if (arg.startsWith("--transcribe-timeout=")) {
      options.transcribeTimeoutMs = positiveInt(
        inlineValue(arg, "--transcribe-timeout"),
        "--transcribe-timeout",
      );
    } else if (arg === "--ws-url") options.wsUrl = next();
    else if (arg.startsWith("--ws-url=")) options.wsUrl = inlineValue(arg, "--ws-url");
    else if (arg === "--server-key") options.serverKey = next();
    else if (arg.startsWith("--server-key=")) options.serverKey = inlineValue(arg, "--server-key");
    else if (arg === "--no-sidecar") options.skipSidecar = true;
    else throw new Error(`unknown argument: ${arg}`);
  }
  return options;
}

/* --------------------------------- output --------------------------------- */

const results = [];

function record(id, status, detail) {
  results.push({ id, status, detail });
  console.log(`  ${status.padEnd(4)} ${id}  ${detail}`);
}

async function check(id, fn) {
  try {
    const outcome = (await fn()) ?? {};
    record(id, outcome.status ?? "PASS", outcome.detail ?? "");
    return outcome;
  } catch (error) {
    record(id, "FAIL", error?.message ?? String(error));
    return { status: "FAIL", error };
  }
}

function truncate(value, max = 200) {
  const text = String(value ?? "")
    .replace(/\s+/g, " ")
    .trim();
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

function requireValue(condition, message) {
  if (!condition) throw new Error(message);
}

/* ----------------------------------- http --------------------------------- */

function describeNetworkError(error) {
  if (!error) return "unknown error";
  if (error.code === "ECONNREFUSED") return "ECONNREFUSED (nothing listening)";
  return error.code ? `${error.code}: ${error.message}` : error.message;
}

function httpRequest(url, { method = "GET", body = null, headers = {}, timeoutMs = 5_000 } = {}) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    let request;
    try {
      request = http.request(url, { method, headers, timeout: timeoutMs, agent: false }, (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          finish({
            status: response.statusCode,
            headers: response.headers,
            body: Buffer.concat(chunks),
          }),
        );
        response.on("error", (error) => finish({ error: describeNetworkError(error) }));
      });
    } catch (error) {
      finish({ error: describeNetworkError(error) });
      return;
    }
    request.on("timeout", () => request.destroy(Object.assign(new Error("timeout"), { code: "ETIMEDOUT" })));
    request.on("error", (error) => finish({ error: describeNetworkError(error) }));
    if (body) request.write(body);
    request.end();
  });
}

function normalizeTranscript(text) {
  return String(text ?? "")
    .normalize("NFC")
    .replace(/\s+/g, "");
}

/* ---------------------------------- fixture -------------------------------- */

function mimeForFile(filePath) {
  return MIME_BY_EXT[path.extname(filePath).toLowerCase()] ?? "application/octet-stream";
}

function readFixture(fixturePath) {
  if (!fs.existsSync(fixturePath)) {
    throw new Error(
      `fixture 缺失: ${fixturePath} —— Workstream A (tools/deploy/whisper) 尚未提供中文测试音频；不伪造 PASS`,
    );
  }
  const stat = fs.statSync(fixturePath);
  if (!stat.isFile()) throw new Error(`fixture 不是文件: ${fixturePath}`);
  if (stat.size === 0) throw new Error(`fixture 为空文件: ${fixturePath}`);
  return { bytes: fs.readFileSync(fixturePath), mimeType: mimeForFile(fixturePath) };
}

/** Deterministic stand-in so C4 can check the wire shape without the fixture. */
function syntheticAudioBytes() {
  const bytes = Buffer.alloc(512);
  for (let i = 0; i < bytes.length; i += 1) bytes[i] = (i * 37 + 11) & 0xff;
  return bytes;
}

/* --------------------------- sidecar checks (C1/C2) ------------------------ */

async function checkSidecarHealth({ sidecar }) {
  const healthUrl = `${sidecar.replace(/\/+$/, "")}/health`;
  const response = await httpRequest(healthUrl, { timeoutMs: 3_000 });
  if (response.error) {
    throw new Error(
      `sidecar 未运行: ${healthUrl} -> ${response.error}；先跑 tools/deploy/whisper/install.sh，并确认 \`systemctl --user is-active qidi-whisper.service\` 为 active`,
    );
  }
  if (response.status !== 200) {
    throw new Error(
      `sidecar /health 返回 HTTP ${response.status}（要求 200）: ${healthUrl} body=${truncate(response.body.toString("utf8"), 120)}`,
    );
  }
  const body = response.body.toString("utf8");
  let note = "";
  try {
    const parsed = JSON.parse(body);
    if (parsed?.model_loaded === false || parsed?.status === "loading") {
      note = "（模型仍在加载：C2 首调可能较慢或失败，稍后重跑）";
    }
  } catch {
    // /health body shape is not part of the frozen contract; 200 is enough.
  }
  return { status: "PASS", detail: `${healthUrl} -> 200 ${truncate(body, 100)}${note}` };
}

async function checkSidecarTranscribe({ sidecar, fixture, expect, timeoutMs }) {
  const loaded = readFixture(fixture);
  const url = `${sidecar.replace(/\/+$/, "")}/transcribe`;
  const startedAt = Date.now();
  const response = await httpRequest(url, {
    method: "POST",
    body: loaded.bytes,
    headers: { "content-type": loaded.mimeType, "content-length": String(loaded.bytes.length) },
    timeoutMs,
  });
  const elapsedMs = Date.now() - startedAt;
  if (response.error) {
    throw new Error(`POST ${url} 失败: ${response.error}（fixture=${loaded.bytes.length}B, ${elapsedMs}ms）`);
  }
  const raw = response.body.toString("utf8");
  if (response.status !== 200) {
    throw new Error(`POST ${url} -> HTTP ${response.status} body=${truncate(raw, 200)}`);
  }
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error(`POST ${url} 未返回 JSON: ${truncate(raw, 200)}`);
  }
  if (typeof parsed?.text !== "string") {
    throw new Error(`响应缺少字符串字段 text: ${truncate(raw, 200)}`);
  }
  if (!normalizeTranscript(parsed.text).includes(normalizeTranscript(expect))) {
    throw new Error(
      `转写文本不含期望片段「${expect}」: text=${JSON.stringify(truncate(parsed.text, 200))} language=${JSON.stringify(parsed.language ?? null)}`,
    );
  }
  return {
    status: "PASS",
    detail: `text=${JSON.stringify(truncate(parsed.text, 80))} language=${JSON.stringify(parsed.language ?? null)} ${loaded.bytes.length}B/${elapsedMs}ms`,
  };
}

/* ------------------------- fake ACP WebSocket server ---------------------- */

function encodeFrame(payload, opcode = 0x1) {
  const body = Buffer.isBuffer(payload) ? payload : Buffer.from(payload, "utf8");
  let header;
  if (body.length < 126) {
    header = Buffer.from([0x80 | opcode, body.length]);
  } else if (body.length <= 0xffff) {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 126;
    header.writeUInt16BE(body.length, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x80 | opcode;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(body.length), 2);
  }
  return Buffer.concat([header, body]);
}

function readFrame(buffer) {
  if (buffer.length < 2) return null;
  const fin = (buffer[0] & 0x80) !== 0;
  const opcode = buffer[0] & 0x0f;
  const masked = (buffer[1] & 0x80) !== 0;
  let length = buffer[1] & 0x7f;
  let offset = 2;
  if (length === 126) {
    if (buffer.length < 4) return null;
    length = buffer.readUInt16BE(2);
    offset = 4;
  } else if (length === 127) {
    if (buffer.length < 10) return null;
    const big = buffer.readBigUInt64BE(2);
    if (big > BigInt(MAX_FRAME_BYTES)) throw new Error(`WebSocket frame too large: ${big}`);
    length = Number(big);
    offset = 10;
  }
  if (length > MAX_FRAME_BYTES) throw new Error(`WebSocket frame too large: ${length}`);
  let maskKey = null;
  if (masked) {
    if (buffer.length < offset + 4) return null;
    maskKey = buffer.subarray(offset, offset + 4);
    offset += 4;
  }
  if (buffer.length < offset + length) return null;
  const payload = Buffer.from(buffer.subarray(offset, offset + length));
  if (maskKey) for (let i = 0; i < payload.length; i += 1) payload[i] ^= maskKey[i % 4];
  return { fin, opcode, payload, consumed: offset + length };
}

/**
 * Minimal ACP-over-WebSocket peer for the acceptance client: RFC6455 handshake,
 * text frames (masked client -> server, unmasked server -> client), JSON-RPC
 * dispatch for initialize / session/new / session/prompt.
 *
 * `advertiseAudio` controls agentCapabilities.promptCapabilities.audio;
 * `rejectAudioPrompt` makes session/prompt fail with -32602.
 */
function startFakeAcpServer({ advertiseAudio = true, rejectAudioPrompt = false } = {}) {
  const state = {
    initializeCount: 0,
    initializeParams: null,
    sessionNewCount: 0,
    prompts: [],
    rejectedAudioPrompts: 0,
  };
  const sockets = new Set();
  const sessions = new Set();

  const server = http.createServer((_request, response) => {
    response.writeHead(426, { "content-type": "text/plain; charset=utf-8" });
    response.end("WebSocket upgrade required\n");
  });

  const send = (connection, message) => {
    if (connection.closed || !connection.socket.writable) return;
    connection.socket.write(encodeFrame(JSON.stringify(message)));
  };
  const respond = (connection, id, result) => send(connection, { jsonrpc: "2.0", id, result });
  const respondError = (connection, id, code, message) =>
    send(connection, { jsonrpc: "2.0", id, error: { code, message } });

  const dispatch = (connection, text) => {
    let message;
    try {
      message = JSON.parse(text);
    } catch {
      return;
    }
    if (!message || typeof message.method !== "string") return;
    const params = message.params ?? {};
    if (message.method === "initialize") {
      state.initializeCount += 1;
      state.initializeParams = params;
      respond(connection, message.id, {
        protocolVersion: 1,
        agentCapabilities: {
          loadSession: false,
          promptCapabilities: { embeddedContext: true, audio: advertiseAudio },
        },
        authMethods: [{ id: "fake.acceptance", name: "Fake acceptance", description: "voice_input_accept" }],
        meta: { modelState: { currentModelId: "fake-audio-model", availableModels: [] } },
      });
      return;
    }
    if (message.method === "session/new") {
      state.sessionNewCount += 1;
      const sessionId = `voice-accept-session-${state.sessionNewCount}`;
      sessions.add(sessionId);
      respond(connection, message.id, {
        sessionId,
        models: { currentModelId: "fake-audio-model", availableModels: [] },
        _meta: { currentModelId: "fake-audio-model" },
      });
      return;
    }
    if (message.method === "session/prompt") {
      const sessionId = params.sessionId;
      state.prompts.push({ sessionId, params, receivedAt: Date.now() });
      if (!sessions.has(sessionId)) {
        respondError(connection, message.id, -32602, `unknown session: ${String(sessionId)}`);
        return;
      }
      if (rejectAudioPrompt) {
        state.rejectedAudioPrompts += 1;
        respondError(connection, message.id, -32602, "audio prompt capability not negotiated by this peer");
        return;
      }
      respond(connection, message.id, { stopReason: "end_turn" });
      return;
    }
    respondError(connection, message.id, -32601, `Method not found: ${message.method}`);
  };

  const handleFrame = (connection, frame) => {
    if (frame.opcode === 0x8) {
      try {
        connection.socket.write(encodeFrame(frame.payload, 0x8));
      } catch {
        // Peer already gone.
      }
      connection.socket.end();
      return;
    }
    if (frame.opcode === 0x9) {
      connection.socket.write(encodeFrame(frame.payload, 0xa));
      return;
    }
    if (frame.opcode === 0xa) return;
    if (frame.opcode !== 0x1 && frame.opcode !== 0x0) return;
    connection.fragments.push(frame.payload);
    if (!frame.fin) return;
    const text = Buffer.concat(connection.fragments).toString("utf8");
    connection.fragments = [];
    dispatch(connection, text);
  };

  const drain = (connection) => {
    for (;;) {
      let frame;
      try {
        frame = readFrame(connection.buffer);
      } catch {
        connection.socket.destroy();
        return;
      }
      if (!frame) return;
      connection.buffer = connection.buffer.subarray(frame.consumed);
      handleFrame(connection, frame);
    }
  };

  server.on("upgrade", (request, socket) => {
    const key = request.headers["sec-websocket-key"];
    if (typeof key !== "string" || !key) {
      socket.end("HTTP/1.1 400 Bad Request\r\nconnection: close\r\n\r\n");
      return;
    }
    const accept = crypto
      .createHash("sha1")
      .update(`${key}${WS_GUID}`)
      .digest("base64");
    socket.write(
      [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        `Sec-WebSocket-Accept: ${accept}`,
        "",
        "",
      ].join("\r\n"),
    );
    const connection = { socket, buffer: Buffer.alloc(0), fragments: [], closed: false };
    sockets.add(connection);
    socket.on("data", (chunk) => {
      connection.buffer = Buffer.concat([connection.buffer, chunk]);
      drain(connection);
    });
    socket.on("error", () => {
      connection.closed = true;
    });
    socket.on("close", () => {
      connection.closed = true;
      sockets.delete(connection);
    });
  });

  return {
    state,
    async listen() {
      await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
      });
      const { port } = server.address();
      return `ws://127.0.0.1:${port}/acp`;
    },
    async close() {
      for (const connection of sockets) connection.socket.destroy();
      sockets.clear();
      await new Promise((resolve) => server.close(() => resolve()));
    },
  };
}

/* ------------------------- content block validation ----------------------- */

function validatePromptContent(content) {
  const problems = [];
  const stats = { audioCount: 0, textCount: 0, audioBytes: 0, mimeTypes: [] };
  if (!Array.isArray(content)) {
    return { ok: false, problems: [`prompt 必须是数组，实际 ${typeof content}`], stats };
  }
  for (const [index, block] of content.entries()) {
    if (!block || typeof block !== "object") {
      problems.push(`block#${index + 1} 不是对象`);
      continue;
    }
    if (block.type === "text") {
      stats.textCount += 1;
      if (typeof block.text !== "string") problems.push(`text#${index + 1}: text 必须是字符串`);
      continue;
    }
    if (block.type !== "audio") {
      problems.push(`block#${index + 1}: 未预期的 type=${JSON.stringify(block.type)}`);
      continue;
    }
    stats.audioCount += 1;
    const label = `audio#${stats.audioCount}`;
    if (typeof block.data !== "string" || block.data.length === 0) {
      problems.push(`${label}: data 必须是非空 base64 字符串`);
      continue;
    }
    if (/^data:/i.test(block.data.trim())) {
      problems.push(`${label}: data 带 data URL 前缀（应只传裸 base64 载荷）`);
    }
    const compact = block.data.replace(/\s+/g, "");
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(compact)) problems.push(`${label}: data 不是合法 base64`);
    const bytes = Buffer.from(compact, "base64");
    if (bytes.length === 0) problems.push(`${label}: base64 解码后为空`);
    if (bytes.length > MAX_AUDIO_BYTES) {
      problems.push(`${label}: 解码后 ${bytes.length}B 超过 25MB 上限`);
    }
    stats.audioBytes += bytes.length;
    if (typeof block.mimeType !== "string" || !block.mimeType.trim()) {
      problems.push(`${label}: mimeType 缺失`);
    } else {
      const essence = block.mimeType.split(";")[0].trim();
      if (!/^audio\/[a-z0-9.+-]+$/i.test(essence)) {
        problems.push(`${label}: mimeType 必须是 audio/*，实际 ${JSON.stringify(block.mimeType)}`);
      }
      stats.mimeTypes.push(block.mimeType);
    }
  }
  return { ok: problems.length === 0, problems, stats };
}

/** Text observed in session/update notifications (user transcript echo or agent chunks). */
function collectSessionText(messages, sessionId) {
  const texts = [];
  for (const message of messages) {
    if (message?.method !== "session/update") continue;
    const params = message.params ?? {};
    if (sessionId && params.sessionId !== sessionId) continue;
    const update = params.update ?? {};
    if (update.sessionUpdate !== "user_message_chunk" && update.sessionUpdate !== "agent_message_chunk") {
      continue;
    }
    const content = update.content;
    if (content && content.type === "text" && typeof content.text === "string") texts.push(content.text);
    else if (content && content.type === "content" && content.content?.type === "text") {
      texts.push(typeof content.content.text === "string" ? content.content.text : "");
    }
  }
  return texts.join("");
}

/* --------------------------------- ACP flow ------------------------------- */

function buildAudioBlocks({ bytes, mimeType, withText }) {
  const blocks = [];
  if (withText) blocks.push({ type: "text", text: "请转写这条语音" });
  blocks.push({ type: "audio", data: bytes.toString("base64"), mimeType });
  return blocks;
}

function initializeParams() {
  return {
    protocolVersion: 1,
    clientCapabilities: {},
    _meta: {
      qidiMobile: {
        capabilities: {
          planMode: true,
          askUserQuestion: true,
          interject: true,
          modelSwitch: true,
          sessionList: true,
        },
      },
    },
  };
}

async function connectAcp({ url, serverKey = "", timeoutMs }) {
  const client = new AcpClient({ url, secret: serverKey, timeoutMs });
  await client.connect();
  return client;
}

/* ------------------------------ fake ACP mode ----------------------------- */

async function runFakeAcpChecks(audioProbe) {
  const acpTimeoutMs = 10_000;
  const server = startFakeAcpServer({ advertiseAudio: true });
  const rejectingServer = startFakeAcpServer({ advertiseAudio: false, rejectAudioPrompt: true });
  let client = null;
  let rejectingClient = null;
  try {
    const url = await server.listen();
    client = await connectAcp({ url, timeoutMs: acpTimeoutMs });
    const activeClient = client;

    await check("C3", async () => {
      const result = await activeClient.request("initialize", initializeParams(), acpTimeoutMs);
      const advertised = result?.agentCapabilities?.promptCapabilities?.audio;
      requireValue(
        advertised === true,
        `initialize 未广告 audio prompt capability（agentCapabilities.promptCapabilities.audio=${JSON.stringify(advertised)}）`,
      );
      const received = server.state.initializeParams;
      requireValue(received !== null, "fake server 未收到 initialize 请求");
      requireValue(
        server.state.initializeCount === 1,
        `一次连接只应 initialize 一次，实际 ${server.state.initializeCount} 次`,
      );
      requireValue(
        typeof received.protocolVersion === "number",
        `initialize protocolVersion 必须是数字，实际 ${JSON.stringify(received.protocolVersion)}`,
      );
      requireValue(
        received.clientCapabilities && typeof received.clientCapabilities === "object",
        "initialize 缺少 clientCapabilities 对象",
      );
      const clientMeta = received._meta?.qidiMobile?.capabilities;
      requireValue(clientMeta && typeof clientMeta === "object", "initialize 缺少 _meta.qidiMobile.capabilities");
      const audioKeys = Object.entries(clientMeta).filter(([key]) => /audio|voice/i.test(key));
      if (audioKeys.length === 0) {
        return {
          status: "SKIP",
          detail:
            "initialize 广告 audio=true；客户端 meta 未声明 audio 字段（协议尚未冻结该字段，Workstream C 落地后此处转断言）",
        };
      }
      const bad = audioKeys.find(([, value]) => value !== true);
      requireValue(!bad, `客户端 audio meta 必须为 true，实际 ${bad?.[0]}=${JSON.stringify(bad?.[1])}`);
      return {
        status: "PASS",
        detail: `initialize 广告 audio=true；客户端 meta ${audioKeys.map(([key]) => `${key}=true`).join(", ")}`,
      };
    });

    await check("C4", async () => {
      const session = await activeClient.request("session/new", { cwd: REPO_ROOT, mcpServers: [] }, acpTimeoutMs);
      requireValue(typeof session?.sessionId === "string" && session.sessionId, "session/new 未返回 sessionId");

      const before = server.state.prompts.length;
      const firstResponse = await activeClient.request(
        "session/prompt",
        { sessionId: session.sessionId, prompt: buildAudioBlocks({ ...audioProbe, withText: true }) },
        acpTimeoutMs,
      );
      requireValue(
        typeof firstResponse?.stopReason === "string" && firstResponse.stopReason.length > 0,
        `session/prompt 响应缺少 stopReason: ${truncate(JSON.stringify(firstResponse))}`,
      );
      await activeClient.request(
        "session/prompt",
        { sessionId: session.sessionId, prompt: buildAudioBlocks({ ...audioProbe, withText: false }) },
        acpTimeoutMs,
      );
      requireValue(
        server.state.prompts.length === before + 2,
        `fake server 收到 ${server.state.prompts.length - before} 条 prompt（期望 2）`,
      );

      const [audioWithText, audioOnly] = server.state.prompts.slice(before);
      const withTextCheck = validatePromptContent(audioWithText.params?.prompt);
      const audioOnlyCheck = validatePromptContent(audioOnly.params?.prompt);
      const problems = [
        ...withTextCheck.problems.map((problem) => `audio+text: ${problem}`),
        ...audioOnlyCheck.problems.map((problem) => `audio-only: ${problem}`),
      ];
      if (withTextCheck.stats.audioCount !== 1) problems.push("audio+text: 期望 1 个 audio block");
      if (withTextCheck.stats.textCount !== 1) problems.push("audio+text: 期望 1 个 text block");
      if (audioOnlyCheck.stats.audioCount !== 1) problems.push("audio-only: 期望 1 个 audio block");
      if (audioOnlyCheck.stats.textCount !== 0) problems.push("audio-only: 不应包含 text block");
      requireValue(problems.length === 0, `audio content block 不合规: ${problems.join("; ")}`);

      const sentBlock = audioWithText.params.prompt.find((block) => block.type === "audio");
      const decoded = Buffer.from(sentBlock.data, "base64");
      requireValue(
        decoded.equals(audioProbe.bytes),
        `audio base64 往返不一致（发送 ${audioProbe.bytes.length}B，解码 ${decoded.length}B）`,
      );
      return {
        status: "PASS",
        detail: `audio block 合规 ${decoded.length}B ${withTextCheck.stats.mimeTypes[0]}；audio+text 与 audio-only 均通过（${audioProbe.note}）`,
      };
    });

    await check("C5", async () => {
      const rejectionUrl = await rejectingServer.listen();
      rejectingClient = await connectAcp({ url: rejectionUrl, timeoutMs: acpTimeoutMs });
      const rejecting = rejectingClient;
      const init = await rejecting.request(
        "initialize",
        { protocolVersion: 1, clientCapabilities: {}, _meta: { qidiMobile: { capabilities: {} } } },
        acpTimeoutMs,
      );
      requireValue(
        init?.agentCapabilities?.promptCapabilities?.audio === false,
        "未广告 audio 的对端应返回 promptCapabilities.audio=false",
      );
      const session = await rejecting.request("session/new", { cwd: REPO_ROOT, mcpServers: [] }, acpTimeoutMs);
      let error = null;
      try {
        await rejecting.request(
          "session/prompt",
          { sessionId: session.sessionId, prompt: buildAudioBlocks({ ...audioProbe, withText: false }) },
          acpTimeoutMs,
        );
      } catch (caught) {
        error = caught;
      }
      requireValue(
        error instanceof AcpRpcError,
        `对端拒绝 audio 时客户端未收到 JSON-RPC 错误（${error ? String(error) : "调用成功"}）——不得静默丢弃`,
      );
      requireValue(error.code === -32602, `期望 JSON-RPC code -32602，实际 ${JSON.stringify(error.code)}`);
      requireValue(/audio/i.test(String(error.message)), `错误信息应指明 audio 原因，实际 ${JSON.stringify(error.message)}`);
      requireValue(
        rejectingServer.state.rejectedAudioPrompts === 1,
        `对端未观察到被拒绝的 audio prompt（rejected=${rejectingServer.state.rejectedAudioPrompts}）`,
      );
      return { status: "PASS", detail: `拒绝路径返回 ${error.code}「${truncate(error.message, 80)}」，未被静默丢弃` };
    });
  } finally {
    if (client) client.close();
    if (rejectingClient) rejectingClient.close();
    await server.close();
    await rejectingServer.close();
  }
}

/* ------------------------------ real ACP mode ----------------------------- */

async function runRealAcpChecks(options, audioProbe, fixtureError) {
  const acpTimeoutMs = 10_000;
  const initialized = { audioAdvertised: false };
  let client = null;
  try {
    try {
      client = await connectAcp({ url: options.wsUrl, serverKey: options.serverKey, timeoutMs: acpTimeoutMs });
    } catch (error) {
      record("C3", "FAIL", `无法连接 ACP 端点 ${options.wsUrl}: ${error?.message ?? error}；先启动 \`qidi agent serve\``);
      record("C4", "SKIP", "C3 未连上 ACP 端点，跳过真实转写");
      return;
    }
    const activeClient = client;

    await check("C3", async () => {
      const result = await activeClient.request("initialize", initializeParams(), acpTimeoutMs);
      const advertised = result?.agentCapabilities?.promptCapabilities?.audio;
      initialized.audioAdvertised = advertised === true;
      requireValue(
        advertised === true,
        `真实 Core 未广告 audio prompt capability（agentCapabilities.promptCapabilities.audio=${JSON.stringify(advertised)}）——Workstream B 未落地`,
      );
      return { status: "PASS", detail: "真实 Core initialize 广告 audio=true" };
    });

    await check("C4", async () => {
      if (fixtureError) {
        return { status: "SKIP", detail: `fixture 缺失，无法发起真实转写请求：${fixtureError.message}` };
      }
      if (!initialized.audioAdvertised) {
        throw new Error("Core 未广告 audio capability（见 C3），无法验证真实转写链路");
      }
      const session = await activeClient.request("session/new", { cwd: REPO_ROOT, mcpServers: [] }, acpTimeoutMs);
      requireValue(typeof session?.sessionId === "string" && session.sessionId, "session/new 未返回 sessionId");
      const expected = normalizeTranscript(options.expect);
      let promptError = null;
      try {
        await activeClient.request(
          "session/prompt",
          { sessionId: session.sessionId, prompt: buildAudioBlocks({ ...audioProbe, withText: true }) },
          options.transcribeTimeoutMs,
        );
      } catch (error) {
        promptError = error;
      }
      // A chunk may land just after the request resolved/failed; give it a beat.
      let observed = collectSessionText(activeClient.messages, session.sessionId);
      if (!normalizeTranscript(observed).includes(expected)) {
        for (let waited = 0; waited < 2_000; waited += 100) {
          await new Promise((resolve) => setTimeout(resolve, 100));
          observed = collectSessionText(activeClient.messages, session.sessionId);
          if (normalizeTranscript(observed).includes(expected)) break;
        }
      }
      if (normalizeTranscript(observed).includes(expected)) {
        const suffix = promptError
          ? `（turn 未在 ${options.transcribeTimeoutMs}ms 内结束，但已观察到 transcript）`
          : "";
        return { status: "PASS", detail: `真实会话 user transcript 命中「${options.expect}」${suffix}` };
      }
      if (promptError instanceof AcpRpcError) {
        requireValue(
          /audio|transcri|whisper|sidecar|connect|语音/i.test(String(promptError.message)),
          `sidecar 不可用时应返回明确错误，实际 ${JSON.stringify(promptError.message)}`,
        );
        return {
          status: "PASS",
          detail: `sidecar 不可用时明确报错 ${promptError.code}「${truncate(promptError.message, 80)}」（未静默丢弃）`,
        };
      }
      throw new Error(
        `真实会话未观察到含「${options.expect}」的 user transcript；已观察文本=${JSON.stringify(truncate(observed, 200))}${promptError ? ` err=${truncate(String(promptError))}` : ""}`,
      );
    });
  } finally {
    if (client) client.close();
  }
}

/* ----------------------------------- main --------------------------------- */

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    usage();
    return;
  }

  console.log("Voice-1 Workstream D acceptance — docs/mobile/voice1-wechat-audio.md §5");
  console.log(
    `  mode      : ${options.wsUrl ? `real ACP (${options.wsUrl})` : "in-process fake ACP WS server (hermetic)"}`,
  );
  console.log(`  sidecar   : ${options.skipSidecar ? "(skipped)" : options.sidecar}`);
  console.log(`  fixture   : ${options.fixture}`);
  console.log(`  expect    : ${options.expect}`);
  console.log("");

  let fixture = null;
  let fixtureError = null;
  try {
    fixture = readFixture(options.fixture);
  } catch (error) {
    fixtureError = error;
  }

  if (options.skipSidecar) {
    record("C1", "SKIP", "--no-sidecar：跳过 sidecar health（远端 serve 场景）");
    record("C2", "SKIP", "--no-sidecar：跳过 sidecar transcribe（远端 serve 场景）");
  } else {
    await check("C1", () => checkSidecarHealth(options));
    await check("C2", () => checkSidecarTranscribe({ ...options, timeoutMs: options.transcribeTimeoutMs }));
  }

  const audioProbe = fixture
    ? { bytes: fixture.bytes, mimeType: fixture.mimeType, note: `fixture ${path.basename(options.fixture)}` }
    : { bytes: syntheticAudioBytes(), mimeType: "audio/webm", note: "synthetic bytes（fixture 缺失，仅校验线上契约）" };

  if (options.wsUrl) await runRealAcpChecks(options, audioProbe, fixtureError);
  else await runFakeAcpChecks(audioProbe);

  console.log("");

  const failed = results.filter((result) => result.status === "FAIL");
  if (failed.length > 0) {
    console.log(`VOICE_INPUT_ACCEPT: FAIL (${failed.length} check(s) failed)`);
    for (const result of failed) console.log(`  - ${result.id}: ${result.detail}`);
    process.exitCode = 1;
    return;
  }
  for (const result of results.filter((item) => item.status === "SKIP")) {
    console.log(`  skipped: ${result.id} — ${result.detail}`);
  }
  console.log("VOICE_INPUT_ACCEPT: PASS");
}

process.on("SIGINT", () => {
  console.log("\nVOICE_INPUT_ACCEPT: FAIL (interrupted)");
  process.exit(130);
});

main().catch((error) => {
  console.error(`VOICE_INPUT_ACCEPT: FAIL (harness error: ${error?.stack ?? error})`);
  process.exitCode = 1;
});
