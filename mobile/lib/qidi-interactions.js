/* QIDI phone reverse-request router (classic script, zero dependencies). */
(function (root) {
  "use strict";

  var protocol = root.QidiProtocol;

  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function firstId(value) {
    if (value === undefined || value === null || value === "") return null;
    return String(value);
  }

  function extractToolCallId(params) {
    if (!isObject(params)) return null;
    var direct = firstId(params.toolCallId);
    if (direct !== null) return direct;
    direct = firstId(params.tool_call_id);
    if (direct !== null) return direct;

    var toolCall = isObject(params.toolCall) ? params.toolCall :
      (isObject(params.tool_call) ? params.tool_call : null);
    if (!toolCall) return null;
    return firstId(toolCall.toolCallId) || firstId(toolCall.tool_call_id) || firstId(toolCall.id);
  }

  function InteractionRouter() {
    this._handlers = Object.create(null);
    this._pending = Object.create(null);
  }

  InteractionRouter.prototype.register = function (method, handler) {
    if (typeof method !== "string" || typeof handler !== "function") return this;
    this._handlers[method] = handler;
    return this;
  };

  InteractionRouter.prototype.route = function (rawMsg) {
    var normalized = protocol.normalizeReverseRequest(rawMsg);
    if (!normalized || typeof this._handlers[normalized.method] !== "function") return false;

    var toolCallId = extractToolCallId(normalized.params);
    if (toolCallId !== null && this._pending[toolCallId]) return true;

    var interaction = {
      method: normalized.method,
      params: normalized.params,
      raw: rawMsg,
      toolCallId: toolCallId,
      onResolved: null
    };
    var context = {
      method: interaction.method,
      params: interaction.params,
      raw: interaction.raw,
      toolCallId: interaction.toolCallId,
      onResolved: function (callback) {
        if (typeof callback === "function") interaction.onResolved = callback;
      }
    };

    if (toolCallId !== null) this._pending[toolCallId] = interaction;
    try {
      this._handlers[normalized.method](context);
    } catch (err) {
      if (toolCallId !== null && this._pending[toolCallId] === interaction) {
        delete this._pending[toolCallId];
      }
      throw err;
    }
    return true;
  };

  InteractionRouter.prototype.resolve = function (toolCallId) {
    if (toolCallId === undefined || toolCallId === null) return false;
    var key = String(toolCallId);
    var interaction = this._pending[key];
    if (!interaction) return false;
    delete this._pending[key];
    if (typeof interaction.onResolved === "function") interaction.onResolved();
    return true;
  };

  InteractionRouter.prototype.clear = function () {
    this._pending = Object.create(null);
  };

  root.QidiInteractions = InteractionRouter;
})(typeof window !== "undefined" ? window : this);
