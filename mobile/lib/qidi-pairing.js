/* QIDI phone 配对码兑换与安全存储封装（classic script，零依赖）。
 *
 * 规格：docs/mobile/i4a2-pairing-keystore.md（I4-A2）
 *   1.4 深链接 #u=<wsUrl>&p=<pairCode>&c=<cwd>&go=1：
 *       由 u 推导 /pair 端点，POST {code, deviceName} 换一次性设备令牌。
 *   1.5 页面 JS 优先 window.QidiSecureStore（Android Keystore 桥），
 *       无桥时回落 localStorage["qidiPhone.secret"]；成功读到安全存储后清旧明文。
 *
 * 本文件只做纯逻辑（URL 推导 / fetch 编排 / 存储策略），DOM 与连接状态留在 app.js。
 */
(function (root) {
  "use strict";

  var PAIR_PATH = "/pair";
  var LEGACY_KEY = "qidiPhone.secret";

  function textValue(value) {
    if (value === undefined || value === null) return "";
    return String(value);
  }

  /* ws://host:port/ws → http://host:port/pair
   * wss://… → https://…；去掉结尾 /ws；保留中间路径（如 /agent/ws → /agent/pair）。
   * 非 ws/wss 或空值返回 null（调用方据此报错，绝不猜端点）。 */
  function pairUrlFromWs(wsUrl) {
    var raw = textValue(wsUrl).trim();
    if (raw === "") return null;
    var scheme = null;
    if (/^wss:\/\//i.test(raw)) scheme = "https://";
    else if (/^ws:\/\//i.test(raw)) scheme = "http://";
    if (!scheme) return null;

    var rest = raw.slice(raw.indexOf("://") + 3);
    var cut = rest.search(/[?#]/);
    if (cut >= 0) rest = rest.slice(0, cut);   // 查询串/锚点不参与推导
    if (rest === "") return null;

    rest = rest.replace(/\/+$/, "");           // ws://h:p/ → ws://h:p
    rest = rest.replace(/\/ws$/i, "");         // /ws 是 ACP 连接端点，配对端点在同源根
    return scheme + rest + PAIR_PATH;
  }

  /* 服务端 401 一律不区分未知/过期/已用（防探测），文案也保持一致。 */
  function pairErrorMessage(status, body) {
    var code = body && typeof body === "object" ? textValue(body.error || body.code) : "";
    if (status === 401 || code === "invalid_or_expired_code") {
      return "配对码无效或已过期，请在电脑上重新生成二维码（qidi agent pairing create）。";
    }
    if (status === 400 || code === "invalid_request") {
      return "配对链接已损坏（invalid_request），请在电脑上重新生成二维码。";
    }
    if (status === 429 || code === "rate_limited") {
      return "配对尝试过于频繁，请等一分钟后再扫。";
    }
    if (status === 500 || code === "pairing_failed") {
      return "电脑端配对失败，请重试一次。";
    }
    if (status > 0) return "配对失败（HTTP " + status + "），请确认电脑端已更新并重试。";
    return "配对失败，请重试。";
  }

  function readJson(res) {
    if (!res) return Promise.resolve(null);
    if (typeof res.json === "function") {
      try {
        return Promise.resolve(res.json()).then(function (data) {
          return data === undefined ? null : data;
        }, function () { return null; });
      } catch (e) {
        return Promise.resolve(null);
      }
    }
    return Promise.resolve(null);
  }

  /* POST /pair 兑换令牌。
   * opts: { request, url, code, deviceName }
   * 返回永不 reject 的 Promise：
   *   成功 { ok:true, token, deviceId }
   *   失败 { ok:false, status, code, message }
   */
  function exchangePairCode(opts) {
    var o = opts || {};
    var request = o.request;
    var url = textValue(o.url).trim();
    var code = textValue(o.code).trim();

    if (typeof request !== "function") {
      return Promise.resolve({
        ok: false,
        status: 0,
        code: "no_fetch",
        message: "当前环境不支持网络请求，无法兑换配对码。"
      });
    }
    if (url === "" || code === "") {
      return Promise.resolve({
        ok: false,
        status: 0,
        code: "invalid_request",
        message: pairErrorMessage(400, { error: "invalid_request" })
      });
    }

    var init = {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ code: code, deviceName: textValue(o.deviceName) })
    };

    var sent;
    try {
      sent = request(url, init);
    } catch (e) {
      return Promise.resolve({
        ok: false,
        status: 0,
        code: "network",
        message: "连不上电脑端服务，请确认手机与电脑在同一网络、服务正在运行。"
      });
    }

    return Promise.resolve(sent).then(function (res) {
      var status = res && typeof res.status === "number" ? res.status : 0;
      var okFlag = res && (res.ok === true || status === 200);
      return readJson(res).then(function (body) {
        var token = body && typeof body === "object" ? textValue(body.token) : "";
        if (okFlag && token !== "") {
          return {
            ok: true,
            status: status,
            token: token,
            deviceId: textValue(body.deviceId || body.device_id)
          };
        }
        // 2xx 但缺 token 也按失败处理：绝不拿空令牌去建连
        if (okFlag) {
          return {
            ok: false,
            status: status,
            code: "invalid_response",
            message: "电脑端配对响应缺少令牌，请在电脑上重新生成二维码后重试。"
          };
        }
        return {
          ok: false,
          status: status,
          code: body && typeof body === "object" ? textValue(body.error || body.code) : "",
          message: pairErrorMessage(status, body)
        };
      });
    }, function () {
      return {
        ok: false,
        status: 0,
        code: "network",
        message: "连不上电脑端服务，请确认手机与电脑在同一网络、服务正在运行。"
      };
    });
  }

  /* 安全存储封装。
   * env: { bridge, getItem, setItem, removeItem, legacyKey }
   *   bridge 可以是对象，也可以是返回桥对象的函数（延迟取，桥后注入也能用）。
   * 策略：
   *   - 读：桥有值 → 用它并清旧 localStorage 明文；桥没值/抛错 → 回落 localStorage。
   *   - 写：桥成功 → 清 localStorage 明文；桥失败 → 回落 localStorage（不丢令牌）。
   *   - 清：桥 + localStorage 一起清。
   */
  function createSecureStore(env) {
    env = env || {};
    var legacyKey = textValue(env.legacyKey) || LEGACY_KEY;
    var read = typeof env.getItem === "function" ? env.getItem : defaultGetItem;
    var write = typeof env.setItem === "function" ? env.setItem : defaultSetItem;
    var remove = typeof env.removeItem === "function" ? env.removeItem : defaultRemoveItem;

    function bridge() {
      var b = env.bridge;
      if (typeof b === "function") {
        try { b = b(); } catch (e) { b = null; }
      }
      if (!b || typeof b !== "object") return null;
      return typeof b.getToken === "function" ? b : null;
    }

    function hasBridge() {
      return bridge() !== null;
    }

    function getToken() {
      var b = bridge();
      if (b) {
        var fromBridge = null;
        try { fromBridge = b.getToken(); } catch (e) { fromBridge = null; }
        if (typeof fromBridge === "string" && fromBridge !== "") {
          remove(legacyKey);            // 迁移完成：清掉旧明文令牌
          return fromBridge;
        }
      }
      var legacy = read(legacyKey);
      return typeof legacy === "string" && legacy !== "" ? legacy : null;
    }

    function saveToken(token) {
      if (typeof token !== "string" || token === "") return false;
      var b = bridge();
      if (b && typeof b.saveToken === "function") {
        var saved = false;
        try { saved = b.saveToken(token) !== false; } catch (e) { saved = false; }
        if (saved) {
          remove(legacyKey);
          return true;
        }
      }
      write(legacyKey, token);
      return false;
    }

    function clearToken() {
      var b = bridge();
      if (b && typeof b.clearToken === "function") {
        try { b.clearToken(); } catch (e) { /* 桥异常不该拖垮页面 */ }
      }
      remove(legacyKey);
    }

    return {
      hasBridge: hasBridge,
      getToken: getToken,
      saveToken: saveToken,
      clearToken: clearToken
    };
  }

  function defaultGetItem(key) {
    try { return root.localStorage.getItem(key); } catch (e) { return null; }
  }
  function defaultSetItem(key, value) {
    try { root.localStorage.setItem(key, value); } catch (e) { /* 隐私模式 */ }
  }
  function defaultRemoveItem(key) {
    try { root.localStorage.removeItem(key); } catch (e) { /* ignore */ }
  }

  root.QidiPairing = {
    PAIR_PATH: PAIR_PATH,
    LEGACY_KEY: LEGACY_KEY,
    pairUrlFromWs: pairUrlFromWs,
    pairErrorMessage: pairErrorMessage,
    exchangePairCode: exchangePairCode,
    createSecureStore: createSecureStore
  };
})(typeof window !== "undefined" ? window : this);
