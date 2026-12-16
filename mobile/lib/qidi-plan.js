/* QIDI phone Plan Mode helpers (classic script, zero dependencies). */
(function (root) {
  "use strict";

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

  function normalizeRequest(params) {
    params = isObject(params) ? params : {};
    return {
      sessionId: idValue(firstValue(params, "sessionId", "session_id")),
      toolCallId: idValue(firstValue(params, "toolCallId", "tool_call_id")),
      planContent: textValue(firstValue(params, "planContent", "plan_content"))
    };
  }

  function response(outcome, feedback) {
    if (outcome !== "approved" && outcome !== "cancelled" && outcome !== "abandoned") {
      throw new Error("Unsupported plan outcome: " + String(outcome));
    }
    var result = { outcome: outcome };
    if (outcome === "cancelled" && typeof feedback === "string" && feedback.trim() !== "") {
      result.feedback = feedback;
    }
    return result;
  }

  function modeLabel(modeId) {
    return modeId === "plan" ? "Plan" : "Agent";
  }

  function nextMode(currentModeId) {
    return currentModeId === "plan" ? "default" : "plan";
  }

  root.QidiPlan = {
    normalizeRequest: normalizeRequest,
    response: response,
    modeLabel: modeLabel,
    nextMode: nextMode
  };
})(typeof window !== "undefined" ? window : this);
