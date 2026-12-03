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
/// name): page text reaches stderr under a filter that names this target
/// (`RUST_LOG=web_page_text=info`), and never the run log at debug level.
/// The recorder also keeps every warning and error whatever its target, so
/// page text is never logged at those levels: see [`page_text_level`].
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
