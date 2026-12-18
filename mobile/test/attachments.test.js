"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-attachments.js"), "utf8");

function loadAttachments(window) {
  new Function("window", source)(window);
  return window.QidiAttachments;
}

function imageFile(name, bytes, type) {
  return { name, size: bytes, type: type || "image/png" };
}

test("QidiAttachments exposes the frozen UX-2 limits", () => {
  const attachments = loadAttachments({});
  assert.equal(attachments.MAX_IMAGES, 4);
  assert.equal(attachments.MAX_FILE_BYTES, 8 * 1024 * 1024);
  assert.equal(attachments.MAX_TOTAL_BYTES, 20 * 1024 * 1024);
});

test("QidiAttachments parseDataUrl strips the prefix and keeps the mime type", () => {
  const attachments = loadAttachments({});
  const parsed = attachments.parseDataUrl("data:image/jpeg;base64,AAECAwQ=");
  assert.deepEqual(parsed, { data: "AAECAwQ=", mimeType: "image/jpeg" });
  assert.equal(parsed.data.includes("base64"), false);
});

test("QidiAttachments parseDataUrl rejects non base64, empty and malformed payloads", () => {
  const attachments = loadAttachments({});
  assert.equal(attachments.parseDataUrl("data:image/png;base64,"), null);
  assert.equal(attachments.parseDataUrl("data:image/png,plain"), null);
  assert.equal(attachments.parseDataUrl("https://example.com/a.png"), null);
  assert.equal(attachments.parseDataUrl(null), null);
  assert.equal(attachments.parseDataUrl(undefined), null);
});

test("QidiAttachments evaluateSelection keeps the first four images of one pick", () => {
  const attachments = loadAttachments({});
  const files = [1, 2, 3, 4, 5].map((n) => imageFile(`p${n}.png`, 1024));
  const result = attachments.evaluateSelection([], files);

  assert.equal(result.accepted.length, 4);
  assert.deepEqual(result.accepted.map((file) => file.name), ["p1.png", "p2.png", "p3.png", "p4.png"]);
  assert.equal(result.rejected.length, 1);
  assert.equal(result.rejected[0].reason, "count");
  assert.deepEqual(result.messages, ["最多只能添加 4 张图片"]);
});

test("QidiAttachments evaluateSelection counts already attached images toward the quota", () => {
  const attachments = loadAttachments({});
  const existing = [{ size: 1024 }, { size: 1024 }, { size: 1024 }];
  const result = attachments.evaluateSelection(existing, [imageFile("a.png", 1024), imageFile("b.png", 1024)]);

  assert.equal(result.accepted.length, 1);
  assert.equal(result.accepted[0].name, "a.png");
  assert.equal(result.rejected[0].reason, "count");
});

test("QidiAttachments evaluateSelection rejects a single image over 8MB with the file name", () => {
  const attachments = loadAttachments({});
  const result = attachments.evaluateSelection([], [imageFile("huge.png", 8 * 1024 * 1024 + 1)]);

  assert.equal(result.accepted.length, 0);
  assert.equal(result.rejected[0].reason, "file-size");
  assert.match(result.messages[0], /huge\.png/);
  assert.match(result.messages[0], /8MB/);
});

test("QidiAttachments evaluateSelection accepts exactly 8MB but rejects the 20MB total overrun", () => {
  const attachments = loadAttachments({});
  const exact = attachments.evaluateSelection([], [imageFile("edge.png", 8 * 1024 * 1024)]);
  assert.equal(exact.accepted.length, 1);

  const sevenMb = 7 * 1024 * 1024;
  const result = attachments.evaluateSelection([], [
    imageFile("1.png", sevenMb),
    imageFile("2.png", sevenMb),
    imageFile("3.png", sevenMb)
  ]);
  assert.equal(result.accepted.length, 2);
  assert.equal(result.rejected[0].reason, "total-size");
  assert.equal(result.messages[0], "图片合计不能超过 20MB");
});

test("QidiAttachments uniqueMessages collapses repeated rejections into one line", () => {
  const attachments = loadAttachments({});
  const files = [1, 2, 3, 4, 5, 6].map((n) => imageFile(`p${n}.png`, 1024));
  const result = attachments.evaluateSelection([], files);
  assert.equal(result.messages.length, 1);
});

test("QidiAttachments buildPromptContent keeps the legacy text-only shape", () => {
  const attachments = loadAttachments({});
  assert.deepEqual(attachments.buildPromptContent("hello", []), [{ type: "text", text: "hello" }]);
  assert.deepEqual(attachments.buildPromptContent("hello"), [{ type: "text", text: "hello" }]);
});

test("QidiAttachments buildPromptContent appends prefix-free image blocks in order", () => {
  const attachments = loadAttachments({});
  const content = attachments.buildPromptContent("看图", [
    { data: "AAA", mimeType: "image/png" },
    { data: "BBB", mimeType: "image/webp" }
  ]);

  assert.deepEqual(content, [
    { type: "text", text: "看图" },
    { type: "image", data: "AAA", mimeType: "image/png" },
    { type: "image", data: "BBB", mimeType: "image/webp" }
  ]);
});

test("QidiAttachments buildPromptContent allows an empty text with images and derives base64 from dataUrl", () => {
  const attachments = loadAttachments({});
  const content = attachments.buildPromptContent("", [
    { dataUrl: "data:image/png;base64,ZZZ" }
  ]);

  assert.deepEqual(content, [
    { type: "text", text: "" },
    { type: "image", data: "ZZZ", mimeType: "image/png" }
  ]);
});

test("QidiAttachments buildPromptContent skips unusable attachments instead of sending junk", () => {
  const attachments = loadAttachments({});
  const content = attachments.buildPromptContent("x", [{ data: "" }, { dataUrl: "not-a-data-url" }, null]);
  assert.deepEqual(content, [{ type: "text", text: "x" }]);
});

test("QidiAttachments fileType falls back to the extension then to image/jpeg", () => {
  const attachments = loadAttachments({});
  assert.equal(attachments.fileType({ name: "a.PNG" }), "image/png");
  assert.equal(attachments.fileType({ name: "b.heic", type: "" }), "image/heic");
  assert.equal(attachments.fileType({ name: "c.unknown" }), "image/jpeg");
  assert.equal(attachments.fileType({ type: "image/webp" }), "image/webp");
  assert.equal(attachments.fileType(null), "image/jpeg");
});

test("QidiAttachments fileName sanitizes control characters and truncates long names", () => {
  const attachments = loadAttachments({});
  assert.equal(attachments.fileName({ name: "a\u0000b\n.png" }), "ab.png");
  assert.equal(attachments.fileName({ name: "   " }), "图片");
  assert.equal(attachments.fileName({}), "图片");
  const long = "x".repeat(80) + ".png";
  const formatted = attachments.fileName({ name: long });
  assert.equal(formatted.length, 61);
  assert.equal(formatted.endsWith("…"), true);
});

test("QidiAttachments formatSize renders readable MB and KB values", () => {
  const attachments = loadAttachments({});
  assert.equal(attachments.formatSize(8 * 1024 * 1024), "8MB");
  assert.equal(attachments.formatSize(20 * 1024 * 1024), "20MB");
  assert.equal(attachments.formatSize(1536 * 1024), "1.5MB");
  assert.equal(attachments.formatSize(2048), "2KB");
  assert.equal(attachments.formatSize(0), "0KB");
});

test("QidiAttachments total limit fits the server 64MB WebSocket frame after base64 expansion", () => {
  const attachments = loadAttachments({});
  const serverFrameLimit = 64 * 1024 * 1024;
  const encoded = Math.ceil(attachments.MAX_TOTAL_BYTES / 3) * 4 + 4 * 128;
  assert.ok(
    encoded < serverFrameLimit,
    `base64-expanded ${attachments.MAX_TOTAL_BYTES} bytes (${encoded}) must stay under ${serverFrameLimit}`
  );
});
