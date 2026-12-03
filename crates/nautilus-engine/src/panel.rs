//! The side panel's view: one more windowless browser of a window, under
//! a `TabId` that is in no strip. The pure half (the page's address, the
//! sizes, what a panel reports, the open panels) is here with its tests;
//! the browser itself is made by `TabHost::create_view` in `host.rs`.

use std::collections::HashMap;

use osmena_core::{EngineEvent, ExtensionRequest, TabId, WindowId};
use url::Url;

/// The panel's width before the shell's first `resize_content`, in
/// logical pixels. The shell sizes the view on the next frame.
pub(crate) const FIRST_WIDTH_DIP: f32 = 360.0;

/// A side panel path as the model carries it (`SidePanel::page`,
/// `ExtensionRequest::OpenSidePanel::page`): relative to the extension's
/// root, no leading slash, query and fragment kept.
pub(crate) fn normalize_page(path: &str) -> String {
    path.trim().trim_start_matches('/').to_string()
}

/// The address a panel's browser loads: `page` under the extension's
/// root. `None` when `page` leads anywhere else (another scheme or host).
pub(crate) fn page_url(extension: &str, page: &str) -> Option<Url> {
    let root = Url::parse(&format!("chrome-extension://{extension}/")).ok()?;
    let url = root.join(&normalize_page(page)).ok()?;
    (url.scheme() == "chrome-extension" && url.host_str() == Some(extension)).then_some(url)
}

/// The longest relative side panel path a recorded log line prints, in
/// characters, the `…` that ends a cut one included.
const LOGGED_PATH_LIMIT: usize = 120;

/// A side panel's page as a recorded log line prints it, when the page is
/// no page of the extension. An absolute address (`mailto:`, `tel:`,
/// `https:` and the like) goes through `logged_address`, which keeps what
/// its scheme allows. A relative path is free text the extension chose: its
/// query and fragment go, its control characters become spaces, and it is
/// cut to `LOGGED_PATH_LIMIT` characters.
pub(crate) fn logged_page_path(page: &str) -> String {
    if url::Url::parse(page).is_ok() {
        return crate::logged_address(page);
    }
    let path: String = page
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if path.chars().count() <= LOGGED_PATH_LIMIT {
        return path;
    }
    let mut cut: String = path.chars().take(LOGGED_PATH_LIMIT - 1).collect();
    cut.push('…');
    cut
}

/// A view's size in logical pixels.
pub(crate) fn dip_size(width: u32, height: u32, scale: f32) -> (i32, i32) {
    (
        ((width as f32 / scale).round() as i32).max(1),
        ((height as f32 / scale).round() as i32).max(1),
    )
}

/// A point of a view on screen, both in logical pixels: what Chromium
/// asks before it places a `<select>` list or reports `screenX`.
pub(crate) fn screen_point(origin: (i32, i32), view: (i32, i32)) -> (i32, i32) {
    (origin.0 + view.0, origin.1 + view.1)
}

/// What a `resize_content` changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resized {
    Unchanged,
    /// The page area: every tab of the window takes the size.
    Page,
    /// One panel's view.
    Panel,
}

/// The sizes of a window's views in physical pixels: one for the page
/// area, which every tab shares (a hidden tab must have it when it is
/// shown), and one for each panel view.
#[derive(Debug)]
pub(crate) struct ViewSizes {
    page: (u32, u32),
    panels: HashMap<TabId, (u32, u32)>,
}

impl ViewSizes {
    pub(crate) fn new(page: (u32, u32)) -> ViewSizes {
        ViewSizes {
            page,
            panels: HashMap::new(),
        }
    }

    pub(crate) fn page(&self) -> (u32, u32) {
        self.page
    }

    /// Whether `view` is a panel's (the host asks its own `ViewState`
    /// instead; this is the registry's answer, which the tests read).
    #[cfg(test)]
    pub(crate) fn is_panel(&self, view: TabId) -> bool {
        self.panels.contains_key(&view)
    }

    /// A panel view joins at the first width and the page's height.
    pub(crate) fn add_panel(&mut self, view: TabId, scale: f32) -> (u32, u32) {
        let size = (
            ((FIRST_WIDTH_DIP * scale).round() as u32).max(1),
            self.page.1,
        );
        self.panels.insert(view, size);
        size
    }

    pub(crate) fn remove_panel(&mut self, view: TabId) {
        self.panels.remove(&view);
    }

    /// The size of `view`: its own for a panel, the page's for a tab.
    pub(crate) fn of(&self, view: TabId) -> (u32, u32) {
        self.panels.get(&view).copied().unwrap_or(self.page)
    }

    /// `view`, which the host holds as `kind`, is to be `size`. A view the
    /// host does not hold (`None`: a panel whose browser was never made,
    /// or has gone) and a panel without a size of its own change nothing:
    /// only a tab's size is the page area's.
    pub(crate) fn resize(
        &mut self,
        view: TabId,
        kind: Option<ViewKind>,
        size: (u32, u32),
    ) -> Resized {
        let size = (size.0.max(1), size.1.max(1));
        match kind {
            None => Resized::Unchanged,
            Some(ViewKind::Panel) => match self.panels.get_mut(&view) {
                Some(own) if *own != size => {
                    *own = size;
                    Resized::Panel
                }
                _ => Resized::Unchanged,
            },
            Some(ViewKind::Tab) if self.page == size => Resized::Unchanged,
            Some(ViewKind::Tab) => {
                self.page = size;
                Resized::Page
            }
        }
    }
}

/// What a view of the host is, for its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewKind {
    Tab,
    Panel,
}

/// An entry of the host that can die before the host lets go of it: a
/// side panel whose browser closed without the host asking.
pub(crate) trait Retires {
    /// The entry's browser is closing or closed; nothing may call into it.
    fn gone(&self) -> bool;
}

/// The host's views by id. An entry that is gone (`Retires::gone`) stays
/// in the map until the next `sweep`, but nothing here hands it out: the
/// host reaches a browser only through `get`, `ids`, `values` and `take`,
/// so it cannot call into one that Chromium has closed.
#[derive(Debug)]
pub(crate) struct Views<E> {
    entries: HashMap<TabId, E>,
}

impl<E: Retires> Views<E> {
    pub(crate) fn new() -> Views<E> {
        Views {
            entries: HashMap::new(),
        }
    }

    /// No live view is left.
    pub(crate) fn is_empty(&self) -> bool {
        self.values().next().is_none()
    }

    pub(crate) fn insert(&mut self, view: TabId, entry: E) {
        self.entries.insert(view, entry);
    }

    /// The live entry of `view`.
    pub(crate) fn get(&self, view: TabId) -> Option<&E> {
        self.entries.get(&view).filter(|entry| !entry.gone())
    }

    /// The live entries.
    pub(crate) fn values(&self) -> impl Iterator<Item = &E> {
        self.entries.values().filter(|entry| !entry.gone())
    }

    /// The ids of the live entries.
    pub(crate) fn ids(&self) -> Vec<TabId> {
        self.entries
            .iter()
            .filter(|(_, entry)| !entry.gone())
            .map(|(view, _)| *view)
            .collect()
    }

    /// Take `view` out. `None` when it is not there or is gone (a gone
    /// entry is dropped all the same).
    pub(crate) fn take(&mut self, view: TabId) -> Option<E> {
        self.entries.remove(&view).filter(|entry| !entry.gone())
    }

    /// Drop the entries that are gone; their ids.
    pub(crate) fn sweep(&mut self) -> Vec<TabId> {
        let gone: Vec<TabId> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.gone())
            .map(|(view, _)| *view)
            .collect();
        for view in &gone {
            self.entries.remove(view);
        }
        gone
    }
}

/// Whether a panel's view tells the model `event`. A panel is no tab:
/// its address, title, load state, history, status text, favicon, find
/// results, blocked navigations, media requests, media capture and context
/// menu are nobody's. Its pixels and cursor are the shell's, as is a key
/// its page left alone (the shell sent it the key ahead of a command of
/// the browser's, and runs the command on that word), and its end
/// (the page closed itself, the renderer died) is how the model learns the
/// panel is gone.
pub(crate) fn panel_reports(event: &EngineEvent) -> bool {
    matches!(
        event,
        EngineEvent::FrameReady(_)
            | EngineEvent::CursorChanged { .. }
            | EngineEvent::KeyUnhandled { .. }
            | EngineEvent::TabClosed(_)
            | EngineEvent::TabCrashed { .. }
    )
}

/// A panel whose view exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenPanel {
    pub view: TabId,
    pub extension: String,
    pub page: String,
    pub window: WindowId,
    /// The tab the panel belongs to; `None` for the window's panel.
    pub tab: Option<TabId>,
    /// The extension-visible id of `tab` as the bridge last named it
    /// (`refresh_tab_ids`). A notice about the panel can be sent after the
    /// strip has let go of the tab, and then names this id.
    pub tab_id: Option<i64>,
}

/// What became of a panel, for `chrome.sidePanel.onOpened`/`onClosed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PanelNotice {
    Opened(OpenPanel),
    Closed(OpenPanel),
}

#[derive(Debug)]
struct Expected {
    token: u64,
    extension: String,
    page: String,
    window: WindowId,
    tab: Option<TabId>,
}

/// The panels the engine has a view for, and the `OpenSidePanel`
/// requests whose view has not been asked for yet. The model allocates
/// the view's id and `create_view` names only the extension and the
/// page, so the request is remembered until `create_view` claims it.
#[derive(Debug, Default)]
pub(crate) struct PanelRegistry {
    expected: Vec<Expected>,
    open: Vec<OpenPanel>,
}

impl PanelRegistry {
    /// The engine is about to report `request` under `token`.
    pub(crate) fn expect(&mut self, token: u64, extension: &str, request: &ExtensionRequest) {
        if let ExtensionRequest::OpenSidePanel { window, tab, page } = request {
            self.expected.push(Expected {
                token,
                extension: extension.to_string(),
                page: page.clone(),
                window: *window,
                tab: *tab,
            });
        }
    }

    /// `create_view` arrived: the oldest expected panel of `extension`
    /// at `page` is `view`.
    pub(crate) fn bind(&mut self, view: TabId, extension: &str, page: &str) -> Option<OpenPanel> {
        let at = self
            .expected
            .iter()
            .position(|e| e.extension == extension && e.page == page)?;
        let expected = self.expected.remove(at);
        let panel = OpenPanel {
            view,
            extension: expected.extension,
            page: expected.page,
            window: expected.window,
            tab: expected.tab,
            tab_id: None,
        };
        self.open.push(panel.clone());
        Some(panel)
    }

    /// The model answered the request under `token`: if no view was
    /// asked for (refused, or the same panel was already there), nothing
    /// is expected any more.
    pub(crate) fn settle(&mut self, token: u64) {
        self.expected.retain(|e| e.token != token);
    }

    pub(crate) fn remove(&mut self, view: TabId) -> Option<OpenPanel> {
        let at = self.open.iter().position(|p| p.view == view)?;
        Some(self.open.remove(at))
    }

    pub(crate) fn get(&self, view: TabId) -> Option<&OpenPanel> {
        self.open.iter().find(|p| p.view == view)
    }

    /// The window hosting the panel whose view is `view`: the "current
    /// window" of a call made from the panel's page.
    pub(crate) fn window_of(&self, view: TabId) -> Option<WindowId> {
        self.get(view).map(|p| p.window)
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = &OpenPanel> {
        self.open.iter()
    }

    /// Each open panel's tab id, as the bridge names the tab now. An id the
    /// bridge does not name leaves the panel's last one in place.
    pub(crate) fn refresh_tab_ids(&mut self, ids: impl Fn(TabId) -> Option<i64>) {
        for panel in &mut self.open {
            if let Some(id) = panel.tab.and_then(&ids) {
                panel.tab_id = Some(id);
            }
        }
    }

    pub(crate) fn of_extension<'a>(
        &'a self,
        extension: &'a str,
    ) -> impl Iterator<Item = &'a OpenPanel> {
        self.open.iter().filter(move |p| p.extension == extension)
    }

    /// `extension`'s panel in that place: `tab`'s own, or the window's.
    pub(crate) fn at(
        &self,
        extension: &str,
        window: WindowId,
        tab: Option<TabId>,
    ) -> Option<&OpenPanel> {
        self.open
            .iter()
            .find(|p| p.extension == extension && p.window == window && p.tab == tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXT: &str = "abcdefghijklmnopabcdefghijklmnop";

    #[test]
    fn a_panel_page_is_logged_without_its_query_or_fragment() {
        assert_eq!(
            logged_page_path("sidepanel.html?tabId=7#x"),
            "sidepanel.html"
        );
        assert_eq!(logged_page_path("/a/b.html"), "/a/b.html");
        assert_eq!(logged_page_path("#only"), "");
        assert_eq!(logged_page_path(""), "");
    }

    #[test]
    fn an_absolute_panel_address_is_logged_as_an_address_by_its_scheme() {
        assert_eq!(logged_page_path("mailto:someone@example.com"), "mailto:");
        assert_eq!(logged_page_path("tel:+15551234567"), "tel:");
        assert_eq!(logged_page_path("myapp:secret-token"), "myapp:");
        assert_eq!(logged_page_path("data:text/html,x"), "data:");
        assert_eq!(
            logged_page_path("https://example.com/p?x=1"),
            "https://example.com/p"
        );
    }

    #[test]
    fn a_long_relative_panel_path_is_logged_cut_to_120_characters() {
        let path = format!("{}?q=1", "p".repeat(500));
        let logged = logged_page_path(&path);
        assert_eq!(logged.chars().count(), 120);
        assert_eq!(logged, format!("{}…", "p".repeat(119)));
    }

    #[test]
    fn a_relative_panel_path_with_control_characters_is_logged_on_one_line() {
        let logged = logged_page_path("panel\nwith\tbreak.html?x");
        assert_eq!(logged, "panel with break.html");
        assert!(!logged.contains(['\n', '\t']));
    }

    #[test]
    fn a_panel_page_is_addressed_under_its_extensions_root() {
        assert_eq!(
            page_url(EXT, "panel.html").unwrap().as_str(),
            format!("chrome-extension://{EXT}/panel.html")
        );
        assert_eq!(
            page_url(EXT, "/ui/panel.html?tab=5#top").unwrap().as_str(),
            format!("chrome-extension://{EXT}/ui/panel.html?tab=5#top")
        );
        assert_eq!(normalize_page(" /panel.html "), "panel.html");
        assert_eq!(normalize_page("//panel.html"), "panel.html");
    }

    #[test]
    fn a_page_that_leads_out_of_the_extension_has_no_address() {
        assert_eq!(page_url(EXT, "https://example.com/"), None);
        assert_eq!(page_url(EXT, "javascript:alert(1)"), None);
        assert_eq!(page_url(EXT, "chrome-extension://other/panel.html"), None);
        // Dots cannot climb out of the root.
        assert_eq!(
            page_url(EXT, "../../panel.html").unwrap().as_str(),
            format!("chrome-extension://{EXT}/panel.html")
        );
    }

    #[test]
    fn logical_sizes_round_and_never_reach_zero() {
        assert_eq!(dip_size(720, 1200, 2.0), (360, 600));
        assert_eq!(dip_size(541, 901, 1.5), (361, 601));
        assert_eq!(dip_size(0, 0, 2.0), (1, 1));
    }

    #[test]
    fn a_views_point_on_screen_is_its_origin_plus_the_point() {
        // The page starts at the window's content corner; the panel
        // starts a page's width to the right, under its header.
        assert_eq!(screen_point((100, 180), (10, 20)), (110, 200));
        assert_eq!(screen_point((100 + 920, 180 + 36), (10, 20)), (1030, 236));
    }

    #[test]
    fn tabs_share_the_page_size_and_a_panel_keeps_its_own() {
        let (tab, other, panel) = (TabId(1), TabId(2), TabId(9));
        let mut sizes = ViewSizes::new((1024, 768));
        assert_eq!(sizes.add_panel(panel, 2.0), (720, 768));
        assert!(sizes.is_panel(panel));
        assert!(!sizes.is_panel(tab));

        // The page narrows for the panel: every tab has the new size,
        // the hidden one included, and the panel is untouched.
        assert_eq!(
            sizes.resize(tab, Some(ViewKind::Tab), (1200, 1400)),
            Resized::Page
        );
        assert_eq!(sizes.of(tab), (1200, 1400));
        assert_eq!(sizes.of(other), (1200, 1400));
        assert_eq!(sizes.of(panel), (720, 768));

        // The panel's own size leaves the page alone.
        assert_eq!(
            sizes.resize(panel, Some(ViewKind::Panel), (720, 1328)),
            Resized::Panel
        );
        assert_eq!(sizes.of(panel), (720, 1328));
        assert_eq!(sizes.page(), (1200, 1400));

        // The shell says both every frame; an unchanged size is nothing.
        assert_eq!(
            sizes.resize(tab, Some(ViewKind::Tab), (1200, 1400)),
            Resized::Unchanged
        );
        assert_eq!(
            sizes.resize(panel, Some(ViewKind::Panel), (720, 1328)),
            Resized::Unchanged
        );
        assert_eq!(
            sizes.resize(panel, Some(ViewKind::Panel), (0, 0)),
            Resized::Panel
        );
        assert_eq!(sizes.of(panel), (1, 1));

        // Once the panel is gone its id is sized like a tab's.
        sizes.remove_panel(panel);
        assert_eq!(sizes.of(panel), (1200, 1400));
    }

    #[test]
    fn a_view_the_host_does_not_hold_never_sizes_the_page() {
        let (tab, refused) = (TabId(1), TabId(9));
        let mut sizes = ViewSizes::new((1024, 768));
        // `create_view` refused the page, or Chromium made no browser:
        // the host has no entry and no size for the id, and the shell
        // still sizes it for a frame. The page area keeps its size.
        assert_eq!(sizes.resize(refused, None, (720, 700)), Resized::Unchanged);
        assert_eq!(sizes.page(), (1024, 768));
        assert_eq!(sizes.of(tab), (1024, 768));
        // A panel the host holds whose size went (its `close_view` ran)
        // is not the page either.
        assert_eq!(
            sizes.resize(refused, Some(ViewKind::Panel), (720, 700)),
            Resized::Unchanged
        );
        assert_eq!(sizes.page(), (1024, 768));
        // A tab's id is the page area, as before, and a panel that has a
        // size keeps its own.
        assert_eq!(
            sizes.resize(tab, Some(ViewKind::Tab), (1200, 700)),
            Resized::Page
        );
        sizes.add_panel(refused, 1.0);
        assert_eq!(
            sizes.resize(refused, Some(ViewKind::Panel), (720, 700)),
            Resized::Panel
        );
        assert_eq!(sizes.page(), (1200, 700));
    }

    struct Entry {
        name: &'static str,
        gone: std::cell::Cell<bool>,
    }

    impl Retires for Entry {
        fn gone(&self) -> bool {
            self.gone.get()
        }
    }

    fn entry(name: &'static str) -> Entry {
        Entry {
            name,
            gone: std::cell::Cell::new(false),
        }
    }

    #[test]
    fn a_retired_view_is_out_of_the_hosts_reach_before_it_is_swept() {
        let (tab, panel, other) = (TabId(1), TabId(9), TabId(10));
        let mut views = Views::new();
        views.insert(tab, entry("tab"));
        views.insert(panel, entry("panel"));
        views.insert(other, entry("other panel"));
        assert_eq!(views.get(panel).map(|e| e.name), Some("panel"));

        // The panel's page closed itself, or its renderer died: its
        // browser is closing, and no method of the host may find it.
        views.get(panel).unwrap().gone.set(true);
        assert!(views.get(panel).is_none());
        let mut names: Vec<_> = views.values().map(|e| e.name).collect();
        names.sort_unstable();
        assert_eq!(names, ["other panel", "tab"]);
        let mut ids = views.ids();
        ids.sort_unstable();
        assert_eq!(ids, [tab, other]);
        assert!(!views.is_empty());

        // The sweep drops it and says which, once.
        assert_eq!(views.sweep(), [panel]);
        assert_eq!(views.sweep(), []);

        // A close that names a gone view takes nothing, and leaves
        // nothing behind; a live one is handed over.
        views.get(other).unwrap().gone.set(true);
        assert!(views.take(other).is_none());
        assert_eq!(views.sweep(), []);
        assert_eq!(views.take(tab).map(|e| e.name), Some("tab"));
        assert!(views.is_empty());
    }

    #[test]
    fn a_host_with_only_retired_views_is_empty() {
        let mut views = Views::new();
        views.insert(TabId(9), entry("panel"));
        views.get(TabId(9)).unwrap().gone.set(true);
        assert!(views.is_empty());
    }

    #[test]
    fn a_panel_reports_its_pixels_its_cursor_and_its_end_and_nothing_else() {
        let view = TabId(9);
        assert!(panel_reports(&EngineEvent::FrameReady(view)));
        assert!(panel_reports(&EngineEvent::TabClosed(view)));
        assert!(panel_reports(&EngineEvent::TabCrashed {
            tab: view,
            reason: "crashed".to_string(),
        }));
        assert!(!panel_reports(&EngineEvent::TitleChanged {
            tab: view,
            title: "Panel".to_string(),
        }));
    }

    fn open(window: u64, tab: Option<u64>, page: &str) -> ExtensionRequest {
        ExtensionRequest::OpenSidePanel {
            window: WindowId(window),
            tab: tab.map(TabId),
            page: page.to_string(),
        }
    }

    #[test]
    fn create_view_claims_the_request_that_asked_for_it() {
        let mut panels = PanelRegistry::default();
        panels.expect(1, EXT, &open(1, None, "panel.html"));
        panels.expect(2, EXT, &open(1, Some(4), "panel.html?tab=4"));
        // Not a panel: nothing is expected for it.
        panels.expect(3, EXT, &ExtensionRequest::CloseTabs(Vec::new()));

        let tab_panel = panels.bind(TabId(21), EXT, "panel.html?tab=4").unwrap();
        assert_eq!(tab_panel.tab, Some(TabId(4)));
        let window_panel = panels.bind(TabId(20), EXT, "panel.html").unwrap();
        assert_eq!(window_panel.tab, None);
        assert_eq!(panels.bind(TabId(22), EXT, "panel.html"), None);

        assert_eq!(panels.window_of(TabId(21)), Some(WindowId(1)));
        assert_eq!(panels.at(EXT, WindowId(1), None).unwrap().view, TabId(20));
        assert_eq!(
            panels.at(EXT, WindowId(1), Some(TabId(4))).unwrap().view,
            TabId(21)
        );
        assert_eq!(panels.at("other", WindowId(1), None), None);
        assert_eq!(panels.of_extension(EXT).count(), 2);

        assert_eq!(panels.remove(TabId(20)), Some(window_panel));
        assert_eq!(panels.remove(TabId(20)), None);
        assert_eq!(panels.window_of(TabId(20)), None);
    }

    #[test]
    fn a_request_the_model_answered_without_a_view_is_forgotten() {
        let mut panels = PanelRegistry::default();
        panels.expect(7, EXT, &open(1, None, "panel.html"));
        // Refused, or the same panel was already open: no `create_view`.
        panels.settle(7);
        assert_eq!(panels.bind(TabId(20), EXT, "panel.html"), None);

        // Answered after its view was made: the panel stays.
        panels.expect(8, EXT, &open(1, None, "panel.html"));
        assert!(panels.bind(TabId(20), EXT, "panel.html").is_some());
        panels.settle(8);
        assert!(panels.get(TabId(20)).is_some());
    }

    #[test]
    fn a_panel_keeps_the_tab_id_the_bridge_last_named() {
        let mut panels = PanelRegistry::default();
        panels.expect(1, EXT, &open(1, Some(4), "panel.html?tab=4"));
        panels.bind(TabId(21), EXT, "panel.html?tab=4").unwrap();
        assert_eq!(panels.get(TabId(21)).unwrap().tab_id, None);
        panels.refresh_tab_ids(|tab| (tab == TabId(4)).then_some(104));
        assert_eq!(panels.get(TabId(21)).unwrap().tab_id, Some(104));
        // The strip no longer holds the tab: the last id stays.
        panels.refresh_tab_ids(|_| None);
        assert_eq!(panels.get(TabId(21)).unwrap().tab_id, Some(104));
        // A replaced tab names its new id.
        panels.refresh_tab_ids(|tab| (tab == TabId(4)).then_some(204));
        assert_eq!(panels.get(TabId(21)).unwrap().tab_id, Some(204));
    }
}
