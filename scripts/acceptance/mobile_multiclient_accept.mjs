#!/usr/bin/env node
/**
 * I3 multi-client acceptance: WS-01..06 against a hermetic fake machine leader.
 *
 * Default mode starts an in-process mock WS adapter, so the script is a fast
 * offline self-test. `--binary /path/to/qidi` starts the real
 * `qidi agent serve --attach` adapter against the same fake leader. Both modes
 * use only a temporary Unix socket and loopback TCP; no external network,
 * inference service, npm package, or running user leader is touched.
 *
 * Usage:
 *   node scripts/acceptance/mobile_multiclient_accept.mjs
 *   node scripts/acceptance/mobile_multiclient_accept.mjs --binary ./target/debug/qidi
 */

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import net from "node:net";
import http from "node:http";
import crypto from "node:crypto";
import { spawn } from "node:child_process";
import { AcpClient } from "./lib/acp_client.mjs";

const SECRET = "i2-accept-secret-0123456789abcdef";
const MAX_FRAME = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 8_000;

function usage() {
  console.log(`Usage:
  node scripts/acceptance/mobile_multiclient_accept.mjs [--binary PATH]

Options:
  --binary PATH  Exercise the real qidi agent serve --attach adapter.
                Without it, an in-process mock adapter is used.
  --help         Show this help.
`);
}

function parseArgs(argv) {
  const out = { binary: null };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      usage();
      process.exit(0);
    }
    if (arg === "--binary") {
      out.binary = argv[++i];
      if (!out.binary) throw new Error("--binary requires a path");
    } else if (arg.startsWith("--binary=")) {
      out.binary = arg.slice("--binary=".length);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return out;
}

function assert(condition, detail) {
  if (!condition) throw new Error(detail);
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, timeoutMs, detail) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = predicate();
    if (value) return value;
    await sleep(20);
  }
  throw new Error(`timed out waiting for ${detail}`);
}

async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  await new Promise((resolve) => server.close(resolve));
  return address.port;
}

function httpReady(port, timeoutMs = 500) {
  return new Promise((resolve) => {
    const request = http.get(
      {
        host: "127.0.0.1",
        port,
        path: "/ready",
        timeout: timeoutMs,
        agent: false,
      },
      (response) => {
        let body = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => {
          body += chunk;
        });
        response.on("end", () => {
          resolve(response.statusCode === 200 && body.includes('"status":"ready"'));
        });
      },
    );
    request.on("timeout", () => request.destroy(new Error("ready timeout")));
    request.on("error", () => resolve(false));
  });
}

function encodeFrame(message) {
  const body = Buffer.from(JSON.stringify(message), "utf8");
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32BE(body.length, 0);
  return Buffer.concat([prefix, body]);
}

function encodeWsFrame(payload, opcode = 1) {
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

function parseWsFrames(state, chunk, onFrame) {
  state.buffer = Buffer.concat([state.buffer, chunk]);
  while (state.buffer.length >= 2) {
    const first = state.buffer[0];
    const second = state.buffer[1];
    const fin = (first & 0x80) !== 0;
    const opcode = first & 0x0f;
    const masked = (second & 0x80) !== 0;
    let length = second & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (state.buffer.length < 4) return;
      length = state.buffer.readUInt16BE(2);
      offset = 4;
    } else if (length === 127) {
      if (state.buffer.length < 10) return;
      const big = state.buffer.readBigUInt64BE(2);
      if (big > BigInt(MAX_FRAME)) throw new Error("WebSocket frame too large");
      length = Number(big);
      offset = 10;
    }
    if (length > MAX_FRAME) throw new Error("WebSocket frame too large");
    const maskOffset = offset;
    if (masked) offset += 4;
    if (state.buffer.length < offset + length) return;
    const payload = Buffer.from(state.buffer.subarray(offset, offset + length));
    if (masked) {
      const mask = state.buffer.subarray(maskOffset, maskOffset + 4);
      for (let i = 0; i < payload.length; i += 1) payload[i] ^= mask[i % 4];
    }
    state.buffer = state.buffer.subarray(offset + length);
    if (opcode === 8) {
      onFrame({ opcode, fin, payload });
      return;
    }
    if (opcode === 9) {
      onFrame({ opcode, fin, payload });
      continue;
    }
    if (opcode === 10) continue;
    if (opcode === 1 || opcode === 0) {
      if (opcode === 1) {
        state.fragments = [];
        state.fragmentOpcode = opcode;
      }
      state.fragments.push(payload);
      if (fin) {
        const message = Buffer.concat(state.fragments).toString("utf8");
        const messageOpcode = state.fragmentOpcode ?? opcode;
        state.fragments = [];
        state.fragmentOpcode = null;
        onFrame({ opcode: messageOpcode, fin, payload: Buffer.from(message, "utf8") });
      }
    }
  }
}

class FakeLeader {
  constructor(socketPath) {
    this.socketPath = socketPath;
    this.server = null;
    this.connections = new Set();
    this.nextClientId = 1;
    this.sessions = new Map();
    this.pendingInteractions = new Map();
    this.initializeResult = null;
    this.initializeCount = 0;
    this.firstAnswers = new Map();
    this.running = false;
  }

  async start() {
    fs.rmSync(this.socketPath, { force: true });
    this.server = net.createServer((socket) => this._accept(socket));
    await new Promise((resolve, reject) => {
      this.server.once("error", reject);
      this.server.listen(this.socketPath, resolve);
    });
    this.running = true;
  }

  _accept(socket) {
    const connection = {
      id: null,
      socket,
      buffer: Buffer.alloc(0),
      alive: true,
      clientType: null,
      mode: null,
      capabilities: {},
    };
    this.connections.add(connection);
    socket.on("data", (chunk) => {
      connection.buffer = Buffer.concat([connection.buffer, chunk]);
      while (connection.buffer.length >= 4) {
        const length = connection.buffer.readUInt32BE(0);
        if (length > MAX_FRAME) {
          socket.destroy();
          return;
        }
        if (connection.buffer.length < 4 + length) return;
        const body = connection.buffer.subarray(4, 4 + length);
        connection.buffer = connection.buffer.subarray(4 + length);
        let message;
        try {
          message = JSON.parse(body.toString("utf8"));
        } catch {
          socket.destroy();
          return;
        }
        this._handle(connection, message);
      }
    });
    socket.on("error", () => {});
    socket.on("close", () => this._close(connection));
  }

  _close(connection) {
    connection.alive = false;
    this.connections.delete(connection);
    if (connection.id === null) return;
    for (const session of this.sessions.values()) {
      session.subscribers.delete(connection.id);
      if (session.driver === connection.id) {
        session.driver = session.subscribers.values().next().value ?? null;
      }
    }
  }

  _send(connection, message) {
    if (!connection?.alive) return;
    connection.socket.write(encodeFrame(message));
  }

  _sendAcp(connection, message) {
    this._send(connection, { type: "acp", payload: JSON.stringify(message) });
  }

  _handle(connection, message) {
    switch (message.type) {
      case "register":
        connection.id = this.nextClientId++;
        connection.clientType = message.client_type;
        connection.mode = message.mode;
        connection.capabilities = message.capabilities ?? {};
        this._send(connection, {
          type: "registered",
          client_id: connection.id,
          ready: true,
          leader_protocol_version: 1,
          leader_binary_version: "i2-accept-fake-leader",
          leader_capabilities: {
            control_v1: true,
            runtime_cpu_profile: false,
            profile_formats: [],
            workspace_exposure: false,
            relaunch_v1: false,
            session_hub_v1: true,
          },
        });
        return;
      case "acp":
        this._handleAcp(connection, message.payload);
        return;
      case "ping":
        this._send(connection, { type: "pong" });
        return;
      case "disconnect":
        connection.socket.end();
        return;
      default:
        return;
    }
  }

  _handleAcp(connection, payload) {
    let message;
    try {
      message = JSON.parse(payload);
    } catch {
      return;
    }
    if (message.id !== undefined && message.id !== null && typeof message.method !== "string") {
      this._handleClientResponse(message);
      return;
    }
    const method = message.method;
    const params = message.params ?? {};
    const sessionId = params.sessionId;
    if (method === "initialize") {
      if (!this.initializeResult) {
        this.initializeCount += 1;
        this.initializeResult = {
          protocolVersion: 1,
          agentCapabilities: { loadSession: true },
          authMethods: [{ id: "xai.api_key", name: "API Key", description: "fake" }],
          meta: {
            mcpApps: false,
            modelState: { currentModelId: "leader-model", availableModels: [] },
          },
        };
      }
      const result = structuredClone(this.initializeResult);
      const model = connection.capabilities.default_model;
      if (model) result.meta.modelState.currentModelId = model;
      result.meta.mcpApps = Boolean(params._meta?.mcpApps);
      const sessionList = params._meta?.qidiMobile?.capabilities?.sessionList;
      if (typeof sessionList === "boolean") result.meta.sessionList = sessionList;
      this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result });
      return;
    }
    if (method === "session/new") {
      const id = `session-${this.sessions.size + 1}`;
      const currentModelId = params._meta?.modelId ?? "leader-model";
      const cwd = typeof params.cwd === "string" ? params.cwd : process.cwd();
      const title = `Session ${id}`;
      this.sessions.set(id, {
        subscribers: new Set([connection.id]),
        driver: connection.id,
        currentModelId,
        reasoningEffort: params._meta?.reasoningEffort,
        cwd,
        title,
        summary: title,
        updatedAt: new Date().toISOString(),
      });
      this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result: { sessionId: id } });
      return;
    }
    if (method === "session/load") {
      let session = this.sessions.get(sessionId);
      if (!session) {
        const cwd = typeof params.cwd === "string" ? params.cwd : process.cwd();
        const title = `Session ${sessionId}`;
        session = {
          subscribers: new Set(),
          driver: null,
          currentModelId: "leader-model",
          reasoningEffort: undefined,
          cwd,
          title,
          summary: title,
          updatedAt: new Date().toISOString(),
        };
        this.sessions.set(sessionId, session);
      }
      session.subscribers.add(connection.id);
      if (session.driver === null) session.driver = connection.id;
      this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result: {} });
      return;
    }
    if (method === "x.ai/session/list") {
      const sendError = (detail) => {
        this._sendAcp(connection, {
          jsonrpc: "2.0",
          id: message.id,
          error: { code: -32602, message: detail },
        });
      };
      if (
        message.params !== undefined &&
        (message.params === null || typeof message.params !== "object" || Array.isArray(message.params))
      ) {
        sendError("params must be an object");
        return;
      }
      for (const field of ["cwd", "query", "cursor"]) {
        if (params[field] !== undefined && typeof params[field] !== "string") {
          sendError(`${field} must be a string`);
          return;
        }
      }
      if (params.limit !== undefined && (!Number.isInteger(params.limit) || params.limit < 0)) {
        sendError("limit must be a non-negative integer");
        return;
      }
      if (params.includeSubagents !== undefined && typeof params.includeSubagents !== "boolean") {
        sendError("includeSubagents must be a boolean");
        return;
      }

      const query = (params.query ?? "").toLowerCase();
      let sessions = [...this.sessions.entries()]
        .filter(([id, session]) => {
          if (params.cwd !== undefined && session.cwd !== params.cwd) return false;
          if (!query) return true;
          return [id, session.title, session.summary, session.cwd].some((value) =>
            String(value).toLowerCase().includes(query),
          );
        })
        .map(([id, session]) => ({
          sessionId: id,
          title: session.title,
          summary: session.summary,
          cwd: session.cwd,
          updatedAt: session.updatedAt,
          _meta: { "x.ai/session": { kind: "build" } },
        }));
      if (params.limit !== undefined) sessions = sessions.slice(0, params.limit);
      this._sendAcp(connection, {
        jsonrpc: "2.0",
        id: message.id,
        result: {
          result: {
            sessions,
            _meta: { "x.ai/facets": {}, "x.ai/partial": { conversations: false } },
          },
        },
      });
      return;
    }
    if (method === "session/set_model") {
      const session = this.sessions.get(sessionId);
      const modelId = params.modelId;
      if (!session || !session.subscribers.has(connection.id)) {
        this._sendAcp(connection, {
          jsonrpc: "2.0",
          id: message.id,
          error: { code: -32602, message: "Unknown session or caller is not subscribed" },
        });
        return;
      }
      if (typeof modelId !== "string" || modelId.length === 0) {
        this._sendAcp(connection, {
          jsonrpc: "2.0",
          id: message.id,
          error: { code: -32602, message: "modelId must be a non-empty string" },
        });
        return;
      }
      if (params._meta?.reasoningEffort !== undefined) {
        session.reasoningEffort = params._meta.reasoningEffort;
      }
      session.currentModelId = modelId;
      const update = {
        sessionUpdate: "model_changed",
        model_id: modelId,
      };
      if (session.reasoningEffort !== undefined) {
        update.reasoning_effort = session.reasoningEffort;
      }
      this.broadcast(sessionId, {
        jsonrpc: "2.0",
        method: "x.ai/session_notification",
        params: { sessionId, update },
      });
      this._sendAcp(connection, {
        jsonrpc: "2.0",
        id: message.id,
        result: { meta: { model: modelId } },
      });
      return;
    }
    if (method === "x.ai/session/detach") {
      const session = this.sessions.get(sessionId);
      if (session) {
        session.subscribers.delete(connection.id);
        if (session.driver === connection.id) {
          session.driver = session.subscribers.values().next().value ?? null;
        }
        if (session.subscribers.size === 0) this.sessions.delete(sessionId);
      }
      this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result: { success: true } });
      return;
    }
    if (method === "x.ai/session/close") {
      const session = this.sessions.get(sessionId);
      if (!session || session.driver !== connection.id) {
        this._sendAcp(connection, {
          jsonrpc: "2.0",
          id: message.id,
          error: { code: -32601, message: "Method not found" },
        });
        return;
      }
      this.sessions.delete(sessionId);
      this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result: { success: true } });
      return;
    }
    this._sendAcp(connection, { jsonrpc: "2.0", id: message.id, result: { method } });
  }

  _handleClientResponse(message) {
    if (!this.pendingInteractions.has(message.id)) return;
    if (!this.firstAnswers.has(message.id)) this.firstAnswers.set(message.id, message.result);
  }

  broadcast(sessionId, message) {
    const session = this.sessions.get(sessionId);
    if (!session) return;
    for (const connection of this.connections) {
      if (session.subscribers.has(connection.id)) this._sendAcp(connection, message);
    }
  }

  broadcastUpdate(sessionId, text, seq) {
    this.broadcast(sessionId, {
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId,
        update: {
          sessionUpdate: "agent_message_chunk",
          seq,
          content: { type: "text", text },
        },
      },
    });
  }

  dataConnections() {
    return [...this.connections].filter((connection) => connection.clientType === "qidi-mobile");
  }

  async disconnectAll() {
    for (const connection of [...this.connections]) {
      this._send(connection, { type: "shutting_down", reason: "manual", delay_ms: 0 });
      this._send(connection, { type: "shutdown" });
      connection.socket.end();
    }
  }

  async stop() {
    this.running = false;
    for (const connection of this.connections) connection.socket.destroy();
    this.connections.clear();
    if (this.server) {
      await new Promise((resolve) => this.server.close(resolve));
      this.server = null;
    }
    fs.rmSync(this.socketPath, { force: true });
  }
}

class MockAdapter {
  constructor(leader, secret) {
    this.leader = leader;
    this.secret = secret;
    this.server = null;
    this.sockets = new Set();
  }

  async start() {
    this.port = await freePort();
    this.server = http.createServer((request, response) => {
      if (request.url === "/ready") {
        response.writeHead(200, { "content-type": "application/json" });
        response.end('{"status":"ready"}');
      } else if (request.url === "/health") {
        response.writeHead(200, { "content-type": "application/json" });
        response.end('{"status":"ok"}');
      } else {
        response.writeHead(404);
        response.end();
      }
    });
    this.server.on("upgrade", (request, socket, head) => this._upgrade(request, socket, head));
    await new Promise((resolve, reject) => {
      this.server.once("error", reject);
      this.server.listen(this.port, "127.0.0.1", resolve);
    });
    this.url = `ws://127.0.0.1:${this.port}/ws`;
  }

  _upgrade(request, socket, head) {
    const url = new URL(request.url, "http://127.0.0.1");
    if (url.pathname !== "/ws" || url.searchParams.get("server-key") !== this.secret) {
      socket.end("HTTP/1.1 401 Unauthorized\r\n\r\n");
      return;
    }
    const key = request.headers["sec-websocket-key"];
    if (!key) {
      socket.end("HTTP/1.1 400 Bad Request\r\n\r\n");
      return;
    }
    const accept = crypto.createHash("sha1").update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    socket.setNoDelay(true);
    this.sockets.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => this.sockets.delete(socket));

    const ws = { socket, buffer: Buffer.alloc(0), fragments: [], fragmentOpcode: null };
    const leaderSocket = net.createConnection(this.leader.socketPath);
    const leaderState = { buffer: Buffer.alloc(0) };
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      this.sockets.delete(socket);
      leaderSocket.destroy();
      socket.destroy();
    };
    leaderSocket.on("connect", () => {
      leaderSocket.write(
        encodeFrame({
          type: "register",
          client_type: "qidi-mobile",
          mode: "stdio",
          capabilities: {
            yolo_mode: false,
            auto_mode: false,
            terminal: false,
            fs_read: false,
            fs_write: false,
          },
        }),
      );
    });
    leaderSocket.on("error", close);
    leaderSocket.on("data", (chunk) => {
      leaderState.buffer = Buffer.concat([leaderState.buffer, chunk]);
      while (leaderState.buffer.length >= 4) {
        const length = leaderState.buffer.readUInt32BE(0);
        if (length > MAX_FRAME) {
          close();
          return;
        }
        if (leaderState.buffer.length < 4 + length) return;
        const body = leaderState.buffer.subarray(4, 4 + length);
        leaderState.buffer = leaderState.buffer.subarray(4 + length);
        const message = JSON.parse(body.toString("utf8"));
        if (message.type === "acp") socket.write(encodeWsFrame(message.payload));
        else if (message.type === "shutdown" || message.type === "shutting_down") {
          socket.write(encodeWsFrame(Buffer.alloc(0), 8));
          socket.end();
        }
      }
    });
    leaderSocket.on("close", close);
    socket.on("data", (chunk) => {
      try {
        parseWsFrames(ws, chunk, (frame) => {
          if (frame.opcode === 8) {
            if (leaderSocket.writable) {
              leaderSocket.write(encodeFrame({ type: "disconnect" }));
              leaderSocket.end();
            }
            socket.end();
            return;
          }
          if (frame.opcode === 9) {
            socket.write(encodeWsFrame(frame.payload, 10));
            return;
          }
          if (frame.opcode === 1 && leaderSocket.writable) {
            leaderSocket.write(encodeFrame({ type: "acp", payload: frame.payload.toString("utf8") }));
          }
        });
      } catch {
        close();
      }
    });
    if (head?.length) socket.emit("data", head);
  }

  async stop() {
    for (const socket of this.sockets) socket.destroy();
    this.sockets.clear();
    if (this.server) {
      await new Promise((resolve) => this.server.close(resolve));
      this.server = null;
    }
  }
}

class BinaryAdapter {
  constructor(binary, leader, secret, home) {
    this.binary = binary;
    this.leader = leader;
    this.secret = secret;
    this.home = home;
    this.child = null;
    this.output = "";
  }

  async start() {
    this.port = await freePort();
    const args = [
      "agent",
      "serve",
      "--attach",
      "--bind",
      `127.0.0.1:${this.port}`,
      "--secret",
      this.secret,
      "--leader-socket",
      this.leader.socketPath,
      "--channel-capacity",
      "64",
      "--write-timeout-secs",
      "1",
    ];
    this.child = spawn(this.binary, args, {
      cwd: this.home,
      env: {
        ...process.env,
        QIDI_HOME: this.home,
        QIDI_LEADER_SOCKET: this.leader.socketPath,
        QIDI_AGENT_SECRET: this.secret,
        QIDI_TELEMETRY_ENABLED: "false",
        QIDI_FEEDBACK_ENABLED: "false",
        QIDI_TRACE_UPLOAD: "false",
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    this.child.stdout.on("data", (chunk) => this._capture(chunk));
    this.child.stderr.on("data", (chunk) => this._capture(chunk));
    this.child.on("error", (error) => this._capture(`${error.stack ?? error}\n`));
    const deadline = Date.now() + DEFAULT_TIMEOUT_MS;
    while (Date.now() < deadline) {
      if (this.child.exitCode !== null) {
        throw new Error(`qidi attach exited before readiness (code=${this.child.exitCode})\n${this.output}`);
      }
      if (await httpReady(this.port)) {
        this.url = `ws://127.0.0.1:${this.port}/ws`;
        return;
      }
      await sleep(40);
    }
    throw new Error(`qidi attach /ready timed out\n${this.output}`);
  }

  _capture(chunk) {
    this.output = `${this.output}${chunk.toString("utf8")}`.slice(-16_384);
  }

  async stop() {
    if (!this.child) return;
    if (this.child.exitCode === null) {
      this.child.kill("SIGTERM");
      await waitFor(
        () => this.child.exitCode !== null,
        5_000,
        "qidi attach shutdown",
      ).catch(async () => {
        this.child.kill("SIGKILL");
        await sleep(100);
      });
    }
    this.child = null;
  }
}

function record(results, name, pass, detail) {
  results.push({ name, pass, detail });
  console.log(`${pass ? "PASS" : "FAIL"} ${name} :: ${detail}`);
}

async function runScenarios({ adapter, leader, lockPath, sidecarPath, results }) {
  const first = new AcpClient({ url: adapter.url, secret: SECRET, timeoutMs: DEFAULT_TIMEOUT_MS });
  const second = new AcpClient({ url: adapter.url, secret: SECRET, timeoutMs: DEFAULT_TIMEOUT_MS });
  try {
    await Promise.all([first.connect(), second.connect()]);
    const initParams = {
      protocolVersion: 1,
      clientCapabilities: { terminal: false, fs: { readTextFile: false, writeTextFile: false } },
      _meta: {
        mcpApps: true,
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
    const [firstInit, secondInit] = await Promise.all([
      first.request("initialize", initParams),
      second.request("initialize", initParams),
    ]);
    assert(firstInit?.authMethods?.length > 0, "initialize did not return auth methods");
    assert(secondInit?.authMethods?.length > 0, "second initialize did not return auth methods");

    const created = await first.request("session/new", {
      cwd: process.cwd(),
      mcpServers: [],
      _meta: { clientType: "generic", clientIdentifier: "i2-accept-first" },
    });
    const sessionId = created?.sessionId;
    assert(sessionId, "session/new did not return sessionId");
    await second.request("session/load", { sessionId, cwd: process.cwd(), mcpServers: [] });

    leader.broadcastUpdate(sessionId, "shared-over-real-ws", 1);
    const [firstUpdate, secondUpdate] = await Promise.all([
      first.waitForMethod("session/update"),
      second.waitForMethod("session/update"),
    ]);
    assert(
      JSON.stringify(firstUpdate.params) === JSON.stringify(secondUpdate.params),
      "the two WS clients did not receive the same session update",
    );

    first.sendRaw({ jsonrpc: "2.0", id: 1, method: "test/ws-first", params: {} });
    second.sendRaw({ jsonrpc: "2.0", id: 1, method: "test/ws-second", params: {} });
    const [firstEcho, secondEcho] = await Promise.all([
      first.waitForMessage((message) => message.id === 1 && message.result?.method === "test/ws-first"),
      second.waitForMessage((message) => message.id === 1 && message.result?.method === "test/ws-second"),
    ]);
    assert(firstEcho.result.method === "test/ws-first", "first duplicate id was misrouted");
    assert(secondEcho.result.method === "test/ws-second", "second duplicate id was misrouted");

    const dataConnections = leader.dataConnections();
    assert(dataConnections.length === 2, `expected 2 data leader clients, got ${dataConnections.length}`);
    assert(dataConnections[0].id !== dataConnections[1].id, "WS clients shared one leader ClientId");
    assert(dataConnections.every((connection) => connection.mode === "stdio"), "data client was not Stdio");
    assert(
      dataConnections.every(
        (connection) =>
          connection.capabilities.terminal === false &&
          connection.capabilities.fs_read === false &&
          connection.capabilities.fs_write === false,
      ),
      "mobile data client advertised leader-owned terminal/fs capabilities",
    );
    assert(leader.initializeCount === 1, `expected one global initialize, got ${leader.initializeCount}`);
    record(
      results,
      "WS-01 two real WS clients share session",
      true,
      `session=${sessionId} leaderClientIds=${dataConnections.map((connection) => connection.id).join(",")} initializeCount=${leader.initializeCount}`,
    );

    const initializeCountBeforeModelSwitch = leader.initializeCount;
    const switched = await first.request("session/set_model", {
      sessionId,
      modelId: "grok-4",
      _meta: { reasoningEffort: "high" },
    });
    assert(switched?.meta?.model === "grok-4", "set_model response did not confirm grok-4");
    const [firstModelChanged, secondModelChanged] = await Promise.all([
      first.waitForMethod("x.ai/session_notification"),
      second.waitForMethod("x.ai/session_notification"),
    ]);
    assert(firstModelChanged.params?.sessionId === sessionId, "first model change had wrong session");
    assert(secondModelChanged.params?.sessionId === sessionId, "second model change had wrong session");
    assert(
      firstModelChanged.params?.update?.sessionUpdate === "model_changed",
      "first client did not receive model_changed",
    );
    assert(
      secondModelChanged.params?.update?.sessionUpdate === "model_changed",
      "second client did not receive model_changed",
    );
    assert(
      firstModelChanged.params.update.model_id === "grok-4" &&
        secondModelChanged.params.update.model_id === "grok-4",
      "model_changed carried the wrong model_id",
    );
    assert(
      firstModelChanged.params.update.reasoning_effort === "high" &&
        secondModelChanged.params.update.reasoning_effort === "high",
      "model_changed carried the wrong reasoning_effort",
    );
    assert(
      JSON.stringify(firstModelChanged.params) === JSON.stringify(secondModelChanged.params),
      "the two WS clients received different model changes",
    );
    assert(
      leader.sessions.get(sessionId)?.currentModelId === "grok-4",
      "fake leader did not update the session model",
    );

    let missingModelError = null;
    try {
      await first.request("session/set_model", { sessionId });
    } catch (error) {
      missingModelError = error;
    }
    assert(
      missingModelError?.code === -32602,
      "set_model without modelId did not return JSON-RPC -32602",
    );
    assert(
      leader.sessions.get(sessionId)?.currentModelId === "grok-4",
      "failed set_model without modelId changed the session model",
    );
    assert(
      leader.initializeCount === initializeCountBeforeModelSwitch,
      `model switch re-ran initialize (${initializeCountBeforeModelSwitch} -> ${leader.initializeCount})`,
    );
    record(
      results,
      "WS-04 model change reaches both WS clients",
      true,
      `session=${sessionId} model_id=grok-4 reasoning_effort=high missingModelId=-32602 initializeCount=${leader.initializeCount}`,
    );

    const initializeCountBeforeReasoningSync = leader.initializeCount;
    const reasoningSwitched = await first.request("session/set_model", {
      sessionId,
      modelId: "grok-4-ws05",
      _meta: { reasoningEffort: "high" },
    });
    assert(reasoningSwitched?.meta?.model === "grok-4-ws05", "WS-05 set_model response had wrong model");
    const [firstReasoningChanged, secondReasoningChanged] = await Promise.all([
      first.waitForMethod("x.ai/session_notification"),
      second.waitForMethod("x.ai/session_notification"),
    ]);
    for (const [client, notification] of [
      ["A", firstReasoningChanged],
      ["B", secondReasoningChanged],
    ]) {
      assert(notification.params?.sessionId === sessionId, `WS-05 client ${client} had wrong session`);
      assert(
        notification.params?.update?.sessionUpdate === "model_changed",
        `WS-05 client ${client} did not receive model_changed`,
      );
      assert(
        notification.params.update.model_id === "grok-4-ws05",
        `WS-05 client ${client} received wrong model_id`,
      );
      assert(
        notification.params.update.reasoning_effort === "high",
        `WS-05 client ${client} received wrong reasoning_effort`,
      );
    }
    assert(
      JSON.stringify(firstReasoningChanged.params) === JSON.stringify(secondReasoningChanged.params),
      "WS-05 clients received different reasoning-effort updates",
    );
    assert(
      leader.sessions.get(sessionId)?.reasoningEffort === "high",
      "WS-05 fake leader did not persist reasoningEffort",
    );
    assert(
      leader.initializeCount === initializeCountBeforeReasoningSync && leader.initializeCount === 1,
      `WS-05 model switch re-ran initialize (count=${leader.initializeCount})`,
    );
    record(
      results,
      "WS-05 reasoning effort syncs to both WS clients",
      true,
      `session=${sessionId} model_id=grok-4-ws05 reasoning_effort=high initializeCount=${leader.initializeCount}`,
    );

    const advertisedSessionList = firstInit?.meta?.sessionList;
    if (advertisedSessionList !== undefined) {
      assert(advertisedSessionList === true, "initialize meta did not advertise sessionList=true");
    }
    const listed = await second.request("x.ai/session/list", {
      cwd: process.cwd(),
      limit: 50,
    });
    const listedSessions = listed?.result?.sessions;
    assert(
      Array.isArray(listedSessions),
      "WS-06 list response did not contain ExtMethodResult result.sessions[]",
    );
    const listedSession = listedSessions.find((session) => session.sessionId === sessionId);
    assert(listedSession, "WS-06 list response did not contain the current session");
    assert(listedSession.cwd === process.cwd(), "WS-06 listed session had wrong cwd");
    assert(
      listedSession._meta?.["x.ai/session"]?.kind === "build",
      "WS-06 listed session had wrong kind metadata",
    );

    const matching = await first.request("x.ai/session/list", {
      cwd: process.cwd(),
      query: sessionId,
      limit: 50,
    });
    const matchingSessions = matching?.result?.sessions;
    assert(
      Array.isArray(matchingSessions) &&
        matchingSessions.length === 1 &&
        matchingSessions[0].sessionId === sessionId,
      "WS-06 matching query did not return the current session in the ExtMethodResult wrapper",
    );
    const unmatched = await first.request("x.ai/session/list", {
      cwd: process.cwd(),
      query: "i3-ws06-no-such-session",
      limit: 50,
    });
    const unmatchedSessions = unmatched?.result?.sessions;
    assert(
      Array.isArray(unmatchedSessions) && unmatchedSessions.length === 0,
      "WS-06 non-matching query did not return an empty list in the ExtMethodResult wrapper",
    );

    const loaded = await second.request("session/load", {
      sessionId: listedSession.sessionId,
      cwd: listedSession.cwd,
      mcpServers: [],
    });
    assert(
      loaded && typeof loaded === "object" && !Array.isArray(loaded),
      "WS-06 session/load did not succeed for the listed session",
    );

    let invalidQueryError = null;
    try {
      await first.request("x.ai/session/list", { query: 42 });
    } catch (error) {
      invalidQueryError = error;
    }
    assert(invalidQueryError?.code === -32602, "WS-06 invalid query did not return JSON-RPC -32602");
    let invalidLimitError = null;
    try {
      await first.request("x.ai/session/list", { limit: -1 });
    } catch (error) {
      invalidLimitError = error;
    }
    assert(invalidLimitError?.code === -32602, "WS-06 invalid limit did not return JSON-RPC -32602");
    assert(leader.initializeCount === 1, `WS-06 list/load re-ran initialize (count=${leader.initializeCount})`);
    record(
      results,
      "WS-06 session list query and load",
      true,
      `session=${sessionId} sessionList=${advertisedSessionList ?? "not-observed"} queryMatch=${matchingSessions.length} queryMiss=${unmatchedSessions.length} load=ok invalidQuery=-32602 invalidLimit=-32602`,
    );

    const lockBefore = fs.readFileSync(lockPath, "utf8");
    const pidBefore = fs.readFileSync(sidecarPath, "utf8");
    assert(lockBefore === "424242\n", "lock sentinel changed before WS-03 assertion");
    assert(pidBefore === "424242\n", "pid sentinel changed before WS-03 assertion");
    assert(leader.running, "fake machine leader is not running");
    record(
      results,
      "WS-03 attach lock/PID unchanged",
      true,
      `lock=${JSON.stringify(lockBefore.trim())} pid=${JSON.stringify(pidBefore.trim())} leaderRunning=${leader.running}`,
    );

    await leader.disconnectAll();
    await Promise.all([first.waitForClose(), second.waitForClose()]);
    assert(fs.readFileSync(lockPath, "utf8") === lockBefore, "adapter changed the leader lock on disconnect");
    assert(fs.readFileSync(sidecarPath, "utf8") === pidBefore, "adapter changed the leader pid on disconnect");
    record(results, "WS-02 leader disconnect closes WS", true, "both WS clients observed close");
  } finally {
    first.close();
    second.close();
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.binary) {
    fs.accessSync(args.binary, fs.constants.X_OK);
  }
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "qidi-i2-multiclient-"));
  const socketPath = path.join(temp, "leader.sock");
  const lockPath = socketPath.replace(/\.sock$/, ".lock");
  const sidecarPath = `${lockPath}.pid`;
  fs.writeFileSync(lockPath, "424242\n");
  fs.writeFileSync(sidecarPath, "424242\n");

  const leader = new FakeLeader(socketPath);
  let adapter = null;
  const results = [];
  try {
    await leader.start();
    adapter = args.binary
      ? new BinaryAdapter(args.binary, leader, SECRET, temp)
      : new MockAdapter(leader, SECRET);
    await adapter.start();
    console.log(`mode=${args.binary ? "real-qidi-attach" : "hermetic-mock"} url=${adapter.url}`);
    await runScenarios({ adapter, leader, lockPath, sidecarPath, results });
    const failed = results.filter((result) => !result.pass).length;
    console.log(`\n合计: ${results.length - failed}/${results.length} PASS`);
    if (failed > 0) process.exitCode = 1;
  } finally {
    await adapter?.stop();
    await leader.stop();
    fs.rmSync(temp, { recursive: true, force: true });
  }
}

main().catch((error) => {
  console.error(`[失败] ${error?.stack ?? error}`);
  process.exitCode = 1;
});
