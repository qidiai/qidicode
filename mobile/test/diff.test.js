"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-diff.js"), "utf8");
const window = {};
new Function("window", source)(window);
const diff = window.QidiDiff;

function lines(prefix, count) {
  const list = [];
  for (let i = 0; i < count; i += 1) list.push(prefix + i);
  return list;
}

test("QidiDiff exposes the frozen limits", () => {
  assert.equal(diff.MAX_LINES, 400);
  assert.equal(diff.MAX_BYTES, 200000);
  assert.deepEqual(diff.limits(), { maxLines: 400, maxBytes: 200000 });
});

test("QidiDiff normalizeContentItem reads camelCase ACP diff items", () => {
  assert.deepEqual(
    diff.normalizeContentItem({
      type: "diff",
      path: "/p/a.txt",
      oldText: "a",
      newText: "b",
      meta: { edits: [] }
    }),
    { type: "diff", path: "/p/a.txt", oldText: "a", newText: "b", hasOld: true }
  );
});

test("QidiDiff normalizeContentItem accepts the snake_case cached transport spelling", () => {
  assert.deepEqual(
    diff.normalizeContentItem({ type: "diff", path: "/p/a.txt", old_text: "a", new_text: "b" }),
    { type: "diff", path: "/p/a.txt", oldText: "a", newText: "b", hasOld: true }
  );
});

test("QidiDiff normalizeContentItem treats a missing oldText as a brand-new file", () => {
  const item = diff.normalizeContentItem({ type: "diff", path: "/p/new.txt", newText: "x" });
  assert.equal(item.hasOld, false);
  assert.equal(item.oldText, null);
  assert.equal(item.newText, "x");
});

test("QidiDiff normalizeContentItem ignores everything that is not a diff", () => {
  assert.equal(diff.normalizeContentItem({ type: "text", text: "hi" }), null);
  assert.equal(diff.normalizeContentItem("hi"), null);
  assert.equal(diff.normalizeContentItem(null), null);
  assert.equal(diff.normalizeContentItem([1, 2]), null);
  assert.equal(diff.normalizeContentItem({ type: "diff" }), null, "a diff without newText carries nothing");
});

test("QidiDiff buildRows emits ctx/del/add rows with 1-based line numbers", () => {
  const built = diff.buildRows("a\nb\nc\nd", "a\nB\nc\nd");
  assert.deepEqual(built.rows, [
    { tag: "ctx", oldNo: 1, newNo: 1, text: "a" },
    { tag: "del", oldNo: 2, newNo: null, text: "b" },
    { tag: "add", oldNo: null, newNo: 2, text: "B" },
    { tag: "ctx", oldNo: 3, newNo: 3, text: "c" },
    { tag: "ctx", oldNo: 4, newNo: 4, text: "d" }
  ]);
  assert.equal(built.added, 1);
  assert.equal(built.removed, 1);
  assert.equal(built.totalRows, 5);
  assert.equal(built.truncated, false);
  assert.equal(built.oversized, false);
  assert.equal(built.reason, "");
});

test("QidiDiff buildRows treats a missing oldText as all-add rows", () => {
  const built = diff.buildRows(null, "x\ny");
  assert.deepEqual(built.rows.map((row) => row.tag), ["add", "add"]);
  assert.equal(built.added, 2);
  assert.equal(built.removed, 0);
  assert.equal(built.rows[1].newNo, 2);
  assert.equal(built.rows[1].oldNo, null);
  assert.deepEqual(diff.buildRows(undefined, "x").rows.map((row) => row.tag), ["add"]);
});

test("QidiDiff buildRows keeps identical content as pure context", () => {
  const built = diff.buildRows("a\nb", "a\nb");
  assert.deepEqual(built.rows.map((row) => row.tag), ["ctx", "ctx"]);
  assert.equal(built.added, 0);
  assert.equal(built.removed, 0);
  assert.equal(built.truncated, false);
});

test("QidiDiff buildRows degrades to a whole-block replace past the LCS budget", () => {
  const built = diff.buildRows(lines("old-", 600).join("\n"), lines("new-", 600).join("\n"), {
    maxLines: 5000
  });
  assert.equal(built.rows.length, 1200);
  assert.equal(built.rows.filter((row) => row.tag === "ctx").length, 0, "no LCS: no context rows");
  assert.equal(built.removed, 600);
  assert.equal(built.added, 600);
  assert.equal(built.truncated, false);
  assert.equal(built.rows[0].tag, "del");
  assert.equal(built.rows[1199].tag, "add");
});

test("QidiDiff buildRows stays fast and bounded on large inputs", () => {
  const oldLines = [];
  const newLines = [];
  for (let i = 0; i < 5000; i += 1) {
    oldLines.push("line " + i);
    newLines.push(i % 3 === 0 ? "line " + i + " changed" : "line " + i);
  }
  const started = Date.now();
  const built = diff.buildRows(oldLines.join("\n"), newLines.join("\n"));
  assert.ok(Date.now() - started < 2000, "must not run an unbounded O(n*m) LCS");
  assert.equal(built.truncated, true);
  assert.equal(built.reason, "lines");
  assert.equal(built.rows.length, diff.MAX_LINES);
});

test("QidiDiff buildRows caps rows at MAX_LINES and reports the truncation", () => {
  const built = diff.buildRows("", lines("n", 900).join("\n"));
  assert.equal(built.rows.length, 400);
  assert.equal(built.truncated, true);
  assert.equal(built.reason, "lines");
  assert.equal(built.added, 400);
  assert.equal(built.totalRows, 400);
});

test("QidiDiff buildRows never line-diffs oversized payloads and previews the new text", () => {
  const built = diff.buildRows("", "line\n".repeat(41000)); // 205000 bytes > MAX_BYTES
  assert.equal(built.oversized, true);
  assert.equal(built.truncated, true);
  assert.equal(built.reason, "bytes");
  assert.equal(built.rows.length, 200, "only the first 200 lines of the new text");
  assert.equal(built.rows.every((row) => row.tag === "add"), true);
  assert.equal(built.rows[0].text, "line");
  assert.equal(built.rows[199].newNo, 200);
});

test("QidiDiff buildRows honours caller-provided limits", () => {
  const oversized = diff.buildRows("a\nb\nc", "a\nx\nc", { maxBytes: 5 });
  assert.equal(oversized.oversized, true);
  assert.equal(oversized.reason, "bytes");

  const capped = diff.buildRows("a\nb\nc", "a\nx\nc", { maxLines: 2 });
  assert.equal(capped.rows.length, 2);
  assert.equal(capped.truncated, true);
  assert.equal(capped.reason, "lines");
});

test("QidiDiff summarize counts tags and matches buildRows", () => {
  const built = diff.buildRows("a\nb", "a\nb\nc");
  assert.deepEqual(diff.summarize(built.rows), { added: 1, removed: 0, totalRows: 3 });
  assert.equal(built.added, 1);
  assert.equal(built.removed, 0);
  assert.deepEqual(diff.summarize([]), { added: 0, removed: 0, totalRows: 0 });
  assert.deepEqual(diff.summarize(null), { added: 0, removed: 0, totalRows: 0 });
});

test("QidiDiff keeps hostile markup as literal text", () => {
  const hostile = '<img src=x onerror="alert(1)">';
  const built = diff.buildRows("", hostile);
  assert.equal(built.rows[0].text, hostile);
  assert.equal(built.added, 1);
});
