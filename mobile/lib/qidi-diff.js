/* QIDI phone read-only unified-diff helpers (classic script, zero dependencies).
 *
 * 输入来自 ACP `tool_call` / `tool_call_update` 的 content[] 里
 * `{ type: "diff", path, oldText, newText, meta }`（camelCase），
 * 缓存 transport 可能给 `old_text` / `new_text`（snake_case），两种都吃。
 *
 * 铁律：
 *  - 纯函数、零依赖、有界：任何输入都在毫秒级返回，禁止无界 O(n*m)。
 *  - 先裁公共前后缀；中间段行数乘积超过阈值 → 整段 del+add，不做 LCS。
 *  - 行数封顶 MAX_LINES；字节数封顶 MAX_BYTES，超字节时只给新文前 200 行预览。
 */
(function (root) {
  "use strict";

  var MAX_LINES = 400;
  var MAX_BYTES = 200000;
  var LCS_PRODUCT_LIMIT = 200000; // oldMid.length * newMid.length 超过它就不做 LCS
  var PREVIEW_LINES = 200;        // 超字节时展示的新文前 N 行

  /* --------------------------- 小工具 --------------------------- */
  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function firstField(item, camelName, snakeName) {
    var value = item[camelName];
    if (value === undefined || value === null) value = item[snakeName];
    return value;
  }

  function textOrNull(value) {
    if (value === undefined || value === null) return null;
    if (typeof value === "string") return value;
    return String(value);
  }

  function pathField(item) {
    var value = item.path;
    if (value === undefined || value === null) value = item.file_path;
    if (value === undefined || value === null) value = item.filePath;
    if (value === undefined || value === null) return "";
    return String(value);
  }

  // UTF-8 字节数（不依赖 TextEncoder，file:// 与老 WebView 都可用）
  function utf8Length(text) {
    var total = 0;
    for (var i = 0; i < text.length; i += 1) {
      var code = text.charCodeAt(i);
      if (code < 0x80) {
        total += 1;
      } else if (code < 0x800) {
        total += 2;
      } else if (code >= 0xd800 && code <= 0xdbff) {
        total += 4; // 代理对：按一个 4 字节码点计
        i += 1;
      } else {
        total += 3;
      }
    }
    return total;
  }

  function toLines(text) {
    if (typeof text !== "string" || text === "") return [];
    return text.split("\n");
  }

  function positiveInt(value, fallback) {
    if (typeof value !== "number" || !isFinite(value) || value < 1) return fallback;
    return Math.floor(value);
  }

  /* ----------------------- content[] 项规整 ----------------------- */
  // 识别 type==="diff"（或没有 type 但有 newText）；不是 diff 项返回 null。
  function normalizeContentItem(item) {
    if (!isObject(item)) return null;
    var type = typeof item.type === "string" ? item.type : "";
    if (type && type !== "diff") return null;
    var newText = textOrNull(firstField(item, "newText", "new_text"));
    if (newText === null) return null;
    var oldText = textOrNull(firstField(item, "oldText", "old_text"));
    return {
      type: "diff",
      path: pathField(item),
      oldText: oldText,
      newText: newText,
      hasOld: oldText !== null
    };
  }

  /* ------------------------- 行级 diff ------------------------- */
  function repeatOp(op, count) {
    var list = [];
    for (var i = 0; i < count; i += 1) list.push(op);
    return list;
  }

  function commonPrefix(oldLines, newLines) {
    var limit = Math.min(oldLines.length, newLines.length);
    var i = 0;
    while (i < limit && oldLines[i] === newLines[i]) i += 1;
    return i;
  }

  function commonSuffix(oldLines, newLines, prefix) {
    var limit = Math.min(oldLines.length, newLines.length) - prefix;
    var i = 0;
    while (i < limit &&
           oldLines[oldLines.length - 1 - i] === newLines[newLines.length - 1 - i]) {
      i += 1;
    }
    return i;
  }

  // 返回 ops 序列（"ctx" | "del" | "add"），中间段已被裁过公共前后缀。
  function planOps(oldMid, newMid) {
    var m = oldMid.length;
    var n = newMid.length;
    if (m === 0) return repeatOp("add", n);
    if (n === 0) return repeatOp("del", m);
    // 有界：中间段乘积超阈值直接整段替换，避免 O(n*m) 爆内存/卡 UI。
    if (m * n > LCS_PRODUCT_LIMIT) return repeatOp("del", m).concat(repeatOp("add", n));

    var width = n + 1;
    var table = new Int32Array((m + 1) * (n + 1));
    for (var i = m - 1; i >= 0; i -= 1) {
      for (var j = n - 1; j >= 0; j -= 1) {
        table[i * width + j] = oldMid[i] === newMid[j]
          ? table[(i + 1) * width + (j + 1)] + 1
          : Math.max(table[(i + 1) * width + j], table[i * width + (j + 1)]);
      }
    }

    var ops = [];
    var a = 0;
    var b = 0;
    while (a < m && b < n) {
      if (oldMid[a] === newMid[b]) {
        ops.push("ctx");
        a += 1;
        b += 1;
      } else if (table[(a + 1) * width + b] >= table[a * width + (b + 1)]) {
        ops.push("del");
        a += 1;
      } else {
        ops.push("add");
        b += 1;
      }
    }
    while (a < m) { ops.push("del"); a += 1; }
    while (b < n) { ops.push("add"); b += 1; }
    return ops;
  }

  function lineRow(tag, oldNo, newNo, text) {
    return { tag: tag, oldNo: oldNo, newNo: newNo, text: text };
  }

  // 生成行数组；超过 maxLines 立刻停手（多留 1 行用于判定截断）。
  function diffRows(oldLines, newLines, maxLines) {
    var prefix = commonPrefix(oldLines, newLines);
    var suffix = commonSuffix(oldLines, newLines, prefix);
    var oldMid = oldLines.slice(prefix, oldLines.length - suffix);
    var newMid = newLines.slice(prefix, newLines.length - suffix);

    var rows = [];
    var oldNo = 1;
    var newNo = 1;
    var i;

    for (i = 0; i < prefix; i += 1) {
      rows.push(lineRow("ctx", oldNo, newNo, oldLines[i]));
      oldNo += 1;
      newNo += 1;
    }

    var ops = planOps(oldMid, newMid);
    var a = 0;
    var b = 0;
    for (i = 0; i < ops.length; i += 1) {
      if (ops[i] === "ctx") {
        rows.push(lineRow("ctx", oldNo, newNo, oldMid[a]));
        oldNo += 1;
        newNo += 1;
        a += 1;
        b += 1;
      } else if (ops[i] === "del") {
        rows.push(lineRow("del", oldNo, null, oldMid[a]));
        oldNo += 1;
        a += 1;
      } else {
        rows.push(lineRow("add", null, newNo, newMid[b]));
        newNo += 1;
        b += 1;
      }
      if (rows.length > maxLines) return { rows: rows, truncated: true };
    }

    for (i = 0; i < suffix; i += 1) {
      rows.push(lineRow("ctx", oldNo, newNo, oldLines[oldLines.length - suffix + i]));
      oldNo += 1;
      newNo += 1;
      if (rows.length > maxLines) return { rows: rows, truncated: true };
    }

    return { rows: rows, truncated: rows.length > maxLines };
  }

  /* ------------------------- 对外入口 ------------------------- */
  function summarize(rows) {
    var list = Array.isArray(rows) ? rows : [];
    var added = 0;
    var removed = 0;
    for (var i = 0; i < list.length; i += 1) {
      var tag = list[i] && list[i].tag;
      if (tag === "add") added += 1;
      else if (tag === "del") removed += 1;
    }
    return { added: added, removed: removed, totalRows: list.length };
  }

  function finalize(rows, oversized, truncated, reason) {
    var summary = summarize(rows);
    return {
      truncated: !!(oversized || truncated),
      oversized: !!oversized,
      reason: reason || "",
      rows: rows,
      added: summary.added,
      removed: summary.removed,
      totalRows: summary.totalRows
    };
  }

  function buildRows(oldText, newText, options) {
    var opts = isObject(options) ? options : {};
    var maxLines = positiveInt(opts.maxLines, MAX_LINES);
    var maxBytes = positiveInt(opts.maxBytes, MAX_BYTES);
    var oldValue = typeof oldText === "string" ? oldText : "";
    var newValue = typeof newText === "string" ? newText : "";

    // 超字节：不逐行 diff，只给新文前 PREVIEW_LINES 行预览。
    if (utf8Length(oldValue) + utf8Length(newValue) > maxBytes) {
      var preview = toLines(newValue).slice(0, PREVIEW_LINES);
      var previewRows = [];
      for (var i = 0; i < preview.length; i += 1) {
        previewRows.push(lineRow("add", null, i + 1, preview[i]));
      }
      return finalize(previewRows, true, true, "bytes");
    }

    var built = diffRows(toLines(oldValue), toLines(newValue), maxLines);
    var rows = built.rows;
    var truncated = built.truncated;
    if (rows.length > maxLines) rows = rows.slice(0, maxLines); // 只保留 maxLines 行
    return finalize(rows, false, truncated, truncated ? "lines" : "");
  }

  function limits() {
    return { maxLines: MAX_LINES, maxBytes: MAX_BYTES };
  }

  root.QidiDiff = {
    MAX_LINES: MAX_LINES,
    MAX_BYTES: MAX_BYTES,
    limits: limits,
    normalizeContentItem: normalizeContentItem,
    buildRows: buildRows,
    summarize: summarize
  };
})(typeof window !== "undefined" ? window : this);
