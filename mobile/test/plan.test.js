"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-plan.js"), "utf8");
const window = {};
new Function("window", source)(window);
const plan = window.QidiPlan;

test("QidiPlan normalizeRequest accepts camelCase fields", () => {
  assert.deepEqual(plan.normalizeRequest({
    sessionId: "sess-1",
    toolCallId: "call-1",
    planContent: "# Plan"
  }), {
    sessionId: "sess-1",
    toolCallId: "call-1",
    planContent: "# Plan"
  });
});

test("QidiPlan normalizeRequest accepts snake_case fields", () => {
  assert.deepEqual(plan.normalizeRequest({
    session_id: "sess-2",
    tool_call_id: "call-2",
    plan_content: "## Steps"
  }), {
    sessionId: "sess-2",
    toolCallId: "call-2",
    planContent: "## Steps"
  });
});

test("QidiPlan normalizeRequest tolerates missing fields", () => {
  assert.deepEqual(plan.normalizeRequest({}), {
    sessionId: null,
    toolCallId: null,
    planContent: ""
  });
  assert.deepEqual(plan.normalizeRequest(null), {
    sessionId: null,
    toolCallId: null,
    planContent: ""
  });
});

test("QidiPlan response emits the three Rust-compatible outcomes", () => {
  assert.deepEqual(plan.response("approved"), { outcome: "approved" });
  assert.deepEqual(plan.response("cancelled", "Add tests"), {
    outcome: "cancelled",
    feedback: "Add tests"
  });
  assert.deepEqual(plan.response("abandoned"), { outcome: "abandoned" });
});

test("QidiPlan response only includes feedback for cancelled", () => {
  assert.deepEqual(plan.response("approved", "ignored"), { outcome: "approved" });
  assert.deepEqual(plan.response("abandoned", "ignored"), { outcome: "abandoned" });
  assert.deepEqual(plan.response("cancelled"), { outcome: "cancelled" });
  assert.deepEqual(plan.response("cancelled", "   "), { outcome: "cancelled" });
  assert.throws(() => plan.response("rejected"), /Unsupported plan outcome/);
});

test("QidiPlan modeLabel and nextMode implement the Agent/Plan toggle", () => {
  assert.equal(plan.modeLabel("plan"), "Plan");
  assert.equal(plan.modeLabel("default"), "Agent");
  assert.equal(plan.modeLabel("other"), "Agent");
  assert.equal(plan.nextMode("default"), "plan");
  assert.equal(plan.nextMode("plan"), "default");
  assert.equal(plan.nextMode("other"), "plan");
});

test("index.html loads protocol, interactions, plan, questions, steer, diff, subagent, pairing, attachments, then app", () => {
  const html = fs.readFileSync(path.join(__dirname, "../index.html"), "utf8");
  const scripts = Array.from(html.matchAll(/<script src="([^"?]+)/g), (match) => match[1]);
  assert.deepEqual(scripts, [
    "lib/qidi-protocol.js",
    "lib/qidi-interactions.js",
    "lib/qidi-plan.js",
    "lib/qidi-questions.js",
    "lib/qidi-steer.js",
    "lib/qidi-diff.js",
    "lib/qidi-subagent.js",
    "lib/qidi-pairing.js",
    "lib/qidi-attachments.js",
    "app.js"
  ]);
});
