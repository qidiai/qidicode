//! Minimal ACP-over-WebSocket client used by the I2 multi-client acceptance
//! harness. Zero npm dependencies; Node >= 22 provides the global WebSocket.

export class AcpRpcError extends Error {
  constructor(method, error) {
    super(`${method} failed: ${error?.message ?? JSON.stringify(error)}`);
    this.name = "AcpRpcError";
    this.method = method;
    this.code = error?.code;
    this.data = error?.data;
  }
}

export function classify(message) {
  const hasMethod = typeof message?.method === "string";
  const hasId = message?.id !== undefined && message?.id !== null;
  if (hasMethod && hasId) return "reverse_request";
  if (hasMethod) return "notification";
  if (hasId && ("result" in message || "error" in message)) return "response";
  return "unknown";
}

export class AcpClient {
  constructor({ url, secret = "", timeoutMs = 5_000, webSocket = globalThis.WebSocket } = {}) {
    if (typeof webSocket !== "function") {
      throw new Error("Node >= 22 global WebSocket is required");
    }
    const parsed = new URL(url);
    if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
      throw new Error(`ACP endpoint must use ws:// or wss://: ${url}`);
    }
    if (secret) parsed.searchParams.set("server-key", secret);
    this.url = parsed.toString();
    this.timeoutMs = timeoutMs;
    this.webSocket = webSocket;
    this.nextId = 1;
    this.pending = new Map();
    this.messages = [];
    this.waiters = [];
    this.reverseRequestHandler = null;
    this.ws = null;
    this.closed = false;
    this._closedPromise = new Promise((resolve) => {
      this._resolveClosed = resolve;
    });
  }

  async connect() {
    if (this.ws) throw new Error("AcpClient is already connected");
    this.ws = new this.webSocket(this.url);
    const socket = this.ws;
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        cleanup();
        reject(new Error(`WebSocket connect timed out: ${this.url}`));
      }, this.timeoutMs);
      const cleanup = () => {
        clearTimeout(timer);
        socket.removeEventListener("open", onOpen);
        socket.removeEventListener("error", onError);
      };
      const onOpen = () => {
        cleanup();
        resolve();
      };
      const onError = () => {
        cleanup();
        reject(new Error(`WebSocket connect failed: ${this.url}`));
      };
      socket.addEventListener("open", onOpen, { once: true });
      socket.addEventListener("error", onError, { once: true });
    });

    socket.addEventListener("message", (event) => this._onMessage(event.data));
    socket.addEventListener("close", (event) => this._onClose(event));
    socket.addEventListener("error", (event) => {
      const error = event?.error ?? new Error(event?.message ?? "WebSocket error");
      for (const entry of this.pending.values()) {
        clearTimeout(entry.timer);
        entry.reject(error);
      }
      this.pending.clear();
    });
    return this;
  }

  sendRaw(message) {
    if (!this.ws || this.ws.readyState !== 1) throw new Error("WebSocket is not open");
    this.ws.send(JSON.stringify(message));
  }

  async request(method, params = {}, timeoutMs = this.timeoutMs) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method} timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer, method });
      try {
        this.sendRaw({ jsonrpc: "2.0", id, method, params });
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  async notify(method, params = {}) {
    this.sendRaw({ jsonrpc: "2.0", method, params });
  }

  async respond(message, result) {
    this.sendRaw({ jsonrpc: "2.0", id: message.id, result });
  }

  async respondError(message, code, detail) {
    this.sendRaw({
      jsonrpc: "2.0",
      id: message.id,
      error: { code, message: detail ?? (code === -32601 ? "Method not found" : "Request failed") },
    });
  }

  waitForMessage(predicate, { timeoutMs = this.timeoutMs, consume = true } = {}) {
    const index = this.messages.findIndex(predicate);
    if (index >= 0) {
      const [message] = consume ? this.messages.splice(index, 1) : [this.messages[index]];
      return Promise.resolve(message);
    }
    return new Promise((resolve, reject) => {
      const waiter = { predicate, resolve, reject, consume, timer: null };
      waiter.timer = setTimeout(() => {
        this.waiters = this.waiters.filter((entry) => entry !== waiter);
        reject(new Error(`Timed out after ${timeoutMs}ms waiting for ACP message`));
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  waitForMethod(method, options) {
    return this.waitForMessage((message) => message.method === method, options);
  }

  async waitForClose(timeoutMs = this.timeoutMs) {
    if (this.closed) return;
    let timer;
    try {
      await Promise.race([
        this._closedPromise,
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error(`WebSocket close timed out after ${timeoutMs}ms`)), timeoutMs);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }

  close() {
    if (!this.ws || this.closed) return;
    try {
      this.ws.close(1000, "acceptance complete");
    } catch {
      // Already closed.
    }
  }

  _onMessage(data) {
    let text;
    try {
      text = typeof data === "string" ? data : Buffer.from(data).toString("utf8");
    } catch {
      return;
    }
    let message;
    try {
      message = JSON.parse(text);
    } catch {
      return;
    }
    this.messages.push(message);
    this._drainWaiters();

    const kind = classify(message);
    if (kind === "response") {
      const entry = this.pending.get(message.id);
      if (!entry) return;
      this.pending.delete(message.id);
      clearTimeout(entry.timer);
      if (message.error) entry.reject(new AcpRpcError(entry.method, message.error));
      else entry.resolve(message.result);
      return;
    }
    if (kind !== "reverse_request") return;

    if (typeof this.reverseRequestHandler !== "function") {
      void this.respondError(message, -32601);
      return;
    }
    Promise.resolve()
      .then(() => this.reverseRequestHandler(message))
      .then((result) => {
        if (result === undefined) return this.respondError(message, -32601);
        return this.respond(message, result);
      })
      .catch((error) => this.respondError(message, -32603, error?.message ?? "handler failed"));
  }

  _drainWaiters() {
    const ready = [];
    this.waiters = this.waiters.filter((waiter) => {
      const index = this.messages.findIndex(waiter.predicate);
      if (index < 0) return true;
      const [message] = waiter.consume ? this.messages.splice(index, 1) : [this.messages[index]];
      clearTimeout(waiter.timer);
      waiter.resolve(message);
      ready.push(waiter);
      return false;
    });
    return ready;
  }

  _onClose(event) {
    if (this.closed) return;
    this.closed = true;
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(new Error(`WebSocket closed (code=${event?.code ?? "unknown"}) during ${entry.method}`));
    }
    this.pending.clear();
    for (const waiter of this.waiters) {
      clearTimeout(waiter.timer);
      waiter.reject(new Error(`WebSocket closed while waiting for ACP message (code=${event?.code ?? "unknown"})`));
    }
    this.waiters = [];
    this._resolveClosed();
  }
}
