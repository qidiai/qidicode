"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const source = fs.readFileSync(path.join(__dirname, "../lib/qidi-questions.js"), "utf8");
const window = {};
new Function("window", source)(window);
const questions = window.QidiQuestions;

test("QidiQuestions normalizeRequest accepts camelCase fields", () => {
  assert.deepEqual(questions.normalizeRequest({
    sessionId: "sess-1",
    toolCallId: "call-1",
    mode: "plan",
    questions: [{
      id: "question-1",
      question: "Which database?",
      multiSelect: true,
      options: [{ id: "option-1", label: "Redis", description: "In memory", preview: "cache" }]
    }]
  }), {
    sessionId: "sess-1",
    toolCallId: "call-1",
    mode: "plan",
    questions: [{
      id: "question-1",
      question: "Which database?",
      multiSelect: true,
      options: [{ id: "option-1", label: "Redis", description: "In memory", preview: "cache" }]
    }]
  });
});

test("QidiQuestions normalizeRequest accepts snake_case fields", () => {
  assert.deepEqual(questions.normalizeRequest({
    session_id: "sess-2",
    tool_call_id: "call-2",
    mode: "default",
    questions: [{
      id: "question-2",
      question: "Pick one",
      multi_select: true,
      options: [{ id: "option-2", label: "A", description: "first", preview: null }]
    }]
  }), {
    sessionId: "sess-2",
    toolCallId: "call-2",
    mode: "default",
    questions: [{
      id: "question-2",
      question: "Pick one",
      multiSelect: true,
      options: [{ id: "option-2", label: "A", description: "first", preview: null }]
    }]
  });
});

test("QidiQuestions normalizeRequest tolerates empty input and normalizes unknown mode", () => {
  assert.deepEqual(questions.normalizeRequest(null), {
    sessionId: null,
    toolCallId: null,
    questions: [],
    mode: "default"
  });
  assert.deepEqual(questions.normalizeRequest({ questions: [], mode: "future-mode" }), {
    sessionId: null,
    toolCallId: null,
    questions: [],
    mode: "default"
  });
});

test("QidiQuestions questionKey always uses the original question text", () => {
  assert.equal(questions.questionKey({ id: "opaque-id", question: "Original text?" }), "Original text?");
  assert.equal(questions.questionKey({ id: "opaque-id", question: "" }), "");
});

test("QidiQuestions isMulti accepts both multiSelect and multi_select", () => {
  assert.equal(questions.isMulti({ multiSelect: true }), true);
  assert.equal(questions.isMulti({ multi_select: true }), true);
  assert.equal(questions.isMulti({ multiSelect: false, multi_select: true }), false);
  assert.equal(questions.isMulti({}), false);
});

test("QidiQuestions legacy labels input supports single select and preview", () => {
  const qs = [{ question: "Which DB?", options: [{ label: "Redis", preview: "cache preview" }] }];
  assert.deepEqual(questions.buildAcceptedResponse(qs, {
    "Which DB?": { labels: ["Redis"], otherSelected: false, otherText: "", preview: "cache preview" }
  }), {
    outcome: "accepted",
    answers: { "Which DB?": ["Redis"] },
    annotations: { "Which DB?": { preview: "cache preview" } }
  });
});

test("QidiQuestions selectedIndices override labels and take preview from the option index", () => {
  const qs = [{
    question: "Which DB?",
    options: [
      { label: "Redis", preview: "redis preview" },
      { label: "Postgres", preview: "postgres preview" }
    ]
  }];
  const selections = {
    "Which DB?": {
      labels: ["Redis"],
      selectedIndices: [1],
      otherSelected: false,
      otherText: "",
      preview: "stale preview"
    }
  };
  assert.deepEqual(questions.buildAcceptedResponse(qs, selections), {
    outcome: "accepted",
    answers: { "Which DB?": ["Postgres"] },
    annotations: { "Which DB?": { preview: "postgres preview" } }
  });
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { "Which DB?": "Postgres" });
});

test("QidiQuestions duplicate labels stay distinct for single-select preview", () => {
  const qs = [{
    question: "Choose",
    options: [
      { label: "Same", preview: "first preview" },
      { label: "Same", preview: "second preview" }
    ]
  }];
  const selections = {
    Choose: {
      labels: ["Same"],
      selectedIndices: [1],
      otherSelected: false,
      otherText: "",
      preview: "first preview"
    }
  };
  assert.deepEqual(questions.buildAcceptedResponse(qs, selections), {
    outcome: "accepted",
    answers: { Choose: ["Same"] },
    annotations: { Choose: { preview: "second preview" } }
  });
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { Choose: "Same" });
});

test("QidiQuestions duplicate labels stay distinct for multi-select answers", () => {
  const qs = [{
    question: "Choose many",
    multiSelect: true,
    options: [{ label: "Same" }, { label: "Same" }]
  }];
  const selections = {
    "Choose many": {
      labels: ["Same"],
      selectedIndices: [0, 1],
      otherSelected: false,
      otherText: "",
      preview: ""
    }
  };
  assert.deepEqual(questions.buildAcceptedResponse(qs, selections), {
    outcome: "accepted",
    answers: { "Choose many": ["Same", "Same"] }
  });
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { "Choose many": "Same, Same" });
});

test("QidiQuestions legacy labels input supports multi select arrays", () => {
  const qs = [{ question: "Features?", multiSelect: true, options: [] }];
  assert.deepEqual(questions.buildAcceptedResponse(qs, {
    "Features?": { labels: ["A", "B"], otherSelected: false, otherText: "", preview: "ignored" }
  }), {
    outcome: "accepted",
    answers: { "Features?": ["A", "B"] }
  });
});

test("QidiQuestions accepted response maps pure Other text to notes", () => {
  const qs = [{ question: "Anything else?", options: [] }];
  assert.deepEqual(questions.buildAcceptedResponse(qs, {
    "Anything else?": { labels: [], otherSelected: true, otherText: "  custom text  ", preview: "" }
  }), {
    outcome: "accepted",
    answers: { "Anything else?": ["Other"] },
    annotations: { "Anything else?": { notes: "  custom text  " } }
  });
});

test("QidiQuestions accepted response keeps only option labels when multi-select also has Other", () => {
  const qs = [{ question: "Features?", multi_select: true, options: [] }];
  const selections = {
    "Features?": { labels: ["A"], otherSelected: true, otherText: "custom", preview: "" }
  };
  assert.deepEqual(questions.buildAcceptedResponse(qs, selections), {
    outcome: "accepted",
    answers: { "Features?": ["A"] },
    annotations: { "Features?": { notes: "custom" } }
  });
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { "Features?": "A" });
});

test("QidiQuestions keeps a real option labeled Other separate from freeform Other", () => {
  const qs = [{ question: "Choose", options: [{ label: "Other", preview: "real preview" }] }];
  const selections = {
    Choose: { labels: ["Other"], otherSelected: false, otherText: "stale notes", preview: "real preview" }
  };
  assert.deepEqual(questions.buildAcceptedResponse(qs, selections), {
    outcome: "accepted",
    answers: { Choose: ["Other"] },
    annotations: { Choose: { preview: "real preview" } }
  });
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { Choose: "Other" });
});

test("QidiQuestions accepted response omits unanswered questions and empty annotations", () => {
  const qs = [
    { question: "Answered?", options: [] },
    { question: "Unanswered?", options: [] },
    { question: "Empty Other?", options: [] }
  ];
  const selections = {
    "Answered?": { labels: ["A"], otherSelected: false, otherText: "", preview: "" },
    "Empty Other?": { labels: [], otherSelected: true, otherText: "   ", preview: "" }
  };
  const result = questions.buildAcceptedResponse(qs, selections);
  assert.deepEqual(result, {
    outcome: "accepted",
    answers: { "Answered?": ["A"] }
  });
  assert.equal(Object.prototype.hasOwnProperty.call(result, "annotations"), false);
  assert.deepEqual(questions.buildPartialAnswers(qs, selections), { "Answered?": "A" });
});

test("QidiQuestions partial answers join multi-select labels and drop Other notes", () => {
  const qs = [
    { question: "Features?", multiSelect: true, options: [] },
    { question: "Other?", options: [] },
    { question: "Unanswered?", options: [] }
  ];
  assert.deepEqual(questions.buildPartialAnswers(qs, {
    "Features?": { labels: ["A", "B"], otherSelected: false, otherText: "", preview: "" },
    "Other?": { labels: [], otherSelected: true, otherText: "secret notes", preview: "" }
  }), {
    "Features?": "A, B",
    "Other?": "Other"
  });
});

test("QidiQuestions response emits all four Rust-compatible outcome shapes", () => {
  const qs = [{ question: "Q?", options: [{ label: "A", preview: "preview" }] }];
  const selections = { "Q?": { labels: ["A"], otherSelected: false, otherText: "", preview: "preview" } };
  assert.deepEqual(questions.response("accepted", { questions: qs, selections }), {
    outcome: "accepted",
    answers: { "Q?": ["A"] },
    annotations: { "Q?": { preview: "preview" } }
  });
  assert.deepEqual(questions.response("cancelled", { ignored: true }), { outcome: "cancelled" });
  assert.deepEqual(questions.response("chat_about_this", { questions: qs, selections }), {
    outcome: "chat_about_this",
    partial_answers: { "Q?": "A" }
  });
  assert.deepEqual(questions.response("skip_interview", { questions: qs, selections: {} }), {
    outcome: "skip_interview",
    partial_answers: {}
  });
});

test("QidiQuestions response rejects unsupported outcomes", () => {
  assert.throws(() => questions.response("approved"), /Unsupported question outcome/);
});
