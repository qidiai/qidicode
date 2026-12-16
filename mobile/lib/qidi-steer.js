/* QIDI phone interjection helpers (classic script, zero dependencies). */
(function (root) {
  "use strict";

  var QUEUED = "已排队，将在安全点处理";
  var FAILED = "纠偏发送失败";
  var UNCONFIRMED = "纠偏未确认，请检查会话状态";
  var fallbackCounter = 0;

  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function firstValue(params, camelName, snakeName) {
    var value = params[camelName];
    if (value === undefined || value === null || value === "") value = params[snakeName];
    return value;
  }

  function idValue(value) {
    if (value === undefined || value === null || value === "") return null;
    return String(value);
  }

  function textValue(value) {
    if (value === undefined || value === null) return "";
    return String(value);
  }

  function fallbackRandom() {
    var cryptoObj = root.crypto;
    if (cryptoObj && typeof cryptoObj.getRandomValues === "function") {
      try {
        var bytes = new Uint8Array(8);
        cryptoObj.getRandomValues(bytes);
        return Array.prototype.map.call(bytes, function (value) {
          return ("0" + value.toString(16)).slice(-2);
        }).join("");
      } catch (e) { /* fall through to Math.random */ }
    }
    fallbackCounter += 1;
    return Math.random().toString(36).slice(2) + fallbackCounter.toString(36);
  }

  function newId() {
    var cryptoObj = root.crypto;
    if (cryptoObj && typeof cryptoObj.randomUUID === "function") {
      try {
        var value = cryptoObj.randomUUID();
        if (value) return String(value);
      } catch (e) { /* fall back when randomUUID is unavailable or blocked */ }
    }
    return "interj-" + Date.now() + "-" + fallbackRandom();
  }

  function normalizeBroadcast(params) {
    params = isObject(params) ? params : {};
    return {
      sessionId: idValue(firstValue(params, "sessionId", "session_id")),
      text: textValue(params.text),
      interjectionId: idValue(firstValue(params, "interjectionId", "interjection_id"))
    };
  }

  root.QidiSteer = {
    newId: newId,
    normalizeBroadcast: normalizeBroadcast,
    QUEUED: QUEUED,
    FAILED: FAILED,
    UNCONFIRMED: UNCONFIRMED
  };
})(typeof window !== "undefined" ? window : this);
