"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-subagent.js"), "utf8");
const window = {};
new Function("window", source)(window);
const subagent = window.QidiSubagent;

test("QidiSubagent statusLabel only trusts completed/failed/cancelled", () => {
  assert.equal(subagent.statusLabel("completed"), "已完成");
  assert.equal(subagent.statusLabel("failed"), "失败");
  assert.equal(subagent.statusLabel("cancelled"), "已取消");
  assert.equal(subagent.statusLabel("interrupted"), "已结束");
  assert.equal(subagent.statusLabel(""), "已结束");
  assert.equal(subagent.statusLabel(undefined), "已结束");
  assert.equal(subagent.statusLabel("failed_unknown_future_state"), "已结束");
});

test("QidiSubagent formatDuration formats ms, seconds and minutes", () => {
  assert.equal(subagent.formatDuration(0), "0ms");
  assert.equal(subagent.formatDuration(900), "900ms");
  assert.equal(subagent.formatDuration(5000), "5.0s");
  assert.equal(subagent.formatDuration(59000), "59.0s");
  assert.equal(subagent.formatDuration(90000), "1m30s");
  assert.equal(subagent.formatDuration(3600000), "60m00s");
  assert.equal(subagent.formatDuration(null), "");
  assert.equal(subagent.formatDuration(undefined), "");
  assert.equal(subagent.formatDuration("nope"), "");
  assert.equal(subagent.formatDuration(-1), "");
});

test("QidiSubagent progressSummary reports turns, tools and context", () => {
  assert.equal(
    subagent.progressSummary({ turnCount: 3, toolCallCount: 12, contextUsagePct: 42 }),
    "3 轮 · 12 次工具 · 上下文 42%"
  );
  assert.equal(
    subagent.progressSummary({ turnCount: 0, toolCallCount: 0, contextUsagePct: 0 }),
    "0 轮 · 0 次工具 · 上下文 0%"
  );
  assert.equal(subagent.progressSummary({ turnCount: 2, toolCallCount: 1 }), "2 轮 · 1 次工具");
  assert.equal(subagent.progressSummary(null), "0 轮 · 0 次工具");
});

test("QidiSubagent normalizeSubagentUpdate reads snake_case spawned fields", () => {
  const info = subagent.normalizeSubagentUpdate({
    sessionUpdate: "subagent_spawned",
    subagent_id: "sub-1",
    parent_session_id: "sess-a",
    child_session_id: "sess-child",
    subagent_type: "explore",
    description: "扫描仓库",
    model: "some-model"
  });
  assert.equal(info.kind, "spawned");
  assert.equal(info.subagentId, "sub-1");
  assert.equal(info.childSessionId, "sess-child");
  assert.equal(info.parentSessionId, "sess-a");
  assert.equal(info.subagentType, "explore");
  assert.equal(info.description, "扫描仓库");
  assert.deepEqual(info.toolsUsed, []);
  assert.equal(info.durationMs, null);
  assert.equal(info.status, "");
  assert.equal(info.willWake, false);
});

test("QidiSubagent normalizeSubagentUpdate reads every progress counter", () => {
  const info = subagent.normalizeSubagentUpdate({
    sessionUpdate: "subagent_progress",
    subagent_id: "sub-1",
    parent_session_id: "sess-a",
    child_session_id: "sess-child",
    duration_ms: 5000,
    turn_count: 3,
    tool_call_count: 12,
    tokens_used: 6789,
    context_window_tokens: 200000,
    context_usage_pct: 42,
    tools_used: ["read_file", "grep"],
    error_count: 2
  });
  assert.equal(info.kind, "progress");
  assert.equal(info.durationMs, 5000);
  assert.equal(info.turnCount, 3);
  assert.equal(info.toolCallCount, 12);
  assert.equal(info.tokensUsed, 6789);
  assert.equal(info.contextWindowTokens, 200000);
  assert.equal(info.contextUsagePct, 42);
  assert.deepEqual(info.toolsUsed, ["read_file", "grep"]);
  assert.equal(info.errorCount, 2);
});

test("QidiSubagent normalizeSubagentUpdate reads the finished payload", () => {
  const info = subagent.normalizeSubagentUpdate({
    sessionUpdate: "subagent_finished",
    subagent_id: "sub-1",
    child_session_id: "sess-child",
    status: "failed",
    error: "boom",
    tool_calls: 7,
    turns: 4,
    duration_ms: 61234,
    tokens_used: 1000,
    output: "partial",
    will_wake: true
  });
  assert.equal(info.kind, "finished");
  assert.equal(info.status, "failed");
  assert.equal(info.error, "boom");
  assert.equal(info.toolCalls, 7);
  assert.equal(info.turns, 4);
  assert.equal(info.durationMs, 61234);
  assert.equal(info.tokensUsed, 1000);
  assert.equal(info.output, "partial");
  assert.equal(info.willWake, true);
});

test("QidiSubagent falls back between subagent_id and child_session_id", () => {
  const onlyChild = subagent.normalizeSubagentUpdate({
    sessionUpdate: "subagent_progress",
    child_session_id: "sess-child"
  });
  assert.equal(onlyChild.subagentId, "sess-child");
  assert.equal(onlyChild.childSessionId, "sess-child");

  const onlySubagent = subagent.normalizeSubagentUpdate({
    sessionUpdate: "subagent_progress",
    subagent_id: "sub-9"
  });
  assert.equal(onlySubagent.subagentId, "sub-9");
  assert.equal(onlySubagent.childSessionId, "sub-9");
});

test("QidiSubagent tolerates missing fields and ignores other updates", () => {
  const bare = subagent.normalizeSubagentUpdate({ sessionUpdate: "subagent_finished" });
  assert.equal(bare.kind, "finished");
  assert.equal(bare.subagentId, null);
  assert.equal(bare.childSessionId, null);
  assert.equal(bare.parentSessionId, null);
  assert.equal(bare.description, "");
  assert.equal(bare.toolsUsed.length, 0);

  assert.equal(subagent.normalizeSubagentUpdate({ sessionUpdate: "tool_call" }), null);
  assert.equal(subagent.normalizeSubagentUpdate(null), null);
  assert.equal(subagent.normalizeSubagentUpdate("subagent_spawned"), null);
});

test("QidiSubagent normalizeSubagentRecord handles camelCase list rows", () => {
  const record = subagent.normalizeSubagentRecord({
    subagentId: "sub-2",
    parentSessionId: "sess-a",
    childSessionId: "sess-child-2",
    subagentType: "general-purpose",
    description: "do work",
    durationMs: 1500,
    turnCount: 2,
    toolCallCount: 5,
    tokensUsed: 100,
    contextWindowTokens: 128000,
    contextUsagePct: 7,
    toolsUsed: ["grep"],
    errorCount: 0,
    startedAtEpochMs: 1700000000000
  });
  assert.equal(record.subagentId, "sub-2");
  assert.equal(record.childSessionId, "sess-child-2");
  assert.equal(record.durationMs, 1500);
  assert.equal(record.turnCount, 2);
  assert.equal(record.toolCallCount, 5);
  assert.equal(record.contextUsagePct, 7);
  assert.deepEqual(record.toolsUsed, ["grep"]);
  assert.equal(record.kind, undefined, "records are not tagged updates");
  assert.equal(subagent.normalizeSubagentRecord(null), null);
});

test("QidiSubagent parseCancelResponse reads a flat result payload", () => {
  assert.deepEqual(
    subagent.parseCancelResponse({
      subagentId: "sub-1",
      cancelled: true,
      outcome: { kind: "cancelled" }
    }),
    { kind: "cancelled", status: null }
  );
  assert.deepEqual(
    subagent.parseCancelResponse({
      subagentId: "sub-1",
      cancelled: false,
      outcome: { kind: "already_finished", status: "completed" }
    }),
    { kind: "already_finished", status: "completed" }
  );
  assert.deepEqual(
    subagent.parseCancelResponse({ subagentId: "sub-1", cancelled: false, outcome: { kind: "not_found" } }),
    { kind: "not_found", status: null }
  );
});

test("QidiSubagent parseCancelResponse accepts either RPC nesting depth", () => {
  const inner = { subagentId: "sub-1", cancelled: true, outcome: { kind: "cancelled" } };
  assert.deepEqual(subagent.parseCancelResponse({ id: 7, result: inner }), { kind: "cancelled", status: null });
  assert.deepEqual(
    subagent.parseCancelResponse({ id: 7, result: { result: inner } }),
    { kind: "cancelled", status: null }
  );
});

test("QidiSubagent parseCancelResponse keeps legacy cancelled:false honest", () => {
  // 老 shell 只给布尔：false 且无 outcome 时不得谎报"已停止"
  assert.deepEqual(subagent.parseCancelResponse({ subagentId: "sub-1", cancelled: false }), {
    kind: "unknown",
    status: null
  });
  assert.deepEqual(subagent.parseCancelResponse({ subagentId: "sub-1", cancelled: true }), {
    kind: "cancelled",
    status: null
  });
  assert.deepEqual(subagent.parseCancelResponse({}), { kind: "unknown", status: null });
  assert.deepEqual(subagent.parseCancelResponse(null), { kind: "unknown", status: null });
});

test("QidiSubagent parseCancelResponse maps future outcome kinds to unknown", () => {
  assert.deepEqual(
    subagent.parseCancelResponse({ outcome: { kind: "queued_for_cancel", status: "running" } }),
    { kind: "unknown", status: "running" }
  );
});
