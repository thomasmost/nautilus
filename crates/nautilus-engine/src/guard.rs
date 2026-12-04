//! Every CEF handler method runs under this guard.
//!
//! CEF calls a handler through an `extern "C"` function, and a panic
//! that unwinds out of one aborts the process, with every profile's
//! windows. Under the guard a panic ends at the handler: the method
//! answers its default, the panic hook has already written its report
//! (osmena's recorder, in the browser process), and the engine reports
//! an error at its next `drain_events`.
//!
//! What is left behind a caught panic is the view's state, which may be
//! part-way through a change. The panics known here are `RefCell`s
//! borrowed twice, which fail before anything is written; Reload
//! rebuilds a view's state from Chromium.
//!
//! The rule is held by a test below that reads the crate's sources:
//! every method inside a `wrap_*!` invocation has, as its whole body, one
//! call of `crate::guard::run(` or `crate::guard::run_or(`.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// How many messages wait for an engine to drain them. A renderer
/// process (the handlers of `store.rs` and `bridge/pages.rs`) has no
/// engine and drains nothing, so the queue is bounded.
const HELD: usize = 16;

thread_local! {
    static ERRORS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static CAUGHT: Cell<u64> = const { Cell::new(0) };
}

/// Run a handler method's body. A panic in it is contained: the method
/// answers `R::default()`, which is what the `cef` binding itself
/// answers for a method nobody implements (0, `None`, an empty struct).
pub(crate) fn run<R: Default>(name: &'static str, body: impl FnOnce() -> R) -> R {
    run_or(name, R::default(), body)
}

/// As [`run`], for the few methods whose safe answer is not the
/// binding's default (`can_close` must answer 1, or the window never
/// closes and CEF's shutdown crashes).
pub(crate) fn run_or<R>(name: &'static str, default: R, body: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(answer) => answer,
        Err(panic) => {
            contained(name, panic.as_ref());
            default
        }
    }
}

fn contained(name: &'static str, panic: &(dyn Any + Send)) {
    let what = panic
        .downcast_ref::<&'static str>()
        .map(|text| (*text).to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".to_string());
    log::error!("{name} panicked and was contained: {what}");
    CAUGHT.with(|caught| caught.set(caught.get() + 1));
    let message = format!(
        "{name} failed ({what}). The page may need a reload; see the diagnostics folder for a report."
    );
    ERRORS.with_borrow_mut(|errors| {
        if errors.len() < HELD {
            errors.push(message);
        }
    });
}

/// The errors of the panics contained since the last call, for the
/// engine to report (`Engine::drain_events`).
pub(crate) fn take_errors() -> Vec<String> {
    ERRORS.take()
}

/// How many panics the guard has contained on this thread, this run.
pub(crate) fn caught() -> u64 {
    CAUGHT.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::{caught, run, run_or, take_errors};

    #[test]
    fn a_body_that_ends_answers_what_it_answered() {
        assert_eq!(run("Test::plain", || 7), 7);
        assert!(take_errors().is_empty());
    }

    #[test]
    fn an_early_return_in_the_body_is_the_methods_answer() {
        let answer = run("Test::early", || -> i32 {
            let missing: Option<i32> = None;
            let Some(value) = missing else {
                return 3;
            };
            value
        });
        assert_eq!(answer, 3);
    }

    #[test]
    fn a_panicking_body_answers_the_default_and_the_next_call_runs() {
        let before = caught();
        let answer: i32 = run("Test::handler", || panic!("borrowed twice"));
        assert_eq!(answer, 0, "the binding's default for an int");
        let getter: Option<String> = run("Test::getter", || panic!("no handler"));
        assert_eq!(getter, None);
        assert_eq!(run("Test::handler", || 5), 5, "the next call runs");
        assert_eq!(caught(), before + 2);
        let errors = take_errors();
        assert_eq!(errors.len(), 2);
        assert!(errors[0].starts_with("Test::handler failed (borrowed twice)."));
        assert!(errors[0].ends_with("see the diagnostics folder for a report."));
        assert!(
            !errors[0].contains("was saved"),
            "no report is promised: {}",
            errors[0]
        );
        assert!(take_errors().is_empty(), "an error is reported once");
    }

    #[test]
    fn a_method_with_its_own_safe_answer_gives_that() {
        assert_eq!(run_or("Test::can_close", 1, || -> i32 { panic!("x") }), 1);
        take_errors();
    }

    #[test]
    fn a_panic_with_a_formatted_message_is_named() {
        let tab = 4;
        let _: () = run("Test::formatted", || panic!("no view for tab {tab}"));
        assert!(take_errors()[0].contains("no view for tab 4"));
    }

    #[test]
    fn a_process_that_drains_nothing_holds_a_bounded_number_of_errors() {
        for _ in 0..40 {
            let _: () = run("Test::renderer", || panic!("again"));
        }
        assert_eq!(take_errors().len(), super::HELD);
    }
}

/// The rule of this module's first paragraph, held against the sources.
#[cfg(test)]
mod source_rule {
    use std::path::{Path, PathBuf};

    /// Every file of the crate with a `wrap_*!` handler. `store.rs` and
    /// `bridge/pages.rs` run in the renderer process; they are guarded
    /// too (the answer is the default and nobody is told).
    const HANDLER_FILES: [&str; 10] = [
        "bridge/hidden_page.rs",
        "bridge/hub.rs",
        "bridge/pages.rs",
        "bridge/relay.rs",
        "delegate.rs",
        "devtools.rs",
        "engine.rs",
        "extensions.rs",
        "popup.rs",
        "store.rs",
    ];

    fn is_ident(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    /// `source` with every comment, string and character literal blanked
    /// (newlines kept), so that a brace or a word inside one is not read
    /// as code. Offsets are unchanged.
    fn code_only(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = bytes.to_vec();
        fn blank(out: &mut [u8], from: usize, to: usize) {
            for byte in &mut out[from..to] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
        }
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            if rest.starts_with(b"//") {
                let end = rest
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(bytes.len(), |n| i + n);
                blank(&mut out, i, end);
                i = end;
            } else if rest.starts_with(b"/*") {
                let mut depth = 1;
                let mut j = i + 2;
                while j < bytes.len() && depth > 0 {
                    if bytes[j..].starts_with(b"/*") {
                        depth += 1;
                        j += 2;
                    } else if bytes[j..].starts_with(b"*/") {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                blank(&mut out, i, j);
                i = j;
            } else if rest[0] == b'r'
                && (i == 0 || !is_ident(bytes[i - 1]) || bytes[i - 1] == b'b')
                && raw_string_end(rest).is_some()
            {
                let end = i + raw_string_end(rest).unwrap_or(1);
                blank(&mut out, i, end);
                i = end;
            } else if rest[0] == b'"' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(bytes.len());
                blank(&mut out, i, end);
                i = end;
            } else if rest[0] == b'\'' {
                // A character literal, or a lifetime (left alone).
                let end = if rest.get(1) == Some(&b'\\') {
                    rest[3..]
                        .iter()
                        .position(|b| *b == b'\'')
                        .map(|n| i + 3 + n + 1)
                } else {
                    let width = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                    (rest.get(1 + width) == Some(&b'\'')).then_some(i + width + 2)
                };
                match end {
                    Some(end) => {
                        blank(&mut out, i, end);
                        i = end;
                    }
                    None => i += 1,
                }
            } else {
                i += 1;
            }
        }
        String::from_utf8(out).expect("only whole literals and comments were blanked")
    }

    /// The length of the raw string that starts at `rest[0] == b'r'`
    /// (`r"…"`, `r#"…"#`), if it is one.
    fn raw_string_end(rest: &[u8]) -> Option<usize> {
        let hashes = rest[1..].iter().take_while(|b| **b == b'#').count();
        if rest.get(1 + hashes) != Some(&b'"') {
            return None;
        }
        let mut closing = vec![b'"'];
        closing.extend(std::iter::repeat_n(b'#', hashes));
        let body = 2 + hashes;
        rest[body..]
            .windows(closing.len())
            .position(|window| window == closing)
            .map(|n| body + n + closing.len())
    }

    /// The index of the bracket that closes the one at `open`.
    fn closing(code: &[u8], open: usize) -> usize {
        let (up, down) = match code[open] {
            b'{' => (b'{', b'}'),
            b'(' => (b'(', b')'),
            other => panic!("not a bracket: {}", other as char),
        };
        let mut depth = 0usize;
        for (at, byte) in code.iter().enumerate().skip(open) {
            if *byte == up {
                depth += 1;
            } else if *byte == down {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
        }
        panic!("a bracket opened at byte {open} is never closed");
    }

    /// Where the keyword `word` stands as a word of its own in
    /// `code[from..to]`, at brace depth 0 of that range.
    fn keyword(code: &[u8], from: usize, to: usize, word: &[u8]) -> Option<usize> {
        let mut depth = 0usize;
        let mut at = from;
        while at < to {
            match code[at] {
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                _ if depth == 0
                    && code[at..to].starts_with(word)
                    && (at == 0 || !is_ident(code[at - 1]))
                    && code
                        .get(at + word.len())
                        .is_some_and(|b| b.is_ascii_whitespace()) =>
                {
                    return Some(at);
                }
                _ => {}
            }
            at += 1;
        }
        None
    }

    #[derive(Debug, PartialEq)]
    struct Method {
        name: String,
        guarded: bool,
    }

    /// Every method of every `wrap_*!` invocation in `source`.
    fn handler_methods(source: &str) -> Vec<Method> {
        let text = code_only(source);
        let code = text.as_bytes();
        let mut methods = Vec::new();
        let mut at = 0;
        while let Some(found) = text[at..].find("wrap_") {
            let start = at + found;
            at = start + 5;
            if start > 0 && is_ident(code[start - 1]) {
                continue;
            }
            let name_end = start + code[start..].iter().take_while(|b| is_ident(**b)).count();
            // White space may stand between the name and the `!`.
            let bang = name_end
                + code[name_end..]
                    .iter()
                    .take_while(|b| b.is_ascii_whitespace())
                    .count();
            if code.get(bang) != Some(&b'!') {
                continue;
            }
            let Some(open) = text[bang..].find('{').map(|n| bang + n) else {
                continue;
            };
            let close = closing(code, open);
            let mut from = open + 1;
            while let Some(impl_at) = keyword(code, from, close, b"impl") {
                let body_open = impl_at + text[impl_at..].find('{').expect("an impl has a body");
                let body_close = closing(code, body_open);
                let mut method_from = body_open + 1;
                while let Some(fn_at) = keyword(code, method_from, body_close, b"fn") {
                    let name_start = fn_at
                        + 2
                        + code[fn_at + 2..]
                            .iter()
                            .take_while(|b| b.is_ascii_whitespace())
                            .count();
                    let name_len = code[name_start..]
                        .iter()
                        .take_while(|b| is_ident(**b))
                        .count();
                    let name = text[name_start..name_start + name_len].to_string();
                    let params = name_start + text[name_start..].find('(').expect("parameters");
                    let params_end = closing(code, params);
                    let fn_open = params_end + text[params_end..].find('{').expect("a body");
                    let fn_close = closing(code, fn_open);
                    let guarded = is_guarded(code, fn_open, fn_close);
                    methods.push(Method { name, guarded });
                    method_from = fn_close + 1;
                }
                from = body_close + 1;
            }
            at = close;
        }
        methods
    }

    /// Whether the body of a method, between the braces at `open` and
    /// `close` (`code` as `code_only` blanked it), is one guard call: it
    /// begins with `crate::guard::run(` or `crate::guard::run_or(` after
    /// white space, and from that call's matching `)` to the closing brace
    /// there is only white space. A statement after the call (a `;` and
    /// anything more) and a longer name (`crate::guard::running(`) do not
    /// make it guarded.
    fn is_guarded(code: &[u8], open: usize, close: usize) -> bool {
        const RUN: &[u8] = b"crate::guard::run(";
        const RUN_OR: &[u8] = b"crate::guard::run_or(";
        let body = &code[open + 1..close];
        let start = body.iter().take_while(|b| b.is_ascii_whitespace()).count();
        let call = &body[start..];
        let paren = if call.starts_with(RUN) {
            RUN.len() - 1
        } else if call.starts_with(RUN_OR) {
            RUN_OR.len() - 1
        } else {
            return false;
        };
        let end = closing(code, open + 1 + start + paren);
        code[end + 1..close].iter().all(|b| b.is_ascii_whitespace())
    }

    fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the crate's sources") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                rust_files(&path, into);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                into.push(path);
            }
        }
    }

    #[test]
    fn the_reader_finds_methods_and_whether_they_are_guarded() {
        let source = r##"
            wrap_window_delegate! {
                struct Delegate { manager: Rc<Manager> }
                impl ViewDelegate {}
                impl WindowDelegate {
                    /// A doc line with a brace { in it.
                    fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
                        crate::guard::run_or("Delegate::can_close", 1, || 1)
                    }
                    fn on_window_created(&self, window: Option<&mut Window>) {
                        log::debug!("a string with a brace {{ and a fn word");
                        let _ = window;
                    }
                }
            }
            fn unwrap_all() {}
            wrap_keyboard_handler! {
                struct Keys;
                impl KeyboardHandler {
                    #[cfg(windows)]
                    fn on_key_event(&self, c: char) -> i32 {
                        // crate::guard::run in a comment is no guard.
                        if c == '{' { return 1; }
                        0
                    }
                    #[cfg(target_os = "macos")]
                    fn on_key_event(&self, _c: char) -> i32 {
                        crate::guard::run("Keys::on_key_event", || 0)
                    }
                }
            }
        "##;
        let methods = handler_methods(source);
        let seen: Vec<(&str, bool)> = methods
            .iter()
            .map(|m| (m.name.as_str(), m.guarded))
            .collect();
        assert_eq!(
            seen,
            [
                ("can_close", true),
                ("on_window_created", false),
                ("on_key_event", false),
                ("on_key_event", true),
            ]
        );
    }

    #[test]
    fn a_method_is_guarded_only_when_the_guard_is_its_whole_body() {
        let source = r##"
            wrap_window_delegate ! {
                struct Spaced;
                impl WindowDelegate {
                    fn only(&self) { crate::guard::run("Spaced::only", || {}) }
                    fn after(&self) { crate::guard::run("Spaced::after", || {}); risky(); }
                    fn prefix(&self) { crate::guard::running() }
                    fn spaced(&self) -> i32 { crate::guard::run_or("Spaced::spaced", 1, || 1) }
                    fn semicolon(&self) { crate::guard::run("Spaced::semicolon", || {}); }
                    fn leading(&self) { risky(); crate::guard::run("Spaced::leading", || {}) }
                }
            }
        "##;
        let methods = handler_methods(source);
        let seen: Vec<(&str, bool)> = methods
            .iter()
            .map(|m| (m.name.as_str(), m.guarded))
            .collect();
        assert_eq!(
            seen,
            [
                ("only", true),
                ("after", false),
                ("prefix", false),
                ("spaced", true),
                ("semicolon", false),
                ("leading", false),
            ]
        );
    }

    #[test]
    fn every_handler_method_runs_under_the_guard() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();
        let mut with_handlers = Vec::new();
        let mut bare = Vec::new();
        let mut total = 0;
        for file in &files {
            let source = std::fs::read_to_string(file).expect("a source file");
            let methods = handler_methods(&source);
            if methods.is_empty() {
                continue;
            }
            let name = file
                .strip_prefix(&src)
                .expect("under src")
                .to_string_lossy()
                .replace('\\', "/");
            total += methods.len();
            bare.extend(
                methods
                    .iter()
                    .filter(|method| !method.guarded)
                    .map(|method| format!("{name}: {}", method.name)),
            );
            with_handlers.push(name);
        }
        let mut expected: Vec<String> = HANDLER_FILES
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        expected.sort();
        assert_eq!(
            with_handlers, expected,
            "the files with `wrap_*!` handlers changed: guard the new one's methods and list it in HANDLER_FILES"
        );
        // A floor: the sources have 118 handler methods. A new handler method
        // raises it, so the count cannot fall by a handler's silent loss.
        assert!(
            total >= 118,
            "only {total} handler methods found: the reader has lost its way"
        );
        assert!(
            bare.is_empty(),
            "{} handler method(s) outside the guard (of {total}):\n{}",
            bare.len(),
            bare.join("\n")
        );
    }
}
