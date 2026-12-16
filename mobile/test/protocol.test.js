"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-protocol.js"), "utf8");
const window = {};
new Function("window", source)(window);
const protocol = window.QidiProtocol;

test("classifyMessage distinguishes requests, notifications, responses, and unknown frames", () => {
  assert.equal(protocol.classifyMessage({ jsonrpc: "2.0", id: 0, method: "session/request_permission" }), "request");
  assert.equal(protocol.classifyMessage({ jsonrpc: "2.0", method: "session/update", params: {} }), "notification");
  assert.equal(protocol.classifyMessage({ jsonrpc: "2.0", id: 1, result: {} }), "response");
  assert.equal(protocol.classifyMessage({ jsonrpc: "2.0", id: 2, error: { code: -1 } }), "response");
  assert.equal(protocol.classifyMessage({ jsonrpc: "2.0", id: 3 }), "unknown");
  assert.equal(protocol.classifyMessage(null), "unknown");
});

test("normalizeNotification handles ACP, direct ext, and wrapped ext messages", () => {
  const acpParams = { sessionId: "s1", update: { sessionUpdate: "agent_message_chunk" } };
  assert.deepEqual(
    protocol.normalizeNotification({ method: "session/update", params: acpParams }),
    { kind: "acp", method: "session/update", params: acpParams }
  );

  const directParams = { sessionId: "s1", update: { sessionUpdate: "turn_completed" } };
  assert.deepEqual(
    protocol.normalizeNotification({ method: "x.ai/session/update", params: directParams }),
    { kind: "ext", method: "x.ai/session/update", params: directParams }
  );

  const interjectionParams = { sessionId: "s1", text: "continue" };
  assert.deepEqual(
    protocol.normalizeNotification({ method: "x.ai/session/interjection", params: interjectionParams }),
    { kind: "ext", method: "x.ai/session/interjection", params: interjectionParams }
  );

  const wrappedParams = { sessionId: "s1", update: { sessionUpdate: "interaction_resolved", tool_call_id: "tc1" } };
  assert.deepEqual(
    protocol.normalizeNotification({
      method: "_x.ai/session_notification",
      params: { method: "x.ai/session/update", params: wrappedParams }
    }),
    { kind: "ext", method: "x.ai/session/update", params: wrappedParams }
  );

  const customParams = { value: 42 };
  assert.deepEqual(
    protocol.normalizeNotification({
      method: "_x.ai/custom/event",
      params: { method: "x.ai/custom/event", params: customParams }
    }),
    { kind: "ext", method: "x.ai/custom/event", params: customParams }
  );
});

test("normalizeReverseRequest uses the same wrapped-extension rules", () => {
  const params = { sessionId: "s1", toolCallId: "tc1", questions: [] };
  assert.deepEqual(
    protocol.normalizeReverseRequest({
      jsonrpc: "2.0",
      id: 9,
      method: "_x.ai/ask_user_question",
      params: { method: "x.ai/ask_user_question", params }
    }),
    { kind: "ext", method: "x.ai/ask_user_question", params }
  );
});

test("extractEventMeta reads eventId/isReplay and tolerates missing metadata", () => {
  assert.deepEqual(
    protocol.extractEventMeta({ _meta: { eventId: "s1-17", isReplay: true } }),
    { eventId: "s1-17", isReplay: true }
  );
  assert.deepEqual(protocol.extractEventMeta({ _meta: { eventId: "s1-18" } }), {
    eventId: "s1-18",
    isReplay: false
  });
  assert.deepEqual(protocol.extractEventMeta({}), { eventId: null, isReplay: false });
});

test("eventSeq parses only a numeric suffix after the final hyphen", () => {
  assert.equal(protocol.eventSeq("session-with-hyphens-123"), 123);
  assert.equal(protocol.eventSeq("s1-0"), 0);
  assert.equal(protocol.eventSeq("s1-nope"), null);
  assert.equal(protocol.eventSeq("123"), null);
  assert.equal(protocol.eventSeq(null), null);
});

test("ReplayDedup accepts missing ids, rejects duplicates, and rejects same-session old events", () => {
  const dedup = new protocol.ReplayDedup();
  assert.deepEqual(dedup.accept(null, false), { accept: true, rebuild: false, reason: "no-event-id" });
  assert.equal(dedup.accept("s1-10", false).accept, true);
  assert.deepEqual(dedup.accept("s1-10", false), { accept: false, rebuild: false, reason: "stale" });
  const stale = dedup.accept("s1-9", false);
  assert.equal(stale.accept, false);
  assert.equal(stale.rebuild, false);
  assert.equal(dedup.accept("s1-11", false).accept, true);
});

test("ReplayDedup permits legal cross-session global-counter gaps without gap detection", () => {
  const dedup = new protocol.ReplayDedup();
  assert.equal(dedup.accept("session-a-1", false).accept, true);
  assert.equal(dedup.accept("session-b-9000", false).accept, true);
  // 2 is not 9001, but it is the next event for session-a and must be accepted.
  assert.equal(dedup.accept("session-a-2", false).accept, true);
  assert.equal(dedup.accept("session-b-9001", false).accept, true);
});

test("ReplayDedup reports rebuild for replay and reset clears all state", () => {
  const dedup = new protocol.ReplayDedup();
  assert.deepEqual(dedup.accept("s1-4", true), { accept: true, rebuild: true, reason: "replay" });
  assert.deepEqual(dedup.accept("s1-4", true), { accept: false, rebuild: false, reason: "stale" });
  dedup.reset();
  assert.equal(dedup.accept("s1-1", false).accept, true);
  assert.deepEqual(dedup.accept(undefined, true), { accept: true, rebuild: true, reason: "no-event-id" });
});

test("ReplayDedup keeps long numeric sequences bounded to per-session highwater", () => {
  const dedup = new protocol.ReplayDedup({ maxEventIds: 2 });
  for (let i = 0; i < 10000; i += 1) {
    assert.equal(dedup.accept("s1-" + i, false).accept, true);
  }
  assert.equal(dedup._highwater.s1, 9999);
  assert.equal(Object.keys(dedup._nonNumericSeen).length, 0);
  assert.equal(dedup.accept("s1-9999", false).accept, false);
  assert.equal(dedup.accept("s1-10000", false).accept, true);
});

test("ReplayDedup bounds non-numeric ids and evicts in FIFO order", () => {
  const dedup = new protocol.ReplayDedup({ maxEventIds: 2 });
  assert.equal(dedup.accept("legacy:a", false).accept, true);
  assert.equal(dedup.accept("legacy:b", false).accept, true);
  assert.equal(dedup.accept("legacy:c", false).accept, true);
  assert.equal(dedup.accept("legacy:b", false).accept, false);
  assert.equal(dedup.accept("legacy:c", false).accept, false);
  assert.equal(dedup.accept("legacy:a", false).accept, true);
  assert.equal(dedup._nonNumericOrder.length, 2);
});

test("ReplayDedup defaults the non-numeric id bound to 4096", () => {
  const dedup = new protocol.ReplayDedup();
  for (let i = 0; i < 4096; i += 1) {
    assert.equal(dedup.accept("legacy:" + i, false).accept, true);
  }
  assert.equal(dedup.accept("legacy:4096", false).accept, true);
  assert.equal(Object.keys(dedup._nonNumericSeen).length, 4096);
  assert.equal(dedup.accept("legacy:0", false).accept, true);
  assert.equal(dedup.accept("legacy:1", false).accept, true);
});

function fakeCursorBackend(initial) {
  const values = new Map(Object.entries(initial || {}));
  const reads = [];
  const writes = [];
  const removes = [];
  return {
    values,
    reads,
    writes,
    removes,
    getItem(key) { reads.push(key); return values.has(key) ? values.get(key) : null; },
    setItem(key, value) { writes.push([key, value]); values.set(key, value); },
    removeItem(key) { removes.push(key); values.delete(key); }
  };
}

function fakeCursorScheduler() {
  let nextId = 1;
  const tasks = new Map();
  return {
    tasks,
    set(fn, ms) {
      const id = nextId++;
      tasks.set(id, { fn, ms });
      return id;
    },
    clear(id) { tasks.delete(id); },
    runAll() {
      const pending = Array.from(tasks.values());
      tasks.clear();
      pending.forEach((task) => task.fn());
    }
  };
}

test("CursorStore reads through an injected backend and caches the value", () => {
  const backend = fakeCursorBackend({ "qidiPhone.cursor.s1": "s1-7" });
  const store = new protocol.CursorStore({ backend, scheduler: fakeCursorScheduler() });
  assert.equal(store.get("s1"), "s1-7");
  assert.equal(store.get("s1"), "s1-7");
  assert.deepEqual(backend.reads, ["qidiPhone.cursor.s1"]);
  assert.equal(store.get("missing"), null);
});

test("CursorStore updates memory immediately and throttles writes to the latest value", () => {
  const backend = fakeCursorBackend();
  const scheduler = fakeCursorScheduler();
  const store = new protocol.CursorStore({ backend, scheduler });
  store.set("s1", "s1-1");
  store.set("s1", "s1-2");
  assert.equal(store.get("s1"), "s1-2");
  assert.deepEqual(backend.writes, []);
  assert.equal(scheduler.tasks.size, 1);
  assert.equal(Array.from(scheduler.tasks.values())[0].ms, 500);
  scheduler.runAll();
  assert.deepEqual(backend.writes, [["qidiPhone.cursor.s1", "s1-2"]]);
  assert.equal(scheduler.tasks.size, 0);
});

test("CursorStore.flush writes pending values and cancels the scheduled timer", () => {
  const backend = fakeCursorBackend();
  const scheduler = fakeCursorScheduler();
  const store = new protocol.CursorStore({ backend, scheduler });
  store.set("s1", "s1-3");
  store.flush();
  assert.deepEqual(backend.writes, [["qidiPhone.cursor.s1", "s1-3"]]);
  assert.equal(scheduler.tasks.size, 0);
  store.flush();
  assert.equal(backend.writes.length, 1);
});

test("CursorStore.delete removes memory and backend state and cancels pending writes", () => {
  const backend = fakeCursorBackend({ "qidiPhone.cursor.s1": "s1-1" });
  const scheduler = fakeCursorScheduler();
  const store = new protocol.CursorStore({ backend, scheduler });
  store.set("s1", "s1-2");
  store.delete("s1");
  assert.deepEqual(backend.removes, ["qidiPhone.cursor.s1"]);
  assert.equal(store.get("s1"), null);
  assert.equal(scheduler.tasks.size, 0);
  scheduler.runAll();
  assert.deepEqual(backend.writes, []);
});
