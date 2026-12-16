/* QIDI phone protocol helpers (classic script, zero dependencies). */
(function (root) {
  "use strict";

  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function paramsOf(value) {
    return isObject(value) ? value : {};
  }

  function normalizeDirect(method, params) {
    if (method === "session/update") {
      return { kind: "acp", method: method, params: params };
    }
    if (/^x\.ai\//.test(method) || /^_x\.ai\//.test(method)) {
      return { kind: "ext", method: method, params: params };
    }
    return { kind: "acp", method: method, params: params };
  }

  function normalizeNotification(msg) {
    if (!isObject(msg) || typeof msg.method !== "string") return null;
    var method = msg.method;
    var params = paramsOf(msg.params);

    // Gateway wrappers carry the real method/params one level down.  Only
    // unwrap when that inner method is present; malformed wrappers remain
    // inspectable as ext notifications instead of throwing.
    if (method === "_x.ai/session_notification" || /^_x\.ai\//.test(method)) {
      if (typeof params.method === "string") {
        return normalizeDirect(params.method, paramsOf(params.params));
      }
    }
    return normalizeDirect(method, params);
  }

  function normalizeReverseRequest(msg) {
    return normalizeNotification(msg);
  }

  function classifyMessage(msg) {
    if (!isObject(msg)) return "unknown";
    var hasMethod = typeof msg.method === "string";
    var hasId = msg.id !== undefined && msg.id !== null;
    if (hasMethod) return hasId ? "request" : "notification";
    if (hasId && (Object.prototype.hasOwnProperty.call(msg, "result") ||
                  Object.prototype.hasOwnProperty.call(msg, "error"))) {
      return "response";
    }
    return "unknown";
  }

  function extractEventMeta(params) {
    var meta = isObject(params) && isObject(params._meta) ? params._meta : {};
    return {
      eventId: meta.eventId == null ? null : meta.eventId,
      isReplay: meta.isReplay === true
    };
  }

  function eventSeq(eventId) {
    if (typeof eventId !== "string") return null;
    var match = /-(\d+)$/.exec(eventId);
    if (!match) return null;
    var seq = Number(match[1]);
    return Number.isSafeInteger(seq) ? seq : null;
  }

  function ReplayDedup(options) {
    var maxEventIds = 4096;
    if (typeof options === "number") maxEventIds = options;
    else if (isObject(options)) {
      if (options.maxEventIds != null) maxEventIds = options.maxEventIds;
      else if (options.maxNonNumericEventIds != null) maxEventIds = options.maxNonNumericEventIds;
    }
    var parsedMax = Math.floor(Number(maxEventIds));
    this._maxEventIds = Number.isFinite(parsedMax) && parsedMax >= 0 ? parsedMax : 4096;
    this.reset();
  }

  ReplayDedup.prototype.accept = function (eventId, isReplay) {
    var rebuild = isReplay === true;
    if (eventId === undefined || eventId === null || eventId === "") {
      return { accept: true, rebuild: rebuild, reason: "no-event-id" };
    }

    var key = String(eventId);
    var seq = eventSeq(key);
    if (seq !== null) {
      // Numeric ids are fully described by the per-session highwater. Keeping
      // every id here would grow without bound during a long streaming turn.
      var split = key.lastIndexOf("-");
      var sessionKey = key.slice(0, split);
      var highwater = this._highwater[sessionKey];
      if (highwater !== undefined && seq <= highwater) {
        return { accept: false, rebuild: false, reason: "stale" };
      }
      this._highwater[sessionKey] = seq;
      return { accept: true, rebuild: rebuild, reason: rebuild ? "replay" : "accepted" };
    }

    if (this._nonNumericSeen[key]) {
      return { accept: false, rebuild: false, reason: "duplicate" };
    }
    if (this._maxEventIds > 0) {
      this._nonNumericSeen[key] = true;
      this._nonNumericOrder.push(key);
      if (this._nonNumericOrder.length > this._maxEventIds) {
        var oldest = this._nonNumericOrder.shift();
        delete this._nonNumericSeen[oldest];
      }
    }
    return { accept: true, rebuild: rebuild, reason: rebuild ? "replay" : "accepted" };
  };

  ReplayDedup.prototype.reset = function () {
    this._highwater = Object.create(null);
    this._nonNumericSeen = Object.create(null);
    this._nonNumericOrder = [];
  };

  function CursorStore(options) {
    options = options || {};
    this._backend = options.backend || {
      getItem: function (key) {
        try { return root.localStorage.getItem(key); } catch (e) { return null; }
      },
      setItem: function (key, value) {
        try { root.localStorage.setItem(key, value); } catch (e) { /* privacy mode / quota */ }
      },
      removeItem: function (key) {
        try { root.localStorage.removeItem(key); } catch (e) { /* privacy mode / quota */ }
      }
    };
    this._scheduler = options.scheduler || {
      set: function (fn, ms) { return setTimeout(fn, ms); },
      clear: function (timer) { clearTimeout(timer); }
    };
    this._prefix = options.prefix || "qidiPhone.cursor.";
    var throttleMs = options.throttleMs == null ? 500 : Number(options.throttleMs);
    this._throttleMs = Number.isFinite(throttleMs) && throttleMs >= 0 ? throttleMs : 500;
    this._cache = Object.create(null);
    this._dirty = Object.create(null);
    this._timer = null;
  }

  CursorStore.prototype._key = function (sessionId) {
    return this._prefix + String(sessionId);
  };

  CursorStore.prototype.get = function (sessionId) {
    if (sessionId === undefined || sessionId === null || sessionId === "") return null;
    var key = this._key(sessionId);
    if (Object.prototype.hasOwnProperty.call(this._cache, key)) return this._cache[key];
    var value = null;
    try { value = this._backend.getItem(key); } catch (e) { value = null; }
    if (value === undefined) value = null;
    this._cache[key] = value;
    return value;
  };

  CursorStore.prototype._schedule = function () {
    if (this._timer !== null) return;
    var self = this;
    this._timer = this._scheduler.set(function () {
      self._timer = null;
      self.flush();
    }, this._throttleMs);
  };

  CursorStore.prototype.set = function (sessionId, eventId) {
    if (sessionId === undefined || sessionId === null || sessionId === "") return;
    var key = this._key(sessionId);
    var value = String(eventId);
    this._cache[key] = value;
    this._dirty[key] = true;
    this._schedule();
  };

  CursorStore.prototype.flush = function () {
    if (this._timer !== null) {
      this._scheduler.clear(this._timer);
      this._timer = null;
    }
    var self = this;
    Object.keys(this._dirty).forEach(function (key) {
      try { self._backend.setItem(key, self._cache[key]); } catch (e) { /* silent degradation */ }
      delete self._dirty[key];
    });
  };

  CursorStore.prototype.delete = function (sessionId) {
    if (sessionId === undefined || sessionId === null || sessionId === "") return;
    var key = this._key(sessionId);
    delete this._cache[key];
    delete this._dirty[key];
    try { this._backend.removeItem(key); } catch (e) { /* silent degradation */ }
    if (Object.keys(this._dirty).length === 0 && this._timer !== null) {
      this._scheduler.clear(this._timer);
      this._timer = null;
    }
  };

  root.QidiProtocol = {
    classifyMessage: classifyMessage,
    normalizeNotification: normalizeNotification,
    normalizeReverseRequest: normalizeReverseRequest,
    extractEventMeta: extractEventMeta,
    eventSeq: eventSeq,
    ReplayDedup: ReplayDedup,
    CursorStore: CursorStore
  };
})(typeof window !== "undefined" ? window : this);
