/* QIDI phone mascot helpers (classic script, zero dependencies).
 *
 * 可选加载模块：不在 index.html 里静态引入，由 app.js 在用户开启「AI 形象」后
 * 动态加载本脚本 + mascot.css。未开启时零网络请求、零 DOM。
 *
 * 职责：
 *   1. 纯函数状态机：reduce(machine, event) —— 从会话/语音事件推导形象状态；
 *   2. 极薄的 DOM 渲染层：mount/unmount/dispatch，只改容器 data-state 与文案。
 */
(function (root) {
  "use strict";

  var STATES = [
    "idle", "thinking", "working", "waiting",
    "listening", "speaking", "error", "done"
  ];

  var STATE_LABELS = {
    idle: "待机",
    thinking: "思考中",
    working: "工作中",
    waiting: "等你确认",
    listening: "在听…",
    speaking: "说话中",
    error: "出错了",
    done: "完成啦"
  };

  function stateLabel(state) {
    return STATE_LABELS[state] || STATE_LABELS.idle;
  }

  function createMachine() {
    return {
      state: "idle",
      running: false,      // turn 进行中
      toolBusy: false,     // 当前有工具执行中
      waiting: false,      // 等待用户交互（权限/计划/提问）
      listening: false,    // 本地语音输入中
      speaking: 0,         // 正在播放的语音条数（>0 = speaking）
      done: false,         // 刚成功完成，短暂展示
      error: false,        // 回合失败
      disconnected: false  // 连接断开
    };
  }

  function derive(m) {
    if (m.listening) return "listening";
    if (m.speaking > 0) return "speaking";
    if (m.waiting) return "waiting";
    if (m.disconnected || m.error) return "error";
    if (m.running) return m.toolBusy ? "working" : "thinking";
    if (m.done) return "done";
    return "idle";
  }

  function clone(m) {
    return {
      state: m.state,
      running: m.running,
      toolBusy: m.toolBusy,
      waiting: m.waiting,
      listening: m.listening,
      speaking: m.speaking,
      done: m.done,
      error: m.error,
      disconnected: m.disconnected
    };
  }

  function normalizeStopReason(reason) {
    if (reason === undefined || reason === null) return "";
    if (typeof reason === "string") return reason.trim();
    if (typeof reason === "object" && typeof reason.type === "string") return reason.type.trim();
    return String(reason).trim();
  }

  // 纯函数：接收旧 machine + 事件，返回新 machine（含派生 state）。
  // 未知事件原样返回副本，不改变状态。
  function reduce(machine, event) {
    var m = clone(machine || createMachine());
    var type = event && typeof event === "object" ? event.type : "";
    switch (type) {
      case "reset":
        m = createMachine();
        break;
      case "turn_started":
        m.running = true;
        m.toolBusy = false;
        m.waiting = false;
        m.done = false;
        m.error = false;
        break;
      case "tool_started":
        m.running = true;
        m.toolBusy = true;
        m.done = false;
        break;
      case "tool_completed":
        m.toolBusy = false;
        break;
      case "waiting_start":
        m.waiting = true;
        break;
      case "waiting_end":
        m.waiting = false;
        break;
      case "turn_completed": {
        var reason = normalizeStopReason(event && event.stopReason);
        m.running = false;
        m.toolBusy = false;
        m.waiting = false;
        m.done = false;
        m.error = false;
        if ((event && event.error === true) || (reason && reason !== "end_turn" && reason !== "cancelled")) {
          m.error = true;
        } else if (reason !== "cancelled") {
          m.done = true;
        }
        break;
      }
      case "turn_idle":
        m.running = false;
        m.toolBusy = false;
        m.waiting = false;
        m.done = false;
        m.error = false;
        break;
      case "timeout":
        if (!m.running && !m.disconnected) {
          m.done = false;
          m.error = false;
        }
        break;
      case "connection_lost":
        m.disconnected = true;
        m.running = false;
        m.toolBusy = false;
        m.waiting = false;
        m.done = false;
        m.error = false;
        break;
      case "connection_ready":
        m.disconnected = false;
        break;
      case "voice_listening_start":
        m.listening = true;
        break;
      case "voice_listening_stop":
        m.listening = false;
        break;
      case "audio_play_start":
        m.speaking = Math.min(3, m.speaking + 1);
        break;
      case "audio_play_stop":
        m.speaking = Math.max(0, m.speaking - 1);
        break;
      default:
        break;
    }
    m.state = derive(m);
    return m;
  }

  /* ============================ 渲染层 ============================ */

  var MASCOT_SVG = [
    '<svg class="mascot-svg" viewBox="0 0 120 120" aria-hidden="true" focusable="false">',
    '  <ellipse class="mascot-shadow" cx="60" cy="108" rx="30" ry="6" />',
    '  <g class="mascot-body">',
    '    <circle class="mascot-ear" cx="30" cy="30" r="9" />',
    '    <circle class="mascot-ear" cx="90" cy="30" r="9" />',
    '    <circle class="mascot-head" cx="60" cy="54" r="33" />',
    '    <ellipse class="mascot-muzzle" cx="60" cy="66" rx="19" ry="13" />',
    '    <ellipse class="mascot-cheek" cx="38" cy="63" rx="6" ry="4" />',
    '    <ellipse class="mascot-cheek" cx="82" cy="63" rx="6" ry="4" />',
    '    <g class="mascot-eyes">',
    '      <circle class="mascot-eye" cx="48" cy="50" r="4.2" />',
    '      <circle class="mascot-eye" cx="72" cy="50" r="4.2" />',
    '      <circle class="mascot-glint" cx="49.4" cy="48.6" r="1.3" />',
    '      <circle class="mascot-glint" cx="73.4" cy="48.6" r="1.3" />',
    '    </g>',
    '    <ellipse class="mascot-mouth" cx="60" cy="67" rx="4" ry="2.6" />',
    '    <circle class="mascot-ring" cx="60" cy="54" r="40" />',
    '    <g class="mascot-badge">',
    '      <circle cx="98" cy="20" r="11" />',
    '      <text x="98" y="25" text-anchor="middle" font-size="14" font-weight="700">!</text>',
    '    </g>',
    '    <g class="mascot-zzz">',
    '      <text x="94" y="18" text-anchor="middle" font-size="13" font-weight="700">z</text>',
    '      <text x="103" y="9" text-anchor="middle" font-size="10" font-weight="700">z</text>',
    '    </g>',
    '  </g>',
    '</svg>'
  ].join("");

  var mounted = null;

  function setWidgetState(m, machine) {
    if (!m || !m.widget) return;
    var state = machine.state;
    var label = stateLabel(state);
    m.widget.setAttribute("data-state", state);
    m.widget.setAttribute("aria-label", "AI 形象：" + label);
    if (m.label) m.label.textContent = label;
  }

  function clearTimer(m) {
    if (m && m.timer !== null && m.timer !== undefined) {
      var target = m.timerRoot && typeof m.timerRoot.clearTimeout === "function"
        ? m.timerRoot : root;
      try { if (typeof target.clearTimeout === "function") target.clearTimeout(m.timer); } catch (e) { /* ignore */ }
      m.timer = null;
    }
  }

  function scheduleTransient(m) {
    clearTimer(m);
    if (!m) return;
    var state = m.machine.state;
    if (state !== "done" && state !== "error") return;
    var timerRoot = m.timerRoot || root;
    if (!timerRoot || typeof timerRoot.setTimeout !== "function") return;
    try {
      m.timer = timerRoot.setTimeout(function () {
        if (!mounted || mounted !== m) return;
        m.timer = null;
        dispatch({ type: "timeout" });
      }, 2600);
    } catch (e) { m.timer = null; }
  }

  function removeWidget(m) {
    if (!m || !m.widget) return;
    var w = m.widget;
    if (w.parentNode && typeof w.parentNode.removeChild === "function") {
      try { w.parentNode.removeChild(w); return; } catch (e) { /* fall through */ }
    }
    var host = m.host;
    if (host && Array.isArray(host.children)) {
      var idx = host.children.indexOf(w);
      if (idx >= 0) host.children.splice(idx, 1);
    }
  }

  function mount(options) {
    var opts = options && typeof options === "object" ? options : {};
    if (mounted) return api;
    var doc = opts.document || root.document;
    if (!doc || typeof doc.createElement !== "function") return null;
    var host = opts.host || (typeof doc.getElementById === "function" && doc.getElementById("view-chat")) ||
      doc.body || doc.documentElement;
    if (!host) return null;

    var widget = doc.createElement("button");
    widget.type = "button";
    widget.className = "mascot-widget";
    widget.setAttribute("data-state", "idle");
    widget.setAttribute("aria-label", "AI 形象：" + stateLabel("idle"));

    var art = doc.createElement("span");
    art.className = "mascot-art";
    art.setAttribute("aria-hidden", "true");
    art.innerHTML = MASCOT_SVG;
    widget.appendChild(art);

    var label = doc.createElement("span");
    label.className = "mascot-label";
    label.setAttribute("aria-live", "polite");
    label.textContent = stateLabel("idle");
    widget.appendChild(label);

    var machine = createMachine();
    var m = {
      widget: widget,
      label: label,
      host: host,
      machine: machine,
      timer: null,
      timerRoot: opts.timerRoot || root,
      onTap: typeof opts.onTap === "function" ? opts.onTap : null
    };
    mounted = m;

    widget.addEventListener("click", function (ev) {
      if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
      if (m.onTap) {
        try { m.onTap(m.machine.state, stateLabel(m.machine.state)); } catch (e) { /* ignore */ }
      }
    });

    if (typeof host.appendChild === "function") host.appendChild(widget);
    setWidgetState(m, machine);
    return api;
  }

  function unmount() {
    if (!mounted) return;
    clearTimer(mounted);
    removeWidget(mounted);
    mounted = null;
  }

  function dispatch(event) {
    if (!mounted) return null;
    mounted.machine = reduce(mounted.machine, event);
    setWidgetState(mounted, mounted.machine);
    scheduleTransient(mounted);
    return mounted.machine.state;
  }

  function getState() {
    return mounted ? mounted.machine.state : null;
  }

  function isMounted() {
    return !!mounted;
  }

  var api = {
    STATES: STATES,
    STATE_LABELS: STATE_LABELS,
    stateLabel: stateLabel,
    createMachine: createMachine,
    reduce: reduce,
    mount: mount,
    unmount: unmount,
    dispatch: dispatch,
    getState: getState,
    isMounted: isMounted
  };

  root.QidiMascot = api;
})(typeof window !== "undefined" ? window : this);
