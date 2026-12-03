//! The source rule of the recorded log lines (the convention "What a page
//! wrote is never recorded" in CLAUDE.md). A test reads every `.rs` file
//! under `crates/nautilus-engine/src` and `crates/nautilus/src`, and checks
//! each log invocation (`log::trace!` … `log::error!`, `log!`, and the bare
//! level macros) that is not under `PAGE_TEXT_TARGET`:
//!
//! - a placeholder whose value is named as an address (`url`, `uri`, `href`,
//!   `address`, `origin`, `link`, `location`, `source`, `target`, `page`, or
//!   a name ending in `_url`, `_uri`, `_href`, `_address`, `_origin`,
//!   `_link`; the last segment of a path counts, so `self.url` and
//!   `request.url()` do, and so does an inline capture `{url:?}`) must be a
//!   call of `logged_address`, `logged_url` or `logged_page_path` that is
//!   the whole value (`crate::logged_url(&url)`); a helper inside a larger
//!   expression does not pass;
//! - a `{:?}` placeholder whose value is named as something a page or an
//!   extension sends (`request`, `event`, `input`, `command`, `call`,
//!   `message`, `params`, `value`, `json`, `answer`, `result`, `update`)
//!   must be a call of `variant_name` that is the whole value, which keeps
//!   the variant's name and nothing it carries;
//! - a value listed in `ALLOWED`, by file and exact expression, is not
//!   checked. Each entry has a reason, and a test fails when an entry no
//!   longer matches a line, so the list cannot rot.
//!
//! What it cannot see: a value whose name hides what it holds (`let x = url;
//! log::debug!("{x}")`, or any `{:?}` of a value called `thing`); a value
//! bound by a `let` before the call, unless its name says what it is; a
//! format string built by a macro or a `concat!`, which it reports as an
//! unparsed format rather than passing; a log call made through a helper
//! that logs on another's behalf (`report_error` in `extensions.rs` logs its
//! `message` argument at error level, a value the rule does not check: it is
//! Chromium's error text, file paths and extension names, which CLAUDE.md
//! accepts); a path other than `log::` or a bare level macro.
//! `eprintln!` and `format!` print to stderr or to a string and are not
//! checked. Whether a value is page text is a judgement the rule does not
//! make: the `ALLOWED` reasons and CLAUDE.md's convention "What a page wrote
//! is never recorded" record it.
//!
//! The rule reads the text: comments are blanked, string literals are kept
//! (the format string is what says what is printed).

use std::path::{Path, PathBuf};

/// The words of a value's name that say it is an address. A page's title
/// is here too: it is text the page wrote, and osmena's snapshot records
/// one only under its own rule, so the engine's lines do not print it.
const ADDRESS_WORDS: [&str; 11] = [
    "url", "uri", "href", "address", "origin", "link", "location", "source", "target", "page",
    "title",
];

/// The endings of a name that say it is an address (or a page's title).
const ADDRESS_SUFFIXES: [&str; 7] = [
    "_url", "_uri", "_href", "_address", "_origin", "_link", "_title",
];

/// The names of values of a page or an extension, which `{:?}` would print
/// with the addresses, titles and free text they carry.
const DEBUG_WORDS: [&str; 12] = [
    "request", "event", "input", "command", "call", "message", "params", "value", "json", "answer",
    "result", "update",
];

/// The helpers a recorded address goes through.
const ADDRESS_HELPERS: [&str; 3] = ["logged_address", "logged_url", "logged_page_path"];

/// Whether `expr` is a call of one of `helpers` that is the whole value:
/// a path ending in the helper's name, then its arguments to the end.
/// `logged_url(&u).len() + url` is not, because the value is a sum.
fn calls_helper(expr: &str, helpers: &[&str]) -> bool {
    let expr = expr.trim();
    let Some(open) = expr.find('(') else {
        return false;
    };
    let path = &expr[..open];
    let name = path.rsplit("::").next().unwrap_or(path);
    let is_path = !path.is_empty() && path.bytes().all(|b| is_ident(b) || b == b':');
    is_path
        && helpers.contains(&name)
        && expr.ends_with(')')
        && matching_close(expr, open) == Some(expr.len() - 1)
}

/// The index of the `)` that closes the `(` at `open` in `text`, outside
/// string literals.
fn matching_close(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        if let Some(end) = literal_end(bytes, i) {
            i = end;
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The helper a `{:?}` value of a page's or an extension's goes through.
const DEBUG_HELPER: &str = "variant_name";

/// The level macros the rule finds (`log::info!`, `info!`, `log!`, …).
const LEVELS: [&str; 6] = ["trace", "debug", "info", "warn", "error", "log"];

/// Values that are not page-controlled, as `(file, expression, reason)`:
/// the file is `<crate>/src/<path>` and the expression is the argument as
/// written (for an inline capture, `{name}`).
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "nautilus-engine/src/delegate.rs",
        "{answer}",
        "the folder a file dialog is answered with: the engine's own choice (`dialog_answer`), a path",
    ),
    (
        "nautilus-engine/src/bridge/hub.rs",
        "call.asker",
        "an `Asker`: its variant and a tab id, never text (transport.rs)",
    ),
    (
        "nautilus-engine/src/bridge/hub.rs",
        "{page}",
        "a page lane's key, a number the lane assigns",
    ),
    (
        "nautilus-engine/src/bridge/state.rs",
        "telling.page",
        "a page lane's key, a number the lane assigns",
    ),
    (
        "nautilus-engine/src/bridge/relay.rs",
        "{target}",
        "a DevTools target id that Chromium reports (`target_id_of`), an identifier, not text",
    ),
    (
        "nautilus-engine/src/bridge/install.rs",
        "source.display()",
        "a file path: an extension's own folder or one of its files, which the user chose to load",
    ),
    (
        "nautilus-engine/src/extensions.rs",
        "source.display()",
        "a file path: the extension folder the user chose to load",
    ),
    (
        "nautilus-engine/src/delegate.rs",
        "title.chars().count()",
        "a count of the characters of a page's title, which is no text: the title itself goes under `web_page_text`",
    ),
    (
        "nautilus-engine/src/extensions.rs",
        "command.name",
        "an extension's command name as its manifest gives it (CLAUDE.md, the convention \"What a page wrote is never recorded\": a command's name is accepted)",
    ),
];

/// One value a recorded line prints, and why the rule stops on it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) reason: &'static str,
    pub(crate) key: String,
}

/// What the rule read in one file: the log invocations it checked (the ones
/// under `PAGE_TEXT_TARGET` are counted and not checked), and what it stopped on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    pub(crate) calls: usize,
    pub(crate) violations: Vec<Violation>,
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The end of the literal that starts at `bytes[i]` (a string, a raw string
/// or a character literal), if one does. A lifetime is not a literal.
fn literal_end(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = &bytes[i..];
    match rest[0] {
        b'"' => {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'"' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            Some((j + 1).min(bytes.len()))
        }
        b'r' if (i == 0 || !is_ident(bytes[i - 1]) || bytes[i - 1] == b'b') => {
            raw_end(rest).map(|len| i + len)
        }
        b'\'' => {
            if bytes.get(i + 1) == Some(&b'\\') {
                bytes
                    .get(i + 3..)?
                    .iter()
                    .position(|b| *b == b'\'')
                    .map(|n| i + 3 + n + 1)
            } else if bytes.get(i + 2) == Some(&b'\'') {
                Some(i + 3)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The length of the raw string at `rest[0] == b'r'` (`r"…"`, `r#"…"#`).
fn raw_end(rest: &[u8]) -> Option<usize> {
    let hashes = rest[1..].iter().take_while(|b| **b == b'#').count();
    if rest.get(1 + hashes) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    rest[2 + hashes..]
        .windows(close.len())
        .position(|window| window == close.as_slice())
        .map(|n| 2 + hashes + n + close.len())
}

/// `source` with its comments blanked (the line breaks kept), and nothing
/// else changed: string literals stay as they are.
fn blank_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let end = if rest.starts_with(b"//") {
            rest.iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |n| i + n)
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
            j
        } else if let Some(end) = literal_end(bytes, i) {
            i = end;
            continue;
        } else {
            i += 1;
            continue;
        };
        for byte in &mut out[i..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        i = end;
    }
    String::from_utf8(out).expect("only comments were blanked")
}

/// The top-level arguments of the call whose `(` is at `open`, and the
/// index of its `)`.
fn args_of(code: &str, open: usize) -> Option<Vec<&str>> {
    let bytes = code.as_bytes();
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = open + 1;
    let mut i = open + 1;
    while i < bytes.len() {
        if let Some(end) = literal_end(bytes, i) {
            i = end;
            continue;
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth > 0 => depth -= 1,
            b')' => {
                args.push(&code[start..i]);
                return Some(
                    args.into_iter()
                        .map(str::trim)
                        .filter(|arg| !arg.is_empty())
                        .collect(),
                );
            }
            b',' if depth == 0 => {
                args.push(&code[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The identifiers of an expression, outside its string literals.
fn identifiers(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = literal_end(bytes, i) {
            i = end;
        } else if is_ident(bytes[i])
            && !bytes[i].is_ascii_digit()
            && (i == 0 || !is_ident(bytes[i - 1]))
        {
            let start = i;
            while i < bytes.len() && is_ident(bytes[i]) {
                i += 1;
            }
            out.push(&expr[start..i]);
        } else {
            i += 1;
        }
    }
    out
}

/// The placeholders of a format string: each one's argument name (empty
/// for the next positional one, digits for an index, an identifier for a
/// named argument or an inline capture) and whether it is a `{:?}`.
fn placeholders(format: &str) -> Vec<(String, bool)> {
    let bytes = format.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' && bytes.get(i + 1) == Some(&b'{') {
            i += 2;
        } else if bytes[i] == b'{' {
            let Some(close) = format[i..].find('}').map(|n| i + n) else {
                break;
            };
            let inside = &format[i + 1..close];
            let (name, spec) = inside.split_once(':').unwrap_or((inside, ""));
            out.push((name.trim().to_string(), spec.contains('?')));
            i = close + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Whether an argument is `name = expr` (and not a comparison).
fn named(arg: &str) -> Option<(&str, &str)> {
    let (name, expr) = arg.split_once('=')?;
    let name = name.trim();
    let is_name = !name.is_empty() && name.bytes().all(is_ident);
    (is_name && !expr.starts_with('=')).then(|| (name, expr.trim()))
}

/// The line of byte `at` in `code` (one based).
fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

/// Checks the log invocations of one file's source. `file` names the file
/// as `ALLOWED` does.
pub(crate) fn scan(file: &str, source: &str, allowed: &[(&str, &str, &str)]) -> Scan {
    let code = blank_comments(source);
    let bytes = code.as_bytes();
    let mut scanned = Scan::default();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = literal_end(bytes, i) {
            i = end;
            continue;
        }
        if bytes[i] != b'!' || bytes.get(i + 1) != Some(&b'(') {
            i += 1;
            continue;
        }
        let name_start = code[..i]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(0, |n| n + 1);
        let name = &code[name_start..i];
        let preceded_by_ident =
            name_start > 0 && (is_ident(bytes[name_start - 1]) || bytes[name_start - 1] == b'.');
        i += 1;
        if preceded_by_ident || !LEVELS.contains(&name) {
            continue;
        }
        let Some(mut args) = args_of(&code, i) else {
            continue;
        };
        let line = line_of(&code, name_start);
        scanned.calls += 1;
        let target = args
            .iter()
            .position(|arg| arg.starts_with("target:") && !arg.starts_with("target::"));
        if let Some(at) = target {
            let value = args.remove(at)["target:".len()..].trim();
            if value.ends_with("PAGE_TEXT_TARGET") {
                continue;
            }
        }
        if name == "log" && !args.is_empty() {
            args.remove(0);
        }
        let Some((format, values)) = args.split_first() else {
            continue;
        };
        if !format.starts_with('"') {
            scanned.violations.push(Violation {
                file: file.to_string(),
                line,
                reason: "unparsed format",
                key: (*format).to_string(),
            });
            continue;
        }
        let text = format.trim_start_matches('"').trim_end_matches('"');
        let named_args: Vec<(&str, &str)> = values.iter().filter_map(|arg| named(arg)).collect();
        let positional: Vec<&str> = values
            .iter()
            .copied()
            .filter(|arg| named(arg).is_none())
            .collect();
        let mut next = 0;
        for (name, debug) in placeholders(text) {
            let (key, expr) = if name.is_empty() {
                next += 1;
                let expr = positional.get(next - 1).copied().unwrap_or("");
                (expr.to_string(), expr.to_string())
            } else if name.bytes().all(|b| b.is_ascii_digit()) {
                let expr = name
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| positional.get(n).copied())
                    .unwrap_or("");
                (expr.to_string(), expr.to_string())
            } else if let Some((_, expr)) = named_args.iter().find(|(n, _)| *n == name) {
                ((*expr).to_string(), (*expr).to_string())
            } else {
                (format!("{{{name}}}"), name.clone())
            };
            let ids = identifiers(&expr);
            let mut reasons = Vec::new();
            let helped = calls_helper(&expr, &ADDRESS_HELPERS);
            let address = ids.iter().any(|id| {
                ADDRESS_WORDS.contains(id) || ADDRESS_SUFFIXES.iter().any(|s| id.ends_with(s))
            });
            if address && !helped {
                reasons.push("address");
            }
            let variant = calls_helper(&expr, &[DEBUG_HELPER]);
            if debug && !variant && ids.iter().any(|id| DEBUG_WORDS.contains(id)) {
                reasons.push("debug");
            }
            for reason in reasons {
                let allowed_here = allowed
                    .iter()
                    .any(|(f, k, _)| *f == file && *k == key.as_str());
                if !allowed_here {
                    scanned.violations.push(Violation {
                        file: file.to_string(),
                        line,
                        reason,
                        key: key.clone(),
                    });
                }
            }
        }
    }
    scanned
}

/// The `.rs` files under `dir`, in any order.
fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ALLOWED, Violation, scan};

    fn reasons(source: &str) -> Vec<&'static str> {
        scan("x/src/sample.rs", source, &[])
            .violations
            .iter()
            .map(|v| v.reason)
            .collect()
    }

    #[test]
    fn a_line_that_prints_an_address_unchecked_is_caught_at_every_level() {
        assert_eq!(
            reasons(r#"log::debug!("load started at {url}");"#),
            ["address"]
        );
        assert_eq!(reasons(r#"log::info!("download {}", url);"#), ["address"]);
        assert_eq!(
            reasons(r#"log::warn!("cannot copy {}", self.url);"#),
            ["address"]
        );
        assert_eq!(
            reasons(r#"log::error!("x {}", request.url());"#),
            ["address"]
        );
    }

    #[test]
    fn a_title_printed_unchecked_is_caught_at_every_level() {
        assert_eq!(
            reasons(r#"log::debug!("tab {}: title {title:?}", id);"#),
            ["address"]
        );
        assert_eq!(reasons(r#"log::info!("title {}", title);"#), ["address"]);
        assert_eq!(
            reasons(r#"log::warn!("{:?}", self.tab_title);"#),
            ["address"]
        );
    }

    #[test]
    fn a_title_under_the_page_text_target_is_not_checked() {
        assert!(
            reasons(r#"log::debug!(target: PAGE_TEXT_TARGET, "tab {}: title {title:?}", id);"#)
                .is_empty()
        );
    }

    #[test]
    fn a_line_through_the_helper_is_not_caught() {
        assert!(reasons(r#"log::debug!("load started at {}", logged_address(&url));"#).is_empty());
        assert!(reasons(r#"log::debug!("at {}", crate::logged_url(&self.url));"#).is_empty());
        assert!(reasons(r#"log::debug!("at {url}", url = logged_url(&u));"#).is_empty());
    }

    #[test]
    fn a_line_under_the_page_text_target_is_not_checked() {
        let source = r#"log::info!(target: PAGE_TEXT_TARGET, "console {url}");"#;
        assert!(reasons(source).is_empty());
        let by_path = r#"log::log!(target: crate::PAGE_TEXT_TARGET, level, "{url:?}");"#;
        assert!(reasons(by_path).is_empty());
    }

    #[test]
    fn a_debug_of_a_page_value_is_caught_unless_it_is_the_variant_name() {
        assert_eq!(reasons(r#"log::debug!("got {:?}", request);"#), ["debug"]);
        assert_eq!(reasons(r#"log::debug!("got {request:?}");"#), ["debug"]);
        assert!(reasons(r#"log::debug!("got {}", variant_name(&request));"#).is_empty());
        assert!(reasons(r#"log::debug!("got {:?}", count);"#).is_empty());
    }

    #[test]
    fn a_comment_or_a_string_is_not_a_call() {
        assert!(reasons(r#"// log::debug!("{url}");"#).is_empty());
        assert!(reasons(r#"let s = "log::debug!(\"{url}\")";"#).is_empty());
        assert!(reasons("/* log::warn!(\"{url}\") */ fn f() {}").is_empty());
    }

    #[test]
    fn a_call_across_lines_is_read_whole() {
        let source = "log::debug!(\n    \"load {}\",\n    url,\n);";
        assert_eq!(reasons(source), ["address"]);
    }

    #[test]
    fn a_value_named_in_the_allow_list_is_not_caught() {
        let source = r#"log::info!("bundle at {}", bundle_url);"#;
        let allowed = [(
            "x/src/sample.rs",
            "bundle_url",
            "the bundle's own path, not a page's",
        )];
        assert!(
            scan("x/src/sample.rs", source, &allowed)
                .violations
                .is_empty()
        );
        assert_eq!(
            scan("x/src/other.rs", source, &allowed).violations,
            vec![Violation {
                file: "x/src/other.rs".to_string(),
                line: 1,
                reason: "address",
                key: "bundle_url".to_string(),
            }]
        );
    }

    #[test]
    fn a_format_that_is_no_literal_is_reported() {
        assert_eq!(
            reasons("log::info!(concat!(\"a\", \"b\"));"),
            ["unparsed format"]
        );
    }

    #[test]
    fn the_real_allow_list_names_only_files_of_this_workspace() {
        for (file, _, reason) in ALLOWED {
            assert!(file.contains("/src/"), "{file}");
            assert!(!reason.is_empty());
        }
    }

    /// The name `ALLOWED` knows a source file by: the crate, `src`, and the
    /// file's path under it with `/` between its parts on every system (a
    /// path's own display has `\` on Windows, which no entry would match).
    fn label_of(crate_name: &str, under_src: &std::path::Path) -> String {
        let parts: Vec<String> = under_src
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        format!("{crate_name}/src/{}", parts.join("/"))
    }

    #[test]
    fn a_source_file_is_named_with_forward_slashes_on_every_system() {
        let nested: std::path::PathBuf = ["bridge", "hub.rs"].iter().collect();
        assert_eq!(label_of("x", &nested), "x/src/bridge/hub.rs");
        assert_eq!(
            label_of("x", std::path::Path::new("host.rs")),
            "x/src/host.rs"
        );
    }

    /// The sources of the engine and of the binary: every log invocation
    /// that is not under `PAGE_TEXT_TARGET` prints no address, and no page
    /// value with `{:?}`, unless it is in `ALLOWED`.
    #[test]
    fn every_recorded_log_line_prints_no_unchecked_address_or_page_value() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let roots = [
            ("nautilus-engine", manifest.join("src")),
            ("nautilus", manifest.join("../nautilus/src")),
        ];
        let mut calls = 0;
        let mut files_read = 0;
        let mut unlisted = Vec::new();
        let mut matched = [false; ALLOWED.len()];
        for (crate_name, dir) in roots {
            let mut files = Vec::new();
            super::rust_files(&dir, &mut files);
            for file in files {
                if file.file_name() == Some(std::ffi::OsStr::new("log_rule.rs")) {
                    continue;
                }
                let label = label_of(
                    crate_name,
                    file.strip_prefix(&dir).expect("under the source directory"),
                );
                let source = std::fs::read_to_string(&file).expect("a source file");
                files_read += 1;
                let scanned = scan(&label, &source, &[]);
                calls += scanned.calls;
                for violation in scanned.violations {
                    match ALLOWED
                        .iter()
                        .position(|(f, k, _)| *f == violation.file && *k == violation.key)
                    {
                        Some(at) => matched[at] = true,
                        None => unlisted.push(violation),
                    }
                }
            }
        }
        assert!(
            files_read > 40,
            "the rule read only {files_read} source files"
        );
        assert!(calls > 100, "the rule read only {calls} log invocations");
        let listed: Vec<String> = unlisted
            .iter()
            .map(|v| format!("{}:{} {} `{}`", v.file, v.line, v.reason, v.key))
            .collect();
        assert!(
            listed.is_empty(),
            "{} unchecked values:\n{}",
            listed.len(),
            listed.join("\n")
        );
        let stale: Vec<String> = ALLOWED
            .iter()
            .zip(matched)
            .filter(|(_, used)| !used)
            .map(|((file, key, _), _)| format!("{file} `{key}`"))
            .collect();
        assert!(
            stale.is_empty(),
            "ALLOWED entries that match no recorded line: {}",
            stale.join(", ")
        );
    }

    #[test]
    fn a_helper_must_be_the_whole_value_and_a_page_path_helper_passes() {
        assert_eq!(
            reasons(r#"log::debug!("at {}", logged_url(&u).len() + url);"#),
            ["address"]
        );
        assert!(
            reasons(r#"log::warn!("at {}", crate::panel::logged_page_path(page));"#).is_empty()
        );
    }
}
