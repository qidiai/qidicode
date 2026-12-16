/* QIDI phone subagent notification helpers (classic script, zero dependencies).
 *
 * 依据 cf-shell `SessionUpdate`（`#[serde(rename_all="snake_case", tag="sessionUpdate")]`
 * 只重命名 tag，不重命名字段 ⇒ 三个 subagent_* 变体的字段一律 **snake_case**）：
 *   subagent_spawned  : subagent_id / parent_session_id / child_session_id /
 *                       subagent_type / description / …
 *   subagent_progress : subagent_id / parent_session_id / child_session_id / duration_ms /
 *                       turn_count / tool_call_count / tokens_used / context_window_tokens /
 *                       context_usage_pct / tools_used / error_count
 *   subagent_finished : subagent_id / child_session_id / status / error / tool_calls /
 *                       turns / duration_ms / tokens_used / output / will_wake
 *
 * `x.ai/subagent/cancel` 的响应在扩展包装层（`result` 或 `result.result`），
 * 形状 `{ subagentId, cancelled, outcome?: { kind, status? } }`，
 * `kind ∈ cancelled | already_finished | not_found | unknown`。
 * 老 shell 只给 `cancelled` 布尔：true → cancelled，false 且无 outcome → unknown。
 */
(function (root) {
  "use strict";

  var KIND_BY_TAG = {
    subagent_spawned: "spawned",
    subagent_progress: "progress",
    subagent_finished: "finished"
  };

  var KNOWN_CANCEL_KINDS = {
    cancelled: true,
    already_finished: true,
    not_found: true
  };

  /* --------------------------- 小工具 --------------------------- */
  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function firstField(item, snakeName, camelName) {
    var value = item[snakeName];
    if (value === undefined || value === null) value = item[camelName];
    return value;
  }

  function idOrNull(value) {
    if (value === undefined || value === null || value === "") return null;
    return String(value);
  }

  function textValue(value) {
    if (value === undefined || value === null) return "";
    return typeof value === "string" ? value : String(value);
  }

  function numberOrNull(value) {
    if (typeof value === "number") return isFinite(value) ? value : null;
    if (typeof value === "string" && value.trim() !== "") {
      var parsed = Number(value);
      return isFinite(parsed) ? parsed : null;
    }
    return null;
  }

  function intOrNull(value) {
    var n = numberOrNull(value);
    return n === null ? null : Math.round(n);
  }

  function stringList(value) {
    if (!Array.isArray(value)) return [];
    var list = [];
    for (var i = 0; i < value.length; i += 1) {
      var item = value[i];
      if (item === undefined || item === null || item === "") continue;
      list.push(String(item));
    }
    return list;
  }

  /* --------------------------- 通知规整 --------------------------- */
  // 裸记录（list_running 的 subagents[] 元素，snake_case 或 camelCase）→ 规整对象。
  function normalizeSubagentRecord(raw) {
    if (!isObject(raw)) return null;
    var subagentId = idOrNull(firstField(raw, "subagent_id", "subagentId"));
    var childSessionId = idOrNull(firstField(raw, "child_session_id", "childSessionId"));
    // subagent_id 与 child_session_id 实测相同；缺一个时互为兜底
    if (subagentId === null) subagentId = childSessionId;
    if (childSessionId === null) childSessionId = subagentId;
    return {
      subagentId: subagentId,
      childSessionId: childSessionId,
      parentSessionId: idOrNull(firstField(raw, "parent_session_id", "parentSessionId")),
      subagentType: textValue(firstField(raw, "subagent_type", "subagentType")),
      description: textValue(firstField(raw, "description", "description")),
      durationMs: intOrNull(firstField(raw, "duration_ms", "durationMs")),
      turnCount: intOrNull(firstField(raw, "turn_count", "turnCount")),
      toolCallCount: intOrNull(firstField(raw, "tool_call_count", "toolCallCount")),
      tokensUsed: intOrNull(firstField(raw, "tokens_used", "tokensUsed")),
      contextWindowTokens: intOrNull(firstField(raw, "context_window_tokens", "contextWindowTokens")),
      contextUsagePct: intOrNull(firstField(raw, "context_usage_pct", "contextUsagePct")),
      toolsUsed: stringList(firstField(raw, "tools_used", "toolsUsed")),
      errorCount: intOrNull(firstField(raw, "error_count", "errorCount")),
      status: textValue(firstField(raw, "status", "status")),
      error: textValue(firstField(raw, "error", "error")),
      toolCalls: intOrNull(firstField(raw, "tool_calls", "toolCalls")),
      turns: intOrNull(firstField(raw, "turns", "turns")),
      output: textValue(firstField(raw, "output", "output")),
      willWake: raw.will_wake === true || raw.willWake === true
    };
  }

  // 通知 update → 规整对象（带 kind）；不是 subagent_* 返回 null。
  function normalizeSubagentUpdate(update) {
    if (!isObject(update)) return null;
    var tag = typeof update.sessionUpdate === "string" ? update.sessionUpdate
      : (typeof update.session_update === "string" ? update.session_update : "");
    var kind = KIND_BY_TAG[tag];
    if (!kind) return null;
    var record = normalizeSubagentRecord(update);
    if (!record) return null;
    record.kind = kind;
    return record;
  }

  /* --------------------------- 文案 --------------------------- */
  // 只有 completed / failed / cancelled 是已知终态；其余一律中性「已结束」，不伪装失败。
  function statusLabel(status) {
    if (status === "completed") return "已完成";
    if (status === "failed") return "失败";
    if (status === "cancelled") return "已取消";
    return "已结束";
  }

  function formatDuration(ms) {
    var n = numberOrNull(ms);
    if (n === null || n < 0) return "";
    if (n < 1000) return Math.round(n) + "ms";
    if (n < 60000) return (n / 1000).toFixed(1) + "s";
    var totalSeconds = Math.round(n / 1000);
    var minutes = Math.floor(totalSeconds / 60);
    var seconds = totalSeconds % 60;
    return minutes + "m" + (seconds < 10 ? "0" + seconds : String(seconds)) + "s";
  }

  // progress → "3 轮 · 12 次工具 · 上下文 42%"
  function progressSummary(progress) {
    var p = isObject(progress) ? progress : {};
    var turns = p.turnCount === undefined || p.turnCount === null ? 0 : p.turnCount;
    var tools = p.toolCallCount === undefined || p.toolCallCount === null ? 0 : p.toolCallCount;
    var parts = [turns + " 轮", tools + " 次工具"];
    if (p.contextUsagePct !== undefined && p.contextUsagePct !== null) {
      parts.push("上下文 " + p.contextUsagePct + "%");
    }
    return parts.join(" · ");
  }

  /* ----------------------- 取消响应解析 ----------------------- */
  // 兼容三种取法：{ result: … } / { result: { result: … } } / 裸对象。
  function cancelPayload(msg) {
    if (!isObject(msg)) return null;
    if (isObject(msg.result)) {
      if (isObject(msg.result.result)) return msg.result.result;
      return msg.result;
    }
    return msg;
  }

  function parseCancelResponse(msg) {
    var payload = cancelPayload(msg);
    var outcome = payload && isObject(payload.outcome) ? payload.outcome : null;
    var kind = "unknown";
    var status = null;
    if (outcome && typeof outcome.kind === "string") {
      kind = KNOWN_CANCEL_KINDS[outcome.kind] === true ? outcome.kind : "unknown";
      if (typeof outcome.status === "string" && outcome.status) status = outcome.status;
    } else if (payload && payload.cancelled === true) {
      // 老 shell：只有布尔。false 且无 outcome 时保持 unknown（不谎报已停止）。
      kind = "cancelled";
    }
    return { kind: kind, status: status };
  }

  root.QidiSubagent = {
    normalizeSubagentUpdate: normalizeSubagentUpdate,
    normalizeSubagentRecord: normalizeSubagentRecord,
    statusLabel: statusLabel,
    formatDuration: formatDuration,
    progressSummary: progressSummary,
    parseCancelResponse: parseCancelResponse
  };
})(typeof window !== "undefined" ? window : this);
