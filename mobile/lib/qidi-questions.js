/* QIDI phone AskUserQuestion helpers (classic script, zero dependencies). */
(function (root) {
  "use strict";

  function isObject(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }

  function firstValue(params, camelName, snakeName) {
    var value = params[camelName];
    if (value === undefined || value === null || value === "") value = params[snakeName];
    return value;
  }

  function idValue(value) {
    if (value === undefined || value === null || value === "") return null;
    return String(value);
  }

  function textValue(value) {
    if (value === undefined || value === null) return "";
    return String(value);
  }

  function previewValue(value) {
    if (value === undefined || value === null) return null;
    return String(value);
  }

  function normalizeOption(option) {
    option = isObject(option) ? option : {};
    return {
      label: textValue(option.label),
      description: textValue(option.description),
      preview: previewValue(option.preview),
      id: idValue(option.id)
    };
  }

  function normalizeQuestion(question) {
    question = isObject(question) ? question : {};
    return {
      question: textValue(question.question),
      options: Array.isArray(question.options) ? question.options.map(normalizeOption) : [],
      multiSelect: isMulti(question),
      id: idValue(question.id)
    };
  }

  function normalizeRequest(params) {
    params = isObject(params) ? params : {};
    return {
      sessionId: idValue(firstValue(params, "sessionId", "session_id")),
      toolCallId: idValue(firstValue(params, "toolCallId", "tool_call_id")),
      questions: Array.isArray(params.questions) ? params.questions.map(normalizeQuestion) : [],
      mode: params.mode === "plan" ? "plan" : "default"
    };
  }

  function questionKey(question) {
    if (!isObject(question) || question.question === undefined || question.question === null) return "";
    return question.question;
  }

  function isMulti(question) {
    if (!isObject(question)) return false;
    var value = question.multiSelect;
    if (value === undefined || value === null) value = question.multi_select;
    return value === true;
  }

  function selectionFor(selections, question) {
    var key = questionKey(question);
    if (!isObject(selections) || !Object.prototype.hasOwnProperty.call(selections, key)) return null;
    var selection = selections[key];
    return isObject(selection) ? selection : null;
  }

  function selectedOptionIndices(question, selection) {
    if (!selection || !Array.isArray(selection.selectedIndices)) return null;
    question = isObject(question) ? question : {};
    var options = Array.isArray(question.options) ? question.options : [];
    var indices = [];
    selection.selectedIndices.forEach(function (index) {
      if (typeof index === "number" && Number.isInteger(index) &&
          index >= 0 && index < options.length && indices.indexOf(index) === -1) {
        indices.push(index);
      }
    });
    return indices;
  }

  function selectedLabels(question, selection) {
    var indices = selectedOptionIndices(question, selection);
    if (indices !== null) {
      question = isObject(question) ? question : {};
      var options = Array.isArray(question.options) ? question.options : [];
      return indices.map(function (index) { return textValue(options[index].label); });
    }
    if (!selection || !Array.isArray(selection.labels)) return [];
    return selection.labels.filter(function (label) { return typeof label === "string"; });
  }

  function selectedPreview(question, selection, labels) {
    if (isMulti(question)) return null;
    var indices = selectedOptionIndices(question, selection);
    if (indices !== null) {
      if (indices.length !== 1) return null;
      question = isObject(question) ? question : {};
      var options = Array.isArray(question.options) ? question.options : [];
      var option = options[indices[0]];
      return option && typeof option.preview === "string" && option.preview !== "" ? option.preview : null;
    }
    if (labels.length === 1 && selection &&
        typeof selection.preview === "string" && selection.preview !== "") {
      return selection.preview;
    }
    return null;
  }

  function setKey(target, key, value) {
    // defineProperty keeps arbitrary question text (including "__proto__") as a
    // normal own JSON key instead of mutating the object prototype.
    Object.defineProperty(target, key, {
      value: value,
      enumerable: true,
      configurable: true,
      writable: true
    });
  }

  function buildAcceptedResponse(questions, selections) {
    questions = Array.isArray(questions) ? questions : [];
    var answers = {};
    var annotations = {};

    questions.forEach(function (question) {
      var selection = selectionFor(selections, question);
      var labels = selectedLabels(question, selection);
      var otherSelected = !!(selection && selection.otherSelected === true);
      var otherText = selection && typeof selection.otherText === "string" ? selection.otherText : "";
      var hasNotes = otherSelected && otherText.trim() !== "";
      var answerLabels = labels.slice();

      // Rust keeps real option labels (including a real label named "Other")
      // separate from the freeform Other selection. Only a pure freeform
      // answer becomes the synthetic ["Other"] label.
      if (!answerLabels.length && hasNotes) answerLabels = ["Other"];
      if (!answerLabels.length) return;

      var key = questionKey(question);
      setKey(answers, key, answerLabels);

      var annotation = {};
      var preview = selectedPreview(question, selection, labels);
      if (preview !== null) annotation.preview = preview;
      if (hasNotes) annotation.notes = otherText;
      if (Object.keys(annotation).length) setKey(annotations, key, annotation);
    });

    var result = { outcome: "accepted", answers: answers };
    if (Object.keys(annotations).length) result.annotations = annotations;
    return result;
  }

  function buildPartialAnswers(questions, selections) {
    questions = Array.isArray(questions) ? questions : [];
    var partial = {};

    questions.forEach(function (question) {
      var selection = selectionFor(selections, question);
      var labels = selectedLabels(question, selection);
      var otherSelected = !!(selection && selection.otherSelected === true);
      var otherText = selection && typeof selection.otherText === "string" ? selection.otherText : "";
      var hasNotes = otherSelected && otherText.trim() !== "";
      if (!labels.length && !hasNotes) return;
      setKey(partial, questionKey(question), labels.length ? labels.join(", ") : "Other");
    });

    return partial;
  }

  function response(outcome, payload) {
    if (outcome !== "accepted" && outcome !== "cancelled" &&
        outcome !== "chat_about_this" && outcome !== "skip_interview") {
      throw new Error("Unsupported question outcome: " + String(outcome));
    }
    if (outcome === "cancelled") return { outcome: "cancelled" };

    // The documented payload is { questions, selections }. Accept the array
    // plus third argument form as a small convenience for callers and tests.
    var questions = Array.isArray(payload) ? payload : (isObject(payload) && Array.isArray(payload.questions) ? payload.questions : []);
    var selections = Array.isArray(payload) ? arguments[2] : (isObject(payload) ? payload.selections : null);
    if (outcome === "accepted") return buildAcceptedResponse(questions, selections);
    return { outcome: outcome, partial_answers: buildPartialAnswers(questions, selections) };
  }

  root.QidiQuestions = {
    normalizeRequest: normalizeRequest,
    questionKey: questionKey,
    isMulti: isMulti,
    buildAcceptedResponse: buildAcceptedResponse,
    buildPartialAnswers: buildPartialAnswers,
    response: response
  };
})(typeof window !== "undefined" ? window : this);
