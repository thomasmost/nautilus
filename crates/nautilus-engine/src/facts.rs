//! What the engine says of itself and of a view when the shell takes a
//! snapshot (`TabHost::diagnose`, `Engine::diagnose`): plain readings
//! turned into osmena's facts. A fact with a concern is something that
//! can keep input from a page and has outlived what justified it.

use std::time::Duration;

use osmena_core::diagnostics::Fact;

/// A drag the page started is carried out with the primary button held;
/// one that stands this long with no button down was never ended, and
/// Blink suppresses every input event until it is.
pub(crate) const DRAG_STALE: Duration = Duration::from_secs(5);
/// The shell says where dragged files are every tick of its file drag;
/// silence this long means the drag ended and the view was not told.
pub(crate) const FILES_QUIET: Duration = Duration::from_secs(2);
/// A context menu's point is kept until the shell says the menu closed.
pub(crate) const MENU_STALE: Duration = Duration::from_secs(60);
/// The pump ticks 30 times a second; this long without a spin, nothing
/// of Chromium's runs.
pub(crate) const PUMP_QUIET: Duration = Duration::from_secs(2);

/// What the host and the view hold for one view, read at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ViewReading {
    /// The host has an entry for the view.
    pub known: bool,
    /// The entry's browser still has a host object.
    pub has_host: bool,
    pub panel: bool,
    /// The window shows this view (a tab in front; an open panel).
    pub shown: bool,
    pub dip_size: (i32, i32),
    pub scale: f32,
    pub focused: bool,
    pub hidden: bool,
    pub debugged: bool,
    pub paused: bool,
    /// Some view's popup widget is open (`popup_pause` has an owner).
    pub popup_open: bool,
    pub closing: bool,
    /// How long the page's own drag has been going.
    pub drag_for: Option<Duration>,
    pub files_over: bool,
    /// How long ago the shell last said where the hovering files are.
    pub files_quiet_for: Option<Duration>,
    /// How long the context menu's point has been kept.
    pub menu_for: Option<Duration>,
    pub media_requests: usize,
    /// The buttons the window's host believes down (per host, not per view).
    pub buttons_down: Vec<&'static str>,
    /// How long since Chromium said the renderer does not answer.
    pub unresponsive_for: Option<Duration>,
    /// Chromium's own word now (`is_render_process_unresponsive`).
    pub unresponsive_now: bool,
    /// What could not be read now because a borrow of it was taken
    /// elsewhere: named in one fact rather than guessed.
    pub unreadable: Vec<&'static str>,
}

/// What the engine holds as a whole, read at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EngineReading {
    pub live_browsers: usize,
    /// The process-wide flag, read outside any spin.
    pub spinning: bool,
    pub since_spin: Option<Duration>,
    pub pump_pending: bool,
    pub paused_views: usize,
    pub popup_owner: Option<i32>,
    pub contained_panics: u64,
    /// What could not be read now, as for [`ViewReading::unreadable`].
    pub unreadable: Vec<&'static str>,
}

/// The fact that names what could not be read, when anything could not.
fn unreadable_fact(names: &[&'static str]) -> Option<Fact> {
    (!names.is_empty()).then(|| plain("not read now", names.join(", ")))
}

fn fact(label: &str, value: impl Into<String>, concern: Option<String>) -> Fact {
    Fact {
        label: label.to_string(),
        value: value.into(),
        concern,
    }
}

fn plain(label: &str, value: impl Into<String>) -> Fact {
    fact(label, value, None)
}

fn seconds(length: Duration) -> String {
    format!("{:.1} s", length.as_secs_f32())
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// The facts of one view, in a fixed order.
pub(crate) fn view_facts(view: &ViewReading) -> Vec<Fact> {
    if !view.known {
        return vec![fact(
            "engine view",
            "none",
            Some("the engine has no view under this id: input sent to it goes nowhere".to_string()),
        )];
    }
    let mut facts = vec![
        plain("engine view", if view.panel { "side panel" } else { "tab" }),
        fact(
            "browser host",
            yes_no(view.has_host),
            (!view.has_host).then(|| "the view's browser has no host: it is closing or gone".to_string()),
        ),
        plain(
            "size",
            format!("{}x{} at {}", view.dip_size.0, view.dip_size.1, view.scale),
        ),
        plain("focused", yes_no(view.focused)),
        fact(
            "hidden",
            yes_no(view.hidden),
            (view.shown && view.hidden).then(|| {
                "the window shows this view and its renderer was told it is hidden: it paints nothing and takes no input"
                    .to_string()
            }),
        ),
        fact(
            "paused for a popup widget",
            yes_no(view.paused),
            (view.paused && !view.popup_open).then(|| {
                "paused for another view's popup widget, and no popup widget is open: nothing will resume it"
                    .to_string()
            }),
        ),
    ];
    if view.debugged {
        facts.push(plain("debugged by an extension", "yes"));
    }
    if view.closing {
        facts.push(plain("closing", "yes"));
    }
    if let Some(length) = view.drag_for {
        let no_button = view.buttons_down.is_empty();
        facts.push(fact(
            "drag session",
            format!("for {}", seconds(length)),
            (no_button && length >= DRAG_STALE).then(|| {
                "a drag of the page's with no button held: the page gets no input until the drag is ended"
                    .to_string()
            }),
        ));
    }
    if view.files_over {
        let quiet = view.files_quiet_for;
        facts.push(fact(
            "files hovering",
            match quiet {
                Some(length) => format!("last told {} ago", seconds(length)),
                None => "yes".to_string(),
            },
            quiet.filter(|length| *length >= FILES_QUIET).map(|_| {
                "files are over the view and the shell has stopped saying where: the drag ended and the view was not told"
                    .to_string()
            }),
        ));
    }
    if let Some(length) = view.menu_for {
        facts.push(fact(
            "menu point",
            format!("for {}", seconds(length)),
            (length >= MENU_STALE).then(|| {
                "a context menu's point kept this long: the shell never said the menu closed"
                    .to_string()
            }),
        ));
    }
    if view.media_requests > 0 {
        facts.push(plain(
            "media requests waiting",
            view.media_requests.to_string(),
        ));
    }
    facts.push(plain(
        "buttons the host believes down",
        if view.buttons_down.is_empty() {
            "none".to_string()
        } else {
            view.buttons_down.join(", ")
        },
    ));
    let unresponsive = view.unresponsive_now || view.unresponsive_for.is_some();
    facts.push(fact(
        "renderer answers",
        match (unresponsive, view.unresponsive_for) {
            (false, _) => "yes".to_string(),
            (true, Some(length)) => format!("no, for {}", seconds(length)),
            (true, None) => "no".to_string(),
        },
        unresponsive
            .then(|| "the page's renderer does not answer: the page takes no input".to_string()),
    ));
    facts.extend(unreadable_fact(&view.unreadable));
    facts
}

/// The facts of the engine as a whole.
pub(crate) fn engine_facts(engine: &EngineReading) -> Vec<Fact> {
    let mut facts = vec![
        plain("live browsers", engine.live_browsers.to_string()),
        fact(
            "spinning",
            yes_no(engine.spinning),
            engine.spinning.then(|| {
                "the spinning flag is set outside a spin: no profile's message pump will run".to_string()
            }),
        ),
        fact(
            "last spin",
            match engine.since_spin {
                Some(length) => format!("{} ago", seconds(length)),
                None => "never".to_string(),
            },
            engine
                .since_spin
                .filter(|length| *length >= PUMP_QUIET)
                .map(|_| "the message pump has not run: nothing of Chromium's is being done".to_string()),
        ),
        plain("pump wake scheduled", yes_no(engine.pump_pending)),
        fact(
            "views paused for a popup widget",
            match engine.popup_owner {
                Some(owner) => format!("{} (for browser {owner})", engine.paused_views),
                None => engine.paused_views.to_string(),
            },
            (engine.paused_views > 0 && engine.popup_owner.is_none()).then(|| {
                "views are paused and no popup widget owns the pause: they stay hidden".to_string()
            }),
        ),
        fact(
            "handler panics contained",
            engine.contained_panics.to_string(),
            (engine.contained_panics > 0).then(|| {
                "a CEF handler panicked this run and was contained: a view's state may be stale until it reloads"
                    .to_string()
            }),
        ),
    ];
    facts.extend(unreadable_fact(&engine.unreadable));
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> ViewReading {
        ViewReading {
            known: true,
            has_host: true,
            shown: true,
            dip_size: (1200, 800),
            scale: 2.0,
            focused: true,
            ..ViewReading::default()
        }
    }

    fn concerns(facts: &[Fact]) -> Vec<&str> {
        facts
            .iter()
            .filter(|fact| fact.concern.is_some())
            .map(|fact| fact.label.as_str())
            .collect()
    }

    fn value<'a>(facts: &'a [Fact], label: &str) -> &'a str {
        &facts
            .iter()
            .find(|fact| fact.label == label)
            .unwrap_or_else(|| panic!("no fact {label:?}"))
            .value
    }

    #[test]
    fn a_healthy_view_has_its_facts_and_no_concern() {
        let facts = view_facts(&healthy());
        let labels: Vec<&str> = facts.iter().map(|fact| fact.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "engine view",
                "browser host",
                "size",
                "focused",
                "hidden",
                "paused for a popup widget",
                "buttons the host believes down",
                "renderer answers",
            ]
        );
        assert_eq!(value(&facts, "size"), "1200x800 at 2");
        assert_eq!(value(&facts, "buttons the host believes down"), "none");
        assert!(concerns(&facts).is_empty());
    }

    #[test]
    fn a_view_the_engine_does_not_have_is_one_fact_with_a_concern() {
        let facts = view_facts(&ViewReading::default());
        assert_eq!(facts.len(), 1);
        assert_eq!(concerns(&facts), ["engine view"]);
    }

    #[test]
    fn a_drag_is_a_concern_only_when_old_with_no_button_down() {
        let dragging = |secs, buttons: Vec<&'static str>| ViewReading {
            drag_for: Some(Duration::from_secs(secs)),
            buttons_down: buttons,
            ..healthy()
        };
        assert!(
            concerns(&view_facts(&dragging(1, vec![]))).is_empty(),
            "just released"
        );
        assert!(
            concerns(&view_facts(&dragging(30, vec!["left"]))).is_empty(),
            "a long real drag"
        );
        let stuck = view_facts(&dragging(30, vec![]));
        assert_eq!(concerns(&stuck), ["drag session"]);
        assert_eq!(value(&stuck, "drag session"), "for 30.0 s");
    }

    #[test]
    fn hovering_files_are_a_concern_once_the_shell_goes_quiet() {
        let hovering = |quiet_ms| ViewReading {
            files_over: true,
            files_quiet_for: Some(Duration::from_millis(quiet_ms)),
            ..healthy()
        };
        assert!(concerns(&view_facts(&hovering(100))).is_empty());
        assert_eq!(concerns(&view_facts(&hovering(5000))), ["files hovering"]);
    }

    #[test]
    fn a_menu_point_is_a_concern_after_a_minute() {
        let menu = |secs| ViewReading {
            menu_for: Some(Duration::from_secs(secs)),
            ..healthy()
        };
        assert!(concerns(&view_facts(&menu(20))).is_empty());
        assert_eq!(concerns(&view_facts(&menu(61))), ["menu point"]);
    }

    #[test]
    fn a_pause_needs_an_open_popup_widget() {
        let paused = |popup_open| ViewReading {
            paused: true,
            popup_open,
            shown: false,
            ..healthy()
        };
        assert!(concerns(&view_facts(&paused(true))).is_empty());
        assert_eq!(
            concerns(&view_facts(&paused(false))),
            ["paused for a popup widget"]
        );
    }

    #[test]
    fn a_shown_view_told_it_is_hidden_is_a_concern_and_a_tab_behind_another_is_not() {
        let hidden = |shown| ViewReading {
            hidden: true,
            shown,
            ..healthy()
        };
        assert_eq!(concerns(&view_facts(&hidden(true))), ["hidden"]);
        assert!(concerns(&view_facts(&hidden(false))).is_empty());
    }

    #[test]
    fn a_renderer_that_does_not_answer_says_for_how_long() {
        let facts = view_facts(&ViewReading {
            unresponsive_for: Some(Duration::from_secs(17)),
            ..healthy()
        });
        assert_eq!(value(&facts, "renderer answers"), "no, for 17.0 s");
        assert_eq!(concerns(&facts), ["renderer answers"]);
        let now_only = view_facts(&ViewReading {
            unresponsive_now: true,
            ..healthy()
        });
        assert_eq!(value(&now_only, "renderer answers"), "no");
    }

    #[test]
    fn a_thing_that_could_not_be_read_is_named_not_guessed() {
        let facts = view_facts(&ViewReading {
            unreadable: vec!["drag session", "menu point"],
            ..healthy()
        });
        assert!(facts.iter().all(|fact| fact.label != "drag session"));
        assert_eq!(value(&facts, "not read now"), "drag session, menu point");
        assert!(concerns(&facts).is_empty());
        let engine = engine_facts(&EngineReading {
            unreadable: vec!["popup pause"],
            ..EngineReading::default()
        });
        assert_eq!(value(&engine, "not read now"), "popup pause");
        assert!(concerns(&engine).is_empty());
    }

    #[test]
    fn media_requests_and_a_debugger_are_said_without_concern() {
        let facts = view_facts(&ViewReading {
            media_requests: 2,
            debugged: true,
            ..healthy()
        });
        assert_eq!(value(&facts, "media requests waiting"), "2");
        assert_eq!(value(&facts, "debugged by an extension"), "yes");
        assert!(concerns(&facts).is_empty());
    }

    #[test]
    fn the_engines_facts_flag_a_stuck_pump_a_set_flag_and_orphaned_pauses() {
        let fine = EngineReading {
            live_browsers: 3,
            since_spin: Some(Duration::from_millis(20)),
            pump_pending: true,
            paused_views: 2,
            popup_owner: Some(7),
            ..EngineReading::default()
        };
        let facts = engine_facts(&fine);
        assert!(concerns(&facts).is_empty());
        assert_eq!(
            value(&facts, "views paused for a popup widget"),
            "2 (for browser 7)"
        );
        let wrong = EngineReading {
            spinning: true,
            since_spin: Some(Duration::from_secs(9)),
            paused_views: 2,
            popup_owner: None,
            contained_panics: 1,
            ..fine
        };
        assert_eq!(
            concerns(&engine_facts(&wrong)),
            [
                "spinning",
                "last spin",
                "views paused for a popup widget",
                "handler panics contained",
            ]
        );
    }
}
