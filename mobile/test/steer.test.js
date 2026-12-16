"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-steer.js"), "utf8");

function loadSteer(window) {
  new Function("window", source)(window);
  return window.QidiSteer;
}

test("QidiSteer newId prefers crypto.randomUUID and stays unique", () => {
  let sequence = 0;
  const steer = loadSteer({
    crypto: {
      randomUUID() {
        sequence += 1;
        return "00000000-0000-4000-8000-" + String(sequence).padStart(12, "0");
      }
    }
  });

  const first = steer.newId();
  const second = steer.newId();
  assert.match(first, /^00000000-0000-4000-8000-\d{12}$/);
  assert.match(second, /^00000000-0000-4000-8000-\d{12}$/);
  assert.notEqual(first, second);
});

test("QidiSteer newId falls back to a unique interj timestamp random format", () => {
  const steer = loadSteer({});
  const ids = Array.from({ length: 20 }, () => steer.newId());
  assert.equal(new Set(ids).size, ids.length);
  ids.forEach((id) => assert.match(id, /^interj-\d+-[a-z0-9]+$/i));
});

test("QidiSteer newId falls back when randomUUID throws", () => {
  const steer = loadSteer({
    crypto: {
      randomUUID() { throw new Error("blocked"); }
    }
  });
  assert.match(steer.newId(), /^interj-\d+-[a-z0-9]+$/i);
});

test("QidiSteer normalizeBroadcast accepts camelCase fields", () => {
  const steer = loadSteer({});
  assert.deepEqual(steer.normalizeBroadcast({
    sessionId: "sess-1",
    text: "keep the current turn",
    interjectionId: "interj-1"
  }), {
    sessionId: "sess-1",
    text: "keep the current turn",
    interjectionId: "interj-1"
  });
});

test("QidiSteer normalizeBroadcast accepts snake_case fields", () => {
  const steer = loadSteer({});
  assert.deepEqual(steer.normalizeBroadcast({
    session_id: "sess-2",
    text: "use the smaller patch",
    interjection_id: "interj-2"
  }), {
    sessionId: "sess-2",
    text: "use the smaller patch",
    interjectionId: "interj-2"
  });
});

test("QidiSteer normalizeBroadcast tolerates missing fields", () => {
  const steer = loadSteer({});
  assert.deepEqual(steer.normalizeBroadcast(null), {
    sessionId: null,
    text: "",
    interjectionId: null
  });
  assert.deepEqual(steer.normalizeBroadcast({ text: 42 }), {
    sessionId: null,
    text: "42",
    interjectionId: null
  });
});

test("QidiSteer exposes the specified status constants", () => {
  const steer = loadSteer({});
  assert.equal(steer.QUEUED, "已排队，将在安全点处理");
  assert.equal(steer.FAILED, "纠偏发送失败");
  assert.equal(steer.UNCONFIRMED, "纠偏未确认，请检查会话状态");
});
