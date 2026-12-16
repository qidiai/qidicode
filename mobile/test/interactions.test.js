"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const window = {};
for (const file of ["qidi-protocol.js", "qidi-interactions.js"]) {
  const source = fs.readFileSync(path.join(__dirname, "../lib", file), "utf8");
  new Function("window", source)(window);
}
const InteractionRouter = window.QidiInteractions;

function permissionRequest(id, toolCallId) {
  return {
    jsonrpc: "2.0",
    id,
    method: "session/request_permission",
    params: {
      sessionId: "s1",
      toolCall: { id: toolCallId, title: "write file" },
      options: [{ optionId: "allow", name: "Allow" }]
    }
  };
}

test("InteractionRouter returns false for unregistered methods", () => {
  const router = new InteractionRouter();
  assert.equal(router.route(permissionRequest(1, "tc1")), false);
});

test("InteractionRouter registers handlers and passes the documented context", () => {
  const router = new InteractionRouter();
  const raw = permissionRequest(7, "tc1");
  let received;
  router.register("session/request_permission", function (ctx) { received = ctx; });

  assert.equal(router.route(raw), true);
  assert.equal(received.method, "session/request_permission");
  assert.equal(received.params, raw.params);
  assert.equal(received.raw, raw);
  assert.equal(received.toolCallId, "tc1");
  assert.equal(typeof received.onResolved, "function");
});

test("InteractionRouter normalizes wrapped extension reverse requests", () => {
  const router = new InteractionRouter();
  let received;
  router.register("x.ai/ask_user_question", function (ctx) { received = ctx; });
  const raw = {
    jsonrpc: "2.0",
    id: 8,
    method: "_x.ai/ask_user_question",
    params: {
      method: "x.ai/ask_user_question",
      params: { sessionId: "s1", toolCallId: "tc-ask", questions: [] }
    }
  };

  assert.equal(router.route(raw), true);
  assert.equal(received.method, "x.ai/ask_user_question");
  assert.equal(received.toolCallId, "tc-ask");
});

test("InteractionRouter extracts toolCallId from camelCase, snake_case, and toolCall.id", () => {
  const cases = [
    [{ toolCallId: "camel" }, "camel"],
    [{ tool_call_id: "snake" }, "snake"],
    [{ toolCall: { id: "nested" } }, "nested"],
    [{ toolCall: { toolCallId: "nested-camel" } }, "nested-camel"]
  ];
  for (const [params, expected] of cases) {
    const router = new InteractionRouter();
    let actual = null;
    router.register("x.ai/test", function (ctx) { actual = ctx.toolCallId; });
    assert.equal(router.route({ id: 1, method: "x.ai/test", params }), true);
    assert.equal(actual, expected);
  }
});

test("InteractionRouter handles a duplicate pending toolCallId only once", () => {
  const router = new InteractionRouter();
  let calls = 0;
  router.register("session/request_permission", function () { calls += 1; });

  assert.equal(router.route(permissionRequest(1, "tc1")), true);
  assert.equal(router.route(permissionRequest(2, "tc1")), true);
  assert.equal(calls, 1);

  assert.equal(router.resolve("tc1"), true);
  // resolve() removes pending state, so a later request is a new interaction.
  assert.equal(router.route(permissionRequest(3, "tc1")), true);
  assert.equal(calls, 2);

  router.clear();
  assert.equal(router.route(permissionRequest(4, "tc1")), true);
  assert.equal(calls, 3);
});

test("InteractionRouter resolve removes pending state and invokes onResolved once", () => {
  const router = new InteractionRouter();
  let resolved = 0;
  router.register("session/request_permission", function (ctx) {
    ctx.onResolved(function () { resolved += 1; });
  });

  assert.equal(router.route(permissionRequest(1, "tc1")), true);
  assert.equal(router.resolve("tc1"), true);
  assert.equal(router.resolve("tc1"), false);
  assert.equal(resolved, 1);
});

test("InteractionRouter clear drops pending interactions without invoking callbacks", () => {
  const router = new InteractionRouter();
  let resolved = 0;
  router.register("session/request_permission", function (ctx) {
    ctx.onResolved(function () { resolved += 1; });
  });

  router.route(permissionRequest(1, "tc1"));
  router.clear();
  assert.equal(router.resolve("tc1"), false);
  assert.equal(resolved, 0);
});

test("InteractionRouter does not deduplicate requests that lack a toolCallId", () => {
  const router = new InteractionRouter();
  let calls = 0;
  router.register("x.ai/test", function () { calls += 1; });
  const raw = { id: 1, method: "x.ai/test", params: {} };

  assert.equal(router.route(raw), true);
  assert.equal(router.route(raw), true);
  assert.equal(calls, 2);
});
