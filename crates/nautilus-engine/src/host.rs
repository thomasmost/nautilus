//! The per-window tab host: one windowless CEF browser per tab, painting
//! into a [`Frame`] the window uploads under its toolbar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use cef::{
    Browser, BrowserSettings, CefString, DragOperationsMask, Frame as CefFrame, ImplBrowser,
    ImplBrowserHost, ImplFrame, ImplMediaAccessCallback, ImplUnresponsiveProcessCallback, KeyEvent,
    KeyEventType, MouseButtonType, MouseEvent,
};
use dpi::PhysicalSize;
use keyboard_types::{Key, KeyState, NamedKey};
use osmena_core::diagnostics::Fact;
use osmena_core::{
    ButtonAction, EngineEvent, EngineInput, KeyInput, MouseButton, PageCommand, PendingTab, TabId,
};
use osmena_engine::{EngineError, FrameRef, PagePaint, ScreenRect, TabHost as TabHostApi};
use raw_window_handle::RawWindowHandle;
use url::Url;

use crate::accel::GlTarget;
use crate::delegate::{
    ClipboardImageCallback, DelegateState, Pending, ViewState, apply_tab_settings, client_for,
};
use crate::devtools;
use crate::engine::Engine;
use crate::extensions::ExtensionManager;
use crate::facts::{self, ViewReading};
use crate::frame::Frame;
use crate::input::{self, KeyEventKind};
use crate::panel::{self, Resized, Retires, ViewKind, ViewSizes, Views, dip_size};
use crate::popup::Popups;

/// Two clicks closer than this in time and space count as a double click
/// (then a triple), as Chromium itself expects to be told.
const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE: f32 = 4.0;

struct TabEntry {
    browser: Browser,
    view: Rc<ViewState>,
}

impl Retires for TabEntry {
    fn gone(&self) -> bool {
        self.view.gone.get()
    }
}

/// The engine side of one browser window: its tabs and their frames.
pub struct TabHost {
    /// The views by id. A side panel whose browser went without the host
    /// asking stays in it until the next `sweep`, out of every method's
    /// reach (`panel::Views`).
    tabs: Views<TabEntry>,
    delegate: Rc<DelegateState>,
    extensions: Rc<ExtensionManager>,
    /// The extension action popups over this window.
    popups: Popups,
    /// The native window the tabs belong to, for the dialogs and menus
    /// Chromium opens itself.
    parent: cef::sys::cef_window_handle_t,
    scale: Cell<f32>,
    /// The window's GL context, where it takes Chromium's shared
    /// textures: its views' pixels are kept there (`accel.rs`).
    target: Option<Rc<GlTarget>>,
    /// The sizes of the views in physical pixels: the page area, which
    /// every tab of the window shares, and each side panel's own.
    sizes: RefCell<ViewSizes>,
    /// The tab the window shows, for what a side panel opens.
    shown_tab: Rc<Cell<Option<TabId>>>,
    /// The page area's top-left on screen, logical pixels; shared with
    /// every tab's view state.
    origin: Rc<Cell<(i32, i32)>>,
    /// Mouse buttons currently held, as CEF event flags. The keyboard
    /// modifiers are not kept here: every pointer event brings its own
    /// from the shell, whose window state knows about a modifier
    /// released while the window was not focused.
    button_flags: Cell<u32>,
    last_click: RefCell<Option<LastClick>>,
    /// The fraction of a wheel step not yet sent, per axis (CEF takes
    /// whole steps; see `input::wheel_steps`).
    wheel_carry: Cell<(f64, f64)>,
}

struct LastClick {
    /// The view the press was in: a click continues only in its own view.
    view: TabId,
    at: Instant,
    button: MouseButton,
    x: f32,
    y: f32,
    count: i32,
}

impl TabHost {
    /// A host for tabs shown in the native window `parent`, at the
    /// window's scale factor.
    pub(crate) fn new(
        engine: &Engine,
        parent: RawWindowHandle,
        scale: f32,
        target: Option<Rc<GlTarget>>,
    ) -> Result<TabHost, EngineError> {
        let parent = native_handle(parent)?;
        Ok(TabHost {
            tabs: Views::new(),
            delegate: engine.delegate().clone(),
            extensions: engine.extensions().clone(),
            popups: Popups::new(engine.delegate().clone(), parent),
            parent,
            scale: Cell::new(scale),
            sizes: RefCell::new(ViewSizes::new((1024, 768))),
            shown_tab: Rc::new(Cell::new(None)),
            origin: Rc::new(Cell::new((0, 0))),
            button_flags: Cell::new(0),
            last_click: RefCell::new(None),
            wheel_carry: Cell::new((0.0, 0.0)),
            target,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn with(&self, tab: TabId, f: impl FnOnce(&TabEntry)) {
        match self.tabs.get(tab) {
            Some(entry) => f(entry),
            None => log::warn!("no engine tab for {tab:?}"),
        }
    }

    fn with_host(&self, tab: TabId, f: impl FnOnce(&cef::BrowserHost)) {
        self.with(tab, |entry| {
            if let Some(host) = entry.browser.host() {
                f(&host);
            }
        });
    }

    /// Borrow the tab's latest pixels.
    pub fn with_frame<R>(&self, tab: TabId, f: impl FnOnce(&mut Frame) -> R) -> Option<R> {
        let entry = self.tabs.get(tab)?;
        Some(f(&mut entry.view.frame.borrow_mut()))
    }

    /// Where a popup opened from the keyboard hangs: there is no button
    /// rectangle, so the top right corner of `tab`'s page area, where
    /// the toolbar's actions are. Worked out now, from the origin the
    /// shell keeps current; a remembered button rectangle would be
    /// stale after the window moved.
    fn keyboard_anchor(&self, tab: TabId) -> ScreenRect {
        let width = self
            .tabs
            .get(tab)
            .map_or(0, |entry| entry.view.dip_size.get().0);
        keyboard_anchor(self.origin.get(), width, self.scale.get())
    }

    /// The click count CEF expects for a press in `view`: 1, or one more
    /// than the previous click's if it continues it (`continues_click`).
    fn click_count(&self, view: TabId, button: MouseButton, x: f32, y: f32) -> i32 {
        let now = Instant::now();
        let mut last = self.last_click.borrow_mut();
        let count = match last.as_ref() {
            Some(prev) if continues_click(prev, view, button, x, y, now) => (prev.count % 3) + 1,
            _ => 1,
        };
        *last = Some(LastClick {
            view,
            at: now,
            button,
            x,
            y,
            count,
        });
        count
    }

    /// Drop the entries of side panels whose browser went without the
    /// host asking (`ViewState::retire`): the model already closed those
    /// panels and sends no `CloseView` for them.
    fn sweep(&mut self) {
        for view in self.tabs.sweep() {
            self.sizes.borrow_mut().remove_panel(view);
        }
    }

    /// Input while the tab's page drags something (`ViewState::drag`,
    /// from `start_dragging`): the moves and the release are the drag's,
    /// not the page's mouse events, and go to Chromium's drop-target
    /// side. Returns whether `input` was taken by the drag.
    ///
    /// While the pointer is over the view the moves are drag-overs (an
    /// enter first); off it (over the chrome, outside the window: the
    /// shell's capture keeps sending them) the target is left. The
    /// primary release drops where the pointer is if it is over the
    /// view, and ends the drag either way; Escape cancels it. A primary
    /// press while a session is still open means its release was lost,
    /// so the session is ended first and the press goes on as usual.
    fn drag_input(&self, entry: &TabEntry, host: &cef::BrowserHost, input: &EngineInput) -> bool {
        let scale = self.scale.get();
        let to_dip = |v: f32| (v / scale).round() as i32;
        let (width, height) = entry.view.dip_size.get();
        let inside = |x: i32, y: i32| (0..width).contains(&x) && (0..height).contains(&y);
        match input {
            EngineInput::MouseMove { x, y, modifiers } => {
                let point = (to_dip(*x), to_dip(*y));
                entry.view.last_pointer.set(point);
                let event = MouseEvent {
                    x: point.0,
                    y: point.1,
                    modifiers: input::modifier_flags(*modifiers) | self.button_flags.get(),
                };
                // Chromium's answer (`update_drag_cursor`) arrives on
                // a later message-loop turn, but the borrow is not
                // held across the calls all the same.
                let (data, allowed, entered, hotspot) = {
                    let mut drag = entry.view.drag.borrow_mut();
                    let Some(session) = drag.as_mut() else {
                        return false;
                    };
                    let entered = session.entered;
                    session.entered = inside(point.0, point.1);
                    (
                        Clone::clone(&session.data),
                        session.allowed,
                        entered,
                        session.hotspot,
                    )
                };
                if inside(point.0, point.1) {
                    if !entered {
                        let mut data = data;
                        host.drag_target_drag_enter(Some(&mut data), Some(&event), allowed);
                    }
                    host.drag_target_drag_over(Some(&event), allowed);
                } else if entered {
                    host.drag_target_drag_leave();
                    entry.view.report(|tab| EngineEvent::CursorChanged {
                        tab,
                        cursor: osmena_core::Cursor::NotAllowed,
                    });
                }
                entry
                    .view
                    .frame
                    .borrow_mut()
                    .set_drag_rect(x.round() as i32 - hotspot.0, y.round() as i32 - hotspot.1);
                entry.view.report(EngineEvent::FrameReady);
                true
            }
            EngineInput::MouseLeft => {
                let entered = {
                    let mut drag = entry.view.drag.borrow_mut();
                    let Some(session) = drag.as_mut() else {
                        return false;
                    };
                    std::mem::replace(&mut session.entered, false)
                };
                if entered {
                    host.drag_target_drag_leave();
                }
                true
            }
            EngineInput::MouseButton {
                action: ButtonAction::Up,
                button: MouseButton::Primary,
                x,
                y,
                modifiers,
            } => {
                if entry.view.drag.borrow().is_none() {
                    return false;
                }
                let point = (to_dip(*x), to_dip(*y));
                let event = MouseEvent {
                    x: point.0,
                    y: point.1,
                    modifiers: input::modifier_flags(*modifiers) | self.button_flags.get(),
                };
                self.button_flags
                    .set(self.button_flags.get() & !input::button_flag(MouseButton::Primary));
                self.end_drag(entry, host, inside(point.0, point.1).then_some(event));
                true
            }
            EngineInput::MouseButton {
                action: ButtonAction::Down,
                button: MouseButton::Primary,
                ..
            } => {
                if entry.view.drag.borrow().is_some() {
                    log::debug!("tab {}: a drag outlived its gesture", entry.view.label());
                    self.end_drag(entry, host, None);
                }
                false
            }
            EngineInput::Key(key)
                if key.state == KeyState::Down && key.key == Key::Named(NamedKey::Escape) =>
            {
                if entry.view.drag.borrow().is_none() {
                    return false;
                }
                self.end_drag(entry, host, None);
                true
            }
            _ => false,
        }
    }

    /// What `sleep::first_refusal` needs to know about `tab`, when the
    /// question is asked.
    fn sleep_reading(&self, tab: TabId) -> crate::sleep::SleepReading {
        let Some(entry) = self.tabs.get(tab) else {
            return crate::sleep::SleepReading::default();
        };
        reading_of(&self.delegate, tab, &entry.view, &entry.browser)
    }

    /// What `diagnose` reads for `view`, as plain values. A borrow taken
    /// elsewhere is named as unreadable rather than waited for, and a
    /// popup pause that cannot be read counts as open, so no concern is
    /// raised about a pause that may well have an owner.
    fn reading(&self, view: TabId) -> ViewReading {
        let Some(entry) = self.tabs.get(view) else {
            return ViewReading::default();
        };
        let state = &entry.view;
        let host = entry.browser.host();
        let mut unreadable = Vec::new();
        let standing = crate::popup_pause::standing();
        if standing.is_none() {
            unreadable.push("popup pause");
        }
        let popup_open = match standing {
            None => true,
            Some((owner, _)) => owner.is_some(),
        };
        let drag_for = match state.drag.try_borrow() {
            Ok(drag) => drag.as_ref().map(|drag| drag.started.elapsed()),
            Err(_) => {
                unreadable.push("drag session");
                None
            }
        };
        let menu_for = match state.context_menu.try_borrow() {
            Ok(menu) => menu.as_ref().map(|menu| menu.opened.elapsed()),
            Err(_) => {
                unreadable.push("menu point");
                None
            }
        };
        let media_requests = match state.media_requests.try_borrow() {
            Ok(held) => held.len(),
            Err(_) => {
                unreadable.push("media requests");
                0
            }
        };
        ViewReading {
            known: true,
            has_host: host.is_some(),
            panel: state.is_panel(),
            shown: if state.is_panel() {
                !state.hidden.get()
            } else {
                self.shown_tab.get() == Some(view)
            },
            dip_size: state.dip_size.get(),
            scale: state.scale.get(),
            focused: state.focused.get(),
            hidden: state.hidden.get(),
            debugged: state.debugged.get(),
            paused: state.paused.get(),
            popup_open,
            closing: state.closing.get(),
            drag_for,
            files_over: state.files_over.get(),
            files_quiet_for: state.files_seen.get().map(|seen| seen.elapsed()),
            menu_for,
            media_requests,
            buttons_down: input::buttons_down(self.button_flags.get()),
            unresponsive_for: state.unresponsive_since.get().map(|since| since.elapsed()),
            unresponsive_now: host.is_some_and(|host| host.is_render_process_unresponsive() != 0),
            unreadable,
        }
    }

    /// End the tab's drag: with a drop at `drop` (the pointer is over
    /// the view, and the page gets `drop` there), or cancelled. The
    /// source gets `dragend` either way, with the operation the target
    /// accepted or none. The order is CEF's: the target's calls before
    /// the source's.
    fn end_drag(&self, entry: &TabEntry, host: &cef::BrowserHost, drop: Option<MouseEvent>) {
        let Some(session) = entry.view.drag.borrow_mut().take() else {
            return;
        };
        let none = DragOperationsMask::default();
        let (x, y, operation) = match drop {
            Some(event) if session.entered => {
                host.drag_target_drop(Some(&event));
                (event.x, event.y, session.operation)
            }
            _ => {
                if session.entered {
                    host.drag_target_drag_leave();
                }
                let (x, y) = entry.view.last_pointer.get();
                (x, y, none)
            }
        };
        host.drag_source_ended_at(x, y, operation);
        host.drag_source_system_drag_ended();
        entry.view.frame.borrow_mut().hide_drag_image();
        log::debug!(
            "tab {}: drag ended at ({x}, {y}), {}",
            entry.view.label(),
            if operation == none {
                "cancelled"
            } else {
                "dropped"
            }
        );
        entry.view.report(EngineEvent::FrameReady);
        let cursor = entry.view.cursor.get();
        entry
            .view
            .report(move |tab| EngineEvent::CursorChanged { tab, cursor });
    }
}

/// What `sleep::first_refusal` needs to know about the tab `tab`, whose
/// view and browser these are. Every cell is read with `try_borrow`, and
/// one that cannot be read counts as held.
fn reading_of(
    delegate: &Rc<DelegateState>,
    tab: TabId,
    view: &ViewState,
    browser: &Browser,
) -> crate::sleep::SleepReading {
    let host = browser.host();
    crate::sleep::SleepReading {
        tab: host.is_some() && !view.is_panel() && !view.closing.get() && !view.gone.get(),
        dev_tools: host.as_ref().is_some_and(|host| host.has_dev_tools() != 0),
        debugged: view.debugged.get(),
        // A cell that cannot be read is in use: count it as held.
        dragging: view.drag.try_borrow().map_or(true, |drag| drag.is_some()),
        media_requests: view
            .media_requests
            .try_borrow()
            .map_or(1, |held| held.len()),
        unresponsive: view.unresponsive_since.get().is_some()
            || view
                .unresponsive_callback
                .try_borrow()
                .map_or(true, |held| held.is_some()),
        popups: crate::popup_pause::open_popups_of(delegate, tab),
        opener_open: view
            .opened_by()
            .is_some_and(|opener| crate::popup_pause::is_open(delegate, opener)),
        downloads: delegate.downloads_of(tab),
    }
}

/// A fresh reading of the tab `tab` of the profile of `delegate`, taken
/// in the engine's turn when its page's answer would let it sleep
/// (`DelegateState::settle_sleeps`): the view is found on the process's
/// list of views (`popup_pause::view_of`), since the turn has no host.
/// `None` when the tab has no view any more.
pub(crate) fn sleep_reading_now(
    delegate: &Rc<DelegateState>,
    tab: TabId,
) -> Option<crate::sleep::SleepReading> {
    let (view, browser) = crate::popup_pause::view_of(delegate, tab)?;
    Some(reading_of(delegate, tab, &view, &browser))
}

/// What a page may do with files dragged in from another application:
/// take a copy, or a link to them. Never a move: the files are not the
/// browser's to remove.
fn files_allowed() -> DragOperationsMask {
    use cef::sys::cef_drag_operations_mask_t as Mask;
    DragOperationsMask::from(Mask(
        Mask::DRAG_OPERATION_COPY.0 | Mask::DRAG_OPERATION_LINK.0,
    ))
}

/// Tell Chromium's drop target that `paths` came over the view at
/// `event`, unless it has been told already. The drag data names each
/// file by its path, with the file's own name to show.
fn enter_files(
    entry: &TabEntry,
    host: &cef::BrowserHost,
    paths: &[std::path::PathBuf],
    event: &MouseEvent,
) {
    // Every hover refreshes it, so silence later means the drag is over.
    entry.view.files_seen.set(Some(std::time::Instant::now()));
    if entry.view.files_over.get() {
        return;
    }
    use cef::ImplDragData;
    let Some(mut data) = cef::drag_data_create() else {
        log::warn!("tab {}: no drag data for dropped files", entry.view.label());
        return;
    };
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        data.add_file(
            Some(&CefString::from(path.to_string_lossy().as_ref())),
            Some(&CefString::from(name.as_str())),
        );
    }
    host.drag_target_drag_enter(Some(&mut data), Some(event), files_allowed());
    entry.view.files_over.set(true);
}

/// Send one step of a view's pinch (`pinch.rs`): with a round, the new
/// scale and then the script that puts the pointer's point back and
/// answers with the page's scale; without one, the script that only
/// answers. Called from the host's input and from the observer that hears
/// the answer, so it borrows the view's pinch only to note what was sent.
pub(crate) fn send_pinch(
    view: &ViewState,
    host: &cef::BrowserHost,
    ids: &dyn Fn() -> i32,
    round: Option<crate::pinch::Round>,
) {
    if let Some(round) = &round
        && !crate::devtools::set_page_scale(host, ids(), round.to)
    {
        view.pinch.borrow_mut().failed();
        return;
    }
    let script = crate::pinch::script(round.as_ref());
    match crate::devtools::evaluate(host, ids(), &script) {
        Some(sent) => view.pinch.borrow_mut().sent(sent, Instant::now()),
        None => view.pinch.borrow_mut().failed(),
    }
}

/// A touchpad's pinch on `view`: magnify by `factor` about `at`, the
/// pointer as fractions of the view. The first one registers the observer
/// that hears the answers and sends the rounds after the first.
pub(crate) fn pinch(
    view: &Rc<ViewState>,
    host: &cef::BrowserHost,
    ids: Rc<dyn Fn() -> i32>,
    factor: f64,
    at: (f64, f64),
) {
    if view.pinch_observer.borrow().is_none() {
        let mut observer = crate::delegate::PinchObserver::new(Rc::downgrade(view), ids.clone());
        *view.pinch_observer.borrow_mut() =
            host.add_dev_tools_message_observer(Some(&mut observer));
    }
    let ask = view.pinch.borrow_mut().gesture(factor, at, Instant::now());
    if ask {
        send_pinch(view, host, &*ids, None);
    }
}

impl TabHostApi for TabHost {
    /// Create a tab loading `url`.
    fn create_tab(&mut self, tab: TabId, url: Url) {
        self.sweep();
        let (width, height) = self.sizes.borrow().page();
        let scale = self.scale.get();
        let view = Rc::new(ViewState::new(
            tab,
            self.delegate.clone(),
            self.parent,
            dip_size(width, height, scale),
            scale,
            self.origin.clone(),
        ));
        view.accelerate(self.target.clone());
        let mut client = client_for(view.clone());
        let window_info = crate::delegate::windowless_info(self.parent, self.target.is_some());
        let mut settings = BrowserSettings::default();
        apply_tab_settings(&mut settings);
        let mut context = self.delegate.request_context();
        let browser = cef::browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&CefString::from(url.as_str())),
            Some(&settings),
            None,
            context.as_mut(),
        );
        match browser {
            Some(browser) => {
                self.delegate.register_view(tab, &browser);
                crate::popup_pause::track(&view, &browser);
                self.extensions.track_tab(tab, &browser, view.clone());
                self.tabs.insert(tab, TabEntry { browser, view });
            }
            None => log::error!(
                "Chromium could not create a browser for {tab:?} at {}",
                crate::logged_url(&url)
            ),
        }
    }

    /// Make the tab page content asked for: a browser at its URL, or the
    /// popup Chromium already created, which becomes `tab`. Returns false
    /// if the engine no longer holds the request.
    fn adopt_tab(&mut self, pending: PendingTab, tab: TabId) -> bool {
        match self.delegate.take_pending(pending) {
            None => false,
            Some(Pending::Url { opener, url }) => {
                self.create_tab(tab, url);
                if let Some(entry) = self.tabs.get(tab) {
                    entry.view.asked_by.set(Some(opener));
                }
                true
            }
            Some(Pending::Popup { view, browser }) => {
                // The popup was sized like its opener when it was asked
                // for; the window may have changed since.
                let (width, height) = self.sizes.borrow().page();
                let scale = self.scale.get();
                view.scale.set(scale);
                view.dip_size.set(dip_size(width, height, scale));
                if let Some(host) = browser.host() {
                    host.notify_screen_info_changed();
                    host.was_resized();
                }
                view.adopt(tab);
                self.delegate.register_view(tab, &browser);
                crate::popup_pause::track(&view, &browser);
                self.extensions.track_tab(tab, &browser, view.clone());
                self.tabs.insert(tab, TabEntry { browser, view });
                true
            }
        }
    }

    /// Close the tab's browser, and its developer tools if they are
    /// open. It finishes closing on the message loop, or once the
    /// downloads started from it have ended (`DelegateState::close_view`).
    fn close_tab(&mut self, tab: TabId) {
        if let Some(entry) = self.tabs.take(tab) {
            // A closed tab is no longer the one a panel opens beside;
            // `show` sets the next one when the window shows a tab.
            if self.shown_tab.get() == Some(tab) {
                self.shown_tab.set(None);
            }
            self.delegate.unregister_view(tab);
            self.extensions.untrack_tab(tab);
            self.delegate.forget_sleep_asks(tab);
            entry.view.closing.set(true);
            // A button pressed in this tab is released nowhere (the
            // shell delivers a release only to the tab that got the
            // press), so forget the buttons rather than stamp every
            // later move with one; a drag goes with its page.
            self.button_flags.set(0);
            // Let go of the session after its borrow: it holds CEF drag data.
            let session = entry.view.drag.borrow_mut().take();
            drop(session);
            if let Some(host) = entry.browser.host()
                && host.has_dev_tools() != 0
            {
                host.close_dev_tools();
            }
            self.delegate.close_view(entry.view, entry.browser);
        }
    }

    /// The view of a side panel: a windowless browser at `extension`'s
    /// `page`, under the id the model chose. Every other method of the
    /// host finds it under that id like a tab. It starts hidden; the shell
    /// shows it when it is the panel on screen.
    ///
    /// If the page has no address or Chromium makes no browser, the model
    /// is told the view closed (`TabClosed`), which closes the panel there.
    fn create_view(&mut self, view: TabId, extension: &str, page: &str) {
        self.sweep();
        let Some(url) = panel::page_url(extension, page) else {
            log::warn!(
                "extension {extension} has no side panel page at {}",
                crate::panel::logged_page_path(page)
            );
            self.delegate.push(EngineEvent::TabClosed(view));
            return;
        };
        let scale = self.scale.get();
        let (width, height) = self.sizes.borrow_mut().add_panel(view, scale);
        let state = Rc::new(ViewState::panel(
            view,
            self.delegate.clone(),
            self.parent,
            dip_size(width, height, scale),
            scale,
            // Its own corner on screen, the page's until the shell says
            // (`set_view_origin`).
            Rc::new(Cell::new(self.origin.get())),
            self.shown_tab.clone(),
        ));
        state.accelerate(self.target.clone());
        let mut client = client_for(state.clone());
        let window_info = crate::delegate::windowless_info(self.parent, self.target.is_some());
        let mut settings = BrowserSettings::default();
        apply_tab_settings(&mut settings);
        let mut context = self.delegate.request_context();
        let browser = cef::browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&CefString::from(url.as_str())),
            Some(&settings),
            None,
            context.as_mut(),
        );
        let Some(browser) = browser else {
            log::error!(
                "Chromium could not create a browser for side panel {view:?} at {}",
                crate::logged_url(&url)
            );
            self.sizes.borrow_mut().remove_panel(view);
            self.delegate.push(EngineEvent::TabClosed(view));
            return;
        };
        if let Some(host) = browser.host() {
            host.was_hidden(1);
        }
        // Hidden from the start, so its frame's wait starts now.
        state.note_hidden(Instant::now());
        if !self.delegate.panel_opened(view, extension, page) {
            log::warn!("side panel {view:?} of {extension} was not asked for by the engine");
        }
        log::info!("side panel {view:?}: {}", crate::logged_url(&url));
        // The page's calls name their view through `DelegateState::views`
        // (Phase 5's `asker_of`); without this the panel's calls arrive as
        // a worker's.
        self.delegate.register_view(view, &browser);
        // A panel paints, so it is on the list of views a popup widget
        // pauses (`popup_pause`). It is not a tab of the extensions'
        // table: no `track_tab` (D7).
        crate::popup_pause::track(&state, &browser);
        self.tabs.insert(
            view,
            TabEntry {
                browser,
                view: state,
            },
        );
    }

    /// The panel is shown nowhere any more: close its browser.
    fn close_view(&mut self, view: TabId) {
        self.sweep();
        self.sizes.borrow_mut().remove_panel(view);
        self.delegate.panel_gone(view);
        self.close_tab(view);
    }

    /// Where a side panel's view sits on screen (logical pixels, as
    /// `set_content_origin`), so its `<select>` lists and `screenX` are
    /// the panel's and not the page's.
    fn set_view_origin(&mut self, view: TabId, x: i32, y: i32) {
        if let Some(entry) = self.tabs.get(view)
            && entry.view.is_panel()
        {
            entry.view.origin.set((x, y));
        }
    }

    fn has_tab(&self, tab: TabId) -> bool {
        self.tabs.get(tab).is_some()
    }

    fn navigate(&self, tab: TabId, url: Url) {
        self.with(tab, |entry| {
            if let Some(frame) = entry.browser.main_frame() {
                frame.load_url(Some(&CefString::from(url.as_str())));
            }
        });
    }

    /// `location.replace` swaps the current entry for the blank page;
    /// `load_url` would add one and leave the blocked page behind Back.
    fn replace_with_blank(&self, tab: TabId) {
        self.with(tab, |entry| {
            if let Some(frame) = entry.browser.main_frame() {
                frame.execute_java_script(
                    Some(&CefString::from("location.replace('about:blank')")),
                    None,
                    0,
                );
            }
        });
    }

    fn back(&self, tab: TabId) {
        self.with(tab, |entry| {
            if entry.browser.can_go_back() != 0 {
                entry.browser.go_back();
            }
        });
    }

    fn forward(&self, tab: TabId) {
        self.with(tab, |entry| {
            if entry.browser.can_go_forward() != 0 {
                entry.browser.go_forward();
            }
        });
    }

    fn reload(&self, tab: TabId) {
        self.with(tab, |entry| entry.browser.reload());
    }

    fn stop(&self, tab: TabId) {
        self.with(tab, |entry| entry.browser.stop_load());
    }

    /// The tab is the window's visible tab: paint it, unless another
    /// tab's popup widget is holding the others (`popup_pause`), which
    /// lets it go when the widget closes.
    fn show(&self, tab: TabId) {
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        // A tab that is shown is the window's tab, which is what a side
        // panel opens tabs beside.
        if !entry.view.is_panel() {
            self.shown_tab.set(Some(tab));
        }
        entry.view.note_shown();
        let hidden = entry.view.wants_hidden();
        self.with_host(tab, |host| {
            if hidden {
                host.was_hidden(1);
            } else {
                crate::delegate::show_view(host);
            }
        });
    }

    /// The tab is behind another: stop painting it, unless an extension is
    /// debugging it (a hidden renderer answers no input, and the debugger
    /// waits on that answer; `bridge::debugger` decides).
    fn hide(&self, tab: TabId) {
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        entry.view.note_hidden(Instant::now());
        let hidden = entry.view.wants_hidden();
        log::debug!("tab {tab:?}: hidden, painting stopped = {hidden}");
        self.with_host(tab, |host| host.was_hidden(i32::from(hidden)));
    }

    /// Covered or minimised, for the window's active tab: hidden as any
    /// tab is, so its page stops rendering, but marked (`ViewState::
    /// note_covered`), so the engine keeps its frame while the cover
    /// lasts, even if it was already hidden behind another tab. Uncovered,
    /// it is shown as `show` shows it.
    fn set_covered(&self, tab: TabId, covered: bool) {
        if !covered {
            self.show(tab);
            return;
        }
        self.hide(tab);
        if let Some(entry) = self.tabs.get(tab) {
            entry.view.note_covered(Instant::now());
        }
    }

    fn set_focused(&self, tab: TabId, focused: bool) {
        log::debug!("tab {tab:?}: focus = {focused}");
        if let Some(entry) = self.tabs.get(tab) {
            set_view_focused(&entry.browser, &entry.view, tab, focused);
        }
    }

    /// Resize a view, if its size changed. A tab's size is the page area's,
    /// which all tabs of the window share; a side panel's view has its own.
    fn resize_content(&self, tab: TabId, size: PhysicalSize<u32>) {
        // A view the host does not hold is sized nowhere: the shell sizes
        // a panel's view for a frame after `create_view` refused it.
        let kind = self.tabs.get(tab).map(|entry| {
            if entry.view.is_panel() {
                ViewKind::Panel
            } else {
                ViewKind::Tab
            }
        });
        let resized = self
            .sizes
            .borrow_mut()
            .resize(tab, kind, (size.width, size.height));
        let scale = self.scale.get();
        let (width, height) = self.sizes.borrow().of(tab);
        let dip = dip_size(width, height, scale);
        match resized {
            Resized::Unchanged => return,
            Resized::Page => {
                // Every tab, hidden ones included: a hidden tab picks the
                // size up through `view_rect` when it is shown.
                for entry in self.tabs.values().filter(|e| !e.view.is_panel()) {
                    entry.view.dip_size.set(dip);
                }
            }
            Resized::Panel => {
                if let Some(entry) = self.tabs.get(tab) {
                    entry.view.dip_size.set(dip);
                }
            }
        }
        // Only the named view needs telling now.
        self.with_host(tab, |host| host.was_resized());
    }

    /// Where the page area sits on screen (logical pixels), so Chromium
    /// can place its menus and widgets.
    fn set_content_origin(&self, x: i32, y: i32) {
        self.origin.set((x, y));
    }

    fn set_hidpi(&self, scale: f32) {
        self.scale.set(scale);
        // The sizes are copied out first: CEF can call a handler inside
        // the two calls below, and nothing of the host's is borrowed then.
        let sizes: Vec<(TabId, (u32, u32))> = {
            let sizes = self.sizes.borrow();
            self.tabs
                .ids()
                .into_iter()
                .map(|id| (id, sizes.of(id)))
                .collect()
        };
        for (id, (width, height)) in sizes {
            let Some(entry) = self.tabs.get(id) else {
                continue;
            };
            entry.view.scale.set(scale);
            entry.view.dip_size.set(dip_size(width, height, scale));
            if let Some(host) = entry.browser.host() {
                host.notify_screen_info_changed();
                host.was_resized();
            }
        }
    }

    fn input(&self, tab: TabId, input: EngineInput) {
        let Some(entry) = self.tabs.get(tab) else {
            log::warn!("no engine tab for {tab:?}");
            return;
        };
        let Some(host) = entry.browser.host() else {
            return;
        };
        // A named flag: the borrow of `drag` ends here. In the condition the
        // guard of the left operand would outlive it, and `drag_input`
        // borrows the same cell mutably.
        let dragging = entry.view.drag.borrow().is_some();
        if dragging && self.drag_input(entry, &host, &input) {
            return;
        }
        let scale = self.scale.get();
        let to_dip = |v: f32| (v / scale).round() as i32;
        let mouse = |x: f32, y: f32, flags: u32| MouseEvent {
            x: to_dip(x),
            y: to_dip(y),
            modifiers: flags,
        };
        let buttons = self.button_flags.get();
        match input {
            // Files dragged in from another application: Chromium's
            // drop-target side is fed as for a drag of the page's own
            // (`drag_input`), with drag data made of the files, and no
            // drag source to tell at the end.
            EngineInput::FilesHovered {
                paths,
                x,
                y,
                modifiers,
            } => {
                let event = mouse(x, y, input::modifier_flags(modifiers));
                enter_files(entry, &host, &paths, &event);
                host.drag_target_drag_over(Some(&event), files_allowed());
            }
            EngineInput::FilesLeft => {
                entry.view.files_seen.set(None);
                if entry.view.files_over.replace(false) {
                    host.drag_target_drag_leave();
                    let cursor = entry.view.cursor.get();
                    entry
                        .view
                        .report(move |tab| EngineEvent::CursorChanged { tab, cursor });
                }
            }
            EngineInput::FilesDropped {
                paths,
                x,
                y,
                modifiers,
            } => {
                let event = mouse(x, y, input::modifier_flags(modifiers));
                // A drop the page never saw coming (let go of at once):
                // the target is entered first, as Chromium expects.
                enter_files(entry, &host, &paths, &event);
                host.drag_target_drag_over(Some(&event), files_allowed());
                host.drag_target_drop(Some(&event));
                entry.view.files_over.set(false);
                entry.view.files_seen.set(None);
                log::debug!(
                    "tab {}: {} file(s) dropped at ({}, {})",
                    entry.view.label(),
                    paths.len(),
                    event.x,
                    event.y
                );
                let cursor = entry.view.cursor.get();
                entry
                    .view
                    .report(move |tab| EngineEvent::CursorChanged { tab, cursor });
            }
            EngineInput::MouseMove { x, y, modifiers } => {
                entry.view.last_pointer.set((to_dip(x), to_dip(y)));
                let flags = input::modifier_flags(modifiers) | buttons;
                host.send_mouse_move_event(Some(&mouse(x, y, flags)), 0);
            }
            EngineInput::MouseLeft => {
                let (x, y) = entry.view.last_pointer.get();
                let event = MouseEvent {
                    x,
                    y,
                    modifiers: buttons,
                };
                host.send_mouse_move_event(Some(&event), 1);
            }
            EngineInput::MouseButton {
                action,
                button,
                x,
                y,
                modifiers,
            } => {
                let Some(kind) = button_type(button) else {
                    return;
                };
                let keys = input::modifier_flags(modifiers);
                let (count, flags) = match action {
                    ButtonAction::Down => {
                        let count = self.click_count(tab, button, x, y);
                        self.button_flags
                            .set(self.button_flags.get() | input::button_flag(button));
                        (count, keys | self.button_flags.get())
                    }
                    ButtonAction::Up => {
                        // The flags of a release still name the button.
                        let flags = keys | self.button_flags.get();
                        self.button_flags
                            .set(self.button_flags.get() & !input::button_flag(button));
                        let count = self
                            .last_click
                            .borrow()
                            .as_ref()
                            .map_or(1, |last| last.count);
                        (count, flags)
                    }
                };
                host.send_mouse_click_event(
                    Some(&mouse(x, y, flags)),
                    kind,
                    i32::from(action == ButtonAction::Up),
                    count,
                );
            }
            EngineInput::Wheel {
                dx,
                dy,
                x,
                y,
                modifiers,
            } => {
                let flags = input::modifier_flags(modifiers) | buttons;
                let (carry_x, carry_y) = self.wheel_carry.get();
                let (steps_x, carry_x) = input::wheel_steps(dx / f64::from(scale), carry_x);
                let (steps_y, carry_y) = input::wheel_steps(dy / f64::from(scale), carry_y);
                self.wheel_carry.set((carry_x, carry_y));
                if steps_x == 0 && steps_y == 0 {
                    return;
                }
                host.send_mouse_wheel_event(Some(&mouse(x, y, flags)), steps_x, steps_y);
            }
            // A touchpad's pinch: the page's own scale, about the
            // pointer (`pinch.rs`). The first one registers the observer
            // that hears the answers.
            EngineInput::Pinch { factor, x, y } => {
                let (width, height) = entry.view.dip_size.get();
                let at = (
                    f64::from(x / scale) / f64::from(width.max(1)),
                    f64::from(y / scale) / f64::from(height.max(1)),
                );
                pinch(
                    &entry.view,
                    &host,
                    self.extensions.devtools_ids(),
                    factor,
                    at,
                );
            }
            EngineInput::Key(key) => {
                // What `delegate::unhandled_key` reads the key back from,
                // should the page leave the press alone.
                if key.state == KeyState::Down {
                    entry.view.sent_keys.borrow_mut().sent(&key);
                }
                send_key(&host, &key);
            }
            EngineInput::ImeStart => {}
            EngineInput::ImePreedit(text) => {
                host.ime_set_composition(Some(&CefString::from(text.as_str())), None, None, None);
            }
            EngineInput::ImeCommit(text) => {
                // "Replace nothing" is CEF's invalid range, said out loud:
                // with no range at all the call inserted nothing.
                let nothing = cef::Range {
                    from: u32::MAX,
                    to: u32::MAX,
                };
                host.ime_commit_text(Some(&CefString::from(text.as_str())), Some(&nothing), 0);
            }
            EngineInput::ImeDismissed => host.ime_cancel_composition(),
        }
    }

    /// A click on `extension`'s toolbar action: a popup opens under the
    /// button; everything else (its side panel, or the click itself
    /// delivered to its worker) is `ExtensionManager::action_clicked`.
    fn open_extension_action(&self, tab: TabId, extension: &str, anchor: ScreenRect) {
        if let Some(url) = self.extensions.action_clicked(extension, tab) {
            self.popups
                .open(extension, &url, anchor, self.scale.get(), tab);
        }
    }

    fn close_extension_popups(&self) {
        self.popups.close_all();
    }

    /// A shortcut an extension declared, which the shell resolved after
    /// its own keymap. The action commands are a click on the toolbar
    /// button, whatever that does for this extension (popup, side
    /// panel, `action.onClicked`); any other reaches the extension's
    /// `chrome.commands.onCommand` listeners with the active tab.
    fn extension_command(&mut self, tab: TabId, extension: &str, name: &str) {
        if crate::commands::is_action_command(name) {
            let anchor = self.keyboard_anchor(tab);
            self.open_extension_action(tab, extension, anchor);
        } else {
            self.extensions.command(extension, name, tab);
        }
    }

    /// Carry out a page command for a view (`page_command` below): a
    /// choice from the page's context menu, or an editing command of
    /// the menu bar's.
    fn page_command(&self, tab: TabId, command: PageCommand) {
        let Some(entry) = self.tabs.get(tab) else {
            log::warn!("no engine tab for {tab:?}");
            return;
        };
        page_command(&entry.browser, &entry.view, tab, command);
    }

    fn context_menu_closed(&self, tab: TabId) {
        if let Some(entry) = self.tabs.get(tab) {
            // Let go of the menu after its borrow: it holds a CEF frame.
            let menu = entry.view.context_menu.borrow_mut().take();
            drop(menu);
        }
    }

    /// The user's answer to a page's request for the microphone or the
    /// camera: all that was asked for, or nothing. Chromium ignores an
    /// answer to a request the page has since abandoned.
    fn answer_media_access(&self, tab: TabId, request: u64, allow: bool) {
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let held = entry.view.media_requests.borrow_mut().remove(&request);
        let Some((callback, permissions)) = held else {
            log::debug!("media request {request} is no longer held");
            return;
        };
        if allow {
            callback.cont(permissions);
        } else {
            callback.cancel();
        }
    }

    fn ask_sleep(&self, tab: TabId) {
        use osmena_core::{SleepRefusal, SleepVerdict};
        let refuse = |why: SleepRefusal| {
            log::debug!("tab {}: stays awake, {}", tab.0, why.reason());
            self.delegate.push(EngineEvent::SleepAnswer {
                tab,
                verdict: SleepVerdict::Refused(why),
            });
        };
        if let Some(why) = crate::sleep::first_refusal(&self.sleep_reading(tab)) {
            return refuse(why);
        }
        let Some(host) = self.tabs.get(tab).and_then(|entry| entry.browser.host()) else {
            return refuse(SleepRefusal::Busy);
        };
        // Nothing the engine knows keeps it awake: ask the page about
        // sound, edited fields and whether it objects to a `beforeunload`.
        // The answer comes to the observer, is settled in the engine's
        // turn (where a yes is checked against a fresh reading), and is
        // NoAnswer after two seconds. A question still pending for the tab
        // is dropped (`DelegateState::begin_sleep_ask`).
        let id = self.extensions.devtools_id();
        let mut observer = crate::delegate::SleepObserver::new(Rc::downgrade(&self.delegate));
        let registration = host.add_dev_tools_message_observer(Some(&mut observer));
        self.delegate
            .begin_sleep_ask(id, tab, Instant::now(), registration);
        match crate::devtools::evaluate(&host, id, crate::sleep::SCRIPT) {
            Some(sent) if sent == id => {}
            // The id comes from a counter that never hands out a number
            // CEF gives its own messages (`Hub::next_devtools_id` with a
            // bridge, `ExtensionManager::devtools_id` without one), so CEF
            // keeps it and this arm does not run. If CEF sends it under
            // another number anyway, the question moves to that number; if
            // a question is already waiting under it, both end `NoAnswer`
            // and any answer under that number is dropped
            // (`DelegateState::renumber_sleep_ask`).
            Some(sent) => {
                log::warn!("tab {}: CEF replaced message id {id} with {sent}", tab.0);
                self.delegate.renumber_sleep_ask(id, sent);
            }
            None => self.delegate.fail_sleep_ask(id),
        }
    }

    /// The user's answer to the "not responding" bar: go on waiting for
    /// the page (Chromium asks again in 15 s if it still does not
    /// answer), or end its renderer, which Chromium then reports as
    /// terminated and the model shows as a crashed tab.
    fn end_unresponsive(&self, view: TabId, stop: bool) {
        let Some(entry) = self.tabs.get(view) else {
            return;
        };
        let callback = entry.view.unresponsive_callback.borrow_mut().take();
        let Some(callback) = callback else {
            log::debug!("{view:?}: no unresponsive renderer is waited on");
            return;
        };
        if stop {
            log::info!(
                "tab {}: ending its renderer, which did not answer",
                entry.view.label()
            );
            callback.terminate();
        } else {
            entry.view.unresponsive_since.set(None);
            callback.wait();
        }
    }

    /// What the engine holds for `view` that bears on its input and its
    /// painting. Called when a snapshot is taken, never per frame.
    fn diagnose(&self, view: TabId) -> Vec<Fact> {
        facts::view_facts(&self.reading(view))
    }

    /// Let go of every hold on `view`'s pointer and keys: the buttons
    /// believed down, a drag, hovering files, a menu point, the pause
    /// of the other views. Safe for a view with nothing held, a panel's
    /// view, and a view whose renderer is gone: each part is let go of
    /// only if it is held.
    fn reset_input(&self, view: TabId) {
        // The buttons are the host's, whichever view is named.
        self.button_flags.set(0);
        crate::popup_pause::release_all();
        let Some(entry) = self.tabs.get(view) else {
            return;
        };
        match entry
            .view
            .context_menu
            .try_borrow_mut()
            .map(|mut menu| menu.take())
        {
            Ok(menu) => drop(menu),
            Err(_) => log::warn!(
                "tab {}: the context menu is in use, so it is not let go of",
                entry.view.label()
            ),
        }
        let files = entry.view.files_over.replace(false);
        entry.view.files_seen.set(None);
        let Some(host) = entry.browser.host() else {
            return;
        };
        // A cancelled drag, with the `dragend` Blink waits for.
        self.end_drag(entry, &host, None);
        if files {
            host.drag_target_drag_leave();
        }
        // Blink lets go of a capture it believes it has.
        host.send_capture_lost_event();
        log::info!("tab {}: input reset", entry.view.label());
    }

    /// Chromium's find-in-page: it highlights every match, selects and
    /// scrolls to the active one, and reports through the find handler.
    fn find(&self, tab: TabId, text: &str, forward: bool, match_case: bool, find_next: bool) {
        self.with_host(tab, |host| {
            host.find(
                Some(&CefString::from(text)),
                i32::from(forward),
                i32::from(match_case),
                i32::from(find_next),
            );
        });
    }

    fn stop_finding(&self, tab: TabId, clear_selection: bool) {
        self.with_host(tab, |host| host.stop_finding(i32::from(clear_selection)));
    }

    fn start_download(&self, tab: TabId, url: Url) {
        self.with_host(tab, |host| {
            host.start_download(Some(&CefString::from(url.as_str())));
        });
    }

    /// Chromium's zoom level is logarithmic: each unit is a factor of
    /// 1.2, so 120% is level 1 and 100% level 0.
    fn set_zoom(&self, tab: TabId, percent: u16) {
        let level = (f64::from(percent) / 100.0).ln() / 1.2f64.ln();
        self.with_host(tab, |host| host.set_zoom_level(level));
    }

    /// The tab's latest frame, if it painted one yet: a blit of its
    /// pixels on the GPU where they are kept there, else the pixels.
    fn paint_page(&self, tab: TabId, sink: &mut dyn FnMut(PagePaint<'_>)) {
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        if let Some(accel) = entry.view.accel.borrow_mut().as_mut() {
            let frame = entry.view.frame.borrow();
            if let Some(blit) = accel.blit(frame.popup_place(), frame.drag_image()) {
                sink(PagePaint::Blit(blit));
            }
            return;
        }
        let mut frame = entry.view.frame.borrow_mut();
        if frame.is_empty() {
            return;
        }
        let (width, height) = frame.size();
        let fresh = frame.take_dirty();
        let dirty = frame.dirty_rects().to_vec();
        let pixels = frame.pixels();
        sink(PagePaint::Frame(FrameRef {
            width,
            height,
            bgra: pixels,
            fresh,
            dirty: &dirty,
        }));
    }
}

impl Drop for TabHost {
    /// A window that closes takes its panels with it. A panel that is
    /// gone already (`sweep`) is dropped without a call: its browser is
    /// past `on_before_close`, or on its way there.
    fn drop(&mut self) {
        self.sweep();
        for view in self.tabs.ids() {
            self.delegate.panel_gone(view);
            self.close_tab(view);
        }
    }
}

/// The view has the keyboard, or has it no longer, as the shell says
/// (`TabHost::set_focused`).
pub(crate) fn set_view_focused(browser: &Browser, view: &ViewState, tab: TabId, focused: bool) {
    view.focused.set(focused);
    // The last focused *tab* stands as the opener of tabs Chromium
    // opens on its own; a side panel is none.
    if focused && !view.is_panel() {
        view.delegate.set_last_focused(tab, browser);
    }
    if let Some(host) = browser.host() {
        host.set_focus(i32::from(focused));
    }
}

/// Send a view one key event of the shell's, as the CEF events it
/// stands for (`input::key_events`).
fn send_key(host: &cef::BrowserHost, key: &KeyInput) {
    for spec in input::key_events(key) {
        let event = KeyEvent {
            type_: match spec.kind {
                KeyEventKind::RawKeyDown => KeyEventType::RAWKEYDOWN,
                KeyEventKind::KeyUp => KeyEventType::KEYUP,
                KeyEventKind::Char => KeyEventType::CHAR,
            },
            modifiers: spec.modifiers,
            windows_key_code: spec.windows_key_code,
            native_key_code: spec.native_key_code,
            is_system_key: 0,
            character: spec.character,
            unmodified_character: spec.unmodified_character,
            focus_on_editable_field: 0,
            ..KeyEvent::default()
        };
        host.send_key_event(Some(&event));
    }
}

/// Carry out a page command for a view: a choice from the page's
/// context menu, or an editing command of the menu bar's.
///
/// A choice from the context menu is for the frame the menu was opened
/// in (the editing commands) or for the browser host's tools at the
/// point it was opened (the rest).
///
/// With no menu open the command is the macOS menu bar's, which took
/// its key equivalent (Cmd+Z and the rest) before the window saw the
/// key. The view is then sent that key (`input::key_for_command`), so
/// the page's own handler runs first, as it does for every other key: a
/// page with an undo of its own (an editor that keeps its own history)
/// must get the key and not Chromium's undo underneath it. A page that
/// leaves the key alone has the command carried out on its focused
/// frame by `delegate::unhandled_key`, once. A view without the
/// keyboard, a command with no key (Delete) and every other platform
/// get the command on the focused frame directly.
pub(crate) fn page_command(
    browser: &Browser,
    view: &Rc<ViewState>,
    tab: TabId,
    command: PageCommand,
) {
    let Some(host) = browser.host() else {
        return;
    };
    // The menu's point and frame are copied out; the borrow ends here, so
    // no CEF call below runs under it (a closed menu would need it).
    let (point, menu_frame, from_menu) = {
        let menu = view.context_menu.borrow();
        let point = menu.as_ref().map(|m| (m.x, m.y));
        let frame = menu.as_ref().and_then(|m| m.frame.clone());
        (point, frame, menu.is_some())
    };
    let press = input::key_for_command(
        &command,
        from_menu,
        view.focused.get(),
        cfg!(target_os = "macos"),
    );
    if let Some(press) = press {
        log::debug!(
            "tab {}: {} sent as its key",
            view.label(),
            osmena_core::diagnostics::variant_name(&command)
        );
        let release = KeyInput {
            state: KeyState::Up,
            ..press.clone()
        };
        send_key(&host, &press);
        send_key(&host, &release);
        return;
    }
    // The menu's frame; with no menu, the frame that has the focus,
    // which is where an editing command belongs.
    let frame = menu_frame
        .or_else(|| browser.focused_frame())
        .or_else(|| browser.main_frame());
    let Some(frame) = frame else {
        return;
    };
    let cef_text = |s: &str| CefString::from(s);
    match command {
        PageCommand::Undo => frame.undo(),
        PageCommand::Redo => frame.redo(),
        PageCommand::Cut => frame.cut(),
        PageCommand::Copy => frame.copy(),
        PageCommand::Paste => frame.paste(),
        PageCommand::PasteAsPlainText => frame.paste_and_match_style(),
        PageCommand::Delete => frame.del(),
        PageCommand::SelectAll => frame.select_all(),
        PageCommand::ReplaceMisspelling(word) => {
            host.replace_misspelling(Some(&cef_text(&word)));
        }
        PageCommand::AddToDictionary(word) => {
            host.add_word_to_dictionary(Some(&cef_text(&word)));
        }
        PageCommand::Save(url) => host.start_download(Some(&cef_text(url.as_str()))),
        PageCommand::CopyImage(url) => {
            let mut callback = ClipboardImageCallback::new(view.clone());
            host.download_image(Some(&cef_text(url.as_str())), 0, 0, 0, Some(&mut callback));
        }
        PageCommand::SetMediaLoop(on) => set_media_property(&frame, point, "loop", on),
        PageCommand::SetMediaControls(on) => {
            set_media_property(&frame, point, "controls", on);
        }
        PageCommand::Print => host.print(),
        PageCommand::ViewSource => {
            // Chromium renders `view-source:` pages in any browser;
            // CEF's own `ViewSource` would open a text editor instead.
            let url = CefString::from(&frame.url()).to_string();
            match Url::parse(&format!("view-source:{url}")) {
                Ok(source) => view.delegate.request_tab(tab, source, false),
                Err(e) => log::warn!(
                    "cannot view the source of {}: {e}",
                    crate::logged_address(&url)
                ),
            }
        }
        PageCommand::Inspect => devtools::open(&view.delegate, &host, point),
    }
}

/// Set `property` (`loop`, `controls`) of the media element at `point`
/// (logical pixels from the view's top left) in `frame`. Chromium does
/// this for its own menu inside the renderer; CEF exposes no way in, so
/// the page's script does it. The point is the view's; a media element
/// in a sub-frame whose origin differs is missed.
fn set_media_property(frame: &CefFrame, point: Option<(i32, i32)>, property: &str, on: bool) {
    let Some((x, y)) = point else {
        return;
    };
    let script = format!(
        "(function(x,y){{var e=document.elementFromPoint(x,y);\
         while(e&&!(e instanceof HTMLMediaElement))e=e.parentElement;\
         if(e)e.{property}={on};}})({x},{y})"
    );
    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
}

/// Whether a press of `button` at (`x`, `y`) in `view`, at `now`, continues
/// the click `prev`: the same view, button, close in time and space.
fn continues_click(
    prev: &LastClick,
    view: TabId,
    button: MouseButton,
    x: f32,
    y: f32,
    now: Instant,
) -> bool {
    prev.view == view
        && prev.button == button
        && now.duration_since(prev.at) <= MULTI_CLICK_TIME
        && (prev.x - x).abs() <= MULTI_CLICK_DISTANCE
        && (prev.y - y).abs() <= MULTI_CLICK_DISTANCE
}

fn button_type(button: MouseButton) -> Option<MouseButtonType> {
    match button {
        MouseButton::Primary => Some(MouseButtonType::LEFT),
        MouseButton::Secondary => Some(MouseButtonType::RIGHT),
        MouseButton::Auxiliary => Some(MouseButtonType::MIDDLE),
        MouseButton::Back | MouseButton::Forward | MouseButton::Other(_) => None,
    }
}

#[cfg(target_os = "windows")]
fn native_handle(handle: RawWindowHandle) -> Result<cef::sys::cef_window_handle_t, EngineError> {
    match handle {
        RawWindowHandle::Win32(h) => Ok(cef::sys::HWND(h.hwnd.get() as *mut _)),
        other => Err(EngineError(format!(
            "unsupported window handle for Chromium: {other:?}"
        ))),
    }
}

#[cfg(target_os = "macos")]
fn native_handle(handle: RawWindowHandle) -> Result<cef::sys::cef_window_handle_t, EngineError> {
    match handle {
        RawWindowHandle::AppKit(h) => Ok(h.ns_view.as_ptr().cast()),
        other => Err(EngineError(format!(
            "unsupported window handle for Chromium: {other:?}"
        ))),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn native_handle(_handle: RawWindowHandle) -> Result<cef::sys::cef_window_handle_t, EngineError> {
    Err(EngineError(
        "Nautilus runs on Windows and macOS only".to_string(),
    ))
}

/// The side of the square the keyboard's popup anchor stands for,
/// logical pixels: a toolbar button's.
const KEYBOARD_ANCHOR: i32 = 32;

/// A zero-height rectangle on the top edge of a page area, at its right
/// end, in physical screen pixels: `origin` is the area's top left on
/// screen and `width` its width, both logical.
fn keyboard_anchor(origin: (i32, i32), width: i32, scale: f32) -> ScreenRect {
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let side = KEYBOARD_ANCHOR.min(width.max(0));
    ScreenRect {
        x: px(origin.0 + width - side),
        y: px(origin.1),
        width: px(side),
        height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboards_popup_anchor_is_the_page_areas_top_right_corner() {
        // A page area 1000 points wide whose top left is at (100, 80)
        // on a 2x display.
        assert_eq!(
            keyboard_anchor((100, 80), 1000, 2.0),
            ScreenRect {
                x: 2136,
                y: 160,
                width: 64,
                height: 0
            }
        );
        // A view narrower than a button: the whole width.
        assert_eq!(
            keyboard_anchor((0, 0), 20, 1.0),
            ScreenRect {
                x: 0,
                y: 0,
                width: 20,
                height: 0
            }
        );
    }

    fn press(view: u64, at: Instant, x: f32, y: f32) -> LastClick {
        LastClick {
            view: TabId(view),
            at,
            button: MouseButton::Primary,
            x,
            y,
            count: 1,
        }
    }

    #[test]
    fn a_press_in_the_same_view_continues_the_click() {
        let start = Instant::now();
        let prev = press(1, start, 10.0, 10.0);
        let later = start + Duration::from_millis(100);
        assert!(continues_click(
            &prev,
            TabId(1),
            MouseButton::Primary,
            10.0,
            10.0,
            later
        ));
    }

    #[test]
    fn a_press_at_the_same_point_of_another_view_starts_a_new_click() {
        let start = Instant::now();
        let prev = press(1, start, 10.0, 10.0);
        let later = start + Duration::from_millis(100);
        assert!(!continues_click(
            &prev,
            TabId(2),
            MouseButton::Primary,
            10.0,
            10.0,
            later
        ));
    }

    #[test]
    fn a_press_late_far_or_with_another_button_starts_a_new_click() {
        let start = Instant::now();
        let prev = press(1, start, 10.0, 10.0);
        let late = start + MULTI_CLICK_TIME + Duration::from_millis(1);
        assert!(!continues_click(
            &prev,
            TabId(1),
            MouseButton::Primary,
            10.0,
            10.0,
            late
        ));
        let far = 10.0 + MULTI_CLICK_DISTANCE + 1.0;
        assert!(!continues_click(
            &prev,
            TabId(1),
            MouseButton::Primary,
            far,
            10.0,
            start
        ));
        assert!(!continues_click(
            &prev,
            TabId(1),
            MouseButton::Secondary,
            10.0,
            10.0,
            start
        ));
    }
}
