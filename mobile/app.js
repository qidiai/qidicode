/* QIDI iPhone —— QIDI Code 手机客户端 · ACP over WebSocket
 * 纯 Vanilla JS（ES2020，classic script），零依赖、零 CDN、零构建、零额外网络请求。
 * 实现依据：规格书 T1 v2（协议细节 P0–P11）。
 * 帧约定：1 个 WS text 帧 = 1 条完整 JSON-RPC 2.0 消息（JSON.stringify 产生单行）。
 */
(function () {
  "use strict";

  /* ================================ 常量 ================================ */
  var PROTOCOL_VERSION = 1;                // ACP v1（必须是数字；字符串会被服务端解析成 V0）
  var KEY_PARAM = "server-key";            // 浏览器 WebSocket 无法自定义 header，用 query 鉴权
  var LS = {
    url: "qidiPhone.url",
    secret: "qidiPhone.secret",
    cwd: "qidiPhone.cwd",
    sessionId: "qidiPhone.sessionId",
    history: "qidiPhone.history",
    cursorPrefix: "qidiPhone.cursor.",
    // UX-1：自动连接 / 自动恢复 / 会话列表缓存
    autoConnect: "qidiPhone.autoConnect",   // "1"（默认）自动连接，"0" 用户主动断开后暂停
    resume: "qidiPhone.resume",             // "1"（默认）自动恢复上次 session，"0" 关闭
    sessionList: "qidiPhone.sessionList.v1", // { cwd, at, items: [...] }
    // Voice-1：微信式语音
    voiceMode: "qidiPhone.voiceMode",        // "audio"（默认，发语音）| "text"（转文字）
    engineReady: "qidiPhone.voiceEngineReady", // "1" 用户已处理过语音引擎引导，不再反复弹
    // AI 形象（可选加载）：默认关闭；"1" 开启后才动态加载 lib/qidi-mascot.js + mascot.css
    mascot: "qidiPhone.mascot",
    // 自动批准（always-approve）："1" 开启后本机手机的会话不再逐项弹权限
    autoApprove: "qidiPhone.autoApprove"
  };
  var MASCOT_SCRIPT_SRC = "lib/qidi-mascot.js?v=20261218a";
  var MASCOT_STYLE_HREF = "mascot.css?v=20261218a";
  var RECONNECT_DELAYS = [1, 2, 4, 8, 16]; // 秒（P9 退避）
  var MAX_RECONNECT = 5;
  var INIT_TIMEOUT_MS = 15000;             // P11：initialize 15s 无响应即断开走重连
  var SESSION_LOAD_TIMEOUT_MS = 10000;      // UX-1：session/load 10s 无响应即降级
  var MODE_REQUEST_TIMEOUT_MS = 10000;    // R1：session/set_mode 10s 无响应即回滚
  var INTERJECTION_TIMEOUT_MS = 10000;   // I1c：纠偏 10s 无响应转为未确认
  var SESSION_SEARCH_DEBOUNCE_MS = 250; // I3-B1：会话搜索防抖
  var SESSION_LIST_CACHE_LIMIT = 50;    // UX-1：会话列表缓存最多保留条数
  var SESSION_LIST_CACHE_NOTICE = "刷新失败，显示上次结果"; // UX-1：有缓存时刷新失败的非阻塞提示
  var AUTO_CONNECT_DEFER_MS = 120;      // UX-1：自动连接先让连接页渲染一帧
  var SUBAGENT_CANCEL_TIMEOUT_MS = 10000; // I3-C：停止子代理 10s 无应答即复位按钮
  var SUBAGENT_DONE_LIMIT = 3;           // I3-C：已结束子代理卡片最多保留条数
  var DEFAULT_INPUT_PLACEHOLDER = "说点什么…";

  /* ============================== 小工具 =============================== */
  function $(id) { return document.getElementById(id); }
  function on(el, ev, fn) { if (el) el.addEventListener(ev, fn); }
  function store(k, v) { try { localStorage.setItem(k, v); } catch (e) { /* 隐私模式等，忽略 */ } }
  function load(k) { try { return localStorage.getItem(k); } catch (e) { return null; } }
  function drop(k) { try { localStorage.removeItem(k); } catch (e) { /* ignore */ } }

  function escapeHtml(s) {
    return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) {
      return ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;", "'": "&#39;" })[c];
    });
  }

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text; // textContent 天然转义
    return n;
  }

  function delay(ms) { return new Promise(function (r) { setTimeout(r, ms); }); }

  /* ======================= Markdown 渲染器（自研，禁外部库） ======================= */
  /* 顺序：先整体 HTML 转义 → 围栏代码块 → 行内 code → 粗/斜体 → 链接 → 标题/列表/水平线 → 段落。
   * 明确不实现：表格、脚注、嵌套结构、图片语法。
   * 返回的 HTML 已全部转义，可安全用于 innerHTML。
   */
  function renderMarkdown(src) {
    var text = escapeHtml(src);      // 第一步即转义，防 XSS
    var codes = [];

    // 1. 围栏代码块 ``` lang ```（lang 仅作 data 属性，不引入高亮库）
    text = text.replace(/```([^\n`]*)\n?([\s\S]*?)```/g, function (m, lang, code) {
      codes.push({ lang: lang.trim(), code: code.replace(/\n$/, "") });
      return "\u0000CODE" + (codes.length - 1) + "\u0000";
    });
    // 1b. 流式未闭合的围栏（回合进行中，尾随未闭合）
    text = text.replace(/```([^\n`]*)\n?([\s\S]*)$/, function (m, lang, code) {
      codes.push({ lang: lang.trim(), code: code.replace(/\n$/, "") });
      return "\u0000CODE" + (codes.length - 1) + "\u0000";
    });

    function inline(s) {
      // 2. 行内 code
      s = s.replace(/`([^`]+)`/g, "<code>$1</code>");
      // 3. 粗体、斜体
      s = s.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
      s = s.replace(/\*([^*]+)\*/g, "<em>$1</em>");
      // 4. 链接（url 必须 http/https 开头，否则仅显示文本）
      s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, function (m, label, url) {
        if (/^https?:\/\//i.test(url)) {
          return '<a href="' + url + '" target="_blank" rel="noopener noreferrer">' + label + "</a>";
        }
        return label;
      });
      return s;
    }

    function codeHtml(idx) {
      var c = codes[idx];
      return '<pre class="md-pre"><code data-lang="' + c.lang + '">' + c.code + "</code></pre>";
    }
    function expandTokens(s) {
      return s.replace(/\u0000CODE(\d+)\u0000/g, function (m, i) { return codeHtml(+i); });
    }

    var lines = text.split("\n");
    var out = [];
    var para = [];
    var list = null;

    function flushPara() {
      if (para.length) { out.push("<p>" + para.join("<br>") + "</p>"); para = []; }
    }
    function flushList() {
      if (list) {
        var tag = list.ordered ? "ol" : "ul";
        out.push("<" + tag + ">" + list.items.map(function (t) { return "<li>" + t + "</li>"; }).join("") + "</" + tag + ">");
        list = null;
      }
    }

    for (var i = 0; i < lines.length; i++) {
      var line = lines[i];
      var m;
      var onlyCode = line.match(/^\u0000CODE(\d+)\u0000$/);
      if (onlyCode) { flushPara(); flushList(); out.push(codeHtml(+onlyCode[1])); continue; }
      if (/^\s*$/.test(line)) { flushPara(); flushList(); continue; }

      // 5. 标题 # ~ ####
      if ((m = line.match(/^(#{1,4})\s+(.*)$/))) {
        flushPara(); flushList();
        var lv = m[1].length;
        out.push("<h" + lv + ">" + inline(m[2]) + "</h" + lv + ">");
        continue;
      }
      // 5. 水平线 --- 或 *** 或 ___
      if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) { flushPara(); flushList(); out.push("<hr>"); continue; }
      // 5. 无序列表
      if ((m = line.match(/^\s*[-*+]\s+(.*)$/))) {
        flushPara();
        if (!list || list.ordered) { flushList(); list = { ordered: false, items: [] }; }
        list.items.push(inline(m[1]));
        continue;
      }
      // 5. 有序列表
      if ((m = line.match(/^\s*\d+\.\s+(.*)$/))) {
        flushPara();
        if (!list || !list.ordered) { flushList(); list = { ordered: true, items: [] }; }
        list.items.push(inline(m[1]));
        continue;
      }
      // 6. 段落 / 换行
      flushList();
      para.push(inline(expandTokens(line)));
    }
    flushPara(); flushList();
    return out.join("");
  }

  /* ================================ 状态 ================================ */
  var ws = null;
  var conn = null;                 // { url, secret, cwd }
  var clientReqId = 0;             // P0：客户端请求 id 从 1 递增
  var pending = {};                // id -> function(msg)
  var connected = false;
  var everConnected = false;
  var intentionalClose = false;
  var reconnectCount = 0;
  var reconnectTimer = null;
  var connectGeneration = 0;       // UX-1：延迟建连的代次守卫（防重复 socket）
  var initTimer = null;            // P11 initialize 超时定时器
  var loadSessionSupported = false;
  var sessionId = null;
  var turnState = "idle";          // idle | running
  var curAssistantEl = null;
  var curAssistantBuf = "";
  var curThoughtBody = null;
  var curThoughtBuf = "";
  var sentPromptText = null;       // 本回合已发送的 prompt 文本（仅用于服务端不回声时的兜底）
  var sawUserMessageChunk = false; // 本回合是否已收到服务端 user_message_chunk 回声
  var toolCards = {};              // toolCallId -> card 对象
  var toolSeq = 0;                 // toolCallId 缺失时的兜底键
  var subagentCards = Object.create(null);              // I3-C：subagentId -> 子代理卡对象
  var subagentCardByChildSession = Object.create(null); // I3-C：childSessionId -> 子代理卡对象
  var finishedSubagentOrder = [];                       // I3-C：已结束卡片 id 顺序（裁剪用）
  var standaloneDiffCards = [];                         // I3-C：diff_review 兼容路径的独立卡片
  var planCard = null;
  var interactionQueue = [];       // 权限、计划审批与问题共用 FIFO
  var currentInteraction = null;
  var currentModeId = "default";
  var modeRequestPending = false;
  var activeModeRequest = null;
  var modelState = { currentModelId: null, availableModels: [] };
  var modelStateVersion = 0;
  var modelReasoningEffort = null;
  var modelReasoningOptions = [];
  var modelRequestPending = false;
  var activeModelRequest = null;
  var sessionListState = "idle"; // idle | loading | empty | error | ready
  var sessionListItems = [];
  var sessionListError = "";
  var sessionListSequence = 0;
  var sessionActionItem = null;    // I3-B2：当前打开动作菜单的会话行（server 行）
  var forkBusy = false;            // I3-B2：整会话 Fork 请求进行中（防重入）
  var sessionDeleteArmed = false;  // 删除需点两次确认（避免 WebView 原生 confirm 差异）
  var sessionSearchTimer = null;
  var toastTimer = null;
  var micRec = null;
  var nativeVoicePending = false;        // UX-2：已调用 QidiVoice.start()，等待原生回调
  /* Voice-1：微信式语音状态 */
  var voiceMode = "audio";               // "audio"（发语音，默认）| "text"（转文字）
  var voiceRec = null;                   // 进行中的录音会话（见 beginVoiceRecording）
  var audioBlobUrls = [];                // 语音气泡创建的 Blob URL（clearMessages 时统一 revoke）
  var audioSecondsHint = Object.create(null); // base64 指纹 -> 本地录音时长（气泡显示用）
  var attachFiles = [];                  // UX-2：已读取的图片附件（dataUrl + 去前缀 base64）
  var attachReservedSizes = [];          // UX-2：读取中的占位尺寸（配额计算用）
  var attachSeq = 0;
  var attachReadQueue = Promise.resolve();
  var stopNoticeShown = false;           // UX-2：本回合已提示过停止原因（双信号幂等）
  var permissionFailureInTurn = false;   // UX-2：本回合发生过权限请求失败
  /* AI 形象（可选择性加载）：默认关闭；只有开启后才动态加载脚本/样式，未开启零请求 */
  var mascotModule = null;               // 已加载的 window.QidiMascot
  var mascotLoading = null;              // Promise 守门，防重复注入
  var mascotCssInjected = false;
  var protocol = window.QidiProtocol;
  var plan = window.QidiPlan;
  var questions = window.QidiQuestions;
  var steer = window.QidiSteer;
  var diffView = window.QidiDiff || null;       // I3-C：只读行级 diff 纯函数模块
  var subagent = window.QidiSubagent || null;   // I3-C：子代理通知规整模块
  var attach = window.QidiAttachments || null;  // UX-2：图片附件限制 / content 拼装纯函数
  /* ======================= Voice-1 语音纯函数（内联模块） =======================
   * 规格 docs/mobile/voice1-wechat-audio.md §4（Workstream C）。刻意内联在 app.js 内：
   * index.html 的脚本顺序是既有测试锁定的契约，新增 <script> 会破坏它（零回退要求）。
   * 这里只做纯计算（不碰 DOM / MediaRecorder / FileReader），全部可被集成测试驱动。 */
  var voiceAudio = (function () {
    var MODE_TEXT = "text";
    var MODE_AUDIO = "audio";
    var MAX_SECONDS = 60;                       // 最长录音 60 秒
    var MAX_BYTES = 25 * 1024 * 1024;           // 单条语音 25MB
    var DEFAULT_MIME = "audio/webm";
    // 优先级：opus webm → webm → mp4（Safari/iOS WebView）→ 浏览器默认
    var MIME_CANDIDATES = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"];

    function isObject(value) { return value !== null && typeof value === "object"; }

    // 只认 "text"；其余（含 null/垃圾值/"audio"）→ 默认 "audio"（发语音）
    function normalizeMode(value) { return value === MODE_TEXT ? MODE_TEXT : MODE_AUDIO; }

    // 按候选表挑 mime；isTypeSupported 缺省（老 WebView）→ "" 表示"用浏览器默认"
    function pickMimeType(isTypeSupported) {
      if (typeof isTypeSupported !== "function") return "";
      for (var i = 0; i < MIME_CANDIDATES.length; i += 1) {
        var candidate = MIME_CANDIDATES[i];
        try {
          if (isTypeSupported(candidate)) return candidate;
        } catch (e) { /* 某个候选探测抛错 → 继续下一个 */ }
      }
      return "";
    }

    function toSeconds(value) {
      var n = Number(value);
      if (!isFinite(n) || n <= 0) return 0;
      return Math.floor(n);
    }

    // 0 → "0:00"，5 → "0:05"，61 → "1:01"；负数/NaN 一律 "0:00"
    function formatDuration(seconds) {
      var total = toSeconds(seconds);
      var mm = Math.floor(total / 60);
      var ss = total % 60;
      return mm + ":" + (ss < 10 ? "0" + ss : String(ss));
    }

    // data URL → { data, mimeType }；非 base64 / 空载荷一律 null
    function decodeDataUrl(value) {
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

    // "base64 必须去掉 data:...;base64, 前缀"的唯一实现点（裸 base64 原样返回，幂等）
    function stripDataUrl(value) {
      if (typeof value !== "string") return "";
      var text = value.trim();
      if (!text) return "";
      if (text.slice(0, 5).toLowerCase() === "data:") {
        var parsed = decodeDataUrl(text);
        return parsed ? parsed.data : "";
      }
      return text;
    }

    // { data|dataUrl, mimeType } → session/prompt 的 audio content block
    function audioBlock(audio) {
      if (!isObject(audio)) return null;
      var raw = audio.data !== undefined && audio.data !== null ? audio.data : audio.dataUrl;
      var data = stripDataUrl(raw);
      if (!data) return null;
      var mimeType = typeof audio.mimeType === "string" && audio.mimeType.trim()
        ? audio.mimeType.trim()
        : DEFAULT_MIME;
      return { type: "audio", data: data, mimeType: mimeType };
    }

    // 服务端 user_message_chunk 的 content → { data, mimeType }；非 audio 一律 null
    function readAudioBlock(content) {
      if (!isObject(content)) return null;
      if (content.type !== "audio") return null;
      var data = typeof content.data === "string" ? content.data.trim() : "";
      var parsed = null;
      if (!data && typeof content.dataUrl === "string") parsed = decodeDataUrl(content.dataUrl);
      if (!data && parsed) data = parsed.data;
      if (!data) return null;
      var mimeType = typeof content.mimeType === "string" && content.mimeType.trim()
        ? content.mimeType.trim()
        : (parsed && parsed.mimeType ? parsed.mimeType : DEFAULT_MIME);
      return { data: data, mimeType: mimeType };
    }

    // 语音气泡的兜底播放源（有 Blob 能力时优先 Blob URL）
    function dataUrl(audio) {
      var block = audioBlock(audio);
      if (!block) return "";
      return "data:" + block.mimeType + ";base64," + block.data;
    }

    function byteLengthOf(chunk) {
      if (chunk === null || chunk === undefined) return 0;
      var raw = chunk.byteLength !== undefined ? chunk.byteLength : chunk.size;
      var size = Number(raw);
      return isFinite(size) && size > 0 ? size : 0;
    }

    // MediaRecorder 的 chunk 可能是 Blob（.size）或 ArrayBuffer/Uint8Array（.byteLength）
    function totalBytes(chunks) {
      var list = Array.isArray(chunks) ? chunks : [];
      var total = 0;
      for (var i = 0; i < list.length; i += 1) total += byteLengthOf(list[i]);
      return total;
    }

    function checkSize(bytes, max) {
      var limit = Number(max) > 0 ? Number(max) : MAX_BYTES;
      var size = Number(bytes);
      if (!isFinite(size) || size <= 0) {
        return { ok: false, reason: "empty", message: "没有录到声音，请重试" };
      }
      if (size > limit) {
        return {
          ok: false,
          reason: "too-large",
          message: "语音超过 " + Math.round(limit / (1024 * 1024)) + "MB 上限，已取消发送"
        };
      }
      return { ok: true, reason: "ok", message: "" };
    }

    return {
      MODE_TEXT: MODE_TEXT,
      MODE_AUDIO: MODE_AUDIO,
      MAX_SECONDS: MAX_SECONDS,
      MAX_BYTES: MAX_BYTES,
      MIME_CANDIDATES: MIME_CANDIDATES,
      DEFAULT_MIME: DEFAULT_MIME,
      normalizeMode: normalizeMode,
      pickMimeType: pickMimeType,
      formatDuration: formatDuration,
      decodeDataUrl: decodeDataUrl,
      stripDataUrl: stripDataUrl,
      audioBlock: audioBlock,
      readAudioBlock: readAudioBlock,
      dataUrl: dataUrl,
      totalBytes: totalBytes,
      checkSize: checkSize
    };
  })();
  var interjections = Object.create(null); // interjectionId -> 本地纠偏记录
  var interactionRouter = new window.QidiInteractions();
  var replayDedup = new protocol.ReplayDedup();
  var cursorStore = new protocol.CursorStore({ prefix: LS.cursorPrefix });
  var lastEventId = null;
  var loadingSessionId = null;
  var sessionLoadEpoch = 0;
  var loadReplayActive = false;
  var loadRebuilt = false;

  /* ======================== cursor / replay 状态 ======================== */
  function readCursor(sessionId) {
    return sessionId ? cursorStore.get(sessionId) : null;
  }

  function rememberEventCursor(sessionId, eventId) {
    if (!sessionId || !eventId) return;
    lastEventId = eventId;
    cursorStore.set(sessionId, eventId);
  }

  function resetReplayState() {
    replayDedup.reset();
    loadingSessionId = null;
    loadReplayActive = false;
    loadRebuilt = false;
  }

  // cwdOverride：可选，缺省仍用连接时的 conn.cwd（现有调用行为不变）。
  // I3-B2 fork 路径用它把 session/load 钉到父会话真实 cwd，避免用到 conn.cwd。
  function prepareSessionLoad(sessionId, retainDom, cwdOverride) {
    setSessionLoading(true);
    resetModeState();
    loadingSessionId = sessionId;
    loadReplayActive = false;
    loadRebuilt = false;
    lastEventId = retainDom ? readCursor(sessionId) : null;
    replayDedup.reset();
    // Seed the highwater so a tail that redundantly includes the cursor event
    // cannot append the same update twice.
    if (lastEventId) replayDedup.accept(lastEventId, false);
    if (!lastEventId) {
      resetTurnRefs();
      clearMessages();
    }
    loadReplayActive = true;
    loadRebuilt = !lastEventId;

    var cwd = (typeof cwdOverride === "string" && cwdOverride) ? cwdOverride : (conn ? conn.cwd : "");
    var params = { sessionId: sessionId, cwd: cwd, mcpServers: [] };
    var meta = {};
    if (lastEventId) meta.cursor = lastEventId;
    if (autoApproveEnabled()) meta.yoloMode = true;
    if (Object.keys(meta).length) params._meta = meta;
    return params;
  }

  function finishSessionLoad() {
    setSessionLoading(false);
    loadingSessionId = null;
    loadReplayActive = false;
    loadRebuilt = false;
    cursorStore.flush();
  }

  function failSessionLoad(sessionId) {
    finishSessionLoad();
    resetReplayState();
    lastEventId = null;
    if (sessionId) cursorStore.delete(sessionId);
  }

  function setSessionLoading(on) {
    var view = $("view-chat");
    if (!view || !view.classList) return;
    if (on) view.classList.add("session-loading");
    else view.classList.remove("session-loading");
  }

  /* UX-1：给可能永久挂起的 Promise 加超时；原 Promise 仍会完成，调用方用 epoch 忽略迟到结果。 */
  function withTimeout(promise, ms, tag) {
    return new Promise(function (resolve, reject) {
      var settled = false;
      var timer = setTimeout(function () {
        if (settled) return;
        settled = true;
        reject({ kind: tag || "timeout" });
      }, ms);
      promise.then(function (value) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(value);
      }, function (err) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(err);
      });
    });
  }

  interactionRouter.register("session/request_permission", handlePermissionRequest);
  interactionRouter.register("x.ai/exit_plan_mode", handlePlanApprovalRequest);
  interactionRouter.register("x.ai/ask_user_question", handleQuestionRequest);

  /* ============================ Plan Mode 状态 ============================ */
  function setModeUi(modeId) {
    currentModeId = modeId === undefined || modeId === null || modeId === "" ? "default" : String(modeId);
    var isPlan = currentModeId === "plan";
    var chip = $("mode-chip");
    chip.textContent = plan.modeLabel(currentModeId);
    chip.setAttribute("aria-pressed", isPlan ? "true" : "false");
    chip.classList.toggle("plan", isPlan);
    $("plan-mode-banner").classList.toggle("hidden", !isPlan);
  }

  function updateModeChipPending() {
    var chip = $("mode-chip");
    chip.disabled = modeRequestPending;
    chip.setAttribute("aria-busy", modeRequestPending ? "true" : "false");
  }

  function clearModeRequestTimeout(modeRequest) {
    if (!modeRequest || modeRequest.timeoutId === undefined || modeRequest.timeoutId === null) return;
    clearTimeout(modeRequest.timeoutId);
    modeRequest.timeoutId = null;
  }

  function resetModeState() {
    clearModeRequestTimeout(activeModeRequest);
    activeModeRequest = null;
    modeRequestPending = false;
    setModeUi("default");
    updateModeChipPending();
  }

  function settleModeRequest(modeRequest) {
    clearModeRequestTimeout(modeRequest);
    if (activeModeRequest !== modeRequest) return;
    activeModeRequest = null;
    modeRequestPending = false;
    updateModeChipPending();
  }

  function onModeRequestTimeout(modeRequest) {
    if (activeModeRequest !== modeRequest) return;
    settleModeRequest(modeRequest);
    setModeUi(modeRequest.previousModeId);
    toast("切换模式超时（10 秒），已恢复原模式");
  }

  function onCurrentModeUpdate(update) {
    if (!update || update.currentModeId === undefined || update.currentModeId === null || update.currentModeId === "") return;
    setModeUi(update.currentModeId);
    // 对应模式的服务端通知是权威状态；若它到达在 RPC 应答前，后续旧应答不得再覆盖或回滚它。
    if (activeModeRequest && currentModeId === activeModeRequest.modeId) settleModeRequest(activeModeRequest);
  }

  function onModeChipClick() {
    if (!sessionId || modeRequestPending) return;
    var modeRequest = {
      sessionId: sessionId,
      previousModeId: currentModeId,
      modeId: plan.nextMode(currentModeId),
      timeoutId: null
    };
    activeModeRequest = modeRequest;
    modeRequestPending = true;
    updateModeChipPending();
    setModeUi(modeRequest.modeId); // 乐观更新，失败时回滚
    modeRequest.timeoutId = setTimeout(function () {
      onModeRequestTimeout(modeRequest);
    }, MODE_REQUEST_TIMEOUT_MS);
    request("session/set_mode", { sessionId: modeRequest.sessionId, modeId: modeRequest.modeId })
      .then(function () {
        if (activeModeRequest !== modeRequest) return;
        settleModeRequest(modeRequest);
        setModeUi(modeRequest.modeId);
      })
      .catch(function (err) {
        if (activeModeRequest !== modeRequest) return;
        settleModeRequest(modeRequest);
        setModeUi(modeRequest.previousModeId);
        toast("切换模式失败：" + errorText(err));
      });
  }

  /* ============================ 模型切换状态 ============================ */
  function normalizeModelInfo(raw) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
    var modelId = typeof raw.modelId === "string" ? raw.modelId : "";
    if (!modelId) return null;
    var normalized = {
      modelId: modelId,
      name: (typeof raw.name === "string" && raw.name) ? raw.name : modelId
    };
    if (typeof raw.description === "string") normalized.description = raw.description;
    if (raw._meta && typeof raw._meta === "object" && !Array.isArray(raw._meta)) {
      normalized.meta = raw._meta;
    }
    return normalized;
  }

  function normalizeModelState(raw) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
    var availableModels = [];
    var seen = Object.create(null);
    if (Array.isArray(raw.availableModels)) {
      raw.availableModels.forEach(function (item) {
        var normalized = normalizeModelInfo(item);
        if (!normalized || seen[normalized.modelId]) return;
        seen[normalized.modelId] = true;
        availableModels.push(normalized);
      });
    }
    return {
      currentModelId: (typeof raw.currentModelId === "string" && raw.currentModelId) ? raw.currentModelId : null,
      availableModels: availableModels
    };
  }

  function findModel(modelId) {
    for (var i = 0; i < modelState.availableModels.length; i += 1) {
      if (modelState.availableModels[i].modelId === modelId) return modelState.availableModels[i];
    }
    return null;
  }

  function currentModelLabel() {
    var current = findModel(modelState.currentModelId);
    return current ? current.name : (modelState.currentModelId || "选择模型");
  }

  function updateModelControls() {
    var chip = $("model-chip");
    var hasModels = modelState.availableModels.length > 0;
    chip.classList.toggle("hidden", !hasModels);
    chip.disabled = !hasModels || !sessionId || modelRequestPending;
    chip.setAttribute("aria-busy", modelRequestPending ? "true" : "false");
    var options = $("model-options");
    if (options) {
      options.setAttribute("aria-busy", modelRequestPending ? "true" : "false");
      Array.prototype.forEach.call(options.children, function (button) {
        button.disabled = !sessionId || modelRequestPending;
      });
    }
    var reasoningOptions = $("reasoning-options");
    if (reasoningOptions) {
      reasoningOptions.setAttribute("aria-busy", modelRequestPending ? "true" : "false");
      Array.prototype.forEach.call(reasoningOptions.children, function (button) {
        button.disabled = !sessionId || modelRequestPending;
      });
    }
  }

  function renderModelOptions() {
    var box = $("model-options");
    box.innerHTML = "";
    if (!modelState.availableModels.length) {
      box.appendChild(el("div", "model-empty", "暂无可选模型"));
      updateModelControls();
      return;
    }
    modelState.availableModels.forEach(function (model) {
      var selected = model.modelId === modelState.currentModelId;
      var button = el("button", "model-option" + (selected ? " selected" : ""));
      button.type = "button";
      button.setAttribute("data-model-id", model.modelId);
      button.setAttribute("aria-pressed", selected ? "true" : "false");
      button.appendChild(el("span", "model-option-name", model.name));
      if (model.description !== undefined) {
        button.appendChild(el("span", "model-option-description", model.description));
      }
      on(button, "click", function () { selectModel(model.modelId); });
      box.appendChild(button);
    });
    updateModelControls();
  }

  function normalizeSessionConfig(meta) {
    var config = meta && meta["x.ai/sessionConfig"];
    var rawOptions = config && Array.isArray(config.options) ? config.options : [];
    var options = [];
    var seen = Object.create(null);
    rawOptions.forEach(function (item) {
      if (!item || typeof item !== "object" || item.category !== "mode") return;
      var id = typeof item.id === "string" ? item.id : "";
      var label = typeof item.label === "string" ? item.label : "";
      if (!id || !label || seen[id]) return;
      var option = { id: id, value: id, label: label, selected: item.selected === true };
      if (typeof item.description === "string") option.description = item.description;
      seen[id] = true;
      options.push(option);
    });
    return options;
  }

  function normalizeModelReasoningOptions(meta) {
    if (!meta || meta.supportsReasoningEffort !== true || !Array.isArray(meta.reasoningEfforts)) return [];
    var options = [];
    var seen = Object.create(null);
    meta.reasoningEfforts.forEach(function (item) {
      if (!item || typeof item !== "object") return;
      var value = typeof item.value === "string" ? item.value : "";
      if (!value || seen[value]) return;
      var optionId = (typeof item.id === "string" && item.id) ? item.id : value;
      var label = (typeof item.label === "string" && item.label) ? item.label : optionId;
      var option = { id: optionId, value: value, label: label, selected: item.default === true };
      if (typeof item.description === "string") option.description = item.description;
      seen[value] = true;
      options.push(option);
    });
    return options;
  }

  function modelReasoningEffortFromMeta(meta, options) {
    if (!options.length) return null;
    if (meta && typeof meta.reasoningEffort === "string" && meta.reasoningEffort) {
      return meta.reasoningEffort;
    }
    for (var i = 0; i < options.length; i += 1) {
      if (options[i].selected) return options[i].value;
    }
    return null;
  }

  function clearReasoningState() {
    modelReasoningOptions = [];
    modelReasoningEffort = null;
  }

  function applyReasoningFromModelInfo(modelInfo) {
    var meta = modelInfo && modelInfo.meta;
    modelReasoningOptions = normalizeModelReasoningOptions(meta);
    modelReasoningEffort = modelReasoningEffortFromMeta(meta, modelReasoningOptions);
  }

  function upsertModelInfo(modelInfo) {
    var normalized = normalizeModelInfo(modelInfo);
    if (!normalized) return null;
    for (var i = 0; i < modelState.availableModels.length; i += 1) {
      if (modelState.availableModels[i].modelId === normalized.modelId) {
        modelState.availableModels[i] = normalized;
        return normalized;
      }
    }
    modelState.availableModels.push(normalized);
    return normalized;
  }

  function renderReasoningOptions() {
    var section = $("reasoning-section");
    var box = $("reasoning-options");
    box.innerHTML = "";
    var hasOptions = modelReasoningOptions.length > 0;
    section.classList.toggle("hidden", !hasOptions);
    if (!hasOptions) {
      updateModelControls();
      return;
    }
    modelReasoningOptions.forEach(function (option) {
      var selected = option.value === modelReasoningEffort;
      var button = el("button", "reasoning-option" + (selected ? " selected" : ""));
      button.type = "button";
      button.setAttribute("data-effort-id", option.id);
      button.setAttribute("data-effort-value", option.value);
      button.setAttribute("aria-pressed", selected ? "true" : "false");
      button.appendChild(el("span", "reasoning-option-name", option.label));
      if (option.description !== undefined) {
        button.appendChild(el("span", "reasoning-option-description", option.description));
      }
      on(button, "click", function () { selectReasoningEffort(option.value); });
      box.appendChild(button);
    });
    updateModelControls();
  }

  function renderModelState() {
    var chip = $("model-chip");
    chip.textContent = currentModelLabel();
    chip.setAttribute("aria-label", "当前模型：" + currentModelLabel() + "，点击选择模型");
    renderModelOptions();
    renderReasoningOptions();
  }

  function applySessionConfig(meta) {
    modelStateVersion += 1;
    modelReasoningOptions = normalizeSessionConfig(meta);
    var currentModel = findModel(modelState.currentModelId);
    var modelOptions = normalizeModelReasoningOptions(currentModel && currentModel.meta);
    modelReasoningOptions.forEach(function (option) {
      for (var i = 0; i < modelOptions.length; i += 1) {
        if (modelOptions[i].id === option.id || modelOptions[i].value === option.id) {
          option.value = modelOptions[i].value;
          break;
        }
      }
    });
    if (modelReasoningOptions.length) {
      modelReasoningEffort = null;
      modelReasoningOptions.forEach(function (option) {
        if (option.selected) modelReasoningEffort = option.value;
      });
    } else {
      applyReasoningFromModelInfo(findModel(modelState.currentModelId));
    }
    renderModelState();
  }

  function applyModelState(raw) {
    var normalized = normalizeModelState(raw);
    if (!normalized) return false;
    modelStateVersion += 1;
    var changed = modelState.currentModelId !== normalized.currentModelId;
    modelState = normalized;
    if (changed) applyReasoningFromModelInfo(findModel(modelState.currentModelId));
    renderModelState();
    return true;
  }

  function closeModelSheet() {
    $("model-sheet").classList.add("hidden");
    $("model-chip").setAttribute("aria-expanded", "false");
  }

  function resetModelState() {
    modelStateVersion += 1;
    activeModelRequest = null;
    modelRequestPending = false;
    modelState = { currentModelId: null, availableModels: [] };
    modelReasoningEffort = null;
    modelReasoningOptions = [];
    closeModelSheet();
    renderModelState();
  }

  function settleModelRequest(modelRequest) {
    if (activeModelRequest !== modelRequest) return;
    activeModelRequest = null;
    modelRequestPending = false;
    updateModelControls();
  }

  function onModelChipClick() {
    if (!sessionId || modelRequestPending || !modelState.availableModels.length) return;
    renderModelOptions();
    $("model-sheet").classList.remove("hidden");
    $("model-chip").setAttribute("aria-expanded", "true");
  }

  function selectModel(modelId) {
    if (!sessionId || modelRequestPending) return;
    var model = findModel(modelId);
    if (!model) return;
    if (modelId === modelState.currentModelId) { closeModelSheet(); return; }
    if (!ws || ws.readyState !== 1 /* OPEN */) {
      toast("连接未就绪，无法切换模型");
      return;
    }

    var modelRequest = { kind: "model", sessionId: sessionId, modelId: modelId, requestVersion: modelStateVersion };
    activeModelRequest = modelRequest;
    modelRequestPending = true;
    updateModelControls();
    request("session/set_model", { sessionId: modelRequest.sessionId, modelId: modelRequest.modelId })
      .then(function (result) {
        if (activeModelRequest !== modelRequest) return;
        settleModelRequest(modelRequest);
        closeModelSheet();
        if (String(sessionId) !== String(modelRequest.sessionId) ||
            modelStateVersion !== modelRequest.requestVersion) return;
        var responseModel = normalizeModelInfo(result && result.meta && result.meta.model);
        if (responseModel && responseModel.modelId !== modelRequest.modelId) responseModel = null;
        if (responseModel) upsertModelInfo(responseModel);
        var changed = modelState.currentModelId !== modelRequest.modelId;
        modelState.currentModelId = modelRequest.modelId;
        if (changed || responseModel) {
          applyReasoningFromModelInfo(responseModel || findModel(modelRequest.modelId));
        }
        renderModelState();
      })
      .catch(function (err) {
        if (activeModelRequest !== modelRequest) return;
        settleModelRequest(modelRequest);
        closeModelSheet();
        if (String(sessionId) !== String(modelRequest.sessionId) ||
            modelStateVersion !== modelRequest.requestVersion) return;
        renderModelState();
        toast("切换模型失败：" + errorText(err));
      });
  }

  function selectReasoningEffort(effortId) {
    if (!sessionId || modelRequestPending) return;
    var option = null;
    for (var i = 0; i < modelReasoningOptions.length; i += 1) {
      if (modelReasoningOptions[i].value === effortId) { option = modelReasoningOptions[i]; break; }
    }
    if (!option) return;
    if (effortId === modelReasoningEffort) { closeModelSheet(); return; }
    if (!ws || ws.readyState !== 1 /* OPEN */) {
      toast("连接未就绪，无法切换推理强度");
      return;
    }

    var modelRequest = {
      kind: "effort",
      sessionId: sessionId,
      modelId: modelState.currentModelId,
      effortId: effortId,
      requestVersion: modelStateVersion
    };
    activeModelRequest = modelRequest;
    modelRequestPending = true;
    updateModelControls();
    request("session/set_model", {
      sessionId: modelRequest.sessionId,
      modelId: modelRequest.modelId,
      _meta: { reasoningEffort: modelRequest.effortId }
    })
      .then(function () {
        if (activeModelRequest !== modelRequest) return;
        settleModelRequest(modelRequest);
        closeModelSheet();
        if (String(sessionId) !== String(modelRequest.sessionId) ||
            modelStateVersion !== modelRequest.requestVersion) return;
        modelReasoningEffort = modelRequest.effortId;
        renderModelState();
      })
      .catch(function (err) {
        if (activeModelRequest !== modelRequest) return;
        settleModelRequest(modelRequest);
        closeModelSheet();
        if (String(sessionId) !== String(modelRequest.sessionId) ||
            modelStateVersion !== modelRequest.requestVersion) return;
        renderModelState();
        toast("切换推理强度失败：" + errorText(err));
      });
  }

  function onModelChanged(params, update) {
    var updatedSessionId = params && params.sessionId;
    if (updatedSessionId === undefined || updatedSessionId === null) updatedSessionId = params && params.session_id;
    if (updatedSessionId === undefined || updatedSessionId === null || sessionId === null) return;
    if (String(updatedSessionId) !== String(sessionId)) return;
    if (!update || typeof update.model_id !== "string" || !update.model_id) return;

    modelStateVersion += 1;
    var changed = modelState.currentModelId !== update.model_id;
    var nextModel = findModel(update.model_id);
    modelState.currentModelId = update.model_id;
    if (changed) {
      if (nextModel) applyReasoningFromModelInfo(nextModel);
      else clearReasoningState();
    }
    var hasReasoningEffort = Object.prototype.hasOwnProperty.call(update, "reasoning_effort");
    if (hasReasoningEffort) {
      modelReasoningEffort = modelReasoningOptions.length
        ? (update.reasoning_effort == null ? null : String(update.reasoning_effort))
        : null;
    }
    if (activeModelRequest && String(activeModelRequest.sessionId) === String(sessionId) &&
        activeModelRequest.modelId === update.model_id &&
        (activeModelRequest.kind !== "effort" ||
          (hasReasoningEffort && modelReasoningEffort === activeModelRequest.effortId))) {
      settleModelRequest(activeModelRequest);
      closeModelSheet();
    }
    renderModelState();
  }

  /* ============================ 发送与请求 ============================ */
  function nextId() { clientReqId += 1; return clientReqId; }

  function sendRaw(obj) {
    if (ws && ws.readyState === 1 /* OPEN */) {
      ws.send(JSON.stringify(obj)); // 单行 JSON == 单条 WS text 帧
    } else {
      console.debug("[qidiiphone] socket 未就绪，丢弃消息：", obj);
    }
  }

  // 客户端主动请求：分配递增 id，按 id 匹配响应
  function request(method, params) {
    return new Promise(function (resolve, reject) {
      var id = nextId();
      pending[id] = function (msg) {
        if (msg.error) reject(msg.error);
        else resolve(msg.result);
      };
      sendRaw({ jsonrpc: "2.0", id: id, method: method, params: params });
    });
  }

  function errorText(err) {
    if (err == null) return "未知错误";
    if (typeof err === "string") return err;
    if (err.message) return err.message;
    if (err.data != null) return typeof err.data === "string" ? err.data : JSON.stringify(err.data);
    return JSON.stringify(err);
  }

  // auth_required（PC 端 qidi 未登录）识别：容错匹配错误码/文案/数据
  function isAuthRequired(err) {
    try { return /auth_required/i.test(JSON.stringify(err)); } catch (e) { return false; }
  }

  /* ============================ 连接生命周期 ============================ */
  function startSocket(isReconnect) {
    intentionalClose = false;
    resetSessionList();
    resetModelState();
    var sep = conn.url.indexOf("?") >= 0 ? "&" : "?";
    var full = conn.url + sep + KEY_PARAM + "=" + encodeURIComponent(conn.secret);
    var socket;
    try {
      socket = new WebSocket(full);
    } catch (e) {
      if (isReconnect) startReconnect();
      else showConnectError("无法创建 WebSocket 连接：" + e.message);
      return;
    }
    ws = socket;
    socket.onopen = function () { onSocketOpen(isReconnect); };
    socket.onmessage = function (ev) { onSocketMessage(ev); };
    socket.onerror = function (ev) { console.debug("[qidiiphone] WebSocket error", ev); };
    socket.onclose = function (ev) { onSocketClose(ev, isReconnect); };
  }

  function onSocketOpen(isReconnect) {
    hideBanner();
    hideConnectError();
    // 注意：不在此处重置 reconnectCount——只有会话真正就绪（onSessionReady）才算一轮成功，
    // 否则"WS 能连上但 initialize 一直超时"会让退避计数永远归零、无法收敛到 5 轮上限。
    handshake(isReconnect);
  }

  function onSocketClose(ev, isReconnect) {
    if (intentionalClose) return; // 主动断开不触发重连
    notifyMascot({ type: "connection_lost" });
    if (!everConnected) {
      // 首次连接失败：页内红字，保留输入
      showConnectError("连接失败：请检查 —— ① 服务器地址是否正确（含端口与 /ws 路径）；② 访问密钥是否与 --secret 一致；③ 电脑防火墙是否放行该端口。可能原因：地址不对 / 密钥不对 / 防火墙拦截。");
      return;
    }
    enterReconnectFlow();
  }

  // 握手：initialize →（session/load 恢复 或 session/new 新建）
  function handshake(isReconnect) {
    clearInitTimer();
    initTimer = setTimeout(onInitTimeout, INIT_TIMEOUT_MS); // P11
    request("initialize", {
      protocolVersion: PROTOCOL_VERSION,
      clientCapabilities: {},
      _meta: {
        qidiMobile: {
          capabilities: {
            planMode: true,
            askUserQuestion: true,
            interject: true,
            modelSwitch: true,
            sessionList: true
          }
        }
      }
    })
      .then(function (result) {
        clearInitTimer();
        loadSessionSupported = !!(result && result.agentCapabilities && result.agentCapabilities.loadSession);
        applyModelState(result && result.meta && result.meta.modelState);
        // UX-1：resume 默认开启（null 也视为开启），只有用户显式关掉（"0"）才不恢复。
        var storedId = load(LS.resume) !== "0" ? load(LS.sessionId) : null;
        if (storedId && loadSessionSupported) {
          // P2 会话恢复：三字段全部必填；响应不含 sessionId，沿用请求时的 id。
          // replay 历史通知会先于 load 响应到达，sessionId 已就绪 → 直接渲染。
          var retainDom = sessionId && String(sessionId) === String(storedId);
          if (!retainDom) resetModelState();
          sessionId = storedId;
          updateHeader();
          var loadEpoch = ++sessionLoadEpoch;
          var loadPromise = request("session/load", prepareSessionLoad(storedId, retainDom))
            .then(function (loadResult) {
              if (loadEpoch !== sessionLoadEpoch) return { abandoned: true };
              applyModelState(loadResult && loadResult.models);
              applySessionConfig(loadResult && loadResult._meta);
              finishSessionLoad();
              return { sessionId: storedId, fresh: false };
            })
            .catch(function (err) {
              if (loadEpoch !== sessionLoadEpoch) return { abandoned: true };
              failSessionLoad(storedId);
              drop(LS.sessionId); // load 失败 → 清掉已存 id，转 P3 新建
              console.debug("[qidiiphone] session/load 失败，改新建会话：", errorText(err));
              return newSession().then(function (sess) { sess.loadFallback = true; return sess; });
            });
          return withTimeout(loadPromise, SESSION_LOAD_TIMEOUT_MS, "session-load-timeout")
            .catch(function (err) {
              if (!err || err.kind !== "session-load-timeout") throw err;
              sessionLoadEpoch += 1;
              setSessionLoading(false);
              drop(LS.sessionId);
              console.debug("[qidiiphone] session/load 超时，改新建会话");
              return newSession().then(function (sess) { sess.loadFallback = true; return sess; });
            });
        }
        return newSession(); // P3
      })
      .then(function (sess) {
        sessionId = sess.sessionId;
        store(LS.sessionId, sessionId);
        onSessionReady(isReconnect, sess.fresh);
        if (sess && sess.loadFallback) {
          addSystem("上次会话恢复超时，已新建会话；可在会话列表重新打开。");
        }
      })
      .catch(function (err) { onHandshakeFail(err, isReconnect); });
  }

  function sessionNewParams() {
    var params = { cwd: conn.cwd, mcpServers: [] };
    if (autoApproveEnabled()) params._meta = { yoloMode: true };
    return params;
  }

  // P3 session/new；失败时区分 auth_required（PC 未登录）与 cwd 无效
  function newSession() {
    resetModeState();
    return request("session/new", sessionNewParams())
      .then(function (result) {
        if (!result || !result.sessionId) throw { kind: "protocol", error: "服务端未返回 sessionId" };
        applyModelState(result.models);
        applySessionConfig(result._meta);
        return { sessionId: result.sessionId, fresh: true };
      })
      .catch(function (err) {
        if (err && err.kind) throw err;
        if (isAuthRequired(err)) throw { kind: "auth", error: err };
        throw { kind: "cwd", error: err }; // 多为 cwd 无效
      });
  }

  function onSessionReady(isReconnect, fresh) {
    setSessionLoading(false);
    connected = true;
    everConnected = true;
    reconnectCount = 0;
    notifyMascot({ type: "connection_ready" });
    // UX-1：连上就算"自动连接可用"，并默认允许自动恢复上次会话
    store(LS.autoConnect, "1");
    store(LS.resume, "1");
    setConnectBusy(false);
    hideBanner();
    hideConnectError();
    updateHeader();
    setTurnState("idle");
    showView("chat");
    if (fresh) {
      // 全新会话：消息区属于另一个会话，清空
      resetTurnRefs();
      resetReplayState();
      lastEventId = null;
      cursorStore.delete(sessionId);
      clearPermQueue();
      clearMessages();
      setHeaderTitle("");
      if (isReconnect) addSystem("已重新连接（服务端已无可恢复的历史，已新建会话）");
    }
    // 非 fresh（session/load 恢复）时：replay 历史已流式渲染进消息区，不得清空
    rememberSession(sessionId, fresh);
    // UX-3：会话真正就绪才开启后台保活（重连成功同样要走一遍，服务可能已被系统回收）
    setBackgroundKeepAlive(true);
    // 自动批准：恢复连接后重新同步一次当前会话的 yolo 状态（会话可能是旧会话或刚新建）
    if (autoApproveEnabled()) notifyAutoApprove(true);
    // I3-C：重连后子代理卡可能停在"运行中"（replay 未必含 finished）→ 用 list_running 对账
    if (isReconnect) reconcileSubagents();
  }

  // ===== 历史会话（本地记录，最多 20 条） =====
  function readHistory() {
    var list = [];
    try { list = JSON.parse(localStorage.getItem(LS.history) || "[]"); } catch (e) { list = []; }
    return Array.isArray(list) ? list : [];
  }
  function writeHistory(list) { store(LS.history, JSON.stringify(list.slice(0, 20))); }
  function rememberSession(id, isNew) {
    if (!id) return;
    var list = readHistory();
    var cur = null;
    list = list.filter(function (x) { if (x && String(x.id) === String(id)) { cur = x; return false; } return true; });
    list.unshift({
      id: String(id),
      t: (cur && !isNew) ? (cur.t || Date.now()) : Date.now(),
      cwd: conn ? conn.cwd : "",
      title: (cur && cur.title) || ""
    });
    writeHistory(list);
  }
  function setSessionTitle(id, title) {
    if (!id || !title) return;
    var list = readHistory(), hit = false;
    list.forEach(function (x) {
      if (x && String(x.id) === String(id) && !x.title) { x.title = String(title).slice(0, 30); hit = true; }
    });
    if (hit) writeHistory(list);
  }

  function onHandshakeFail(err, isReconnect) {
    clearInitTimer();
    setConnectBusy(false); // UX-1：握手失败不能把"连接"按钮永久锁在 busy
    var msg = errorText(err && err.error ? err.error : err);
    if (isReconnect) { enterReconnectFlow(); return; }
    if (err && err.kind === "auth") {
      toast("PC 端 qidi 未登录，请先在电脑上完成登录");
    } else if (err && err.kind === "cwd") {
      toast("项目路径无效（cwd 被服务端拒绝）：" + msg);
    } else if (conn) {
      showConnectError("连接失败：" + msg + "。可能原因：地址不对 / 密钥不对 / 服务端未启动 / 防火墙拦截。");
    }
    closeSocket(true);
    showView("connect");
  }

  function closeSocket(intentional) {
    intentionalClose = !!intentional;
    clearInitTimer();
    if (reconnectTimer) { clearTimeout(reconnectTimer); reconnectTimer = null; }
    if (ws) { try { ws.close(); } catch (e) { /* ignore */ } ws = null; }
    pending = {};   // 丢弃在途请求，避免旧链路上的回调串扰
    settlePendingInterjections();
    settleSubagentStops(); // I3-C：复位"停止中…"按钮（卡片保留，重连后对账）
    cursorStore.flush();
    clearPermQueue();
    resetModeState();
    resetModelState();
    resetSessionList();
    resetReplayState();
    lastEventId = null;
    connected = false;
  }

  // P11：initialize 15s 无响应 → 断开并走重连流程
  function onInitTimeout() {
    initTimer = null;
    console.debug("[qidiiphone] initialize 15s 无响应，断开并进入重连流程");
    everConnected = true; // 让随后的 onclose 走 P9 重连分支而非首连失败分支
    closeSocket(false);
  }
  function clearInitTimer() { if (initTimer) { clearTimeout(initTimer); initTimer = null; } }

  // P9 重连入口：清空权限队列、保证横幅可见、启动退避重试
  function enterReconnectFlow() {
    cursorStore.flush();
    settlePendingInterjections();
    clearPermQueue();
    resetModeState();
    resetModelState();
    resetSessionList();
    everConnected = true;
    showView(sessionId ? "chat" : "list");
    startReconnect();
  }

  // P9 重连：退避 [1,2,4,8,16] 秒，失败达 5 次转手动重试
  function startReconnect() {
    if (intentionalClose) return;
    settlePendingInterjections();
    clearPermQueue(); // 断线时清空权限弹窗队列（P7）
    resetModeState();
    resetModelState();
    resetSessionList();
    reconnectCount += 1;
    if (reconnectCount > MAX_RECONNECT) {
      setConnectBusy(false); // UX-1：重连放弃后放开"连接"按钮
      showBanner("重连失败（已尝试 " + MAX_RECONNECT + " 次），请检查网络后手动重试", true);
      return;
    }
    showBanner("连接已断开，重连中… 第 " + reconnectCount + " 次", false);
    var wait = RECONNECT_DELAYS[reconnectCount - 1] || 16;
    reconnectTimer = setTimeout(function () {
      reconnectTimer = null;
      if (intentionalClose) return;
      startSocket(true);
    }, wait * 1000);
  }

  /* ==================== UX-3 后台保活（原生桥优先） ====================
   * Android 契约（规格 §1.1）：
   *   window.QidiBackground.start();   // 已连接 / 正在保持会话
   *   window.QidiBackground.stop();    // 用户主动断开
   * 只有"会话就绪"才 start、"用户主动断开"才 stop；网络断开/重连期间不动它
   * （前台服务继续保活，回来才有 socket 可复用）。没有桥 = no-op，
   * 桥抛异常只记调试日志——保活失败绝不影响连接状态机。 */

  function backgroundBridge() {
    try { return window.QidiBackground || null; } catch (e) { return null; }
  }

  function setBackgroundKeepAlive(on) {
    var bridge = backgroundBridge();
    if (!bridge) return;
    var method = on ? "start" : "stop";
    try {
      if (typeof bridge[method] === "function") bridge[method]();
    } catch (e) {
      console.debug("[qidiiphone] QidiBackground." + method + " 调用失败：", e);
    }
  }

  /* ============================ 消息分派 ============================ */
  function onSocketMessage(ev) {
    var msg;
    try { msg = JSON.parse(ev.data); }
    catch (e) { console.debug("[qidiiphone] 无法解析的帧，忽略：", ev.data); return; }
    if (msg == null || typeof msg !== "object") { console.debug("[qidiiphone] 非法消息，忽略：", msg); return; }

    var kind = protocol.classifyMessage(msg);
    if (kind === "request") { handleReverseRequest(msg); return; }
    if (kind === "notification") { handleNotification(msg); return; }
    if (kind === "response") { handleResponse(msg); return; }
    // P10：既非响应也非已知通知 → 忽略 + console.debug
    console.debug("[qidiiphone] 未知消息，忽略：", msg);
  }

  function handleResponse(msg) {
    var cb = pending[msg.id];
    if (cb) { delete pending[msg.id]; cb(msg); }
    else console.debug("[qidiiphone] 收到无主响应，忽略 id=", msg.id);
  }

  function handleNotification(msg) {
    var normalized = protocol.normalizeNotification(msg);
    if (!normalized) {
      console.debug("[qidiiphone] 未识别通知，忽略：", msg.method);
      return;
    }
    if (normalized.method === "x.ai/session/interjection") {
      handleInterjectionBroadcast(normalized.params);
      return;
    }
    if (normalized.method === "session/update" || normalized.method === "x.ai/session/update" ||
        normalized.method === "x.ai/session_notification") {
      handleUpdate(normalized.params);
      return;
    }
    // P10：纯通知（无 id）未识别 → 忽略，不报错
    console.debug("[qidiiphone] 未识别通知，忽略：", normalized.method);
  }

  function handleReverseRequest(msg) {
    if (interactionRouter.route(msg)) return;
    // P10 硬规则：任何带 id 的未识别方法必须回 -32601，否则 agent 侧永久挂起
    sendRaw({ jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: "Method not found" } });
  }

  function eventSessionId(params) {
    if (params && params.sessionId != null) return String(params.sessionId);
    if (params && params.session_id != null) return String(params.session_id);
    return loadingSessionId || sessionId;
  }

  function acceptSessionEvent(params) {
    var meta = protocol.extractEventMeta(params);
    var decision = replayDedup.accept(meta.eventId, meta.isReplay);

    // A stale cursor can make the server fall back to a full replay whose first
    // sequence is below the old in-memory high-water mark. Rebuild once, then
    // replay through a clean dedup state.
    if (!decision.accept && meta.isReplay && loadReplayActive && !loadRebuilt) {
      resetTurnRefs();
      clearMessages();
      replayDedup.reset();
      loadRebuilt = true;
      decision = replayDedup.accept(meta.eventId, meta.isReplay);
    }
    if (!decision.accept) return false;

    if (decision.rebuild && loadReplayActive && !loadRebuilt) {
      resetTurnRefs();
      clearMessages();
      replayDedup.reset();
      loadRebuilt = true;
      decision = replayDedup.accept(meta.eventId, meta.isReplay);
      if (!decision.accept) return false;
    }

    if (meta.eventId) {
      var id = eventSessionId(params);
      if (id) rememberEventCursor(id, meta.eventId);
    }
    return true;
  }

  // P6 session/update（ACP 与 x.ai/session/update 共用）
  function handleUpdate(params) {
    if (!acceptSessionEvent(params)) return;
    var update = params.update;
    if (!update || typeof update !== "object") return;
    if (update.sessionUpdate === "interaction_resolved") {
      var resolvedId = update.tool_call_id;
      if (resolvedId === undefined || resolvedId === null || resolvedId === "") resolvedId = update.toolCallId;
      if (resolvedId !== undefined && resolvedId !== null && resolvedId !== "") {
        interactionRouter.resolve(String(resolvedId));
      }
      return;
    }
    // I3-C 会话事件分流（修既有缺陷：serve relay 会把所有会话的引用都转发给本连接，
    // 子会话的 tool_call / 消息曾直接灌进主转写）。去重之后、switch 之前统一分派。
    var target = sessionUpdateTarget(params, update);
    if (target === "subagent") { routeSubagentSessionUpdate(params, update); return; }
    if (target === "drop") return;

    switch (update.sessionUpdate) {
      case "user_message_chunk": return onUserMessageChunk(update);
      case "agent_message_chunk": return onMessageChunk(update);
      case "agent_thought_chunk": return onThoughtChunk(update);
      case "tool_call": return onToolCall(update);
      case "tool_call_update": return onToolCallUpdate(update);
      case "plan": return onPlan(update);
      case "session_info_update": return onSessionInfoUpdate(update);
      case "current_mode_update": return onCurrentModeUpdate(update);
      case "model_changed": return onModelChanged(params, update);
      case "turn_completed": return onTurnCompleted(params, update);
      case "subagent_spawned": return onSubagentSpawned(update);
      case "subagent_progress": return onSubagentProgress(update);
      case "subagent_finished": return onSubagentFinished(update);
      case "diff_review": return onDiffReview(update);
      case "available_commands_update":
      case "config_option_update":
      case "usage_update":
        return console.debug("[qidiiphone] 明确忽略的 sessionUpdate：", update.sessionUpdate);
      default: console.debug("[qidiiphone] 未知 sessionUpdate，忽略：", update.sessionUpdate); return;
    }
  }

  // content 容错读取：{type:"text",text} / 字符串 → 文本，其余 → null（忽略）
  function textOf(content) {
    if (typeof content === "string") return content;
    if (content && typeof content === "object" &&
        content.type === "text" && typeof content.text === "string") return content.text;
    return null;
  }
  // kind 容错读取：snake_case 字符串（"read"/"edit"/…）
  function kindText(kind) {
    if (typeof kind === "string" && kind) return kind;
    if (kind && typeof kind === "object" && typeof kind.type === "string") return kind.type;
    return "tool";
  }

  // P6 user_message_chunk：新用户气泡；replay 时它是回合边界（当前助手气泡先定稿）
  function onUserMessageChunk(update) {
    // Voice-1：audio block（发语音）→ 语音气泡，而不是丢弃
    var audio = voiceAudio ? voiceAudio.readAudioBlock(update.content) : null;
    if (audio) {
      sawUserMessageChunk = true;
      curAssistantEl = null; curAssistantBuf = "";
      curThoughtBody = null; curThoughtBuf = "";
      appendUserAudioBubble(audio);
      return;
    }
    var t = textOf(update.content);
    if (t === null) return; // 非 text 忽略
    sawUserMessageChunk = true;                    // 本回合已有服务端回声，无需本地兜底
    curAssistantEl = null; curAssistantBuf = "";   // 助手气泡定稿，后续 chunk 另起新段
    curThoughtBody = null; curThoughtBuf = "";
    appendUserBubble(t);
  }

  function onSessionInfoUpdate(update) {
    var info = update.sessionInfo;
    if (info && typeof info === "object" && info.title != null) setHeaderTitle(String(info.title));
  }

  function onMessageChunk(update) {
    var t = textOf(update.content);
    if (t === null) return; // 非 text 忽略
    if (!curAssistantEl) curAssistantEl = appendAssistantBubble();
    curAssistantBuf += t;
    curAssistantEl.innerHTML = renderMarkdown(curAssistantBuf);
    scrollBottom();
  }

  function onThoughtChunk(update) {
    var t = textOf(update.content);
    if (t === null) return; // 非 text 忽略
    if (!curThoughtBody) {
      var wrapEl = el("details", "thought");
      wrapEl.appendChild(el("summary", "thought-summary", "思考过程")); // 默认折叠
      curThoughtBody = el("pre", "thought-body");
      wrapEl.appendChild(curThoughtBody);
      $("messages").appendChild(wrapEl);
      curThoughtBuf = "";
    }
    curThoughtBuf += t;
    curThoughtBody.textContent = curThoughtBuf; // 流式追加（textContent 天然转义）
    scrollBottom();
  }

  function onToolCall(update) {
    var key = update.toolCallId != null ? String(update.toolCallId) : ("\u0001anon" + (toolSeq += 1));
    var card = createToolCard(update);
    card.key = key;
    toolCards[key] = card;
    notifyMascot({ type: "tool_started" });
  }

  function onToolCallUpdate(update) {
    var key = update.toolCallId != null ? String(update.toolCallId) : null;
    var card = key ? toolCards[key] : null;
    if (!card) { console.debug("[qidiiphone] tool_call_update 未匹配到卡片，忽略：", update.toolCallId); return; }
    if (typeof update.status === "string" && update.status) {
      setToolStatus(card, update.status);
      if (update.status === "completed" || update.status === "failed") {
        notifyMascot({ type: "tool_completed", status: update.status });
      } else {
        notifyMascot({ type: "tool_started" });
      }
    }
    if (update.title != null) card.titleEl.textContent = String(update.title);
    if (update.kind != null) card.kindEl.textContent = kindText(update.kind);
    if (Array.isArray(update.content)) setToolContent(card, update.content); // 全量替换，非追加
    if ("rawInput" in update) setToolRaw(card, "input", update.rawInput);
    if ("rawOutput" in update) setToolRaw(card, "output", update.rawOutput);
    scrollBottom();
  }

  function onPlan(update) {
    var entries = (update.plan && typeof update.plan === "object") ? update.plan.entries : null;
    if (!Array.isArray(entries)) { console.debug("[qidiiphone] plan 缺少 entries，忽略：", update.plan); return; }
    if (!planCard) planCard = createPlanCard();
    renderPlan(planCard, entries); // 全量替换重绘
  }

  /* ============================ 回合状态机 ============================ */
  function nonNegativeNumber(value) {
    if (typeof value !== "number" && typeof value !== "string") return null;
    if (typeof value === "string" && value.trim() === "") return null;
    var n = Number(value);
    return isFinite(n) && n >= 0 ? n : null;
  }

  function formatUsdTicks(ticks) {
    var usd = (ticks / 10000000000).toFixed(10).replace(/\.?0+$/, "");
    return "$" + (usd === "" ? "0" : usd);
  }

  function renderTurnUsage(usage) {
    if (!usage || typeof usage !== "object" || Array.isArray(usage)) return;
    var parts = [];
    var totalTokens = nonNegativeNumber(usage.totalTokens);
    if (totalTokens !== null) parts.push(String(totalTokens) + " tokens");
    var incomplete = usage.usageIsIncomplete === true || usage.costIsPartial === true;
    if (incomplete) {
      parts.push("用量不完整");
    } else {
      var rawTicks = usage.costUsdTicks !== undefined ? usage.costUsdTicks : usage.costUsdTks;
      var ticks = nonNegativeNumber(rawTicks);
      if (ticks !== null) parts.push(formatUsdTicks(ticks));
    }
    if (!parts.length) return;
    var node = $("head-usage");
    node.textContent = parts.join(" · ");
    node.classList.remove("hidden");
  }

  function clearTurnUsage() {
    var node = $("head-usage");
    node.textContent = "";
    node.classList.add("hidden");
  }

  function onTurnCompleted(params, update) {
    var updatedSessionId = params && (params.sessionId !== undefined ? params.sessionId : params.session_id);
    if (updatedSessionId !== undefined && updatedSessionId !== null && sessionId &&
        String(updatedSessionId) !== String(sessionId)) return;
    renderTurnUsage(update && update.usage);
    // UX-2：stop_reason 是 turn_completed 侧信号（prompt result 侧的 stopReason 是另一路）
    var reason = update && typeof update === "object"
      ? (update.stop_reason !== undefined ? update.stop_reason
        : (update.stopReason !== undefined ? update.stopReason : null))
      : null;
    endTurn(reason);
  }

  function setTurnState(state) {
    turnState = state;
    var btn = $("btn-send");
    var ta = $("input");
    var stop = $("btn-cancel");
    btn.classList.remove("cancel", "steer");
    if (state === "running") {
      notifyMascot({ type: "turn_started" });
      btn.textContent = "纠偏";
      btn.classList.add("send", "steer");
      ta.disabled = false;
      ta.placeholder = "补充纠偏…（不会中断当前回合）";
      if (stop) stop.classList.remove("hidden");
      var st = $("head-status"); if (st) st.textContent = "正在输入…";
    } else {
      btn.textContent = "发送";
      btn.classList.add("send");
      ta.disabled = false;
      ta.placeholder = DEFAULT_INPUT_PLACEHOLDER;
      if (stop) stop.classList.add("hidden");
      updateHeader();
    }
  }

  function onSendClick() {
    if (turnState === "running") sendInterjection();
    else sendPrompt();
  }

  /* ======================= UX-2 语音输入（原生桥优先） =======================
   * Android 契约（规格 §1.2）：
   *   window.QidiVoice.start();               // 调起系统语音识别
   *   window.__qidiVoiceResult(text, error);  // 原生回调，text / error 二选一
   * 无桥时回落 Web Speech API；两者都没有才提示不支持。 */

  // 把识别文字追加到输入框末尾（不覆盖用户已输入的内容）
  function appendVoiceText(text) {
    var ta = $("input");
    if (!ta) return;
    var chunk = String(text == null ? "" : text).replace(/\s+/g, " ").trim();
    if (!chunk) return;
    var current = String(ta.value == null ? "" : ta.value);
    if (!current) ta.value = chunk;
    else if (/\s$/.test(current)) ta.value = current + chunk;
    else ta.value = current + " " + chunk;
    focusInputEnd(ta);
    autoGrow();
  }

  function focusInputEnd(ta) {
    try {
      if (typeof ta.focus === "function") ta.focus();
      var len = String(ta.value == null ? "" : ta.value).length;
      if (typeof ta.setSelectionRange === "function") ta.setSelectionRange(len, len);
    } catch (e) { /* 老 WebView / 测试替身没有选区 API，忽略 */ }
  }

  function setVoiceButtonRecording(recording) {
    notifyMascot({ type: recording ? "voice_listening_start" : "voice_listening_stop" });
    var btn = $("btn-mic");
    if (!btn) return;
    if (recording) btn.classList.add("recording");
    else btn.classList.remove("recording");
  }

  function resetVoiceButton() {
    nativeVoicePending = false;
    setVoiceButtonRecording(false);
  }

  // 原生桥与 Web Speech 共用的收尾逻辑：先复位按钮，再决定插入文字 / 提示错误
  function handleVoiceResult(text, error) {
    resetVoiceButton();
    var failure = "";
    if (error !== undefined && error !== null) failure = String(error).trim();
    if (failure) { toast("语音输入失败：" + failure); return; }
    var spoken = text === undefined || text === null ? "" : String(text);
    if (!spoken.trim()) { toast("没有听清，请再说一次"); return; }
    appendVoiceText(spoken);
  }

  // 原生回调入口：从 app.js 定义，供 Android evaluateJavascript 调用（参数安全接收）
  window.__qidiVoiceResult = function (text, error) {
    try {
      handleVoiceResult(text, error);
    } catch (e) {
      resetVoiceButton();
      toast("语音输入失败，请重试");
    }
  };

  function startWebSpeechVoice() {
    var SR = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (!SR) { toast("当前设备不支持语音输入"); return; }
    if (micRec) { micRec.stop(); return; }
    var ta = $("input");
    var base = ta.value ? ta.value + " " : "";
    micRec = new SR();
    micRec.lang = "zh-CN";
    micRec.interimResults = true;
    micRec.onresult = function (ev) {
      var s = "";
      for (var i = 0; i < ev.results.length; i++) s += ev.results[i][0].transcript;
      ta.value = base + s;
      focusInputEnd(ta);
      autoGrow();
    };
    micRec.onend = function () { micRec = null; setVoiceButtonRecording(false); };
    micRec.onerror = function () { toast("语音识别出错，请再试一次"); };
    try {
      micRec.start();
      setVoiceButtonRecording(true);
      toast("正在听…再点一次结束");
    } catch (e) {
      micRec = null;
      toast("语音启动失败：" + e.message);
    }
  }

  function toggleVoiceInput() {
    var bridge = window.QidiVoice;
    if (bridge && typeof bridge.start === "function") {
      if (nativeVoicePending) { toast("正在听…请稍候"); return; }
      nativeVoicePending = true;
      setVoiceButtonRecording(true);
      try {
        bridge.start();
      } catch (e) {
        resetVoiceButton();
        toast("语音启动失败：" + (e && e.message ? e.message : "请重试"));
      }
      return;
    }
    startWebSpeechVoice();
  }

  function onMicClick() {
    // Voice-1：发语音模式由"按住/松开"手势驱动，普通点击不得再触发一次识别
    if (voiceMode === "audio" && recorderSupported()) return;
    // 转文字模式：首次使用先过语音引擎引导（只弹一次）
    if (voiceMode === "text" && !ensureVoiceEngineReady()) return;
    toggleVoiceInput();
  }

  /* ============== Voice-1 微信式语音：模式 / 录音 / 语音气泡 ==============
   * 规格：docs/mobile/voice1-wechat-audio.md §4（Workstream C）
   *   text  —— 点击麦克风走本地识别（原生桥 → Web Speech），文本进输入框，不自动发送。
   *   audio —— 按住麦克风录音（MediaRecorder），松开发送 audio content block。
   * 上限 60 秒 / 25MB；超限、权限拒绝、录音错误、桥异常一律复位 UI（不卡 recording）。
   * 没有 MediaRecorder/getUserMedia 的老设备：audio 模式降级回 text 路径（click 兜底）。
   * 所有动态文本走 textContent；Blob URL 只用于 <audio> 的 src，销毁时 revoke。 */

  function voiceMaxSeconds() { return (voiceAudio && voiceAudio.MAX_SECONDS) || 60; }
  function voiceMaxBytes() { return (voiceAudio && voiceAudio.MAX_BYTES) || 26214400; }

  function normalizeVoiceMode(value) {
    return voiceAudio ? voiceAudio.normalizeMode(value) : (value === "text" ? "text" : "audio");
  }

  function voiceDurationLabel(seconds) {
    return voiceAudio ? voiceAudio.formatDuration(seconds) : (Math.floor(Number(seconds) || 0) + "s");
  }

  function mediaRecorderCtor() {
    return typeof window.MediaRecorder === "function" ? window.MediaRecorder : null;
  }

  // 录音能力：MediaRecorder + navigator.mediaDevices.getUserMedia 两者都要有
  function recorderSupported() {
    var nav = typeof navigator !== "undefined" ? navigator : null;
    var devices = nav && nav.mediaDevices;
    return !!(mediaRecorderCtor() && devices && typeof devices.getUserMedia === "function");
  }

  function errText(e) {
    if (!e) return "未知错误";
    if (typeof e === "string") return e;
    if (e.message) return String(e.message);
    if (e.name) return String(e.name);
    return "未知错误";
  }

  /* ---------- 模式切换（持久化 qidiPhone.voiceMode，默认 audio） ---------- */

  function updateVoiceModeUi() {
    var isAudio = voiceMode !== "text";
    var audioBtn = $("btn-voice-audio");
    if (audioBtn) {
      audioBtn.classList.toggle("selected", isAudio);
      audioBtn.setAttribute("aria-pressed", isAudio ? "true" : "false");
    }
    var textBtn = $("btn-voice-text");
    if (textBtn) {
      textBtn.classList.toggle("selected", !isAudio);
      textBtn.setAttribute("aria-pressed", isAudio ? "false" : "true");
    }
    var mic = $("btn-mic");
    if (mic) mic.setAttribute("aria-label", isAudio ? "按住录音，松开发送语音" : "语音转文字");
  }

  function setVoiceMode(mode) {
    var next = normalizeVoiceMode(mode);
    if (voiceRec) stopVoiceRecording(voiceRec, false); // 录音中切模式 → 取消当前录音
    voiceMode = next;
    store(LS.voiceMode, next);
    updateVoiceModeUi();
  }

  function onVoiceModeAudioClick() {
    if (voiceMode === "audio") return;
    setVoiceMode("audio");
    toast("发语音：按住麦克风说话，松开发送");
  }

  function onVoiceModeTextClick() {
    if (voiceMode === "text") return;
    setVoiceMode("text");
    toast("转文字：点麦克风说话，识别结果进输入框");
  }

  /* ---------- 语音引擎引导（只与 text 模式相关，只弹一次） ---------- */

  function voiceEngineReady() { return load(LS.engineReady) === "1"; }

  function markVoiceEngineReady() { store(LS.engineReady, "1"); }

  function openVoiceGuide() {
    var sheet = $("voice-guide");
    if (sheet) sheet.classList.remove("hidden");
  }

  function closeVoiceGuide() {
    var sheet = $("voice-guide");
    if (sheet) sheet.classList.add("hidden");
  }

  // true = 可以直接开始识别；false = 已弹出引导，本次不启动
  function ensureVoiceEngineReady() {
    if (voiceEngineReady()) return true;
    openVoiceGuide();
    return false;
  }

  /* ---------- 录音状态条 ---------- */

  function renderRecordingTime(seconds) {
    var node = $("recording-time");
    if (node) node.textContent = voiceDurationLabel(seconds);
  }

  function showRecordingBar(seconds) {
    var bar = $("recording-bar");
    renderRecordingTime(seconds || 0);
    if (bar) bar.classList.remove("hidden");
  }

  function hideRecordingBar() {
    var bar = $("recording-bar");
    if (bar) bar.classList.add("hidden");
    renderRecordingTime(0);
  }

  /* ---------- 录音 ---------- */

  function stopMediaStream(stream) {
    if (!stream || typeof stream.getTracks !== "function") return;
    var tracks = [];
    try { tracks = stream.getTracks() || []; } catch (e) { tracks = []; }
    tracks.forEach(function (track) {
      try { if (track && typeof track.stop === "function") track.stop(); } catch (e) { /* 已停 */ }
    });
  }

  function clearRecordingClock(rec) {
    if (rec && rec.timerId !== null && rec.timerId !== undefined) {
      clearTimeout(rec.timerId);
      rec.timerId = null;
    }
  }

  // 1 秒一跳：同时驱动 UI 时长与"录满 60 秒自动发送"
  function startRecordingClock(rec) {
    var tick = function () {
      if (voiceRec !== rec) return;   // 已被取消/收尾
      rec.seconds += 1;
      renderRecordingTime(rec.seconds);
      if (rec.seconds >= voiceMaxSeconds()) {
        toast("已录满 " + voiceMaxSeconds() + " 秒，正在发送");
        stopVoiceRecording(rec, true);
        return;
      }
      rec.timerId = setTimeout(tick, 1000);
    };
    rec.timerId = setTimeout(tick, 1000);
  }

  function startMediaRecorder(rec, stream) {
    var Ctor = mediaRecorderCtor();
    var isTypeSupported = typeof Ctor.isTypeSupported === "function"
      ? function (type) { return !!Ctor.isTypeSupported(type); }
      : null;
    var wantMime = voiceAudio ? voiceAudio.pickMimeType(isTypeSupported) : "";
    var mr = null;
    // 先按首选 mime 构造；不支持该 mime 的浏览器会抛错 → 回落默认构造
    if (wantMime) {
      try { mr = new Ctor(stream, { mimeType: wantMime }); } catch (e) { mr = null; }
    }
    if (!mr) {
      try { mr = new Ctor(stream); } catch (e2) {
        failVoiceRecording(rec, "录音启动失败：" + errText(e2));
        return false;
      }
    }
    rec.mimeType = (typeof mr.mimeType === "string" && mr.mimeType) ? mr.mimeType : (wantMime || "audio/webm");
    mr.ondataavailable = function (ev) { if (ev && ev.data) rec.chunks.push(ev.data); };
    mr.onerror = function () { failVoiceRecording(rec, "录音出错，请重试"); };
    mr.onstop = function () { finishVoiceRecording(rec); };
    rec.recorder = mr;
    try { mr.start(); } catch (e3) {
      failVoiceRecording(rec, "录音启动失败：" + errText(e3));
      return false;
    }
    return true;
  }

  function beginVoiceRecording() {
    if (voiceRec) return;
    if (!recorderSupported()) return;                 // 交给 click 路径降级转文字
    if (!sessionId) { toast("会话尚未就绪"); return; }
    if (turnState === "running") { toast("当前回合进行中，稍后再发语音"); return; }

    var rec = {
      recorder: null,
      stream: null,
      chunks: [],
      mimeType: "",
      seconds: 0,
      timerId: null,
      intent: null
    };
    voiceRec = rec;
    setVoiceButtonRecording(true);
    showRecordingBar(0);

    var devices = navigator.mediaDevices;
    var pending;
    try {
      pending = devices.getUserMedia({ audio: true });
    } catch (e) {
      failVoiceRecording(rec, "麦克风权限失败：" + errText(e));
      return;
    }
    Promise.resolve(pending).then(function (stream) {
      if (voiceRec !== rec) { stopMediaStream(stream); return; } // 权限回来时用户已取消
      rec.stream = stream;
      if (!startMediaRecorder(rec, stream)) return;
      startRecordingClock(rec);
    }, function (err) {
      failVoiceRecording(rec, "麦克风权限被拒绝或不可用：" + errText(err));
    });
  }

  /* send=true → 松开发送；send=false → 取消（pointercancel / 切模式 / 页面隐藏） */
  function stopVoiceRecording(rec, send) {
    if (!rec || voiceRec !== rec) return;
    clearRecordingClock(rec);
    rec.intent = send ? "send" : "cancel";
    hideRecordingBar();
    setVoiceButtonRecording(false);
    var mr = rec.recorder;
    if (mr && typeof mr.stop === "function" && mr.state !== "inactive") {
      try { mr.stop(); return; } catch (e) { /* stop 抛错 → 原地收尾 */ }
    }
    finishVoiceRecording(rec);
  }

  // 一切失败（权限/构造/start 抛错/录音错误）都走这里：复位 UI，绝不停在 recording
  function failVoiceRecording(rec, message) {
    if (rec) {
      if (voiceRec === rec) voiceRec = null;
      clearRecordingClock(rec);
      stopMediaStream(rec.stream);
      rec.stream = null;
      var mr = rec.recorder;
      if (mr) {
        try {
          mr.onstop = null;                     // 失败收尾不再走"发送"分支
          mr.ondataavailable = null;
          if (mr.state !== "inactive" && typeof mr.stop === "function") mr.stop();
        } catch (e) { /* ignore */ }
      }
    } else {
      voiceRec = null;
      resetVoiceButton();
    }
    hideRecordingBar();
    setVoiceButtonRecording(false);
    nativeVoicePending = false;
    if (message) toast(message);
  }

  function totalChunkBytes(chunks) {
    return voiceAudio ? voiceAudio.totalBytes(chunks) : 0;
  }

  function makeAudioBlob(chunks, mimeType) {
    if (typeof Blob !== "function") return null;
    try { return new Blob(chunks, { type: mimeType || "audio/webm" }); } catch (e) { return null; }
  }

  function readBlobAsDataUrl(blob, done) {
    var Reader = typeof FileReader === "function" ? FileReader : null;
    if (!Reader) { done(""); return; }
    var reader;
    try { reader = new Reader(); } catch (e) { done(""); return; }
    reader.onload = function () { done(String(reader.result == null ? "" : reader.result)); };
    reader.onerror = function () { done(""); };
    try { reader.readAsDataURL(blob); } catch (e2) { done(""); }
  }

  // 录音自然结束（MediaRecorder.stop() 的 onstop）：校验体积 → 转 base64 → 发送
  function finishVoiceRecording(rec) {
    if (voiceRec === rec) voiceRec = null;
    clearRecordingClock(rec);
    stopMediaStream(rec.stream);
    rec.stream = null;
    hideRecordingBar();
    setVoiceButtonRecording(false);
    if (rec.intent !== "send") return;                    // 取消：静默丢弃

    var size = totalChunkBytes(rec.chunks);
    var verdict = voiceAudio ? voiceAudio.checkSize(size, voiceMaxBytes())
      : { ok: size > 0, message: "没有录到声音，请重试" };
    if (!verdict.ok) { toast(verdict.message || "录音不可用，请重试"); return; }

    var blob = makeAudioBlob(rec.chunks, rec.mimeType);
    if (!blob) { toast("录音打包失败，请重试"); return; }
    var seconds = rec.seconds;
    var mimeType = rec.mimeType;
    readBlobAsDataUrl(blob, function (dataUrl) {
      var parsed = voiceAudio && dataUrl ? voiceAudio.decodeDataUrl(dataUrl) : null;
      var base64 = parsed ? parsed.data : (voiceAudio ? voiceAudio.stripDataUrl(dataUrl || "") : "");
      if (!base64) { toast("录音读取失败，请重试"); return; }
      // mimeType 以 MediaRecorder 实际使用的为准（可能带 ;codecs=opus，data URL 头会被截断）
      sendVoiceAudio({
        data: base64,
        mimeType: mimeType || (parsed && parsed.mimeType) || "audio/webm",
        seconds: seconds
      });
    });
  }

  /* ---------- 麦克风手势 ---------- */

  function onMicPointerDown(ev) {
    if (voiceMode !== "audio") return;
    if (!recorderSupported()) return;            // 老设备：走 click 降级转文字
    if (ev && typeof ev.preventDefault === "function") ev.preventDefault();
    beginVoiceRecording();
  }

  function onMicPointerUp(ev) {
    if (voiceMode !== "audio" || !voiceRec) return;
    if (ev && typeof ev.preventDefault === "function") ev.preventDefault();
    stopVoiceRecording(voiceRec, true);
  }

  function onMicPointerCancel() {
    if (!voiceRec) return;
    stopVoiceRecording(voiceRec, false);
    toast("已取消录音");
  }

  // 页面隐藏/切后台 → 取消（不发送半截语音）
  function onVoiceVisibilityChange() {
    if (!voiceRec) return;
    if (document.hidden === true || document.visibilityState === "hidden") {
      stopVoiceRecording(voiceRec, false);
    }
  }

  /* ---------- 发送 audio content block ---------- */

  function sendVoiceAudio(audio) {
    if (!audio || !audio.data) return;
    if (!sessionId) { toast("会话尚未就绪"); return; }
    if (turnState === "running") { toast("当前回合进行中，稍后再发语音"); return; }
    rememberAudioDuration(audio);
    sendPrompt(audio);
  }

  /* ---------- 语音气泡（播放 / 时长 / Blob URL） ---------- */

  function audioKeyOf(data) {
    var text = String(data || "");
    return text.length + ":" + text.slice(0, 24);
  }

  function rememberAudioDuration(audio) {
    if (!audio || !audio.data) return;
    var keys = Object.keys(audioSecondsHint);
    // 只保留最近 20 条提示，长时间会话不攒内存
    if (keys.length >= 20) delete audioSecondsHint[keys[0]];
    audioSecondsHint[audioKeyOf(audio.data)] = Math.max(0, Math.floor(Number(audio.seconds) || 0));
  }

  // 时长：优先本地录音时记下的秒数（服务端回声不带时长），否则 0:00（loadmetadata 会补）
  function audioSecondsFor(audio) {
    if (!audio || !audio.data) return 0;
    var key = audioKeyOf(audio.data);
    return Object.prototype.hasOwnProperty.call(audioSecondsHint, key) ? audioSecondsHint[key] : 0;
  }

  function base64Bytes(data) {
    if (typeof atob !== "function") return null;
    try {
      var binary = atob(String(data || ""));
      var bytes = new Uint8Array(binary.length);
      for (var i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i) & 0xff;
      return bytes;
    } catch (e) { return null; }
  }

  // Blob URL 播放；没有 Blob/URL 能力时兜底 data URL（同样的 base64 数据）
  function audioSrcOf(audio) {
    if (!audio || !audio.data) return "";
    var bytes = base64Bytes(audio.data);
    if (bytes && typeof Blob === "function" &&
        typeof URL !== "undefined" && URL && typeof URL.createObjectURL === "function") {
      try {
        var url = URL.createObjectURL(new Blob([bytes], { type: audio.mimeType || "audio/webm" }));
        audioBlobUrls.push(url);
        return url;
      } catch (e) { /* 落到 data URL */ }
    }
    return voiceAudio ? voiceAudio.dataUrl(audio)
      : ("data:" + (audio.mimeType || "audio/webm") + ";base64," + audio.data);
  }

  function revokeAudioUrls() {
    if (typeof URL !== "undefined" && URL && typeof URL.revokeObjectURL === "function") {
      audioBlobUrls.forEach(function (url) {
        try { URL.revokeObjectURL(url); } catch (e) { /* ignore */ }
      });
    }
    audioBlobUrls = [];
  }

  function setAudioPlayState(btn, playing) {
    if (!btn) return;
    notifyMascot({ type: playing ? "audio_play_start" : "audio_play_stop" });
    btn.textContent = playing ? "⏸" : "▶";
    btn.setAttribute("aria-pressed", playing ? "true" : "false");
    btn.setAttribute("aria-label", playing ? "暂停语音" : "播放语音");
  }

  function updateAudioDuration(node, player) {
    if (!node || !player) return;
    var total = Number(player.duration);
    if (isFinite(total) && total > 0) node.textContent = voiceDurationLabel(Math.round(total));
  }

  function isAudioPlaying(player) {
    if (!player) return false;
    if (typeof player.paused === "boolean") return !player.paused;
    return player.__qidiPlaying === true;
  }

  function toggleUserAudio(btn, durationNode, player, audio) {
    if (!player) { toast("语音无法播放"); return; }
    if (isAudioPlaying(player)) {
      try { if (typeof player.pause === "function") player.pause(); } catch (e) { /* ignore */ }
      player.__qidiPlaying = false;
      setAudioPlayState(btn, false);
      return;
    }
    if (!player.src) {
      var src = audioSrcOf(audio);
      if (!src) { toast("语音数据缺失，无法播放"); return; }
      player.src = src;
    }
    if (typeof player.play === "function") {
      try {
        var started = player.play();
        if (started && typeof started.then === "function") {
          started.then(null, function () { setAudioPlayState(btn, false); });
        }
      } catch (e) { toast("语音播放失败，请重试"); setAudioPlayState(btn, false); return; }
    }
    player.__qidiPlaying = true;
    setAudioPlayState(btn, true);
  }

  // 用户消息里的 audio block → 语音气泡（播放按钮 + 时长 + <audio>）
  function appendUserAudioBubble(audio) {
    var row = el("div", "row user");
    var bubble = el("div", "bubble user audio-bubble");
    var btn = el("button", "audio-play", "▶");
    btn.type = "button";
    btn.setAttribute("aria-label", "播放语音");
    btn.setAttribute("aria-pressed", "false");
    var durationNode = el("span", "audio-duration", voiceDurationLabel(audioSecondsFor(audio)));
    bubble.appendChild(btn);
    bubble.appendChild(durationNode);

    var player = null;
    try {
      player = document.createElement("audio");
      if (player) {
        player.className = "audio-player";
        player.setAttribute("preload", "metadata");
        bubble.appendChild(player);
      }
    } catch (e) { player = null; }

    row.appendChild(bubble);
    $("messages").appendChild(row);

    on(btn, "click", function () { toggleUserAudio(btn, durationNode, player, audio); });
    if (player) {
      on(player, "ended", function () {
        player.__qidiPlaying = false;
        setAudioPlayState(btn, false);
      });
      on(player, "loadedmetadata", function () { updateAudioDuration(durationNode, player); });
    }
    scrollBottom();
  }

  /* ===================== UX-2 图片附件（选择 / 缩略图 / 发送） =====================
   * 限制与 content 拼装在 lib/qidi-attachments.js（纯函数，可单测）；
   * 这里只做：FileReader 读 data URL → 缩略图 → 发送时拼 image block。
   * 缩略图 src 一律来自 data URL，文件名/描述只用 textContent/属性，不拼 innerHTML。 */

  function attachmentLimits() {
    return attach || { MAX_IMAGES: 4, MAX_FILE_BYTES: 8388608, MAX_TOTAL_BYTES: 20971520 };
  }

  // 配额计算口径：已读取的附件 + 读取中的占位（防止并发选择绕过上限）
  function attachmentQuota() {
    var reserved = attachReservedSizes.map(function (size) { return { size: size }; });
    return attachFiles.map(function (item) { return { size: item.size }; }).concat(reserved);
  }

  function renderAttachments() {
    var strip = $("attachment-strip");
    if (!strip) return;
    strip.innerHTML = "";                      // 结构重建，条目内容全部用 text 节点/属性
    attachFiles.forEach(function (item) {
      var thumb = el("div", "attachment-thumb");
      thumb.setAttribute("data-attachment-id", item.id);
      var img = document.createElement("img");
      img.className = "attachment-image";
      img.setAttribute("alt", "图片附件");
      img.src = item.dataUrl;                  // 只接受 FileReader 产出的 data URL
      var remove = el("button", "attachment-remove", "✕");
      remove.type = "button";
      remove.setAttribute("aria-label", "移除图片");
      on(remove, "click", function (event) {
        if (event && typeof event.stopPropagation === "function") event.stopPropagation();
        removeAttachment(item.id);
      });
      thumb.appendChild(img);
      thumb.appendChild(remove);
      strip.appendChild(thumb);
    });
    strip.classList.toggle("hidden", attachFiles.length === 0);
  }

  function addAttachmentMeta(file) {
    var mod = attach;
    var size = mod ? mod.fileSize(file) : (Number(file && file.size) || 0);
    var type = mod ? mod.fileType(file) : "image/jpeg";
    var name = mod ? mod.fileName(file) : String((file && file.name) || "图片");
    attachReservedSizes.push(size);            // 先占位，读取完成再转成正式附件
    return { size: size, mimeType: type, name: name };
  }

  function releaseReservedSize(size) {
    var index = attachReservedSizes.indexOf(size);
    if (index >= 0) attachReservedSizes.splice(index, 1);
  }

  // 逐个读取，保证附件顺序 = 选择顺序（并行读取完成顺序不可控）
  function queueAttachmentRead(file) {
    var meta = addAttachmentMeta(file);
    attachReadQueue = attachReadQueue
      .then(function () { return readOneAttachment(file, meta); })
      .catch(function () { /* 单张失败不得阻断后续图片 */ });
    return attachReadQueue;
  }

  function readOneAttachment(file, meta) {
    return new Promise(function (resolve) {
      var FR = window.FileReader;
      if (typeof FR !== "function") {
        releaseReservedSize(meta.size);
        toast("当前设备无法读取图片");
        resolve();
        return;
      }
      var reader = null;
      try { reader = new FR(); } catch (e) { reader = null; }
      if (!reader) {
        releaseReservedSize(meta.size);
        toast("当前设备无法读取图片");
        resolve();
        return;
      }
      function fail() {
        releaseReservedSize(meta.size);
        toast("图片读取失败，请换一张");
        resolve();
      }
      reader.onload = function () {
        var dataUrl = typeof reader.result === "string" ? reader.result : "";
        var parsed = attach ? attach.parseDataUrl(dataUrl) : null;
        if (!parsed) { fail(); return; }
        releaseReservedSize(meta.size);
        attachFiles.push({
          id: "att-" + (attachSeq += 1),
          name: meta.name,
          size: meta.size,
          mimeType: parsed.mimeType || meta.mimeType,
          dataUrl: dataUrl,
          data: parsed.data                           // base64 已去前缀
        });
        renderAttachments();
        autoGrow();
        resolve();
      };
      reader.onerror = fail;
      try {
        reader.readAsDataURL(file);
      } catch (e) {
        fail();
      }
    });
  }

  function addImageFiles(files) {
    var list = [];
    Array.prototype.slice.call(files || []).forEach(function (file) { if (file) list.push(file); });
    if (!list.length) return;
    var mod = attach;
    var result = mod
      ? mod.evaluateSelection(attachmentQuota(), list)
      : { accepted: list, rejected: [], messages: [] };
    if (result.messages && result.messages.length) toast(result.messages.join("；"));
    (result.accepted || []).forEach(function (file) { queueAttachmentRead(file); });
  }

  function onFilesChosen(event) {
    var input = (event && event.target) || $("in-files");
    // 先快照成普通数组：清空 input.value 会让活 FileList 立刻变空（浏览器行为）
    var picked = [];
    var files = input && input.files ? input.files : [];
    for (var i = 0; i < files.length; i++) picked.push(files[i]);
    // 清空 value，允许再次选择同一张图触发 change
    if (input) { try { input.value = ""; } catch (e) { /* 某些 WebView 只读，忽略 */ } }
    addImageFiles(picked);
  }

  function onAttachClick() {
    var limits = attachmentLimits();
    if (attachFiles.length >= limits.MAX_IMAGES) {
      toast("最多只能添加 " + limits.MAX_IMAGES + " 张图片");
      return;
    }
    var input = $("in-files");
    if (!input || typeof input.click !== "function") { toast("当前设备无法选择图片"); return; }
    try { input.click(); } catch (e) { toast("无法打开相册"); }
  }

  function removeAttachment(id) {
    attachFiles = attachFiles.filter(function (item) { return item.id !== id; });
    renderAttachments();
  }

  function clearAttachments() {
    attachFiles = [];
    attachReservedSizes = [];
    renderAttachments();
  }

  function promptContentFor(text) {
    return attach ? attach.buildPromptContent(text, attachFiles) : [{ type: "text", text: text }];
  }

  // 发送失败：把文字与附件还给用户（视觉上等同"保留"）
  function restoreSentContent(snapshot) {
    if (!snapshot) return;
    var ta = $("input");
    if (ta && String(ta.value || "").trim() === "" && snapshot.text) {
      ta.value = snapshot.text;
      focusInputEnd(ta);
      autoGrow();
    }
    if (snapshot.files && snapshot.files.length && attachFiles.length === 0) {
      attachFiles = snapshot.files.slice();
      renderAttachments();
    }
  }

  // P4 session/prompt；audio 可选（Voice-1 发语音：content 追加 audio block）
  function sendPrompt(audio) {
    var ta = $("input");
    var text = ta.value;
    var hasImages = attachFiles.length > 0;
    var audioBlock = audio && voiceAudio ? voiceAudio.audioBlock(audio) : null;
    if (!text.trim() && !hasImages && !audioBlock) return;
    if (!sessionId) { toast("会话尚未就绪"); return; }
    if (audioBlock && turnState === "running") { toast("当前回合进行中，稍后再发语音"); return; }

    var content = (!audioBlock || text.trim() || hasImages) ? promptContentFor(text) : [];
    if (audioBlock) content = content.concat([audioBlock]);   // 纯语音消息：content 只有 audio block
    // 纯语音消息也要在兜底气泡里给个可读占位
    var displayText = text.trim() ? text
      : (audioBlock ? ("[语音 " + voiceDurationLabel(audio.seconds) + "]") : "[图片]");
    var snapshot = { text: text, files: attachFiles.slice() };

    resetStopNotice();                        // 新发送重新武装停止原因提示
    // 不做本地回显：用户气泡一律以服务端 user_message_chunk 回声为准（避免重复）
    sentPromptText = displayText;   // 暂存发送文本，供 endTurn 兜底渲染
    setSessionTitle(sessionId, displayText.trim()); // 首条消息作为历史会话标题
    sawUserMessageChunk = false;
    ta.value = "";
    autoGrow();
    clearAttachments();             // 发送即清空；失败用 snapshot 恢复

    // 本回合流式引用重置
    curAssistantEl = null; curAssistantBuf = "";
    curThoughtBody = null; curThoughtBuf = "";

    var id = nextId();
    pending[id] = function (msg) {
      if (msg.error) {
        restoreSentContent(snapshot);
        // 语音无法回填（原始音频已随录音会话释放），只给明确失败提示
        if (audioBlock) toast("语音发送失败：" + errorText(msg.error));
        else toast("请求出错：" + errorText(msg.error));
        endTurn(null, true);
        return;
      }
      var reason = null;
      if (msg.result && typeof msg.result === "object") {
        reason = msg.result.stopReason !== undefined ? msg.result.stopReason
          : (msg.result.stop_reason !== undefined ? msg.result.stop_reason : null);
      }
      if (reason != null) console.debug("[qidiiphone] 回合结束，stopReason=", reason);
      endTurn(reason); // 与 P6b turn_completed 双信号，幂等（一条回合最多一条系统消息）
    };
    setTurnState("running");
    sendRaw({
      jsonrpc: "2.0",
      id: id,
      method: "session/prompt",
      params: { sessionId: sessionId, prompt: content }
    });
  }

  /* ============================ I1c 运行中纠偏 ============================ */
  function appendInterjectionBubble(text, status, statusKind) {
    var row = el("div", "row user interjection");
    var bubble = el("div", "bubble user interjection-bubble");
    var textEl = el("div", "interjection-text", text);
    var statusEl = el("div", "interjection-status status-" + statusKind, status);
    bubble.appendChild(textEl);
    bubble.appendChild(statusEl);
    row.appendChild(bubble);
    $("messages").appendChild(row);
    scrollBottom();
    return { row: row, bubble: bubble, textEl: textEl, statusEl: statusEl };
  }

  function createInterjectionRecord(id, text, status, statusKind, originalText) {
    var dom = appendInterjectionBubble(text, status, statusKind);
    var record = {
      id: id,
      text: text,
      originalText: originalText === undefined ? text : originalText,
      state: status,
      statusKind: statusKind,
      pending: false,
      requestId: null,
      timeoutId: null,
      row: dom.row,
      bubble: dom.bubble,
      textEl: dom.textEl,
      statusEl: dom.statusEl
    };
    if (id) interjections[id] = record;
    return record;
  }

  function setInterjectionStatus(record, status, statusKind) {
    record.state = status;
    record.statusKind = statusKind;
    record.statusEl.textContent = status;
    record.statusEl.classList.remove("status-queued", "status-failed", "status-unconfirmed");
    record.statusEl.classList.add("status-" + statusKind);
  }

  function settleInterjectionRequest(record) {
    if (!record) return;
    if (record.timeoutId !== null && record.timeoutId !== undefined) clearTimeout(record.timeoutId);
    record.timeoutId = null;
    if (record.requestId !== null && pending[record.requestId]) delete pending[record.requestId];
    record.requestId = null;
    record.pending = false;
  }

  // Reconnect/close only settles unfinished RPC state; keep id → DOM records
  // so a repeated broadcast remains deduplicated.
  function settlePendingInterjections() {
    Object.keys(interjections).forEach(function (id) {
      settleInterjectionRequest(interjections[id]);
    });
  }

  // Full message rebuild drops both the mapping and the DOM in clearMessages.
  function resetInterjections() {
    settlePendingInterjections();
    interjections = Object.create(null);
  }

  function handleInterjectionResponse(record, msg) {
    // A timeout/error is terminal for this request. A late RPC response must
    // not rewrite the user-visible outcome.
    if (!record || !record.pending || record.state !== steer.QUEUED) return;
    settleInterjectionRequest(record);
    if (msg && msg.error) {
      setInterjectionStatus(record, steer.FAILED, "failed");
      var ta = $("input");
      if (ta.value === "") {
        ta.value = record.originalText;
        autoGrow();
      }
      toast("纠偏发送失败：" + errorText(msg.error));
      return;
    }
    // Core replies { status: "queued" }. Queued is not delivered: keep the
    // existing safe-point wording and never claim that the model saw it.
    setInterjectionStatus(record, steer.QUEUED, "queued");
  }

  function onInterjectionTimeout(record) {
    if (!record || !record.pending || record.state !== steer.QUEUED) return;
    settleInterjectionRequest(record);
    setInterjectionStatus(record, steer.UNCONFIRMED, "unconfirmed");
    toast("纠偏未确认，请检查会话状态");
  }

  function sendInterjection() {
    var ta = $("input");
    var originalText = ta.value;
    var text = originalText.trim();
    if (!text) return;
    if (!sessionId) { toast("会话尚未就绪"); return; }
    if (!ws || ws.readyState !== 1 /* OPEN */) {
      toast("连接未就绪，无法发送纠偏");
      return;
    }

    var interjectionId = steer.newId();
    var record = createInterjectionRecord(
      interjectionId, text, steer.QUEUED, "queued", originalText
    );
    ta.value = "";
    autoGrow();

    var id = nextId();
    record.requestId = id;
    record.pending = true;
    pending[id] = function (msg) { handleInterjectionResponse(record, msg); };
    record.timeoutId = setTimeout(function () {
      onInterjectionTimeout(record);
    }, INTERJECTION_TIMEOUT_MS);

    try {
      sendRaw({
        jsonrpc: "2.0",
        id: id,
        method: "x.ai/interject",
        params: {
          sessionId: sessionId,
          text: text,
          interjectionId: interjectionId
        }
      });
    } catch (err) {
      handleInterjectionResponse(record, { error: { message: err && err.message ? err.message : String(err) } });
    }
  }

  function handleInterjectionBroadcast(params) {
    var normalized = steer.normalizeBroadcast(params);
    if (normalized.sessionId && sessionId && String(normalized.sessionId) !== String(sessionId)) return;

    var existing = normalized.interjectionId ? interjections[normalized.interjectionId] : null;
    if (existing) {
      settleInterjectionRequest(existing);
      existing.text = normalized.text;
      existing.textEl.textContent = normalized.text;
      setInterjectionStatus(existing, steer.QUEUED, "queued");
      return;
    }

    // No id (older Core) or an id first seen on this client: render once as a
    // new interjection. This path deliberately bypasses replay eventId dedup.
    createInterjectionRecord(
      normalized.interjectionId,
      normalized.text,
      steer.QUEUED,
      "queued",
      normalized.text
    );
  }

  // P5 session/cancel（通知，无 id 无响应）
  function cancelTurn() {
    if (!sessionId) return;
    sendRaw({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: sessionId } });
    toast("已发送取消请求…");
    // 不立即置 idle，等服务端响应 / turn_completed
  }

  /* ===================== UX-2 中断/取消提示（§1.4） =====================
   * 两个停止信号（turn_completed.stop_reason / prompt result stopReason）共用 endTurn(reason)：
   * 一条回合最多提示一条系统消息；空 reason 或 "end_turn" 不提示，留给迟到信号补提示。 */
  var STOP_REASON_MESSAGES = {
    cancelled: "回复已取消",
    max_tokens: "回复达到长度上限，已停止",
    refusal: "模型拒绝继续"
  };
  var PERMISSION_CANCEL_HINT = "权限请求失败，回复已取消；允许工具后可重试";

  function normalizeStopReason(reason) {
    if (reason === undefined || reason === null) return "";
    if (typeof reason === "string") return reason.trim();
    if (typeof reason === "object" && typeof reason.type === "string") return reason.type.trim();
    return String(reason).trim();
  }

  function stopReasonMessage(reason) {
    if (!reason || reason === "end_turn") return "";
    if (STOP_REASON_MESSAGES[reason]) return STOP_REASON_MESSAGES[reason];
    return "回复中断：" + reason;
  }

  function announceStopReason(reason) {
    if (stopNoticeShown) return;                   // 双信号幂等：本回合已提示过
    var text = stopReasonMessage(reason);
    if (!text) return;
    stopNoticeShown = true;
    addSystem(text);
    if (reason === "cancelled" && permissionFailureInTurn) addSystem(PERMISSION_CANCEL_HINT);
  }

  function resetStopNotice() {
    stopNoticeShown = false;
    permissionFailureInTurn = false;
  }

  function endTurn(reason, isError) {
    // 先处理提示（幂等），再走原有 idle 切换——迟到的第二信号仍可能补上提示
    announceStopReason(normalizeStopReason(reason));
    if (turnState !== "running") return; // 幂等
    notifyMascot({ type: "turn_completed", stopReason: reason, error: isError === true });
    // 兜底：本回合发送过 prompt 但始终未收到服务端 user_message_chunk 回声 → 补渲染本地气泡
    if (sentPromptText !== null && !sawUserMessageChunk) appendUserBubble(sentPromptText);
    sentPromptText = null;
    sawUserMessageChunk = false;
    setTurnState("idle");
  }

  function resetTurnRefs() {
    curAssistantEl = null; curAssistantBuf = "";
    curThoughtBody = null; curThoughtBuf = "";
    sentPromptText = null; sawUserMessageChunk = false;
    notifyMascot({ type: "turn_idle" });
    resetStopNotice();           // UX-2：重置回合时清停止原因标志
    clearDiffViews();            // I3-C：先清 diff 节点，再丢工具卡表
    resetSubagentCards();        // I3-C：子代理表与卡片 DOM 一并清理
    toolCards = {}; planCard = null;
    clearTurnUsage();
  }

  /* ============================ 工具 / 计划卡片 ============================ */
  function setToolStatus(card, status) {
    card.el.classList.remove("status-pending", "status-in_progress", "status-completed", "status-failed");
    card.el.classList.add("status-" + (status || "pending"));
  }

  // P6 tool_call：kind 是 snake_case 字符串；rawInput / content 都在 update 顶层，全部容错
  function createToolCard(update) {
    var card = el("div", "tool-card");
    var head = el("div", "tool-head");
    var dot = el("span", "tool-dot");
    var titleEl = el("span", "tool-title",
      (update.title != null && update.title !== "") ? String(update.title) : "工具调用");
    var kindEl = el("span", "tool-kind", kindText(update.kind));
    head.appendChild(dot);
    head.appendChild(titleEl);
    head.appendChild(kindEl);
    card.appendChild(head);

    var contentEl = el("div", "tool-content");
    contentEl.style.display = "none";
    card.appendChild(contentEl);

    // I3-C：ACP content[] 里的 diff 项渲染到这里（只读、默认折叠）
    var diffBox = el("div", "tool-diffs");
    card.appendChild(diffBox);

    var rawBox = el("div", "tool-raws");
    card.appendChild(rawBox);

    // 默认折叠：只显示一行标题，点标题展开/收起
    card.classList.add("min");
    on(head, "click", function () { card.classList.toggle("min"); });

    var obj = {
      id: update.toolCallId, el: card, dot: dot, titleEl: titleEl, kindEl: kindEl,
      contentEl: contentEl, diffBox: diffBox, rawBox: rawBox, rawInputEl: null, rawOutputEl: null
    };
    if (Array.isArray(update.content)) setToolContent(obj, update.content);
    if ("rawInput" in update) setToolRaw(obj, "input", update.rawInput);
    if ("rawOutput" in update) setToolRaw(obj, "output", update.rawOutput);
    setToolStatus(obj, (typeof update.status === "string" && update.status) ? update.status : "pending");

    $("messages").appendChild(card);
    scrollBottom();
    return obj;
  }

  // content 是【全量替换】：type==="text" 的项进文本区，type==="diff" 的项进只读 diff 区
  function setToolContent(card, content) {
    if (!Array.isArray(content)) return;
    var parts = [];
    var diffs = [];
    content.forEach(function (item) {
      var info = diffView ? diffView.normalizeContentItem(item) : null;
      if (info) { diffs.push(info); return; }
      var t = textOf(item);
      if (t !== null) parts.push(t);
    });
    card.contentEl.textContent = parts.join("");
    card.contentEl.style.display = parts.length ? "" : "none";
    renderToolDiffs(card, diffs);
  }

  // rawInput / rawOutput 出现时替换对应显示块（缺失则保留原块）
  function setToolRaw(card, which, raw) {
    var isOut = which === "output";
    var key = isOut ? "rawOutputEl" : "rawInputEl";
    var node = buildRawBlock(isOut ? "输出结果（rawOutput）" : "输入参数（rawInput）", raw);
    if (card[key]) card.rawBox.replaceChild(node, card[key]);
    else if (!isOut && card.rawOutputEl) card.rawBox.insertBefore(node, card.rawOutputEl);
    else card.rawBox.appendChild(node);
    card[key] = node;
  }

  function buildRawBlock(label, raw) {
    var wrapEl = el("div", "tool-raw");
    var btn = el("button", "raw-toggle", label);
    btn.type = "button";
    var pre = el("pre", "raw-pre collapsed", prettyInput(raw)); // 默认折叠，展示前 3 行
    on(btn, "click", function () {
      pre.classList.toggle("collapsed");
      btn.classList.toggle("open");
    });
    wrapEl.appendChild(btn);
    wrapEl.appendChild(pre);
    return wrapEl;
  }

  function prettyInput(raw) {
    if (typeof raw === "string") {
      var s = raw.trim();
      if (s && (s.charAt(0) === "{" || s.charAt(0) === "[")) {
        try { return JSON.stringify(JSON.parse(s), null, 2); } catch (e) { /* 原样 */ }
      }
      return raw;
    }
    try { return JSON.stringify(raw, null, 2); } catch (e) { return String(raw); }
  }

  function createPlanCard() {
    var card = el("div", "plan-card");
    card.appendChild(el("div", "plan-head", "执行计划"));
    var body = el("div", "plan-body");
    card.appendChild(body);
    $("messages").appendChild(card);
    return { el: card, body: body };
  }

  // P6 plan：entries 是 [{content, priority, status}]，全量替换重绘
  function renderPlan(card, entries) {
    card.body.innerHTML = "";
    entries.forEach(function (item) {
      var st = (typeof item.status === "string" && item.status) ? item.status : "pending";
      var glyph = st === "completed" ? "✓" : (st === "in_progress" ? "◐" : "○");
      var row = el("div", "plan-item status-" + st);
      row.appendChild(el("span", "plan-glyph", glyph));
      row.appendChild(el("span", "plan-name", (item && item.content != null) ? String(item.content) : ""));
      if (item && item.priority != null) row.appendChild(el("span", "plan-priority", String(item.priority)));
      card.body.appendChild(row);
    });
    scrollBottom();
  }

  /* ==================== I3-C 子代理卡片 & 只读 diff 预览 ====================
   * 铁律：
   *  1. 子代理卡挂在独立的 #subagent-list 上，绝不出现在 #messages 里；进度更新只改
   *     卡片自身节点的 textContent，不重绘消息区、不 scrollBottom()。
   *  2. 子会话（child session）的事件只能进卡片，绝不进主转写。
   *  3. diff 一律由 QidiDiff 生成只读行级视图，全部以 textContent 渲染（防注入）。
   */

  // 不受会话分流影响的全局更新（语义本来就是"属于当前连接"）
  var GLOBAL_SESSION_UPDATES = { model_changed: true, turn_completed: true };
  // 子代理通知本身走父会话通道，即使 sessionId 被写成子会话也照旧进 switch
  var SUBAGENT_SESSION_UPDATES = {
    subagent_spawned: true, subagent_progress: true, subagent_finished: true
  };

  function paramsSessionId(params) {
    if (!params || typeof params !== "object") return null;
    var value = params.sessionId;
    if (value === undefined || value === null || value === "") value = params.session_id;
    if (value === undefined || value === null || value === "") return null;
    return String(value);
  }

  // 当前会话＝已就绪的 sessionId，或正在 load 的会话（replay 早于 load 应答到达）
  function isCurrentSessionId(id) {
    if (id === null) return true;
    if (sessionId !== null && sessionId !== undefined && String(sessionId) === id) return true;
    if (loadingSessionId !== null && loadingSessionId !== undefined && String(loadingSessionId) === id) return true;
    return false;
  }

  function subagentCardForSession(id) {
    if (id === null) return null;
    if (subagentCards[id]) return subagentCards[id];
    if (subagentCardByChildSession[id]) return subagentCardByChildSession[id];
    return null;
  }

  // 返回 "main"（走原 switch）| "subagent"（只更新卡片）| "drop"（丢弃并 debug）
  function sessionUpdateTarget(params, update) {
    var kind = update && update.sessionUpdate;
    if (GLOBAL_SESSION_UPDATES[kind] === true) return "main";
    if (SUBAGENT_SESSION_UPDATES[kind] === true) return "main";
    var id = paramsSessionId(params);
    if (id === null) return "main"; // 缺省容错：沿用旧行为，不误杀
    if (isCurrentSessionId(id)) return "main";
    if (subagentCardForSession(id)) return "subagent";
    console.debug("[qidiiphone] 非当前会话事件，丢弃：session=" + id + " kind=" + kind);
    return "drop";
  }

  // 子会话事件：只更新对应卡片，绝不进主转写
  function routeSubagentSessionUpdate(params, update) {
    var card = subagentCardForSession(paramsSessionId(params));
    if (!card) return;
    if (update.sessionUpdate === "tool_call" || update.sessionUpdate === "tool_call_update") {
      var title = (update.title !== undefined && update.title !== null) ? String(update.title) : "";
      if (!title && update.kind != null) title = kindText(update.kind);
      if (title) setSubagentCurrent(card, title); // 比 tools_used 末项更精确
    }
    // 子会话的 message/thought/plan 等一律不进主消息区
  }

  function setSubagentText(node, text) {
    if (!node) return;
    var value = (text === undefined || text === null) ? "" : String(text);
    node.textContent = value;
    node.classList.toggle("hidden", value === "");
  }

  function subagentContainer() {
    var box = $("subagent-list");
    return box || null;
  }

  function detachNode(node) {
    if (!node) return;
    var parent = node.parentNode || null;
    if (parent && typeof parent.removeChild === "function") { parent.removeChild(node); return; }
    var box = subagentContainer();
    if (box && typeof box.removeChild === "function") {
      try { box.removeChild(node); } catch (e) { /* 已不在容器内 */ }
    }
  }

  function setSubagentCurrent(card, title) {
    if (!card || card.state !== "running") return;
    setSubagentText(card.currentEl, "当前工具：" + title);
  }

  function createSubagentCard(info) {
    if (!info) return null;
    var id = info.subagentId || info.childSessionId;
    if (!id) return null;

    var cardEl = el("div", "subagent-card status-running");
    cardEl.setAttribute("data-subagent-id", String(id));

    var head = el("div", "subagent-head");
    var dot = el("span", "subagent-dot");
    var descEl = el("span", "subagent-desc", info.description || "子代理");
    var typeEl = el("span", "subagent-type", info.subagentType || "subagent");
    head.appendChild(dot);
    head.appendChild(descEl);
    head.appendChild(typeEl);
    cardEl.appendChild(head);

    var meta = el("div", "subagent-meta");
    var statusEl = el("span", "subagent-status", "运行中");
    var currentEl = el("span", "subagent-current", "");
    var durationEl = el("span", "subagent-duration", "");
    var tokensEl = el("span", "subagent-tokens", "");
    var turnsEl = el("span", "subagent-turns", "");
    var ctxEl = el("span", "subagent-context", "");
    var errEl = el("span", "subagent-errors", "");
    [statusEl, currentEl, durationEl, tokensEl, turnsEl, ctxEl, errEl].forEach(function (node) {
      if (node !== statusEl) node.classList.add("hidden");
      meta.appendChild(node);
    });
    cardEl.appendChild(meta);

    var stopEl = el("button", "subagent-stop", "停止");
    stopEl.type = "button";
    stopEl.setAttribute("aria-label", "停止子代理");
    cardEl.appendChild(stopEl);

    var card = {
      id: String(id),
      childSessionId: info.childSessionId ? String(info.childSessionId) : null,
      el: cardEl, dot: dot, descEl: descEl, typeEl: typeEl, statusEl: statusEl,
      currentEl: currentEl, durationEl: durationEl, tokensEl: tokensEl,
      turnsEl: turnsEl, ctxEl: ctxEl, errEl: errEl, stopEl: stopEl,
      state: "running", pending: false, timeoutId: null, requestId: null
    };
    on(stopEl, "click", function (ev) {
      if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
      requestSubagentStop(card);
    });

    subagentCards[card.id] = card;
    if (card.childSessionId) subagentCardByChildSession[card.childSessionId] = card;

    var box = subagentContainer();
    if (box) {
      box.appendChild(cardEl);
      box.classList.remove("hidden");
    }
    return card;
  }

  // 子代理通知是否属于当前会话（父会话）；缺 parent 字段时按"是"处理（缺省容错）
  function subagentBelongsToCurrent(info) {
    if (!info) return false;
    if (!info.parentSessionId) return true;
    if (sessionId === null || sessionId === undefined) {
      return loadingSessionId === null || loadingSessionId === undefined;
    }
    var parent = String(info.parentSessionId);
    if (String(sessionId) === parent) return true;
    if (loadingSessionId !== null && loadingSessionId !== undefined && String(loadingSessionId) === parent) return true;
    return false;
  }

  function applySubagentProgress(card, info) {
    if (!card || !info || card.state !== "running") return;
    if (info.description) setSubagentText(card.descEl, info.description);
    if (info.subagentType) setSubagentText(card.typeEl, info.subagentType);
    if (info.durationMs !== null) setSubagentText(card.durationEl, subagent.formatDuration(info.durationMs));
    if (info.tokensUsed !== null) setSubagentText(card.tokensEl, info.tokensUsed + " tokens");
    if (info.turnCount !== null || info.toolCallCount !== null) {
      setSubagentText(card.turnsEl,
        (info.turnCount || 0) + " 轮 / " + (info.toolCallCount || 0) + " 工具");
    }
    if (info.contextUsagePct !== null) setSubagentText(card.ctxEl, "上下文 " + info.contextUsagePct + "%");
    if (info.errorCount !== null) {
      setSubagentText(card.errEl, info.errorCount > 0 ? "错误 " + info.errorCount : "");
    }
  }

  function applySubagentFinished(card, info) {
    if (!card || !info) return;
    var status = info.status || "";
    setSubagentText(card.descEl, info.description || card.descEl.textContent);
    if (info.durationMs !== null) setSubagentText(card.durationEl, subagent.formatDuration(info.durationMs));
    if (info.tokensUsed !== null) setSubagentText(card.tokensEl, info.tokensUsed + " tokens");
    var turns = info.turns === null ? info.turnCount : info.turns;
    var tools = info.toolCalls === null ? info.toolCallCount : info.toolCalls;
    if (turns !== null || tools !== null) {
      setSubagentText(card.turnsEl, (turns || 0) + " 轮 / " + (tools || 0) + " 工具");
    }
    if (info.error) setSubagentText(card.errEl, "错误：" + info.error);
    finishSubagentCard(card, subagent.statusLabel(status), status);
  }

  function clearSubagentStopTimer(card) {
    if (!card || card.timeoutId === null || card.timeoutId === undefined) return;
    clearTimeout(card.timeoutId);
    card.timeoutId = null;
  }

  function resetSubagentStopButton(card) {
    if (!card || !card.stopEl) return;
    card.stopEl.textContent = "停止";
    card.stopEl.disabled = false;
    card.stopEl.classList.remove("hidden");
  }

  // state = "running" | "finished"；statusText 决定状态点颜色
  function finishSubagentCard(card, label, statusText) {
    if (!card) return;
    clearSubagentStopTimer(card);
    if (card.requestId !== null && pending[card.requestId]) delete pending[card.requestId];
    card.requestId = null;
    card.pending = false;
    if (card.state === "running") {
      card.el.classList.remove("status-running");
      card.el.classList.add("status-" + (statusText || "ended"));
      card.state = "finished";
      finishedSubagentOrder.push(card.id);
    } else {
      card.el.classList.remove("status-completed", "status-failed", "status-cancelled", "status-ended");
      card.el.classList.add("status-" + (statusText || "ended"));
    }
    setSubagentText(card.statusEl, label);
    setSubagentText(card.currentEl, "");
    if (card.stopEl) {
      card.stopEl.disabled = true;
      card.stopEl.classList.add("hidden");
    }
    pruneFinishedSubagents();
  }

  // 已结束卡片最多保留 SUBAGENT_DONE_LIMIT 条（运行中的不计数）
  function pruneFinishedSubagents() {
    while (finishedSubagentOrder.length > SUBAGENT_DONE_LIMIT) {
      var oldId = finishedSubagentOrder.shift();
      var card = subagentCards[oldId];
      if (!card) continue;
      delete subagentCards[oldId];
      if (card.childSessionId) delete subagentCardByChildSession[card.childSessionId];
      detachNode(card.el);
    }
  }

  function resetSubagentCards() {
    Object.keys(subagentCards).forEach(function (id) {
      var card = subagentCards[id];
      if (!card) return;
      clearSubagentStopTimer(card);
      if (card.requestId !== null && pending[card.requestId]) delete pending[card.requestId];
      card.requestId = null;
      card.pending = false;
    });
    subagentCards = Object.create(null);
    subagentCardByChildSession = Object.create(null);
    finishedSubagentOrder = [];
    var box = subagentContainer();
    if (box) {
      box.textContent = ""; // 连子节点一起清掉
      box.classList.add("hidden");
    }
  }

  // 断线时只结算在途的停止请求（卡片与 DOM 保留，重连后靠 list_running 对账）
  function settleSubagentStops() {
    Object.keys(subagentCards).forEach(function (id) {
      var card = subagentCards[id];
      if (!card || !card.pending) return;
      clearSubagentStopTimer(card);
      card.pending = false;
      card.requestId = null;
      resetSubagentStopButton(card);
    });
  }

  function ensureSubagentCard(info) {
    if (!info) return null;
    var card = subagentCardForSession(info.subagentId) ||
      (info.childSessionId ? subagentCardByChildSession[info.childSessionId] : null);
    if (card) return card;
    return createSubagentCard(info);
  }

  function onSubagentSpawned(update) {
    var info = subagent ? subagent.normalizeSubagentUpdate(update) : null;
    if (!info || !info.subagentId) return;
    if (!subagentBelongsToCurrent(info)) {
      console.debug("[qidiiphone] 非当前会话的子代理通知，丢弃：", info.subagentId);
      return;
    }
    var card = ensureSubagentCard(info);
    if (!card) return;
    if (info.description) setSubagentText(card.descEl, info.description);
    if (info.subagentType) setSubagentText(card.typeEl, info.subagentType);
    if (card.state === "running") setSubagentText(card.statusEl, "运行中");
  }

  function onSubagentProgress(update) {
    var info = subagent ? subagent.normalizeSubagentUpdate(update) : null;
    if (!info || !info.subagentId) return;
    if (!subagentBelongsToCurrent(info)) {
      console.debug("[qidiiphone] 非当前会话的子代理进度，丢弃：", info.subagentId);
      return;
    }
    // replay 可能只含 progress（瞬态不持久化，但重连补发可能存在）→ 兜底建卡
    var card = ensureSubagentCard(info);
    applySubagentProgress(card, info);
  }

  function onSubagentFinished(update) {
    var info = subagent ? subagent.normalizeSubagentUpdate(update) : null;
    if (!info || !info.subagentId) return;
    if (!subagentBelongsToCurrent(info)) {
      console.debug("[qidiiphone] 非当前会话的子代理结束通知，丢弃：", info.subagentId);
      return;
    }
    var card = ensureSubagentCard(info);
    applySubagentFinished(card, info);
  }

  /* -------- 停止单个子代理（只停子代理，绝不调用 session/cancel） -------- */
  function requestSubagentStop(card) {
    if (!card || card.state !== "running" || card.pending) return;
    if (!ws || ws.readyState !== 1 /* OPEN */) { toast("连接未就绪，无法停止子代理"); return; }

    var id = nextId();
    card.pending = true;
    card.requestId = id;
    card.stopEl.disabled = true;
    card.stopEl.textContent = "停止中…";
    pending[id] = function (msg) { handleSubagentStopResponse(card, msg); };
    card.timeoutId = setTimeout(function () { onSubagentStopTimeout(card); }, SUBAGENT_CANCEL_TIMEOUT_MS);
    // 冻结契约：CancelSubagentRequest 只有 subagentId（camelCase），多写字段会被忽略、
    // 写错键名会解析失败；注意它没有 sessionId 字段。
    sendRaw({
      jsonrpc: "2.0",
      id: id,
      method: "x.ai/subagent/cancel",
      params: { subagentId: card.id }
    });
  }

  function handleSubagentStopResponse(card, msg) {
    if (!card) return;
    clearSubagentStopTimer(card);
    card.pending = false;
    card.requestId = null;
    if (msg && msg.error) {
      resetSubagentStopButton(card);
      toast("停止失败：" + errorText(msg.error));
      return;
    }
    var parsed = subagent ? subagent.parseCancelResponse(msg || {}) : { kind: "unknown", status: null };
    if (parsed.kind === "cancelled") {
      finishSubagentCard(card, "已停止", "cancelled");
      return;
    }
    if (parsed.kind === "already_finished") {
      var label = subagent ? subagent.statusLabel(parsed.status) : "已结束";
      finishSubagentCard(card, "已结束（" + label + "）", parsed.status || "ended");
      return;
    }
    if (parsed.kind === "not_found") {
      finishSubagentCard(card, "已结束", "ended");
      return;
    }
    // unknown / 老 shell 的 cancelled:false → 不谎报已停止
    resetSubagentStopButton(card);
    toast("停止失败：无法确认子代理状态");
  }

  function onSubagentStopTimeout(card) {
    if (!card || !card.pending) return;
    clearSubagentStopTimer(card);
    if (card.requestId !== null && pending[card.requestId]) delete pending[card.requestId];
    card.requestId = null;
    card.pending = false;
    resetSubagentStopButton(card);
    toast("停止失败：停止请求超时");
  }

  /* -------- 重连/恢复后对账：list_running -------- */
  function reconcileSubagents() {
    if (!subagent || !sessionId || !ws || ws.readyState !== 1 /* OPEN */) return;
    var targetSessionId = String(sessionId);
    request("x.ai/subagent/list_running", { sessionId: targetSessionId })
      .then(function (result) {
        if (sessionId === null || String(sessionId) !== targetSessionId) return;
        applyRunningSubagents(result);
      })
      .catch(function (err) {
        // 对账失败只 debug，不影响主流程
        console.debug("[qidiiphone] 子代理对账失败（忽略）：", errorText(err && err.error ? err.error : err));
      });
  }

  function runningSubagentRows(result) {
    if (result && Array.isArray(result.subagents)) return result.subagents;
    if (result && result.result && Array.isArray(result.result.subagents)) return result.result.subagents;
    return null;
  }

  function applyRunningSubagents(result) {
    var rows = runningSubagentRows(result);
    if (!rows) return; // 形状不符 → 不动 UI
    var alive = Object.create(null);
    rows.forEach(function (raw) {
      var record = subagent ? subagent.normalizeSubagentRecord(raw) : null;
      if (!record || !record.subagentId) return;
      alive[record.subagentId] = true;
      if (record.childSessionId) alive[record.childSessionId] = true;
      var card = subagentCardForSession(record.subagentId);
      if (card) applySubagentProgress(card, record);
    });
    Object.keys(subagentCards).forEach(function (id) {
      var card = subagentCards[id];
      if (!card || card.state !== "running") return;
      if (alive[id]) return;
      if (card.childSessionId && alive[card.childSessionId]) return;
      finishSubagentCard(card, "已结束", "ended");
    });
  }

  /* ------------------------- 只读 diff 视图 ------------------------- */
  function diffLineNo(no) {
    return (no === undefined || no === null) ? "" : String(no);
  }

  function createDiffNode(info) {
    var wrap = el("div", "diff-card");
    var head = el("div", "diff-head");
    var pathEl = el("span", "diff-path", info.path || "（未命名文件）");
    var statsEl = el("span", "diff-stats", "");
    var toggleEl = el("span", "diff-toggle", "展开");
    head.appendChild(pathEl);
    if (!info.hasOld) head.appendChild(el("span", "diff-badge", "新文件"));
    head.appendChild(statsEl);
    head.appendChild(toggleEl);
    wrap.appendChild(head);

    var body = el("div", "diff-body hidden"); // 默认折叠
    var built = diffView
      ? diffView.buildRows(info.oldText, info.newText)
      : { rows: [], added: 0, removed: 0, truncated: false, oversized: false, totalRows: 0 };
    statsEl.textContent = "+" + built.added + " / -" + built.removed;

    built.rows.forEach(function (row) {
      var line = el("div", "diff-row " + (row.tag === "add" ? "add" : (row.tag === "del" ? "del" : "ctx")));
      line.appendChild(el("span", "diff-no", diffLineNo(row.oldNo)));
      line.appendChild(el("span", "diff-no", diffLineNo(row.newNo)));
      // textContent 渲染：diff 文本里的 <img onerror=…> 之类绝不可能变成节点
      line.appendChild(el("span", "diff-text", row.text));
      body.appendChild(line);
    });

    if (built.truncated) {
      var note = built.oversized
        ? "已截断：文件过大，仅显示新文件前 " + built.totalRows + " 行"
        : "已截断，共 " + built.totalRows + " 行";
      body.appendChild(el("div", "diff-note", note));
    }

    wrap.appendChild(body);
    on(head, "click", function () {
      var opening = body.classList.contains("hidden");
      body.classList.toggle("hidden", !opening);
      toggleEl.textContent = opening ? "收起" : "展开";
    });
    return wrap;
  }

  // content 是全量语义：每次重建 diff 区
  function renderToolDiffs(card, infos) {
    if (!card || !card.diffBox) return;
    card.diffBox.textContent = "";
    if (!infos || !infos.length) return;
    infos.forEach(function (info) { card.diffBox.appendChild(createDiffNode(info)); });
  }

  function clearDiffViews() {
    Object.keys(toolCards).forEach(function (key) {
      var card = toolCards[key];
      if (card && card.diffBox) card.diffBox.textContent = "";
    });
    standaloneDiffCards = [];
  }

  // diff_review 目前没有生产者，仅做兼容解析：只在 update 顶层有 content[] 时生效。
  function onDiffReview(update) {
    if (!diffView || !update || !Array.isArray(update.content)) return;
    var infos = [];
    update.content.forEach(function (item) {
      var info = diffView.normalizeContentItem(item);
      if (info) infos.push(info);
    });
    if (!infos.length) return;
    var card = el("div", "tool-card");
    var head = el("div", "tool-head");
    head.appendChild(el("span", "tool-dot"));
    head.appendChild(el("span", "tool-title", "Diff 预览"));
    head.appendChild(el("span", "tool-kind", "diff"));
    card.appendChild(head);
    var diffBox = el("div", "tool-diffs");
    card.appendChild(diffBox);
    card.classList.add("min");
    on(head, "click", function () { card.classList.toggle("min"); });
    renderToolDiffs({ diffBox: diffBox }, infos);
    $("messages").appendChild(card);
    standaloneDiffCards.push(card);
    scrollBottom();
  }

  /* ==================== 统一交互队列（权限 / 计划审批 / 问题） ==================== */
  function handlePermissionRequest(ctx) {
    var entry = { kind: "permission", msg: ctx.raw, params: ctx.params, toolCallId: ctx.toolCallId };
    ctx.onResolved(function () { finishInteraction(entry); });
    enqueueInteraction(entry);
  }

  function handlePlanApprovalRequest(ctx) {
    var normalized = plan.normalizeRequest(ctx.params);
    var entry = {
      kind: "plan",
      msg: ctx.raw,
      params: ctx.params,
      sessionId: normalized.sessionId,
      toolCallId: ctx.toolCallId !== null ? ctx.toolCallId : normalized.toolCallId,
      planContent: normalized.planContent
    };
    ctx.onResolved(function () { finishInteraction(entry); });
    enqueueInteraction(entry);
  }

  function handleQuestionRequest(ctx) {
    var normalized = questions.normalizeRequest(ctx.params);
    var entry = {
      kind: "question",
      msg: ctx.raw,
      params: ctx.params,
      sessionId: normalized.sessionId,
      toolCallId: ctx.toolCallId !== null ? ctx.toolCallId : normalized.toolCallId,
      request: normalized,
      selections: Object.create(null)
    };
    ctx.onResolved(function () { finishInteraction(entry); });
    enqueueInteraction(entry);
  }

  function enqueueInteraction(entry) {
    interactionQueue.push(entry);
    showNextInteraction();
  }

  function showNextInteraction() {
    if (currentInteraction) return;
    while (interactionQueue.length && autoApproveEnabled() && interactionQueue[0].kind === "permission") {
      var autoEntry = interactionQueue.shift();
      sendPermissionResponse(autoEntry, pickAllowOptionId(autoEntry));
      if (autoEntry.toolCallId) interactionRouter.resolve(autoEntry.toolCallId);
    }
    currentInteraction = interactionQueue.length ? interactionQueue.shift() : null;
    if (!currentInteraction) { hideSheets(); notifyMascot({ type: "waiting_end" }); return; }

    notifyMascot({ type: "waiting_start" });
    hideSheets();
    if (currentInteraction.kind === "permission") showPermission(currentInteraction);
    else if (currentInteraction.kind === "plan") showPlanApproval(currentInteraction);
    else if (currentInteraction.kind === "question") showQuestion(currentInteraction);
  }

  function finishInteraction(entry) {
    if (!entry) return;
    interactionQueue = interactionQueue.filter(function (item) { return item !== entry; });
    if (currentInteraction === entry) {
      currentInteraction = null;
      showNextInteraction();
    } else if (!currentInteraction) {
      showNextInteraction();
    }
  }

  function finishCurrentInteraction() {
    var entry = currentInteraction;
    if (!entry) return;
    if (!entry.toolCallId || !interactionRouter.resolve(entry.toolCallId)) finishInteraction(entry);
  }

  function clearInteractions() {
    interactionQueue = [];
    currentInteraction = null;
    interactionRouter.clear();
    hideSheets();
    notifyMascot({ type: "waiting_end" });
  }

  // 保留旧调用点名，避免无关生命周期与重连逻辑改动。
  function clearPermQueue() { clearInteractions(); }

  function showPermission(entry) {
    var params = entry.params || {};
    var tc = (params.toolCall && typeof params.toolCall === "object") ? params.toolCall : {};
    $("perm-tool").textContent = (tc.title != null && tc.title !== "") ? String(tc.title) : "工具权限请求";

    // rawInput 容错：规格放在 toolCall 内，也接受位于 params 顶层
    var rawInput = ("rawInput" in tc) ? tc.rawInput : (("rawInput" in params) ? params.rawInput : undefined);
    var pre = $("perm-input");
    if (rawInput !== undefined && rawInput !== null) { pre.textContent = prettyInput(rawInput); pre.style.display = ""; }
    else { pre.textContent = ""; pre.style.display = "none"; }

    var box = $("perm-options");
    box.innerHTML = "";
    var options = Array.isArray(params.options) ? params.options : [];
    options.forEach(function (opt) {
      var b = el("button", "btn perm-opt", (opt && opt.name != null) ? String(opt.name) : "允许");
      b.type = "button";
      on(b, "click", function () { respondPermission(opt ? opt.optionId : undefined); });
      box.appendChild(b);
    });

    showSheet("permission");
  }

  function showPlanApproval(entry) {
    $("plan-feedback").value = "";
    $("plan-content").innerHTML = entry.planContent.trim() ? renderMarkdown(entry.planContent) : "未提供计划正文";
    showSheet("plan");
  }

  function questionSelection(entry, question) {
    var key = questions.questionKey(question);
    if (!Object.prototype.hasOwnProperty.call(entry.selections, key)) {
      entry.selections[key] = { labels: [], selectedIndices: [], otherSelected: false, otherText: "", preview: "" };
    }
    return entry.selections[key];
  }

  function showQuestion(entry) {
    var box = $("ask-questions");
    box.innerHTML = "";

    entry.request.questions.forEach(function (question, questionIndex) {
      var selection = questionSelection(entry, question);
      var card = el("div", "ask-question");
      card.setAttribute("data-question-index", String(questionIndex));
      card.appendChild(el("div", "ask-question-text", question.question));

      var optionsBox = el("div", "ask-options");
      var optionButtons = [];
      question.options.forEach(function (option, optionIndex) {
        var button = el("button", "ask-option");
        button.type = "button";
        button.setAttribute("data-option-index", String(optionIndex));
        button.appendChild(el("span", "ask-option-label", option.label));
        if (option.description) button.appendChild(el("span", "ask-option-description", option.description));
        optionButtons.push(button);
        optionsBox.appendChild(button);
      });

      var otherButton = el("button", "ask-option ask-other-option", "Other");
      otherButton.type = "button";
      otherButton.setAttribute("data-other", "true");
      optionsBox.appendChild(otherButton);

      var otherWrap = el("div", "ask-other-wrap hidden");
      var otherInput = el("input", "ask-other-input");
      otherInput.type = "text";
      otherInput.placeholder = "输入补充说明";
      otherInput.value = selection.otherText;
      otherWrap.appendChild(otherInput);

      var preview = el("pre", "ask-preview hidden");
      card.appendChild(optionsBox);
      card.appendChild(otherWrap);
      card.appendChild(preview);
      box.appendChild(card);

      function syncQuestionCard() {
        optionButtons.forEach(function (button, index) {
          var selected = selection.selectedIndices.indexOf(index) !== -1;
          button.classList.toggle("selected", selected);
          button.setAttribute("aria-pressed", selected ? "true" : "false");
        });
        var otherSelected = selection.otherSelected === true;
        otherButton.classList.toggle("selected", otherSelected);
        otherButton.setAttribute("aria-pressed", otherSelected ? "true" : "false");
        otherWrap.classList.toggle("hidden", !otherSelected);
        var previewText = "";
        if (!questions.isMulti(question) && selection.selectedIndices.length === 1) {
          var selectedOption = question.options[selection.selectedIndices[0]];
          previewText = selectedOption && selectedOption.preview ? selectedOption.preview : "";
        }
        preview.textContent = previewText;
        preview.classList.toggle("hidden", previewText === "");
      }

      optionButtons.forEach(function (button, index) {
        on(button, "click", function () {
          if (questions.isMulti(question)) {
            var selected = selection.selectedIndices.indexOf(index);
            if (selected === -1) selection.selectedIndices.push(index);
            else selection.selectedIndices.splice(selected, 1);
            selection.preview = "";
          } else {
            selection.selectedIndices = [index];
            selection.labels = [];
            selection.otherSelected = false;
            selection.otherText = "";
            otherInput.value = "";
            selection.preview = question.options[index].preview || "";
          }
          syncQuestionCard();
        });
      });

      on(otherButton, "click", function () {
        if (questions.isMulti(question)) {
          selection.otherSelected = !selection.otherSelected;
          selection.preview = "";
        } else {
          selection.labels = [];
          selection.selectedIndices = [];
          selection.otherSelected = true;
          selection.preview = "";
        }
        syncQuestionCard();
        if (selection.otherSelected) otherInput.focus();
      });
      on(otherInput, "input", function () { selection.otherText = otherInput.value; });
      syncQuestionCard();
    });

    var isPlan = entry.request.mode === "plan";
    $("ask-chat").classList.toggle("hidden", !isPlan);
    $("ask-skip").classList.toggle("hidden", !isPlan);
    showSheet("question");
  }

  function sendQuestionResponse(entry, result) {
    if (!ws || ws.readyState !== 1 /* OPEN */) {
      toast("连接未就绪，无法发送回答");
      return false;
    }
    try {
      sendRaw({ jsonrpc: "2.0", id: entry.msg.id, result: result });
    } catch (err) {
      toast("发送回答失败：" + errorText(err));
      return false;
    }
    if (!entry.toolCallId || !interactionRouter.resolve(entry.toolCallId)) finishInteraction(entry);
    return true;
  }

  function submitQuestion() {
    var entry = currentInteraction;
    if (!entry || entry.kind !== "question") return;
    var result = questions.response("accepted", {
      questions: entry.request.questions,
      selections: entry.selections
    });
    if (!Object.keys(result.answers).length) {
      toast("请至少回答一个问题");
      return;
    }
    sendQuestionResponse(entry, result);
  }

  function cancelQuestion() {
    var entry = currentInteraction;
    if (!entry || entry.kind !== "question") return;
    sendQuestionResponse(entry, questions.response("cancelled"));
  }

  function respondQuestionPlanAction(outcome) {
    var entry = currentInteraction;
    if (!entry || entry.kind !== "question" || entry.request.mode !== "plan") return;
    if (outcome !== "chat_about_this" && outcome !== "skip_interview") return;
    sendQuestionResponse(entry, questions.response(outcome, {
      questions: entry.request.questions,
      selections: entry.selections
    }));
  }

  function sendPermissionResponse(entry, optionId) {
    if (!entry || entry.kind !== "permission") return;
    var id = entry.msg.id; // 反向请求原 id，必须原样回传
    var payload;
    if (optionId !== undefined && optionId !== null) {
      payload = { jsonrpc: "2.0", id: id, result: { outcome: { outcome: "selected", optionId: optionId } } };
    } else {
      payload = { jsonrpc: "2.0", id: id, result: { outcome: { outcome: "cancelled" } } };
    }
    sendRaw(payload);
  }

  function pickAllowOptionId(entry) {
    var options = (entry && entry.params && Array.isArray(entry.params.options)) ? entry.params.options : [];
    var allowAlways = null;
    var allowOnce = null;
    var firstAllowed = null;
    for (var i = 0; i < options.length; i += 1) {
      var opt = options[i];
      if (!opt) continue;
      var rawId = opt.optionId !== undefined ? opt.optionId : opt.option_id;
      var id = rawId === undefined || rawId === null ? "" : String(rawId);
      var name = opt.name !== undefined && opt.name !== null ? String(opt.name) : "";
      var combo = (id + " " + name).toLowerCase();
      if (/reject|deny|cancel|拒绝|取消/.test(combo)) continue;
      if (id === "allow-once") { allowOnce = allowOnce === null ? rawId : allowOnce; continue; }
      if (id === "always-allow" || id.indexOf("allow-always") === 0 || id === "allow-edits-session") {
        allowAlways = allowAlways === null ? rawId : allowAlways;
        continue;
      }
      if (/allow|允许|approve|yes/.test(combo) && firstAllowed === null) firstAllowed = rawId;
    }
    if (allowAlways !== null) return allowAlways;
    if (allowOnce !== null) return allowOnce;
    if (firstAllowed !== null) return firstAllowed;
    return options.length ? (options[0].optionId !== undefined ? options[0].optionId : options[0].option_id) : undefined;
  }

  function respondPermission(optionId) {
    if (!currentInteraction || currentInteraction.kind !== "permission") return;
    var entry = currentInteraction;
    sendPermissionResponse(entry, optionId);
    finishCurrentInteraction();
  }

  function onPermissionAutoClick() {
    if (!currentInteraction || currentInteraction.kind !== "permission") return;
    var entry = currentInteraction;
    setAutoApprove(true);
    var queuedPerms = interactionQueue.filter(function (item) { return item && item.kind === "permission"; });
    interactionQueue = interactionQueue.filter(function (item) { return !item || item.kind !== "permission"; });
    queuedPerms.forEach(function (item) {
      sendPermissionResponse(item, pickAllowOptionId(item));
      if (item.toolCallId) interactionRouter.resolve(item.toolCallId);
    });
    sendPermissionResponse(entry, pickAllowOptionId(entry));
    finishCurrentInteraction();
    toast("自动批准已开启：后续操作不再逐项询问");
  }

  function cancelPermission() {
    if (!currentInteraction || currentInteraction.kind !== "permission") return;
    var id = currentInteraction.msg.id;
    sendRaw({ jsonrpc: "2.0", id: id, result: { outcome: { outcome: "cancelled" } } });
    permissionFailureInTurn = true;   // UX-2：权限请求失败 → cancelled 时额外提示可重试
    finishCurrentInteraction();
  }

  function respondPlanApproval(outcome, feedback) {
    var entry = currentInteraction;
    if (!entry || entry.kind !== "plan") return;
    if (outcome === "cancelled") {
      feedback = typeof feedback === "string" ? feedback.trim() : "";
      if (!feedback) {
        toast("请填写修改意见");
        $("plan-feedback").focus();
        return;
      }
    }
    if (!ws || ws.readyState !== 1 /* OPEN */) {
      toast("连接未就绪，无法发送计划审批");
      return;
    }
    var payload = {
      jsonrpc: "2.0",
      id: entry.msg.id,
      result: plan.response(outcome, feedback)
    };
    sendRaw(payload);
    if (!entry.toolCallId || !interactionRouter.resolve(entry.toolCallId)) finishInteraction(entry);
  }

  function showSheet(kind) {
    $("perm-sheet").classList.toggle("hidden", kind !== "permission");
    $("plan-sheet").classList.toggle("hidden", kind !== "plan");
    $("ask-sheet").classList.toggle("hidden", kind !== "question");
  }

  function hideSheets() {
    $("perm-sheet").classList.add("hidden");
    $("plan-sheet").classList.add("hidden");
    $("ask-sheet").classList.add("hidden");
    closeModelSheet();
    closeVoiceGuide();
  }

  /* ============================ 菜单动作（P8） ============================ */
  function onNewSession() {
    $("menu").classList.add("hidden");
    var oldId = sessionId;
    var go = function () {
      resetReplayState();
      lastEventId = null;
      clearPermQueue();
      resetModeState();
      resetModelState();
      resetTurnRefs();
      clearMessages();
      setHeaderTitle("");
      request("session/new", sessionNewParams())
        .then(function (res) {
          if (!res || !res.sessionId) { toast("新建会话失败：服务端未返回 sessionId"); return; }
          applyModelState(res.models);
          applySessionConfig(res._meta);
          sessionId = res.sessionId;
          cursorStore.delete(sessionId);
          store(LS.sessionId, sessionId);
          updateHeader();
          setTurnState("idle");
          showView("chat");
          toast("已新建会话");
        })
        .catch(function (err) {
          // P3：auth_required（PC 未登录）→ 中文 toast + 返回连接页
          if (isAuthRequired(err)) {
            toast("PC 端 qidi 未登录，请先在电脑上完成登录");
            closeSocket(true);
            showView("connect");
            return;
          }
          toast("新建会话失败：" + errorText(err && err.error ? err.error : err));
        });
    };
    if (oldId) {
      // 先从旧会话 detach（成功失败均继续），再走 P3；不 terminal close
      var rel = request("x.ai/session/detach", { sessionId: oldId }).catch(function () { /* 忽略 */ });
      Promise.race([rel, delay(1500)]).then(go);
    } else {
      go();
    }
  }

  // ===== 会话列表（聊天软件主页） =====
  function openHistory() {
    $("menu").classList.add("hidden");
    showView("list");
    loadSessionList();
  }

  function sessionSearchQuery() {
    var input = $("session-search");
    return input && typeof input.value === "string" ? input.value.trim() : "";
  }

  function setSessionListNotice(text) {
    var notice = $("session-list-notice");
    notice.textContent = text || "";
    notice.classList.toggle("hidden", !text);
  }

  function resetSessionList() {
    sessionListSequence += 1;
    closeSessionRowMenu();
    if (sessionSearchTimer !== null) {
      clearTimeout(sessionSearchTimer);
      sessionSearchTimer = null;
    }
    sessionListState = "idle";
    sessionListItems = [];
    sessionListError = "";
    setSessionListNotice("");
  }

  /* ===== UX-1：会话列表本地缓存（按 cwd 复用，不随 resetSessionList 清空） ===== */
  function readSessionListCache() {
    var raw = load(LS.sessionList);
    if (!raw) return null;
    try {
      var parsed = JSON.parse(raw);
      if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.items)) return null;
      return parsed;
    } catch (e) {
      return null; // 脏数据当没有缓存，绝不让它拖垮列表
    }
  }

  function writeSessionListCache(cwd, items) {
    if (!cwd || !Array.isArray(items)) return;
    try {
      store(LS.sessionList, JSON.stringify({
        cwd: String(cwd),
        at: Date.now(),
        items: items.slice(0, SESSION_LIST_CACHE_LIMIT)
      }));
    } catch (e) { /* 隐私模式 / 配额超限：忽略 */ }
  }

  /* 命中条件：缓存 cwd 与当前连接一致，且确实有行（空缓存不值得先闪一下空态）。 */
  function cachedSessionListFor(cwd) {
    if (!cwd) return null;
    var cache = readSessionListCache();
    if (!cache || cache.cwd !== String(cwd)) return null;
    return cache.items.length ? cache.items : null;
  }

  /* 无数据时的占位骨架（6 行），比一行"正在加载会话…"更能说明"马上就来"。 */
  function renderSessionListSkeleton(box) {
    for (var i = 0; i < 6; i += 1) {
      var row = el("div", "session-skeleton");
      row.appendChild(el("div", "skeleton-avatar"));
      var mid = el("div", "skeleton-mid");
      mid.appendChild(el("div", "skeleton-line skeleton-title"));
      mid.appendChild(el("div", "skeleton-line skeleton-sub"));
      row.appendChild(mid);
      box.appendChild(row);
    }
  }

  function fmtTime(t) {
    if (t === undefined || t === null || t === "") return "";
    var d = new Date(t);
    if (isNaN(d.getTime())) return "";
    var now = new Date();
    var sameDay = d.toDateString() === now.toDateString();
    var hh = String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0");
    if (sameDay) return hh;
    var yesterday = new Date(now.getTime() - 86400000);
    if (d.toDateString() === yesterday.toDateString()) return "昨天";
    return (d.getMonth() + 1) + "/" + (d.getDate());
  }

  function normalizeServerSessions(result) {
    var rows = [];
    if (result && result.result && Array.isArray(result.result.sessions)) {
      rows = result.result.sessions;
    } else if (result && Array.isArray(result.sessions)) {
      rows = result.sessions;
    }
    var sessions = [];
    var seen = Object.create(null);
    rows.forEach(function (item) {
      if (!item || typeof item !== "object") return;
      var rawId = item.sessionId !== undefined ? item.sessionId : item.session_id;
      if ((typeof rawId !== "string" && typeof rawId !== "number") || rawId === "") return;
      var id = String(rawId);
      if (!id || seen[id]) return;
      var rawTitle = (typeof item.title === "string" && item.title.trim()) ? item.title.trim() : "";
      var rawSummary = (typeof item.summary === "string" && item.summary.trim()) ? item.summary.trim() : "";
      var rawFirst = (typeof item.firstPrompt === "string" && item.firstPrompt.trim()) ? item.firstPrompt.trim() :
        ((typeof item.first_prompt === "string" && item.first_prompt.trim()) ? item.first_prompt.trim() : "");
      var title = rawTitle || rawSummary || rawFirst || ("会话 " + id.slice(0, 8));
      var preview = (rawFirst || rawSummary || rawTitle || "").replace(/\s+/g, " ").trim();
      if (preview.length > 120) preview = preview.slice(0, 120) + "…";
      var updatedAt = (item.updatedAt !== undefined && item.updatedAt !== null && item.updatedAt !== "")
        ? item.updatedAt : item.lastActiveAt;
      var sessionMeta = item._meta && item._meta["x.ai/session"];
      var kind = sessionMeta && typeof sessionMeta.kind === "string" ? sessionMeta.kind : "";
      // I3-B2：worktree 父会话判定。服务端行是 MergedSession 的 camelCase 展开，
      // worktree 会话带 sessionKind === "worktree"（或 worktreeLabel）；缺失即视为非 worktree。
      var rowSessionKind = typeof item.sessionKind === "string" ? item.sessionKind :
        (sessionMeta && typeof sessionMeta.sessionKind === "string" ? sessionMeta.sessionKind : "");
      var worktreeLabel = typeof item.worktreeLabel === "string" ? item.worktreeLabel :
        (sessionMeta && typeof sessionMeta.worktreeLabel === "string" ? sessionMeta.worktreeLabel : "");
      var metaWorktree = !!(sessionMeta && sessionMeta.worktree === true);
      var numMessages = Number.isFinite(Number(item.numMessages !== undefined ? item.numMessages : item.num_messages))
        ? Number(item.numMessages !== undefined ? item.numMessages : item.num_messages) : 0;
      seen[id] = true;
      sessions.push({
        id: id,
        title: title,
        preview: preview,
        numMessages: numMessages,
        cwd: typeof item.cwd === "string" ? item.cwd : "",
        t: updatedAt,
        kind: kind,
        worktree: kind === "build" && (rowSessionKind === "worktree" || worktreeLabel !== "" || metaWorktree),
        server: true
      });
    });
    return sessions;
  }

  function localHistoryForQuery(query) {
    var q = query.toLowerCase();
    return readHistory().filter(function (item) {
      return item && item.id !== undefined && item.id !== null && item.id !== "";
    }).map(function (item) {
      var localTitle = item.title || ("会话 " + String(item.id).slice(0, 8));
      return {
        id: String(item.id),
        title: localTitle,
        preview: (typeof item.preview === "string" && item.preview) ? item.preview : localTitle,
        numMessages: item.numMessages || 0,
        cwd: typeof item.cwd === "string" ? item.cwd : "",
        t: item.t,
        kind: "",
        server: false
      };
    }).filter(function (item) {
      if (!q) return true;
      return (item.title + " " + item.id + " " + item.cwd).toLowerCase().indexOf(q) !== -1;
    });
  }

  /* ---- I3-B2 会话行容器 + 「⋯」动作菜单 ----
   * 结构：div.session-row-wrap（容器，不处理点击）
   *         ├─ button.session-row（原有打开会话语义，全部 data-* 与 current 保留在这）
   *         └─ button.session-more「⋯」（仅 server===true 且 cwd 非空的行）
   * 铁律：不嵌套 button；「⋯」点击不得触发 openSessionFromList。
   */
  function canForkRow(item) {
    return !!item && item.server === true && typeof item.cwd === "string" && item.cwd !== "";
  }

  function canManageSessionRow(item) {
    return !!item && item.id !== undefined && item.id !== null && String(item.id) !== "";
  }

  function appendSessionRow(box, item) {
    var wrap = el("div", "session-row-wrap");
    wrap.setAttribute("data-session-row", String(item.id));

    var row = el("button", "session-row session-open");
    row.type = "button";
    row.setAttribute("data-session-id", item.id);
    row.setAttribute("data-session-source", item.server ? "server" : "local");
    if (item.kind) row.setAttribute("data-session-kind", item.kind);
    var av = el("img", "avatar"); av.src = "mascot.png"; av.alt = "";
    var mid = el("div", "session-mid");
    mid.appendChild(el("div", "session-name", item.title));
    var previewParts = [];
    if (item.cwd) previewParts.push(cwdTail(item.cwd));
    if (item.kind) previewParts.push(item.kind);
    previewParts.push(item.id.slice(0, 8));
    var metaLine = previewParts.join(" · ");
    var previewLine = item.preview ? (String(item.preview) + " · " + metaLine) : metaLine;
    if (item.preview && item.numMessages > 0) {
      previewLine = String(item.preview) + " · " + item.numMessages + " 条 · " + metaLine;
    }
    mid.appendChild(el("div", "session-preview", previewLine));
    row.appendChild(av); row.appendChild(mid);
    row.appendChild(el("div", "session-time", fmtTime(item.t)));
    if (String(item.id) === String(sessionId)) row.classList.add("current");
    on(row, "click", function () { openSessionFromList(item.id); });
    wrap.appendChild(row);

    if (canManageSessionRow(item)) {
      var more = el("button", "session-more", "⋯");
      more.type = "button";
      more.setAttribute("data-session-more", String(item.id));
      more.setAttribute("aria-label", "会话操作：" + item.title);
      more.setAttribute("aria-haspopup", "menu");
      on(more, "click", function (ev) {
        if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation(); // 不触发行的打开 / 不冒泡到 document
        openSessionRowMenu(item);
      });
      wrap.appendChild(more);
    }

    box.appendChild(wrap);
  }

  function setForkBusy(value) {
    forkBusy = !!value;
    var btn = $("session-action-fork");
    if (!btn) return;
    var unavailable = forkBusy || !canForkRow(sessionActionItem);
    btn.disabled = unavailable;
    btn.setAttribute("aria-disabled", unavailable ? "true" : "false");
  }

  function closeSessionRowMenu() {
    sessionActionItem = null;
    sessionDeleteArmed = false;
    var menu = $("session-action-menu");
    if (menu) menu.classList.add("hidden");
    var backdrop = $("session-action-backdrop");
    if (backdrop) backdrop.classList.add("hidden");
  }

  function openSessionRowMenu(item) {
    if (!canManageSessionRow(item)) return;
    sessionActionItem = item;
    sessionDeleteArmed = false;
    var title = $("session-action-title");
    if (title) title.textContent = "会话 " + String(item.id).slice(0, 8); // 纯文本，textContent 天然转义
    var forkBtn = $("session-action-fork");
    if (forkBtn) {
      var canFork = canForkRow(item);
      forkBtn.classList.toggle("hidden", !canFork);
      forkBtn.disabled = !canFork || forkBusy;
      forkBtn.setAttribute("aria-disabled", (!canFork || forkBusy) ? "true" : "false");
    }
    var delBtn = $("session-action-delete");
    if (delBtn) {
      delBtn.textContent = "删除会话";
      delBtn.disabled = false;
      delBtn.setAttribute("aria-disabled", "false");
    }
    setForkBusy(forkBusy); // 同步菜单项 disabled 状态
    var backdrop = $("session-action-backdrop");
    if (backdrop) backdrop.classList.remove("hidden");
    var menu = $("session-action-menu");
    if (menu) menu.classList.remove("hidden");
  }

  function onForkRowClick(ev) {
    if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
    var item = sessionActionItem;
    closeSessionRowMenu();
    forkServerSession(item);
  }

  function removeLocalHistoryEntry(id) {
    var sid = String(id);
    var next = readHistory().filter(function (item) { return !item || String(item.id) !== sid; });
    writeHistory(next);
  }

  function deleteSessionRow(item) {
    if (!item) return;
    var id = String(item.id);
    var done = function () {
      removeLocalHistoryEntry(id);
      sessionListItems = sessionListItems.filter(function (row) { return !row || String(row.id) !== id; });
      if (sessionListState === "ready" || sessionListState === "empty") {
        sessionListState = sessionListItems.length ? "ready" : "empty";
        if (conn && conn.cwd) writeSessionListCache(conn.cwd, sessionListItems);
      }
      closeSessionRowMenu();
      if (String(sessionId) === id) {
        sessionId = null;
        drop(LS.sessionId);
        resetReplayState();
        lastEventId = null;
        clearPermQueue();
        resetModelState();
        resetTurnRefs();
        setTurnState("idle");
        clearMessages();
        setHeaderTitle("");
        showView("list");
        renderSessionList();
        toast("已删除当前会话");
      } else {
        renderSessionList();
        toast("已删除会话 " + id.slice(0, 8));
      }
    };
    if (!item.server) {
      done();
      return;
    }
    if (!connected || !ws || ws.readyState !== 1 /* OPEN */) {
      toast("请先连接");
      return;
    }
    var params = { sessionId: id };
    if (item.cwd) params.cwd = item.cwd;
    if (item.kind === "chat") params.kind = "chat";
    request("x.ai/session/delete", params).then(done).catch(function (err) {
      toast("删除失败：" + errorText(err && err.error ? err.error : err));
    });
  }

  function onDeleteSessionClick(ev) {
    if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
    var item = sessionActionItem;
    if (!item) return;
    var btn = $("session-action-delete");
    if (!sessionDeleteArmed) {
      sessionDeleteArmed = true;
      if (btn) btn.textContent = "再次点击确认删除";
      return;
    }
    sessionDeleteArmed = false;
    closeSessionRowMenu();
    deleteSessionRow(item);
  }

  // 兼容 result.newSessionId / result.result.newSessionId / 裸对象；缺失或空 → null
  function forkResponseSessionId(result) {
    var raw = null;
    if (result && typeof result === "object") {
      if (typeof result.newSessionId === "string") raw = result.newSessionId;
      else if (result.result && typeof result.result === "object" && typeof result.result.newSessionId === "string") {
        raw = result.result.newSessionId;
      }
    }
    var id = raw === null ? "" : raw.trim();
    return id ? id : null;
  }

  function forkFail(err) {
    setForkBusy(false);
    toast("Fork 失败：" + errorText(err && err.error ? err.error : err));
  }

  function forkServerSession(item) {
    if (forkBusy) { toast("Fork 请求进行中，请稍候"); return; }
    if (!canForkRow(item)) { toast("该会话不支持 Fork"); return; }
    if (!connected || !ws || ws.readyState !== 1 /* OPEN */) { toast("请先连接"); return; }
    if (turnState === "running") { toast("当前回合进行中，请稍后再试"); return; }

    var oldId = sessionId;
    var parentCwd = item.cwd;
    setForkBusy(true);

    // 冻结契约：恰好四个字段；禁止 targetPromptIndex / newSessionId / newModelId。
    var params = {
      sourceSessionId: String(item.id),
      sourceCwd: parentCwd,
      newCwd: parentCwd,
      sessionKind: "fork"
    };
    if (item.worktree) params.sourceWorkspaceDir = parentCwd; // 镜像 TUI：worktree 父会话传父 cwd

    request("x.ai/session/fork", params).then(function (result) {
      var newId = forkResponseSessionId(result);
      if (!newId) { forkFail("服务端未返回新会话 ID"); return; }

      // 成功之后才 detach 旧会话（不等待应答），再用父会话 cwd 载入子会话。
      if (oldId) request("x.ai/session/detach", { sessionId: oldId }).catch(function () { /* 忽略 */ });
      resetReplayState();
      lastEventId = null;
      clearPermQueue();
      resetModelState();
      setHeaderTitle("");

      request("session/load", prepareSessionLoad(newId, false, parentCwd)).then(function (loadResult) {
        applyModelState(loadResult && loadResult.models);
        applySessionConfig(loadResult && loadResult._meta);
        finishSessionLoad();
        sessionId = newId;
        store(LS.sessionId, newId);
        updateHeader();
        rememberSession(newId, true);
        setForkBusy(false);
        showView("chat");
        toast("已 Fork 新会话 " + newId.slice(0, 8));
      }).catch(function (err) {
        failSessionLoad(newId);
        forkFail("载入新会话失败：" + errorText(err && err.error ? err.error : err));
      });
    }).catch(forkFail);
  }

  function renderSessionList() {
    var box = $("session-list");
    if (!box) return;
    box.innerHTML = "";
    var query = sessionSearchQuery();

    if (sessionListState === "loading") {
      setSessionListNotice("");
      box.appendChild(el("div", "list-status", "正在加载会话…"));
      var pendingLocal = localHistoryForQuery(query);
      // UX-1：有本地历史就直接用（不叠骨架），否则画 6 行骨架占位
      if (!pendingLocal.length) renderSessionListSkeleton(box);
      pendingLocal.forEach(function (item) { appendSessionRow(box, item); });
      return;
    }

    setSessionListNotice("");
    if (sessionListState === "error") {
      var fallback = localHistoryForQuery(query);
      if (fallback.length) {
        setSessionListNotice("服务器会话加载失败，已显示本地历史" + (sessionListError ? "：" + sessionListError : ""));
        fallback.forEach(function (item) { appendSessionRow(box, item); });
      } else {
        box.appendChild(el("div", "list-empty", "暂时无法加载会话" + (sessionListError ? "：" + sessionListError : "")));
      }
      return;
    }

    if (sessionListState === "ready") {
      if (!sessionListItems.length) {
        box.appendChild(el("div", "list-empty", query ? "没有匹配的会话。" : "还没有会话。"));
        return;
      }
      sessionListItems.forEach(function (item) { appendSessionRow(box, item); });
      return;
    }

    if (sessionListState === "empty") {
      box.appendChild(el("div", "list-empty", query ? "没有匹配的会话。" : "还没有会话。\n点右上角 ＋ 开一个，\n或者等电脑端给你派活。"));
      return;
    }

    var local = localHistoryForQuery(query);
    if (local.length) local.forEach(function (item) { appendSessionRow(box, item); });
    else box.appendChild(el("div", "list-empty", "还没有会话。\n点右上角 ＋ 开一个，\n或者等电脑端给你派活。"));
  }

  function failSessionList(sequence, err) {
    if (sequence !== sessionListSequence) return;
    sessionListState = "error";
    sessionListError = errorText(err && err.error ? err.error : err);
    renderSessionList();
  }

  function loadSessionList() {
    if (sessionSearchTimer !== null) {
      clearTimeout(sessionSearchTimer);
      sessionSearchTimer = null;
    }
    var sequence = ++sessionListSequence;
    var query = sessionSearchQuery();
    // UX-1：只有"无搜索词"才认缓存；搜索一律问服务端（缓存里是未过滤的全量）。
    var cached = query ? null : cachedSessionListFor(conn ? conn.cwd : null);
    sessionListError = "";
    if (cached) {
      // 秒开：先把缓存当结果渲染，再后台刷新（不阻塞、不闪 loading）
      sessionListItems = cached;
      sessionListState = "ready";
      renderSessionList();
    } else {
      sessionListState = "loading";
      renderSessionList();
    }
    if (!connected || !conn || !ws || ws.readyState !== 1 /* OPEN */) {
      if (cached) { setSessionListNotice(SESSION_LIST_CACHE_NOTICE); return; }
      failSessionList(sequence, "连接未就绪");
      return;
    }
    var params = { cwd: conn.cwd };
    if (query) params.query = query;
    params.limit = 50;
    request("x.ai/session/list", params)
      .then(function (result) {
        if (sequence !== sessionListSequence) return;
        sessionListItems = normalizeServerSessions(result);
        sessionListState = sessionListItems.length ? "ready" : "empty";
        // 只缓存未过滤的全量结果，避免把搜索结果当成"上次结果"秒开
        if (!query) writeSessionListCache(conn.cwd, sessionListItems);
        renderSessionList();
      })
      .catch(function (err) {
        if (sequence !== sessionListSequence) return;
        if (cached) {
          // 刷新失败不清缓存：用户看到的是上次结果 + 一条非阻塞提示
          sessionListItems = cached;
          sessionListState = "ready";
          sessionListError = "";
          renderSessionList();
          setSessionListNotice(SESSION_LIST_CACHE_NOTICE);
          return;
        }
        failSessionList(sequence, err);
      });
  }

  function scheduleSessionSearch() {
    sessionListSequence += 1;
    var sequence = sessionListSequence;
    if (sessionSearchTimer !== null) clearTimeout(sessionSearchTimer);
    sessionListState = "loading";
    sessionListError = "";
    renderSessionList();
    sessionSearchTimer = setTimeout(function () {
      sessionSearchTimer = null;
      if (sequence !== sessionListSequence) return;
      loadSessionList();
    }, SESSION_SEARCH_DEBOUNCE_MS);
  }

  function openSessionFromList(id) {
    if (String(id) === String(sessionId)) { showView("chat"); return; }
    resumeSession(id);
  }

  function resumeSession(id) {
    var histSheet = $("hist-sheet");
    if (histSheet) histSheet.classList.add("hidden");
    if (!connected || !conn) { toast("请先连接"); return; }
    if (turnState === "running") { toast("当前回合进行中，请稍后再试"); return; }
    if (!sessionId) { toast("会话尚未就绪"); return; }
    if (String(id) === String(sessionId)) { toast("已经是当前会话"); return; }
    var oldId = sessionId;
    resetReplayState();
    lastEventId = null;
    clearPermQueue();
    resetModelState();
    resetTurnRefs();
    setTurnState("idle");
    request("x.ai/session/detach", { sessionId: oldId }).catch(function () { /* 忽略 */ });
    setHeaderTitle("");
    var resumeEpoch = ++sessionLoadEpoch;
    withTimeout(request("session/load", prepareSessionLoad(id, false)), SESSION_LOAD_TIMEOUT_MS, "session-load-timeout")
      .then(function (result) {
        if (resumeEpoch !== sessionLoadEpoch) return;
        applyModelState(result && result.models);
        applySessionConfig(result && result._meta);
        finishSessionLoad();
        sessionId = id;
        store(LS.sessionId, id);
        updateHeader();
        rememberSession(id, false);
        showView("chat");
        toast("已恢复历史会话");
      })
      .catch(function (err) {
        if (resumeEpoch !== sessionLoadEpoch) return;
        setSessionLoading(false);
        failSessionLoad(id);
        toast((err && err.kind === "session-load-timeout") ? "会话加载超时，请重试" : "恢复失败：" + errorText(err && err.error ? err.error : err));
      });
  }

  function onDisconnect() {
    $("menu").classList.add("hidden");
    if (turnState === "running") { toast("当前回合进行中，请先取消或等待完成"); return; }
    // UX-1：用户主动断开 → 暂停自动连接（resume 不动，下次手动连上仍恢复会话）
    store(LS.autoConnect, "0");
    // UX-3：只有用户主动断开才停后台保活；网络断开/重连走 enterReconnectFlow，不经过这里。
    setBackgroundKeepAlive(false);
    // 断开仅关闭本端 WebSocket；会话生命周期交给 leader，不发送 detach/terminal close。
    closeSocket(true);
    showView("connect");
  }

  /* ============================ DOM 渲染工具 ============================ */
  function appendAssistantBubble() {
    var row = el("div", "row assistant");
    var av = el("img", "avatar"); av.src = "mascot.png"; av.alt = "";
    var b = el("div", "bubble assistant");
    row.appendChild(av); row.appendChild(b);
    $("messages").appendChild(row);
    return b;
  }
  function appendUserBubble(text) {
    var row = el("div", "row user");
    row.appendChild(el("div", "bubble user", text)); // 纯文本（textContent 天然转义）
    $("messages").appendChild(row);
    scrollBottom();
  }
  function addSystem(text) {
    $("messages").appendChild(el("div", "sys", text));
    scrollBottom();
  }
  function clearMessages() {
    resetInterjections();
    clearDiffViews();       // I3-C：diff 节点引用（DOM 随 innerHTML 一起丢）
    resetSubagentCards();   // I3-C：子代理卡在独立容器里，必须显式清
    revokeAudioUrls();      // Voice-1：语音气泡的 Blob URL 随 DOM 一起销毁
    notifyMascot({ type: "reset" }); // 语音气泡被清掉时不会触发 ended，复位形象避免卡在「说话中」
    $("messages").innerHTML = "";
  }
  function scrollBottom() { var m = $("messages"); m.scrollTop = m.scrollHeight; }

  function cwdTail(p) {
    if (!p) return "会话";
    var parts = String(p).split(/[\\/]+/).filter(function (x) { return x.length > 0; });
    return parts.length ? parts[parts.length - 1] : String(p);
  }
  function updateHeader() {
    $("head-cwd").textContent = cwdTail(conn ? conn.cwd : "");
    var st = $("head-status");
    if (st && turnState !== "running") st.textContent = sessionId ? ("会话 " + String(sessionId).slice(0, 8)) : "未连接";
    var foot = $("foot-server");
    if (foot) foot.textContent = conn ? (conn.url.replace(/^wss?:\/\//, "") + " · " + cwdTail(conn.cwd)) : "—";
    updateModelControls();
  }
  // P6 session_info_update：update.sessionInfo.title
  function setHeaderTitle(t) {
    var n = $("head-title");
    if (!n) return;
    n.textContent = t || "";
    n.classList.toggle("hidden", !t);
  }

  function showView(name) {
    $("view-connect").classList.toggle("hidden", name !== "connect");
    $("view-list").classList.toggle("hidden", name !== "list");
    $("view-chat").classList.toggle("hidden", name !== "chat");
    var dot = $("chat-dot");
    if (dot) dot.classList.toggle("off", !connected);
    if (name === "list") renderSessionList();
    if (name === "chat") { updateHeader(); scrollBottom(); }
  }

  function bannerPair() {
    var inChat = !$("view-chat").classList.contains("hidden");
    return inChat
      ? { box: $("banner-chat"), text: $("banner-text-chat"), retry: $("btn-retry-chat") }
      : { box: $("banner"), text: $("banner-text"), retry: $("btn-retry") };
  }
  function showBanner(text, isError) {
    var p = bannerPair();
    p.text.textContent = text;
    p.box.classList.remove("hidden");
    p.box.classList.toggle("error", !!isError);
    p.retry.classList.toggle("hidden", !isError);
  }
  function hideBanner() {
    $("banner").classList.add("hidden");
    $("banner-chat").classList.add("hidden");
  }

  /* UX-1：连接按钮 busy 态（自动连接期间显示"正在自动连接…"且不可点）。
   * 默认文案记在 data-default-label，恢复时原样还回，不硬编码文案。 */
  function setConnectBusy(busy, label) {
    var btn = $("btn-connect");
    if (!btn) return;
    if (busy) {
      if (btn.getAttribute("data-default-label") == null) {
        btn.setAttribute("data-default-label", btn.textContent || "连接");
      }
      btn.textContent = label || "连接中…";
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
      var view = $("view-connect");
      if (view) view.classList.add("connect-busy");
      return;
    }
    var def = btn.getAttribute("data-default-label");
    btn.textContent = def == null || def === "" ? "连接" : def;
    btn.disabled = false;
    btn.removeAttribute("aria-busy");
    var view2 = $("view-connect");
    if (view2) view2.classList.remove("connect-busy");
  }

  function showConnectError(text) {
    setConnectBusy(false); // UX-1：任何连接错误都把按钮还给用户
    var e2 = $("connect-error");
    e2.textContent = text;
    e2.classList.remove("hidden");
  }
  function hideConnectError() { $("connect-error").classList.add("hidden"); }

  function toast(text) {
    var t = $("toast");
    t.textContent = text;
    t.classList.remove("hidden");
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { t.classList.add("hidden"); }, 3000); // 3s 自动消失
  }

  function autoGrow() {
    var ta = $("input");
    ta.style.height = "auto";
    var cs = window.getComputedStyle(ta);
    var lh = parseFloat(cs.lineHeight) || 22;
    var max = Math.ceil(lh * 6); // 最大 6 行
    ta.style.height = Math.min(ta.scrollHeight, max) + "px";
  }


  /* =================== 设备令牌存储与配对码（I4-A2） ===================
   * 令牌优先存 Android Keystore 桥（window.QidiSecureStore），无桥回落 localStorage["qidiPhone.secret"]。
   * 桥在 loadUrl 前注入，这里用函数延迟取，桥晚到也能用。 */
  var pairing = window.QidiPairing;
  var secureStore = pairing.createSecureStore({
    bridge: function () { return window.QidiSecureStore; },
    getItem: load,
    setItem: store,
    removeItem: drop,
    legacyKey: LS.secret                // 无桥回落 & 迁移后待清理的旧明文键
  });

  /* 唯一写入口：有桥走桥（并清旧明文），无桥写 localStorage（兼容旧行为）。 */
  function persistSecret(secret) { secureStore.saveToken(secret); }

  function deviceName() {
    try { return (typeof navigator !== "undefined" && navigator && navigator.userAgent) || ""; } catch (e) { return ""; }
  }

  /* 清掉 hash 里的 p（一次性配对码不该留在地址栏/历史里）。
   * 老 WebView 可能没有 history.replaceState —— guard 后静默跳过。 */
  function clearPairHash() {
    try {
      if (window.history && typeof window.history.replaceState === "function") {
        window.history.replaceState(null, "", location.pathname + location.search);
      }
    } catch (e) { /* 无 history 也不该拖垮配对 */ }
  }

  /* ======================= 扫码即连（深链接预填） =======================
   * 启动脚本生成的二维码/链接形如：
   *   http://<host>:<port>/#u=<wsUrl>&p=<pairCode>&c=<cwd>&go=1   （I4-A2 新格式，一次性配对码）
   *   http://<host>:<port>/#u=<wsUrl>&k=<secret>&c=<cwd>&go=1     （旧格式，仍兼容）
   * 解析后预填三项；p 走 /pair 兑换设备令牌后连接，k 直接当令牌用。go=1 时自动连接（扫码后零操作）。 */
  function parseDeepLink() {
    var raw = location.hash && location.hash.length > 1 ? location.hash.slice(1) : location.search.replace(/^\?/, "");
    if (!raw) return null;
    var params = {};
    raw.split("&").forEach(function (kv) {
      if (!kv) return;
      var i = kv.indexOf("=");
      var key = i < 0 ? kv : kv.slice(0, i);
      var val = i < 0 ? "" : kv.slice(i + 1);
      try { params[decodeURIComponent(key)] = decodeURIComponent(val.replace(/\+/g, " ")); } catch (e) { params[key] = val; }
    });
    if (!params.u && !params.p && !params.k && !params.c) return null;
    return params;
  }

  /* 统一的重连/首连入口：重置会话态后建 WS。deferMs 用于扫码路径（先让连接页渲染一帧）。 */
  function beginConnection(target, deferMs) {
    hideConnectError();
    clearPermQueue();
    resetModeState();
    resetReplayState();
    lastEventId = null;
    setHeaderTitle("");
    everConnected = false;
    reconnectCount = 0;
    conn = { url: target.url, secret: target.secret, cwd: target.cwd };
    // 延迟建连期间用户可能自己点了"连接"：用代次守卫丢掉过期的延时启动，避免双 socket。
    var generation = ++connectGeneration;
    if (deferMs) {
      setTimeout(function () {
        if (generation !== connectGeneration) return;
        startSocket(false);
      }, deferMs);
    } else startSocket(false);
  }

  /* 深链接里带 p=：先 POST /pair 换一次性令牌，再用令牌建 WS。
   * 失败时不建立 WS、不覆盖已存令牌（旧令牌还能手动重连）。 */
  function startPairing(params) {
    var pairUrl = pairing.pairUrlFromWs(params.u);
    if (!pairUrl) {
      showConnectError("配对链接里的服务器地址无效，无法兑换配对码，请在电脑上重新生成二维码。");
      return false;
    }
    hideConnectError();
    toast("正在兑换配对码…");
    pairing.exchangePairCode({
      request: function (url, init) { return window.fetch(url, init); }, // 保留 fetch 的接收者
      url: pairUrl,
      code: params.p,
      deviceName: deviceName()
    }).then(function (result) {
      if (!result || !result.ok || !result.token) {
        showConnectError((result && result.message) || "配对失败，请重试。"); // 不动 secureStore / conn
        return;
      }
      persistSecret(result.token);          // → 安全存储（无桥则 localStorage）
      $("in-secret").value = result.token;
      clearPairHash();                      // 一次性码兑换成功即从地址栏抹掉
      var url = params.u || $("in-url").value.trim();
      var cwd = params.c || $("in-cwd").value.trim();
      if (!cwd) {
        showConnectError("配对成功，但链接缺少项目路径（c），请手动填写后点连接。");
        return;
      }
      beginConnection({ url: url, secret: result.token, cwd: cwd });
    });
    return true;
  }

  function applyDeepLink(params) {
    if (params.u) { $("in-url").value = params.u; store(LS.url, params.u); }
    if (params.c) { $("in-cwd").value = params.c; store(LS.cwd, params.c); }
    if (params.p) return startPairing(params);   // 新格式：不发 k，不等 go（p 本身就是"立刻兑换"的意图）
    if (params.k) { $("in-secret").value = params.k; persistSecret(params.k); } // 旧格式仍可用
    if (params.go === "1" && params.u && (params.p || params.k) && params.c) {
      beginConnection({ url: params.u, secret: params.k, cwd: params.c }, 50);
      return true;
    }
    return false;
  }

  /* ====================== UX-1：打开即连（自动连接） ======================
   * 条件（全部满足才连，否则安静地停在连接页让用户手动填）：
   *   1) 没有深链接（深链接有自己的自动连接路径，不能重复建连）
   *   2) autoConnect !== "0"（"0" = 用户上次主动断开过）
   *   3) 存过 url、cwd，且有令牌（Keystore 桥或 legacy 明文）
   * 不新增重连次数：连上后的 5 次退避仍由现有 P9 逻辑负责。 */
  function maybeAutoConnect() {
    if (parseDeepLink()) return false;
    if (load(LS.autoConnect) === "0") return false;
    var url = load(LS.url);
    var cwd = load(LS.cwd);
    var secret = secureStore.getToken();
    if (!url || !cwd || !secret) return false;
    setConnectBusy(true, "正在自动连接…");
    beginConnection({ url: url, secret: secret, cwd: cwd }, AUTO_CONNECT_DEFER_MS);
    return true;
  }

  /* ============================ 连接页逻辑 ============================ */
  // 地址预填守卫：仅 location.protocol === "http:" 时预填 ws://<location.host>/ws；
  // https: 与 file: 一律预填空串（无法据此推断出正确的 ws:// 后端地址）。
  function defaultUrl() {
    if (location.protocol === "http:") return "ws://" + location.host + "/ws";
    return "";
  }

  function onConnect() {
    var url = $("in-url").value.trim();
    var secret = $("in-secret").value.trim();
    var cwd = $("in-cwd").value.trim();
    if (!url || !secret || !cwd) {
      showConnectError("请完整填写服务器地址、访问密钥和项目路径。");
      return;
    }
    store(LS.url, url); persistSecret(secret); store(LS.cwd, cwd);
    beginConnection({ url: url, secret: secret, cwd: cwd });
  }

  /* ====================== AI 形象（可选择性加载） ======================
   * 默认关闭（LS.mascot 未设置或 "0"）：不加载脚本、不加载样式、不注入 DOM。
   * 开启后动态插入 mascot.css + lib/qidi-mascot.js，再 mount 到聊天视图。
   * 关闭时只 unmount 并移除节点——脚本/样式留在页面里但不再工作，再次开启不重复下载。 */

  function mascotEnabled() { return load(LS.mascot) === "1"; }

  function updateMascotMenuLabel() {
    var btn = $("menu-mascot");
    if (btn) btn.textContent = mascotEnabled() ? "AI 形象：开" : "AI 形象：关";
  }

  // 状态事件入口：未加载/未挂载时是空操作，动画失败不影响主流程。
  function notifyMascot(event) {
    if (!mascotModule || typeof mascotModule.dispatch !== "function") return;
    if (typeof mascotModule.isMounted === "function" && !mascotModule.isMounted()) return;
    try { mascotModule.dispatch(event); } catch (e) { /* ignore */ }
  }

  function ensureMascotStyle() {
    if (mascotCssInjected) return;
    mascotCssInjected = true;
    try {
      var link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = MASCOT_STYLE_HREF;
      link.setAttribute("rel", "stylesheet");
      link.setAttribute("href", MASCOT_STYLE_HREF);
      var parent = document.head || document.body || document.documentElement;
      if (parent && typeof parent.appendChild === "function") parent.appendChild(link);
    } catch (e) { /* 样式失败只影响外观，不阻塞功能 */ }
  }

  function ensureMascotScript() {
    if (window.QidiMascot) {
      mascotModule = window.QidiMascot;
      return Promise.resolve(mascotModule);
    }
    if (mascotModule) return Promise.resolve(mascotModule);
    if (mascotLoading) return mascotLoading;
    mascotLoading = new Promise(function (resolve, reject) {
      var script;
      try {
        script = document.createElement("script");
        script.src = MASCOT_SCRIPT_SRC;
        script.setAttribute("src", MASCOT_SCRIPT_SRC);
      } catch (e) { mascotLoading = null; reject(e); return; }
      script.onload = function () {
        if (window.QidiMascot) {
          mascotModule = window.QidiMascot;
          resolve(mascotModule);
        } else {
          mascotLoading = null;
          reject(new Error("mascot module missing"));
        }
      };
      script.onerror = function () {
        mascotLoading = null;
        reject(new Error("mascot load failed"));
      };
      var parent = document.head || document.body || document.documentElement;
      if (!parent || typeof parent.appendChild !== "function") {
        mascotLoading = null;
        reject(new Error("no container"));
        return;
      }
      parent.appendChild(script);
    });
    return mascotLoading;
  }

  function syncMascotState() {
    if (!mascotModule || typeof mascotModule.dispatch !== "function") return;
    if (typeof mascotModule.isMounted === "function" && !mascotModule.isMounted()) return;
    try {
      mascotModule.dispatch({ type: "reset" });
      if (turnState === "running") mascotModule.dispatch({ type: "turn_started" });
      if (currentInteraction || interactionQueue.length) mascotModule.dispatch({ type: "waiting_start" });
      if (voiceRec || micRec || nativeVoicePending) mascotModule.dispatch({ type: "voice_listening_start" });
    } catch (e) { /* ignore */ }
  }

  function mountMascot() {
    if (!mascotModule || typeof mascotModule.mount !== "function") return;
    if (typeof mascotModule.isMounted === "function" && mascotModule.isMounted()) return;
    try {
      mascotModule.mount({
        onTap: function (state, label) { toast("AI 形象：" + label); }
      });
      syncMascotState();
    } catch (e) { /* ignore */ }
  }

  function applyMascotEnabled(enabled) {
    updateMascotMenuLabel();
    if (!enabled) {
      if (mascotModule && typeof mascotModule.unmount === "function") {
        try { mascotModule.unmount(); } catch (e) { /* ignore */ }
      }
      return Promise.resolve(false);
    }
    ensureMascotStyle();
    return ensureMascotScript().then(function () {
      if (!mascotEnabled()) return false; // 加载期间用户又关了
      mountMascot();
      return true;
    }).catch(function () {
      store(LS.mascot, "0");
      updateMascotMenuLabel();
      toast("AI 形象加载失败，已保持关闭");
      return false;
    });
  }

  function onMascotMenuClick() {
    var menu = $("menu");
    if (menu) menu.classList.add("hidden");
    var next = !mascotEnabled();
    store(LS.mascot, next ? "1" : "0");
    updateMascotMenuLabel();
    if (next) {
      applyMascotEnabled(true).then(function (ok) {
        if (ok) toast("AI 形象已开启");
      });
    } else {
      applyMascotEnabled(false);
      toast("AI 形象已关闭");
    }
  }

  /* ====================== 自动批准（本机手机会话） ======================
   * 服务端默认把逐工具 always-allow 选项收在 remember_tool_approvals 门后，
   * 手机端因此每次操作都会收到 allow-once/reject-once 权限弹窗。这里用服务端
   * 已有协议 x.ai/yolo_mode_changed 做一个一键开关：只在 qidi-mobile 客户端
   * 自己的会话上开启 always-approve，并把偏好写进 session/new / session/load
   * 的 _meta.yoloMode，重连后自动恢复。 */
  function autoApproveEnabled() { return load(LS.autoApprove) === "1"; }

  function updateAutoApproveLabel() {
    var btn = $("menu-auto-approve");
    if (btn) btn.textContent = autoApproveEnabled() ? "自动批准：开" : "自动批准：关";
  }

  function notifyAutoApprove(enabled) {
    if (!ws || ws.readyState !== 1 /* OPEN */) return false;
    sendRaw({
      jsonrpc: "2.0",
      method: "x.ai/yolo_mode_changed",
      params: { yolo_mode: !!enabled, permission_mode: enabled ? "always-approve" : "ask" }
    });
    return true;
  }

  function setAutoApprove(enabled) {
    store(LS.autoApprove, enabled ? "1" : "0");
    updateAutoApproveLabel();
    return notifyAutoApprove(enabled);
  }

  function onAutoApproveMenuClick() {
    var menu = $("menu");
    if (menu) menu.classList.add("hidden");
    var next = !autoApproveEnabled();
    setAutoApprove(next);
    toast(next ? "自动批准已开启：本会话不再逐项询问" : "自动批准已关闭：恢复逐项询问");
  }

  /* ================================ 初始化 ================================ */
  function init() {
    var savedUrl = load(LS.url);
    $("in-url").value = (savedUrl != null && savedUrl !== "") ? savedUrl : defaultUrl();
    // 令牌预填：优先安全存储（读到即清旧明文），无桥/无值回落 localStorage
    $("in-secret").value = secureStore.getToken() || "";
    $("in-cwd").value = load(LS.cwd) || "";
    on(window, "pagehide", function () { cursorStore.flush(); });

    // 扫码即连：有深链接参数时覆盖预填；go=1 直接自动连接。
    // 注意：不能提前 return——发送/菜单/权限等事件绑定在后面，跳过它们会自动连上但点不动。
    var dl = parseDeepLink();
    if (dl) applyDeepLink(dl);

    // 输入即存（令牌走安全存储优先，见 persistSecret）
    on($("in-url"), "input", function () { store(LS.url, this.value); });
    on($("in-secret"), "input", function () { persistSecret(this.value); });
    on($("in-cwd"), "input", function () { store(LS.cwd, this.value); });

    on($("btn-connect"), "click", onConnect);
    on($("btn-send"), "click", onSendClick);
    on($("btn-cancel"), "click", cancelTurn);
    on($("input"), "input", autoGrow);
    on($("input"), "keydown", function (e) {
      if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); onSendClick(); }
    });

    on($("btn-menu"), "click", function (e) {
      e.stopPropagation();
      $("menu").classList.toggle("hidden");
    });
    on($("menu-new"), "click", onNewSession);
    on($("menu-mascot"), "click", onMascotMenuClick);
    on($("menu-auto-approve"), "click", onAutoApproveMenuClick);
    on($("menu-history"), "click", openHistory);
    on($("menu-disconnect"), "click", onDisconnect);
    on($("btn-back"), "click", openHistory);
    on($("btn-new"), "click", onNewSession);
    on($("btn-disconnect"), "click", onDisconnect);
    on($("session-search"), "input", scheduleSessionSearch);
    // I3-B2：会话行动作菜单（「⋯」→「Fork 此会话」）
    on($("session-action-fork"), "click", onForkRowClick);
    on($("session-action-delete"), "click", onDeleteSessionClick);
    // 行内菜单内的点击不能冒泡到 document：否则全局 click 会立刻关闭菜单并
    // 重置 sessionDeleteArmed，导致「再次点击确认删除」永远点不到第二次。
    on($("session-action-menu"), "click", function (ev) {
      if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
    });
    on($("session-action-backdrop"), "click", closeSessionRowMenu);
    on($("menu-info"), "click", function () {
      $("menu").classList.add("hidden");
      if (!conn) { toast("未连接"); return; }
      toast("服务器 " + conn.url.replace(/^wss?:\/\//, "") + " · 目录 " + cwdTail(conn.cwd));
    });
    on($("btn-mic"), "click", onMicClick);
    // Voice-1：按住录音 / 松开发送 / 取消（pointercancel 或页面隐藏）
    on($("btn-mic"), "pointerdown", onMicPointerDown);
    on($("btn-mic"), "pointerup", onMicPointerUp);
    on($("btn-mic"), "pointercancel", onMicPointerCancel);
    on($("btn-mic"), "pointerleave", onMicPointerCancel);
    on($("btn-voice-audio"), "click", onVoiceModeAudioClick);
    on($("btn-voice-text"), "click", onVoiceModeTextClick);
    on($("voice-guide-continue"), "click", function () {
      markVoiceEngineReady();
      closeVoiceGuide();
      toggleVoiceInput();
    });
    on($("voice-guide-settings"), "click", function () {
      markVoiceEngineReady();
      closeVoiceGuide();
      var bridge = window.QidiVoice;
      if (bridge && typeof bridge.settings === "function") {
        try { bridge.settings(); return; } catch (e) { /* 落到提示 */ }
      }
      toast("请在系统设置中启用语音引擎（语音输入/语音识别）");
    });
    on($("voice-guide-backdrop"), "click", closeVoiceGuide);
    on(document, "visibilitychange", onVoiceVisibilityChange);
    // UX-2：图片附件按钮 + 隐藏 file input
    on($("btn-attach"), "click", onAttachClick);
    on($("in-files"), "change", onFilesChosen);
    on($("mode-chip"), "click", onModeChipClick);
    on($("model-chip"), "click", onModelChipClick);
    on($("model-close"), "click", closeModelSheet);
    on($("model-backdrop"), "click", closeModelSheet);
    on($("plan-approve"), "click", function () { respondPlanApproval("approved"); });
    on($("plan-revise"), "click", function () {
      respondPlanApproval("cancelled", $("plan-feedback").value);
    });
    on($("plan-abandon"), "click", function () { respondPlanApproval("abandoned"); });
    on($("ask-submit"), "click", submitQuestion);
    on($("ask-cancel"), "click", cancelQuestion);
    on($("ask-backdrop"), "click", cancelQuestion);
    on($("ask-chat"), "click", function () { respondQuestionPlanAction("chat_about_this"); });
    on($("ask-skip"), "click", function () { respondQuestionPlanAction("skip_interview"); });
    on(document, "click", function () { $("menu").classList.add("hidden"); closeSessionRowMenu(); });

    on($("btn-retry"), "click", function () { reconnectCount = 0; hideBanner(); clearPermQueue(); startSocket(true); });
    on($("btn-retry-chat"), "click", function () { reconnectCount = 0; hideBanner(); clearPermQueue(); startSocket(true); });
    on($("perm-close"), "click", cancelPermission);
    on($("perm-cancel"), "click", cancelPermission);
    on($("perm-auto"), "click", onPermissionAutoClick);
    on($("perm-backdrop"), "click", cancelPermission);

    resetModeState();
    resetModelState();
    // Voice-1：恢复语音模式（默认 audio=发语音），并渲染分段控件状态
    voiceMode = normalizeVoiceMode(load(LS.voiceMode));
    updateVoiceModeUi();
    hideRecordingBar();
    autoGrow();
    updateMascotMenuLabel();
    updateAutoApproveLabel();
    showView("connect");
    // AI 形象可选择性加载：只有用户此前开启过才在启动时加载资源
    if (mascotEnabled()) applyMascotEnabled(true);

    // UX-1：resume 默认开启（首次启动补写 "1"，之后尊重用户/服务端写入的值）
    if (load(LS.resume) === null) store(LS.resume, "1");
    // UX-1：事件绑定完成后再尝试自动连接——否则连上了却点不动
    maybeAutoConnect();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
