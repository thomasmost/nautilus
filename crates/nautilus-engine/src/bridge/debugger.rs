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

/// How long an attach is kept from every hello, whatever the hello says. A
/// sessions hello's probe can have started before an attach the engine has
/// already applied: a page's report comes over the page lane, ahead of the
/// worker's hellos, and more than one hello can be on its way. No hello is
/// longer on its way than its probe's bound and the wait for a relay
/// (`HELLO_MS` and `RECEIVER_WAIT_MS` in `js/bridge.js`, 5 s together); twice
/// that is the margin. A debugger that did go in that time is kept until the
/// next fresh hello after it: uncertainty never forgets.
pub(crate) const ATTACH_SETTLE: Duration = Duration::from_secs(10);

/// The extensions debugging each tab, by extension id.
#[derive(Default, Debug)]
pub(crate) struct Debuggers {
    by_tab: BTreeMap<TabId, BTreeSet<String>>,
    /// The tabs each extension attached since its worker's last sessions
    /// hello (`end_hello_window`), each with when. A hello's probe can predate
    /// such an attach, so the hello may not forget these
    /// (`policy::tabs_to_forget`). A detach takes the tab out again, and a
    /// hello only one that has settled (`ATTACH_SETTLE`).
    since_hello: BTreeMap<String, BTreeMap<TabId, Instant>>,
}

impl Debuggers {
    /// `extension` attached a debugger to `tab`, at `now`.
    pub(crate) fn attach(&mut self, extension: &str, tab: TabId, now: Instant) -> Change {
        self.since_hello
            .entry(extension.to_string())
            .or_default()
            .insert(tab, now);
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
        if let Some(attached) = self.since_hello.get_mut(extension) {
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
        self.since_hello.remove(extension);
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
        for attached in self.since_hello.values_mut() {
            attached.remove(&tab);
        }
    }

    /// The tabs `extension` attached since its last sessions hello, in tab
    /// order (`since_hello`).
    pub(crate) fn attached_since_hello(&self, extension: &str) -> Vec<TabId> {
        self.since_hello
            .get(extension)
            .map(|attached| attached.keys().copied().collect())
            .unwrap_or_default()
    }

    /// The window of `extension`'s attaches ends at `now`: its worker sent a
    /// sessions hello, or a new worker instance said who it is. An attach
    /// that has not settled (`ATTACH_SETTLE`) stays in the window, for the
    /// hellos still on their way. It forgets no debugger.
    pub(crate) fn end_hello_window(&mut self, extension: &str, now: Instant) {
        if let Some(attached) = self.since_hello.get_mut(extension) {
            attached.retain(|_, at| now.saturating_duration_since(*at) < ATTACH_SETTLE);
            if attached.is_empty() {
                self.since_hello.remove(extension);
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
        assert_eq!(set.attach(A, TabId(1), start()), Change::Debugged);
        assert!(set.is_debugged(TabId(1)));
        assert_eq!(set.attach(B, TabId(1), start()), Change::Unchanged);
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
        assert_eq!(set.attach(A, TabId(1), start()), Change::Debugged);
        assert_eq!(set.attach(A, TabId(1), start()), Change::Unchanged);
        assert_eq!(set.detach(A, TabId(1)), Change::Undebugged);
    }

    #[test]
    fn a_detach_that_matches_no_attach_changes_nothing() {
        let mut set = Debuggers::default();
        assert_eq!(set.detach(A, TabId(1)), Change::Unchanged);
        set.attach(A, TabId(1), start());
        assert_eq!(set.detach(B, TabId(1)), Change::Unchanged);
        assert!(set.is_debugged(TabId(1)));
    }

    #[test]
    fn tabs_are_independent() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        assert!(!set.is_debugged(TabId(2)));
    }

    #[test]
    fn forgetting_an_extension_returns_only_the_tabs_left_with_no_debugger() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        set.attach(B, TabId(1), start());
        set.attach(A, TabId(2), start());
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
        set.attach(A, TabId(2), start());
        set.attach(B, TabId(1), start());
        set.attach(A, TabId(1), start());
        assert_eq!(set.tabs_of(A), vec![TabId(1), TabId(2)]);
        assert_eq!(set.tabs_of(B), vec![TabId(1)]);
        assert!(set.tabs_of("nobody").is_empty());
    }

    #[test]
    fn a_tab_attached_since_the_hello_is_kept_until_the_sessions_hello_ends_the_window() {
        // The window is the attaches an extension made since its worker's last
        // sessions hello (`policy::tabs_to_forget` reads it). Ending it keeps the
        // debugger: only the protection goes.
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        assert_eq!(set.attached_since_hello(A), vec![TabId(1)]);
        assert!(set.attached_since_hello(B).is_empty());
        set.end_hello_window(A, start() + ATTACH_SETTLE);
        assert!(set.attached_since_hello(A).is_empty());
        assert!(set.is_debugged(TabId(1)));
    }

    #[test]
    fn a_detach_ends_the_attach_in_the_window_and_a_new_attach_opens_it_again() {
        // Attach, detach, attach inside one window: the tab is protected by
        // the second attach, not by the first, and a detach that a sessions
        // hello then reports as not attached is no evidence for a debugger
        // nobody holds.
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        assert_eq!(set.detach(A, TabId(1)), Change::Undebugged);
        assert!(set.attached_since_hello(A).is_empty());
        assert_eq!(set.attach(A, TabId(1), start()), Change::Debugged);
        assert_eq!(set.attached_since_hello(A), vec![TabId(1)]);
    }

    #[test]
    fn another_extensions_detach_does_not_end_this_ones_attach() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        set.attach(B, TabId(1), start());
        set.detach(B, TabId(1));
        assert_eq!(set.attached_since_hello(A), vec![TabId(1)]);
        assert!(set.attached_since_hello(B).is_empty());
    }

    #[test]
    fn forgetting_a_tab_or_an_extension_ends_its_window() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        set.attach(A, TabId(2), start());
        set.forget_tab(TabId(1));
        assert_eq!(set.attached_since_hello(A), vec![TabId(2)]);
        set.forget_extension(A);
        assert!(set.attached_since_hello(A).is_empty());
    }

    #[test]
    fn a_closed_tab_has_no_debugger_and_a_new_attach_starts_again() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        set.forget_tab(TabId(1));
        assert!(!set.is_debugged(TabId(1)));
        assert_eq!(set.attach(A, TabId(1), start()), Change::Debugged);
    }

    #[test]
    fn an_attach_that_has_not_settled_outlasts_every_hello_on_its_way() {
        // A page's attach is applied ahead of the worker's hellos: a new
        // instance's identity hello and two sessions hellos, all probed
        // before it, end the window one after another and it stays.
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        let soon = start() + Duration::from_millis(300);
        set.end_hello_window(A, soon);
        set.end_hello_window(A, soon);
        set.end_hello_window(A, start() + ATTACH_SETTLE - Duration::from_millis(1));
        assert_eq!(set.attached_since_hello(A), vec![TabId(1)]);
        // Settled, the next hello's end takes it out.
        set.end_hello_window(A, start() + ATTACH_SETTLE);
        assert!(set.attached_since_hello(A).is_empty());
    }

    #[test]
    fn a_hello_ends_the_window_of_the_settled_attaches_only() {
        let mut set = Debuggers::default();
        set.attach(A, TabId(1), start());
        set.attach(A, TabId(2), start() + ATTACH_SETTLE);
        set.end_hello_window(A, start() + ATTACH_SETTLE + Duration::from_secs(1));
        assert_eq!(set.attached_since_hello(A), vec![TabId(2)]);
    }
}
