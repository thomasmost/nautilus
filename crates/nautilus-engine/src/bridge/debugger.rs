//! Which extension is debugging which tab, and so which tabs must keep
//! painting. The bridge reports each `chrome.debugger` attach and detach
//! its worker makes (`js/bridge.js`); the engine keeps the set here and
//! un-hides a debugged tab, hiding it again when its last debugger goes.
//!
//! The commands and events of `chrome.debugger` extend this module, and build
//! on this set rather than keeping a second one beside it. Pure: no CEF
//! types, so the tests run anywhere.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use osmena_core::TabId;

/// What a change to the set did to one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    /// The tab had no debugger and now has one: it must be shown.
    Debugged,
    /// The tab's last debugger went: it may be hidden again.
    Undebugged,
    /// The tab's state did not change.
    Unchanged,
}

/// How long a page's attach is kept from every hello, whatever the hello
/// says. A page's report comes over the page lane, ahead of the worker's
/// hellos, so a sessions hello's probe can have started before an attach the
/// engine has already applied, and more than one such hello can be on its
/// way. A hello is posted within `HELLO_TIMEOUT_MS` of its probe's start
/// (`js/bridge.js`, 2 s) and the relay hands it on at once; the rest of the
/// 10 s is margin. Both times are the engine's clock, where it applies the
/// attach and where it reads the hello, so a stall of the engine between the
/// two (or a worker that is stopped after its probes answered) counts against
/// the margin. A debugger that did go in that time is kept until the next
/// fresh hello, or until its extension's relay closes: uncertainty never
/// forgets.
pub(crate) const ATTACH_SETTLE: Duration = Duration::from_secs(10);

/// Who reported an attach, which decides what keeps it from a hello.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The worker, over its relay. Its report waits for its sessions hello
    /// (`sessionsPosted`, `js/bridge.js`), so it is in order with its
    /// hellos: the attach is kept from the next fresh sessions hello only,
    /// and a new worker instance's probes are all later than it.
    Worker,
    /// A page, over the page lane, read by the engine at this time. It is
    /// in no order with the worker's hellos (`ATTACH_SETTLE`).
    Page(Instant),
}

/// What keeps one attach from a hello (`By`).
#[derive(Clone, Copy, Debug, Default)]
struct Kept {
    /// A worker's attach, until its window ends (`end_hello_window`).
    until_hello: bool,
    /// A page's attach, when it was read.
    page_at: Option<Instant>,
}

/// The extensions debugging each tab, by extension id.
#[derive(Default, Debug)]
pub(crate) struct Debuggers {
    by_tab: BTreeMap<TabId, BTreeSet<String>>,
    /// What keeps each attach of each extension from a hello that names its
    /// tab not attached (`unsettled`, `policy::tabs_to_forget`). A detach
    /// takes the tab out again.
    kept: BTreeMap<String, BTreeMap<TabId, Kept>>,
}

impl Debuggers {
    /// `extension` attached a debugger to `tab`, as `by` reported.
    pub(crate) fn attach(&mut self, extension: &str, tab: TabId, by: By) -> Change {
        let kept = self
            .kept
            .entry(extension.to_string())
            .or_default()
            .entry(tab)
            .or_default();
        match by {
            By::Worker => kept.until_hello = true,
            By::Page(at) => kept.page_at = Some(at),
        }
        let debuggers = self.by_tab.entry(tab).or_default();
        let was_debugged = !debuggers.is_empty();
        debuggers.insert(extension.to_string());
        if was_debugged {
            Change::Unchanged
        } else {
            Change::Debugged
        }
    }

    /// `extension`'s debugger on `tab` went.
    pub(crate) fn detach(&mut self, extension: &str, tab: TabId) -> Change {
        if let Some(attached) = self.kept.get_mut(extension) {
            attached.remove(&tab);
        }
        let Some(debuggers) = self.by_tab.get_mut(&tab) else {
            return Change::Unchanged;
        };
        if !debuggers.remove(extension) {
            return Change::Unchanged;
        }
        if debuggers.is_empty() {
            self.by_tab.remove(&tab);
            Change::Undebugged
        } else {
            Change::Unchanged
        }
    }

    /// `extension` is gone (its relay closed): its debuggers go, and the
    /// tabs left with none are returned.
    pub(crate) fn forget_extension(&mut self, extension: &str) -> Vec<TabId> {
        self.kept.remove(extension);
        let mut freed = Vec::new();
        self.by_tab.retain(|tab, debuggers| {
            if debuggers.remove(extension) && debuggers.is_empty() {
                freed.push(*tab);
                false
            } else {
                true
            }
        });
        freed
    }

    /// `tab` closed: no debugger is left on it.
    pub(crate) fn forget_tab(&mut self, tab: TabId) {
        self.by_tab.remove(&tab);
        for attached in self.kept.values_mut() {
            attached.remove(&tab);
        }
    }

    /// The tabs of `extension` a hello read at `at` may not forget, in tab
    /// order: a worker's attach since its window last ended, and a page's
    /// attach read less than `ATTACH_SETTLE` before `at`, or after it. `at`
    /// is when the engine read the hello being judged, which for sessions
    /// held back for the table is earlier than now.
    pub(crate) fn unsettled(&self, extension: &str, at: Instant) -> Vec<TabId> {
        let young = |attach: Instant| at.saturating_duration_since(attach) < ATTACH_SETTLE;
        self.kept
            .get(extension)
            .map(|attached| {
                attached
                    .iter()
                    .filter(|(_, kept)| kept.until_hello || kept.page_at.is_some_and(young))
                    .map(|(tab, _)| *tab)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The window of `extension`'s worker attaches ends: its worker sent a
    /// fresh sessions hello, or a new worker instance said who it is. A
    /// page's attach is not in that order and stays for its time. It forgets
    /// no debugger.
    pub(crate) fn end_hello_window(&mut self, extension: &str) {
        if let Some(attached) = self.kept.get_mut(extension) {
            for kept in attached.values_mut() {
                kept.until_hello = false;
            }
        }
    }

    /// The tabs `extension` debugs, in tab order.
    pub(crate) fn tabs_of(&self, extension: &str) -> Vec<TabId> {
        self.by_tab
            .iter()
            .filter(|(_, debuggers)| debuggers.contains(extension))
            .map(|(tab, _)| *tab)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn is_debugged(&self, tab: TabId) -> bool {
        self.by_tab.contains_key(&tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One instant for a test's attaches: the tests that are about time
    /// add to it.
    fn start() -> Instant {
        use std::sync::OnceLock;
        static START: OnceLock<Instant> = OnceLock::new();
        *START.get_or_init(Instant::now)
    }

    const A: &str = "extension-a";
    const B: &str = "extension-b";

    #[test]
    fn a_tab_is_debugged_from_its_first_debugger_until_its_last() {
        let mut set = Debuggers::default();
        assert_eq!(set.attach(A, TabId(1), By::Page(start())), Change::Debugged);
        assert!(set.is_debugged(TabId(1)));
        assert_eq!(
            set.attach(B, TabId(1), By::Page(start())),
            Change::Unchanged
        );
        assert_eq!(
            set.detach(A, TabId(1)),
            Change::Unchanged,
            "B still debugs it"
        );
        assert!(set.is_debugged(TabId(1)));
        assert_eq!(set.detach(B, TabId(1)), Change::Undebugged);
        assert!(!set.is_debugged(TabId(1)));
    }

    #[test]
    fn one_extension_attaching_twice_is_one_debugger() {
        let mut set = Debuggers::default();
        assert_eq!(set.attach(A, TabId(1), By::Page(start())), Change::Debugged);
        assert_eq!(
            set.attach(A, TabId(1), By::Page(start())),
            Change::Unchanged
        );
        assert_eq!(set.detach(A, TabId(1)), Change::Undebugged);
    }

    #[test]
    fn a_detach_that_matches_no_attach_changes_nothing() {
        let mut set = Debuggers::default();
        assert_eq!(set.detach(A, TabId(1)), Change::Unchanged);
        set.attach(A, TabId(1), By::Page(start()));
        assert_eq!(set.detach(B, TabId(1)), Change::Unchanged);
        assert!(set.is_debugged(TabId(1)));
    }

    #[test]
    fn tabs_are_independent() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        assert!(!set.is_debugged(TabId(2)));
    }

    #[test]
    fn forgetting_an_extension_returns_only_the_tabs_left_with_no_debugger() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        set.attach(B, TabId(1), By::Page(start()));
        set.attach(A, TabId(2), By::Page(start()));
        assert_eq!(set.forget_extension(A), vec![TabId(2)]);
        assert!(set.is_debugged(TabId(1)), "B still debugs tab 1");
        assert!(!set.is_debugged(TabId(2)));
        assert_eq!(
            set.forget_extension(A),
            Vec::new(),
            "nothing is left to forget"
        );
    }

    #[test]
    fn an_extension_lists_only_the_tabs_it_debugs_in_tab_order() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(2), By::Page(start()));
        set.attach(B, TabId(1), By::Page(start()));
        set.attach(A, TabId(1), By::Page(start()));
        assert_eq!(set.tabs_of(A), vec![TabId(1), TabId(2)]);
        assert_eq!(set.tabs_of(B), vec![TabId(1)]);
        assert!(set.tabs_of("nobody").is_empty());
    }

    #[test]
    fn an_attach_is_unsettled_for_every_hello_read_in_its_first_ten_seconds() {
        // A page's attach is applied ahead of the worker's hellos: however
        // many are read in that time, each finds the tab unsettled.
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        for millis in [0, 300, 300, 9_999] {
            let read = start() + Duration::from_millis(millis);
            assert_eq!(set.unsettled(A, read), vec![TabId(1)], "{millis} ms");
        }
        assert!(set.unsettled(B, start()).is_empty());
        // Settled, the first hello read is evidence about it.
        assert!(set.unsettled(A, start() + ATTACH_SETTLE).is_empty());
        assert!(
            set.unsettled(A, start() + Duration::from_secs(60))
                .is_empty()
        );
    }

    #[test]
    fn a_hello_read_before_an_attach_finds_it_unsettled_however_late_it_is_judged() {
        // Sessions held back for the table are judged as of when their
        // hello was read: an attach applied after that is never settled
        // for them.
        let mut set = Debuggers::default();
        let read = start();
        set.attach(A, TabId(1), By::Page(start() + Duration::from_secs(30)));
        assert_eq!(set.unsettled(A, read), vec![TabId(1)]);
    }

    #[test]
    fn only_the_unsettled_attaches_are_kept_from_a_hello() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        set.attach(A, TabId(2), By::Page(start() + ATTACH_SETTLE));
        let read = start() + ATTACH_SETTLE + Duration::from_secs(1);
        assert_eq!(set.unsettled(A, read), vec![TabId(2)]);
    }

    #[test]
    fn a_detach_a_closed_tab_and_a_gone_extension_leave_nothing_unsettled() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        set.attach(B, TabId(1), By::Page(start()));
        set.detach(B, TabId(1));
        assert_eq!(set.unsettled(A, start()), vec![TabId(1)]);
        assert!(set.unsettled(B, start()).is_empty());
        set.attach(A, TabId(2), By::Page(start()));
        set.forget_tab(TabId(1));
        assert_eq!(set.unsettled(A, start()), vec![TabId(2)]);
        set.forget_extension(A);
        assert!(set.unsettled(A, start()).is_empty());
        // A new attach after a detach is unsettled again.
        set.attach(B, TabId(1), By::Page(start() + Duration::from_secs(20)));
        assert_eq!(
            set.unsettled(B, start() + Duration::from_secs(21)),
            vec![TabId(1)]
        );
    }

    #[test]
    fn a_closed_tab_has_no_debugger_and_a_new_attach_starts_again() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        set.forget_tab(TabId(1));
        assert!(!set.is_debugged(TabId(1)));
        assert_eq!(set.attach(A, TabId(1), By::Page(start())), Change::Debugged);
    }

    #[test]
    fn a_workers_attach_is_kept_from_one_hello_and_from_none_of_a_new_instance() {
        // The worker's report is in order with its hellos: the hello read
        // next may predate it, and the window ends with that hello. A new
        // instance ends it at once, however soon after the attach (a reload
        // straight after an attach ends the session, and its hello says so).
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Worker);
        assert_eq!(set.unsettled(A, start()), vec![TabId(1)]);
        assert_eq!(
            set.unsettled(A, start() + Duration::from_secs(60)),
            vec![TabId(1)]
        );
        set.end_hello_window(A);
        assert!(set.unsettled(A, start()).is_empty());
        // Ending a window forgets no debugger.
        assert!(set.is_debugged(TabId(1)));
    }

    #[test]
    fn the_end_of_the_workers_window_leaves_a_pages_attach_its_time() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), By::Page(start()));
        set.attach(A, TabId(1), By::Worker);
        set.attach(A, TabId(2), By::Worker);
        set.end_hello_window(A);
        set.end_hello_window(A);
        assert_eq!(
            set.unsettled(A, start() + Duration::from_secs(1)),
            vec![TabId(1)]
        );
        assert!(set.unsettled(A, start() + ATTACH_SETTLE).is_empty());
    }
}
