"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

class FakeClassList {
  constructor() {
    this.values = new Set();
  }

  add(...names) {
    names.forEach((name) => this.values.add(name));
  }

  remove(...names) {
    names.forEach((name) => this.values.delete(name));
  }

  contains(name) {
    return this.values.has(name);
  }

  toggle(name, force) {
    const enabled = force === undefined ? !this.values.has(name) : !!force;
    if (enabled) this.values.add(name);
    else this.values.delete(name);
    return enabled;
  }
}

class FakeElement {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.style = {};
    this.listeners = {};
    this.classList = new FakeClassList();
    this.attributes = new Map();
    this.value = "";
    this.disabled = false;
    this.focused = false;
    this.scrollHeight = 100;
    this.scrollTop = 0;
    this._text = "";
    this._html = "";
  }

  set textContent(value) {
    this._text = String(value == null ? "" : value);
    this._html = "";
    this.children = [];
  }

  get textContent() {
    return this._text + this.children.map((child) => child.textContent).join("");
  }

  get className() {
    return Array.from(this.classList.values).join(" ");
  }

  set className(value) {
    this.classList.values = new Set(String(value || "").split(/\s+/).filter(Boolean));
  }

  set innerHTML(value) {
    this._html = String(value == null ? "" : value);
    this._text = "";
    this.children = [];
  }

  get innerHTML() {
    const childHtml = this.children.map((child) => {
      return "<" + child.tag + ">" + child.innerHTML + "</" + child.tag + ">";
    }).join("");
    return this._html + childHtml;
  }

  appendChild(child) {
    this.children.push(child);
    return child;
  }

  insertBefore(child, before) {
    const index = this.children.indexOf(before);
    if (index < 0) this.children.push(child);
    else this.children.splice(index, 0, child);
    return child;
  }

  replaceChild(next, previous) {
    const index = this.children.indexOf(previous);
    if (index >= 0) this.children[index] = next;
    return previous;
  }

  removeChild(child) {
    const index = this.children.indexOf(child);
    if (index >= 0) this.children.splice(index, 1);
    return child;
  }

  addEventListener(name, handler) {
    if (!this.listeners[name]) this.listeners[name] = [];
    this.listeners[name].push(handler);
  }

  setAttribute(name, value) {
    this.attributes.set(name, String(value));
  }

  getAttribute(name) {
    return this.attributes.has(name) ? this.attributes.get(name) : null;
  }

  removeAttribute(name) {
    this.attributes.delete(name);
  }

  focus() {
    this.focused = true;
  }

  click() {
    (this.listeners.click || []).forEach((handler) => handler({ stopPropagation() {} }));
  }
}

class FakeScheduler {
  constructor() {
    this.now = 0;
    this.nextId = 1;
    this.tasks = new Map();
  }

  set(handler, delayMs) {
    const id = this.nextId++;
    this.tasks.set(id, { handler, at: this.now + delayMs });
    return id;
  }

  clear(id) {
    this.tasks.delete(id);
  }

  advance(delayMs) {
    const target = this.now + delayMs;
    while (true) {
      const due = Array.from(this.tasks.entries())
        .filter(([, task]) => task.at <= target)
        .sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
      if (!due) break;
      const [id, task] = due;
      this.tasks.delete(id);
      this.now = task.at;
      task.handler();
    }
    this.now = target;
  }
}

class FakeWebSocket {
  constructor(url) {
    this.url = url;
    this.readyState = 0;
    this.sent = [];
  }

  open() {
    this.readyState = 1;
    if (this.onopen) this.onopen();
  }

  send(text) {
    this.sent.push(JSON.parse(text));
  }

  close() {
    this.readyState = 3;
    if (this.onclose) this.onclose({});
  }

  receive(message) {
    if (this.onmessage) this.onmessage({ data: JSON.stringify(message) });
  }
}

function createHarness(options = {}) {
  const elements = new Map();
  const documentListeners = {};
  const indexHtml = fs.readFileSync(path.join(__dirname, "../index.html"), "utf8");
  const initialText = new Map();
  // Voice-1：这些容器默认是 .hidden，把 index.html 的初始 class 带进替身，
  // 以便断言"面板默认不显示 / 录音条默认收起"。
  const initialClasses = new Map();
  for (const id of ["voice-guide", "recording-bar"]) {
    const match = indexHtml.match(new RegExp('<[^>]+id="' + id + '"[^>]*\\sclass="([^"]*)"'));
    initialClasses.set(id, match ? match[1] : "");
  }
  for (const id of [
    "mode-chip", "model-chip", "plan-mode-banner", "plan-approve", "plan-revise", "plan-abandon",
    "ask-sheet-title", "ask-submit", "ask-cancel", "ask-chat", "ask-skip", "btn-cancel"
  ]) {
    const match = indexHtml.match(new RegExp('<[^>]+id="' + id + '"[^>]*>([\\s\\S]*?)</'));
    initialText.set(id, match ? match[1].replace(/<[^>]+>/g, "").trim() : "");
  }
  const document = {
    readyState: "complete",
    head: new FakeElement("head"),
    body: new FakeElement("body"),
    documentElement: new FakeElement("html"),
    getElementById(id) {
      if (!elements.has(id)) {
        const element = new FakeElement("div");
        if (initialText.has(id)) element.textContent = initialText.get(id);
        if (initialClasses.has(id)) element.className = initialClasses.get(id);
        elements.set(id, element);
      }
      return elements.get(id);
    },
    createElement(tag) {
      return new FakeElement(tag);
    },
    addEventListener(name, handler) {
      // Voice-1：visibilitychange 等文档级事件需要能被测试触发
      if (!documentListeners[name]) documentListeners[name] = [];
      documentListeners[name].push(handler);
    }
  };

  // UX-1：默认关掉自动连接，让既有用例只走"手动点连接"的老路径；
  // 自动连接相关的用例在 options.storage 里显式覆盖成 "1"。
  // 值为 null 表示"这个 key 在启动时不存在"（用于测默认值补写）。
  const storage = new Map([["qidiPhone.resume", "1"], ["qidiPhone.autoConnect", "0"]]);
  if (options.storage) {
    Object.keys(options.storage).forEach((key) => {
      if (options.storage[key] === null) storage.delete(key);
      else storage.set(key, String(options.storage[key]));
    });
  }
  const cursorWrites = [];
  const cursorRemoves = [];
  const localStorage = {
    getItem(key) {
      return storage.has(key) ? storage.get(key) : null;
    },
    setItem(key, value) {
      storage.set(key, String(value));
      if (key.startsWith("qidiPhone.cursor.")) cursorWrites.push([key, String(value)]);
    },
    removeItem(key) {
      storage.delete(key);
      if (key.startsWith("qidiPhone.cursor.")) cursorRemoves.push(key);
    }
  };

  const scheduler = new FakeScheduler();
  const sockets = [];
  class TestWebSocket extends FakeWebSocket {
    constructor(url) {
      super(url);
      sockets.push(this);
    }
  }

  const windowListeners = {};
  const fetchCalls = [];
  const historyCalls = [];
  const sandbox = {
    console: { debug() {}, log: console.log, error: console.error },
    document,
    localStorage,
    navigator: { userAgent: "TestPhone/1.0" },
    location: {
      protocol: "http:",
      host: "phone.test",
      pathname: "/",
      search: options.search === undefined ? "?resume=1" : options.search,
      hash: options.hash || ""
    },
    history: {
      replaceState(state, title, url) {
        historyCalls.push({ state, title, url });
      }
    },
    fetch(url, init) {
      fetchCalls.push({ url, init });
      if (!options.fetch) return Promise.reject(new Error("fetch not stubbed"));
      return Promise.resolve(options.fetch(url, init));
    },
    WebSocket: TestWebSocket,
    getComputedStyle() {
      return { lineHeight: "22px" };
    },
    addEventListener(name, handler) {
      if (!windowListeners[name]) windowListeners[name] = [];
      windowListeners[name].push(handler);
    },
    setTimeout(handler, delayMs) {
      return scheduler.set(handler, delayMs);
    },
    clearTimeout(id) {
      scheduler.clear(id);
    }
  };
  if (options.secureStore) sandbox.QidiSecureStore = options.secureStore;
  if (options.fileReader) sandbox.FileReader = options.fileReader;
  // UX-3：注入后台保活桥；不注入 = 无桥（既有用例继续覆盖 no-op 路径）
  if (options.background) sandbox.QidiBackground = options.background;
  sandbox.window = sandbox;
  vm.createContext(sandbox);

  const mobileRoot = path.join(__dirname, "..");
  ["lib/qidi-protocol.js", "lib/qidi-interactions.js", "lib/qidi-plan.js", "lib/qidi-questions.js", "lib/qidi-steer.js", "lib/qidi-diff.js", "lib/qidi-subagent.js", "lib/qidi-pairing.js", "lib/qidi-attachments.js", "app.js"].forEach((relativePath) => {
    const filename = path.join(mobileRoot, relativePath);
    vm.runInContext(fs.readFileSync(filename, "utf8"), sandbox, { filename });
  });

  return {
    document,
    storage,
    cursorWrites,
    cursorRemoves,
    scheduler,
    sockets,
    windowListeners,
    documentListeners,
    fetchCalls,
    historyCalls,
    sandbox
  };
}

function flushPromises() {
  return new Promise((resolve) => setImmediate(resolve));
}

// 模拟真实浏览器 click 冒泡：元素处理器没 stopPropagation 就继续触发 document click。
function clickWithBubbling(harness, element) {
  let stopped = false;
  (element.listeners.click || []).forEach((handler) => handler({ stopPropagation() { stopped = true; } }));
  if (!stopped) {
    (harness.documentListeners.click || []).forEach((handler) => handler({ stopPropagation() {} }));
  }
}

function findAllByClass(root, className) {
  const matches = [];
  function visit(node) {
    if (node.classList.contains(className)) matches.push(node);
    node.children.forEach(visit);
  }
  visit(root);
  return matches;
}

function findOneByClass(root, className) {
  const matches = findAllByClass(root, className);
  assert.equal(matches.length, 1, `expected one .${className}, got ${matches.length}`);
  return matches[0];
}

// 注意：与 findAllByClass 一致，root 自身若命中 tag 也会计入
function findAllByTag(root, tag) {
  const matches = [];
  function visit(node) {
    if (node.tag === tag) matches.push(node);
    node.children.forEach(visit);
  }
  visit(root);
  return matches;
}

function typeValue(element, value) {
  element.value = value;
  (element.listeners.input || []).forEach((handler) => handler({ target: element }));
}

/* ---------------- UX-2 语音 / 图片附件 测试辅助 ---------------- */

// 最小 FileReader 替身：同步记录 result，异步触发 onload（与真实实现同样异步）
class FakeFileReader {
  constructor() {
    this.result = null;
    this.error = null;
    this.onload = null;
    this.onerror = null;
    this.failNext = false;
  }

  readAsDataURL(file) {
    if (file && file.readError) {
      this.error = new Error("read failed");
      const handler = this.onerror;
      if (handler) Promise.resolve().then(() => handler());
      return;
    }
    const type = (file && file.type) || "image/png";
    const base64 = (file && file.base64) || "QUJD";
    this.result = "data:" + type + ";base64," + base64;
    const handler = this.onload;
    if (handler) Promise.resolve().then(() => handler());
  }
}

function imageFile(name, bytes, options = {}) {
  return {
    name,
    size: bytes,
    type: options.type || "image/png",
    base64: options.base64 || "QUJD",
    readError: options.readError === true
  };
}

function chooseFiles(harness, files) {
  const input = harness.document.getElementById("in-files");
  input.files = files;
  (input.listeners.change || []).forEach((handler) => handler({ target: input }));
}

/* ---------------- Voice-1 语音（MediaRecorder / getUserMedia / Blob URL）辅助 ---------------- */

// 最小 Blob 替身：记录 type/parts/size，并带 base64 供 FakeFileReader 读回
class FakeBlob {
  constructor(parts, options = {}) {
    this.parts = Array.isArray(parts) ? parts : [];
    this.type = (options && options.type) || "";
    this.size = this.parts.reduce((sum, part) => {
      const bytes = part && (part.byteLength !== undefined ? part.byteLength : part.size);
      return sum + (typeof bytes === "number" ? bytes : 0);
    }, 0);
    this.base64 = (options && options.base64) || "QUJD";
  }
}

/* 把 MediaRecorder / getUserMedia / Blob / URL.createObjectURL / atob 注入沙箱。
 * 默认支持 audio/webm;codecs=opus（首选 mime），可覆盖成只支持 mp4 或全不支持。 */
function installRecording(harness, options = {}) {
  const recorders = [];
  const streams = [];
  const getUserMediaCalls = [];
  const created = [];
  const revoked = [];
  const supported = options.mimeTypes || ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"];
  const chunkBytes = options.chunkBytes === undefined ? 2048 : options.chunkBytes;
  const failure = options.getUserMediaError || null;

  class FakeMediaRecorder {
    constructor(stream, config = {}) {
      this.stream = stream;
      this.requestedMimeType = (config && config.mimeType) || "";
      this.mimeType = this.requestedMimeType || "audio/webm";
      this.state = "inactive";
      this.chunkBytes = chunkBytes;
      recorders.push(this);
    }

    start() {
      this.state = "recording";
    }

    stop() {
      this.state = "inactive";
      if (this.ondataavailable) {
        this.ondataavailable({
          data: { size: this.chunkBytes, byteLength: this.chunkBytes, type: this.mimeType }
        });
      }
      if (this.onstop) this.onstop();
    }

    static isTypeSupported(type) {
      if (options.noTypeSupport) return false;
      return supported.indexOf(type) >= 0;
    }
  }

  harness.sandbox.MediaRecorder = FakeMediaRecorder;
  harness.sandbox.navigator.mediaDevices = {
    getUserMedia(constraints) {
      getUserMediaCalls.push({ audio: !!(constraints && constraints.audio) });
      if (failure) return Promise.reject(new Error(failure));
      const track = {
        stopped: false,
        stop() {
          this.stopped = true;
        }
      };
      const stream = {
        tracks: [track],
        getTracks() {
          return this.tracks;
        }
      };
      streams.push(stream);
      return Promise.resolve(stream);
    }
  };
  harness.sandbox.Blob = FakeBlob;
  harness.sandbox.atob = (data) => Buffer.from(String(data), "base64").toString("binary");
  harness.sandbox.URL = {
    createObjectURL(blob) {
      const url = "blob:phone/" + (created.length + 1);
      created.push({ url, blob });
      return url;
    },
    revokeObjectURL(url) {
      revoked.push(url);
    }
  };
  if (!harness.sandbox.FileReader) harness.sandbox.FileReader = FakeFileReader;

  return { recorders, streams, getUserMediaCalls, created, revoked, supported };
}

function micEvent(harness, name) {
  const mic = harness.document.getElementById("btn-mic");
  (mic.listeners[name] || []).forEach((handler) => handler({ preventDefault() {} }));
}

function pressMic(harness) {
  micEvent(harness, "pointerdown");
}

function releaseMic(harness, name = "pointerup") {
  micEvent(harness, name);
}

function recordingBar(harness) {
  return harness.document.getElementById("recording-bar");
}

function audioBubbles(harness) {
  return findAllByClass(harness.document.getElementById("messages"), "audio-bubble");
}

function attachmentStrip(harness) {
  return harness.document.getElementById("attachment-strip");
}

function attachmentThumbs(harness) {
  return findAllByClass(attachmentStrip(harness), "attachment-thumb");
}

function systemMessages(harness) {
  return findAllByClass(harness.document.getElementById("messages"), "sys")
    .map((node) => node.textContent);
}

function updateMessage(sessionId, eventId, update, meta) {
  return {
    method: "session/update",
    params: {
      sessionId,
      update,
      _meta: Object.assign({ eventId }, meta || {})
    }
  };
}

function wrappedUpdateMessage(sessionId, eventId, update, meta) {
  return {
    method: "_x.ai/session_notification",
    params: {
      method: "x.ai/session/update",
      params: {
        sessionId,
        update,
        _meta: Object.assign({ eventId }, meta || {})
      }
    }
  };
}

function interjectionMessage(params, wrapped) {
  if (!wrapped) return { method: "x.ai/session/interjection", params };
  return {
    method: "_x.ai/session_notification",
    params: { method: "x.ai/session/interjection", params }
  };
}

function interjectionBubbles(harness) {
  return findAllByClass(harness.document.getElementById("messages"), "interjection-bubble");
}

function interjectionStatus(harness, index = 0) {
  return findOneByClass(interjectionBubbles(harness)[index], "interjection-status");
}

async function startRunningTurn(harness, text = "start the task") {
  const socket = await startSession(harness);
  const input = harness.document.getElementById("input");
  input.value = text;
  harness.document.getElementById("btn-send").click();
  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  assert.ok(prompt, "session/prompt should be sent");
  return { socket, input, prompt };
}

function planRequest(id, toolCallId, planContent) {
  return {
    jsonrpc: "2.0",
    id,
    method: "x.ai/exit_plan_mode",
    params: { sessionId: "sess-a", toolCallId, planContent }
  };
}

function questionRequest(id, toolCallId, questions, mode) {
  return {
    jsonrpc: "2.0",
    id,
    method: "x.ai/ask_user_question",
    params: { sessionId: "sess-a", toolCallId, questions, mode: mode || "default" }
  };
}

function modeUpdate(sessionId, eventId, currentModeId, meta) {
  return updateMessage(sessionId, eventId, {
    sessionUpdate: "current_mode_update",
    currentModeId
  }, meta);
}

async function startSession(harness, options = {}) {
  harness.document.getElementById("in-url").value = "ws://pc.test:2419/ws";
  harness.document.getElementById("in-secret").value = "secret";
  harness.document.getElementById("in-cwd").value = "/work/project";
  harness.document.getElementById("btn-connect").click();

  assert.equal(harness.sockets.length, 1);
  const socket = harness.sockets[0];
  socket.open();
  assert.equal(socket.sent[0].method, "initialize");
  const initializeResult = Object.assign(
    { agentCapabilities: { loadSession: true } },
    options.initializeResult || {}
  );
  socket.receive({ id: 1, result: initializeResult });
  await flushPromises();
  assert.equal(socket.sent.some((message) => message.method === "session/new"), true);
  const newResult = Object.assign({ sessionId: "sess-a" }, options.newResult || {});
  socket.receive({ id: 2, result: newResult });
  await flushPromises();
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-a");
  return socket;
}

test("app integration: initialize declares only implemented mobile capabilities", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const capabilities = socket.sent[0].params._meta.qidiMobile.capabilities;

  assert.equal(capabilities.modelSwitch, true, "modelSwitch must be true once the picker is implemented");
  assert.equal(capabilities.sessionList, true, "sessionList must be true once the server list is implemented");
  assert.deepEqual(socket.sent[0], {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: 1,
      clientCapabilities: {},
      _meta: {
        qidiMobile: {
          capabilities: {
            planMode: true,
            askUserQuestion: true,
            interject: true,
            modelSwitch: true,
            sessionList: true
          }
        }
      }
    }
  });
});

function sampleModelState(currentModelId = "model-a") {
  return {
    currentModelId,
    availableModels: [
      { modelId: "model-a", name: "Model A", description: "Fast & safe" },
      { modelId: "model-b", name: "Model B", description: "Deep reasoning" }
    ]
  };
}

function sampleModelInfo(modelId, name, meta) {
  return { modelId, name, _meta: meta };
}

function sampleReasoningMeta(effort) {
  const meta = {
    supportsReasoningEffort: true,
    reasoningEfforts: [
      { id: "quick", value: "low", label: "Quick" },
      { id: "balanced", value: "medium", label: "Balanced", default: true },
      { id: "deep", value: "high", label: "Deep", description: "Maximum reasoning" }
    ]
  };
  if (effort !== undefined) meta.reasoningEffort = effort;
  return meta;
}

function modelOptions(harness) {
  return findAllByClass(harness.document.getElementById("model-options"), "model-option");
}

function sampleSessionConfig() {
  return {
    options: [
      { category: "model", id: "ignored-model", label: "Ignored model", selected: true },
      { category: "mode", id: "low", label: "低", description: "Fast & light" },
      { category: "mode", id: "high", label: "高", description: "Deep & careful", selected: true }
    ]
  };
}

function reasoningOptions(harness) {
  return findAllByClass(harness.document.getElementById("reasoning-options"), "reasoning-option");
}

test("app integration: initialize modelState renders the current model and text-only options", async () => {
  const harness = createHarness();
  const maliciousName = '<img src=x onerror="alert(1)">';
  const maliciousDescription = "<b>not bold</b> & safe";
  await startSession(harness, {
    initializeResult: {
      meta: {
        modelState: {
          currentModelId: "model-a",
          availableModels: [
            { modelId: "model-a", name: maliciousName, description: maliciousDescription },
            { modelId: "model-b", name: "Model B" }
          ]
        }
      }
    }
  });

  const chip = harness.document.getElementById("model-chip");
  assert.equal(chip.classList.contains("hidden"), false);
  assert.equal(chip.textContent, maliciousName);
  chip.click();
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), false);

  const options = modelOptions(harness);
  assert.equal(options.length, 2);
  assert.equal(options[0].classList.contains("selected"), true);
  assert.equal(findOneByClass(options[0], "model-option-name").textContent, maliciousName);
  assert.equal(findOneByClass(options[0], "model-option-description").textContent, maliciousDescription);
  assert.equal(findAllByClass(options[0], "img").length, 0);
  assert.equal(findAllByClass(options[0], "b").length, 0);
});

test("app integration: session/new models replace initialize modelState", async () => {
  const harness = createHarness();
  await startSession(harness, {
    initializeResult: { meta: { modelState: sampleModelState("model-a") } },
    newResult: {
      models: {
        currentModelId: "model-b",
        availableModels: [{ modelId: "model-b", name: "New Session Model" }]
      }
    }
  });

  assert.equal(harness.document.getElementById("model-chip").textContent, "New Session Model");
  assert.equal(modelOptions(harness).length, 1);
});

test("app integration: session/load models replace the previous modelState", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    initializeResult: { meta: { modelState: sampleModelState("model-a") } },
    newResult: { models: sampleModelState("model-a") }
  });
  const reconnected = await reconnectToLoad(harness, socket);
  reconnected.socket.receive({
    id: reconnected.load.id,
    result: {
      models: {
        currentModelId: "model-b",
        availableModels: [{ modelId: "model-b", name: "Loaded Model" }]
      }
    }
  });
  await flushPromises();

  assert.equal(harness.document.getElementById("model-chip").textContent, "Loaded Model");
  assert.equal(modelOptions(harness).length, 1);
});

test("app integration: missing and empty model lists hide the selector without crashing", async () => {
  const missing = createHarness();
  await startSession(missing);
  assert.equal(missing.document.getElementById("model-chip").classList.contains("hidden"), true);

  const empty = createHarness();
  await startSession(empty, {
    initializeResult: { meta: { modelState: sampleModelState("model-a") } },
    newResult: { models: { currentModelId: "", availableModels: [] } }
  });
  assert.equal(empty.document.getElementById("model-chip").classList.contains("hidden"), true);
  empty.document.getElementById("model-chip").click();
  assert.equal(empty.document.getElementById("model-sheet").classList.contains("hidden"), true);
});

test("app integration: model selection is non-optimistic and blocks duplicate requests while pending", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, { newResult: { models: sampleModelState("model-a") } });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  const options = modelOptions(harness);
  options[1].click();

  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "session/set_model");
  assert.deepEqual(message.params, { sessionId: "sess-a", modelId: "model-b" });
  assert.equal(chip.textContent, "Model A");
  assert.equal(chip.disabled, true);
  assert.equal(options.every((option) => option.disabled), true);

  options[1].click();
  assert.equal(socket.sent.filter((item) => item.method === "session/set_model").length, 1);

  socket.receive({ id: message.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Model B");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);
});

test("app integration: failed model selection keeps the old model and shows a readable error", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, { newResult: { models: sampleModelState("model-a") } });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  modelOptions(harness)[1].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive({ id: message.id, error: { code: -32000, message: "model denied" } });
  await flushPromises();
  assert.equal(chip.textContent, "Model A");
  assert.equal(chip.disabled, false);
  assert.match(harness.document.getElementById("toast").textContent, /切换模型失败.*model denied/);
  assert.equal(modelOptions(harness).every((option) => option.disabled === false), true);
});

test("app integration: model_changed updates only the current session", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, { newResult: { models: sampleModelState("model-a") } });
  const chip = harness.document.getElementById("model-chip");

  socket.receive(updateMessage("sess-other", "sess-other-1", {
    sessionUpdate: "model_changed",
    model_id: "model-b",
    reasoning_effort: "high"
  }));
  assert.equal(chip.textContent, "Model A");

  socket.receive(updateMessage("sess-a", "sess-a-1", {
    sessionUpdate: "model_changed",
    model_id: "model-b",
    reasoning_effort: "high"
  }));
  assert.equal(chip.textContent, "Model B");
});

test("app integration: matching model_changed settles a pending switch before its RPC response", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, { newResult: { models: sampleModelState("model-a") } });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  modelOptions(harness)[1].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive(updateMessage("sess-a", "sess-a-1", {
    sessionUpdate: "model_changed",
    model_id: "model-b"
  }));
  assert.equal(chip.textContent, "Model B");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);

  socket.receive({ id: message.id, error: { code: -32000, message: "stale response" } });
  await flushPromises();
  assert.equal(chip.textContent, "Model B");
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: a newer remote model broadcast invalidates a pending switch response", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: {
        currentModelId: "model-a",
        availableModels: [
          { modelId: "model-a", name: "Model A" },
          { modelId: "model-b", name: "Model B" },
          { modelId: "model-c", name: "Model C" }
        ]
      }
    }
  });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  modelOptions(harness)[1].click();
  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.params.modelId, "model-b");

  socket.receive(updateMessage("sess-a", "sess-a-1", {
    sessionUpdate: "model_changed",
    model_id: "model-c"
  }));
  assert.equal(chip.textContent, "Model C");
  assert.equal(chip.disabled, true);

  socket.receive({ id: message.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Model C");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: a stale model error closes the sheet without replacing a newer broadcast", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: {
        currentModelId: "model-a",
        availableModels: [
          { modelId: "model-a", name: "Model A" },
          { modelId: "model-b", name: "Model B" },
          { modelId: "model-c", name: "Model C" }
        ]
      }
    }
  });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  modelOptions(harness)[1].click();
  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.params.modelId, "model-b");

  socket.receive(updateMessage("sess-a", "sess-a-1", {
    sessionUpdate: "model_changed",
    model_id: "model-c"
  }));
  assert.equal(chip.textContent, "Model C");
  assert.equal(chip.disabled, true);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), false);

  socket.receive({ id: message.id, error: { code: -32000, message: "stale error" } });
  await flushPromises();
  assert.equal(chip.textContent, "Model C");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: model switch response ModelInfo meta rebuilds reasoning options", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  modelOptions(harness)[1].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive({
    id: message.id,
    result: {
      meta: {
        model: sampleModelInfo("model-b", "Model B", sampleReasoningMeta("high"))
      }
    }
  });
  await flushPromises();
  assert.equal(chip.textContent, "Model B");

  chip.click();
  const section = harness.document.getElementById("reasoning-section");
  const options = reasoningOptions(harness);
  assert.equal(section.classList.contains("hidden"), false);
  assert.deepEqual(options.map((option) => option.getAttribute("data-effort-id")), ["quick", "balanced", "deep"]);
  assert.deepEqual(options.map((option) => option.getAttribute("data-effort-value")), ["low", "medium", "high"]);
  assert.equal(options[2].classList.contains("selected"), true, "meta.reasoningEffort wins over the default option");
  assert.equal(findOneByClass(options[2], "reasoning-option-description").textContent, "Maximum reasoning");

  options[0].click();
  const effortMessage = socket.sent[socket.sent.length - 1];
  assert.equal(effortMessage.method, "session/set_model");
  assert.deepEqual(effortMessage.params, {
    sessionId: "sess-a",
    modelId: "model-b",
    _meta: { reasoningEffort: "low" }
  }, "the canonical reasoningEfforts value must be sent, not its display id");
  socket.receive({ id: effortMessage.id, result: {} });
  await flushPromises();
  assert.equal(reasoningOptions(harness)[0].classList.contains("selected"), true);
});

test("app integration: remote model_changed rebuilds known model options and honors default then broadcast effort", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: {
        currentModelId: "model-a",
        availableModels: [
          sampleModelInfo("model-a", "Model A", sampleReasoningMeta("low")),
          sampleModelInfo("model-b", "Model B", sampleReasoningMeta())
        ]
      }
    }
  });
  const chip = harness.document.getElementById("model-chip");

  socket.receive(updateMessage("sess-a", "sess-a-model-meta-1", {
    sessionUpdate: "model_changed",
    model_id: "model-b"
  }));
  assert.equal(chip.textContent, "Model B");
  chip.click();
  let options = reasoningOptions(harness);
  assert.equal(harness.document.getElementById("reasoning-section").classList.contains("hidden"), false);
  assert.deepEqual(options.map((option) => option.getAttribute("data-effort-id")), ["quick", "balanced", "deep"]);
  assert.deepEqual(options.map((option) => option.getAttribute("data-effort-value")), ["low", "medium", "high"]);
  assert.equal(options[1].classList.contains("selected"), true, "default:true is used when meta.reasoningEffort is absent");

  socket.receive(updateMessage("sess-a", "sess-a-model-meta-2", {
    sessionUpdate: "model_changed",
    model_id: "model-b",
    reasoning_effort: "high"
  }));
  options = reasoningOptions(harness);
  assert.equal(options[2].classList.contains("selected"), true);
});

test("app integration: unsupported and unknown models hide the reasoning section", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: {
        currentModelId: "model-a",
        availableModels: [
          sampleModelInfo("model-a", "Model A", sampleReasoningMeta("low")),
          sampleModelInfo("model-b", "Model B", {
            supportsReasoningEffort: false,
            reasoningEfforts: [{ id: "deep", value: "high", label: "Deep" }]
          })
        ]
      }
    }
  });
  const chip = harness.document.getElementById("model-chip");

  socket.receive(updateMessage("sess-a", "sess-a-model-meta-3", {
    sessionUpdate: "model_changed",
    model_id: "model-b"
  }));
  chip.click();
  assert.equal(harness.document.getElementById("reasoning-section").classList.contains("hidden"), true);
  assert.equal(reasoningOptions(harness).length, 0);

  socket.receive(updateMessage("sess-a", "sess-a-model-meta-4", {
    sessionUpdate: "model_changed",
    model_id: "model-unknown"
  }));
  assert.equal(chip.textContent, "model-unknown");
  assert.equal(harness.document.getElementById("reasoning-section").classList.contains("hidden"), true);
  assert.equal(reasoningOptions(harness).length, 0);
});

test("app integration: session/new sessionConfig renders only mode options as text", async () => {
  const harness = createHarness();
  const maliciousLabel = '<img src=x onerror="alert(1)">';
  const maliciousDescription = "<b>not bold</b> & safe";
  await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: {
        "x.ai/sessionConfig": {
          options: [
            { category: "model", id: "model-a", label: "Model A", selected: true },
            { category: "mode", id: "low", label: "Low", description: "Fast" },
            { category: "mode", id: "high", label: maliciousLabel, description: maliciousDescription, selected: true }
          ]
        }
      }
    }
  });

  harness.document.getElementById("model-chip").click();
  const section = harness.document.getElementById("reasoning-section");
  const options = reasoningOptions(harness);
  assert.equal(section.classList.contains("hidden"), false);
  assert.equal(options.length, 2);
  assert.equal(options[0].getAttribute("data-effort-id"), "low");
  assert.equal(options[1].getAttribute("data-effort-id"), "high");
  assert.equal(options[1].classList.contains("selected"), true);
  assert.equal(options[1].getAttribute("aria-pressed"), "true");
  assert.equal(findOneByClass(options[1], "reasoning-option-name").textContent, maliciousLabel);
  assert.equal(findOneByClass(options[1], "reasoning-option-description").textContent, maliciousDescription);
  assert.equal(findAllByClass(options[1], "img").length, 0);
  assert.equal(findAllByClass(options[1], "b").length, 0);
});

test("app integration: models without mode options hide the reasoning section", async () => {
  const harness = createHarness();
  await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: {
        "x.ai/sessionConfig": {
          options: [{ category: "model", id: "model-a", label: "Model A", selected: true }]
        }
      }
    }
  });

  harness.document.getElementById("model-chip").click();
  assert.equal(harness.document.getElementById("reasoning-section").classList.contains("hidden"), true);
  assert.equal(reasoningOptions(harness).length, 0);
});

test("app integration: session/load sessionConfig replaces reasoning options", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  const reconnected = await reconnectToLoad(harness, socket);
  reconnected.socket.receive({
    id: reconnected.load.id,
    result: {
      models: sampleModelState("model-a"),
      _meta: {
        "x.ai/sessionConfig": {
          options: [
            { category: "mode", id: "low", label: "Low" },
            { category: "mode", id: "high", label: "High", selected: true }
          ]
        }
      }
    }
  });
  await flushPromises();

  harness.document.getElementById("model-chip").click();
  const options = reasoningOptions(harness);
  assert.equal(options.length, 2);
  assert.equal(options[0].classList.contains("selected"), false);
  assert.equal(options[1].classList.contains("selected"), true);
});

test("app integration: reasoning selection is non-optimistic and blocks duplicate requests", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  const chip = harness.document.getElementById("model-chip");
  chip.click();
  const options = reasoningOptions(harness);
  options[0].click();

  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "session/set_model");
  assert.deepEqual(message.params, {
    sessionId: "sess-a",
    modelId: "model-a",
    _meta: { reasoningEffort: "low" }
  });
  assert.equal(options[1].classList.contains("selected"), true, "selection must wait for the RPC response");
  assert.equal(options.every((option) => option.disabled), true);
  assert.equal(chip.disabled, true);

  options[0].click();
  assert.equal(socket.sent.filter((item) => item.method === "session/set_model").length, 1);

  socket.receive({ id: message.id, result: {} });
  await flushPromises();
  const settledOptions = reasoningOptions(harness);
  assert.equal(settledOptions[0].classList.contains("selected"), true);
  assert.equal(settledOptions[1].classList.contains("selected"), false);
  assert.equal(settledOptions.every((option) => option.disabled === false), true);
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);
});

test("app integration: failed reasoning selection keeps the previous effort", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  harness.document.getElementById("model-chip").click();
  const options = reasoningOptions(harness);
  options[0].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive({ id: message.id, error: { code: -32000, message: "effort denied" } });
  await flushPromises();
  const settledOptions = reasoningOptions(harness);
  assert.equal(settledOptions[1].classList.contains("selected"), true);
  assert.equal(settledOptions[0].classList.contains("selected"), false);
  assert.equal(settledOptions.every((option) => option.disabled === false), true);
  assert.match(harness.document.getElementById("toast").textContent, /切换推理强度失败.*effort denied/);
});

test("app integration: matching reasoning broadcast settles before a stale RPC response", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  harness.document.getElementById("model-chip").click();
  const options = reasoningOptions(harness);
  options[0].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive(updateMessage("sess-a", "sess-a-effort-1", {
    sessionUpdate: "model_changed",
    model_id: "model-a",
    reasoning_effort: "low"
  }));
  const broadcastOptions = reasoningOptions(harness);
  assert.equal(broadcastOptions[0].classList.contains("selected"), true);
  assert.equal(broadcastOptions[0].disabled, false);
  assert.equal(harness.document.getElementById("model-sheet").classList.contains("hidden"), true);

  socket.receive({ id: message.id, error: { code: -32000, message: "stale effort error" } });
  await flushPromises();
  assert.equal(reasoningOptions(harness)[0].classList.contains("selected"), true);
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: a newer reasoning broadcast invalidates a pending effort response", async () => {
  const harness = createHarness();
  const socket = await startSession(harness, {
    newResult: {
      models: sampleModelState("model-a"),
      _meta: { "x.ai/sessionConfig": sampleSessionConfig() }
    }
  });
  harness.document.getElementById("model-chip").click();
  const options = reasoningOptions(harness);
  options[0].click();
  const message = socket.sent[socket.sent.length - 1];

  socket.receive(updateMessage("sess-a", "sess-a-effort-2", {
    sessionUpdate: "model_changed",
    model_id: "model-a",
    reasoning_effort: "high"
  }));
  const broadcastOptions = reasoningOptions(harness);
  assert.equal(broadcastOptions[1].classList.contains("selected"), true);
  assert.equal(broadcastOptions[0].disabled, true);

  socket.receive({ id: message.id, result: {} });
  await flushPromises();
  const settledOptions = reasoningOptions(harness);
  assert.equal(settledOptions[1].classList.contains("selected"), true);
  assert.equal(settledOptions[0].disabled, false);
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: turn_completed usage shows total tokens and trusted USD", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const usage = harness.document.getElementById("head-usage");
  assert.equal(usage.classList.contains("hidden"), true);

  socket.receive(updateMessage("sess-a", "sess-a-usage-1", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 1234, costUsdTicks: 12500000000 }
  }));
  assert.equal(usage.classList.contains("hidden"), false);
  assert.equal(usage.textContent, "1234 tokens · $1.25");

  socket.receive(updateMessage("sess-a", "sess-a-usage-2", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 80, costUsdTks: 5000000000 }
  }));
  assert.equal(usage.textContent, "80 tokens · $0.5");
});

test("app integration: incomplete or partial usage never shows a trusted cost", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const usage = harness.document.getElementById("head-usage");

  socket.receive(updateMessage("sess-a", "sess-a-usage-3", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 50, costUsdTicks: 1000000000, usageIsIncomplete: true }
  }));
  assert.equal(usage.textContent, "50 tokens · 用量不完整");
  assert.doesNotMatch(usage.textContent, /\$/);

  socket.receive(updateMessage("sess-a", "sess-a-usage-4", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 60, costUsdTicks: 2000000000, costIsPartial: true }
  }));
  assert.equal(usage.textContent, "60 tokens · 用量不完整");
  assert.doesNotMatch(usage.textContent, /\$/);
});

test("app integration: missing usage does not fabricate zero and preserves the last display", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const usage = harness.document.getElementById("head-usage");

  socket.receive(updateMessage("sess-other", "sess-other-usage-1", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 999, costUsdTicks: 1000000000 }
  }));
  assert.equal(usage.classList.contains("hidden"), true);

  socket.receive(updateMessage("sess-a", "sess-a-usage-5", { sessionUpdate: "turn_completed" }));
  assert.equal(usage.classList.contains("hidden"), true);
  assert.equal(usage.textContent, "");

  socket.receive(updateMessage("sess-a", "sess-a-usage-6", {
    sessionUpdate: "turn_completed",
    usage: { totalTokens: 7 }
  }));
  assert.equal(usage.textContent, "7 tokens");

  socket.receive(updateMessage("sess-a", "sess-a-usage-7", { sessionUpdate: "turn_completed" }));
  assert.equal(usage.textContent, "7 tokens");
});

async function reconnectToLoad(harness, socket) {
  socket.readyState = 3;
  socket.onclose({});
  harness.scheduler.advance(1000);
  assert.equal(harness.sockets.length, 2);

  const nextSocket = harness.sockets[1];
  nextSocket.open();
  assert.equal(nextSocket.sent[0].method, "initialize");
  nextSocket.receive({ id: nextSocket.sent[0].id, result: { agentCapabilities: { loadSession: true } } });
  await flushPromises();
  const load = nextSocket.sent.find((message) => message.method === "session/load");
  assert.ok(load, "session/load should be sent after reconnect");
  return { socket: nextSocket, load };
}

async function prepareFullReplay(harness) {
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-10", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "old" }
  }));
  assert.match(harness.document.getElementById("messages").innerHTML, /old/);
  return reconnectToLoad(harness, socket);
}

test("app integration: reconnect sends the persisted cursor", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-10", { sessionUpdate: "future_update" }));

  const reconnected = await reconnectToLoad(harness, socket);
  assert.deepEqual(reconnected.load.params._meta, { cursor: "sess-a-10" });
});

test("app integration: first full replay clears and rebuilds the old DOM", async () => {
  const harness = createHarness();
  const reconnected = await prepareFullReplay(harness);
  reconnected.socket.receive(wrappedUpdateMessage("sess-a", "sess-a-11", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "fresh" }
  }, { isReplay: true }));

  const html = harness.document.getElementById("messages").innerHTML;
  assert.match(html, /fresh/);
  assert.doesNotMatch(html, /old/);
});

test("app integration: duplicate replay is dropped", async () => {
  const harness = createHarness();
  const reconnected = await prepareFullReplay(harness);
  const replay = wrappedUpdateMessage("sess-a", "sess-a-11", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "fresh" }
  }, { isReplay: true });

  reconnected.socket.receive(replay);
  reconnected.socket.receive(replay);
  const html = harness.document.getElementById("messages").innerHTML;
  assert.equal((html.match(/fresh/g) || []).length, 1);
});

test("app integration: unknown update types still advance the cursor", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-12", { sessionUpdate: "future_update" }));
  harness.scheduler.advance(500);
  assert.equal(harness.storage.get("qidiPhone.cursor.sess-a"), "sess-a-12");
});

test("app integration: interaction_resolved closes the matching permission UI", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 99,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-1", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);

  socket.receive(wrappedUpdateMessage("sess-a", "sess-a-13", {
    sessionUpdate: "interaction_resolved",
    toolCallId: "call-1"
  }));
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
});

test("app integration: unknown reverse requests return -32601", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({ id: 100, method: "x.ai/not_implemented", params: { tool_call_id: "call-x" } });
  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 100,
    error: { code: -32601, message: "Method not found" }
  });
});

test("app integration: permission response JSON shape is unchanged", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 101,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-2", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  harness.document.getElementById("perm-options").children[0].click();
  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 101,
    result: { outcome: { outcome: "selected", optionId: "allow-once" } }
  });
});

test("app integration: question requests render options and Other as text", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const questionText = "Which <database>?";
  socket.receive(questionRequest(300, "call-question-render", [{
    id: "question-id",
    question: questionText,
    options: [{ id: "option-id", label: "Redis", description: "<fast> & safe" }]
  }]));

  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("ask-sheet-title").textContent, "需要你的选择");

  const cards = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question");
  assert.equal(cards.length, 1);
  assert.equal(findOneByClass(cards[0], "ask-question-text").textContent, questionText);
  const optionButtons = findAllByClass(cards[0], "ask-option");
  assert.equal(optionButtons.length, 2);
  assert.equal(findOneByClass(optionButtons[0], "ask-option-label").textContent, "Redis");
  assert.equal(findOneByClass(optionButtons[0], "ask-option-description").textContent, "<fast> & safe");
  assert.equal(optionButtons[1].textContent, "Other");
  assert.equal(findOneByClass(cards[0], "ask-other-wrap").classList.contains("hidden"), true);
  assert.equal(findAllByClass(cards[0], "img").length, 0);
});

test("app integration: single-select submit uses the question text as the answer key", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(301, "call-question-single", [{
    id: "opaque-question-id",
    question: "Which database?",
    options: [{ id: "opaque-option-id", label: "Redis", description: "In memory" }]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  findAllByClass(card, "ask-option")[0].click();
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 301,
    result: {
      outcome: "accepted",
      answers: { "Which database?": ["Redis"] }
    }
  });
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);
});

test("app integration: duplicate labels select by index and keep their own preview", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(320, "call-question-duplicate-single", [{
    question: "Choose",
    options: [
      { label: "Same", preview: "first preview" },
      { label: "Same", preview: "second preview" }
    ]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[1].click();
  assert.equal(options[0].classList.contains("selected"), false);
  assert.equal(options[1].classList.contains("selected"), true);
  assert.equal(findOneByClass(card, "ask-preview").textContent, "second preview");
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 320,
    result: {
      outcome: "accepted",
      answers: { Choose: ["Same"] },
      annotations: { Choose: { preview: "second preview" } }
    }
  });
});

test("app integration: duplicate labels remain independently selectable in multi-select", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(321, "call-question-duplicate-multi", [{
    question: "Choose many",
    multiSelect: true,
    options: [{ label: "Same" }, { label: "Same" }]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[0].click();
  options[1].click();
  assert.equal(options[0].classList.contains("selected"), true);
  assert.equal(options[1].classList.contains("selected"), true);
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 321,
    result: {
      outcome: "accepted",
      answers: { "Choose many": ["Same", "Same"] }
    }
  });
});

test("app integration: a real option labeled Other does not select freeform Other", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(318, "call-question-real-other", [{
    question: "Choose",
    options: [{ label: "Other", description: "real option" }]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[0].click();
  assert.equal(options[0].classList.contains("selected"), true);
  assert.equal(options[1].classList.contains("selected"), false);
  assert.equal(findOneByClass(card, "ask-other-wrap").classList.contains("hidden"), true);
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 318,
    result: {
      outcome: "accepted",
      answers: { Choose: ["Other"] }
    }
  });
});

test("app integration: multi-select keeps real Other and freeform Other independent", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(319, "call-question-multi-other", [{
    question: "Choose",
    multiSelect: true,
    options: [{ label: "Other", description: "real option" }]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[0].click();
  assert.equal(options[0].classList.contains("selected"), true);
  assert.equal(options[1].classList.contains("selected"), false);
  assert.equal(findOneByClass(card, "ask-other-wrap").classList.contains("hidden"), true);

  options[1].click();
  assert.equal(options[0].classList.contains("selected"), true);
  assert.equal(options[1].classList.contains("selected"), true);
  assert.equal(findOneByClass(card, "ask-other-wrap").classList.contains("hidden"), false);
  typeValue(findOneByClass(card, "ask-other-input"), "freeform note");
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 319,
    result: {
      outcome: "accepted",
      answers: { Choose: ["Other"] },
      annotations: { Choose: { notes: "freeform note" } }
    }
  });
});

test("app integration: multi-select submit returns one array element per label", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(302, "call-question-multi", [{
    question: "Which features?",
    multi_select: true,
    options: [
      { label: "Search", description: "Find code" },
      { label: "Tests", description: "Run checks" }
    ]
  }]));

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[0].click();
  options[1].click();
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 302,
    result: {
      outcome: "accepted",
      answers: { "Which features?": ["Search", "Tests"] }
    }
  });
});

test("app integration: Other notes and single-select preview produce annotations", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(303, "call-question-annotations", [
    {
      question: "Which database?",
      options: [{ label: "Redis", description: "In memory", preview: "<div>cache preview</div>" }]
    },
    {
      question: "Which extras?",
      multiSelect: true,
      options: [{ label: "Metrics", description: "Counters" }]
    }
  ]));

  const cards = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question");
  findAllByClass(cards[0], "ask-option")[0].click();
  assert.equal(findOneByClass(cards[0], "ask-preview").textContent, "<div>cache preview</div>");
  assert.equal(findOneByClass(cards[0], "ask-preview").classList.contains("hidden"), false);

  const extraOptions = findAllByClass(cards[1], "ask-option");
  extraOptions[0].click();
  extraOptions[1].click();
  const otherInput = findOneByClass(cards[1], "ask-other-input");
  assert.equal(findOneByClass(cards[1], "ask-other-wrap").classList.contains("hidden"), false);
  typeValue(otherInput, "use structured logs");
  harness.document.getElementById("ask-submit").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 303,
    result: {
      outcome: "accepted",
      answers: {
        "Which database?": ["Redis"],
        "Which extras?": ["Metrics"]
      },
      annotations: {
        "Which database?": { preview: "<div>cache preview</div>" },
        "Which extras?": { notes: "use structured logs" }
      }
    }
  });
});

test("app integration: cancelling a question returns the exact cancelled shape", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(304, "call-question-cancel", [{ question: "Continue?", options: [] }]));
  harness.document.getElementById("ask-cancel").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 304,
    result: { outcome: "cancelled" }
  });
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);
});

test("app integration: question backdrop click is also cancel", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(305, "call-question-backdrop", [{ question: "Continue?", options: [] }]));
  harness.document.getElementById("ask-backdrop").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 305,
    result: { outcome: "cancelled" }
  });
});

test("app integration: plan mode shows chat and skip while default mode hides them", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(306, "call-question-default", [{ question: "Default?", options: [] }]));
  assert.equal(harness.document.getElementById("ask-chat").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("ask-skip").classList.contains("hidden"), true);
  harness.document.getElementById("ask-cancel").click();

  socket.receive(questionRequest(307, "call-question-plan", [{ question: "Plan?", options: [] }], "plan"));
  assert.equal(harness.document.getElementById("ask-chat").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("ask-skip").classList.contains("hidden"), false);
});

test("app integration: chat and skip return partial answers without Other notes", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(308, "call-question-chat", [{
    question: "Which features?",
    multiSelect: true,
    options: [{ label: "Search" }, { label: "Tests" }]
  }], "plan"));
  let card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  let options = findAllByClass(card, "ask-option");
  options[0].click();
  options[1].click();
  options[2].click();
  typeValue(findOneByClass(card, "ask-other-input"), "notes must stay out of partial answers");
  harness.document.getElementById("ask-chat").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 308,
    result: {
      outcome: "chat_about_this",
      partial_answers: { "Which features?": "Search, Tests" }
    }
  });

  socket.receive(questionRequest(309, "call-question-skip", [{ question: "Anything else?", options: [] }], "plan"));
  card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  findAllByClass(card, "ask-option")[0].click();
  typeValue(findOneByClass(card, "ask-other-input"), "do not include these notes");
  harness.document.getElementById("ask-skip").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 309,
    result: {
      outcome: "skip_interview",
      partial_answers: { "Anything else?": "Other" }
    }
  });
});

test("app integration: zero-answer and empty Other submits are blocked", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(310, "call-question-empty", [{ question: "Pick one", options: [{ label: "A" }] }]));
  const sentBefore = socket.sent.length;
  harness.document.getElementById("ask-submit").click();

  assert.equal(socket.sent.length, sentBefore);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);
  assert.match(harness.document.getElementById("toast").textContent, /至少回答一个问题/);

  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  const options = findAllByClass(card, "ask-option");
  options[1].click();
  assert.equal(findOneByClass(card, "ask-other-wrap").classList.contains("hidden"), false);
  harness.document.getElementById("ask-submit").click();

  assert.equal(socket.sent.length, sentBefore);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);
  assert.match(harness.document.getElementById("toast").textContent, /至少回答一个问题/);
});

test("app integration: a closed WebSocket keeps the question sheet open after send failure", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(311, "call-question-offline", [{ question: "Pick one", options: [{ label: "A" }] }]));
  const card = findAllByClass(harness.document.getElementById("ask-questions"), "ask-question")[0];
  findAllByClass(card, "ask-option")[0].click();
  socket.readyState = 3;
  const sentBefore = socket.sent.length;
  harness.document.getElementById("ask-submit").click();

  assert.equal(socket.sent.length, sentBefore);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);
  assert.match(harness.document.getElementById("toast").textContent, /连接未就绪/);
});

test("app integration: interaction_resolved closes the current question sheet", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(questionRequest(312, "call-question-resolve-current", [{ question: "Continue?", options: [] }]));
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);

  socket.receive(wrappedUpdateMessage("sess-a", "sess-a-20", {
    sessionUpdate: "interaction_resolved",
    tool_call_id: "call-question-resolve-current"
  }));
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);
});

test("app integration: interaction_resolved removes a queued question without disturbing the current permission", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 313,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-permission-before-question", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  socket.receive(questionRequest(314, "call-question-resolve-queued", [{ question: "Continue?", options: [] }]));

  socket.receive(wrappedUpdateMessage("sess-a", "sess-a-21", {
    sessionUpdate: "interaction_resolved",
    toolCallId: "call-question-resolve-queued"
  }));
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("perm-options").children[0].click();
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);
});

test("app integration: permission, plan, and question requests share one non-overlapping FIFO", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 315,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-fifo-permission", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  socket.receive(planRequest(316, "call-fifo-plan", "# Second"));
  socket.receive(questionRequest(317, "call-fifo-question", [{ question: "Third?", options: [{ label: "Yes" }] }]));

  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("perm-options").children[0].click();
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("plan-approve").click();
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("ask-sheet").classList.contains("hidden"), false);
});

test("app integration: 100 streaming chunks do not synchronously write localStorage", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const writesBefore = harness.cursorWrites.length;

  for (let i = 1; i <= 100; i += 1) {
    socket.receive(updateMessage("sess-a", "sess-a-" + i, { sessionUpdate: "future_update" }));
  }
  assert.equal(harness.cursorWrites.length, writesBefore);

  harness.scheduler.advance(499);
  assert.equal(harness.cursorWrites.length, writesBefore);
  harness.scheduler.advance(1);
  assert.equal(harness.cursorWrites.length, writesBefore + 1);
  assert.equal(harness.cursorWrites[writesBefore][1], "sess-a-100");
});

test("app integration: current_mode_update updates the chip and Plan banner", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");
  const banner = harness.document.getElementById("plan-mode-banner");

  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.getAttribute("aria-pressed"), "false");
  assert.equal(banner.classList.contains("hidden"), true);

  socket.receive(modeUpdate("sess-a", "sess-a-1", "plan"));
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.getAttribute("aria-pressed"), "true");
  assert.equal(chip.classList.contains("plan"), true);
  assert.equal(banner.classList.contains("hidden"), false);
  assert.equal(banner.textContent, "Plan 模式：编辑受限，Shell 按权限策略执行");

  socket.receive(modeUpdate("sess-a", "sess-a-2", "default"));
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.getAttribute("aria-pressed"), "false");
  assert.equal(chip.classList.contains("plan"), false);
  assert.equal(banner.classList.contains("hidden"), true);
});

test("app integration: clicking the mode chip sends session/set_mode once while pending", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "session/set_mode");
  assert.deepEqual(message.params, { sessionId: "sess-a", modeId: "plan" });
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, true);

  chip.click();
  assert.equal(socket.sent.filter((item) => item.method === "session/set_mode").length, 1);

  socket.receive({ id: message.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, false);
});

test("app integration: a mode switch times out after ten seconds and rolls back", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  assert.equal(socket.sent[socket.sent.length - 1].method, "session/set_mode");
  harness.scheduler.advance(9999);
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, true);
  assert.equal(harness.document.getElementById("toast").textContent, "");

  harness.scheduler.advance(1);
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.getAttribute("aria-pressed"), "false");
  assert.equal(chip.classList.contains("plan"), false);
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("plan-mode-banner").classList.contains("hidden"), true);
  assert.match(harness.document.getElementById("toast").textContent, /超时/);
});

test("app integration: a failed mode switch rolls back to Agent", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "session/set_mode");
  assert.equal(chip.textContent, "Plan");

  socket.receive({ id: message.id, error: { code: -32000, message: "mode denied" } });
  await flushPromises();
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.getAttribute("aria-pressed"), "false");
  assert.equal(chip.classList.contains("plan"), false);
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("plan-mode-banner").classList.contains("hidden"), true);
  assert.match(harness.document.getElementById("toast").textContent, /mode denied/);
});

test("app integration: a matching mode update settles the pending switch before its RPC response", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  const message = socket.sent[socket.sent.length - 1];
  socket.receive(modeUpdate("sess-a", "sess-a-1", "plan"));
  assert.equal(chip.disabled, false);

  socket.receive({ id: message.id, error: { code: -32000, message: "stale response" } });
  await flushPromises();
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("toast").textContent, "");

  harness.scheduler.advance(10000);
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, false);
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: an old settled timeout cannot roll back a newer mode request", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  const first = socket.sent[socket.sent.length - 1];
  socket.receive(modeUpdate("sess-a", "sess-a-1", "plan"));
  harness.scheduler.advance(5000);

  chip.click();
  const second = socket.sent[socket.sent.length - 1];
  assert.equal(second.method, "session/set_mode");
  assert.deepEqual(second.params, { sessionId: "sess-a", modeId: "default" });
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.disabled, true);

  harness.scheduler.advance(5000);
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.disabled, true);
  assert.equal(harness.document.getElementById("toast").textContent, "");

  socket.receive({ id: second.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.disabled, false);
  assert.notEqual(first.id, second.id);
});

test("app integration: a late response from a timed-out request cannot overwrite a newer mode", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");

  chip.click();
  const first = socket.sent[socket.sent.length - 1];
  harness.scheduler.advance(10000);
  assert.equal(chip.textContent, "Agent");
  assert.equal(chip.disabled, false);

  chip.click();
  const second = socket.sent[socket.sent.length - 1];
  assert.equal(second.method, "session/set_mode");
  assert.deepEqual(second.params, { sessionId: "sess-a", modeId: "plan" });
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, true);

  socket.receive({ id: first.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, true);

  socket.receive({ id: second.id, result: {} });
  await flushPromises();
  assert.equal(chip.textContent, "Plan");
  assert.equal(chip.disabled, false);
});

test("app integration: plan requests render Markdown and all three actions", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("plan-feedback").value = "stale feedback";
  socket.receive(planRequest(200, "call-plan", "# 实施\n\n- **第一步**\n- 第二步"));

  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
  assert.match(harness.document.getElementById("plan-content").innerHTML, /<h1>实施<\/h1>/);
  assert.match(harness.document.getElementById("plan-content").innerHTML, /<strong>第一步<\/strong>/);
  assert.equal(harness.document.getElementById("plan-feedback").value, "");
  assert.equal(harness.document.getElementById("plan-approve").textContent, "批准执行");
  assert.equal(harness.document.getElementById("plan-revise").textContent, "要求修改");
  assert.equal(harness.document.getElementById("plan-abandon").textContent, "放弃");

  const sentBefore = socket.sent.length;
  harness.document.getElementById("plan-backdrop").click();
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
  assert.equal(socket.sent.length, sentBefore);
});

test("app integration: an empty plan body shows the specified placeholder", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(201, "call-empty", "   "));
  assert.equal(harness.document.getElementById("plan-content").innerHTML, "未提供计划正文");
});

test("app integration: approving a plan returns the exact Rust response shape", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(202, "call-approve", "# Plan"));
  harness.document.getElementById("plan-approve").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 202,
    result: { outcome: "approved" }
  });
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
});

test("app integration: revising a plan returns trimmed non-empty feedback", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(203, "call-revise", "# Plan"));
  harness.document.getElementById("plan-feedback").value = "  Add error handling  ";
  harness.document.getElementById("plan-revise").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 203,
    result: { outcome: "cancelled", feedback: "Add error handling" }
  });
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
});

test("app integration: abandoning a plan returns no feedback field", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(204, "call-abandon", "# Plan"));
  harness.document.getElementById("plan-feedback").value = "must be ignored";
  harness.document.getElementById("plan-abandon").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    id: 204,
    result: { outcome: "abandoned" }
  });
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
});

test("app integration: empty revision feedback does not send and keeps the sheet open", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(205, "call-empty-feedback", "# Plan"));
  const sentBefore = socket.sent.length;
  harness.document.getElementById("plan-feedback").value = " \n\t ";
  harness.document.getElementById("plan-revise").click();

  assert.equal(socket.sent.length, sentBefore);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("plan-feedback").focused, true);
  assert.match(harness.document.getElementById("toast").textContent, /修改意见/);
});

test("app integration: interaction_resolved closes the current plan sheet", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(206, "call-resolve-current", "# Plan"));
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);

  socket.receive(wrappedUpdateMessage("sess-a", "sess-a-3", {
    sessionUpdate: "interaction_resolved",
    tool_call_id: "call-resolve-current"
  }));
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
});

test("app integration: interaction_resolved removes a queued plan without disturbing the current permission", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 207,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-permission", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  socket.receive(planRequest(208, "call-resolve-queued", "# Plan"));

  socket.receive(wrappedUpdateMessage("sess-a", "sess-a-4", {
    sessionUpdate: "interaction_resolved",
    toolCallId: "call-resolve-queued"
  }));
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("perm-options").children[0].click();
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
});

test("app integration: permission then plan requests display in FIFO order without overlap", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 209,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-first", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  socket.receive(planRequest(210, "call-second", "# Second"));

  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("perm-options").children[0].click();
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
});

test("app integration: plan then permission requests display in FIFO order without overlap", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(planRequest(211, "call-plan-first", "# First"));
  socket.receive({
    id: 212,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-permission-second", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });

  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);

  harness.document.getElementById("plan-approve").click();
  assert.equal(harness.document.getElementById("plan-sheet").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
});

test("app integration: session load resets mode before replay corrects it", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const chip = harness.document.getElementById("mode-chip");
  socket.receive(modeUpdate("sess-a", "sess-a-5", "plan"));
  assert.equal(chip.textContent, "Plan");

  const reconnected = await reconnectToLoad(harness, socket);
  assert.equal(chip.textContent, "Agent");
  assert.equal(harness.document.getElementById("plan-mode-banner").classList.contains("hidden"), true);

  reconnected.socket.receive(modeUpdate("sess-a", "sess-a-6", "plan", { isReplay: true }));
  assert.equal(chip.textContent, "Plan");
  assert.equal(harness.document.getElementById("plan-mode-banner").classList.contains("hidden"), false);
});

test("app integration: new session detaches the old session before creating a replacement", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const sentBefore = socket.sent.length;
  harness.document.getElementById("menu-new").click();

  const switched = socket.sent.slice(sentBefore);
  assert.deepEqual(switched, [{
    jsonrpc: "2.0",
    id: switched[0].id,
    method: "x.ai/session/detach",
    params: { sessionId: "sess-a" }
  }]);
  assert.equal(switched.some((message) => message.method === "session/close"), false);

  socket.receive({ id: switched[0].id, result: { success: true } });
  await flushPromises();
  const created = socket.sent.slice(sentBefore).find((message) => message.method === "session/new");
  assert.ok(created, "session/new should follow a successful detach");
  socket.receive({ id: created.id, result: { sessionId: "sess-b" } });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-b");
  assert.equal(socket.sent.some((message) => message.method === "session/close"), false);
});

test("app integration: new session still creates a replacement when detach fails", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const sentBefore = socket.sent.length;
  harness.document.getElementById("menu-new").click();

  const detach = socket.sent[sentBefore];
  assert.equal(detach.method, "x.ai/session/detach");
  assert.deepEqual(detach.params, { sessionId: "sess-a" });
  socket.receive({ id: detach.id, error: { code: -32601, message: "Method not found" } });
  await flushPromises();

  const created = socket.sent.slice(sentBefore).find((message) => message.method === "session/new");
  assert.ok(created, "session/new should still follow a failed detach");
  socket.receive({ id: created.id, result: { sessionId: "sess-b" } });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-b");
  assert.equal(socket.sent.some((message) => message.method === "session/close"), false);
});

test("app integration: opening the session list requests and renders text-only server rows", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();

  const request = socket.sent[socket.sent.length - 1];
  assert.equal(request.method, "x.ai/session/list");
  assert.deepEqual(request.params, { cwd: "/work/project", limit: 50 });
  assert.equal(findOneByClass(harness.document.getElementById("session-list"), "list-status").textContent, "正在加载会话…");

  const maliciousTitle = '<img src=x onerror="alert(1)">';
  const maliciousSummary = "<script>alert(2)</script> & summary";
  const maliciousKind = "<b>build</b>";
  socket.receive({
    id: request.id,
    result: {
      sessions: [{ sessionId: "sess-decoy", title: "Legacy decoy" }],
      result: {
        sessions: [
          {
            sessionId: "sess-server",
            title: maliciousTitle,
            summary: "ignored summary",
            cwd: "/work/alpha",
            updatedAt: new Date().toISOString(),
            _meta: { "x.ai/session": { kind: maliciousKind } }
          },
          {
            sessionId: "sess-summary",
            title: "",
            summary: maliciousSummary,
            cwd: "/work/beta",
            lastActiveAt: "2020-01-02T03:04:05Z"
          }
        ]
      }
    }
  });
  await flushPromises();

  const rows = findAllByClass(harness.document.getElementById("session-list"), "session-row");
  assert.equal(rows.length, 2);
  assert.equal(rows[0].getAttribute("data-session-source"), "server");
  assert.equal(rows[0].getAttribute("data-session-id"), "sess-server");
  assert.equal(rows[0].getAttribute("data-session-kind"), maliciousKind);
  assert.equal(findOneByClass(rows[0], "session-name").textContent, maliciousTitle);
  assert.match(findOneByClass(rows[0], "session-preview").textContent, /alpha/);
  assert.match(findOneByClass(rows[0], "session-preview").textContent, /build/);
  assert.notEqual(findOneByClass(rows[0], "session-time").textContent, "");
  assert.equal(findAllByClass(rows[0], "avatar").length, 1, "only the static avatar image may exist");
  assert.equal(rows[0].children.filter((child) => child.tag === "img").length, 1);
  assert.equal(findAllByClass(rows[0], "b").length, 0);
  assert.equal(findOneByClass(rows[1], "session-name").textContent, maliciousSummary);
  assert.notEqual(findOneByClass(rows[1], "session-time").textContent, "");
});

test("app integration: legacy unwrapped session list results remain compatible", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const request = socket.sent[socket.sent.length - 1];

  socket.receive({
    id: request.id,
    result: { sessions: [{ sessionId: "sess-legacy", title: "Legacy result", cwd: "/work/legacy" }] }
  });
  await flushPromises();

  const rows = findAllByClass(harness.document.getElementById("session-list"), "session-row");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].getAttribute("data-session-id"), "sess-legacy");
  assert.equal(findOneByClass(rows[0], "session-name").textContent, "Legacy result");
});

test("app integration: session search debounces for 250ms and drops stale responses", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const first = socket.sent[socket.sent.length - 1];
  assert.equal(first.method, "x.ai/session/list");

  const search = harness.document.getElementById("session-search");
  typeValue(search, "old");
  harness.scheduler.advance(249);
  assert.equal(socket.sent.filter((item) => item.method === "x.ai/session/list").length, 1);

  typeValue(search, "new");
  harness.scheduler.advance(249);
  assert.equal(socket.sent.filter((item) => item.method === "x.ai/session/list").length, 1);
  harness.scheduler.advance(1);
  const requests = socket.sent.filter((item) => item.method === "x.ai/session/list");
  assert.equal(requests.length, 2);
  const second = requests[1];
  assert.notEqual(second.id, first.id);
  assert.deepEqual(second.params, { cwd: "/work/project", query: "new", limit: 50 });

  socket.receive({ id: second.id, result: { result: { sessions: [{ sessionId: "sess-new", title: "New result" }] } } });
  await flushPromises();
  socket.receive({ id: first.id, result: { result: { sessions: [{ sessionId: "sess-old", title: "Old result" }] } } });
  await flushPromises();

  const rows = findAllByClass(harness.document.getElementById("session-list"), "session-row");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].getAttribute("data-session-id"), "sess-new");
  assert.equal(findOneByClass(rows[0], "session-name").textContent, "New result");
});

test("app integration: empty server results render the empty state", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const request = socket.sent[socket.sent.length - 1];

  socket.receive({ id: request.id, result: { result: { sessions: [] } } });
  await flushPromises();
  assert.equal(findAllByClass(harness.document.getElementById("session-list"), "session-row").length, 0);
  assert.match(findOneByClass(harness.document.getElementById("session-list"), "list-empty").textContent, /还没有会话/);
});

test("app integration: list errors keep local history fallback and a non-blocking notice", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const localTitle = '<svg onload="alert(3)"></svg> local';
  harness.storage.set("qidiPhone.history", JSON.stringify([
    { id: "sess-local", t: Date.now(), cwd: "/work/local", title: localTitle }
  ]));
  harness.document.getElementById("btn-back").click();
  const request = socket.sent[socket.sent.length - 1];

  socket.receive({ id: request.id, error: { code: -32000, message: "list unavailable" } });
  await flushPromises();
  const notice = harness.document.getElementById("session-list-notice");
  const rows = findAllByClass(harness.document.getElementById("session-list"), "session-row");
  assert.equal(harness.document.getElementById("view-list").classList.contains("hidden"), false);
  assert.equal(notice.classList.contains("hidden"), false);
  assert.match(notice.textContent, /服务器会话加载失败，已显示本地历史.*list unavailable/);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].getAttribute("data-session-source"), "local");
  assert.equal(findOneByClass(rows[0], "session-name").textContent, localTitle);
  assert.equal(findAllByClass(rows[0], "svg").length, 0);

  typeValue(harness.document.getElementById("session-search"), "local");
  assert.equal(notice.classList.contains("hidden"), true, "a new search must clear the stale error notice");
  assert.equal(findOneByClass(harness.document.getElementById("session-list"), "list-status").textContent, "正在加载会话…");
});

test("app integration: clicking a server session uses the existing session/load flow", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const listRequest = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: listRequest.id,
    result: { result: { sessions: [{ sessionId: "sess-b", title: "Server session", cwd: "/work/project" }] } }
  });
  await flushPromises();

  const sentBefore = socket.sent.length;
  findOneByClass(harness.document.getElementById("session-list"), "session-row").click();
  const switched = socket.sent.slice(sentBefore);
  assert.equal(switched[0].method, "x.ai/session/detach");
  assert.deepEqual(switched[0].params, { sessionId: "sess-a" });
  const load = switched.find((message) => message.method === "session/load");
  assert.ok(load, "session/load should follow detach");
  assert.deepEqual(load.params, { sessionId: "sess-b", cwd: "/work/project", mcpServers: [] });
  assert.equal(switched.some((message) => /fork|handoff/i.test(message.method)), false);

  socket.receive({ id: switched[0].id, error: { code: -32601, message: "Method not found" } });
  socket.receive({ id: load.id, result: { models: sampleModelState("model-b") } });
  await flushPromises();
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-b");
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
});

test("app integration: resuming another session detaches the old session before loading", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.storage.set("qidiPhone.history", JSON.stringify([
    { id: "sess-b", t: Date.now(), cwd: "/work/project", title: "Other session" }
  ]));
  harness.document.getElementById("menu-history").click();
  const sentBefore = socket.sent.length;
  findOneByClass(harness.document.getElementById("session-list"), "session-row").click();

  const switched = socket.sent.slice(sentBefore);
  assert.deepEqual(switched[0], {
    jsonrpc: "2.0",
    id: switched[0].id,
    method: "x.ai/session/detach",
    params: { sessionId: "sess-a" }
  });
  const load = switched.find((message) => message.method === "session/load");
  assert.ok(load, "session/load should follow detach without waiting for its response");
  assert.deepEqual(load.params, { sessionId: "sess-b", cwd: "/work/project", mcpServers: [] });
  assert.equal(switched.some((message) => message.method === "session/close"), false);

  socket.receive({ id: switched[0].id, error: { code: -32601, message: "Method not found" } });
  socket.receive({ id: load.id, result: {} });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-b");
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
  assert.equal(socket.sent.some((message) => message.method === "session/close"), false);
});

test("app integration: disconnect only closes the WebSocket", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const sentBefore = socket.sent.length;
  harness.document.getElementById("menu-disconnect").click();

  assert.equal(socket.readyState, 3);
  assert.equal(socket.sent.length, sentBefore);
  assert.equal(socket.sent.some((message) => message.method === "x.ai/session/detach"), false);
  assert.equal(socket.sent.some((message) => message.method === "session/close"), false);
  assert.equal(harness.document.getElementById("view-connect").classList.contains("hidden"), false);

  harness.scheduler.advance(60000);
  assert.equal(harness.sockets.length, 1, "intentional disconnect must not reconnect");
});

// UX-3 后台保活：桥调用只在"会话就绪"与"用户主动断开"两个时刻发生
function recordingBackgroundBridge(calls, options = {}) {
  const record = (name) => () => {
    calls.push(name);
    if (options.throws) throw new Error("bridge boom");
  };
  return {
    start: options.missingStart ? undefined : record("start"),
    stop: options.missingStop ? undefined : record("stop")
  };
}

test("app integration: session ready calls QidiBackground.start once", async () => {
  const calls = [];
  const harness = createHarness({ background: recordingBackgroundBridge(calls) });

  assert.deepEqual(calls, [], "no keep-alive traffic before the session is ready");
  await startSession(harness);

  assert.deepEqual(calls, ["start"]);
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
});

test("app integration: user disconnect calls QidiBackground.stop", async () => {
  const calls = [];
  const harness = createHarness({ background: recordingBackgroundBridge(calls) });
  const socket = await startSession(harness);

  harness.document.getElementById("menu-disconnect").click();

  assert.deepEqual(calls, ["start", "stop"]);
  assert.equal(socket.readyState, 3);
  assert.equal(harness.document.getElementById("view-connect").classList.contains("hidden"), false);
});

test("app integration: network drop and reconnect never stop the background service", async () => {
  const calls = [];
  const harness = createHarness({ background: recordingBackgroundBridge(calls) });
  const socket = await startSession(harness);

  socket.readyState = 3;
  socket.onclose({});
  harness.scheduler.advance(1000);
  assert.deepEqual(calls, ["start"], "the reconnect flow must not stop the foreground service");

  const reconnected = await reconnectToLoad(harness, socket);
  assert.deepEqual(calls, ["start"], "still no stop while the session is not ready yet");
  reconnected.socket.receive({ id: reconnected.load.id, result: {} });
  await flushPromises();

  assert.deepEqual(calls, ["start", "start"], "a ready session re-arms keep-alive and never stops it");
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
});

test("app integration: a throwing background bridge never breaks connect or disconnect", async () => {
  const calls = [];
  const harness = createHarness({ background: recordingBackgroundBridge(calls, { throws: true }) });

  const socket = await startSession(harness);
  assert.deepEqual(calls, ["start"]);
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);

  harness.document.getElementById("menu-disconnect").click();
  assert.deepEqual(calls, ["start", "stop"]);
  assert.equal(socket.readyState, 3);
  assert.equal(harness.document.getElementById("view-connect").classList.contains("hidden"), false);
});

test("app integration: a bridge without usable methods is a no-op", async () => {
  const calls = [];
  const harness = createHarness({
    background: recordingBackgroundBridge(calls, { missingStart: true, missingStop: true })
  });

  const socket = await startSession(harness);
  harness.document.getElementById("menu-disconnect").click();

  assert.deepEqual(calls, []);
  assert.equal(socket.readyState, 3);
  assert.equal(harness.document.getElementById("view-connect").classList.contains("hidden"), false);
});

test("app integration: a refused disconnect keeps the background service running", async () => {
  const calls = [];
  const harness = createHarness({ background: recordingBackgroundBridge(calls) });
  await startRunningTurn(harness);

  harness.document.getElementById("menu-disconnect").click();

  assert.deepEqual(calls, ["start"], "the turn-running guard returns before touching keep-alive");
});

test("app integration: clicking the mode chip without a session is ignored", () => {
  const harness = createHarness();
  harness.document.getElementById("mode-chip").click();
  assert.equal(harness.sockets.length, 0);
  assert.equal(harness.document.getElementById("mode-chip").textContent, "Agent");
});

test("app integration: running composer keeps input enabled and shows a separate stop button", async () => {
  const harness = createHarness();
  const { socket, input, prompt } = await startRunningTurn(harness);

  assert.equal(input.disabled, false);
  assert.equal(input.placeholder, "补充纠偏…（不会中断当前回合）");
  assert.equal(harness.document.getElementById("btn-send").textContent, "纠偏");
  assert.equal(harness.document.getElementById("btn-cancel").textContent, "停止");
  assert.equal(harness.document.getElementById("btn-cancel").classList.contains("hidden"), false);

  socket.receive({ id: prompt.id, result: { stopReason: "end_turn" } });
  await flushPromises();
  assert.equal(input.disabled, false);
  assert.equal(input.placeholder, "说点什么…");
  assert.equal(harness.document.getElementById("btn-send").textContent, "发送");
  assert.equal(harness.document.getElementById("btn-cancel").classList.contains("hidden"), true);
});

test("app integration: running send uses x.ai/interject with trimmed text and one optimistic bubble", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  const promptCount = socket.sent.filter((message) => message.method === "session/prompt").length;
  input.value = "  steer <left> & stay safe  ";
  harness.document.getElementById("btn-send").click();

  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "x.ai/interject");
  assert.equal(message.params.sessionId, "sess-a");
  assert.equal(message.params.text, "steer <left> & stay safe");
  assert.match(message.params.interjectionId, /^[a-z0-9-]+$/i);
  assert.equal(socket.sent.filter((item) => item.method === "session/prompt").length, promptCount);
  assert.equal(socket.sent.some((item) => item.method === "session/cancel"), false);
  assert.equal(input.value, "");
  assert.equal(interjectionBubbles(harness).length, 1);
  assert.equal(findOneByClass(interjectionBubbles(harness)[0], "interjection-text").textContent, "steer <left> & stay safe");
  assert.equal(interjectionStatus(harness).textContent, "已排队，将在安全点处理");
});

test("app integration: interjection broadcasts deduplicate by id and bypass session event dedup", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  input.value = "local echo";
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];
  const id = sent.params.interjectionId;

  socket.receive(interjectionMessage({
    sessionId: "sess-a",
    text: "server echo",
    interjectionId: id,
    _meta: { eventId: "sess-a-999" }
  }));
  assert.equal(interjectionBubbles(harness).length, 1);
  assert.equal(findOneByClass(interjectionBubbles(harness)[0], "interjection-text").textContent, "server echo");
  assert.equal(interjectionStatus(harness).textContent, "已排队，将在安全点处理");

  socket.receive(interjectionMessage({
    session_id: "sess-a",
    text: "another client",
    interjection_id: "interj-other-client"
  }, true));
  assert.equal(interjectionBubbles(harness).length, 2);
  assert.equal(findOneByClass(interjectionBubbles(harness)[1], "interjection-text").textContent, "another client");

  socket.receive(interjectionMessage({ sessionId: "sess-a", text: "legacy broadcast" }));
  assert.equal(interjectionBubbles(harness).length, 3);
  assert.equal(findOneByClass(interjectionBubbles(harness)[2], "interjection-text").textContent, "legacy broadcast");

  socket.receive(updateMessage("sess-a", "sess-a-1", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "ordinary update accepted" }
  }));
  assert.match(harness.document.getElementById("messages").innerHTML, /ordinary update accepted/);
});

test("app integration: queued interjection response keeps the safe-point status", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  input.value = "queue this";
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];

  socket.receive({ id: sent.id, result: { status: "queued" } });
  assert.equal(interjectionStatus(harness).textContent, "已排队，将在安全点处理");
  assert.doesNotMatch(harness.document.getElementById("toast").textContent, /已送达/);
});

test("app integration: interjection error restores original input and marks the bubble failed", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  const original = "  restore this exact text  ";
  input.value = original;
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];

  socket.receive({ id: sent.id, error: { code: -32000, message: "queue full" } });
  assert.equal(input.value, original);
  assert.equal(interjectionStatus(harness).textContent, "纠偏发送失败");
  assert.match(harness.document.getElementById("toast").textContent, /纠偏发送失败.*queue full/);
  assert.equal(socket.sent.filter((message) => message.method === "session/prompt").length, 1);

  socket.receive({ id: sent.id, result: { status: "queued" } });
  assert.equal(interjectionStatus(harness).textContent, "纠偏发送失败");
});

test("app integration: interjection times out after ten seconds and ignores a late response", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  input.value = "no response";
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];

  harness.scheduler.advance(9999);
  assert.equal(interjectionStatus(harness).textContent, "已排队，将在安全点处理");
  harness.scheduler.advance(1);
  assert.equal(interjectionStatus(harness).textContent, "纠偏未确认，请检查会话状态");
  assert.match(harness.document.getElementById("toast").textContent, /检查会话状态/);

  socket.receive({ id: sent.id, result: { status: "queued" } });
  assert.equal(interjectionStatus(harness).textContent, "纠偏未确认，请检查会话状态");
});

test("app integration: the independent stop button sends session/cancel", async () => {
  const harness = createHarness();
  const { socket } = await startRunningTurn(harness);
  harness.document.getElementById("btn-cancel").click();

  assert.deepEqual(socket.sent[socket.sent.length - 1], {
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "sess-a" }
  });
  assert.equal(socket.sent.some((message) => message.method === "x.ai/interject"), false);
});

test("app integration: idle send still uses session/prompt", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("input").value = "ordinary prompt";
  harness.document.getElementById("btn-send").click();

  const message = socket.sent[socket.sent.length - 1];
  assert.equal(message.method, "session/prompt");
  assert.deepEqual(message.params, {
    sessionId: "sess-a",
    prompt: [{ type: "text", text: "ordinary prompt" }]
  });
});

test("app integration: reconnect settles requests but preserves interjection id dedup", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  socket.receive(updateMessage("sess-a", "sess-a-10", { sessionUpdate: "future_update" }));
  input.value = "before reconnect";
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];
  assert.equal(interjectionBubbles(harness).length, 1);

  const reconnected = await reconnectToLoad(harness, socket);
  harness.scheduler.advance(9000);
  assert.equal(interjectionStatus(harness).textContent, "已排队，将在安全点处理");

  reconnected.socket.receive(interjectionMessage({
    sessionId: "sess-a",
    text: "after reconnect",
    interjectionId: sent.params.interjectionId
  }));
  assert.equal(interjectionBubbles(harness).length, 1);
  assert.equal(findOneByClass(interjectionBubbles(harness)[0], "interjection-text").textContent, "after reconnect");

  reconnected.socket.receive(interjectionMessage({
    sessionId: "sess-a",
    text: "new id after reconnect",
    interjectionId: "interj-after-reconnect"
  }));
  assert.equal(interjectionBubbles(harness).length, 2);
});

test("app integration: clearMessages clears interjection records before replay rebuild", async () => {
  const harness = createHarness();
  const { socket, input } = await startRunningTurn(harness);
  socket.receive(updateMessage("sess-a", "sess-a-10", { sessionUpdate: "future_update" }));
  input.value = "before replay clear";
  harness.document.getElementById("btn-send").click();
  const sent = socket.sent[socket.sent.length - 1];
  assert.equal(interjectionBubbles(harness).length, 1);

  const reconnected = await reconnectToLoad(harness, socket);
  reconnected.socket.receive(wrappedUpdateMessage("sess-a", "sess-a-9", {
    sessionUpdate: "future_update"
  }, { isReplay: true }));
  assert.equal(interjectionBubbles(harness).length, 0);

  reconnected.socket.receive(interjectionMessage({
    sessionId: "sess-a",
    text: "after replay clear",
    interjectionId: sent.params.interjectionId
  }));
  assert.equal(interjectionBubbles(harness).length, 1);
});

/* ============================ I3-B2：整会话 Fork ============================ */

function sessionRowWraps(harness) {
  return findAllByClass(harness.document.getElementById("session-list"), "session-row-wrap");
}

function forkFlashes(socket, fromIndex) {
  return socket.sent.slice(fromIndex);
}

// 打开会话列表并让首行（或指定行）的「⋯」菜单展开
async function openForkMenu(harness, socket, sessions, index = 0) {
  harness.document.getElementById("btn-back").click();
  const listRequest = socket.sent[socket.sent.length - 1];
  assert.equal(listRequest.method, "x.ai/session/list");
  socket.receive({ id: listRequest.id, result: { result: { sessions } } });
  await flushPromises();
  const wraps = sessionRowWraps(harness);
  assert.ok(wraps[index], "expected a rendered session row container");
  const more = findAllByClass(wraps[index], "session-more");
  assert.equal(more.length, 1, "server rows with a cwd must expose the more button");
  const sentBeforeMore = socket.sent.length;
  more[0].click();
  assert.equal(socket.sent.length, sentBeforeMore, "tapping the more button must not open/switch the session");
  assert.equal(harness.document.getElementById("view-list").classList.contains("hidden"), false);
  return more[0];
}

test("app integration: forking a server session sends the frozen payload then detaches and loads the child", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);
  assert.equal(harness.document.getElementById("session-action-menu").classList.contains("hidden"), false);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  const pendingFork = forkFlashes(socket, sentBefore);
  assert.equal(pendingFork.length, 1, "fork must be the only request before it succeeds");
  const fork = pendingFork[0];
  assert.equal(fork.method, "x.ai/session/fork");
  assert.deepEqual(fork.params, {
    sourceSessionId: "sess-b",
    sourceCwd: "/work/side",
    newCwd: "/work/side",
    sessionKind: "fork"
  });
  assert.equal("targetPromptIndex" in fork.params, false);
  assert.equal("newSessionId" in fork.params, false);
  assert.equal("newModelId" in fork.params, false);
  assert.equal(harness.document.getElementById("session-action-menu").classList.contains("hidden"), true);
  assert.equal(socket.sent.some((message) => message.method === "x.ai/session/detach"), false);

  socket.receive({
    id: fork.id,
    result: {
      newSessionId: "sess-child-1",
      chatMessagesCopied: 3,
      updatesCopied: 4,
      planStateCopied: true,
      newCwd: "/work/side",
      parentSessionId: "sess-b"
    }
  });
  await flushPromises();

  const afterFork = forkFlashes(socket, sentBefore + 1);
  const detach = afterFork.find((message) => message.method === "x.ai/session/detach");
  const load = afterFork.find((message) => message.method === "session/load");
  assert.ok(detach, "detach must follow a successful fork");
  assert.ok(load, "session/load must follow detach");
  assert.deepEqual(detach.params, { sessionId: "sess-a" });
  assert.deepEqual(load.params, { sessionId: "sess-child-1", cwd: "/work/side", mcpServers: [] });
  assert.ok(afterFork.indexOf(detach) < afterFork.indexOf(load), "detach is sent before session/load");

  socket.receive({ id: load.id, result: { models: sampleModelState("model-b") } });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-child-1");
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("view-list").classList.contains("hidden"), true);
  assert.match(harness.document.getElementById("toast").textContent, /^已 Fork 新会话 sess-chi/);
});

test("app integration: worktree parent fork mirrors the parent cwd into sourceWorkspaceDir", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    {
      sessionId: "sess-wt",
      title: "Worktree build",
      cwd: "/work/project/.qidi/worktrees/wt1",
      sessionKind: "worktree",
      worktreeLabel: "wt1",
      _meta: { "x.ai/session": { kind: "build" } }
    }
  ]);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  const fork = forkFlashes(socket, sentBefore)[0];
  assert.equal(fork.method, "x.ai/session/fork");
  assert.deepEqual(fork.params, {
    sourceSessionId: "sess-wt",
    sourceCwd: "/work/project/.qidi/worktrees/wt1",
    newCwd: "/work/project/.qidi/worktrees/wt1",
    sessionKind: "fork",
    sourceWorkspaceDir: "/work/project/.qidi/worktrees/wt1"
  });
});

test("app integration: a fork response nested under result is accepted", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  const fork = forkFlashes(socket, sentBefore)[0];
  socket.receive({ id: fork.id, result: { result: { newSessionId: "sess-nested-1" } } });
  await flushPromises();

  const load = socket.sent.find(
    (message) => message.method === "session/load" && message.params.sessionId === "sess-nested-1"
  );
  assert.ok(load, "nested result.newSessionId must be honoured");
  assert.deepEqual(load.params, { sessionId: "sess-nested-1", cwd: "/work/side", mcpServers: [] });
});

test("app integration: a failed fork sends no detach or load and leaves session state untouched", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);
  const cursorWritesBefore = harness.cursorWrites.length;
  const historyBefore = harness.storage.get("qidiPhone.history");
  const messagesBefore = harness.document.getElementById("messages").children.length;

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  const fork = forkFlashes(socket, sentBefore)[0];
  socket.receive({ id: fork.id, error: { code: -32000, message: "fork boom" } });
  await flushPromises();

  const after = forkFlashes(socket, sentBefore);
  assert.equal(after.length, 1, "a failed fork must not send detach or session/load");
  assert.equal(after.some((message) => message.method === "x.ai/session/detach"), false);
  assert.equal(after.some((message) => message.method === "session/load"), false);
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-a");
  assert.equal(harness.storage.get("qidiPhone.history"), historyBefore);
  assert.equal(harness.cursorWrites.length, cursorWritesBefore);
  assert.equal(harness.document.getElementById("messages").children.length, messagesBefore);
  assert.equal(harness.document.getElementById("view-list").classList.contains("hidden"), false);
  assert.match(harness.document.getElementById("toast").textContent, /^Fork 失败：fork boom$/);

  // 失败后 busy 已复位：重新打开菜单，Fork 项恢复可用
  findAllByClass(sessionRowWraps(harness)[0], "session-more")[0].click();
  assert.equal(harness.document.getElementById("session-action-fork").disabled, false);
});

test("app integration: a fork response without newSessionId counts as a failure", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  const fork = forkFlashes(socket, sentBefore)[0];
  socket.receive({ id: fork.id, result: { chatMessagesCopied: 1 } });
  await flushPromises();

  assert.equal(socket.sent.some((message) => message.method === "x.ai/session/detach"), false);
  assert.equal(socket.sent.some((message) => message.method === "session/load"), false);
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-a");
  assert.match(harness.document.getElementById("toast").textContent, /^Fork 失败：服务端未返回新会话 ID$/);
});

test("app integration: forking is refused while a turn is running", async () => {
  const harness = createHarness();
  const { socket } = await startRunningTurn(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  assert.equal(socket.sent.length, sentBefore, "no request may be sent while a turn is running");
  assert.equal(socket.sent.some((message) => message.method === "x.ai/session/fork"), false);
  assert.match(harness.document.getElementById("toast").textContent, /当前回合进行中/);
});

test("app integration: repeated fork taps while the request is in flight send only one fork", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" }
  ]);

  const sentBefore = socket.sent.length;
  harness.document.getElementById("session-action-fork").click();
  findAllByClass(sessionRowWraps(harness)[0], "session-more")[0].click();
  assert.equal(harness.document.getElementById("session-action-fork").disabled, true, "menu item is disabled while busy");
  harness.document.getElementById("session-action-fork").click();

  const forks = socket.sent.slice(sentBefore).filter((message) => message.method === "x.ai/session/fork");
  assert.equal(forks.length, 1);
  assert.match(harness.document.getElementById("toast").textContent, /Fork 请求进行中/);
});

test("app integration: conversation and local fallback rows expose delete but no fork entry", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const listRequest = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: listRequest.id,
    result: {
      result: {
        sessions: [
          { sessionId: "conv-1", title: "Conversation", cwd: "", _meta: { "x.ai/session": { kind: "chat" } } },
          { sessionId: "sess-b", title: "Build session", cwd: "/work/side" }
        ]
      }
    }
  });
  await flushPromises();

  const wraps = sessionRowWraps(harness);
  assert.equal(wraps.length, 2);
  assert.equal(findAllByClass(wraps[0], "session-more").length, 1, "conversation rows expose more menu for delete");
  assert.equal(findAllByClass(wraps[1], "session-more").length, 1);
  findAllByClass(wraps[0], "session-more")[0].click();
  const convFork = harness.document.getElementById("session-action-fork");
  assert.equal(convFork.classList.contains("hidden"), true, "conversation rows must not expose fork");
  assert.equal(convFork.disabled, true);
  assert.equal(harness.document.getElementById("session-action-delete").classList.contains("hidden"), false);
  harness.document.getElementById("session-action-backdrop").click();

  const fallbackHarness = createHarness();
  const fallbackSocket = await startSession(fallbackHarness);
  fallbackHarness.storage.set("qidiPhone.history", JSON.stringify([
    { id: "sess-local", t: Date.now(), cwd: "/work/local", title: "Local session" }
  ]));
  fallbackHarness.document.getElementById("btn-back").click();
  const failedList = fallbackSocket.sent[fallbackSocket.sent.length - 1];
  fallbackSocket.receive({ id: failedList.id, error: { code: -32000, message: "list down" } });
  await flushPromises();

  const localWraps = sessionRowWraps(fallbackHarness);
  assert.equal(localWraps.length, 1);
  assert.equal(localWraps[0].children[0].getAttribute("data-session-source"), "local");
  assert.equal(findAllByClass(localWraps[0], "session-more").length, 1, "local fallback rows expose more menu for delete");
  findAllByClass(localWraps[0], "session-more")[0].click();
  const localFork = fallbackHarness.document.getElementById("session-action-fork");
  assert.equal(localFork.classList.contains("hidden"), true, "local fallback rows must not expose fork");
  assert.equal(localFork.disabled, true);
  assert.equal(fallbackHarness.document.getElementById("session-action-delete").classList.contains("hidden"), false);
});

test("app integration: the session action menu renders ids as text and injects nothing", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const evilId = 'sess-<img src=x onerror="alert(1)">';
  const evilTitle = '<svg onload="alert(2)"></svg>';
  await openForkMenu(harness, socket, [
    { sessionId: evilId, title: evilTitle, cwd: "/work/side" }
  ]);

  const menu = harness.document.getElementById("session-action-menu");
  assert.equal(menu.classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("session-action-title").textContent, "会话 " + evilId.slice(0, 8));
  assert.equal(findAllByClass(menu, "img").length, 0);
  assert.equal(findAllByClass(menu, "svg").length, 0);
  assert.equal(/<svg|<img|onerror/i.test(menu.innerHTML), false);
  assert.equal(findAllByClass(sessionRowWraps(harness)[0], "session-name")[0].textContent, evilTitle);
});

test("app integration: session rows never nest buttons and the more button stays a sibling", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  await openForkMenu(harness, socket, [
    { sessionId: "sess-b", title: "Server session", cwd: "/work/side" },
    { sessionId: "sess-c", title: "Another server session", cwd: "/work/other" },
    { sessionId: "conv-1", title: "Conversation", cwd: "", _meta: { "x.ai/session": { kind: "chat" } } }
  ]);

  const wraps = sessionRowWraps(harness);
  assert.equal(wraps.length, 3);

  // 1) 每个容器内有且仅有一个 .session-row，且它仍是 <button>（保留原打开会话语义）
  // 3) <button> 不可嵌套：.session-row 自身是唯一 button，其后代里不能再出现 button
  wraps.forEach((wrap) => {
    const rows = findAllByClass(wrap, "session-row");
    assert.equal(rows.length, 1, "each session row container must hold exactly one .session-row");
    assert.equal(rows[0].tag, "button", ".session-row keeps the original button semantics");
    assert.equal(
      findAllByTag(rows[0], "button").length, 1,
      ".session-row must not contain any nested button"
    );
  });

  // 2) .session-more 是 .session-row 的兄弟：不是后代，也不在容器外
  [wraps[0], wraps[1]].forEach((wrap) => {
    const row = findOneByClass(wrap, "session-row");
    const more = findOneByClass(wrap, "session-more");
    assert.equal(more.tag, "button");
    assert.equal(findAllByClass(row, "session-more").length, 0, ".session-more must not live inside .session-row");
    assert.equal(wrap.children.indexOf(more), wrap.children.indexOf(row) + 1, ".session-more is the row's next sibling");
  });

  // 会话行（不可 Fork）仍暴露「⋯」用于删除，但 Fork 项在菜单中隐藏
  const convWrap = wraps[2];
  assert.equal(convWrap.tag, "div", ".session-row-wrap is a plain container, not a button");
  assert.equal(findAllByClass(convWrap, "session-more").length, 1, "conversation rows expose more button for delete");
  assert.equal(findAllByTag(convWrap, "button").length, 2, "row button + more button may exist inside the container");
  const convMore = findOneByClass(convWrap, "session-more");
  assert.equal(convMore.tag, "button");
  const convRow = findOneByClass(convWrap, "session-row");
  assert.equal(findAllByClass(convRow, "session-more").length, 0, ".session-more must not live inside .session-row");
  assert.equal(convWrap.children.indexOf(convMore), convWrap.children.indexOf(convRow) + 1);

  // 4) 点「⋯」只开菜单，不得触发 openSessionFromList（否则会 detach + session/load）
  const menuBefore = findOneByClass(wraps[0], "session-more");
  const sentBefore = socket.sent.length;
  menuBefore.click();
  assert.equal(socket.sent.length, sentBefore, "tapping the more button must not open/switch the session");
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-a");
  assert.equal(harness.document.getElementById("view-list").classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("session-action-menu").classList.contains("hidden"), false);

  // 对照：点 .session-row 本身才会走 openSessionFromList
  const rowSentBefore = socket.sent.length;
  findOneByClass(wraps[1], "session-row").click();
  const resume = socket.sent.slice(rowSentBefore);
  assert.equal(resume.some((message) => message.method === "session/load"), true, "the row itself still opens the session");
  assert.equal(resume.some((message) => message.method === "x.ai/session/detach"), true);
  const load = resume.find((message) => message.method === "session/load");
  assert.equal(load.params.sessionId, "sess-c");
});

/* ==================== I3-C：diff 预览 / 子代理卡片 / 会话事件分流 ==================== */

const QidiDiffModule = (() => {
  const sandbox = {};
  new Function("window", fs.readFileSync(path.join(__dirname, "../lib/qidi-diff.js"), "utf8"))(sandbox);
  return sandbox.QidiDiff;
})();

function subagentList(harness) {
  return harness.document.getElementById("subagent-list");
}

function subagentCardEls(harness) {
  return findAllByClass(subagentList(harness), "subagent-card");
}

function oneByClass(root, className) {
  return findOneByClass(root, className);
}

function cardById(harness, id) {
  return subagentCardEls(harness).filter((card) => card.getAttribute("data-subagent-id") === id)[0];
}

function spawnPayload(overrides) {
  return Object.assign({
    sessionUpdate: "subagent_spawned",
    subagent_id: "sub-1",
    parent_session_id: "sess-a",
    child_session_id: "sess-child-1",
    subagent_type: "explore",
    description: "扫描仓库"
  }, overrides || {});
}

test("app integration: subagent_spawned builds a card outside the transcript", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");
  const before = messages.children.length;

  socket.receive(updateMessage("sess-a", "sess-a-101", spawnPayload()));

  assert.equal(messages.children.length, before, "spawning must not touch the transcript");
  assert.equal(subagentList(harness).classList.contains("hidden"), false);
  const cards = subagentCardEls(harness);
  assert.equal(cards.length, 1);
  assert.equal(cards[0].getAttribute("data-subagent-id"), "sub-1");
  assert.equal(oneByClass(cards[0], "subagent-desc").textContent, "扫描仓库");
  assert.equal(oneByClass(cards[0], "subagent-type").textContent, "explore");
  assert.equal(oneByClass(cards[0], "subagent-status").textContent, "运行中");
  assert.equal(cards[0].classList.contains("status-running"), true);
  assert.equal(oneByClass(cards[0], "subagent-stop").disabled, false);
  assert.equal(oneByClass(cards[0], "subagent-stop").textContent, "停止");
});

test("app integration: child session tool calls update the card and never reach the transcript", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-102", spawnPayload()));
  const before = messages.children.slice();

  socket.receive(updateMessage("sess-child-1", "sess-child-1-1", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-child-1",
    title: "读取 README",
    kind: "read",
    status: "pending"
  }));
  assert.equal(messages.children.length, before.length, "child tool calls must not enter the transcript");
  assert.equal(findAllByClass(messages, "tool-card").length, 0);
  const card = subagentCardEls(harness)[0];
  assert.equal(oneByClass(card, "subagent-current").textContent, "当前工具：读取 README");

  socket.receive(updateMessage("sess-child-1", "sess-child-1-2", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "CHILD_SAYS_HI" }
  }));
  assert.doesNotMatch(messages.innerHTML, /CHILD_SAYS_HI/);
  assert.equal(messages.children.length, before.length);
});

test("app integration: events from a session we do not own are dropped", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");
  const before = messages.children.slice();

  socket.receive(updateMessage("sess-ghost", "sess-ghost-1", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "GHOST_LEAK" }
  }));
  socket.receive(updateMessage("sess-ghost", "sess-ghost-2", {
    sessionUpdate: "tool_call",
    toolCallId: "ghost-tool",
    title: "GHOST_TOOL",
    kind: "read"
  }));
  socket.receive(updateMessage("sess-ghost", "sess-ghost-3", {
    sessionUpdate: "session_info_update",
    sessionInfo: { title: "GHOST_TITLE" }
  }));

  assert.equal(messages.children.length, before.length);
  assert.doesNotMatch(messages.innerHTML, /GHOST/);
  assert.equal(harness.document.getElementById("head-title").textContent, "");

  // 主会话仍照常渲染，全局更新照旧生效
  socket.receive(updateMessage("sess-a", "sess-a-103", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "main still ok" }
  }));
  assert.match(messages.innerHTML, /main still ok/);
});

test("app integration: spawned/progress/finished drive the card and keep only three finished cards", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  let seq = 200;
  const send = (update) => {
    seq += 1;
    socket.receive(updateMessage("sess-a", "sess-a-" + seq, update));
  };

  send(spawnPayload());
  send({
    sessionUpdate: "subagent_progress",
    subagent_id: "sub-1",
    parent_session_id: "sess-a",
    child_session_id: "sess-child-1",
    duration_ms: 5000,
    turn_count: 3,
    tool_call_count: 12,
    tokens_used: 6789,
    context_window_tokens: 200000,
    context_usage_pct: 42,
    tools_used: ["read_file", "grep"],
    error_count: 2
  });

  let card = subagentCardEls(harness)[0];
  assert.equal(oneByClass(card, "subagent-duration").textContent, "5.0s");
  assert.equal(oneByClass(card, "subagent-tokens").textContent, "6789 tokens");
  assert.equal(oneByClass(card, "subagent-turns").textContent, "3 轮 / 12 工具");
  assert.equal(oneByClass(card, "subagent-context").textContent, "上下文 42%");
  assert.equal(oneByClass(card, "subagent-errors").textContent, "错误 2");

  send({
    sessionUpdate: "subagent_finished",
    subagent_id: "sub-1",
    child_session_id: "sess-child-1",
    status: "failed",
    error: "boom",
    tool_calls: 9,
    turns: 4,
    duration_ms: 61000,
    tokens_used: 1000
  });

  card = subagentCardEls(harness)[0];
  assert.equal(oneByClass(card, "subagent-status").textContent, "失败");
  assert.equal(card.classList.contains("status-failed"), true);
  assert.equal(oneByClass(card, "subagent-duration").textContent, "1m01s");
  assert.equal(oneByClass(card, "subagent-turns").textContent, "4 轮 / 9 工具");
  assert.equal(oneByClass(card, "subagent-errors").textContent, "错误：boom");
  assert.equal(oneByClass(card, "subagent-stop").classList.contains("hidden"), true);
  assert.equal(oneByClass(card, "subagent-current").classList.contains("hidden"), true);

  // 再跑三个已完成的子代理：已结束卡片只保留最近 3 条
  for (let i = 2; i <= 4; i += 1) {
    send(spawnPayload({ subagent_id: "sub-" + i, child_session_id: "sess-child-" + i, description: "任务 " + i }));
    send({
      sessionUpdate: "subagent_finished",
      subagent_id: "sub-" + i,
      child_session_id: "sess-child-" + i,
      status: "completed",
      tool_calls: 1,
      turns: 1,
      duration_ms: 1200
    });
  }

  const ids = subagentCardEls(harness).map((el) => el.getAttribute("data-subagent-id"));
  assert.deepEqual(ids, ["sub-2", "sub-3", "sub-4"]);
  assert.equal(oneByClass(subagentCardEls(harness)[2], "subagent-status").textContent, "已完成");
});

test("app integration: subagent progress never redraws or scrolls the transcript", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-301", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "hello" }
  }));
  const before = messages.children.slice();
  assert.ok(before.length > 0);
  // fake DOM 的 scrollHeight 固定为 100，只有把它调大、scrollTop 挪离底部，
  // 才能分辨"是否强制滚底"（scrollBottom 会把 scrollTop 设成 scrollHeight）。
  messages.scrollHeight = 500;
  messages.scrollTop = 120;
  const beforeScroll = messages.scrollTop;

  socket.receive(updateMessage("sess-a", "sess-a-302", spawnPayload()));
  socket.receive(updateMessage("sess-a", "sess-a-303", {
    sessionUpdate: "subagent_progress",
    subagent_id: "sub-1",
    parent_session_id: "sess-a",
    child_session_id: "sess-child-1",
    duration_ms: 1000,
    turn_count: 1,
    tool_call_count: 2,
    context_usage_pct: 3
  }));

  assert.equal(messages.children.length, before.length, "message count must not change");
  before.forEach((child, index) => {
    assert.equal(messages.children[index], child, "message node references must be stable");
  });
  assert.equal(messages.scrollTop, beforeScroll, "progress must not force a scroll");
});

test("app integration: ACP diff content renders a collapsed read-only line diff", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");
  const oldText = "alpha\nbeta\ngamma\ndelta";
  const newText = "alpha\nBETA\ngamma\ndelta";

  socket.receive(updateMessage("sess-a", "sess-a-401", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff",
    title: "search_replace",
    kind: "edit",
    status: "completed",
    content: [{ type: "diff", path: "/work/project/a.txt", oldText, newText, meta: { edits: [] } }]
  }));

  const cards = findAllByClass(messages, "diff-card");
  assert.equal(cards.length, 1);
  const built = QidiDiffModule.buildRows(oldText, newText);
  assert.equal(oneByClass(cards[0], "diff-path").textContent, "/work/project/a.txt");
  assert.equal(oneByClass(cards[0], "diff-stats").textContent, "+" + built.added + " / -" + built.removed);
  assert.equal(oneByClass(cards[0], "diff-stats").textContent, "+1 / -1");
  assert.equal(findAllByClass(cards[0], "add").length, built.added);
  assert.equal(findAllByClass(cards[0], "del").length, built.removed);
  assert.equal(findAllByClass(cards[0], "diff-badge").length, 0, "an edited file is not new");

  const body = oneByClass(cards[0], "diff-body");
  assert.equal(body.classList.contains("hidden"), true, "diff is collapsed by default");
  assert.equal(findAllByClass(cards[0], "diff-row").length, built.totalRows);

  oneByClass(cards[0], "diff-head").click();
  assert.equal(body.classList.contains("hidden"), false);
  assert.equal(oneByClass(cards[0], "diff-toggle").textContent, "收起");
  const texts = findAllByClass(cards[0], "diff-text").map((node) => node.textContent);
  assert.deepEqual(texts, built.rows.map((row) => row.text));
});

test("app integration: a diff without oldText renders as a brand-new file", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-402", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff-new",
    title: "write_file",
    kind: "edit",
    status: "completed",
    content: [{ type: "diff", path: "/work/project/new.txt", newText: "one\ntwo" }]
  }));

  const card = findAllByClass(messages, "diff-card")[0];
  assert.ok(card, "a new-file diff must still render");
  assert.equal(oneByClass(card, "diff-badge").textContent, "新文件");
  assert.equal(findAllByClass(card, "add").length, 2);
  assert.equal(findAllByClass(card, "del").length, 0);
  assert.equal(oneByClass(card, "diff-stats").textContent, "+2 / -0");
});

test("app integration: oversized and over-long diffs show a truncation notice", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");
  const longText = Array.from({ length: 900 }, (_, index) => "row " + index).join("\n");
  const hugeText = "line\n".repeat(41000);

  socket.receive(updateMessage("sess-a", "sess-a-403", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff-long",
    title: "search_replace",
    kind: "edit",
    content: [{ type: "diff", path: "/work/project/long.txt", oldText: "", newText: longText }]
  }));
  socket.receive(updateMessage("sess-a", "sess-a-404", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff-huge",
    title: "search_replace",
    kind: "edit",
    content: [{ type: "diff", path: "/work/project/huge.txt", oldText: "", newText: hugeText }]
  }));

  const cards = findAllByClass(messages, "diff-card");
  assert.equal(cards.length, 2);

  assert.equal(findAllByClass(cards[0], "diff-row").length, QidiDiffModule.MAX_LINES);
  assert.equal(oneByClass(cards[0], "diff-note").textContent, "已截断，共 400 行");

  assert.equal(findAllByClass(cards[1], "diff-row").length, 200, "oversized payloads only preview");
  assert.equal(oneByClass(cards[1], "diff-note").textContent, "已截断：文件过大，仅显示新文件前 200 行");
  assert.equal(oneByClass(cards[1], "diff-stats").textContent, "+200 / -0");
});

test("app integration: diff text is rendered as text, never as nodes", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");
  const hostile = '<img src=x onerror="alert(1)">';

  socket.receive(updateMessage("sess-a", "sess-a-405", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff-hostile",
    title: "search_replace",
    kind: "edit",
    content: [{
      type: "diff",
      path: "<b>p</b>.txt",
      oldText: hostile,
      newText: hostile + "\n<script>alert(2)</script>"
    }]
  }));

  const card = findAllByClass(messages, "diff-card")[0];
  assert.equal(findAllByClass(card, "img").length, 0);
  assert.equal(findAllByClass(card, "b").length, 0);
  assert.equal(findAllByClass(card, "script").length, 0);
  assert.equal(oneByClass(card, "diff-path").textContent, "<b>p</b>.txt");
  const texts = findAllByClass(card, "diff-text").map((node) => node.textContent);
  assert.equal(texts.indexOf(hostile) !== -1, true);
  assert.equal(texts.indexOf("<script>alert(2)</script>") !== -1, true);
});

test("app integration: the stop button cancels only the subagent and marks the card stopped", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-501", spawnPayload()));

  const card = subagentCardEls(harness)[0];
  const stop = oneByClass(card, "subagent-stop");
  stop.click();

  const cancel = socket.sent[socket.sent.length - 1];
  assert.equal(cancel.method, "x.ai/subagent/cancel");
  assert.deepEqual(cancel.params, { subagentId: "sub-1" });
  assert.equal(stop.textContent, "停止中…");
  assert.equal(stop.disabled, true);

  socket.receive({
    id: cancel.id,
    result: { subagentId: "sub-1", cancelled: true, outcome: { kind: "cancelled" } }
  });
  await flushPromises();

  assert.equal(oneByClass(card, "subagent-status").textContent, "已停止");
  assert.equal(card.classList.contains("status-cancelled"), true);
  assert.equal(stop.classList.contains("hidden"), true);
  assert.equal(socket.sent.some((message) => message.method === "session/cancel"), false);

  stop.click(); // 已结束的卡片不再发请求
  assert.equal(socket.sent.filter((message) => message.method === "x.ai/subagent/cancel").length, 1);
});

test("app integration: already_finished and not_found endings keep the card honest", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-502", spawnPayload()));
  socket.receive(updateMessage("sess-a", "sess-a-503", spawnPayload({
    subagent_id: "sub-2", child_session_id: "sess-child-2", description: "另一个"
  })));

  const first = cardById(harness, "sub-1");
  oneByClass(first, "subagent-stop").click();
  const firstCancel = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: firstCancel.id,
    result: {
      subagentId: "sub-1",
      cancelled: false,
      outcome: { kind: "already_finished", status: "completed" }
    }
  });
  await flushPromises();
  assert.equal(oneByClass(first, "subagent-status").textContent, "已结束（已完成）");
  assert.equal(first.classList.contains("status-completed"), true);

  const second = cardById(harness, "sub-2");
  oneByClass(second, "subagent-stop").click();
  const secondCancel = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: secondCancel.id,
    result: { subagentId: "sub-2", cancelled: false, outcome: { kind: "not_found" } }
  });
  await flushPromises();
  assert.equal(oneByClass(second, "subagent-status").textContent, "已结束");
  assert.equal(second.classList.contains("status-ended"), true);
  assert.equal(socket.sent.some((message) => message.method === "session/cancel"), false);
});

test("app integration: failed stop attempts reset the button and toast honestly", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-504", spawnPayload()));
  const card = subagentCardEls(harness)[0];
  const stop = oneByClass(card, "subagent-stop");
  const toast = harness.document.getElementById("toast");

  // 1) RPC 错误
  stop.click();
  let cancel = socket.sent[socket.sent.length - 1];
  socket.receive({ id: cancel.id, error: { code: -32000, message: "cancel boom" } });
  await flushPromises();
  assert.match(toast.textContent, /^停止失败：cancel boom$/);
  assert.equal(stop.textContent, "停止");
  assert.equal(stop.disabled, false);
  assert.equal(oneByClass(card, "subagent-status").textContent, "运行中");

  // 2) unknown / 老 shell 的 cancelled:false
  stop.click();
  cancel = socket.sent[socket.sent.length - 1];
  socket.receive({ id: cancel.id, result: { subagentId: "sub-1", cancelled: false } });
  await flushPromises();
  assert.match(toast.textContent, /^停止失败：/);
  assert.equal(stop.textContent, "停止");
  assert.equal(stop.disabled, false);
  assert.equal(oneByClass(card, "subagent-status").textContent, "运行中");

  // 3) 10 秒超时
  stop.click();
  assert.equal(stop.textContent, "停止中…");
  harness.scheduler.advance(10000);
  assert.match(toast.textContent, /^停止失败：停止请求超时$/);
  assert.equal(stop.textContent, "停止");
  assert.equal(stop.disabled, false);
  assert.equal(oneByClass(card, "subagent-status").textContent, "运行中");
  assert.equal(socket.sent.some((message) => message.method === "session/cancel"), false);
});

test("app integration: reconnect reconciliation ends cards that are no longer running", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-601", spawnPayload()));
  socket.receive(updateMessage("sess-a", "sess-a-602", spawnPayload({
    subagent_id: "sub-2", child_session_id: "sess-child-2", description: "还在跑"
  })));

  const reconnected = await reconnectToLoad(harness, socket);
  reconnected.socket.receive({ id: reconnected.load.id, result: {} });
  await flushPromises();

  const listRequest = reconnected.socket.sent.find(
    (message) => message.method === "x.ai/subagent/list_running"
  );
  assert.ok(listRequest, "reconnect must reconcile running subagents");
  assert.deepEqual(listRequest.params, { sessionId: "sess-a" });

  reconnected.socket.receive({
    id: listRequest.id,
    result: {
      subagents: [{
        subagent_id: "sub-2",
        parent_session_id: "sess-a",
        child_session_id: "sess-child-2",
        duration_ms: 9000,
        turn_count: 1,
        tool_call_count: 2,
        context_usage_pct: 5,
        tools_used: ["grep"],
        error_count: 0
      }]
    }
  });
  await flushPromises();

  const gone = cardById(harness, "sub-1");
  const alive = cardById(harness, "sub-2");
  assert.equal(oneByClass(gone, "subagent-status").textContent, "已结束");
  assert.equal(gone.classList.contains("status-ended"), true);
  assert.equal(oneByClass(alive, "subagent-status").textContent, "运行中");
  assert.equal(oneByClass(alive, "subagent-duration").textContent, "9.0s");
  assert.equal(oneByClass(alive, "subagent-turns").textContent, "1 轮 / 2 工具");
});

test("app integration: a failed reconciliation request leaves everything untouched", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive(updateMessage("sess-a", "sess-a-603", spawnPayload()));

  const reconnected = await reconnectToLoad(harness, socket);
  reconnected.socket.receive({ id: reconnected.load.id, result: {} });
  await flushPromises();

  const listRequest = reconnected.socket.sent.find(
    (message) => message.method === "x.ai/subagent/list_running"
  );
  assert.ok(listRequest);
  reconnected.socket.receive({ id: listRequest.id, error: { code: -32601, message: "nope" } });
  await flushPromises();

  const card = cardById(harness, "sub-1");
  assert.equal(oneByClass(card, "subagent-status").textContent, "运行中");

  reconnected.socket.receive(updateMessage("sess-a", "sess-a-604", {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "main path alive" }
  }));
  assert.match(harness.document.getElementById("messages").innerHTML, /main path alive/);
});

test("app integration: tool_call_update replaces the diff view with the final content", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-701", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-diff-update",
    title: "search_replace",
    kind: "edit",
    status: "pending",
    content: [{ type: "text", text: "applying…" }]
  }));
  assert.equal(findAllByClass(messages, "diff-card").length, 0);

  socket.receive(updateMessage("sess-a", "sess-a-702", {
    sessionUpdate: "tool_call_update",
    toolCallId: "tc-diff-update",
    status: "completed",
    content: [{ type: "diff", path: "/work/project/a.txt", oldText: "one", newText: "two" }]
  }));
  assert.equal(findAllByClass(messages, "diff-card").length, 1);

  // content 是全量语义：换成纯文本后 diff 区必须清空
  socket.receive(updateMessage("sess-a", "sess-a-703", {
    sessionUpdate: "tool_call_update",
    toolCallId: "tc-diff-update",
    content: [{ type: "text", text: "done" }]
  }));
  assert.equal(findAllByClass(messages, "diff-card").length, 0);
  assert.equal(oneByClass(messages, "tool-content").textContent, "done");
});

test("app integration: diff_review is only parsed when content[] sits on the update", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-704", { sessionUpdate: "diff_review" }));
  assert.equal(findAllByClass(messages, "diff-card").length, 0);

  socket.receive(updateMessage("sess-a", "sess-a-705", {
    sessionUpdate: "diff_review",
    content: [{ type: "diff", path: "/work/project/x.txt", oldText: "a", newText: "b" }]
  }));
  assert.equal(findAllByClass(messages, "diff-card").length, 1);

  socket.receive(updateMessage("sess-a", "sess-a-706", {
    sessionUpdate: "diff_review",
    content: [{ type: "text", text: "no diff here" }]
  }));
  assert.equal(findAllByClass(messages, "diff-card").length, 1, "non-diff content adds nothing");
});

test("app integration: switching sessions clears subagent cards and diff nodes", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const messages = harness.document.getElementById("messages");

  socket.receive(updateMessage("sess-a", "sess-a-707", spawnPayload()));
  socket.receive(updateMessage("sess-a", "sess-a-708", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-cleanup",
    title: "search_replace",
    kind: "edit",
    content: [{ type: "diff", path: "/work/project/a.txt", oldText: "a", newText: "b" }]
  }));
  assert.equal(subagentCardEls(harness).length, 1);
  assert.equal(findAllByClass(messages, "diff-card").length, 1);

  harness.document.getElementById("btn-back").click();
  const listRequest = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: listRequest.id,
    result: { result: { sessions: [{ sessionId: "sess-b", title: "Other", cwd: "/work/project" }] } }
  });
  await flushPromises();
  findOneByClass(harness.document.getElementById("session-list"), "session-row").click();

  assert.equal(subagentCardEls(harness).length, 0, "subagent cards belong to the old session");
  assert.equal(subagentList(harness).classList.contains("hidden"), true);
  assert.equal(findAllByClass(messages, "diff-card").length, 0);
  assert.equal(messages.children.length, 0);
});

/* ==================== I4-A2：一次性配对码（深链接 p=）与安全存储 ==================== */

function deepLinkHash(pairs) {
  return "#" + pairs.map(([key, value]) => key + "=" + encodeURIComponent(value)).join("&");
}

function pairCode(prefix = "a") {
  return "pair_" + prefix.repeat(32);
}

function jsonResponse(status, body) {
  return { status, ok: status >= 200 && status < 300, json: () => Promise.resolve(body) };
}

test("app integration: deep link p= exchanges the code, connects with the token and clears the hash", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode()], ["c", "/work/project"], ["go", "1"]]),
    fetch: () => jsonResponse(200, { token: "qdi_device_token_1", deviceId: "dev_1" })
  });
  await flushPromises();

  assert.equal(harness.fetchCalls.length, 1, "一条深链接只兑换一次");
  const call = harness.fetchCalls[0];
  assert.equal(call.url, "http://pc.test:2419/pair", "ws:// → http://，去掉 /ws，追加 /pair");
  assert.equal(call.init.method, "POST");
  assert.equal(call.init.headers["content-type"], "application/json");
  const body = JSON.parse(call.init.body);
  assert.deepEqual(Object.keys(body).sort(), ["code", "deviceName"], "只发配对码与设备名，绝不发 k");
  assert.equal(body.code, pairCode());
  assert.equal(body.deviceName, "TestPhone/1.0");

  // 无桥 → 令牌回落 localStorage，并回填输入框
  assert.equal(harness.storage.get("qidiPhone.secret"), "qdi_device_token_1");
  assert.equal(harness.document.getElementById("in-secret").value, "qdi_device_token_1");

  // 用令牌建立 WS，URL 里没有配对码
  assert.equal(harness.sockets.length, 1);
  assert.match(harness.sockets[0].url, /server-key=qdi_device_token_1/);
  assert.doesNotMatch(harness.sockets[0].url, /pair_/);

  // 一次性码兑换成功即从地址栏抹掉
  assert.equal(harness.historyCalls.length, 1);
  assert.equal(harness.historyCalls[0].url, "/?resume=1");
  assert.equal(harness.document.getElementById("connect-error").classList.contains("hidden"), true);
});

test("app integration: wss deep links pair over https", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "wss://pc.example.com/agent/ws"], ["p", pairCode("b")], ["c", "/work/project"], ["go", "1"]]),
    fetch: () => jsonResponse(200, { token: "qdi_tls", deviceId: "dev_tls" })
  });
  await flushPromises();

  assert.equal(harness.fetchCalls[0].url, "https://pc.example.com/agent/pair");
  assert.match(harness.sockets[0].url, /^wss:\/\/pc\.example\.com\/agent\/ws\?server-key=qdi_tls$/);
});

test("app integration: a failed pair exchange shows an error, keeps the old token and opens no socket", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode("c")], ["c", "/work/project"], ["go", "1"]]),
    storage: { "qidiPhone.secret": "qdi_old_token" },
    fetch: () => jsonResponse(401, { error: "invalid_or_expired_code" })
  });
  await flushPromises();

  assert.equal(harness.sockets.length, 0, "兑换失败不建立 WS");
  assert.equal(harness.storage.get("qidiPhone.secret"), "qdi_old_token", "旧令牌不被覆盖");
  assert.equal(harness.document.getElementById("in-secret").value, "qdi_old_token");

  const error = harness.document.getElementById("connect-error");
  assert.equal(error.classList.contains("hidden"), false);
  assert.match(error.textContent, /无效或已过期/);
  assert.equal(harness.historyCalls.length, 0, "失败不清 hash（保留现场便于排错）");
});

test("app integration: pair failures are readable for every documented status", async () => {
  const cases = [
    [jsonResponse(400, { error: "invalid_request" }), /配对链接已损坏/],
    [jsonResponse(429, { error: "rate_limited" }), /频繁/],
    [jsonResponse(500, { error: "pairing_failed" }), /配对失败/]
  ];
  for (const [response, expected] of cases) {
    const harness = createHarness({
      hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode("d")], ["c", "/work/project"], ["go", "1"]]),
      fetch: () => response
    });
    await flushPromises();
    assert.equal(harness.sockets.length, 0, "status " + response.status + " 不建 WS");
    assert.match(harness.document.getElementById("connect-error").textContent, expected);
  }
});

test("app integration: a network error while pairing keeps the connect page honest", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode("e")], ["c", "/work/project"], ["go", "1"]]),
    fetch: () => Promise.reject(new Error("offline"))
  });
  await flushPromises();

  assert.equal(harness.sockets.length, 0);
  assert.match(harness.document.getElementById("connect-error").textContent, /连不上电脑端服务/);
});

test("app integration: pair success without a cwd saves the token but waits for the path", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode("f")]]),
    fetch: () => jsonResponse(200, { token: "qdi_no_cwd", deviceId: "dev_3" })
  });
  await flushPromises();

  assert.equal(harness.fetchCalls.length, 1, "p= 本身就是兑换意图，不依赖 go=1");
  assert.equal(harness.storage.get("qidiPhone.secret"), "qdi_no_cwd");
  assert.equal(harness.sockets.length, 0, "缺 cwd 不建 WS");
  assert.match(harness.document.getElementById("connect-error").textContent, /项目路径/);
  assert.equal(harness.historyCalls.length, 1, "码已消耗，hash 照样清掉");
});

test("app integration: the Android secure store wins over localStorage and purges the plaintext token", async () => {
  const saved = [];
  let cleared = 0;
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["p", pairCode("1")], ["c", "/work/project"], ["go", "1"]]),
    storage: { "qidiPhone.secret": "qdi_legacy_plain" },
    secureStore: {
      getToken: () => null,
      saveToken(token) { saved.push(token); return true; },
      clearToken() { cleared += 1; }
    },
    fetch: () => jsonResponse(200, { token: "qdi_keystore_token", deviceId: "dev_4" })
  });
  await flushPromises();

  assert.deepEqual(saved, ["qdi_keystore_token"], "令牌进 Keystore 桥");
  assert.equal(harness.storage.has("qidiPhone.secret"), false, "旧明文令牌被清理");
  assert.equal(cleared, 0, "兑换成功不该清掉新令牌");
  assert.equal(harness.document.getElementById("in-secret").value, "qdi_keystore_token");
  assert.match(harness.sockets[0].url, /server-key=qdi_keystore_token/);
});

test("app integration: a token in the secure store prefills the form on startup", () => {
  const harness = createHarness({
    storage: { "qidiPhone.secret": "qdi_legacy_plain" },
    secureStore: { getToken: () => "qdi_prefilled", saveToken: () => true, clearToken() {} }
  });

  assert.equal(harness.document.getElementById("in-secret").value, "qdi_prefilled");
  assert.equal(harness.storage.has("qidiPhone.secret"), false, "读到安全存储即清旧明文");
  assert.equal(harness.fetchCalls.length, 0);
  assert.equal(harness.sockets.length, 0);
});

test("app integration: the legacy k= deep link still connects with zero pairing round trip", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["k", "legacy-secret"], ["c", "/work/project"], ["go", "1"]])
  });
  harness.scheduler.advance(60);

  assert.equal(harness.fetchCalls.length, 0, "旧格式不碰 /pair");
  assert.equal(harness.sockets.length, 1);
  assert.match(harness.sockets[0].url, /server-key=legacy-secret/);
  assert.equal(harness.historyCalls.length, 0, "旧格式没配对码可清");
  assert.equal(harness.storage.get("qidiPhone.secret"), "legacy-secret");
});

test("app integration: go=1 without a code still only prefills", async () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["c", "/work/project"], ["go", "1"]])
  });
  harness.scheduler.advance(60);

  assert.equal(harness.fetchCalls.length, 0);
  assert.equal(harness.sockets.length, 0, "u+c 缺 p/k 不自动连接");
  assert.equal(harness.document.getElementById("in-url").value, "ws://pc.test:2419/ws");
  assert.equal(harness.document.getElementById("in-cwd").value, "/work/project");
});

/* ================== UX-1：自动连接 / 自动恢复 / 会话列表缓存 ================== */

function autoConnectHarness(extra = {}) {
  return createHarness({
    storage: Object.assign({
      "qidiPhone.autoConnect": "1",
      "qidiPhone.url": "ws://pc.test:2419/ws",
      "qidiPhone.secret": "auto-secret",
      "qidiPhone.cwd": "/work/project"
    }, extra)
  });
}

function sessionListRows(harness) {
  return findAllByClass(harness.document.getElementById("session-list"), "session-row");
}

function sessionListSkeletons(harness) {
  return findAllByClass(harness.document.getElementById("session-list"), "session-skeleton");
}

function cachedListStorage(items) {
  return {
    "qidiPhone.sessionList.v1": JSON.stringify({ cwd: "/work/project", at: 1, items })
  };
}

test("ux1: init auto-connects with the saved settings and pins the busy button", () => {
  const harness = autoConnectHarness();
  const button = harness.document.getElementById("btn-connect");

  assert.equal(button.textContent, "正在自动连接…");
  assert.equal(button.disabled, true);
  assert.equal(button.getAttribute("aria-busy"), "true", "screen readers must see the busy state");
  assert.equal(harness.document.getElementById("view-connect").classList.contains("connect-busy"), true);
  assert.equal(harness.sockets.length, 0, "the socket is deferred so the connect page can paint");

  harness.scheduler.advance(120);
  assert.equal(harness.sockets.length, 1);
  assert.match(harness.sockets[0].url, /server-key=auto-secret/);
});

test("ux1: a ready auto-connect frees the button and flips autoConnect/resume to 1", async () => {
  const harness = autoConnectHarness({ "qidiPhone.resume": "0" });
  harness.scheduler.advance(120);
  const socket = harness.sockets[0];
  socket.open();
  socket.receive({ id: 1, result: { agentCapabilities: { loadSession: true } } });
  await flushPromises();
  const created = socket.sent.find((message) => message.method === "session/new");
  assert.ok(created, "resume=0 must create instead of load");
  socket.receive({ id: created.id, result: { sessionId: "sess-auto" } });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.autoConnect"), "1");
  assert.equal(harness.storage.get("qidiPhone.resume"), "1", "a successful session re-enables resume");
  const button = harness.document.getElementById("btn-connect");
  assert.equal(button.disabled, false);
  assert.equal(button.textContent, "连接");
  assert.equal(button.getAttribute("aria-busy"), null);
  assert.equal(harness.document.getElementById("view-chat").classList.contains("hidden"), false);
});

test("ux1: a deep link owns the connection and is never doubled by auto-connect", () => {
  const harness = createHarness({
    hash: deepLinkHash([["u", "ws://pc.test:2419/ws"], ["k", "link-secret"], ["c", "/work/deep"], ["go", "1"]]),
    storage: {
      "qidiPhone.autoConnect": "1",
      "qidiPhone.url": "ws://old.test/ws",
      "qidiPhone.secret": "old-secret",
      "qidiPhone.cwd": "/work/old"
    }
  });
  harness.scheduler.advance(120);

  assert.equal(harness.sockets.length, 1, "only the deep link may connect");
  assert.match(harness.sockets[0].url, /server-key=link-secret/);
  const button = harness.document.getElementById("btn-connect");
  assert.notEqual(button.textContent, "正在自动连接…");
  assert.equal(button.disabled, false);
});

test("ux1: autoConnect=0 keeps the app on the connect page", () => {
  const harness = autoConnectHarness({ "qidiPhone.autoConnect": "0" });
  harness.scheduler.advance(500);

  assert.equal(harness.sockets.length, 0, "a user-initiated disconnect must be respected");
  const button = harness.document.getElementById("btn-connect");
  assert.equal(button.disabled, false);
  assert.notEqual(button.textContent, "正在自动连接…");
});

test("ux1: auto-connect needs a secret and a cwd", () => {
  const noSecret = createHarness({
    storage: { "qidiPhone.autoConnect": "1", "qidiPhone.url": "ws://pc.test:2419/ws", "qidiPhone.cwd": "/work/project" }
  });
  noSecret.scheduler.advance(500);
  assert.equal(noSecret.sockets.length, 0, "no token = nothing to authenticate with");
  assert.equal(noSecret.document.getElementById("btn-connect").disabled, false);

  const noCwd = createHarness({
    storage: { "qidiPhone.autoConnect": "1", "qidiPhone.url": "ws://pc.test:2419/ws", "qidiPhone.secret": "s" }
  });
  noCwd.scheduler.advance(500);
  assert.equal(noCwd.sockets.length, 0, "no cwd = no session to create");
  assert.equal(noCwd.document.getElementById("btn-connect").disabled, false);
});

test("ux1: a failed auto-connect shows the error and frees the button", () => {
  const harness = autoConnectHarness();
  harness.scheduler.advance(120);
  harness.sockets[0].close();

  const button = harness.document.getElementById("btn-connect");
  assert.equal(button.disabled, false, "the button must never stay busy forever");
  assert.equal(button.textContent, "连接");
  assert.equal(button.getAttribute("aria-busy"), null);
  const error = harness.document.getElementById("connect-error");
  assert.equal(error.classList.contains("hidden"), false);
  assert.match(error.textContent, /连接失败/);
});

test("ux1: an explicit disconnect pauses auto-connect but leaves resume alone", async () => {
  const harness = createHarness();
  await startSession(harness);
  assert.equal(harness.storage.get("qidiPhone.autoConnect"), "1", "a ready session re-enables auto-connect");

  harness.document.getElementById("menu-disconnect").click();
  assert.equal(harness.storage.get("qidiPhone.autoConnect"), "0");
  assert.equal(harness.storage.get("qidiPhone.resume"), "1", "disconnecting is not an opt-out of resume");
});

test("ux1: resume defaults to 1 on first launch and an explicit 0 survives", () => {
  const fresh = createHarness({ storage: { "qidiPhone.resume": null } });
  assert.equal(fresh.storage.get("qidiPhone.resume"), "1");

  const optedOut = createHarness({ storage: { "qidiPhone.resume": "0" } });
  assert.equal(optedOut.storage.get("qidiPhone.resume"), "0", "an explicit 0 must not be rewritten");
});

test("ux1: an unset resume key still replays the stored session via session/load", async () => {
  const harness = createHarness({ storage: { "qidiPhone.resume": null, "qidiPhone.sessionId": "sess-old" } });
  harness.document.getElementById("in-url").value = "ws://pc.test:2419/ws";
  harness.document.getElementById("in-secret").value = "secret";
  harness.document.getElementById("in-cwd").value = "/work/project";
  harness.document.getElementById("btn-connect").click();

  const socket = harness.sockets[0];
  socket.open();
  socket.receive({ id: 1, result: { agentCapabilities: { loadSession: true } } });
  await flushPromises();

  const load = socket.sent.find((message) => message.method === "session/load");
  assert.ok(load, "resume defaults to on, so the stored session is reloaded");
  assert.equal(load.params.sessionId, "sess-old");
  assert.equal(socket.sent.some((message) => message.method === "session/new"), false);
});

test("ux1: resume=0 skips session/load even when a sessionId is stored", async () => {
  const harness = createHarness({ storage: { "qidiPhone.resume": "0", "qidiPhone.sessionId": "sess-old" } });
  const socket = await startSession(harness);

  assert.equal(socket.sent.some((message) => message.method === "session/load"), false);
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-a");
});

test("ux1: the cached session list renders instantly and still refreshes in the background", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const first = socket.sent[socket.sent.length - 1];
  assert.equal(first.method, "x.ai/session/list");
  socket.receive({
    id: first.id,
    result: { result: { sessions: [{ sessionId: "sess-cache", title: "Cached", cwd: "/work/project" }] } }
  });
  await flushPromises();

  const cache = JSON.parse(harness.storage.get("qidiPhone.sessionList.v1"));
  assert.equal(cache.cwd, "/work/project");
  assert.deepEqual(cache.items.map((item) => item.id), ["sess-cache"]);
  assert.equal(typeof cache.at, "number");

  // 第二次打开：缓存同步上台，随后仍发一次后台刷新
  harness.document.getElementById("btn-back").click();
  const cachedRows = sessionListRows(harness);
  assert.equal(cachedRows.length, 1, "cache must render synchronously");
  assert.equal(cachedRows[0].getAttribute("data-session-id"), "sess-cache");
  assert.equal(sessionListSkeletons(harness).length, 0, "no skeleton when a cache exists");

  const requests = socket.sent.filter((message) => message.method === "x.ai/session/list");
  assert.equal(requests.length, 2, "the background refresh is still sent");
  assert.deepEqual(requests[1].params, { cwd: "/work/project", limit: 50 });

  socket.receive({
    id: requests[1].id,
    result: {
      result: {
        sessions: [
          { sessionId: "sess-cache", title: "Cached", cwd: "/work/project" },
          { sessionId: "sess-fresh", title: "Fresh", cwd: "/work/project" }
        ]
      }
    }
  });
  await flushPromises();
  assert.equal(sessionListRows(harness).length, 2, "a successful refresh replaces the cache");
  assert.equal(JSON.parse(harness.storage.get("qidiPhone.sessionList.v1")).items.length, 2);
});

test("ux1: a failed refresh keeps the cached rows and says so", async () => {
  const harness = createHarness({
    storage: cachedListStorage([
      { id: "sess-cached", title: "Cached row", cwd: "/work/project", t: 0, kind: "", worktree: false, server: true }
    ])
  });
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();

  assert.equal(sessionListRows(harness).length, 1, "the cache shows before the response");
  const request = socket.sent[socket.sent.length - 1];
  assert.equal(request.method, "x.ai/session/list");

  socket.receive({ id: request.id, error: { code: -32000, message: "list down" } });
  await flushPromises();

  const rows = sessionListRows(harness);
  assert.equal(rows.length, 1, "the cache must survive a failed refresh");
  assert.equal(findOneByClass(rows[0], "session-name").textContent, "Cached row");
  const notice = harness.document.getElementById("session-list-notice");
  assert.equal(notice.classList.contains("hidden"), false);
  assert.equal(notice.textContent, "刷新失败，显示上次结果");
});

test("ux1: search bypasses the cache and always asks the server", async () => {
  const harness = createHarness({
    storage: cachedListStorage([
      { id: "sess-cached", title: "Cached row", cwd: "/work/project", t: 0, kind: "", worktree: false, server: true }
    ])
  });
  const socket = await startSession(harness);

  typeValue(harness.document.getElementById("session-search"), "alpha");
  assert.equal(sessionListRows(harness).length, 0, "a search never renders the cached rows");
  assert.equal(sessionListSkeletons(harness).length, 6, "a search has no cache to show, so it shows skeletons");
  harness.scheduler.advance(250);

  const request = socket.sent[socket.sent.length - 1];
  assert.equal(request.method, "x.ai/session/list");
  assert.deepEqual(request.params, { cwd: "/work/project", query: "alpha", limit: 50 });
});

test("ux1: loading without a cache renders six skeleton rows", async () => {
  const harness = createHarness();
  await startSession(harness);
  // 有本地历史时按规格不叠骨架（骨架只给"真没数据"的场合）
  harness.storage.delete("qidiPhone.history");
  harness.document.getElementById("btn-back").click();

  assert.equal(sessionListSkeletons(harness).length, 6);
  assert.equal(sessionListRows(harness).length, 0);
  assert.equal(
    findOneByClass(harness.document.getElementById("session-list"), "list-status").textContent,
    "正在加载会话…"
  );
});

test("app integration: a hung session/load falls back to a new session after 10s", async () => {
  const harness = createHarness({
    storage: { "qidiPhone.sessionId": "sess-old", "qidiPhone.resume": "1" }
  });
  const doc = harness.document;
  doc.getElementById("in-url").value = "ws://pc.test:2419/ws";
  doc.getElementById("in-secret").value = "secret";
  doc.getElementById("in-cwd").value = "/work/project";
  doc.getElementById("btn-connect").click();

  const socket = harness.sockets[0];
  socket.open();
  const init = socket.sent[0];
  socket.receive({ id: init.id, result: { agentCapabilities: { loadSession: true } } });
  await flushPromises();

  const oldLoad = socket.sent.find((message) => message.method === "session/load");
  assert.ok(oldLoad, "auto resume must send session/load");

  harness.scheduler.advance(10000);
  await flushPromises();

  const newReq = socket.sent.find((message) => message.method === "session/new");
  assert.ok(newReq, "timeout must fall back to session/new");
  socket.receive({ id: newReq.id, result: { sessionId: "sess-new" } });
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-new");
  assert.match(doc.getElementById("messages").textContent, /上次会话恢复超时/);

  // Late response from the abandoned load must not overwrite the new session.
  socket.receive({ id: oldLoad.id, result: { models: { currentModelId: "old-model", availableModels: [] } } });
  await flushPromises();
  assert.equal(harness.storage.get("qidiPhone.sessionId"), "sess-new");
  assert.equal(doc.getElementById("view-chat").classList.contains("session-loading"), false);
});

/* ==================================================================
 * UX-2 §1.2 语音输入（原生 QidiVoice 桥优先，Web Speech 兜底）
 * ================================================================== */

test("app integration: mic click prefers the native QidiVoice bridge and enters recording", async () => {
  const harness = createHarness();
  await startSession(harness);
  let started = 0;
  harness.sandbox.QidiVoice = { start() { started += 1; } };

  harness.document.getElementById("btn-mic").click();

  assert.equal(started, 1);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), true);
  // 桥在时不得走"不支持"提示
  assert.equal(harness.document.getElementById("toast").textContent, "");
});

test("app integration: native voice callback appends text to the composer and resets the button", async () => {
  const harness = createHarness();
  await startSession(harness);
  harness.sandbox.QidiVoice = { start() {} };
  const input = harness.document.getElementById("input");
  harness.document.getElementById("btn-mic").click();

  harness.sandbox.__qidiVoiceResult("帮我跑一下测试", null);

  assert.equal(input.value, "帮我跑一下测试");
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("app integration: native voice callback appends instead of overwriting existing text", async () => {
  const harness = createHarness();
  await startSession(harness);
  harness.sandbox.QidiVoice = { start() {} };
  const input = harness.document.getElementById("input");
  input.value = "已有文字";
  harness.document.getElementById("btn-mic").click();

  harness.sandbox.__qidiVoiceResult("追加内容", "");

  assert.equal(input.value, "已有文字 追加内容");
});

test("app integration: native voice error toasts a readable message and resets the button", async () => {
  const harness = createHarness();
  await startSession(harness);
  harness.sandbox.QidiVoice = { start() {} };
  const input = harness.document.getElementById("input");
  harness.document.getElementById("btn-mic").click();

  harness.sandbox.__qidiVoiceResult("", "没有可用的语音识别器");

  assert.equal(input.value, "");
  assert.match(harness.document.getElementById("toast").textContent, /语音输入失败.*没有可用的语音识别器/);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("app integration: native voice empty result asks the user to retry", async () => {
  const harness = createHarness();
  await startSession(harness);
  harness.sandbox.QidiVoice = { start() {} };
  harness.document.getElementById("btn-mic").click();

  harness.sandbox.__qidiVoiceResult("   ", null);

  assert.match(harness.document.getElementById("toast").textContent, /没有听清/);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("app integration: voice start failure resets the button instead of leaving it recording", async () => {
  const harness = createHarness();
  await startSession(harness);
  harness.sandbox.QidiVoice = { start() { throw new Error("no recognizer"); } };

  harness.document.getElementById("btn-mic").click();

  assert.match(harness.document.getElementById("toast").textContent, /语音启动失败.*no recognizer/);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("app integration: without a bridge and without Web Speech the composer reports unsupported", async () => {
  const harness = createHarness();
  await startSession(harness);

  harness.document.getElementById("btn-mic").click();

  assert.equal(harness.document.getElementById("toast").textContent, "当前设备不支持语音输入");
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("app integration: without a bridge the Web Speech fallback still feeds the input", async () => {
  const harness = createHarness();
  await startSession(harness);
  const instances = [];
  class FakeRecognition {
    constructor() { instances.push(this); }
    start() { this.started = true; }
    stop() { this.stopped = true; }
  }
  harness.sandbox.SpeechRecognition = FakeRecognition;
  const input = harness.document.getElementById("input");

  harness.document.getElementById("btn-mic").click();
  assert.equal(instances.length, 1);
  assert.equal(instances[0].started, true);
  assert.equal(instances[0].lang, "zh-CN");
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), true);

  instances[0].onresult({ results: [[{ transcript: "语音兜底" }]] });
  assert.equal(input.value, "语音兜底");

  instances[0].onend();
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

/* ==================================================================
 * UX-2 §1.3 图片附件（限制 / 缩略图 / content / 成功失败清理）
 * ================================================================== */

test("app integration: choosing an image renders a data-URL thumbnail with a remove button", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  await startSession(harness);

  chooseFiles(harness, [imageFile("cat.png", 2048, { base64: "QUJDRA==" })]);
  await flushPromises();

  const thumbs = attachmentThumbs(harness);
  assert.equal(thumbs.length, 1);
  assert.equal(attachmentStrip(harness).classList.contains("hidden"), false);
  const img = thumbs[0].children.find((child) => child.tag === "img");
  assert.equal(img.src, "data:image/png;base64,QUJDRA==");
  assert.equal(thumbs[0].classList.contains("attachment-thumb"), true);

  findOneByClass(thumbs[0], "attachment-remove").click();
  assert.equal(attachmentThumbs(harness).length, 0);
  assert.equal(attachmentStrip(harness).classList.contains("hidden"), true);
});

test("app integration: more than four images are rejected with an explicit hint", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  await startSession(harness);

  chooseFiles(harness, [
    imageFile("a.png", 1024), imageFile("b.png", 1024), imageFile("c.png", 1024),
    imageFile("d.png", 1024), imageFile("e.png", 1024)
  ]);
  await flushPromises();

  assert.equal(attachmentThumbs(harness).length, 4);
  assert.equal(harness.document.getElementById("toast").textContent, "最多只能添加 4 张图片");
});

test("app integration: a single image over 8MB is rejected before reading", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  await startSession(harness);

  chooseFiles(harness, [imageFile("huge.png", 9 * 1024 * 1024)]);
  await flushPromises();

  assert.equal(attachmentThumbs(harness).length, 0);
  assert.match(harness.document.getElementById("toast").textContent, /huge\.png.*超过单张 8MB 上限/);
});

test("app integration: images that would exceed 20MB in total are rejected", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  await startSession(harness);

  const sevenMb = 7 * 1024 * 1024;
  chooseFiles(harness, [imageFile("1.png", sevenMb), imageFile("2.png", sevenMb), imageFile("3.png", sevenMb)]);
  await flushPromises();

  assert.equal(attachmentThumbs(harness).length, 2);
  assert.equal(harness.document.getElementById("toast").textContent, "图片合计不能超过 20MB");
});

test("app integration: prompt content carries text plus prefix-free image blocks", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  const socket = await startSession(harness);
  chooseFiles(harness, [imageFile("cat.png", 1024, { base64: "QUJDRA==" })]);
  await flushPromises();

  const input = harness.document.getElementById("input");
  input.value = "看看这张图";
  harness.document.getElementById("btn-send").click();

  const prompt = socket.sent[socket.sent.length - 1];
  assert.equal(prompt.method, "session/prompt");
  assert.deepEqual(prompt.params, {
    sessionId: "sess-a",
    prompt: [
      { type: "text", text: "看看这张图" },
      { type: "image", data: "QUJDRA==", mimeType: "image/png" }
    ]
  });
});

test("app integration: an image-only prompt sends an empty text block", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  const socket = await startSession(harness);
  chooseFiles(harness, [imageFile("cat.webp", 512, { type: "image/webp", base64: "QUJD" })]);
  await flushPromises();

  harness.document.getElementById("btn-send").click();

  const prompt = socket.sent[socket.sent.length - 1];
  assert.equal(prompt.method, "session/prompt");
  assert.deepEqual(prompt.params.prompt, [
    { type: "text", text: "" },
    { type: "image", data: "QUJD", mimeType: "image/webp" }
  ]);
});

test("app integration: a successful prompt clears the attachments", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  const socket = await startSession(harness);
  chooseFiles(harness, [imageFile("cat.png", 1024)]);
  await flushPromises();
  harness.document.getElementById("input").value = "带图请求";
  harness.document.getElementById("btn-send").click();

  const prompt = socket.sent[socket.sent.length - 1];
  assert.equal(attachmentThumbs(harness).length, 0, "attachments clear as soon as the prompt is on the wire");

  socket.receive({ id: prompt.id, result: { stopReason: "end_turn" } });
  await flushPromises();

  assert.equal(attachmentThumbs(harness).length, 0);
  assert.equal(attachmentStrip(harness).classList.contains("hidden"), true);
  assert.deepEqual(systemMessages(harness), []);
});

test("app integration: a failed prompt restores both text and attachments", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  const socket = await startSession(harness);
  chooseFiles(harness, [imageFile("cat.png", 1024)]);
  await flushPromises();
  const input = harness.document.getElementById("input");
  input.value = "失败也别丢";
  harness.document.getElementById("btn-send").click();
  const prompt = socket.sent[socket.sent.length - 1];

  socket.receive({ id: prompt.id, error: { code: -32000, message: "boom" } });
  await flushPromises();

  assert.equal(input.value, "失败也别丢");
  assert.equal(attachmentThumbs(harness).length, 1);
  assert.match(harness.document.getElementById("toast").textContent, /请求出错/);
});

test("app integration: a broken image read is reported and leaves no thumbnail", async () => {
  const harness = createHarness({ fileReader: FakeFileReader });
  await startSession(harness);

  chooseFiles(harness, [imageFile("broken.png", 1024, { readError: true })]);
  await flushPromises();

  assert.equal(attachmentThumbs(harness).length, 0);
  assert.match(harness.document.getElementById("toast").textContent, /图片读取失败/);
});

/* ==================================================================
 * UX-2 §1.4 中断/取消提示（stop reason 映射 + 双信号幂等）
 * ================================================================== */

function turnCompleted(sessionId, eventId, stopReason) {
  const update = { sessionUpdate: "turn_completed" };
  if (stopReason !== undefined) update.stop_reason = stopReason;
  return updateMessage(sessionId, eventId, update);
}

test("app integration: cancelled stop reason renders the cancelled system message once", async () => {
  const harness = createHarness();
  const { socket } = await startRunningTurn(harness);

  socket.receive(turnCompleted("sess-a", "evt-cancel", "cancelled"));
  await flushPromises();

  assert.deepEqual(systemMessages(harness), ["回复已取消"]);
  assert.equal(harness.document.getElementById("input").placeholder, "说点什么…");
});

test("app integration: max_tokens, refusal and unknown stop reasons map to readable messages", async () => {
  for (const [reason, expected] of [
    ["max_tokens", "回复达到长度上限，已停止"],
    ["refusal", "模型拒绝继续"],
    ["tool_error", "回复中断：tool_error"]
  ]) {
    const harness = createHarness();
    const { socket } = await startRunningTurn(harness);
    socket.receive(turnCompleted("sess-a", "evt-" + reason, reason));
    await flushPromises();
    assert.deepEqual(systemMessages(harness), [expected]);
  }
});

test("app integration: end_turn and empty stop reasons stay silent", async () => {
  const harness = createHarness();
  const { socket, prompt } = await startRunningTurn(harness);

  socket.receive({ id: prompt.id, result: { stopReason: "end_turn" } });
  await flushPromises();
  assert.deepEqual(systemMessages(harness), []);

  const second = createHarness();
  const secondRun = await startRunningTurn(second);
  secondRun.socket.receive(turnCompleted("sess-a", "evt-empty", undefined));
  await flushPromises();
  assert.deepEqual(systemMessages(second), []);
});

test("app integration: both stop signals produce only one system message per turn", async () => {
  const harness = createHarness();
  const { socket, prompt } = await startRunningTurn(harness);

  socket.receive(turnCompleted("sess-a", "evt-dup-1", "cancelled"));
  socket.receive({ id: prompt.id, result: { stopReason: "cancelled" } });
  await flushPromises();

  assert.deepEqual(systemMessages(harness), ["回复已取消"]);
});

test("app integration: a late stop reason still reports once when the first signal was silent", async () => {
  const harness = createHarness();
  const { socket, prompt } = await startRunningTurn(harness);

  socket.receive(turnCompleted("sess-a", "evt-silent", undefined));
  await flushPromises();
  assert.deepEqual(systemMessages(harness), []);

  socket.receive({ id: prompt.id, result: { stopReason: "refusal" } });
  await flushPromises();
  assert.deepEqual(systemMessages(harness), ["模型拒绝继续"]);
});

test("app integration: permission failure adds a retry hint to the cancelled message", async () => {
  const harness = createHarness();
  const { socket } = await startRunningTurn(harness);

  socket.receive({
    jsonrpc: "2.0",
    id: 101,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-cancel", title: "Write" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  harness.document.getElementById("perm-cancel").click();
  socket.receive(turnCompleted("sess-a", "evt-perm-cancel", "cancelled"));
  await flushPromises();

  assert.deepEqual(systemMessages(harness), [
    "回复已取消",
    "权限请求失败，回复已取消；允许工具后可重试"
  ]);
});

test("app integration: a new prompt re-arms the stop notice", async () => {
  const harness = createHarness();
  const { socket, prompt } = await startRunningTurn(harness);

  socket.receive(turnCompleted("sess-a", "evt-r1", "cancelled"));
  await flushPromises();
  assert.deepEqual(systemMessages(harness), ["回复已取消"]);

  socket.receive({ id: prompt.id, result: { stopReason: "cancelled" } });
  await flushPromises();
  assert.equal(systemMessages(harness).length, 1, "same turn must stay deduped");

  harness.document.getElementById("input").value = "再试一次";
  harness.document.getElementById("btn-send").click();
  const next = socket.sent.filter((message) => message.method === "session/prompt").pop();
  socket.receive({ id: next.id, result: { stopReason: "cancelled" } });
  await flushPromises();

  assert.deepEqual(systemMessages(harness), ["回复已取消", "回复已取消"]);
});
/* ==================================================================
 * Voice-1 §4 微信式语音：转文字 / 发语音（按住录音、松开发送、语音气泡）
 * ================================================================== */

test("voice-1: 发语音 is the default mode and the segmented control reflects it", () => {
  const harness = createHarness();

  const audioBtn = harness.document.getElementById("btn-voice-audio");
  const textBtn = harness.document.getElementById("btn-voice-text");
  assert.equal(audioBtn.getAttribute("aria-pressed"), "true");
  assert.equal(audioBtn.classList.contains("selected"), true);
  assert.equal(textBtn.getAttribute("aria-pressed"), "false");
  assert.equal(harness.document.getElementById("btn-mic").getAttribute("aria-label"), "按住录音，松开发送语音");
});

test("voice-1: switching the mode persists qidiPhone.voiceMode and drives the mic label", () => {
  const harness = createHarness();

  harness.document.getElementById("btn-voice-text").click();
  assert.equal(harness.storage.get("qidiPhone.voiceMode"), "text");
  assert.equal(harness.document.getElementById("btn-voice-text").getAttribute("aria-pressed"), "true");
  assert.equal(harness.document.getElementById("btn-mic").getAttribute("aria-label"), "语音转文字");

  harness.document.getElementById("btn-voice-audio").click();
  assert.equal(harness.storage.get("qidiPhone.voiceMode"), "audio");
  assert.equal(harness.document.getElementById("btn-voice-audio").getAttribute("aria-pressed"), "true");
  assert.equal(harness.document.getElementById("btn-mic").getAttribute("aria-label"), "按住录音，松开发送语音");
});

test("voice-1: a stored text mode is restored on startup", () => {
  const harness = createHarness({ storage: { "qidiPhone.voiceMode": "text" } });

  assert.equal(harness.document.getElementById("btn-voice-text").getAttribute("aria-pressed"), "true");
  assert.equal(harness.document.getElementById("btn-voice-audio").getAttribute("aria-pressed"), "false");
});

test("voice-1: text mode gates the first attempt behind the engine guide, records engine_ready, then never nags again", async () => {
  const harness = createHarness({ storage: { "qidiPhone.voiceMode": "text" } });
  await startSession(harness);
  let started = 0;
  harness.sandbox.QidiVoice = { start() { started += 1; } };

  harness.document.getElementById("btn-mic").click();
  assert.equal(started, 0, "the guide must gate the very first text-mode attempt");
  assert.equal(harness.document.getElementById("voice-guide").classList.contains("hidden"), false);

  harness.document.getElementById("voice-guide-continue").click();
  assert.equal(harness.storage.get("qidiPhone.voiceEngineReady"), "1");
  assert.equal(started, 1);
  assert.equal(harness.document.getElementById("voice-guide").classList.contains("hidden"), true);

  harness.sandbox.__qidiVoiceResult("识别结果", null);
  assert.equal(harness.document.getElementById("input").value, "识别结果");

  harness.document.getElementById("btn-mic").click();
  assert.equal(started, 2, "after 继续语音输入 the guide must not reappear");
  assert.equal(harness.document.getElementById("voice-guide").classList.contains("hidden"), true);
});

test("voice-1: 语音引擎设置 also writes engine_ready without starting recognition", async () => {
  const harness = createHarness({ storage: { "qidiPhone.voiceMode": "text" } });
  await startSession(harness);
  let started = 0;
  let settingsCalls = 0;
  harness.sandbox.QidiVoice = {
    start() { started += 1; },
    settings() { settingsCalls += 1; }
  };

  harness.document.getElementById("btn-mic").click();
  harness.document.getElementById("voice-guide-settings").click();

  assert.equal(harness.storage.get("qidiPhone.voiceEngineReady"), "1");
  assert.equal(settingsCalls, 1, "the native bridge is asked to open the engine settings");
  assert.equal(started, 0, "设置 is not 继续语音输入：recognition must not start");
  assert.equal(harness.document.getElementById("voice-guide").classList.contains("hidden"), true);
});

test("voice-1: audio mode never shows the engine guide, even on first use", async () => {
  const harness = createHarness();
  await startSession(harness);
  installRecording(harness);
  let started = 0;
  harness.sandbox.QidiVoice = { start() { started += 1; } };

  pressMic(harness);
  await flushPromises();
  assert.equal(harness.document.getElementById("voice-guide").classList.contains("hidden"), true);

  releaseMic(harness);
  await flushPromises();
  // 松手后浏览器还会补一个 click：发语音模式必须忽略它（否则会额外触发一次识别）
  harness.document.getElementById("btn-mic").click();
  assert.equal(started, 0);
});

test("voice-1: press-and-hold requests the mic and starts MediaRecorder with the opus mime", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const rec = installRecording(harness);

  pressMic(harness);
  await flushPromises();

  assert.equal(rec.getUserMediaCalls.length, 1);
  assert.equal(rec.getUserMediaCalls[0].audio, true);
  assert.equal(rec.recorders.length, 1);
  assert.equal(rec.recorders[0].requestedMimeType, "audio/webm;codecs=opus");
  assert.equal(rec.recorders[0].state, "recording");
  assert.equal(recordingBar(harness).classList.contains("hidden"), false);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), true);
  assert.equal(socket.sent.some((message) => message.method === "session/prompt"), false);
});

test("voice-1: mp4-only devices fall back to audio/mp4 and recorders without mime support use the browser default", async () => {
  const mp4 = createHarness();
  await startSession(mp4);
  const mp4Rec = installRecording(mp4, { mimeTypes: ["audio/mp4"] });
  pressMic(mp4);
  await flushPromises();
  assert.equal(mp4Rec.recorders[0].requestedMimeType, "audio/mp4");

  const legacy = createHarness();
  await startSession(legacy);
  const legacyRec = installRecording(legacy, { noTypeSupport: true });
  pressMic(legacy);
  await flushPromises();
  assert.equal(legacyRec.recorders[0].requestedMimeType, "", "no isTypeSupported → browser default");
});

test("voice-1: releasing sends the audio content block (base64 without the data: prefix) plus the typed text", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  installRecording(harness);
  const input = harness.document.getElementById("input");
  input.value = "顺便看看日志";

  pressMic(harness);
  await flushPromises();
  releaseMic(harness);
  await flushPromises();

  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  assert.ok(prompt, "session/prompt must be sent on release");
  assert.deepEqual(prompt.params.prompt, [
    { type: "text", text: "顺便看看日志" },
    { type: "audio", data: "QUJD", mimeType: "audio/webm;codecs=opus" }
  ]);
  assert.equal(input.value, "", "the composer text travels with the audio block");
  assert.equal(recordingBar(harness).classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: the recording clock shows elapsed time and auto-sends at 60 seconds", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  installRecording(harness);

  pressMic(harness);
  await flushPromises();
  harness.scheduler.advance(3000);
  assert.equal(harness.document.getElementById("recording-time").textContent, "0:03");

  harness.scheduler.advance(57000);
  await flushPromises();

  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  assert.ok(prompt, "60s recording auto-sends");
  assert.equal(prompt.params.prompt.length, 1, "an audio-only message carries just the audio block");
  assert.equal(prompt.params.prompt[0].type, "audio");
  assert.match(harness.document.getElementById("toast").textContent, /已录满 60 秒/);
  assert.equal(recordingBar(harness).classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: pointercancel cancels the recording, releases the mic and sends nothing", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const rec = installRecording(harness);

  pressMic(harness);
  await flushPromises();
  releaseMic(harness, "pointercancel");
  await flushPromises();

  assert.equal(socket.sent.some((message) => message.method === "session/prompt"), false);
  assert.equal(rec.streams[0].tracks[0].stopped, true, "the mic track must be released");
  assert.equal(recordingBar(harness).classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: switching the mode while recording cancels the recording", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const rec = installRecording(harness);

  pressMic(harness);
  await flushPromises();
  harness.document.getElementById("btn-voice-text").click();
  await flushPromises();

  assert.equal(harness.storage.get("qidiPhone.voiceMode"), "text");
  assert.equal(socket.sent.some((message) => message.method === "session/prompt"), false);
  assert.equal(rec.streams[0].tracks[0].stopped, true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: a hidden page cancels the recording", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  installRecording(harness);

  pressMic(harness);
  await flushPromises();
  harness.document.hidden = true;
  (harness.documentListeners.visibilitychange || []).forEach((handler) => handler());
  await flushPromises();

  assert.equal(socket.sent.some((message) => message.method === "session/prompt"), false);
  assert.equal(recordingBar(harness).classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: a rejected getUserMedia resets the UI and never sends", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  installRecording(harness, { getUserMediaError: "Permission denied" });

  pressMic(harness);
  await flushPromises();

  assert.match(harness.document.getElementById("toast").textContent, /麦克风权限被拒绝或不可用.*Permission denied/);
  assert.equal(recordingBar(harness).classList.contains("hidden"), true);
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);

  releaseMic(harness);
  await flushPromises();
  assert.equal(socket.sent.some((message) => message.method === "session/prompt"), false);
});

test("voice-1: recordings over 25MB and empty recordings are dropped with a message", async () => {
  const big = createHarness();
  const bigSocket = await startSession(big);
  installRecording(big, { chunkBytes: 26 * 1024 * 1024 });
  pressMic(big);
  await flushPromises();
  releaseMic(big);
  await flushPromises();
  assert.match(big.document.getElementById("toast").textContent, /超过 25MB 上限/);
  assert.equal(bigSocket.sent.some((message) => message.method === "session/prompt"), false);

  const empty = createHarness();
  const emptySocket = await startSession(empty);
  installRecording(empty, { chunkBytes: 0 });
  pressMic(empty);
  await flushPromises();
  releaseMic(empty);
  await flushPromises();
  assert.match(empty.document.getElementById("toast").textContent, /没有录到声音/);
  assert.equal(emptySocket.sent.some((message) => message.method === "session/prompt"), false);
  assert.equal(empty.document.getElementById("btn-mic").classList.contains("recording"), false);
});

test("voice-1: the echoed audio block renders a voice bubble with a play button and the recorded duration", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const rec = installRecording(harness);

  pressMic(harness);
  await flushPromises();
  harness.scheduler.advance(4000);
  releaseMic(harness);
  await flushPromises();

  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  const block = prompt.params.prompt.find((item) => item.type === "audio");
  socket.receive(updateMessage("sess-a", "evt-voice-1", {
    sessionUpdate: "user_message_chunk",
    content: block
  }));

  const bubbles = audioBubbles(harness);
  assert.equal(bubbles.length, 1);
  assert.equal(findOneByClass(bubbles[0], "audio-duration").textContent, "0:04");

  const playBtn = findOneByClass(bubbles[0], "audio-play");
  assert.equal(playBtn.textContent, "▶");
  playBtn.click();

  assert.equal(rec.created.length, 1, "playback uses URL.createObjectURL");
  const player = findOneByClass(bubbles[0], "audio-player");
  assert.equal(player.src, rec.created[0].url);
  assert.equal(playBtn.textContent, "⏸");

  playBtn.click();
  assert.equal(playBtn.textContent, "▶");
});

test("voice-1: voice bubble blob URLs are revoked when the message list is cleared", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const rec = installRecording(harness);

  pressMic(harness);
  await flushPromises();
  releaseMic(harness);
  await flushPromises();

  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  const block = prompt.params.prompt.find((item) => item.type === "audio");
  socket.receive(updateMessage("sess-a", "evt-voice-2", {
    sessionUpdate: "user_message_chunk",
    content: block
  }));
  findOneByClass(audioBubbles(harness)[0], "audio-play").click();
  assert.equal(rec.created.length, 1);

  // 新建会话前会先 detach 旧会话：等 detach 超时兜底（1.5s）再走 go()
  harness.document.getElementById("menu-new").click();
  harness.scheduler.advance(1500);
  await flushPromises();
  assert.deepEqual(rec.revoked, [rec.created[0].url]);
});

test("voice-1: devices without MediaRecorder degrade to the text path instead of getting stuck", async () => {
  const harness = createHarness();
  await startSession(harness);
  let started = 0;
  harness.sandbox.QidiVoice = { start() { started += 1; } };

  pressMic(harness);
  await flushPromises();
  assert.equal(harness.document.getElementById("btn-mic").classList.contains("recording"), false);

  harness.document.getElementById("btn-mic").click();
  assert.equal(started, 1, "no recorder support → click falls back to local recognition");
});

test("voice-1: a failed audio send keeps the UI idle and shows the audio failure", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  installRecording(harness);

  pressMic(harness);
  await flushPromises();
  releaseMic(harness);
  await flushPromises();

  const prompt = socket.sent.find((message) => message.method === "session/prompt");
  socket.receive({ id: prompt.id, error: { message: "audio sidecar unavailable" } });
  await flushPromises();

  assert.match(harness.document.getElementById("toast").textContent, /语音发送失败.*audio sidecar unavailable/);
  assert.equal(harness.document.getElementById("btn-send").textContent, "发送");
  assert.equal(harness.document.getElementById("recording-bar").classList.contains("hidden"), true);
});

/* ---------------- AI 形象：可选择性加载 ---------------- */

test("mascot: default off injects no script/style; menu toggle lazy-loads and unmounts", async () => {
  const harness = createHarness();
  assert.equal(harness.storage.has("qidiPhone.mascot"), false);
  assert.equal(harness.document.head.children.length, 0, "disabled mascot must not fetch anything");
  const menuBtn = harness.document.getElementById("menu-mascot");
  assert.equal(menuBtn.textContent, "AI 形象：关");

  menuBtn.click();
  assert.equal(harness.storage.get("qidiPhone.mascot"), "1");
  assert.equal(menuBtn.textContent, "AI 形象：开");
  const link = harness.document.head.children.find((node) => node.tag === "link");
  const script = harness.document.head.children.find((node) => node.tag === "script");
  assert.ok(link && /mascot\.css/.test(link.href || link.getAttribute("href")));
  assert.ok(script && /lib\/qidi-mascot\.js/.test(script.src || script.getAttribute("src")));

  // 模拟浏览器加载完脚本：注入真实模块并触发 onload
  const mascotSource = fs.readFileSync(path.join(__dirname, "../lib/qidi-mascot.js"), "utf8");
  vm.runInContext(mascotSource, harness.sandbox, { filename: "lib/qidi-mascot.js" });
  script.onload();
  await flushPromises();
  await flushPromises();

  const chatView = harness.document.getElementById("view-chat");
  const widget = findOneByClass(chatView, "mascot-widget");
  assert.equal(widget.getAttribute("data-state"), "idle");
  assert.match(harness.document.getElementById("toast").textContent, /AI 形象已开启/);

  // 关闭：移除节点、无需重新加载
  menuBtn.click();
  assert.equal(harness.storage.get("qidiPhone.mascot"), "0");
  assert.equal(menuBtn.textContent, "AI 形象：关");
  assert.equal(findAllByClass(chatView, "mascot-widget").length, 0);
  assert.equal(harness.document.head.children.filter((node) => node.tag === "script").length, 1);
});

test("mascot: previously opted-in users lazy-load on startup without any new static tags", async () => {
  const harness = createHarness({ storage: { "qidiPhone.mascot": "1" } });
  const script = harness.document.head.children.find((node) => node.tag === "script");
  assert.ok(script && /lib\/qidi-mascot\.js/.test(script.src || script.getAttribute("src")));
  assert.equal(harness.document.getElementById("menu-mascot").textContent, "AI 形象：开");
});

test("mascot: script load failure rolls the preference back to off", async () => {
  const harness = createHarness();
  const menuBtn = harness.document.getElementById("menu-mascot");
  menuBtn.click();
  const script = harness.document.head.children.find((node) => node.tag === "script");
  script.onerror();
  await flushPromises();
  assert.equal(harness.storage.get("qidiPhone.mascot"), "0");
  assert.equal(menuBtn.textContent, "AI 形象：关");
  assert.match(harness.document.getElementById("toast").textContent, /AI 形象加载失败/);
});

test("mascot: turn/tool/permission events drive the mounted mascot state", async () => {
  const harness = createHarness({ storage: { "qidiPhone.mascot": "1" } });
  const script = harness.document.head.children.find((node) => node.tag === "script");
  const mascotSource = fs.readFileSync(path.join(__dirname, "../lib/qidi-mascot.js"), "utf8");
  vm.runInContext(mascotSource, harness.sandbox, { filename: "lib/qidi-mascot.js" });
  script.onload();
  await flushPromises();
  await flushPromises();

  const widget = findOneByClass(harness.document.getElementById("view-chat"), "mascot-widget");
  assert.equal(widget.getAttribute("data-state"), "idle");

  const { socket } = await startRunningTurn(harness, "do the thing");
  assert.equal(widget.getAttribute("data-state"), "thinking");

  socket.receive(updateMessage("sess-a", "mascot-1", {
    sessionUpdate: "tool_call",
    toolCallId: "tc-m1",
    title: "读取文件",
    kind: "read",
    status: "in_progress"
  }));
  assert.equal(widget.getAttribute("data-state"), "working");

  socket.receive(updateMessage("sess-a", "mascot-2", {
    sessionUpdate: "tool_call_update",
    toolCallId: "tc-m1",
    status: "completed"
  }));
  assert.equal(widget.getAttribute("data-state"), "thinking");

  socket.receive({
    id: 701,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "tc-m2", title: "写文件" },
      options: [{ optionId: "allow-once", name: "Allow once" }]
    }
  });
  assert.equal(widget.getAttribute("data-state"), "waiting");

  socket.receive(updateMessage("sess-a", "mascot-3", {
    sessionUpdate: "turn_completed",
    stop_reason: "end_turn"
  }));
  assert.equal(widget.getAttribute("data-state"), "done");
});

test("mascot: toggling off while the script is still loading never mounts the widget", async () => {
  const harness = createHarness();
  const menuBtn = harness.document.getElementById("menu-mascot");
  menuBtn.click();
  const script = harness.document.head.children.find((node) => node.tag === "script");
  assert.ok(script, "enabling should inject the lazy script tag");
  menuBtn.click();
  assert.equal(harness.storage.get("qidiPhone.mascot"), "0", "second click must persist off");

  const mascotSource = fs.readFileSync(path.join(__dirname, "../lib/qidi-mascot.js"), "utf8");
  vm.runInContext(mascotSource, harness.sandbox, { filename: "lib/qidi-mascot.js" });
  script.onload();
  await flushPromises();
  await flushPromises();
  assert.equal(
    findAllByClass(harness.document.getElementById("view-chat"), "mascot-widget").length,
    0,
    "stale load completion must not mount after user opted out"
  );
});

test("mascot: prompt RPC error drives the widget into the error state", async () => {
  const harness = createHarness({ storage: { "qidiPhone.mascot": "1" } });
  const script = harness.document.head.children.find((node) => node.tag === "script");
  const mascotSource = fs.readFileSync(path.join(__dirname, "../lib/qidi-mascot.js"), "utf8");
  vm.runInContext(mascotSource, harness.sandbox, { filename: "lib/qidi-mascot.js" });
  script.onload();
  await flushPromises();
  await flushPromises();

  const widget = findOneByClass(harness.document.getElementById("view-chat"), "mascot-widget");
  const { socket, prompt } = await startRunningTurn(harness, "fail please");
  assert.equal(widget.getAttribute("data-state"), "thinking", "sending a prompt starts thinking");
  socket.receive({ id: prompt.id, error: { message: "boom" } });
  await flushPromises();
  assert.equal(widget.getAttribute("data-state"), "error", "prompt RPC failure should show error state");
});

/* ---------------- 自动批准 / 会话预览与删除 ---------------- */

test("app integration: auto-approve toggle sends yolo_mode_changed and persists", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  const btn = harness.document.getElementById("menu-auto-approve");
  assert.equal(btn.textContent, "自动批准：关");
  const before = socket.sent.length;
  btn.click();
  await flushPromises();
  const notification = socket.sent.slice(before).find((m) => m.method === "x.ai/yolo_mode_changed");
  assert.ok(notification, "enabling auto-approve must send yolo_mode_changed");
  assert.deepEqual(notification.params, { yolo_mode: true, permission_mode: "always-approve" });
  assert.equal(harness.storage.get("qidiPhone.autoApprove"), "1");
  assert.equal(btn.textContent, "自动批准：开");
  assert.match(harness.document.getElementById("toast").textContent, /自动批准已开启/);

  const beforeOff = socket.sent.length;
  btn.click();
  await flushPromises();
  const off = socket.sent.slice(beforeOff).find((m) => m.method === "x.ai/yolo_mode_changed");
  assert.ok(off, "disabling auto-approve must send yolo_mode_changed");
  assert.deepEqual(off.params, { yolo_mode: false, permission_mode: "ask" });
  assert.equal(harness.storage.get("qidiPhone.autoApprove"), "0");
});

test("app integration: stored auto-approve adds yoloMode to session/new", async () => {
  const harness = createHarness({ storage: { "qidiPhone.autoApprove": "1" } });
  const socket = await startSession(harness);
  const created = socket.sent.find((m) => m.method === "session/new");
  assert.deepEqual(created.params, { cwd: "/work/project", mcpServers: [], _meta: { yoloMode: true } });
  assert.equal(harness.document.getElementById("menu-auto-approve").textContent, "自动批准：开");
});

test("app integration: permission auto button allows current and future permissions", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  socket.receive({
    id: 151,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-auto", title: "Bash" },
      options: [
        { optionId: "allow-once", name: "Yes, proceed" },
        { optionId: "reject-once", name: "No" }
      ]
    }
  });
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), false);
  const before = socket.sent.length;
  harness.document.getElementById("perm-auto").click();
  await flushPromises();
  const sent = socket.sent.slice(before);
  assert.ok(sent.some((m) => m.method === "x.ai/yolo_mode_changed"));
  const response = sent.find((m) => m.id === 151);
  assert.deepEqual(response, {
    jsonrpc: "2.0",
    id: 151,
    result: { outcome: { outcome: "selected", optionId: "allow-once" } }
  });
  assert.equal(harness.storage.get("qidiPhone.autoApprove"), "1");
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);

  const beforeNext = socket.sent.length;
  socket.receive({
    id: 152,
    method: "session/request_permission",
    params: {
      toolCall: { toolCallId: "call-auto-2", title: "Write" },
      options: [
        { optionId: "allow-once", name: "Yes" },
        { optionId: "reject-once", name: "No" }
      ]
    }
  });
  await flushPromises();
  const nextResponse = socket.sent.slice(beforeNext).find((m) => m.id === 152);
  assert.ok(nextResponse, "future permissions should be auto-approved");
  assert.equal(harness.document.getElementById("perm-sheet").classList.contains("hidden"), true);
});

test("app integration: session rows show content preview and delete requires two clicks", async () => {
  const harness = createHarness();
  const socket = await startSession(harness);
  harness.document.getElementById("btn-back").click();
  const listReq = socket.sent[socket.sent.length - 1];
  socket.receive({
    id: listReq.id,
    result: {
      result: {
        sessions: [{
          sessionId: "sess-old",
          title: "Old title",
          summary: "Old title",
          firstPrompt: "昨天讨论的旧内容预览",
          cwd: "/work/old",
          updatedAt: new Date().toISOString(),
          numMessages: 12,
          _meta: { "x.ai/session": { kind: "build" } }
        }]
      }
    }
  });
  await flushPromises();
  const wraps = sessionRowWraps(harness);
  assert.equal(wraps.length, 1);
  const preview = findOneByClass(wraps[0], "session-preview").textContent;
  assert.match(preview, /昨天讨论的旧内容预览/);
  assert.match(preview, /12 条/);
  findOneByClass(wraps[0], "session-more").click();
  const delBtn = harness.document.getElementById("session-action-delete");
  assert.equal(delBtn.textContent, "删除会话");
  const before = socket.sent.length;
  clickWithBubbling(harness, delBtn);
  assert.equal(socket.sent.slice(before).some((m) => m.method === "x.ai/session/delete"), false);
  assert.equal(delBtn.textContent, "再次点击确认删除");
  assert.equal(harness.document.getElementById("session-action-menu").classList.contains("hidden"), false, "first click must keep confirm menu open");
  clickWithBubbling(harness, delBtn);
  const delReq = socket.sent.slice(before).find((m) => m.method === "x.ai/session/delete");
  assert.ok(delReq, "second click must send x.ai/session/delete");
  assert.deepEqual(delReq.params, { sessionId: "sess-old", cwd: "/work/old" });
  socket.receive({ id: delReq.id, result: { success: true } });
  await flushPromises();
  assert.equal(sessionRowWraps(harness).length, 0);
  assert.equal(harness.document.getElementById("session-action-menu").classList.contains("hidden"), true);
  assert.match(harness.document.getElementById("toast").textContent, /已删除会话/);
});
