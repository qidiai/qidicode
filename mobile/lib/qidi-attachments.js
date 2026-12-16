/* QIDI phone composer attachment helpers (classic script, zero dependencies).
 *
 * UX-2 §1.3 冻结契约（纯函数，不碰 DOM、不碰 FileReader）：
 *   - 限制：最多 4 张、单张 ≤ 8MB、合计 ≤ 20MB
 *   - 缩略图 src 只来自 FileReader 的 data URL
 *   - session/prompt content：text block + image block（base64 不带 data:...;base64, 前缀）
 * 所有提示文案都由本模块产出，app.js 只用 textContent/toast 展示（绝不进 innerHTML）。
 */
(function (root) {
  "use strict";

  var MAX_IMAGES = 4;
  var MAX_FILE_BYTES = 8 * 1024 * 1024;    // 单张原图上限 8MB
  var MAX_TOTAL_BYTES = 20 * 1024 * 1024;  // 合计上限 20MB
  var DEFAULT_MIME = "image/jpeg";
  var NAME_LIMIT = 60;

  var EXT_MIME = {
    png: "image/png",
    jpg: "image/jpeg",
    jpeg: "image/jpeg",
    webp: "image/webp",
    gif: "image/gif",
    heic: "image/heic",
    heif: "image/heif",
    bmp: "image/bmp",
    avif: "image/avif",
    svg: "image/svg+xml"
  };

  function isObject(value) {
    return value !== null && typeof value === "object";
  }

  // 文件名只用于提示文案（textContent）：去控制字符并截断，避免刷屏。
  function fileName(file) {
    var raw = isObject(file) && file.name !== undefined && file.name !== null ? String(file.name) : "";
    var cleaned = raw.replace(/[\u0000-\u001f\u007f]/g, "").trim();
    if (!cleaned) return "图片";
    return cleaned.length > NAME_LIMIT ? cleaned.slice(0, NAME_LIMIT) + "…" : cleaned;
  }

  function fileSize(file) {
    var size = isObject(file) ? Number(file.size) : 0;
    return isFinite(size) && size > 0 ? size : 0;
  }

  function fileType(file) {
    var declared = isObject(file) && typeof file.type === "string" ? file.type.toLowerCase().trim() : "";
    if (declared.indexOf("image/") === 0) return declared;
    var name = fileName(file).toLowerCase();
    var dot = name.lastIndexOf(".");
    if (dot >= 0) {
      var ext = name.slice(dot + 1);
      if (EXT_MIME[ext]) return EXT_MIME[ext];
    }
    return DEFAULT_MIME;
  }

  // 8MB / 20MB 这类整数进，带小数的也格式化得可读。
  function formatSize(bytes) {
    var n = Number(bytes);
    if (!isFinite(n) || n <= 0) return "0KB";
    if (n >= 1024 * 1024) {
      var mb = Math.round((n / (1024 * 1024)) * 10) / 10;
      return String(mb).replace(/\.0$/, "") + "MB";
    }
    return Math.max(1, Math.round(n / 1024)) + "KB";
  }

  /* data URL → { data, mimeType }；非 base64 / 空载荷一律 null。
   * 这是"base64 必须去掉 data:...;base64, 前缀"的唯一实现点。 */
  function parseDataUrl(value) {
    if (typeof value !== "string") return null;
    var comma = value.indexOf(",");
    if (comma < 0) return null;
    var header = value.slice(0, comma);
    if (header.slice(0, 5).toLowerCase() !== "data:") return null;
    if (header.toLowerCase().indexOf("base64") < 0) return null;
    var data = value.slice(comma + 1);
    if (!data) return null;
    var mimeType = DEFAULT_MIME;
    var match = /^data:([^;,]+)/i.exec(header);
    if (match && match[1]) mimeType = match[1].toLowerCase().trim() || DEFAULT_MIME;
    return { data: data, mimeType: mimeType };
  }

  // 同因多次拒绝（比如连选 5 张）只留一条文案，提示不刷屏。
  function uniqueMessages(rejected) {
    var out = [];
    var list = Array.isArray(rejected) ? rejected : [];
    list.forEach(function (item) {
      var message = isObject(item) && typeof item.message === "string" ? item.message : "";
      if (!message) return;
      if (out.indexOf(message) < 0) out.push(message);
    });
    return out;
  }

  /* 已有附件 + 新选文件 → { accepted, rejected, messages }。
   * existing 只需带 size（attachFiles 的条目天然带 size；读取中的占位也带 size）。
   * 单次调用内按选择顺序累计配额，所以"一次选 5 张"只会收前 4 张。 */
  function evaluateSelection(existing, incoming) {
    var current = Array.isArray(existing) ? existing : [];
    var list = Array.isArray(incoming) ? incoming : [];
    var count = 0;
    var total = 0;
    current.forEach(function (item) {
      var size = isObject(item) ? Number(item.size) : 0;
      if (isFinite(size) && size > 0) total += size;
      count += 1;
    });

    var accepted = [];
    var rejected = [];
    list.forEach(function (file) {
      var name = fileName(file);
      var size = fileSize(file);
      if (count >= MAX_IMAGES) {
        rejected.push({ name: name, reason: "count", message: "最多只能添加 " + MAX_IMAGES + " 张图片" });
        return;
      }
      if (size > MAX_FILE_BYTES) {
        rejected.push({
          name: name,
          reason: "file-size",
          message: "「" + name + "」超过单张 " + formatSize(MAX_FILE_BYTES) + " 上限"
        });
        return;
      }
      if (total + size > MAX_TOTAL_BYTES) {
        rejected.push({
          name: name,
          reason: "total-size",
          message: "图片合计不能超过 " + formatSize(MAX_TOTAL_BYTES)
        });
        return;
      }
      accepted.push(file);
      count += 1;
      total += size;
    });

    return { accepted: accepted, rejected: rejected, messages: uniqueMessages(rejected) };
  }

  function imageBlock(item) {
    if (!isObject(item)) return null;
    var data = typeof item.data === "string" ? item.data : "";
    var mimeType = typeof item.mimeType === "string" ? item.mimeType.trim() : "";
    if (!data && typeof item.dataUrl === "string") {
      var parsed = parseDataUrl(item.dataUrl);
      if (parsed) {
        data = parsed.data;
        if (!mimeType) mimeType = parsed.mimeType;
      }
    }
    if (!data) return null;
    return { type: "image", data: data, mimeType: mimeType || DEFAULT_MIME };
  }

  /* session/prompt 的 content：text block 恒在首位（有图时 text 可为空串），
   * 图片按选择顺序追加，base64 已去前缀。无附件时输出与旧版完全一致：
   *   [{ type: "text", text: "..." }] */
  function buildPromptContent(text, attachments) {
    var body = typeof text === "string" ? text : "";
    var list = Array.isArray(attachments) ? attachments : [];
    var content = [{ type: "text", text: body }];
    list.forEach(function (item) {
      var block = imageBlock(item);
      if (block) content.push(block);
    });
    return content;
  }

  root.QidiAttachments = {
    MAX_IMAGES: MAX_IMAGES,
    MAX_FILE_BYTES: MAX_FILE_BYTES,
    MAX_TOTAL_BYTES: MAX_TOTAL_BYTES,
    DEFAULT_MIME: DEFAULT_MIME,
    fileName: fileName,
    fileSize: fileSize,
    fileType: fileType,
    formatSize: formatSize,
    parseDataUrl: parseDataUrl,
    evaluateSelection: evaluateSelection,
    uniqueMessages: uniqueMessages,
    imageBlock: imageBlock,
    buildPromptContent: buildPromptContent
  };
})(typeof window !== "undefined" ? window : this);
