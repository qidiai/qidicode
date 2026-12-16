"use strict";

/* I4-A2 手机侧配对逻辑单测：URL 推导 / /pair 兑换编排 / 安全存储回落策略。
 * 走纯逻辑（lib/qidi-pairing.js），DOM 与 WS 的联动见 app.integration.test.js。
 */

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-pairing.js"), "utf8");
const window = {};
new Function("window", source)(window);
const pairing = window.QidiPairing;

function memoryStorage(seed) {
  const map = new Map(Object.entries(seed || {}));
  return {
    map,
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
    removeItem: (key) => map.delete(key)
  };
}

function store(env) {
  return pairing.createSecureStore(env);
}

function fetchStub(response, calls) {
  return function request(url, init) {
    calls.push({ url, init });
    return Promise.resolve(response);
  };
}

function jsonResponse(status, body) {
  return { status, ok: status >= 200 && status < 300, json: () => Promise.resolve(body) };
}

/* ------------------------------ pairUrlFromWs ------------------------------ */

test("QidiPairing pairUrlFromWs maps ws→http, drops /ws and appends /pair", () => {
  assert.equal(pairing.pairUrlFromWs("ws://192.168.1.10:2419/ws"), "http://192.168.1.10:2419/pair");
  assert.equal(pairing.pairUrlFromWs("wss://pc.example.com/ws"), "https://pc.example.com/pair");
});

test("QidiPairing pairUrlFromWs keeps inner paths and tolerates trailing slashes", () => {
  assert.equal(pairing.pairUrlFromWs("ws://host:2419/agent/ws"), "http://host:2419/agent/pair");
  assert.equal(pairing.pairUrlFromWs("ws://host:2419/ws/"), "http://host:2419/pair");
  assert.equal(pairing.pairUrlFromWs("ws://host:2419"), "http://host:2419/pair");
  assert.equal(pairing.pairUrlFromWs("ws://host:2419/"), "http://host:2419/pair");
  assert.equal(pairing.pairUrlFromWs("ws://host:2419/ws?x=1"), "http://host:2419/pair");
  assert.equal(pairing.pairUrlFromWs("ws://host:2419/wss"), "http://host:2419/wss/pair", "/wss 不是 /ws");
});

test("QidiPairing pairUrlFromWs refuses to guess outside ws/wss", () => {
  assert.equal(pairing.pairUrlFromWs("http://host:2419/ws"), null);
  assert.equal(pairing.pairUrlFromWs("https://host/ws"), null);
  assert.equal(pairing.pairUrlFromWs(""), null);
  assert.equal(pairing.pairUrlFromWs(null), null);
  assert.equal(pairing.pairUrlFromWs(undefined), null);
  assert.equal(pairing.pairUrlFromWs("ws://"), null);
});

/* ------------------------------ exchangePairCode ------------------------------ */

test("QidiPairing exchangePairCode posts the code and resolves the token", async () => {
  const calls = [];
  const result = await pairing.exchangePairCode({
    request: fetchStub(jsonResponse(200, { token: "qdi_abc", deviceId: "dev_1" }), calls),
    url: "http://host:2419/pair",
    code: "pair_" + "a".repeat(32),
    deviceName: "Pixel 8"
  });

  assert.deepEqual(result, { ok: true, status: 200, token: "qdi_abc", deviceId: "dev_1" });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "http://host:2419/pair");
  assert.equal(calls[0].init.method, "POST");
  assert.equal(calls[0].init.headers["content-type"], "application/json");
  assert.deepEqual(JSON.parse(calls[0].init.body), { code: "pair_" + "a".repeat(32), deviceName: "Pixel 8" });
});

test("QidiPairing exchangePairCode never sends the legacy secret", async () => {
  const calls = [];
  await pairing.exchangePairCode({
    request: fetchStub(jsonResponse(200, { token: "qdi_abc" }), calls),
    url: "http://host:2419/pair",
    code: "pair_" + "b".repeat(32),
    deviceName: ""
  });
  const body = JSON.parse(calls[0].init.body);
  assert.deepEqual(Object.keys(body).sort(), ["code", "deviceName"]);
});

test("QidiPairing exchangePairCode maps every documented failure to a readable message", async () => {
  const cases = [
    [jsonResponse(400, { error: "invalid_request" }), /配对链接已损坏/],
    [jsonResponse(401, { error: "invalid_or_expired_code" }), /无效或已过期/],
    [jsonResponse(429, { error: "rate_limited" }), /频繁/],
    [jsonResponse(500, { error: "pairing_failed" }), /配对失败/],
    [jsonResponse(418, {}), /HTTP 418/]
  ];
  for (const [response, expected] of cases) {
    const result = await pairing.exchangePairCode({
      request: fetchStub(response, []),
      url: "http://host:2419/pair",
      code: "pair_" + "c".repeat(32),
      deviceName: "Pixel"
    });
    assert.equal(result.ok, false, "status " + response.status + " must fail");
    assert.match(result.message, expected);
    assert.equal(result.token, undefined);
  }
});

test("QidiPairing exchangePairCode treats a 200 without token as a failure", async () => {
  const result = await pairing.exchangePairCode({
    request: fetchStub(jsonResponse(200, { deviceId: "dev_1" }), []),
    url: "http://host:2419/pair",
    code: "pair_" + "d".repeat(32)
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "invalid_response");
});

test("QidiPairing exchangePairCode absorbs network errors instead of rejecting", async () => {
  const rejecting = () => Promise.reject(new Error("offline"));
  const thrown = () => { throw new Error("boom"); };

  const offline = await pairing.exchangePairCode({
    request: rejecting,
    url: "http://host:2419/pair",
    code: "pair_" + "e".repeat(32)
  });
  assert.equal(offline.ok, false);
  assert.equal(offline.code, "network");
  assert.match(offline.message, /连不上电脑端服务/);

  const thrownResult = await pairing.exchangePairCode({
    request: thrown,
    url: "http://host:2419/pair",
    code: "pair_" + "e".repeat(32)
  });
  assert.equal(thrownResult.ok, false);
  assert.equal(thrownResult.code, "network");
});

test("QidiPairing exchangePairCode fails fast without fetch or with an empty code", async () => {
  const noFetch = await pairing.exchangePairCode({ url: "http://host/pair", code: "pair_" + "f".repeat(32) });
  assert.equal(noFetch.ok, false);
  assert.equal(noFetch.code, "no_fetch");

  const calls = [];
  const emptyCode = await pairing.exchangePairCode({
    request: fetchStub(jsonResponse(200, { token: "qdi_x" }), calls),
    url: "http://host/pair",
    code: "   "
  });
  assert.equal(emptyCode.ok, false);
  assert.equal(calls.length, 0, "空配对码不发请求");
});

/* ------------------------------ createSecureStore ------------------------------ */

test("QidiPairing secure store prefers the Android bridge and purges the legacy plaintext token", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const s = store({
    bridge: () => ({ getToken: () => "qdi_keystore", saveToken: () => true, clearToken() {} }),
    getItem: storage.getItem,
    setItem: storage.setItem,
    removeItem: storage.removeItem
  });

  assert.equal(s.hasBridge(), true);
  assert.equal(s.getToken(), "qdi_keystore");
  assert.equal(storage.map.has("qidiPhone.secret"), false, "读到安全存储后清旧明文");
});

test("QidiPairing secure store falls back to localStorage without a bridge", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const s = store({ getItem: storage.getItem, setItem: storage.setItem, removeItem: storage.removeItem });

  assert.equal(s.hasBridge(), false);
  assert.equal(s.getToken(), "qdi_legacy");
  assert.equal(s.saveToken("qdi_new"), false, "无桥写 localStorage 并如实返回 false");
  assert.equal(storage.map.get("qidiPhone.secret"), "qdi_new");
});

test("QidiPairing secure store keeps the legacy token when the bridge has nothing yet", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const s = store({
    bridge: { getToken: () => null, saveToken: () => true, clearToken() {} },
    getItem: storage.getItem,
    setItem: storage.setItem,
    removeItem: storage.removeItem
  });
  assert.equal(s.getToken(), "qdi_legacy");
  assert.equal(storage.map.get("qidiPhone.secret"), "qdi_legacy", "桥没值不得凭空清掉旧令牌");
});

test("QidiPairing secure store survives a throwing bridge and falls back", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const s = store({
    bridge: {
      getToken() { throw new Error("keystore unavailable"); },
      saveToken() { throw new Error("keystore unavailable"); },
      clearToken() { throw new Error("keystore unavailable"); }
    },
    getItem: storage.getItem,
    setItem: storage.setItem,
    removeItem: storage.removeItem
  });

  assert.equal(s.getToken(), "qdi_legacy");
  assert.equal(s.saveToken("qdi_fresh"), false);
  assert.equal(storage.map.get("qidiPhone.secret"), "qdi_fresh");
  assert.doesNotThrow(() => s.clearToken());
  assert.equal(storage.map.has("qidiPhone.secret"), false);
});

test("QidiPairing secure store writes through the bridge and clears both on clear", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const saved = [];
  let cleared = 0;
  const s = store({
    bridge: {
      getToken: () => null,
      saveToken(token) { saved.push(token); return true; },
      clearToken() { cleared += 1; }
    },
    getItem: storage.getItem,
    setItem: storage.setItem,
    removeItem: storage.removeItem
  });

  assert.equal(s.saveToken("qdi_fresh"), true);
  assert.deepEqual(saved, ["qdi_fresh"]);
  assert.equal(storage.map.has("qidiPhone.secret"), false);

  s.clearToken();
  assert.equal(cleared, 1);
  assert.equal(storage.map.has("qidiPhone.secret"), false);
});

test("QidiPairing secure store ignores a bridge without getToken and rejects empty writes", () => {
  const storage = memoryStorage();
  const s = store({
    bridge: { saveToken: () => true },
    getItem: storage.getItem,
    setItem: storage.setItem,
    removeItem: storage.removeItem
  });

  assert.equal(s.hasBridge(), false);
  assert.equal(s.saveToken(""), false);
  assert.equal(s.saveToken(null), false);
  assert.equal(storage.map.size, 0);
  assert.equal(s.getToken(), null);
});

test("QidiPairing secure store clearToken drops the legacy key even without a bridge", () => {
  const storage = memoryStorage({ "qidiPhone.secret": "qdi_legacy" });
  const s = store({ getItem: storage.getItem, setItem: storage.setItem, removeItem: storage.removeItem });
  s.clearToken();
  assert.equal(storage.map.has("qidiPhone.secret"), false);
});
