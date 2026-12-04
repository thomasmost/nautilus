// Evaluated in a tab's page when the browser asks whether the tab may
// sleep. Answers { audio, edits, document }: sound playing now, form
// fields that differ from what the page gave them (or an editable
// element with the keyboard), and whether the tab shows a document in
// the browser's own viewer (a PDF) and not a web page. The top document
// only.
(() => {
  const viewer = document.contentType === 'application/pdf';
  const audio = [...document.querySelectorAll('audio, video')].some(
    (media) => !media.paused && !media.ended && !media.muted && media.volume > 0,
  );
  const edited = (field) => {
    if (field instanceof HTMLTextAreaElement) {
      return field.value !== field.defaultValue;
    }
    if (field instanceof HTMLSelectElement) {
      const options = [...field.options];
      if (field.multiple) {
        return options.some((option) => option.selected !== option.defaultSelected);
      }
      // A single select with no default shows its first option.
      const preset = options.findIndex((option) => option.defaultSelected);
      return field.selectedIndex !== (preset < 0 ? 0 : preset);
    }
    if (field instanceof HTMLInputElement) {
      switch (field.type) {
        case 'checkbox':
        case 'radio':
          return field.checked !== field.defaultChecked;
        case 'file':
          return field.files.length > 0;
        case 'hidden':
        case 'button':
        case 'submit':
        case 'reset':
        case 'image':
          return false;
        default:
          return field.value !== field.defaultValue;
      }
    }
    return false;
  };
  const fields = [...document.querySelectorAll('input, textarea, select')].some(edited);
  const active = document.activeElement;
  const editing = Boolean(active && active.isContentEditable);
  return { audio, edits: fields || editing, document: viewer };
})()
