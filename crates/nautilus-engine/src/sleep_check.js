// Evaluated in a tab's page when the browser asks whether the tab may
// sleep. One expression answering { audio, edits, document, sign }: three
// booleans, and a word of this script's for which sign made an edit (for
// the engine's log). Anything but the three booleans, a throw included, is
// no answer, which keeps the tab awake.
//
// What it sees, in the top document and in every open shadow root in it,
// however deep:
// - audio: a media element (<audio>, <video>) playing, not muted, its
//   volume above 0.
// - edits: a field whose value differs from the default the page gave it,
//   that default cleaned as the browser cleans it (a range without a value
//   is at its midpoint, a colour without one is black, a date or a number
//   that is not one is empty); a check box or a radio button changed; a
//   select whose choice is not the one it starts with; a file chosen; or the
//   element with the keyboard, followed into open shadow roots, being a
//   contenteditable, or a text field (a <textarea>, or an <input> of type
//   text, search, email, url, tel, password or number) holding text.
//   Also an edit: a page that objects to being unloaded. A tab put to sleep
//   is closed without the page's "leave?" prompt, so the page is asked
//   here: a `beforeunload` event made by this script is dispatched on the
//   top window and on every same-origin frame's window below it, at most
//   MAX_FRAMES windows in all, and the page objects when a handler cancels
//   the event or gives it a returnValue (what makes a browser prompt). A
//   handler's presence alone is not an edit: many sites keep one on every
//   page and object only while something is unsaved, and a tab of theirs
//   would never sleep (the first form of this check, build 112, took
//   presence for an edit; Gmail and GitHub never slept). The page is asked
//   only when nothing else keeps the tab awake.
// - document: the tab shows the browser's own viewer of a PDF, not a page.
// What it does not see: sound that no media element in the page plays (a
// `new Audio()` never attached, Web Audio); form fields and media inside an
// <iframe> or a closed shadow root; a cross-origin frame's `beforeunload`
// handler; unsaved work a page guards with no `beforeunload` handler at all
// (or registers only once the user starts to leave); a handler that objects
// only to an event the browser made (`isTrusted`); a field of a page that
// keeps defaultValue in step with the value (React) once the field has lost
// the keyboard; a contenteditable without the keyboard. What it sees though
// nobody typed (the safe side: the tab stays awake): a field a script or
// autofill filled through .value; a field with the keyboard holding text.
// What it costs the page: its `beforeunload` handlers run though it is not
// leaving, each time the tab is asked and nothing else keeps it awake; a
// handler that does work there (ends a connection, sends statistics) does
// it then.
//
// Cost: one walk visits every element of the page once, those of each open
// shadow root too, as a querySelectorAll('*') would; a field of a type the
// browser cleans costs one input element more, never attached, and past
// PROBES of them the default is taken as it is (which can only keep the
// tab awake). The `beforeunload` question visits at most MAX_FRAMES windows
// and stops at the first that objects.
(() => {
  const viewer = document.contentType === 'application/pdf';
  // The walk: the form fields and the media elements of the document and of
  // every open shadow root met on the way, a root inside a root included.
  const fields = [];
  const media = [];
  const roots = [document];
  for (let i = 0; i < roots.length; i += 1) {
    const walker = document.createTreeWalker(roots[i], NodeFilter.SHOW_ELEMENT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (
        node instanceof HTMLInputElement ||
        node instanceof HTMLTextAreaElement ||
        node instanceof HTMLSelectElement
      ) {
        fields.push(node);
      } else if (node instanceof HTMLMediaElement) {
        media.push(node);
      }
      const root = node.shadowRoot;
      if (root instanceof ShadowRoot) {
        roots.push(root);
      }
    }
  }
  const audio = media.some(
    (medium) => !medium.paused && !medium.ended && !medium.muted && medium.volume > 0,
  );
  // The input types whose value the browser cleans whatever it holds.
  const CLEANED = new Set([
    'number', 'range', 'color', 'date', 'month', 'week', 'time',
    'datetime-local', 'email', 'url',
  ]);
  // The text fields: a <textarea> and these input types.
  const TEXT = new Set(['text', 'search', 'email', 'url', 'tel', 'password', 'number']);
  const PROBES = 500;
  let probes = 0;
  // A field's default as the browser cleans it: the same type, bounds and
  // `multiple` on an input never attached, its value attribute set to the
  // field's, its value read back. Other types only lose line breaks, so a
  // default without one is taken as it is.
  const cleanDefault = (field) => {
    const given = field.defaultValue;
    if (!CLEANED.has(field.type) && !/[\r\n]/.test(given)) {
      return given;
    }
    if (probes >= PROBES) {
      return given;
    }
    probes += 1;
    const probe = field.ownerDocument.createElement('input');
    probe.type = field.type;
    for (const name of ['min', 'max', 'step', 'multiple']) {
      if (field.hasAttribute(name)) {
        probe.setAttribute(name, field.getAttribute(name));
      }
    }
    probe.defaultValue = given;
    return probe.value;
  };
  const disabled = (option) =>
    option.disabled ||
    (option.parentElement instanceof HTMLOptGroupElement && option.parentElement.disabled);
  // The option a single select starts with: the last one marked selected;
  // with none marked, none in a list box (size above 1), and in a drop-down
  // the first option that is not disabled, or none when all are.
  const startIndex = (select) => {
    const options = [...select.options];
    for (let i = options.length - 1; i >= 0; i -= 1) {
      if (options[i].defaultSelected) {
        return i;
      }
    }
    if (select.size > 1) {
      return -1;
    }
    return options.findIndex((option) => !disabled(option));
  };
  const edited = (field) => {
    if (field instanceof HTMLTextAreaElement) {
      return field.value !== field.defaultValue;
    }
    if (field instanceof HTMLSelectElement) {
      if (field.multiple) {
        return [...field.options].some((option) => option.selected !== option.defaultSelected);
      }
      return field.selectedIndex !== startIndex(field);
    }
    switch (field.type) {
      case 'checkbox':
      case 'radio':
        return field.checked !== field.defaultChecked;
      case 'file':
        return Boolean(field.files && field.files.length > 0);
      case 'hidden':
      case 'button':
      case 'submit':
      case 'reset':
      case 'image':
        return false;
      default:
        return field.value !== cleanDefault(field);
    }
  };
  // The element with the keyboard, followed down through open shadow roots.
  let active = document.activeElement;
  while (active && active.shadowRoot instanceof ShadowRoot && active.shadowRoot.activeElement) {
    active = active.shadowRoot.activeElement;
  }
  const typing = Boolean(
    active &&
      (active.isContentEditable ||
        ((active instanceof HTMLTextAreaElement ||
          (active instanceof HTMLInputElement && TEXT.has(active.type))) &&
          active.value !== '')),
  );
  const edited_field = fields.some(edited);
  // Whether a window's page objects to being unloaded: a `beforeunload`
  // event made here is dispatched on it, as a close would, and the page
  // objects by cancelling it or by giving it a returnValue (a handler set
  // through `onbeforeunload` that returns a string does both). A window that
  // cannot be asked is taken to object. Nothing here throws out.
  const objects = (win) => {
    try {
      const event = win.document.createEvent('BeforeUnloadEvent');
      event.initEvent('beforeunload', false, true);
      win.dispatchEvent(event);
      return (
        event.defaultPrevented ||
        (typeof event.returnValue === 'string' && event.returnValue !== '')
      );
    } catch (e) {
      return true;
    }
  };
  // The top window, then the frames below it, breadth first, while a
  // frame's document can be read (a cross-origin frame's throws).
  const MAX_FRAMES = 50;
  const unloadGuard = () => {
    const windows = [window];
    for (let i = 0; i < windows.length; i += 1) {
      if (objects(windows[i])) {
        return true;
      }
      let count = 0;
      try {
        count = windows[i].frames.length;
      } catch (e) {
        count = 0;
      }
      for (let j = 0; j < count && windows.length < MAX_FRAMES; j += 1) {
        try {
          const child = windows[i].frames[j];
          if (child.document) {
            windows.push(child);
          }
        } catch (e) {
          // Cross-origin: not asked.
        }
      }
    }
    return false;
  };
  // The page is asked only when nothing else keeps the tab awake, so a page
  // is told it is about to be unloaded only when, but for its answer, it is.
  let unsaved = false;
  if (!viewer && !audio && !typing && !edited_field) {
    try {
      unsaved = unloadGuard();
    } catch (e) {
      // Not expected: the walk catches its own. Unsure is awake.
      unsaved = true;
    }
  }
  // Which sign made an edit, for the engine's log: one of these words, never
  // text of the page's.
  const sign = typing ? 'typing' : edited_field ? 'field' : unsaved ? 'unload' : 'none';
  return { audio, edits: typing || edited_field || unsaved, document: viewer, sign };
})()
