//! Chromium glue. This is the only crate in the workspace that imports the
//! `cef` crate (the Chromium Embedded Framework). It implements the
//! `osmena_engine` traits; everything that crosses into the shell is
//! expressed in osmena's types: core ids, `EngineEvent`s, `EngineInput`,
//! and frames of pixels. CEF's browsers, handlers, and ids never leave
//! this crate.
//!
//! - [`run_subprocess`] must be the first thing `main` does: Chromium runs
//!   its renderer, GPU, and utility processes by starting the executable
//!   again, and those runs never return to the browser's `main`.
//! - [`Engine`] initialises CEF once per process and owns the event queue.
//! - [`TabHost`] owns the tabs of one window. Each tab is a windowless
//!   (off-screen) browser that paints into a [`Frame`] the shell uploads
//!   as a texture under the toolbar (`PagePaint::Frame`).

mod commands;
// The CRX parser serves the store installs on Windows and macOS; it is
// kept (and tested) everywhere, so its lints are quiet elsewhere.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod crx;
// The extension bridge, on the platforms that run extensions. This is
// its one gate: the rest of the crate reaches it through
// `ExtensionManager`, whose stub stands in elsewhere (`extensions.rs`),
// and through the two places CEF hands it a process message or a new
// script context (`delegate.rs`, `store.rs`).
#[cfg(any(windows, target_os = "macos"))]
mod bridge;
mod delegate;
mod devtools;
mod engine;
mod extensions;
mod facts;
mod frame;
mod guard;
mod host;
mod input;
mod keycodes;
#[cfg(target_os = "macos")]
mod mac_app;
mod panel;
mod popup;
mod popup_pause;
mod store;
// A scripted run's control: only in a build made for one.
#[cfg(feature = "test-hooks")]
mod test_control;

pub use crate::engine::{Engine, INFO, Runtime, run_helper, run_subprocess};
pub use crate::extensions::web_store_item_id;
pub use crate::frame::Frame;
pub use crate::host::TabHost;

/// The log target of the text a page or an extension wrote or evaluated:
/// its console messages, the extension manager page's, a bridge page's,
/// and a test control's script answers. The browser's run log is written by
/// osmena's recorder (`osmena-shell/src/diagnostics/logger.rs`), which keeps
/// a record of the engine's own target at debug level, and page text is
/// not for a file kept for five runs. So this target begins with none of the
/// prefixes the recorder takes (`osmena_`, this crate's name, the binary's
/// name), so the recorder keeps none of its lines at info or debug. On stderr
/// its info lines show under the binary's default filter (`info`, in
/// `main.rs`); `RUST_LOG=warn` hides them, and `RUST_LOG=web_page_text=debug`
/// adds the debug ones. The recorder also keeps every warning and error
/// whatever its target, so page text is never logged at those levels: see
/// [`page_text_level`].
pub(crate) const PAGE_TEXT_TARGET: &str = "web_page_text";

/// What a page's console call said its message was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageSaid {
    /// `console.error`, and Chromium's fatal level.
    Error,
    /// `console.warn`.
    Warning,
    /// `console.log` and `console.info`.
    Info,
    /// `console.debug`.
    Verbose,
}

/// The level a page's console message is logged at, and the words put
/// before it. A page's warning or error is not the browser's: it is logged
/// at info with the page's own level as a word, because osmena's recorder
/// writes every warning and error to the run log whatever its target, and
/// page text is not for that file.
pub(crate) fn page_text_level(said: PageSaid) -> (log::Level, &'static str) {
    match said {
        PageSaid::Error => (log::Level::Info, "error: "),
        PageSaid::Warning => (log::Level::Info, "warning: "),
        PageSaid::Info => (log::Level::Info, ""),
        PageSaid::Verbose => (log::Level::Debug, ""),
    }
}

/// The text a recorded log line prints in place of a text that may be an
/// address with an address that is no more than what
/// `osmena_core::diagnostics::page_address` keeps: no credentials, no query,
/// no fragment, and a `data:` or `javascript:` address by its scheme alone.
/// Text that does not parse as an address gives [`NOT_AN_ADDRESS`], never
/// the text. Every recorded log line that prints an address, an origin or a
/// URL-typed value goes through this function or [`logged_url`]; the source
/// rule in `log_rule.rs` holds the call sites. Its result is for a log line
/// only: nothing the engine decides reads it.
pub(crate) fn logged_address(text: &str) -> String {
    match url::Url::parse(text) {
        Ok(url) => logged_url(&url),
        Err(_) => NOT_AN_ADDRESS.to_string(),
    }
}

/// [`logged_address`] for a `Url` that is already parsed. A location keeps its
/// address as `page_address` reduces it. A wrapped address (`blob:`,
/// `view-source:`) keeps the address it wraps, reduced the same way. Any other
/// scheme keeps its scheme alone: the rest of its text is what a page composed
/// (a `mailto:` recipient, a `tel:` number), which `page_address` would keep.
pub(crate) fn logged_url(url: &url::Url) -> String {
    match url.scheme() {
        "http" | "https" | "ws" | "wss" | "ftp" | "file" | "about" | "chrome-extension" => {
            osmena_core::diagnostics::page_address(url)
        }
        scheme @ ("blob" | "view-source") => match url::Url::parse(url.path()) {
            Ok(inner) => format!("{scheme}:{}", logged_url(&inner)),
            Err(_) => format!("{scheme}:"),
        },
        scheme => format!("{scheme}:"),
    }
}

/// What [`logged_address`] prints for text that is not an address.
pub(crate) const NOT_AN_ADDRESS: &str = "(not an address)";

/// A MIME type as a recorded log line prints it: the text itself when it is
/// a plain `type/subtype` token (ASCII letters, digits and `!#$&^_.+-`, at
/// most 127 bytes), else [`UNKNOWN_TYPE`]. A server writes the type, so
/// parameters such as `; charset=…` are not printed.
pub(crate) fn mime_token(mime: &str) -> &str {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&byte);
    let token = mime.len() <= 127
        && mime.split_once('/').is_some_and(|(kind, subtype)| {
            !kind.is_empty()
                && !subtype.is_empty()
                && kind.bytes().chain(subtype.bytes()).all(plain)
        });
    if token { mime } else { UNKNOWN_TYPE }
}

/// What [`mime_token`] prints for a MIME type that is not a plain token.
pub(crate) const UNKNOWN_TYPE: &str = "(unknown type)";

#[cfg(test)]
mod logged_address_tests {
    use super::{NOT_AN_ADDRESS, UNKNOWN_TYPE, logged_address, mime_token};

    #[test]
    fn a_plain_mime_type_is_printed_and_anything_else_is_not() {
        assert_eq!(mime_token("text/csv"), "text/csv");
        assert_eq!(
            mime_token("application/vnd.ms-excel"),
            "application/vnd.ms-excel"
        );
        assert_eq!(mime_token("text/html; charset=utf-8"), UNKNOWN_TYPE);
        assert_eq!(mime_token("text/x-secret?token=1"), UNKNOWN_TYPE);
        assert_eq!(mime_token("a\nb/c"), UNKNOWN_TYPE);
        assert_eq!(mime_token("text/"), UNKNOWN_TYPE);
        assert_eq!(mime_token("/csv"), UNKNOWN_TYPE);
        assert_eq!(mime_token(""), UNKNOWN_TYPE);
        let long = format!("text/{}", "a".repeat(124));
        assert_eq!(mime_token(&long), UNKNOWN_TYPE);
    }

    #[test]
    fn a_web_address_keeps_no_credentials_query_or_fragment() {
        assert_eq!(
            logged_address("https://user:pw@example.com/a/b?token=1#frag"),
            "https://example.com/a/b"
        );
    }

    #[test]
    fn a_data_address_keeps_its_scheme_alone() {
        assert_eq!(logged_address("data:text/csv,a,b,c"), "data:");
    }

    #[test]
    fn a_javascript_address_keeps_its_scheme_alone() {
        assert_eq!(logged_address("javascript:alert(1)"), "javascript:");
    }

    #[test]
    fn a_blob_address_keeps_the_wrapped_address_without_its_uuid_query_or_fragment() {
        assert_eq!(
            logged_address("blob:https://example.com/uuid"),
            "blob:https://example.com/uuid"
        );
        assert_eq!(
            logged_address("blob:https://user:pw@example.com/0f3c?x#y"),
            "blob:https://example.com/0f3c"
        );
    }

    #[test]
    fn a_view_source_address_keeps_the_wrapped_address_without_its_query() {
        assert_eq!(
            logged_address("view-source:https://example.com/?q=1"),
            "view-source:https://example.com/"
        );
    }

    #[test]
    fn a_file_address_keeps_its_path() {
        assert_eq!(
            logged_address("file:///Users/x/secret.html"),
            "file:///Users/x/secret.html"
        );
    }

    #[test]
    fn an_extension_address_keeps_its_id_and_page_without_its_query() {
        assert_eq!(
            logged_address("chrome-extension://abcdefghijklmnopabcdefghijklmnop/page.html?x=1"),
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/page.html"
        );
    }

    #[test]
    fn about_blank_is_kept() {
        assert_eq!(logged_address("about:blank"), "about:blank");
    }

    #[test]
    fn a_mail_address_keeps_its_scheme_alone_so_no_recipient_is_logged() {
        assert_eq!(
            logged_address("mailto:someone@example.com?subject=secret"),
            "mailto:"
        );
        assert_eq!(logged_address("tel:+15551234567"), "tel:");
        assert_eq!(logged_address("myapp://open/secret-token?x=1"), "myapp:");
        assert_eq!(
            logged_address("blob:mailto:someone@example.com"),
            "blob:mailto:"
        );
    }

    #[test]
    fn empty_text_and_text_that_is_no_address_give_the_fixed_words() {
        assert_eq!(logged_address(""), NOT_AN_ADDRESS);
        let text = logged_address("not an address at all with a secret");
        assert_eq!(text, NOT_AN_ADDRESS);
        assert!(!text.contains("secret"));
    }
}

#[cfg(test)]
mod log_rule;

#[cfg(test)]
mod page_text_target_tests {
    use super::PAGE_TEXT_TARGET;
    use log::Level;

    /// The prefixes the recorder takes at debug level, copied from osmena's
    /// rule: `records` in `osmena-shell/src/diagnostics/logger.rs` takes
    /// `osmena_`, and `record_targets` (`osmena-shell/src/lib.rs`) passes the
    /// engine's crate (`crate_of` of its type's path) and the binary's name
    /// with `-` as `_`.
    const RECORDED_PREFIXES: [&str; 3] = ["osmena_", "nautilus_engine", "nautilus"];

    #[test]
    fn this_crate_is_named_as_the_recorder_prefixes_expect() {
        assert_eq!(module_path!().split("::").next(), Some("nautilus_engine"));
    }

    #[test]
    fn page_text_is_not_taken_by_the_recorder_at_info_or_debug() {
        for level in [Level::Info, Level::Debug] {
            let recorded = RECORDED_PREFIXES
                .iter()
                .any(|prefix| PAGE_TEXT_TARGET.starts_with(prefix));
            assert!(
                !recorded,
                "{PAGE_TEXT_TARGET} is taken by the run log at {level}"
            );
        }
    }

    /// The recorder takes a record at warn or error from any target, so no
    /// page message may be logged there, whatever the page called it.
    #[test]
    fn no_page_message_is_logged_at_a_level_the_recorder_takes_from_any_target() {
        use super::{PageSaid, page_text_level};
        for said in [
            PageSaid::Error,
            PageSaid::Warning,
            PageSaid::Info,
            PageSaid::Verbose,
        ] {
            let (level, _) = page_text_level(said);
            assert!(
                level > Level::Warn,
                "a page's {said:?} message is logged at {level}, which the run log keeps"
            );
        }
        // The page's own level is still said, in words.
        assert_eq!(page_text_level(PageSaid::Error).1, "error: ");
        assert_eq!(page_text_level(PageSaid::Warning).1, "warning: ");
        assert_eq!(page_text_level(PageSaid::Info), (Level::Info, ""));
        assert_eq!(page_text_level(PageSaid::Verbose), (Level::Debug, ""));
    }

    #[test]
    fn the_page_text_target_is_a_target_of_its_own() {
        assert!(!PAGE_TEXT_TARGET.is_empty());
        assert_ne!(PAGE_TEXT_TARGET, module_path!());
    }
}
