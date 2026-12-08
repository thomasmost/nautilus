//! Whether a tab may be put to sleep: the pure half.
//!
//! The model asks through `TabHost::ask_sleep` for a live tab behind
//! another. What the engine already knows about the view is a
//! `SleepReading`, and `first_refusal` says whether that alone keeps the
//! tab awake. If not, `SCRIPT` is evaluated in the page and
//! `page_verdict` reads its answer; a page that has not answered after
//! `SLEEP_WAIT` is `NoAnswer`. The host and the delegate do the asking
//! (`host.rs`, `delegate.rs`); nothing here touches the engine.

use std::time::{Duration, Instant};

use osmena_core::{SleepRefusal, SleepVerdict};

/// The script evaluated in the page: `{ audio, edits, document, sign }`.
/// A page that objects to a `beforeunload` the script dispatches is
/// reported as an edit; `sign` names which sign made an edit
/// (`edit_sign`).
pub(crate) const SCRIPT: &str = include_str!("sleep_check.js");

/// How long the page has to answer.
pub(crate) const SLEEP_WAIT: Duration = Duration::from_secs(2);

/// What the engine knows about a view the moment it is asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SleepReading {
    /// The host has a tab's view under the id, with a browser, not
    /// closing. A side panel's view is not one.
    pub tab: bool,
    /// The developer tools are open on it.
    pub dev_tools: bool,
    /// An extension's debugger is attached.
    pub debugged: bool,
    /// A drag started on it is still held.
    pub dragging: bool,
    /// Requests for the microphone or the camera not yet answered.
    pub media_requests: usize,
    /// Its page has stopped answering and the user has not said what to do.
    pub unresponsive: bool,
    /// Popups it opened, by script or by a link with a target, that are
    /// still open. Each keeps it awake: the engine cannot tell whether a
    /// popup kept its `window.opener`, and if it did, that would die.
    pub popups: usize,
    /// It is itself such a popup, adopted as a tab, and the view that
    /// opened it is still open: asleep, it would come back without its
    /// `window.opener`, and the opener's handle on it would read closed.
    /// A popup whose opener is gone may sleep.
    pub opener_open: bool,
    /// Downloads it started that are still going.
    pub downloads: usize,
}

/// The reason, if any, that the engine keeps the tab awake without
/// asking its page. The first that applies, in this order:
/// 1. a view that is no tab, has no browser or is closing: `Busy`;
/// 2. its developer tools open: `DevTools`;
/// 3. an extension's debugger attached: `Debugger`;
/// 4. a drag held, a media request unanswered or a page that stopped
///    answering: `Busy`;
/// 5. a popup it opened still open, or its own opener still open:
///    `Popup`;
/// 6. a download it started still going: `Download`.
///
/// Taken when the question is asked, and again when the page's answer
/// would let it sleep (`DelegateState::settle_sleeps`), so what started
/// while the page was answering still keeps it awake.
pub(crate) fn first_refusal(view: &SleepReading) -> Option<SleepRefusal> {
    if !view.tab {
        return Some(SleepRefusal::Busy);
    }
    if view.dev_tools {
        return Some(SleepRefusal::DevTools);
    }
    if view.debugged {
        return Some(SleepRefusal::Debugger);
    }
    if view.dragging || view.media_requests > 0 || view.unresponsive {
        return Some(SleepRefusal::Busy);
    }
    if view.popups > 0 || view.opener_open {
        return Some(SleepRefusal::Popup);
    }
    if view.downloads > 0 {
        return Some(SleepRefusal::Download);
    }
    None
}

/// The verdict from the page's answer to `SCRIPT`: `result` is the
/// DevTools result of `Runtime.evaluate` as CEF hands it over. Anything
/// but three booleans (a failed call, a script that threw, a page that
/// replaced the DOM's classes) is no answer: the tab stays awake.
pub(crate) fn page_verdict(success: bool, result: &[u8]) -> SleepVerdict {
    let refused = SleepVerdict::Refused;
    if !success {
        return refused(SleepRefusal::NoAnswer);
    }
    let parsed: serde_json::Value = serde_json::from_slice(result).unwrap_or_default();
    if parsed.get("exceptionDetails").is_some() {
        return refused(SleepRefusal::NoAnswer);
    }
    let value = parsed.get("result").and_then(|r| r.get("value"));
    let flag = |name: &str| value.and_then(|v| v.get(name)).and_then(|f| f.as_bool());
    match (flag("document"), flag("audio"), flag("edits")) {
        (Some(true), _, _) => refused(SleepRefusal::NotAPage),
        (Some(false), Some(true), _) => refused(SleepRefusal::Audio),
        (Some(false), Some(false), Some(true)) => refused(SleepRefusal::FormEdits),
        (Some(false), Some(false), Some(false)) => SleepVerdict::May,
        _ => refused(SleepRefusal::NoAnswer),
    }
}

/// Which sign of unsaved edits the page script named, for the log: one of
/// the script's own words (`typing`, a field with the keyboard holding
/// text; `field`, a field changed; `unload`, the page objected to a
/// `beforeunload`), and never text of the page's: anything else is
/// `unknown`.
pub(crate) fn edit_sign(result: &[u8]) -> &'static str {
    let parsed: serde_json::Value = serde_json::from_slice(result).unwrap_or_default();
    let sign = parsed
        .get("result")
        .and_then(|r| r.get("value"))
        .and_then(|v| v.get("sign"))
        .and_then(|s| s.as_str());
    match sign {
        Some("typing") => "typing",
        Some("field") => "field",
        Some("unload") => "unload",
        _ => "unknown",
    }
}

/// Whether a question asked at `started` has waited long enough.
pub(crate) fn spent(started: Instant, now: Instant) -> bool {
    now.saturating_duration_since(started) >= SLEEP_WAIT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> SleepReading {
        SleepReading {
            tab: true,
            ..SleepReading::default()
        }
    }

    #[test]
    fn a_quiet_tab_is_refused_by_nothing_the_engine_knows() {
        assert_eq!(first_refusal(&quiet()), None);
    }

    #[test]
    fn a_view_that_is_no_tab_is_busy() {
        assert_eq!(
            first_refusal(&SleepReading::default()),
            Some(SleepRefusal::Busy)
        );
    }

    #[test]
    fn each_thing_the_engine_knows_keeps_the_tab_awake_for_its_own_reason() {
        let cases = [
            (
                SleepReading {
                    dev_tools: true,
                    ..quiet()
                },
                SleepRefusal::DevTools,
            ),
            (
                SleepReading {
                    debugged: true,
                    ..quiet()
                },
                SleepRefusal::Debugger,
            ),
            (
                SleepReading {
                    dragging: true,
                    ..quiet()
                },
                SleepRefusal::Busy,
            ),
            (
                SleepReading {
                    media_requests: 1,
                    ..quiet()
                },
                SleepRefusal::Busy,
            ),
            (
                SleepReading {
                    unresponsive: true,
                    ..quiet()
                },
                SleepRefusal::Busy,
            ),
            (
                SleepReading {
                    popups: 1,
                    ..quiet()
                },
                SleepRefusal::Popup,
            ),
            (
                SleepReading {
                    opener_open: true,
                    ..quiet()
                },
                SleepRefusal::Popup,
            ),
            (
                SleepReading {
                    downloads: 2,
                    ..quiet()
                },
                SleepRefusal::Download,
            ),
        ];
        for (reading, why) in cases {
            assert_eq!(first_refusal(&reading), Some(why), "{reading:?}");
        }
    }

    #[test]
    fn open_developer_tools_are_the_reason_given_before_any_other() {
        let everything = SleepReading {
            tab: true,
            dev_tools: true,
            debugged: true,
            dragging: true,
            media_requests: 1,
            unresponsive: true,
            popups: 1,
            opener_open: true,
            downloads: 1,
        };
        assert_eq!(first_refusal(&everything), Some(SleepRefusal::DevTools));
    }

    /// A sign-in popup adopted as a tab and left behind its opener: asleep,
    /// it would reload without `window.opener` and the opener's handle on it
    /// would read closed. Once the opener is gone, nothing holds it.
    #[test]
    fn a_popup_whose_opener_is_still_open_stays_awake() {
        let popup = SleepReading {
            opener_open: true,
            ..quiet()
        };
        assert_eq!(first_refusal(&popup), Some(SleepRefusal::Popup));
        let orphan = SleepReading {
            opener_open: false,
            ..quiet()
        };
        assert_eq!(first_refusal(&orphan), None);
    }

    #[test]
    fn an_open_opener_comes_after_each_busy_cause_and_before_a_download() {
        let popup = SleepReading {
            opener_open: true,
            ..quiet()
        };
        let busy = [
            SleepReading {
                dragging: true,
                ..popup.clone()
            },
            SleepReading {
                media_requests: 1,
                ..popup.clone()
            },
            SleepReading {
                unresponsive: true,
                ..popup.clone()
            },
        ];
        for reading in busy {
            assert_eq!(
                first_refusal(&reading),
                Some(SleepRefusal::Busy),
                "{reading:?}"
            );
        }
        let downloading = SleepReading {
            downloads: 1,
            ..popup
        };
        assert_eq!(first_refusal(&downloading), Some(SleepRefusal::Popup));
    }

    #[test]
    fn a_debugger_is_the_reason_given_before_each_busy_cause() {
        let debugged = SleepReading {
            debugged: true,
            ..quiet()
        };
        let causes = [
            SleepReading {
                dragging: true,
                ..debugged.clone()
            },
            SleepReading {
                media_requests: 1,
                ..debugged.clone()
            },
            SleepReading {
                unresponsive: true,
                ..debugged.clone()
            },
        ];
        for reading in causes {
            assert_eq!(
                first_refusal(&reading),
                Some(SleepRefusal::Debugger),
                "{reading:?}"
            );
        }
    }

    #[test]
    fn a_popup_is_the_reason_given_before_a_download() {
        let both = SleepReading {
            popups: 1,
            downloads: 1,
            ..quiet()
        };
        assert_eq!(first_refusal(&both), Some(SleepRefusal::Popup));
    }

    #[test]
    fn a_reading_that_is_no_tab_is_busy_before_developer_tools() {
        let no_tab = SleepReading {
            tab: false,
            dev_tools: true,
            ..SleepReading::default()
        };
        assert_eq!(first_refusal(&no_tab), Some(SleepRefusal::Busy));
    }

    fn answer(value: &str) -> Vec<u8> {
        format!(r#"{{"result":{{"type":"object","value":{value}}}}}"#).into_bytes()
    }

    const QUIET: &str = r#"{"audio":false,"edits":false,"document":false}"#;

    #[test]
    fn a_page_with_nothing_to_lose_may_sleep() {
        assert_eq!(page_verdict(true, &answer(QUIET)), SleepVerdict::May);
    }

    #[test]
    fn sound_and_edits_keep_the_tab_awake_and_sound_is_named_first() {
        let refused = |value: &str| page_verdict(true, &answer(value));
        assert_eq!(
            refused(r#"{"audio":true,"edits":false,"document":false}"#),
            SleepVerdict::Refused(SleepRefusal::Audio)
        );
        assert_eq!(
            refused(r#"{"audio":false,"edits":true,"document":false}"#),
            SleepVerdict::Refused(SleepRefusal::FormEdits)
        );
        assert_eq!(
            refused(r#"{"audio":true,"edits":true,"document":false}"#),
            SleepVerdict::Refused(SleepRefusal::Audio)
        );
    }

    #[test]
    fn a_document_in_the_viewer_is_not_a_page_whatever_else_is_said() {
        assert_eq!(
            page_verdict(
                true,
                &answer(r#"{"audio":false,"edits":false,"document":true}"#)
            ),
            SleepVerdict::Refused(SleepRefusal::NotAPage)
        );
        assert_eq!(
            page_verdict(
                true,
                &answer(r#"{"audio":true,"edits":true,"document":true}"#)
            ),
            SleepVerdict::Refused(SleepRefusal::NotAPage)
        );
    }

    #[test]
    fn anything_but_three_booleans_is_no_answer() {
        let none = SleepVerdict::Refused(SleepRefusal::NoAnswer);
        assert_eq!(page_verdict(false, &answer(QUIET)), none);
        assert_eq!(page_verdict(true, b"not json"), none);
        assert_eq!(page_verdict(true, b""), none);
        assert_eq!(
            page_verdict(true, &answer(r#"{"audio":false,"edits":false}"#)),
            none
        );
        assert_eq!(
            page_verdict(true, &answer(r#"{"audio":false,"document":false}"#)),
            none
        );
        assert_eq!(
            page_verdict(
                true,
                &answer(r#"{"audio":"no","edits":false,"document":false}"#)
            ),
            none
        );
        let threw = br#"{"result":{"type":"object"},"exceptionDetails":{"text":"Uncaught"}}"#;
        assert_eq!(page_verdict(true, threw), none);
    }

    #[test]
    fn a_page_that_does_not_say_whether_it_is_a_document_gives_no_answer() {
        let none = SleepVerdict::Refused(SleepRefusal::NoAnswer);
        assert_eq!(
            page_verdict(true, &answer(r#"{"audio":true,"edits":false}"#)),
            none
        );
        assert_eq!(
            page_verdict(true, &answer(r#"{"edits":true,"document":false}"#)),
            none,
            "without audio, the answer is not three booleans"
        );
    }

    #[test]
    fn a_result_with_three_false_flags_and_exception_details_is_no_answer() {
        let threw_after_answering = br#"{"result":{"type":"object","value":{"audio":false,"edits":false,"document":false}},"exceptionDetails":{"text":"Uncaught"}}"#;
        assert_eq!(
            page_verdict(true, threw_after_answering),
            SleepVerdict::Refused(SleepRefusal::NoAnswer)
        );
    }

    #[test]
    fn the_sign_of_an_edit_is_one_of_the_scripts_words_and_never_the_pages() {
        let signed = |sign: &str| {
            answer(&format!(
                r#"{{"audio":false,"edits":true,"document":false,"sign":{sign}}}"#
            ))
        };
        assert_eq!(edit_sign(&signed(r#""typing""#)), "typing");
        assert_eq!(edit_sign(&signed(r#""field""#)), "field");
        assert_eq!(edit_sign(&signed(r#""unload""#)), "unload");
        assert_eq!(edit_sign(&signed(r#""a page's own text""#)), "unknown");
        assert_eq!(edit_sign(&signed("7")), "unknown");
        assert_eq!(
            edit_sign(&answer(r#"{"audio":false,"edits":true,"document":false}"#)),
            "unknown"
        );
        assert_eq!(edit_sign(b"not json"), "unknown");
        // The sign changes no verdict: the three booleans decide.
        assert_eq!(
            page_verdict(true, &signed(r#""unload""#)),
            SleepVerdict::Refused(SleepRefusal::FormEdits)
        );
    }

    #[test]
    fn a_question_is_spent_after_the_wait() {
        let asked = Instant::now();
        assert!(!spent(asked, asked + SLEEP_WAIT - Duration::from_millis(1)));
        assert!(spent(asked, asked + SLEEP_WAIT));
    }
}
