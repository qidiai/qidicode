"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-mascot.js"), "utf8");

function loadMascot(win) {
  const root = win || {};
  new Function("window", source)(root);
  return root.QidiMascot;
}

function run(machine, ...events) {
  const mascot = loadMascot();
  let m = machine || mascot.createMachine();
  for (const ev of events) m = mascot.reduce(m, ev);
  return m;
}

test("QidiMascot machine starts idle and label is defined", () => {
  const mascot = loadMascot();
  const m = mascot.createMachine();
  assert.equal(m.state, "idle", "machine state should be idle");
  assert.equal(mascot.stateLabel("idle"), "待机");
  assert.equal(mascot.stateLabel("waiting"), "等你确认");
  assert.equal(mascot.stateLabel("unknown"), "待机");
});

test("QidiMascot turn lifecycle: idle -> thinking -> working -> thinking -> done -> idle", () => {
  const mascot = loadMascot();
  let m = mascot.createMachine();
  m = mascot.reduce(m, { type: "turn_started" });
  assert.equal(m.state, "thinking", "machine state should be thinking");
  m = mascot.reduce(m, { type: "tool_started" });
  assert.equal(m.state, "working", "machine state should be working");
  m = mascot.reduce(m, { type: "tool_completed" });
  assert.equal(m.state, "thinking", "machine state should be thinking");
  m = mascot.reduce(m, { type: "turn_completed", stopReason: "end_turn" });
  assert.equal(m.state, "done", "machine state should be done");
  m = mascot.reduce(m, { type: "timeout" });
  assert.equal(m.state, "idle", "machine state should be idle");
});

test("QidiMascot waiting overrides working and resumes after resolve", () => {
  const mascot = loadMascot();
  let m = run(null,
    { type: "turn_started" },
    { type: "tool_started" },
    { type: "waiting_start" });
  assert.equal(m.state, "waiting", "machine state should be waiting");
  m = mascot.reduce(m, { type: "waiting_end" });
  assert.equal(m.state, "working", "machine state should be working");
});

test("QidiMascot cancelled turn returns to idle; failure becomes error then idle", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "turn_started" });
  m = mascot.reduce(m, { type: "turn_completed", stopReason: "cancelled" });
  assert.equal(m.state, "idle", "machine state should be idle");

  m = run(null, { type: "turn_started" });
  m = mascot.reduce(m, { type: "turn_completed", stopReason: "max_tokens" });
  assert.equal(m.state, "error", "machine state should be error");
  m = mascot.reduce(m, { type: "timeout" });
  assert.equal(m.state, "idle", "machine state should be idle");

  m = run(null, { type: "turn_started" });
  m = mascot.reduce(m, { type: "turn_completed", error: true });
  assert.equal(m.state, "error", "machine state should be error");
});

test("QidiMascot voice listening overrides task state and restores it", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "turn_started" }, { type: "tool_started" });
  assert.equal(m.state, "working", "machine state should be working");
  m = mascot.reduce(m, { type: "voice_listening_start" });
  assert.equal(m.state, "listening", "machine state should be listening");
  m = mascot.reduce(m, { type: "voice_listening_stop" });
  assert.equal(m.state, "working", "machine state should be working");
});

test("QidiMascot audio playback outranks waiting, listening outranks speaking", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "waiting_start" }, { type: "audio_play_start" });
  assert.equal(m.state, "speaking", "machine state should be speaking");
  m = mascot.reduce(m, { type: "voice_listening_start" });
  assert.equal(m.state, "listening", "machine state should be listening");
  m = mascot.reduce(m, { type: "voice_listening_stop" });
  assert.equal(m.state, "speaking", "machine state should be speaking");
  m = mascot.reduce(m, { type: "audio_play_stop" });
  assert.equal(m.state, "waiting", "machine state should be waiting");
});

test("QidiMascot connection loss shows error until connection_ready", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "turn_started" }, { type: "tool_started" });
  m = mascot.reduce(m, { type: "connection_lost" });
  assert.equal(m.state, "error", "machine state should be error");
  m = mascot.reduce(m, { type: "connection_ready" });
  assert.equal(m.state, "idle", "machine state should be idle");
});

test("QidiMascot reset clears voice/task flags", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "turn_started" }, { type: "audio_play_start" }, { type: "waiting_start" });
  assert.equal(m.state, "speaking", "audio playing outranks waiting");
  m = mascot.reduce(m, { type: "reset" });
  assert.equal(m.state, "idle", "reset should clear all transient flags");
  assert.equal(m.speaking, 0, "reset should clear speaking count");
});

test("QidiMascot unknown events and missing events are harmless", () => {
  const mascot = loadMascot();
  let m = run(null, { type: "turn_started" });
  m = mascot.reduce(m, { type: "bogus" });
  m = mascot.reduce(m, null);
  assert.equal(m.state, "thinking", "machine state should be thinking");
  m = mascot.reduce(m, { type: "reset" });
  assert.equal(m.state, "idle", "machine state should be idle");
});

test("QidiMascot renderer stays inert without mount and mounts/unmounts lazily", () => {
  const elements = [];
  class FakeElement {
    constructor(tag) {
      this.tag = tag;
      this.children = [];
      this.attrs = new Map();
      this.handlers = {};
      this.className = "";
      this.textContent = "";
      this.innerHTML = "";
    }
    setAttribute(k, v) { this.attrs.set(k, String(v)); }
    getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
    appendChild(child) { this.children.push(child); child.parentNode = this; return child; }
    removeChild(child) {
      const i = this.children.indexOf(child);
      if (i >= 0) this.children.splice(i, 1);
      return child;
    }
    addEventListener(name, fn) { (this.handlers[name] = this.handlers[name] || []).push(fn); }
  }
  const host = new FakeElement("section");
  const doc = { createElement: (tag) => new FakeElement(tag) };
  const timers = [];
  const win = {
    document: doc,
    setTimeout(fn) { timers.push(fn); return timers.length; },
    clearTimeout() {}
  };
  const mascot = loadMascot(win);
  assert.equal(mascot.isMounted(), false);
  assert.equal(mascot.dispatch({ type: "turn_started" }), null);

  let tapped = null;
  const api = mascot.mount({
    document: doc,
    host,
    onTap(state, label) { tapped = [state, label]; }
  });
  assert.equal(api, mascot);
  assert.equal(mascot.isMounted(), true);
  assert.equal(host.children.length, 1);
  const widget = host.children[0];
  assert.equal(widget.className, "mascot-widget");
  assert.equal(widget.getAttribute("data-state"), "idle", "widget state should be idle");

  assert.equal(mascot.dispatch({ type: "turn_started" }), "thinking");
  assert.equal(widget.getAttribute("data-state"), "thinking", "widget state should be thinking");
  assert.match(widget.children[1].textContent, /思考中/);

  assert.equal(mascot.dispatch({ type: "turn_completed", stopReason: "end_turn" }), "done");
  assert.equal(widget.getAttribute("data-state"), "done", "widget state should be done");
  assert.equal(timers.length, 1);
  timers[0]();
  assert.equal(widget.getAttribute("data-state"), "idle", "widget state should be idle");

  widget.handlers.click[0]({ stopPropagation() {} });
  assert.deepEqual(tapped, ["idle", "待机"]);

  mascot.unmount();
  assert.equal(mascot.isMounted(), false);
  assert.equal(host.children.length, 0);
});
