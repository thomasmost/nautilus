"use strict";
/* The script of every document of ci/edit-keys/check.py: the page and its
   two frames. A document instruments its own fields (the elements with a
   `data-field`), asks the checker for the next step addressed to it
   (GET /step?who=<name>&after=<id>; the name is the `data-who` of its
   root element) and answers each (POST /done). It decides nothing itself.

   Every field records the key-downs and key-ups it sees (the modifier
   keys' own left out; each key-down's `code` beside its `key`), the
   undos and redos Chromium carried out in it
   (`input` events of type historyUndo and historyRedo), and its cut, copy
   and paste events, which it cancels: the clipboard is the owner's, and a
   cancelled event neither writes nor reads it. A field with
   `data-field="own"` takes Cmd+Z for itself, as a site with its own undo
   does: it counts the key and prevents the default. */
const who = document.documentElement.dataset.who;
const records = {};

function chord(event) {
  const parts = [];
  if (event.metaKey) parts.push("meta");
  if (event.ctrlKey) parts.push("ctrl");
  if (event.altKey) parts.push("alt");
  if (event.shiftKey) parts.push("shift");
  parts.push(String(event.key).toLowerCase());
  return parts.join("+");
}

function fresh() {
  return { keydowns: [], codes: [], keyups: [], undos: 0, redos: 0, cut: 0, copy: 0, paste: 0, own: 0 };
}

function fields() {
  const all = {};
  for (const field of document.querySelectorAll("[data-field]")) all[field.id] = field;
  return all;
}

function instrument(field) {
  const takesUndo = field.dataset.field === "own";
  records[field.id] = fresh();
  field.addEventListener("keydown", (event) => {
    if (event.key === "Meta" || event.key === "Shift") return;
    records[field.id].keydowns.push(chord(event));
    records[field.id].codes.push(event.code);
    if (takesUndo && event.metaKey && !event.shiftKey && event.key.toLowerCase() === "z") {
      records[field.id].own += 1;
      event.preventDefault();
    }
  });
  field.addEventListener("keyup", (event) => {
    if (event.key === "Meta" || event.key === "Shift") return;
    records[field.id].keyups.push(chord(event));
  });
  field.addEventListener("input", (event) => {
    if (event.inputType === "historyUndo") records[field.id].undos += 1;
    if (event.inputType === "historyRedo") records[field.id].redos += 1;
  });
  for (const kind of ["cut", "copy", "paste"]) {
    field.addEventListener(kind, (event) => {
      records[field.id][kind] += 1;
      event.preventDefault();
    });
  }
}

/* Put "one two three" in the field as three steps of its undo history
   (the caret moved between the pieces, or Chromium keeps them as one
   step of typing), and give it the focus of its document. */
function setup(name, select) {
  const all = fields();
  for (const id of Object.keys(all)) records[id] = fresh();
  const field = all[name];
  window.focus();
  field.focus();
  field.select();
  document.execCommand("delete");
  for (const piece of ["one", " two", " three"]) {
    document.execCommand("insertText", false, piece);
    const end = field.value.length;
    field.setSelectionRange(0, 0);
    field.setSelectionRange(end, end);
  }
  if (select) field.select();
}

function state() {
  const out = {
    hasFocus: document.hasFocus(),
    active: document.activeElement && document.activeElement.id,
    fields: {},
  };
  for (const [id, field] of Object.entries(fields())) {
    out.fields[id] = Object.assign(
      { value: field.value, selection: [field.selectionStart, field.selectionEnd] },
      records[id],
    );
  }
  return out;
}

async function turn(after) {
  const reply = await fetch("/step?who=" + who + "&after=" + after, { cache: "no-store" });
  const step = await reply.json();
  if (!step || step.id === after || step.to !== who) return after;
  let result = null;
  if (step.do === "setup") {
    setup(step.field, Boolean(step.select));
    result = state();
  } else if (step.do === "focus_frame") {
    document.getElementById(step.frame).focus();
    result = state();
  } else if (step.do === "state") {
    result = state();
  }
  await fetch("/done", { method: "POST", body: JSON.stringify({ id: step.id, who, result }) });
  return step.id;
}

window.addEventListener("load", async () => {
  for (const field of Object.values(fields())) instrument(field);
  let after = 0;
  for (;;) {
    try {
      after = await turn(after);
    } catch (error) {
      console.log("edit-keys " + who + ": " + error);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
});
