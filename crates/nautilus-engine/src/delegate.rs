//! CEF handler callbacks become [`EngineEvent`]s keyed by core tab ids.
//!
//! Every tab has its own `Client` whose handlers share that tab's
//! [`ViewState`], so a callback knows its tab without any id mapping. All
//! callbacks arrive on the main thread from inside `do_message_loop_work`
//! (CEF's UI thread is the thread that initialised it when the message
//! pump is external), so plain `RefCell`s suffice.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use cef::rc::Rc as _;
use cef::{
    BeforeDownloadCallback, Browser, CefString, CefStringList, CefStringUserfree, Client,
    ContextMenuHandler, ContextMenuMediaType, ContextMenuParams, CursorInfo, CursorType,
    DevToolsMessageObserver, DialogHandler, DisplayHandler, DownloadHandler, DownloadImageCallback,
    DownloadItem, DownloadItemCallback, DragData, DragOperationsMask, Errorcode,
    FileDialogCallback, FileDialogMode, FindHandler, Frame as CefFrame, Image,
    ImplBeforeDownloadCallback, ImplBinaryValue, ImplBrowser, ImplBrowserHost, ImplClient,
    ImplContextMenuHandler, ImplContextMenuParams, ImplDevToolsMessageObserver, ImplDialogHandler,
    ImplDisplayHandler, ImplDownloadHandler, ImplDownloadImageCallback, ImplDownloadItem,
    ImplDragData, ImplFileDialogCallback, ImplFindHandler, ImplFrame, ImplImage,
    ImplJsdialogCallback, ImplJsdialogHandler, ImplKeyboardHandler, ImplLifeSpanHandler,
    ImplLoadHandler, ImplMediaAccessCallback, ImplPermissionHandler, ImplRenderHandler,
    ImplRequest, ImplRequestContext, ImplRequestHandler, ImplRunContextMenuCallback,
    JsdialogCallback, JsdialogHandler, JsdialogType, KeyEvent, KeyEventType, KeyboardHandler,
    LifeSpanHandler, LoadHandler, LogSeverity, MediaAccessCallback, MenuModel, PaintElementType,
    PermissionHandler, ProcessId, ProcessMessage, Rect, Registration, RenderHandler, Request,
    RequestContext, RequestHandler, RunContextMenuCallback, ScreenInfo, TerminationStatus,
    TransitionType, UnresponsiveProcessCallback, WindowOpenDisposition, WrapClient,
    WrapContextMenuHandler, WrapDevToolsMessageObserver, WrapDialogHandler, WrapDisplayHandler,
    WrapDownloadHandler, WrapDownloadImageCallback, WrapFindHandler, WrapJsdialogHandler,
    WrapKeyboardHandler, WrapLifeSpanHandler, WrapLoadHandler, WrapPermissionHandler,
    WrapRenderHandler, WrapRequestHandler, wrap_client, wrap_context_menu_handler,
    wrap_dev_tools_message_observer, wrap_dialog_handler, wrap_display_handler,
    wrap_download_handler, wrap_download_image_callback, wrap_find_handler, wrap_jsdialog_handler,
    wrap_keyboard_handler, wrap_life_span_handler, wrap_load_handler, wrap_permission_handler,
    wrap_render_handler, wrap_request_handler,
};
use osmena_core::{
    BlockedSites, Cursor, DownloadPolicy, DownloadReport, DownloadState, EditState, EngineEvent,
    ExtensionReply, ExtensionRequest, ExtensionSource, LoadFailure, LoadFailureKind, LoadState,
    Media, MediaKind, MediaRequest, Misspelling, PageContext, PendingTab, RgbaImage, SleepRefusal,
    SleepVerdict, TabId,
};
use url::Url;

use osmena_engine::PixelRect;

#[cfg(any(windows, target_os = "macos"))]
use crate::accel::{AccelFrame, GlTarget};
use crate::bridge::side_panel::SidePanelStore;
use crate::extensions::ExtensionManager;
use crate::frame::Frame;
use crate::input;
use crate::panel::{PanelNotice, PanelRegistry, panel_reports, screen_point};
use crate::popup_pause;
use crate::store::StoreRequest;

/// A CEF dirty rectangle as the shell's; `None` if it is not a
/// rectangle of pixels at all (a negative edge or size).
fn pixel_rect(rect: &Rect) -> Option<PixelRect> {
    Some(PixelRect {
        x: u32::try_from(rect.x).ok()?,
        y: u32::try_from(rect.y).ok()?,
        width: u32::try_from(rect.width).ok()?,
        height: u32::try_from(rect.height).ok()?,
    })
}

/// The native cursor handle `on_cursor_change` receives. The `cef` crate's
/// generated handler signature names `CursorHandle` on Windows and Linux
/// but a bare pointer on macOS, and the implementation must match exactly.
#[cfg(target_os = "macos")]
type NativeCursor = *mut u8;
#[cfg(not(target_os = "macos"))]
type NativeCursor = cef::CursorHandle;

/// Set in the token of every `ExtensionRequest` the engine makes for
/// itself (an action click that opens a panel, a disabled panel
/// closing): no extension call waits for those replies. The bridge's
/// own tokens count up from zero and never reach this bit.
pub(crate) const ENGINE_TOKEN: u64 = 1 << 63;

/// How long a view stays hidden before its frame is let go: long
/// enough that flipping between two tabs never repaints from nothing.
pub(crate) const FRAME_RELEASE_AFTER: Duration = Duration::from_secs(30);

/// A question to a tab's page about its sleep, not yet answered.
struct SleepAsk {
    tab: TabId,
    started: Instant,
    /// The DevTools observer that hears the answer; `None` in tests.
    observer: Option<Registration>,
}

/// Shared by every tab of one profile: the event queue and the tabs page
/// content asked for.
#[derive(Default)]
pub(crate) struct DelegateState {
    events: RefCell<VecDeque<EngineEvent>>,
    /// The profile's request context (its cookies, storage, cache and
    /// extensions), which every browser of the profile is created in.
    /// `None` for the default profile, whose context is Chromium's
    /// global one.
    context: RefCell<Option<RequestContext>>,
    /// Tabs page content asked for (`window.open`, middle-click), held
    /// until the model adopts them.
    pending: RefCell<HashMap<PendingTab, Pending>>,
    next_pending: Cell<u64>,
    /// Browsers created and not yet destroyed (`on_after_created` to
    /// `on_before_close`); CEF may only shut down at zero.
    live_browsers: Cell<usize>,
    /// The tab focused last, which stands as the opener of a tab that
    /// Chromium opens on its own (an extension's `chrome.tabs.create`).
    last_focused: Cell<Option<TabId>>,
    /// That tab's browser, whose visible window owns the dialogs the
    /// engine shows the user.
    focused_browser: RefCell<Option<Browser>>,
    /// The directory the next folder dialog is answered with, whichever
    /// browser Chromium routes it to (the extension manager's `loadUnpacked`
    /// opens one; CEF does not always attribute it to that browser).
    dialog_answer: RefCell<Option<PathBuf>>,
    /// The extension manager, for what store pages ask (`store.rs`); it
    /// holds this state, hence weak.
    extensions: RefCell<Weak<ExtensionManager>>,
    /// Where downloads go, as the shell last said; `None` until it does
    /// (a download before then asks where to save).
    download_policy: RefCell<Option<DownloadPolicy>>,
    /// The callback that cancels, pauses or resumes each download that
    /// is going, by Chromium's id for it.
    downloads: RefCell<HashMap<u32, DownloadItemCallback>>,
    /// The tab each running download was started from, by Chromium's
    /// download id: a tab with one is not put to sleep.
    download_tabs: RefCell<HashMap<u32, TabId>>,
    /// Closed views whose downloads are still going, with their browsers
    /// (`close_view`): Chromium's side of a download ends with the browser
    /// it was started from, so the browser goes when the last one ends.
    lingering: RefCell<Vec<(Rc<ViewState>, Browser)>>,
    /// Sleep questions in flight, by DevTools message id.
    sleep_asks: RefCell<HashMap<i32, SleepAsk>>,
    /// Their results as the observers heard them, for the next turn.
    sleep_results: RefCell<Vec<(i32, bool, Vec<u8>)>>,
    /// Observers no longer needed, dropped a turn later and never inside
    /// their own callback.
    sleep_spent: RefCell<Vec<Registration>>,
    /// The sites the profile blocks, as the shell last said; a
    /// main-frame navigation to one is cancelled in `on_before_browse`.
    blocked: RefCell<BlockedSites>,
    /// The id of the next request for the microphone or the camera.
    next_media_request: Cell<u64>,
    /// The side panels that have a view, and the requests that will
    /// make one (`panel.rs`).
    pub(crate) panels: RefCell<PanelRegistry>,
    /// Panels opened and closed since the extensions were last told.
    panel_notices: RefCell<Vec<PanelNotice>>,
    /// The next token of a request the engine makes for itself.
    next_engine_token: Cell<u64>,
    /// Each tab's browser, by the model's id, with CEF's identifier for it
    /// (kept so a page's browser can be matched without asking CEF under
    /// the borrow): for the screenshot `tabs.captureVisibleTab` takes, and
    /// to tell which view a page that calls the bridge is in.
    views: RefCell<HashMap<TabId, (std::os::raw::c_int, Browser)>>,
    /// Each open action popup's browser, by CEF's identifier, with the tab
    /// that was active when it opened (which names its window).
    popups_over: RefCell<HashMap<std::os::raw::c_int, TabId>>,
    /// The bridge's hub; the engine owns it, hence weak.
    #[cfg(any(windows, target_os = "macos"))]
    hub: RefCell<Weak<crate::bridge::hub::Hub>>,
    /// The lane extension pages call the bridge on (`bridge/pages.rs`).
    #[cfg(any(windows, target_os = "macos"))]
    page_lane: RefCell<Option<Rc<crate::bridge::pages::PageLane>>>,
    /// Every extension's side panel options and behaviour
    /// (`bridge::side_panel`).
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) side_panels: RefCell<SidePanelStore>,
    /// Where the panel behaviours are written, once the engine said.
    #[cfg(any(windows, target_os = "macos"))]
    side_panel_file: RefCell<Option<PathBuf>>,
}

impl DelegateState {
    /// Ask the model for something no extension call waits on.
    pub(crate) fn request_of_engine(&self, extension: &str, request: ExtensionRequest) {
        let token = ENGINE_TOKEN | self.next_engine_token.get();
        self.next_engine_token.set(self.next_engine_token.get() + 1);
        self.note_request(token, extension, &request);
        self.push(EngineEvent::ExtensionRequest {
            token,
            extension: extension.to_string(),
            request,
        });
    }

    /// Every `ExtensionRequest` passes here on its way to the model, so
    /// that a panel about to open is expected by the time its view is
    /// asked for.
    pub(crate) fn note_request(&self, token: u64, extension: &str, request: &ExtensionRequest) {
        self.panels.borrow_mut().expect(token, extension, request);
    }

    /// Every reply passes here first. Returns true when the request was
    /// the engine's own, which nobody else waits for.
    pub(crate) fn note_reply(&self, token: u64, reply: &ExtensionReply) -> bool {
        self.panels.borrow_mut().settle(token);
        if token & ENGINE_TOKEN == 0 {
            return false;
        }
        if let ExtensionReply::Refused(why) = reply {
            log::warn!("the model refused a side panel request of the engine: {why}");
        }
        true
    }

    /// `create_view` made the view of the panel the model asked for.
    /// False if no request of the engine's was waiting for it.
    pub(crate) fn panel_opened(&self, view: TabId, extension: &str, page: &str) -> bool {
        let bound = self.panels.borrow_mut().bind(view, extension, page);
        match bound {
            Some(open) => {
                self.panel_notices
                    .borrow_mut()
                    .push(PanelNotice::Opened(open));
                true
            }
            None => false,
        }
    }

    /// The panel's view is closing or closed. Nothing happens twice.
    pub(crate) fn panel_gone(&self, view: TabId) {
        let removed = self.panels.borrow_mut().remove(view);
        if let Some(open) = removed {
            self.panel_notices
                .borrow_mut()
                .push(PanelNotice::Closed(open));
        }
    }

    pub(crate) fn take_panel_notices(&self) -> Vec<PanelNotice> {
        self.panel_notices.take()
    }

    pub(crate) fn drain(&self) -> Vec<EngineEvent> {
        self.events.borrow_mut().drain(..).collect()
    }

    pub(crate) fn push(&self, event: EngineEvent) {
        self.events.borrow_mut().push_back(event);
    }

    /// A download changed: `running` while it is in progress or paused.
    pub(crate) fn note_download(&self, id: u32, tab: Option<TabId>, running: bool) {
        let mut tabs = self.download_tabs.borrow_mut();
        match tab {
            Some(tab) if running => {
                tabs.insert(id, tab);
            }
            _ => {
                tabs.remove(&id);
            }
        }
    }

    /// Close `view`'s browser: at once, or, while a download it started is
    /// still going, when that ends (`sweep_lingering`). CEF aborts every
    /// request of a browser that is destroyed, a download's among them, so
    /// until then the browser stays, hidden, muted and silent to the model,
    /// with its page unloaded: only the download outlives the tab.
    pub(crate) fn close_view(&self, view: Rc<ViewState>, browser: Browser) {
        view.closing.set(true);
        let Some(host) = browser.host() else {
            return;
        };
        if !view.downloading() {
            host.close_browser(1);
            return;
        }
        log::info!(
            "tab {}: closed; its browser stays until its download ends",
            view.label()
        );
        view.linger();
        host.set_audio_muted(1);
        host.was_hidden(1);
        if view.paged.get()
            && let Some(frame) = browser.main_frame()
        {
            frame.load_url(Some(&CefString::from("about:blank")));
        }
        self.lingering.borrow_mut().push((view, browser));
    }

    /// Close the browsers that stayed for a download that has ended. Called
    /// on the engine's turn, never from a CEF callback.
    pub(crate) fn sweep_lingering(&self) {
        self.close_lingering(|view| !view.downloading());
    }

    /// The profile is closing: its downloads end with it.
    pub(crate) fn end_lingering(&self) {
        self.close_lingering(|_| true);
    }

    fn close_lingering(&self, done: impl Fn(&ViewState) -> bool) {
        let ended: Vec<(Rc<ViewState>, Browser)> = self
            .lingering
            .borrow_mut()
            .extract_if(.., |(view, _)| done(view))
            .collect();
        for (_, browser) in ended {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
    }

    /// How many downloads started from `tab` are still going.
    pub(crate) fn downloads_of(&self, tab: TabId) -> usize {
        self.download_tabs
            .borrow()
            .values()
            .filter(|owner| **owner == tab)
            .count()
    }

    /// A sleep question for `tab` is about to be sent under `id`.
    /// Recorded before the call: CEF can answer inside it.
    ///
    /// One question per tab is in flight. A question still pending for
    /// `tab` is dropped first, with nobody told: the model asks again only
    /// once it has ended its own earlier ask (a show or a navigation clears
    /// `Tab::asking_sleep`), so it waits for one answer, the new
    /// question's. Answering the old one, even `NoAnswer`, would clear the
    /// new ask's flag in the model and make it ignore the new answer; and
    /// a result the old one's page gives, from before the show or the
    /// navigation, must not count as the new one's. Its result, waiting
    /// or late, is dropped with it (`sleep_answered` notes only results
    /// under an id still asked).
    pub(crate) fn begin_sleep_ask(
        &self,
        id: i32,
        tab: TabId,
        now: Instant,
        observer: Option<Registration>,
    ) {
        let older: Vec<(i32, SleepAsk)> = {
            let mut asks = self.sleep_asks.borrow_mut();
            let ids: Vec<i32> = asks
                .iter()
                .filter(|(_, ask)| ask.tab == tab)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| asks.remove(&id).map(|ask| (id, ask)))
                .collect()
        };
        if !older.is_empty() {
            self.sleep_results
                .borrow_mut()
                .retain(|(id, _, _)| !older.iter().any(|(old, _)| old == id));
            let mut spent = self.sleep_spent.borrow_mut();
            spent.extend(older.into_iter().filter_map(|(_, ask)| ask.observer));
        }
        self.sleep_asks.borrow_mut().insert(
            id,
            SleepAsk {
                tab,
                started: now,
                observer,
            },
        );
    }

    /// CEF sent the question under another id than the one asked for: it
    /// moves to `to`. When a question is already under `to`, an answer
    /// under that number could be either tab's page's, so both questions
    /// end as no answer and both tabs stay awake; nothing is left under
    /// `to`, an answer already waiting under it is dropped, and so is any
    /// that comes later. An unknown `from`, or `to` equal to it, changes
    /// nothing.
    pub(crate) fn renumber_sleep_ask(&self, from: i32, to: i32) {
        if from == to {
            return;
        }
        let collided = {
            let mut asks = self.sleep_asks.borrow_mut();
            let Some(ask) = asks.remove(&from) else {
                return;
            };
            match asks.remove(&to) {
                None => {
                    asks.insert(to, ask);
                    return;
                }
                Some(other) => [ask, other],
            }
        };
        self.sleep_results
            .borrow_mut()
            .retain(|(id, _, _)| *id != to);
        for ask in collided {
            self.end_sleep_ask(ask, SleepVerdict::Refused(SleepRefusal::NoAnswer));
        }
    }

    /// The question could not be sent: the tab stays awake.
    pub(crate) fn fail_sleep_ask(&self, id: i32) {
        let ask = self.sleep_asks.borrow_mut().remove(&id);
        if let Some(ask) = ask {
            self.end_sleep_ask(ask, SleepVerdict::Refused(SleepRefusal::NoAnswer));
        }
    }

    /// The tab is closing: its questions end with nobody to tell.
    pub(crate) fn forget_sleep_asks(&self, tab: TabId) {
        let mut asks = self.sleep_asks.borrow_mut();
        let ids: Vec<i32> = asks
            .iter()
            .filter(|(_, ask)| ask.tab == tab)
            .map(|(id, _)| *id)
            .collect();
        let mut spent = self.sleep_spent.borrow_mut();
        for id in ids {
            if let Some(observer) = asks.remove(&id).and_then(|ask| ask.observer) {
                spent.push(observer);
            }
        }
    }

    /// A DevTools result arrived on a browser with a question in flight.
    /// Called from the observer's callback, so it only notes the result:
    /// every observer on a browser hears every result, and one that is
    /// not a question's is dropped here.
    pub(crate) fn sleep_answered(&self, id: i32, success: bool, result: &[u8]) {
        if self.sleep_asks.borrow().contains_key(&id) {
            self.sleep_results
                .borrow_mut()
                .push((id, success, result.to_vec()));
        }
    }

    /// Whether any sleep question is waiting for its answer or its time.
    pub(crate) fn sleeps_pending(&self) -> bool {
        !self.sleep_asks.borrow().is_empty()
    }

    /// The engine's turn: answer the questions whose result is in, and
    /// those that have waited `sleep::SLEEP_WAIT`.
    ///
    /// A page's answer that would let its tab sleep is checked against a
    /// fresh reading first: `reread` is asked for the tab's reading now
    /// (`host::sleep_reading_now` in the engine), and what
    /// `sleep::first_refusal` finds in it wins, since a download, a popup,
    /// a debugger, a drag, a media request or the developer tools can
    /// have started while the page was answering. `reread` is called with
    /// no borrow of this state held. When it finds no view, the tab was
    /// closed meanwhile: the question ends with nobody told, as
    /// `forget_sleep_asks` ends a closed tab's.
    pub(crate) fn settle_sleeps(
        &self,
        now: Instant,
        reread: &dyn Fn(TabId) -> Option<crate::sleep::SleepReading>,
    ) {
        drop(std::mem::take(&mut *self.sleep_spent.borrow_mut()));
        let results = std::mem::take(&mut *self.sleep_results.borrow_mut());
        for (id, success, result) in results {
            let ask = self.sleep_asks.borrow_mut().remove(&id);
            let Some(ask) = ask else {
                continue;
            };
            let verdict = crate::sleep::page_verdict(success, &result);
            if verdict == SleepVerdict::Refused(SleepRefusal::FormEdits) {
                log::debug!(
                    "tab {}: the page's sign of unsaved edits: {}",
                    ask.tab.0,
                    crate::sleep::edit_sign(&result)
                );
            }
            if verdict != SleepVerdict::May {
                self.end_sleep_ask(ask, verdict);
                continue;
            }
            match reread(ask.tab) {
                None => self.drop_sleep_ask(ask),
                Some(reading) => match crate::sleep::first_refusal(&reading) {
                    None => self.end_sleep_ask(ask, SleepVerdict::May),
                    Some(why) => {
                        log::debug!(
                            "tab {}: stays awake after its page's answer, {}",
                            ask.tab.0,
                            why.reason()
                        );
                        self.end_sleep_ask(ask, SleepVerdict::Refused(why));
                    }
                },
            }
        }
        let late: Vec<i32> = self
            .sleep_asks
            .borrow()
            .iter()
            .filter(|(_, ask)| crate::sleep::spent(ask.started, now))
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            let ask = self.sleep_asks.borrow_mut().remove(&id);
            if let Some(ask) = ask {
                self.end_sleep_ask(ask, SleepVerdict::Refused(SleepRefusal::NoAnswer));
            }
        }
    }

    /// A question ends with nobody to tell: its observer goes at the
    /// next settle.
    fn drop_sleep_ask(&self, ask: SleepAsk) {
        if let Some(observer) = ask.observer {
            self.sleep_spent.borrow_mut().push(observer);
        }
    }

    fn end_sleep_ask(&self, ask: SleepAsk, verdict: SleepVerdict) {
        let tab = ask.tab;
        self.drop_sleep_ask(ask);
        self.push(EngineEvent::SleepAnswer { tab, verdict });
    }

    /// The profile's browsers are created in `context` from now on.
    pub(crate) fn set_request_context(&self, context: Option<RequestContext>) {
        let displaced = self.context.replace(context);
        drop(displaced);
    }

    /// The request context to create a browser of this profile in:
    /// `None` is Chromium's global one.
    pub(crate) fn request_context(&self) -> Option<RequestContext> {
        self.context.borrow().clone()
    }

    /// Whether `context` is this profile's.
    pub(crate) fn owns_context(&self, context: &mut RequestContext) -> bool {
        match self.context.borrow().as_ref() {
            Some(own) => own.is_same(Some(context)) == 1,
            None => context.is_global() == 1,
        }
    }

    pub(crate) fn take_pending(&self, pending: PendingTab) -> Option<Pending> {
        self.pending.borrow_mut().remove(&pending)
    }

    pub(crate) fn live_browsers(&self) -> usize {
        self.live_browsers.get()
    }

    pub(crate) fn set_last_focused(&self, tab: TabId, browser: &Browser) {
        self.last_focused.set(Some(tab));
        let displaced = self.focused_browser.borrow_mut().replace(browser.clone());
        drop(displaced);
    }

    /// The browser of the last focused tab, for dialogs the user should
    /// see.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn focused_browser(&self) -> Option<Browser> {
        self.focused_browser.borrow().clone()
    }

    pub(crate) fn forget_browser(&self, browser: &Browser) {
        let id = browser.identifier();
        // Each removed value is let go of after its borrow is released.
        let focused = self.focused_browser.borrow().clone();
        if focused.as_ref().is_some_and(|f| f.identifier() == id) {
            let taken = self.focused_browser.borrow_mut().take();
            drop(taken);
        }
        drop(focused);
        // A lingering browser that went by itself.
        let gone: Vec<(Rc<ViewState>, Browser)> = self
            .lingering
            .borrow_mut()
            .extract_if(.., |(_, browser)| browser.identifier() == id)
            .collect();
        drop(gone);
        self.forget_views(id);
    }

    /// Let go of the views and popups of the browser `id`. Each removed value
    /// is let go of after its borrow is released.
    fn forget_views(&self, id: std::os::raw::c_int) {
        popup_pause::forget(id);
        let views: Vec<(TabId, (std::os::raw::c_int, Browser))> = {
            let mut views = self.views.borrow_mut();
            let tabs: Vec<TabId> = views
                .iter()
                .filter(|(_, (known, _))| *known == id)
                .map(|(tab, _)| *tab)
                .collect();
            tabs.into_iter()
                .filter_map(|tab| views.remove(&tab).map(|view| (tab, view)))
                .collect()
        };
        drop(views);
        self.popups_over.borrow_mut().remove(&id);
    }

    /// A tab's view was created: its browser is `browser`.
    pub(crate) fn register_view(&self, tab: TabId, browser: &Browser) {
        let id = browser.identifier();
        let displaced = self.views.borrow_mut().insert(tab, (id, browser.clone()));
        drop(displaced);
    }

    /// A tab's view is gone (`TabHost::close_tab`, or the host dropped).
    pub(crate) fn unregister_view(&self, tab: TabId) {
        let removed = self.views.borrow_mut().remove(&tab);
        if let Some((id, _)) = &removed {
            popup_pause::forget(*id);
        }
        drop(removed);
    }

    /// The browser showing the view `tab`.
    pub(crate) fn browser_of(&self, tab: TabId) -> Option<Browser> {
        self.views
            .borrow()
            .get(&tab)
            .map(|(_, browser)| browser.clone())
    }

    /// An action popup opened over `over`: its browser, by CEF's id.
    pub(crate) fn register_popup(&self, browser: &Browser, over: TabId) {
        let id = browser.identifier();
        self.popups_over.borrow_mut().insert(id, over);
    }
}

/// The delegate's ends of the extension bridge (`bridge`), on the
/// platforms that have it.
#[cfg(any(windows, target_os = "macos"))]
impl DelegateState {
    /// Who is asking, for a bridge call from a page in `browser`: the view it
    /// is, the popup it is, or (any other browser) nobody with a window, like
    /// a worker. Used by the extension pages' lane.
    pub(crate) fn asker_of(&self, browser: &Browser) -> crate::bridge::transport::Asker {
        use crate::bridge::transport::Asker;
        let id = browser.identifier();
        let view = self
            .views
            .borrow()
            .iter()
            .find(|(_, (known, _))| *known == id)
            .map(|(tab, _)| *tab);
        if let Some(tab) = view {
            return Asker::View(tab);
        }
        match self.popups_over.borrow().get(&id) {
            Some(over) => Asker::Popup { over: *over },
            None => Asker::Worker,
        }
    }

    /// The lane extension pages call the bridge on, once the engine has
    /// made it (`engine.rs`). The lane holds no reference back here.
    pub(crate) fn set_page_lane(&self, lane: &Rc<crate::bridge::pages::PageLane>) {
        *self.page_lane.borrow_mut() = Some(lane.clone());
    }

    /// The page lane, while the engine is alive.
    pub(crate) fn page_lane(&self) -> Option<Rc<crate::bridge::pages::PageLane>> {
        self.page_lane.borrow().clone()
    }

    /// The bridge's hub, once the engine has made it.
    pub(crate) fn set_hub(&self, hub: &Rc<crate::bridge::hub::Hub>) {
        *self.hub.borrow_mut() = Rc::downgrade(hub);
    }

    /// The bridge's hub, while the engine is alive.
    pub(crate) fn hub(&self) -> Option<Rc<crate::bridge::hub::Hub>> {
        self.hub.borrow().upgrade()
    }

    /// Read the panel behaviours of earlier runs from `file`, where
    /// later changes are written.
    pub(crate) fn load_side_panel_behaviors(&self, file: PathBuf) {
        if let Ok(text) = std::fs::read_to_string(&file) {
            self.side_panels.borrow_mut().load_behaviors(&text);
        }
        *self.side_panel_file.borrow_mut() = Some(file);
    }

    pub(crate) fn save_side_panel_behaviors(&self) {
        let Some(file) = self.side_panel_file.borrow().clone() else {
            return;
        };
        let text = self.side_panels.borrow().behaviors_json();
        if let Err(e) = crate::bridge::side_panel::write_replacing(&file, &text) {
            log::warn!("cannot write {}: {e}", file.display());
        }
    }

    /// The user removed `extension`: its panel behaviour goes with it.
    pub(crate) fn side_panel_uninstalled(&self, extension: &str) {
        let had = self.side_panels.borrow_mut().uninstalled(extension);
        if had {
            self.save_side_panel_behaviors();
        }
    }
}

impl DelegateState {
    /// Answer the next folder dialog with `dir` instead of showing it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn set_extensions(&self, manager: &Rc<ExtensionManager>) {
        *self.extensions.borrow_mut() = Rc::downgrade(manager);
    }

    /// A store page's own button was used: the extension manager does
    /// what the puzzle menu would.
    pub(crate) fn store_request(&self, request: StoreRequest) {
        let Some(manager) = self.extensions.borrow().upgrade() else {
            log::warn!("a store page asked to {request}, but there is no extension manager");
            return;
        };
        log::info!("a store page asked to {request}");
        match request {
            StoreRequest::Install(id) => manager.install(ExtensionSource::Store { id }),
            StoreRequest::Uninstall(id) => manager.uninstall(&id),
            StoreRequest::Enable(id) => manager.set_enabled(&id, true),
            StoreRequest::Disable(id) => manager.set_enabled(&id, false),
        }
    }

    pub(crate) fn answer_next_dialog(&self, dir: PathBuf) {
        *self.dialog_answer.borrow_mut() = Some(dir);
    }

    /// A load's answer is over: whatever it left unused is dropped.
    pub(crate) fn clear_dialog_answer(&self) {
        clear_answer(&self.dialog_answer);
    }

    /// The dialog handler every client of this engine uses: a pending
    /// answer settles the dialog without showing it; otherwise CEF shows
    /// its own, owned by the browser's window.
    pub(crate) fn dialog_handler(self: &Rc<Self>) -> DialogHandler {
        AnswerDialog::new(self.clone())
    }

    /// A URL Chromium wants shown that has no opener tab (an extension
    /// asked for a tab): offer it to the last focused tab's window.
    pub(crate) fn set_download_policy(&self, policy: DownloadPolicy) {
        *self.download_policy.borrow_mut() = Some(policy);
    }

    pub(crate) fn set_blocked_sites(&self, sites: BlockedSites) {
        *self.blocked.borrow_mut() = sites;
    }

    pub(crate) fn download_callback(&self, id: u32) -> Option<DownloadItemCallback> {
        self.downloads.borrow().get(&id).cloned()
    }

    pub(crate) fn request_tab_without_opener(&self, url: Url) -> bool {
        match self.last_focused.get() {
            Some(opener) => {
                self.request_tab(opener, url, false);
                true
            }
            None => false,
        }
    }

    /// A browser other than a tab (the extension manager, a popup) was
    /// created (`+1`) or destroyed (`-1`).
    pub(crate) fn add_live(&self, delta: i64) {
        let count = (self.live_browsers.get() as i64 + delta).max(0);
        self.live_browsers.set(count as usize);
    }

    /// Record that `opener` asked for a new tab at `url` and report it,
    /// `background` when it should open beside the opener without taking
    /// its place.
    pub(crate) fn request_tab(&self, opener: TabId, url: Url, background: bool) {
        self.request(opener, Pending::Url { opener, url }, background);
    }

    /// Record that Chromium created `browser` for a popup of `opener`
    /// (`window.open`, a link with a target) and report it as a new tab.
    fn request_popup(
        &self,
        opener: TabId,
        view: Rc<ViewState>,
        browser: Browser,
        background: bool,
    ) {
        self.request(opener, Pending::Popup { view, browser }, background);
    }

    fn request(&self, opener: TabId, tab: Pending, background: bool) {
        let pending = PendingTab(self.next_pending.get());
        self.next_pending.set(pending.0 + 1);
        // A displaced entry holds a browser: let go of it after the borrow.
        let displaced = self.pending.borrow_mut().insert(pending, tab);
        drop(displaced);
        self.push(EngineEvent::NewTabRequested {
            opener,
            pending,
            background,
        });
    }
}

/// A tab page content asked for, until the model adopts it.
pub(crate) enum Pending {
    /// A URL to load in a browser of its own, unrelated to the page that
    /// asked (a middle- or Ctrl-click on a link, a tab Chromium opened
    /// on its own).
    Url { opener: TabId, url: Url },
    /// A popup Chromium created itself, so that it and its opener keep
    /// their handles to each other (`window.open`'s result,
    /// `window.opener`, a window found again by its name).
    Popup {
        view: Rc<ViewState>,
        browser: Browser,
    },
}

impl Pending {
    /// Nothing adopted the tab: a popup's browser is closed.
    pub(crate) fn discard(self) {
        if let Pending::Popup { view, browser } = self {
            let delegate = view.delegate.clone();
            delegate.close_view(view, browser);
        }
    }
}

/// What a popup's view remembers from `on_before_popup` until Chromium
/// has created its browser.
#[derive(Clone, Copy)]
pub(crate) struct PopupRequest {
    opener: TabId,
    background: bool,
}

/// How Nautilus opens what `on_before_popup` is asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PopupPlan {
    /// Cancel Chromium's popup and open a window at its URL
    /// (Shift-click on a link with a target).
    Window,
    /// Let Chromium create the popup, shown as a tab: in front, or
    /// `background` behind its opener.
    Tab { background: bool },
}

pub(crate) fn popup_plan(disposition: WindowOpenDisposition) -> PopupPlan {
    if disposition == WindowOpenDisposition::NEW_WINDOW {
        PopupPlan::Window
    } else {
        PopupPlan::Tab {
            background: disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB,
        }
    }
}

/// Where a tab's context menu was opened: the frame it was opened in and
/// the point, in logical pixels from the view's top left, for the
/// commands that act there (the media toggles, "Inspect").
pub(crate) struct MenuPoint {
    pub frame: Option<CefFrame>,
    pub x: i32,
    pub y: i32,
    /// When the menu was asked for: a point kept long after is one the
    /// shell never said was closed.
    pub opened: Instant,
}

/// A drag the page started on one of its draggable elements
/// (`dragstart`), carried out within the view. Chromium expects the
/// embedder to run the system drag and to feed its own drop target
/// side meanwhile; here no system drag starts. The shell's pointer
/// capture keeps sending the pressed tab every move and the release,
/// and `TabHost::drag_input` turns them into Chromium's drop-target
/// calls, so the page gets the whole `drag`, `dragover`, `drop`,
/// `dragend` cycle and unwinds whatever `dragstart` set up. Nothing
/// leaves the view: a drop on the chrome, on another window or outside
/// the browser ends as a cancelled drag (`dragend` all the same).
pub(crate) struct DragSession {
    /// Chromium's own copy of what is dragged (the lent object is
    /// read-only), fed back to it when the pointer enters the view.
    pub data: DragData,
    /// The operations the source allows (`effectAllowed`).
    pub allowed: DragOperationsMask,
    /// Whether Chromium's drop target has been told the drag is over
    /// the view (`drag_target_drag_enter`) and not since told it left.
    pub entered: bool,
    /// The operation the page accepts where the pointer is, as Chromium
    /// last said (`update_drag_cursor`); none until it does.
    pub operation: DragOperationsMask,
    /// The pointer's offset into the drag image, physical pixels.
    pub hotspot: (i32, i32),
    /// When the page started the drag.
    pub started: Instant,
}

/// What a view held when its renderer ended (`ViewState::renderer_ended`).
pub(crate) struct RendererEnd {
    pub drag: Option<DragSession>,
    pub files: bool,
    pub menu: Option<MenuPoint>,
    pub media: Vec<(MediaAccessCallback, u32)>,
    pub unresponsive: bool,
    pub callback: Option<UnresponsiveProcessCallback>,
}

impl RendererEnd {
    /// What was dropped, for the log.
    pub(crate) fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.drag.is_some() {
            names.push("drag session");
        }
        if self.files {
            names.push("hovering files");
        }
        if self.menu.is_some() {
            names.push("menu point");
        }
        if !self.media.is_empty() {
            names.push("media requests");
        }
        if self.unresponsive {
            names.push("unresponsive mark");
        }
        names
    }
}

/// An event of a view that is not a tab yet, made once it is one.
type HeldEvent = Box<dyn FnOnce(TabId) -> EngineEvent>;

/// What one tab's handlers need: the tab id, the geometry CEF asks about,
/// and the frame CEF paints into.
pub(crate) struct ViewState {
    /// The tab this view is, once the model has said: at once for a tab
    /// the shell creates, at adoption for a popup Chromium creates.
    tab: Cell<Option<TabId>>,
    /// What the browser reported before the view was a tab, told to the
    /// model when it becomes one.
    held: RefCell<Vec<HeldEvent>>,
    /// For a popup's view: who opened it, until its browser exists.
    popup: Cell<Option<PopupRequest>>,
    /// The tab whose page opened this view, by script or by a link with a
    /// target (`on_before_popup`, through `popup_of`); `None` for every
    /// other view. Kept for the view's life. The tab that opened it is not
    /// put to sleep while this view is open: the engine cannot tell whether
    /// the new page kept its `window.opener`, and if it did, that would die.
    opened_by: Cell<Option<TabId>>,
    /// The tab whose page asked for this one, by a link or a script, until
    /// a download turns out to be what it was opened for
    /// (`ViewState::was_download`); `None` for a tab the user opened.
    pub asked_by: Cell<Option<TabId>>,
    /// Whether a page (a document, `about:blank` included) has ever begun
    /// to load in the view: an address that is a download never brings one.
    paged: Cell<bool>,
    /// The downloads started from this view that are still going, by
    /// Chromium's ids.
    downloads: RefCell<HashSet<u32>>,
    /// The tab is closed and the browser stays for its downloads
    /// (`DelegateState::close_view`): the view reports nothing as a tab.
    lingering: Cell<bool>,
    /// The native window the tab belongs to, which a popup of this tab
    /// belongs to as well.
    pub parent: cef::sys::cef_window_handle_t,
    pub delegate: Rc<DelegateState>,
    /// The view size in logical pixels (CSS pixels at zoom 1).
    pub dip_size: Cell<(i32, i32)>,
    pub scale: Cell<f32>,
    /// The screen position of the view's top-left corner, logical pixels,
    /// so CEF can place menus and widgets. Shared with the host, which
    /// updates it as the window moves.
    pub origin: Rc<Cell<(i32, i32)>>,
    pub frame: RefCell<Frame>,
    /// The view's pixels on the GPU, in a window whose context takes
    /// Chromium's shared textures (`accel.rs`); `frame` then holds only
    /// where the popup widget and the drag image go. `None` where the
    /// view is painted through `on_paint`.
    pub accel: RefCell<Option<AccelFrame>>,
    /// Set when the host asked the browser to close, so `do_close` can
    /// tell a close by the page (`window.close()`) from ours.
    pub closing: Cell<bool>,
    /// Where the page's context menu was last opened, until the shell
    /// says the menu closed.
    pub context_menu: RefCell<Option<MenuPoint>>,
    /// Whether the shell last said this tab has keyboard focus, so the
    /// focus can be told again to a renderer that arrives later
    /// (`on_load_start`).
    pub focused: Cell<bool>,
    /// Whether the window has the tab behind another (`TabHost::hide`
    /// until `TabHost::show`).
    pub hidden: Cell<bool>,
    /// When `hidden` was last set, for the frame's release; `None`
    /// while shown.
    hidden_since: Cell<Option<Instant>>,
    /// Hidden because its window is covered or minimised, not because
    /// another tab took its place (`TabHost::set_covered`): it keeps
    /// its frame for the moment the window is seen again. Cleared by a
    /// plain hide and by a show.
    pub covered: Cell<bool>,
    /// Whether an extension is debugging the tab, as the bridge reports
    /// it (`bridge::debugger`). A hidden renderer answers no input, so a
    /// debugged tab keeps painting even while it is hidden.
    pub debugged: Cell<bool>,
    /// Whether the tab is told it is hidden while another tab's popup
    /// widget is open (`popup_pause`).
    pub paused: Cell<bool>,
    /// The drag the page is carrying out, while it is.
    pub drag: RefCell<Option<DragSession>>,
    /// A touchpad's pinch on the view (`pinch.rs`), and the observer that
    /// hears its answers, registered at the first one.
    pub(crate) pinch: RefCell<crate::pinch::Pinch>,
    pub(crate) pinch_observer: RefCell<Option<Registration>>,
    /// Files dragged in from another application are over the view:
    /// Chromium's drop target was told they entered and not yet that
    /// they left or were dropped (`EngineInput::FilesHovered`).
    pub files_over: Cell<bool>,
    /// When the shell last said where the hovering files are; it says so
    /// every tick of its file drag, so silence means the drag is over.
    pub files_seen: Cell<Option<Instant>>,
    /// The pointer's last place in the view, in logical pixels: what a
    /// drag's end or a button's release is at, when the pointer is not
    /// over the view any more.
    pub last_pointer: Cell<(i32, i32)>,
    /// The cursor the page last asked for, to put back after a drag
    /// (a drag shows its own, and Chromium does not repeat a cursor it
    /// believes is still shown).
    pub cursor: Cell<Cursor>,
    /// The page's requests for the microphone or the camera that wait
    /// for the user, by the id they were reported under: Chromium's
    /// callback and the permissions it asked for, which an allowing
    /// answer must repeat exactly.
    pub media_requests: RefCell<HashMap<u64, (MediaAccessCallback, u32)>>,
    /// Since when Chromium has said the renderer does not answer, until
    /// it answers again, ends, or the user says to go on waiting.
    pub unresponsive_since: Cell<Option<Instant>>,
    /// Chromium's callback for that, kept until the user answers the
    /// "not responding" bar (`TabHost::end_unresponsive`).
    pub unresponsive_callback: RefCell<Option<UnresponsiveProcessCallback>>,
    /// The keys the shell has sent this view, by which a press the page
    /// left alone is named to the shell (`unhandled_key`).
    pub sent_keys: RefCell<input::SentKeys>,
    /// For a side panel's view: the tab the window shows, shared with
    /// the host, which stands as the opener of what the panel opens.
    /// `None` for a tab.
    panel: Option<Rc<Cell<Option<TabId>>>>,
    /// The browser is closing without the host having asked (a panel
    /// whose renderer died, or that closed natively): the host drops
    /// its entry the next time it looks.
    pub gone: Cell<bool>,
}

/// Tell a view that was told it is hidden that it is shown again, and
/// have it painted.
///
/// `was_hidden(0)` alone does not bring every view back. While a view
/// is hidden Chromium may evict its surface (it keeps only so many, and
/// the views being shown count against the number), and CEF's
/// windowless view does not give an evicted view a new one when it is
/// shown: the page says it is visible and never gets another frame, nor
/// any input (C16 in `docs/upstream-issues.md`). `was_resized` asks for
/// a new surface, but CEF lets one resize be in flight at a time and
/// waits for a frame to end it, so after a resize that reached the view
/// while it was hidden it does nothing at all. The screen-information
/// notice asks for the same synchronisation and is not held back.
pub(crate) fn show_view(host: &cef::BrowserHost) {
    host.was_hidden(0);
    host.notify_screen_info_changed();
    host.invalidate(cef::PaintElementType::VIEW);
}

impl ViewState {
    /// Whether the tab's renderer should be told it is hidden: it is
    /// behind another tab and no extension is debugging it, or another
    /// tab's popup widget is open (`popup_pause`).
    pub(crate) fn wants_hidden(&self) -> bool {
        self.paused.get() || (self.hidden.get() && !self.debugged.get())
    }

    /// Whether this view is a popup that `tab`'s page opened, by script or
    /// by a link with a target, and that is neither gone nor closing. The
    /// engine cannot tell a popup that kept its `window.opener` from one
    /// that did not, so every such popup keeps `tab` awake.
    pub(crate) fn is_open_popup_of(&self, tab: TabId) -> bool {
        self.opened_by.get() == Some(tab) && !self.gone.get() && !self.closing.get()
    }

    /// The tab whose page opened this view, if one did
    /// (`sleep::SleepReading::opener_open` asks whether it is still open).
    pub(crate) fn opened_by(&self) -> Option<TabId> {
        self.opened_by.get()
    }

    /// `TabHost::hide`, or a view made hidden: the wait for the frame's
    /// release starts, unless it is running already. A plain hide is
    /// "behind another tab": it ends a cover's keeping.
    pub(crate) fn note_hidden(&self, now: Instant) {
        self.hidden.set(true);
        self.covered.set(false);
        if self.hidden_since.get().is_none() {
            self.hidden_since.set(Some(now));
        }
    }

    /// `TabHost::set_covered(tab, true)`: hidden as `note_hidden` hides
    /// it, and marked `covered`, so `release_frame` keeps its frame for
    /// as long as the cover lasts. A hidden view keeps its first hidden
    /// time.
    pub(crate) fn note_covered(&self, now: Instant) {
        self.note_hidden(now);
        self.covered.set(true);
    }

    /// `TabHost::show`.
    pub(crate) fn note_shown(&self) {
        self.hidden.set(false);
        self.covered.set(false);
        self.hidden_since.set(None);
    }

    /// Let the frame go if this view has been hidden, and not painting,
    /// for `FRAME_RELEASE_AFTER`. A view a debugger keeps painting and a
    /// view paused for a popup widget keep theirs, and so do one with
    /// a drag in hand (its image is in the frame) and the active tab of
    /// a covered or minimised window (`covered`). Says whether pixels
    /// went. A paint that arrives late fills the frame again; the next
    /// sweep lets it go again.
    pub(crate) fn release_frame(&self, now: Instant) -> bool {
        let waited = self
            .hidden_since
            .get()
            .is_some_and(|since| now.saturating_duration_since(since) >= FRAME_RELEASE_AFTER);
        if !waited
            || !self.hidden.get()
            || self.covered.get()
            || self.debugged.get()
            || self.paused.get()
        {
            return false;
        }
        if self.drag.try_borrow().map_or(true, |drag| drag.is_some()) {
            return false;
        }
        let Ok(mut frame) = self.frame.try_borrow_mut() else {
            return false;
        };
        let Ok(mut accel) = self.accel.try_borrow_mut() else {
            return false;
        };
        let on_gpu = accel.as_mut().is_some_and(AccelFrame::release);
        if frame.is_empty() {
            return on_gpu;
        }
        frame.release();
        true
    }

    /// The view's frame has new pixels (`on_paint`). The shell is told
    /// only for a view it is showing: a tab painted behind another, which
    /// is one an extension's debugger keeps painted, would otherwise have
    /// its window redrawn for every frame nobody sees. The frame is kept
    /// all the same, and showing the view invalidates it (`show_view`), so
    /// the first frame after that is announced.
    pub(crate) fn frame_painted(&self) {
        if !self.hidden.get() {
            self.report(EngineEvent::FrameReady);
        }
    }

    /// The view's renderer is gone: let go of everything held for it
    /// that bears on input. A drag it started will get no `dragend`,
    /// files hovering over it have no drop target, its context menu
    /// has no frame to act in, its media requests have nobody to
    /// answer, and nothing will ever say it answers again. What was
    /// taken is handed back, to be let go of (and said) outside the
    /// view's borrows.
    pub(crate) fn renderer_ended(&self) -> RendererEnd {
        let drag = self.drag.borrow_mut().take();
        if drag.is_some() {
            self.frame.borrow_mut().hide_drag_image();
        }
        let files = self.files_over.replace(false);
        self.files_seen.set(None);
        // The renderer's last pixels go with it; a view that lives on
        // paints again.
        if let Ok(mut accel) = self.accel.try_borrow_mut()
            && let Some(accel) = accel.as_mut()
        {
            accel.release();
        }
        let menu = self.context_menu.borrow_mut().take();
        let media: Vec<(MediaAccessCallback, u32)> = self
            .media_requests
            .borrow_mut()
            .drain()
            .map(|(_, held)| held)
            .collect();
        let unresponsive = self.unresponsive_since.take().is_some();
        let callback = self.unresponsive_callback.borrow_mut().take();
        RendererEnd {
            drag,
            files,
            menu,
            media,
            unresponsive,
            callback,
        }
    }

    /// Whether this view may say its renderer stopped answering: a tab
    /// may, a side panel's view may not (`panel_reports`), and Chromium
    /// then goes on waiting for it.
    pub(crate) fn accepts_unresponsive(&self) -> bool {
        !self.is_panel()
    }

    /// Chromium says the renderer has answered nothing for 15 s: the tab
    /// says so to the model. Its callback is kept before this is called
    /// (`on_render_process_unresponsive`), so the bar never shows without
    /// one behind it.
    pub(crate) fn mark_unresponsive(&self) {
        self.unresponsive_since.set(Some(Instant::now()));
        log::warn!("tab {}: the page's renderer does not answer", self.label());
        self.report(|tab| EngineEvent::TabUnresponsive {
            tab,
            unresponsive: true,
        });
    }

    /// The renderer answers again (or the user said to go on waiting
    /// and it did).
    pub(crate) fn answers_again(&self) {
        let callback = self.unresponsive_callback.borrow_mut().take();
        drop(callback);
        if self.unresponsive_since.take().is_some() {
            log::info!("tab {}: the page's renderer answers again", self.label());
            self.report(|tab| EngineEvent::TabUnresponsive {
                tab,
                unresponsive: false,
            });
        }
    }

    /// A download started from this view is `running`, or has ended.
    fn note_download(&self, id: u32, running: bool) {
        if running {
            self.downloads.borrow_mut().insert(id);
        } else {
            self.downloads.borrow_mut().remove(&id);
        }
        // A closed tab owns nothing any more.
        let tab = self.tab.get().filter(|_| !self.lingering.get());
        self.delegate.note_download(id, tab, running);
    }

    /// Whether a download started from this view is still going.
    pub(crate) fn downloading(&self) -> bool {
        !self.downloads.borrow().is_empty()
    }

    /// A download began in this view. If the view is a tab a page opened and
    /// no page ever came to it, the download is all it was for: the model is
    /// told, once, and closes it.
    fn was_download(&self) {
        if self.paged.get() || self.closing.get() {
            return;
        }
        if let Some(opener) = self.asked_by.take() {
            log::debug!("tab {}: opened for a download only", self.label());
            self.report(move |tab| EngineEvent::TabWasDownload { tab, opener });
        }
    }

    /// The tab is closed and the browser stays: let go of its pixels and of
    /// all it held for its page.
    fn linger(&self) {
        self.lingering.set(true);
        self.note_hidden(Instant::now());
        self.let_go();
        self.frame.borrow_mut().release();
        let accel = self.accel.borrow_mut().take();
        drop(accel);
    }

    /// The view is going, or its page is: what it held for the renderer is
    /// let go of, so no callback is left unanswered.
    fn let_go(&self) {
        let ended = self.renderer_ended();
        for (callback, _) in ended.media {
            callback.cancel();
        }
        drop(ended.callback);
        drop(ended.drag);
        drop(ended.menu);
    }

    /// Report an event that names no tab.
    fn push(&self, event: EngineEvent) {
        self.delegate.push(event);
    }

    /// The view of a tab the shell creates, in the native window
    /// `parent`, `dip_size` logical pixels at `scale`.
    pub(crate) fn new(
        tab: TabId,
        delegate: Rc<DelegateState>,
        parent: cef::sys::cef_window_handle_t,
        dip_size: (i32, i32),
        scale: f32,
        origin: Rc<Cell<(i32, i32)>>,
    ) -> ViewState {
        ViewState {
            tab: Cell::new(Some(tab)),
            held: RefCell::new(Vec::new()),
            popup: Cell::new(None),
            opened_by: Cell::new(None),
            asked_by: Cell::new(None),
            paged: Cell::new(false),
            downloads: RefCell::new(HashSet::new()),
            lingering: Cell::new(false),
            parent,
            delegate,
            dip_size: Cell::new(dip_size),
            scale: Cell::new(scale),
            origin,
            frame: RefCell::new(Frame::default()),
            accel: RefCell::new(None),
            pinch: RefCell::default(),
            pinch_observer: RefCell::new(None),
            closing: Cell::new(false),
            context_menu: RefCell::new(None),
            focused: Cell::new(false),
            hidden: Cell::new(false),
            hidden_since: Cell::new(None),
            covered: Cell::new(false),
            debugged: Cell::new(false),
            paused: Cell::new(false),
            drag: RefCell::new(None),
            files_over: Cell::new(false),
            files_seen: Cell::new(None),
            last_pointer: Cell::new((0, 0)),
            cursor: Cell::new(Cursor::Default),
            media_requests: RefCell::new(HashMap::new()),
            unresponsive_since: Cell::new(None),
            unresponsive_callback: RefCell::new(None),
            sent_keys: RefCell::new(input::SentKeys::default()),
            panel: None,
            gone: Cell::new(false),
        }
    }

    /// The view of a side panel, under the id the model gave it: a
    /// tab's view in everything but what it reports (`panel_reports`)
    /// and what it may open. `origin` is its own, not the page's. It
    /// starts hidden, as `create_view` tells the browser.
    pub(crate) fn panel(
        view: TabId,
        delegate: Rc<DelegateState>,
        parent: cef::sys::cef_window_handle_t,
        dip_size: (i32, i32),
        scale: f32,
        origin: Rc<Cell<(i32, i32)>>,
        shown_tab: Rc<Cell<Option<TabId>>>,
    ) -> ViewState {
        ViewState {
            panel: Some(shown_tab),
            hidden: Cell::new(true),
            ..ViewState::new(view, delegate, parent, dip_size, scale, origin)
        }
    }

    pub(crate) fn is_panel(&self) -> bool {
        self.panel.is_some()
    }

    /// The tab that opens what this view asks for: itself for a tab,
    /// the window's shown tab for a panel.
    pub(crate) fn opener(&self) -> Option<TabId> {
        match &self.panel {
            Some(shown) => shown.get(),
            None => self.tab.get(),
        }
    }

    /// A panel's browser is going without the host having asked: the
    /// host's entry is dead and the panel is no longer open.
    pub(crate) fn retire(&self) {
        self.gone.set(true);
        self.closing.set(true);
        if let Some(view) = self.tab.get() {
            self.delegate.panel_gone(view);
        }
    }

    /// The view of a popup `opener` asked for: in the same window, at
    /// the same size, and no tab until the model adopts it.
    fn popup_of(&self, opener: TabId, background: bool) -> ViewState {
        ViewState {
            tab: Cell::new(None),
            popup: Cell::new(Some(PopupRequest { opener, background })),
            opened_by: Cell::new(Some(opener)),
            asked_by: Cell::new(Some(opener)),
            ..ViewState::new(
                opener,
                self.delegate.clone(),
                self.parent,
                self.dip_size.get(),
                self.scale.get(),
                self.origin.clone(),
            )
        }
    }

    /// This view's pixels are kept in `target`'s context from now on.
    /// Said before its browser is made, which is made to match
    /// (`windowless_info`).
    pub(crate) fn accelerate(&self, target: Option<Rc<GlTarget>>) {
        *self.accel.borrow_mut() = target.map(AccelFrame::new);
    }

    /// The context this view's pixels are kept in, if they are.
    pub(crate) fn gl_target(&self) -> Option<Rc<GlTarget>> {
        self.accel.borrow().as_ref().map(AccelFrame::target)
    }

    /// The tab this view is, if it is one yet.
    pub(crate) fn tab(&self) -> Option<TabId> {
        self.tab.get()
    }

    /// The tab's name in a log line.
    pub(crate) fn label(&self) -> String {
        match self.tab.get() {
            Some(view) if self.is_panel() => format!("side panel {view:?}"),
            Some(tab) => format!("{tab:?}"),
            None => "(a popup not yet adopted)".to_string(),
        }
    }

    /// Report what `event` makes for this view's tab: now, or when the
    /// view becomes a tab. A side panel's view says only what a panel
    /// may (`panel_reports`).
    pub(crate) fn report(&self, event: impl FnOnce(TabId) -> EngineEvent + 'static) {
        if self.lingering.get() {
            return;
        }
        match self.tab.get() {
            Some(tab) => {
                let event = event(tab);
                if !self.is_panel() || panel_reports(&event) {
                    self.delegate.push(event);
                }
            }
            None => self.held.borrow_mut().push(Box::new(event)),
        }
    }

    /// The model adopted this popup's view as `tab`: it reports as that
    /// tab from now on, starting with what it held back.
    pub(crate) fn adopt(&self, tab: TabId) {
        self.tab.set(Some(tab));
        for event in self.held.take() {
            self.delegate.push(event(tab));
        }
    }

    /// Page content asked for `url` somewhere else: a tab beside this one
    /// that stays behind it (a middle- or Ctrl-click on a link), a new
    /// window (Shift-click), or a tab in front (anything else,
    /// `window.open` included).
    fn open_elsewhere(&self, url: Option<&CefString>, disposition: WindowOpenDisposition) {
        let Some(url) = url.and_then(|u| Url::parse(&u.to_string()).ok()) else {
            return;
        };
        let Some(opener) = self.opener() else {
            log::debug!(
                "{} asked for {} with no tab to open it; ignored",
                self.label(),
                crate::logged_url(&url)
            );
            return;
        };
        match popup_plan(disposition) {
            PopupPlan::Window => self
                .delegate
                .push(EngineEvent::NewWindowRequested { opener, url }),
            PopupPlan::Tab { background } => self.delegate.request_tab(opener, url, background),
        }
    }
}

/// How a tab's, a popup's or a side panel's windowless browser is made
/// in the native window `parent`. `accelerated`: Chromium hands each frame
/// as a shared texture (`on_accelerated_paint`), for a view that has
/// somewhere to keep it (`ViewState::accelerate`), and calls `on_paint`
/// no more.
pub(crate) fn windowless_info(
    parent: cef::sys::cef_window_handle_t,
    accelerated: bool,
) -> cef::WindowInfo {
    let mut info = cef::WindowInfo::default().set_as_windowless(parent);
    info.shared_texture_enabled = i32::from(accelerated);
    info
}

/// The settings of a tab's windowless browser.
pub(crate) fn apply_tab_settings(settings: &mut cef::BrowserSettings) {
    settings.windowless_frame_rate = 60;
    // Opaque: the frame is uploaded without blending.
    settings.background_color = 0xFFFF_FFFF;
}

/// Build the client for one tab.
pub(crate) fn client_for(view: Rc<ViewState>) -> Client {
    let dialog = view.delegate.dialog_handler();
    TabClient::new(Rc::new(TabHandlers {
        render: TabRenderHandler::new(view.clone()),
        life_span: TabLifeSpanHandler::new(view.clone()),
        load: TabLoadHandler::new(view.clone()),
        display: TabDisplayHandler::new(view.clone()),
        request: TabRequestHandler::new(view.clone()),
        context_menu: TabContextMenuHandler::new(view.clone()),
        download: TabDownloadHandler::new(view.clone()),
        find: TabFindHandler::new(view.clone()),
        permission: TabPermissionHandler::new(view.clone()),
        keyboard: TabKeyboardHandler::new(view.clone()),
        dialog,
        jsdialog: TabJsdialogHandler::new(view.clone()),
        view,
    }))
}

/// A tab's handlers, which share its [`ViewState`].
struct TabHandlers {
    render: RenderHandler,
    life_span: LifeSpanHandler,
    load: LoadHandler,
    display: DisplayHandler,
    request: RequestHandler,
    context_menu: ContextMenuHandler,
    download: DownloadHandler,
    find: FindHandler,
    permission: PermissionHandler,
    keyboard: KeyboardHandler,
    dialog: DialogHandler,
    jsdialog: JsdialogHandler,
    view: Rc<ViewState>,
}

// Hears every DevTools result on a tab's browser and notes the sleep
// question's among them (`DelegateState::sleep_answered`). Modelled on
// `CaptureObserver` (`bridge/hub.rs`).
wrap_dev_tools_message_observer! {
    pub(crate) struct SleepObserver {
        delegate: Weak<DelegateState>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            crate::guard::run("SleepObserver::on_dev_tools_method_result", || {
                let Some(delegate) = self.delegate.upgrade() else {
                    return;
                };
                delegate.sleep_answered(message_id, success != 0, result.unwrap_or_default());
            })
        }
    }
}

// Hears every DevTools result on a view's browser and takes the answers
// to its pinch's messages (`pinch.rs`): the page's scale, from which the
// next round of the gesture is sent at once. Nothing of the view is
// borrowed across the sending.
wrap_dev_tools_message_observer! {
    pub(crate) struct PinchObserver {
        view: Weak<ViewState>,
        ids: Rc<dyn Fn() -> i32>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            crate::guard::run("PinchObserver::on_dev_tools_method_result", || {
                let Some(view) = self.view.upgrade() else {
                    return;
                };
                let seen = crate::pinch::seen_of(success != 0, result.unwrap_or_default());
                let round = view.pinch.borrow_mut().answered(message_id, seen);
                let (Some(round), Some(host)) = (round, browser.and_then(|b| b.host())) else {
                    return;
                };
                crate::host::send_pinch(&view, &host, &*self.ids, Some(round));
            })
        }
    }
}

/// Empty the folder a pending load left for the next file dialog.
pub(crate) fn clear_answer(slot: &RefCell<Option<PathBuf>>) {
    slot.borrow_mut().take();
}

#[cfg(test)]
mod dialog_answer_tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::clear_answer;

    #[test]
    fn a_load_that_never_opened_its_dialog_leaves_no_answer_for_the_next_one() {
        // A load queued a folder and failed before `loadUnpacked` opened
        // its dialog; the answer must not reach the next file dialog.
        let slot = RefCell::new(Some(PathBuf::from("/extensions/left-over")));
        clear_answer(&slot);
        assert_eq!(*slot.borrow(), None);
        // Clearing an empty slot is harmless.
        clear_answer(&slot);
        assert_eq!(*slot.borrow(), None);
    }
}

wrap_dialog_handler! {
    struct AnswerDialog {
        delegate: Rc<DelegateState>,
    }

    impl DialogHandler {
        #[allow(clippy::too_many_arguments)]
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("AnswerDialog::on_file_dialog", || {
                let answer = self.delegate.dialog_answer.borrow_mut().take();
                log::debug!("file dialog {mode:?}; answer {answer:?}");
                let (Some(dir), Some(callback)) = (answer, callback) else {
                    return 0;
                };
                let mut list = CefStringList::new();
                list.append(&dir.to_string_lossy());
                callback.cont(Some(&mut list));
                1
            })
        }
    }
}

wrap_client! {
    struct TabClient {
        handlers: Rc<TabHandlers>,
    }

    impl Client {
        fn dialog_handler(&self) -> Option<DialogHandler> {
            crate::guard::run("TabClient::dialog_handler", || Some(self.handlers.dialog.clone()))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            crate::guard::run("TabClient::context_menu_handler", || {
                Some(self.handlers.context_menu.clone())
            })
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            crate::guard::run("TabClient::download_handler", || {
                Some(self.handlers.download.clone())
            })
        }

        fn find_handler(&self) -> Option<FindHandler> {
            crate::guard::run("TabClient::find_handler", || Some(self.handlers.find.clone()))
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            crate::guard::run("TabClient::jsdialog_handler", || {
                Some(self.handlers.jsdialog.clone())
            })
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            crate::guard::run("TabClient::keyboard_handler", || {
                Some(self.handlers.keyboard.clone())
            })
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            crate::guard::run("TabClient::permission_handler", || {
                Some(self.handlers.permission.clone())
            })
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            crate::guard::run("TabClient::render_handler", || Some(self.handlers.render.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            crate::guard::run("TabClient::life_span_handler", || {
                Some(self.handlers.life_span.clone())
            })
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            crate::guard::run("TabClient::load_handler", || Some(self.handlers.load.clone()))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            crate::guard::run("TabClient::display_handler", || Some(self.handlers.display.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            crate::guard::run("TabClient::request_handler", || Some(self.handlers.request.clone()))
        }

        /// The store shim's request (`store.rs`).
        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabClient::on_process_message_received", || {
                let (Some(frame), Some(message)) = (frame, message) else {
                    return 0;
                };
                // A bridge call from an extension page shown as this tab
                // (bridge/pages.rs), or the store shim's request (store.rs).
                #[cfg(any(windows, target_os = "macos"))]
                {
                    // The bridge is lent a clone, not this handler's own.
                    let delegate = self.handlers.view.delegate.clone();
                    if let (Some(lane), Some(browser)) = (delegate.page_lane(), browser.as_deref())
                        && lane.receive(&delegate, browser, frame, message)
                    {
                        return 1;
                    }
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                let _ = browser;
                let Some(request) = crate::store::request_from_message(frame, message) else {
                    return 0;
                };
                self.handlers.view.delegate.store_request(request);
                1
            })
        }
    }
}

/// What a media request asks for, as the model's request: the
/// microphone and the camera of `getUserMedia`. `None` for anything
/// else (capturing the screen or its sound, or nothing at all), which
/// is left to Chromium's default, a refusal.
pub(crate) fn media_request(id: u64, origin: &str, permissions: u32) -> Option<MediaRequest> {
    // The enum itself, not the binding's `get_raw`: that returns the
    // enum's C type, `u32` on macOS and `i32` on Windows, and the
    // handler's bits are `u32` on both.
    use cef::sys::cef_media_access_permission_types_t as Permission;
    let microphone = Permission::CEF_MEDIA_PERMISSION_DEVICE_AUDIO_CAPTURE as u32;
    let camera = Permission::CEF_MEDIA_PERMISSION_DEVICE_VIDEO_CAPTURE as u32;
    if permissions == 0 || permissions & !(microphone | camera) != 0 {
        return None;
    }
    Some(MediaRequest {
        id,
        origin: origin.to_string(),
        microphone: permissions & microphone != 0,
        camera: permissions & camera != 0,
    })
}

wrap_permission_handler! {
    struct TabPermissionHandler {
        view: Rc<ViewState>,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut CefFrame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabPermissionHandler::on_request_media_access_permission", || {
                let Some(callback) = callback else {
                    return 0;
                };
                if self.view.is_panel() {
                    // Nobody can be asked on a panel's behalf: refused.
                    log::info!("refused a media request from {}", self.view.label());
                    return 0;
                }
                let origin = requesting_origin
                    .map(CefString::to_string)
                    .unwrap_or_default();
                let delegate = &self.view.delegate;
                let id = delegate.next_media_request.get();
                let Some(request) = media_request(id, &origin, requested_permissions) else {
                    log::info!(
                        "refused media request of {} (permissions {requested_permissions:#x})",
                        crate::logged_address(&origin)
                    );
                    return 0;
                };
                delegate.next_media_request.set(id + 1);
                log::info!(
                    "media request {id}: {} asks for the {}",
                    crate::logged_address(&origin),
                    request.devices()
                );
                // Reported before the callback is kept: a panic here returns
                // the default (refused), and no callback is left held for a
                // request Chromium has denied. The answer comes on a later
                // turn (`TabHost::answer_media_access`), so the callback is
                // in place by then, held or replayed at `adopt`.
                self.view
                    .report(move |tab| EngineEvent::MediaAccessRequested { tab, request });
                self.view
                    .media_requests
                    .borrow_mut()
                    .insert(id, (callback.clone(), requested_permissions));
                1
            })
        }
    }
}

wrap_render_handler! {
    struct TabRenderHandler {
        view: Rc<ViewState>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            crate::guard::run("TabRenderHandler::view_rect", || {
                if let Some(rect) = rect {
                    let (width, height) = self.view.dip_size.get();
                    rect.x = 0;
                    rect.y = 0;
                    rect.width = width.max(1);
                    rect.height = height.max(1);
                }
            })
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabRenderHandler::screen_info", || {
                let Some(screen_info) = screen_info else {
                    return 0;
                };
                screen_info.device_scale_factor = self.view.scale.get();
                screen_info.depth = 24;
                screen_info.depth_per_component = 8;
                screen_info.is_monochrome = 0;
                let (width, height) = self.view.dip_size.get();
                let rect = Rect {
                    x: 0,
                    y: 0,
                    width: width.max(1),
                    height: height.max(1),
                };
                screen_info.rect = rect.clone();
                screen_info.available_rect = rect;
                1
            })
        }

        fn screen_point(
            &self,
            _browser: Option<&mut Browser>,
            view_x: ::std::os::raw::c_int,
            view_y: ::std::os::raw::c_int,
            screen_x: Option<&mut ::std::os::raw::c_int>,
            screen_y: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabRenderHandler::screen_point", || {
                let (x, y) = screen_point(self.view.origin.get(), (view_x, view_y));
                if let Some(screen_x) = screen_x {
                    *screen_x = x;
                }
                if let Some(screen_y) = screen_y {
                    *screen_y = y;
                }
                1
            })
        }

        fn on_popup_show(&self, browser: Option<&mut Browser>, show: ::std::os::raw::c_int) {
            crate::guard::run("TabRenderHandler::on_popup_show", || {
                // Before the widget's first frame: Chromium paints none
                // while two other views are being painted (C15).
                if let Some(id) = browser.map(|b| b.identifier()) {
                    if show != 0 {
                        popup_pause::opened(id);
                    } else {
                        popup_pause::closed(id);
                    }
                }
                // Logged because its absence is the symptom to look for: a
                // `<select>` that takes the click and opens nothing was
                // never handed to this view as a popup widget.
                log::debug!(
                    "tab {}: popup widget {}",
                    self.view.label(),
                    if show != 0 { "shown" } else { "hidden" }
                );
                self.view.frame.borrow_mut().show_popup(show != 0);
                if show == 0
                    && let Some(accel) = self.view.accel.borrow_mut().as_mut()
                {
                    accel.hide_popup();
                }
                self.view.report(EngineEvent::FrameReady);
            })
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            crate::guard::run("TabRenderHandler::on_popup_size", || {
                if let Some(rect) = rect {
                    log::debug!(
                        "tab {}: popup widget at {},{} sized {}x{} (view scale {})",
                        self.view.label(),
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        self.view.scale.get()
                    );
                    let scale = self.view.scale.get();
                    self.view.frame.borrow_mut().set_popup_rect(
                        (rect.x as f32 * scale).round() as i32,
                        (rect.y as f32 * scale).round() as i32,
                    );
                }
            })
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            crate::guard::run("TabRenderHandler::on_paint", || {
                if buffer.is_null() || width <= 0 || height <= 0 {
                    return;
                }
                let len = width as usize * height as usize * 4;
                // SAFETY: CEF hands a `width * height` BGRA buffer that stays
                // valid for the duration of this callback.
                let pixels = unsafe { std::slice::from_raw_parts(buffer, len) };
                let mut frame = self.view.frame.borrow_mut();
                if type_ == PaintElementType::POPUP {
                    frame.paint_popup(width as u32, height as u32, pixels);
                } else {
                    let rects: Vec<PixelRect> = dirty_rects
                        .unwrap_or_default()
                        .iter()
                        .filter_map(pixel_rect)
                        .collect();
                    frame.paint_view(width as u32, height as u32, pixels, &rects);
                }
                drop(frame);
                crate::gpu::painted();
                self.view.frame_painted();
            })
        }

        // A view made with shared textures (`windowless_info`) is painted
        // here and not through `on_paint`. The surface is lent for this
        // call only: its pixels are copied before it returns
        // (`AccelFrame::paint`).
        #[cfg(target_os = "macos")]
        fn on_accelerated_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&cef::AcceleratedPaintInfo>,
        ) {
            crate::guard::run("TabRenderHandler::on_accelerated_paint", || {
                let Some(info) = info else {
                    return;
                };
                let popup = type_ == PaintElementType::POPUP;
                let painted = self
                    .view
                    .accel
                    .borrow_mut()
                    .as_mut()
                    .is_some_and(|accel| accel.paint(popup, info.shared_texture_io_surface));
                if painted {
                    crate::gpu::painted();
                    self.view.frame_painted();
                }
            })
        }

        // The page started a drag (`dragstart` on a draggable element,
        // a selection, a link, an image). Answering "not handled"
        // makes CEF end the drag at once without `dragend`, which
        // leaves the page in whatever state `dragstart` put it in
        // (an element faded, hidden, or with `pointer-events: none`,
        // until a `dragend` that never comes). So the drag is handled:
        // kept as a session the host carries out with the pointer
        // events it gets anyway (`DragSession`).
        fn start_dragging(
            &self,
            _browser: Option<&mut Browser>,
            drag_data: Option<&mut DragData>,
            allowed_ops: DragOperationsMask,
            x: ::std::os::raw::c_int,
            y: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            // Not handled (0) after a panic: CEF then ends the drag itself,
            // and no `drag_source_*` call is owed.
            crate::guard::run("TabRenderHandler::start_dragging", || {
                let Some(lent) = drag_data else {
                    return 0;
                };
                let data = ImplDragData::clone(lent).unwrap_or_else(|| Clone::clone(lent));
                let scale = self.view.scale.get();
                let to_px = |v: i32| (v as f32 * scale).round() as i32;
                let hotspot = data.image_hotspot();
                let hotspot = (to_px(hotspot.x), to_px(hotspot.y));
                let image = (data.has_image() != 0)
                    .then(|| data.image())
                    .flatten()
                    .and_then(|mut image| drag_image_from(&mut image, scale));
                {
                    let mut frame = self.view.frame.borrow_mut();
                    match image {
                        Some((width, height, bgra)) => {
                            frame.set_drag_image(width, height, &bgra);
                            frame.set_drag_rect(to_px(x) - hotspot.0, to_px(y) - hotspot.1);
                        }
                        None => frame.hide_drag_image(),
                    }
                }
                log::debug!(
                    "tab {}: drag started at ({x}, {y}), allowed {allowed_ops:?}",
                    self.view.label()
                );
                self.view.report(EngineEvent::FrameReady);
                // The session is stored last: after a panic above, the
                // answer is 0 and no `drag_source_*` call follows, so no
                // session may be left behind. The session it replaces (CEF
                // drag data) is let go of after the borrow.
                let displaced = self.view.drag.borrow_mut().replace(DragSession {
                    data,
                    allowed: allowed_ops,
                    entered: false,
                    operation: DragOperationsMask::default(),
                    hotspot,
                    started: Instant::now(),
                });
                drop(displaced);
                1
            })
        }

        // What the page under the pointer would do with a drop (its
        // `dropEffect`), which is the cursor the drag shows.
        fn update_drag_cursor(&self, _browser: Option<&mut Browser>, operation: DragOperationsMask) {
            crate::guard::run("TabRenderHandler::update_drag_cursor", || {
                if let Some(session) = self.view.drag.borrow_mut().as_mut() {
                    session.operation = operation;
                }
                self.view.report(move |tab| EngineEvent::CursorChanged {
                    tab,
                    cursor: drag_cursor(operation),
                });
            })
        }
    }
}

/// The cursor for a drag over somewhere that would do `operation` with
/// a drop: none means no drop here.
pub(crate) fn drag_cursor(operation: DragOperationsMask) -> Cursor {
    if operation.as_ref().0 == cef::sys::cef_drag_operations_mask_t::DRAG_OPERATION_NONE.0 {
        Cursor::NotAllowed
    } else {
        Cursor::Default
    }
}

/// Chromium's drag image at the view's scale as premultiplied BGRA, with
/// its size in pixels.
fn drag_image_from(image: &mut Image, scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    if image.is_empty() != 0 {
        return None;
    }
    let (mut width, mut height) = (0, 0);
    let bitmap = image.as_bitmap(
        scale,
        cef::ColorType::BGRA_8888,
        cef::AlphaType::PREMULTIPLIED,
        Some(&mut width),
        Some(&mut height),
    )?;
    let size = bitmap.size();
    let mut bgra = vec![0u8; size];
    let copied = bitmap.data(Some(&mut bgra), 0);
    if copied != size || width <= 0 || height <= 0 || size != width as usize * height as usize * 4 {
        log::warn!("drag image bitmap has unexpected size");
        return None;
    }
    Some((width as u32, height as u32, bgra))
}

wrap_life_span_handler! {
    struct TabLifeSpanHandler {
        view: Rc<ViewState>,
    }

    impl LifeSpanHandler {
        #[allow(clippy::too_many_arguments)]
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut CefFrame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&cef::PopupFeatures>,
            window_info: Option<&mut cef::WindowInfo>,
            client: Option<&mut Option<Client>>,
            settings: Option<&mut cef::BrowserSettings>,
            _extra_info: Option<&mut Option<cef::DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // Cancelled (1) after a panic: nothing of the popup is set up.
            crate::guard::run_or("TabLifeSpanHandler::on_before_popup", 1, || {
                if self.view.is_panel() {
                    // A panel is no tab and can be nobody's opener: what it
                    // opens is a tab of its window at the URL, as a
                    // Ctrl-clicked link is, and Chromium's popup is
                    // cancelled.
                    self.view.open_elsewhere(target_url, target_disposition);
                    return 1;
                }
                // Chromium creates the popup itself, as one more windowless
                // browser, so the page and its popup keep the handles to each
                // other that the page asked for: `window.open` returns the
                // window and the new page's `window.opener` is set, unless the
                // page or its link asked for `noopener` (a `target=_blank` link
                // implies it), and a later `window.open` or form with the same
                // target name finds it again. The engine cannot tell whether
                // the new page kept its `window.opener`. A sign-in popup
                // answers its opener through exactly those. The model hears of
                // it as a new tab once the browser exists (`on_after_created`).
                let background = match popup_plan(target_disposition) {
                    PopupPlan::Tab { background } => background,
                    PopupPlan::Window => {
                        self.view.open_elsewhere(target_url, target_disposition);
                        return 1;
                    }
                };
                let (Some(opener), Some(window_info), Some(client)) =
                    (self.view.tab(), window_info, client)
                else {
                    // A popup of a popup the model has not adopted yet, or
                    // nowhere to say how to create it: no popup.
                    log::debug!("tab {}: a popup was refused", self.view.label());
                    return 1;
                };
                let view = Rc::new(self.view.popup_of(opener, background));
                let target = self.view.gl_target();
                *window_info = windowless_info(self.view.parent, target.is_some());
                view.accelerate(target);
                if let Some(settings) = settings {
                    apply_tab_settings(settings);
                }
                *client = Some(client_for(view));
                0
            })
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            crate::guard::run("TabLifeSpanHandler::on_after_created", || {
                let delegate = &self.view.delegate;
                delegate.live_browsers.set(delegate.live_browsers.get() + 1);
                log::debug!("tab {}: browser created", self.view.label());
                if let Some(request) = self.view.popup.take()
                    && let Some(browser) = browser
                {
                    delegate.request_popup(
                        request.opener,
                        self.view.clone(),
                        browser.clone(),
                        request.background,
                    );
                }
            })
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            // Let the close proceed (0) after a panic too.
            crate::guard::run("TabLifeSpanHandler::do_close", || {
                if !self.view.closing.get() {
                    // The page closed itself (`window.close()`).
                    if self.view.is_panel() {
                        self.view.retire();
                    }
                    self.view.report(EngineEvent::TabClosed);
                    if !self.view.is_panel() && self.view.downloading() {
                        // Not yet: the browser would take its download with
                        // it. The model closes the tab, and `close_view`
                        // keeps the browser until the download ends.
                        return 1;
                    }
                }
                // Let the close proceed; `on_before_close` follows.
                0
            })
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            crate::guard::run("TabLifeSpanHandler::on_before_close", || {
                let delegate = &self.view.delegate;
                // The scripted runs read this line: a page that stopped
                // reporting has closed only if its browser has.
                log::debug!("tab {}: browser closed", self.view.label());
                delegate
                    .live_browsers
                    .set(delegate.live_browsers.get().saturating_sub(1));
                // The view is going with its browser: what it held for a
                // renderer that is gone is let go of here too, so an
                // unresponsive callback is never left unanswered.
                self.view.let_go();
                if let Some(browser) = browser {
                    delegate.forget_browser(browser);
                }
            })
        }
    }
}

wrap_load_handler! {
    struct TabLoadHandler {
        view: Rc<ViewState>,
    }

    impl LoadHandler {
        // A navigation to another site commits in a new renderer process,
        // and Chromium hands the new widget the view's focus only if the
        // view reports having it, which a windowless view never does. The
        // page then has no focus: no caret in its fields, grey selection,
        // `document.hasFocus()` false, until the window loses and regains
        // focus. Tell the new widget what the shell last told us.
        fn on_load_start(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            _transition_type: TransitionType,
        ) {
            crate::guard::run("TabLoadHandler::on_load_start", || {
                let main_url = frame
                    .as_deref()
                    .filter(|f| f.is_main() != 0)
                    .map(|f| text(f.url()));
                let main = main_url.is_some();
                if main {
                    self.view.paged.set(true);
                }
                if let Some(url) = &main_url {
                    log::debug!(
                        "tab {}: load started at {}",
                        self.view.label(),
                        crate::logged_address(url)
                    );
                }
                if self.view.focused.get()
                    && main
                    && let Some(host) = browser.and_then(|b| b.host())
                {
                    host.set_focus(1);
                }
            })
        }

        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            crate::guard::run("TabLoadHandler::on_loading_state_change", || {
                // A scripted run's page script (a build with the `test-hooks`
                // feature only).
                #[cfg(not(feature = "test-hooks"))]
                let _ = browser;
                #[cfg(feature = "test-hooks")]
                if is_loading == 0
                    && let Ok(script) = std::env::var("NAUTILUS_TEST_PAGE_SCRIPT")
                    && let Some(frame) = browser.and_then(|b| b.main_frame())
                {
                    log::info!("TEST HOOK: running the page script");
                    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
                }
                log::debug!("tab {}: loading = {}", self.view.label(), is_loading != 0);
                self.view.report(move |tab| EngineEvent::LoadStateChanged {
                    tab,
                    state: if is_loading != 0 {
                        LoadState::Loading
                    } else {
                        LoadState::Complete
                    },
                });
                self.view.report(move |tab| EngineEvent::HistoryChanged {
                    tab,
                    can_go_back: can_go_back != 0,
                    can_go_forward: can_go_forward != 0,
                });
            })
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            crate::guard::run("TabLoadHandler::on_load_error", || {
                // A cancelled load (a new navigation, Stop) is not an error.
                if error_code == Errorcode::ABORTED {
                    return;
                }
                let Some(frame) = frame else {
                    return;
                };
                if frame.is_main() == 0 {
                    return;
                }
                // Chromium commits an empty page under the address that
                // failed, says nothing of it in `on_address_change`, and
                // tries again by itself now and then (only the loading
                // state tells of that until a page arrives). The chrome
                // paints the error page over it.
                let detail = error_text.map(CefString::to_string).unwrap_or_default();
                let address = failed_url.map(CefString::to_string).unwrap_or_default();
                log::debug!(
                    "tab {}: {} did not load: {detail}",
                    self.view.label(),
                    crate::logged_address(&address)
                );
                let Ok(url) = Url::parse(&address) else {
                    return;
                };
                let failure = LoadFailure {
                    url,
                    kind: failure_kind(error_code, &detail),
                    detail,
                };
                self.view
                    .report(move |tab| EngineEvent::LoadFailed { tab, failure });
            })
        }
    }
}

/// What a failed load is to the user, by Chromium's error code, and by
/// its name for the many about a certificate (`ERR_CERT_...`).
fn failure_kind(code: Errorcode, name: &str) -> LoadFailureKind {
    match code {
        Errorcode::NAME_NOT_RESOLVED => LoadFailureKind::NameNotFound,
        Errorcode::INTERNET_DISCONNECTED => LoadFailureKind::Offline,
        Errorcode::CONNECTION_REFUSED => LoadFailureKind::Refused,
        Errorcode::CONNECTION_TIMED_OUT | Errorcode::TIMED_OUT => LoadFailureKind::TimedOut,
        Errorcode::SSL_PROTOCOL_ERROR | Errorcode::SSL_VERSION_OR_CIPHER_MISMATCH => {
            LoadFailureKind::Insecure
        }
        _ if name.starts_with("ERR_CERT_") => LoadFailureKind::Insecure,
        _ => LoadFailureKind::Other,
    }
}

wrap_display_handler! {
    struct TabDisplayHandler {
        view: Rc<ViewState>,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            url: Option<&CefString>,
        ) {
            crate::guard::run("TabDisplayHandler::on_address_change", || {
                if frame.is_some_and(|f| f.is_main() == 0) {
                    return;
                }
                if let Some(url) = url.and_then(|u| Url::parse(&u.to_string()).ok()) {
                    self.view.report(move |tab| EngineEvent::UrlChanged {
                        tab,
                        url,
                    });
                }
            })
        }

        // The page started or stopped using the camera or the
        // microphone: Chromium says what it has open now, each time
        // that changes, and osmena's strip marks the tab while anything
        // is.
        fn on_media_access_change(
            &self,
            _browser: Option<&mut Browser>,
            has_video_access: ::std::os::raw::c_int,
            has_audio_access: ::std::os::raw::c_int,
        ) {
            crate::guard::run("TabDisplayHandler::on_media_access_change", || {
                let capture = osmena_core::MediaCapture {
                    microphone: has_audio_access != 0,
                    camera: has_video_access != 0,
                };
                log::debug!("tab {}: media in use: {capture:?}", self.view.label());
                self.view
                    .report(move |tab| EngineEvent::MediaCaptureChanged { tab, capture });
            })
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            crate::guard::run("TabDisplayHandler::on_title_change", || {
                let title = title.map(CefString::to_string).unwrap_or_default();
                // The title's text is a page's: it goes under `web_page_text`,
                // and the recorded line only says how long it is.
                log::debug!(
                    "tab {}: title changed ({} characters)",
                    self.view.label(),
                    title.chars().count()
                );
                log::debug!(
                    target: crate::PAGE_TEXT_TARGET,
                    "tab {}: title {title:?}",
                    self.view.label()
                );
                self.view.report(move |tab| EngineEvent::TitleChanged {
                    tab,
                    title,
                });
            })
        }

        fn on_favicon_urlchange(
            &self,
            browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            crate::guard::run("TabDisplayHandler::on_favicon_urlchange", || {
                let (Some(browser), Some(icon_urls)) = (browser, icon_urls) else {
                    return;
                };
                let Some(host) = browser.host() else {
                    return;
                };
                // The first listed icon; Chromium orders them by preference.
                let Some(first) = strings_of(icon_urls).into_iter().next() else {
                    return;
                };
                let mut callback = FaviconCallback::new(self.view.clone());
                host.download_image(
                    Some(&CefString::from(first.as_str())),
                    1,
                    64,
                    0,
                    Some(&mut callback),
                );
            })
        }

        fn on_status_message(&self, _browser: Option<&mut Browser>, value: Option<&CefString>) {
            crate::guard::run("TabDisplayHandler::on_status_message", || {
                let text = value.map(CefString::to_string).unwrap_or_default();
                self.view
                    .report(move |tab| EngineEvent::StatusChanged { tab, text });
            })
        }

        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            level: LogSeverity,
            message: Option<&CefString>,
            source: Option<&CefString>,
            line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabDisplayHandler::on_console_message", || {
                let (level, said) = crate::page_text_level(match level {
                    LogSeverity::ERROR | LogSeverity::FATAL => crate::PageSaid::Error,
                    LogSeverity::WARNING => crate::PageSaid::Warning,
                    LogSeverity::VERBOSE => crate::PageSaid::Verbose,
                    _ => crate::PageSaid::Info,
                });
                log::log!(
                    target: crate::PAGE_TEXT_TARGET,
                    level,
                    "{said}{} ({}:{line})",
                    message.map(CefString::to_string).unwrap_or_default(),
                    source.map(CefString::to_string).unwrap_or_default()
                );
                1
            })
        }

        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: NativeCursor,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabDisplayHandler::on_cursor_change", || {
                let cursor = cursor_from(type_);
                self.view.cursor.set(cursor);
                self.view.report(move |tab| EngineEvent::CursorChanged {
                    tab,
                    cursor,
                });
                1
            })
        }
    }
}

fn cursor_from(type_: CursorType) -> Cursor {
    match type_ {
        CursorType::HAND => Cursor::Pointer,
        CursorType::IBEAM | CursorType::VERTICALTEXT => Cursor::Text,
        CursorType::CROSS => Cursor::Crosshair,
        CursorType::WAIT => Cursor::Wait,
        CursorType::PROGRESS => Cursor::Progress,
        CursorType::HELP => Cursor::Help,
        CursorType::MOVE | CursorType::MIDDLEPANNING => Cursor::Move,
        CursorType::GRAB => Cursor::Grab,
        CursorType::GRABBING => Cursor::Grabbing,
        CursorType::NOTALLOWED | CursorType::NODROP => Cursor::NotAllowed,
        CursorType::COLUMNRESIZE => Cursor::ColResize,
        CursorType::ROWRESIZE => Cursor::RowResize,
        CursorType::NORTHRESIZE | CursorType::SOUTHRESIZE | CursorType::NORTHSOUTHRESIZE => {
            Cursor::NsResize
        }
        CursorType::EASTRESIZE | CursorType::WESTRESIZE | CursorType::EASTWESTRESIZE => {
            Cursor::EwResize
        }
        CursorType::NORTHEASTRESIZE
        | CursorType::SOUTHWESTRESIZE
        | CursorType::NORTHEASTSOUTHWESTRESIZE => Cursor::NeswResize,
        CursorType::NORTHWESTRESIZE
        | CursorType::SOUTHEASTRESIZE
        | CursorType::NORTHWESTSOUTHEASTRESIZE => Cursor::NwseResize,
        CursorType::ZOOMIN => Cursor::ZoomIn,
        CursorType::ZOOMOUT => Cursor::ZoomOut,
        CursorType::NONE => Cursor::Hidden,
        _ => Cursor::Default,
    }
}

wrap_request_handler! {
    struct TabRequestHandler {
        view: Rc<ViewState>,
    }

    impl RequestHandler {
        /// Every navigation of this tab, before any request goes out.
        /// A main-frame load of a blocked site is cancelled here and
        /// reported, and the model puts the block page up; the blank
        /// page it sits over has no site and passes.
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            // Allowed (0) after a panic: the model's own rule for a blocked
            // site still catches a navigation that gets through (`UrlChanged`).
            crate::guard::run("TabRequestHandler::on_before_browse", || {
                let main_frame = frame.is_some_and(|f| f.is_main() != 0);
                let Some(request) = request else {
                    return 0;
                };
                let url = text(request.url());
                let blocked =
                    blocked_navigation(&self.view.delegate.blocked.borrow(), &url, main_frame);
                match blocked {
                    Some(url) => {
                        log::info!(
                            "tab {}: blocked navigation to {}{}",
                            self.view.label(),
                            crate::logged_url(&url),
                            if is_redirect != 0 { " (a redirect)" } else { "" }
                        );
                        self.view.report(move |tab| EngineEvent::NavigationBlocked {
                            tab,
                            url,
                        });
                        1
                    }
                    None => match external_link(&url) {
                        // An address for another application: Chromium
                        // drops it in an Alloy browser, so it is refused
                        // here and the shell asks whether to hand it to
                        // the system. Only its scheme is logged.
                        Some(link) => {
                            log::info!(
                                "tab {}: a link for another application ({}), from {}",
                                self.view.label(),
                                crate::logged_url(&link),
                                if main_frame { "the page" } else { "a frame" }
                            );
                            self.view
                                .report(move |tab| EngineEvent::ExternalLinkRequested {
                                    tab,
                                    url: link,
                                });
                            1
                        }
                        None => 0,
                    },
                }
            })
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut CefFrame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabRequestHandler::on_open_urlfrom_tab", || {
                // Middle-click and Ctrl-click on links (a tab behind this
                // one), Shift-click (a window), Ctrl+Shift-click (a tab in
                // front).
                self.view.open_elsewhere(target_url, target_disposition);
                1
            })
        }

        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: ::std::os::raw::c_int,
            error_string: Option<&CefString>,
        ) {
            crate::guard::run("TabRequestHandler::on_render_process_terminated", || {
                let what = match status {
                    TerminationStatus::ABNORMAL_TERMINATION => "ended abnormally",
                    TerminationStatus::PROCESS_WAS_KILLED => "was killed",
                    TerminationStatus::PROCESS_CRASHED => "crashed",
                    TerminationStatus::PROCESS_OOM => "ran out of memory",
                    TerminationStatus::LAUNCH_FAILED => "could not be started",
                    TerminationStatus::INTEGRITY_FAILURE => "failed an integrity check",
                    TerminationStatus::EVICTED_FOR_MEMORY => "was ended to free memory",
                    _ => "stopped",
                };
                let detail = error_string.map(CefString::to_string).unwrap_or_default();
                let reason = if detail.is_empty() {
                    format!("The page's renderer process {what} (code {error_code}).")
                } else {
                    format!("The page's renderer process {what}: {detail} (code {error_code}).")
                };
                // A clone: this callback closes its own browser below, and
                // nothing of `self` is read after that.
                let view = self.view.clone();
                log::warn!("tab {}: {reason}", view.label());
                log::error!("tab crashed: {reason}");
                // The id is read before the browser may be closed below.
                let id = browser.as_ref().map(|b| b.identifier());
                let ended = view.renderer_ended();
                let dropped = ended.names();
                if !dropped.is_empty() {
                    log::info!(
                        "tab {}: its renderer ended; dropped {}",
                        view.label(),
                        dropped.join(", ")
                    );
                }
                // Chromium ignores an answer for a page that is gone;
                // cancelling is how its callback is let go of.
                for (callback, _) in ended.media {
                    callback.cancel();
                }
                drop(ended.callback);
                drop(ended.drag);
                drop(ended.menu);
                // A popup widget of this view's is gone with its
                // renderer, and with it the pause of every other view.
                if let Some(id) = id {
                    popup_pause::closed(id);
                }
                if view.is_panel() {
                    // The model closes a panel whose view crashed and sends
                    // no `CloseView` for it: the browser is closed here.
                    view.retire();
                    if let Some(host) = browser.and_then(|b| b.host()) {
                        host.close_browser(1);
                    }
                }
                view.report(move |tab| EngineEvent::TabCrashed {
                    tab,
                    reason,
                });
            })
        }

        // A renderer that stops answering is reported, and its callback is
        // kept until the user answers the bar. Chromium's default (0) is
        // to keep waiting, silently, so a panic before the callback is
        // kept answers that: the bar, if it was shown, has no Wait or Stop
        // behind it and the renderer is waited for as before.
        fn on_render_process_unresponsive(
            &self,
            _browser: Option<&mut Browser>,
            callback: Option<&mut UnresponsiveProcessCallback>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabRequestHandler::on_render_process_unresponsive", || {
                let Some(callback) = callback else {
                    return 0;
                };
                let view = self.view.clone();
                if !view.accepts_unresponsive() {
                    return 0;
                }
                // Kept first, so the bar the next call shows has its Wait
                // and Stop behind it, even if marking the tab panics. Kept
                // until the user answers the bar; a callback from an earlier
                // wait is let go of after the borrow.
                let displaced = view
                    .unresponsive_callback
                    .borrow_mut()
                    .replace(callback.clone());
                drop(displaced);
                view.mark_unresponsive();
                1
            })
        }

        fn on_render_process_responsive(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("TabRequestHandler::on_render_process_responsive", || {
                self.view.clone().answers_again();
            })
        }
    }
}

wrap_context_menu_handler! {
    struct TabContextMenuHandler {
        view: Rc<ViewState>,
    }

    impl ContextMenuHandler {
        /// The shell shows the page's context menu (osmena's, shaped
        /// like Chromium's) from `EngineEvent::ContextMenuRequested`;
        /// CEF's own menu is declined. What the user picks comes back as
        /// a `PageCommand`, which the frame's editing methods and the
        /// host's tools carry out, so CEF's callback is cancelled at
        /// once and only the point is kept.
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut CefFrame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabContextMenuHandler::run_context_menu", || {
                let Some(params) = params else {
                    return 0;
                };
                if let Some(callback) = callback {
                    callback.cancel();
                }
                if self.view.is_panel() {
                    // No context menu in a side panel: CEF's is declined and
                    // the shell is not told.
                    return 1;
                }
                let (x, y) = (params.xcoord(), params.ycoord());
                // The menu it replaces holds a CEF frame: let go of it after the borrow.
                let displaced = self.view.context_menu.borrow_mut().replace(MenuPoint {
                    frame: frame.map(|f| f.clone()),
                    x,
                    y,
                    opened: Instant::now(),
                });
                drop(displaced);
                let scale = self.view.scale.get();
                let context = page_context(params);
                self.view.report(move |tab| EngineEvent::ContextMenuRequested {
                    tab,
                    position: Some((x as f32 * scale, y as f32 * scale)),
                    context,
                });
                1
            })
        }
    }
}

/// What CEF found under the pointer, in the model's terms.
fn page_context(params: &ContextMenuParams) -> PageContext {
    use cef::sys::cef_context_menu_edit_state_flags_t as Edit;
    use cef::sys::cef_context_menu_media_state_flags_t as MediaFlag;
    use cef::sys::cef_context_menu_type_flags_t as Kind;

    let kinds = params.type_flags().as_ref().0;
    let is = |kind: Kind| kinds & kind.0 != 0;
    let link = is(Kind::CM_TYPEFLAG_LINK)
        .then(|| text(params.link_url()))
        .and_then(|url| Url::parse(&url).ok());
    let media = if is(Kind::CM_TYPEFLAG_MEDIA) {
        let media_type = params.media_type();
        let kind = if media_type == ContextMenuMediaType::IMAGE {
            Some(MediaKind::Image)
        } else if media_type == ContextMenuMediaType::VIDEO {
            Some(MediaKind::Video)
        } else if media_type == ContextMenuMediaType::AUDIO {
            Some(MediaKind::Audio)
        } else {
            None
        };
        let state = params.media_state_flags().as_ref().0;
        let has = |flag: MediaFlag| state & flag.0 != 0;
        kind.zip(Url::parse(&text(params.source_url())).ok())
            .map(|(kind, src)| {
                let toggles = kind != MediaKind::Image;
                Media {
                    kind,
                    src,
                    looping: (toggles && has(MediaFlag::CM_MEDIAFLAG_CAN_LOOP))
                        .then(|| has(MediaFlag::CM_MEDIAFLAG_LOOP)),
                    controls: (toggles && has(MediaFlag::CM_MEDIAFLAG_CAN_TOGGLE_CONTROLS))
                        .then(|| has(MediaFlag::CM_MEDIAFLAG_CONTROLS)),
                }
            })
    } else {
        None
    };
    let selection = is(Kind::CM_TYPEFLAG_SELECTION).then(|| text(params.selection_text()));
    let editable = (params.is_editable() != 0).then(|| {
        let flags = params.edit_state_flags().as_ref().0;
        let can = |flag: Edit| flags & flag.0 != 0;
        EditState {
            can_undo: can(Edit::CM_EDITFLAG_CAN_UNDO),
            can_redo: can(Edit::CM_EDITFLAG_CAN_REDO),
            can_cut: can(Edit::CM_EDITFLAG_CAN_CUT),
            can_copy: can(Edit::CM_EDITFLAG_CAN_COPY),
            can_paste: can(Edit::CM_EDITFLAG_CAN_PASTE),
            can_delete: can(Edit::CM_EDITFLAG_CAN_DELETE),
            can_select_all: can(Edit::CM_EDITFLAG_CAN_SELECT_ALL),
        }
    });
    let word = text(params.misspelled_word());
    let misspelling = (!word.is_empty()).then(|| {
        let mut suggestions = CefStringList::new();
        params.dictionary_suggestions(Some(&mut suggestions));
        Misspelling {
            word,
            suggestions: suggestions.into_iter().map(|s| s.to_string()).collect(),
        }
    });
    PageContext {
        link,
        media,
        selection,
        editable,
        misspelling,
    }
}

/// The navigation `on_before_browse` cancels: a main-frame load of a
/// URL on a blocked site. A subframe passes (nothing is blocked
/// inside a page), and so does anything that is no web page, since
/// `BlockedSites::site_for` gives nothing outside `http` and
/// `https`: `about:`, `data:`, `view-source:`, Chromium's own
/// `chrome:` and `devtools:` pages, extension pages, and text that
/// is no URL. Over plain text so tests need no CEF.
pub(crate) fn blocked_navigation(sites: &BlockedSites, url: &str, main_frame: bool) -> Option<Url> {
    if !main_frame {
        return None;
    }
    let url = Url::parse(url).ok()?;
    sites.blocks(&url)?;
    Some(url)
}

/// Schemes Chromium shows itself. Any other is an address for another
/// application (`zoommtg:`, `mailto:`), which an Alloy browser drops
/// unless the embedder hands it to the system.
const CHROMIUM_SCHEMES: &[&str] = &[
    "http",
    "https",
    "ws",
    "wss",
    "file",
    "filesystem",
    "data",
    "blob",
    "about",
    "javascript",
    "view-source",
    "chrome",
    "chrome-extension",
    "chrome-untrusted",
    "chrome-error",
    "chrome-search",
    "devtools",
];

/// The navigation `on_before_browse` refuses and reports as a link for
/// another application: one to a URL whose scheme Chromium does not
/// show, from any frame. Over plain text so tests need no CEF.
pub(crate) fn external_link(url: &str) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    (!CHROMIUM_SCHEMES.contains(&url.scheme())).then_some(url)
}

/// A string CEF hands back, as Rust text.
fn text(s: CefStringUserfree) -> String {
    CefString::from(&s).to_string()
}

// The keyboard handler's `os_event` is a Windows `MSG` there and a bare
// pointer (an `NSEvent`) on macOS; the signature must match the
// binding's exactly, so the handler is declared once per platform and
// the work is in `unhandled_key`.
#[cfg(not(target_os = "macos"))]
wrap_keyboard_handler! {
    struct TabKeyboardHandler {
        view: Rc<ViewState>,
    }

    impl KeyboardHandler {
        fn on_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::MSG>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabKeyboardHandler::on_key_event", || {
                unhandled_key(&self.view, browser, event)
            })
        }
    }
}

#[cfg(target_os = "macos")]
wrap_keyboard_handler! {
    struct TabKeyboardHandler {
        view: Rc<ViewState>,
    }

    impl KeyboardHandler {
        fn on_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: *mut u8,
        ) -> ::std::os::raw::c_int {
            // Handled (1) after a panic: an unhandled answer would offer the
            // key to the menu bar (C7), which is what this handler prevents.
            crate::guard::run_or("TabKeyboardHandler::on_key_event", 1, || {
                mac_unhandled_key(&self.view, browser, event)
            })
        }
    }
}

/// macOS: a key the page did not handle, which `unhandled_key` has had,
/// is answered as handled, always. CEF's next step for it
/// (`HandleKeyboardEvent` in its native platform delegate) offers it to
/// the application's menu bar with `performKeyEquivalent:`, but what it
/// offers is the synthetic `NSEvent` it made from the CEF key event this
/// crate sent, with no modifier flags at all for a plain key, and
/// AppKit's hidden items in every Edit menu, "Emoji & Symbols" (fn-E)
/// and "Start Dictation…" (fn-D), match such an E or D: typing into a
/// page opened the emoji palette, and the dictation prompt, every so
/// often (C7 in `docs/upstream-issues.md`). Nothing is lost by stopping
/// here: the menu bar already had the real event, since AppKit offers
/// every key-down to the menus before the window sees it (that is how
/// Ctrl+Cmd+Space still opens the palette).
#[cfg(target_os = "macos")]
fn mac_unhandled_key(
    view: &ViewState,
    browser: Option<&mut Browser>,
    event: Option<&KeyEvent>,
) -> ::std::os::raw::c_int {
    unhandled_key(view, browser, event);
    1
}

/// A key the page did not handle. On macOS the editing chords (Cmd+Z,
/// Shift+Cmd+Z, Cmd+X, Cmd+C, Cmd+V, Shift+Cmd+V and Opt+Shift+Cmd+V,
/// Cmd+A) are the
/// application's Edit menu's, not the renderer's: Blink leaves them to
/// the browser, which Chromium serves from its menu. osmena's menu bar
/// normally takes them before the page sees them; a chord that reaches
/// the page anyway is carried out here on the focused frame, after the
/// page had its chance (a page that handles the key itself is not
/// second-guessed). Windows and Linux renderers handle these chords
/// themselves, so nothing happens there.
///
/// Every other press the page left alone is told to the shell
/// (`EngineEvent::KeyUnhandled`, `INFO.unhandled_keys`), named by the
/// key the shell sent (`input::SentKeys`): osmena gives a page the key
/// of a browser command that is not reserved before it runs the command
/// (Cmd+F, which a document editor answers with its own find), and runs
/// it on this word. A press the page cancelled never comes here, so
/// nothing is said and nothing runs. An editing chord carried out above
/// is not reported: it was used.
fn unhandled_key(
    view: &ViewState,
    browser: Option<&mut Browser>,
    event: Option<&KeyEvent>,
) -> ::std::os::raw::c_int {
    let Some(event) = event else {
        return 0;
    };
    let Some(command) = mac_edit_command(event) else {
        report_unhandled(view, event);
        return 0;
    };
    let Some(frame) = browser.and_then(|b| b.focused_frame()) else {
        return 0;
    };
    match command {
        EditCommand::Undo => frame.undo(),
        EditCommand::Redo => frame.redo(),
        EditCommand::Cut => frame.cut(),
        EditCommand::Copy => frame.copy(),
        EditCommand::Paste => frame.paste(),
        EditCommand::PastePlain => frame.paste_and_match_style(),
        EditCommand::SelectAll => frame.select_all(),
    }
    1
}

/// Tell the shell that the page left `event` alone, if it is a key-down
/// of a key the shell sent this view.
fn report_unhandled(view: &ViewState, event: &KeyEvent) {
    if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
        return;
    }
    let code = view
        .sent_keys
        .borrow()
        .code_of(event.native_key_code, event.windows_key_code);
    let Some(code) = code else {
        return;
    };
    log::debug!("tab {}: the page left {code} alone", view.label());
    view.report(move |tab| EngineEvent::KeyUnhandled { tab, code });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditCommand {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    PastePlain,
    SelectAll,
}

/// The macOS editing command a Cmd chord stands for, if it is one and
/// this is macOS (elsewhere the renderer handled it already, or it is
/// not a shortcut).
fn mac_edit_command(event: &KeyEvent) -> Option<EditCommand> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    if event.type_ != KeyEventType::RAWKEYDOWN && event.type_ != KeyEventType::KEYDOWN {
        return None;
    }
    edit_command(event.modifiers, event.windows_key_code)
}

/// The editing command for a Cmd chord: `modifiers` are CEF event
/// flags, `key` the Windows virtual-key code CEF derives on every
/// platform.
fn edit_command(modifiers: u32, key: i32) -> Option<EditCommand> {
    let command = modifiers & input::FLAG_COMMAND != 0;
    let control = modifiers & input::FLAG_CONTROL != 0;
    if !command || control {
        return None;
    }
    let shift = modifiers & input::FLAG_SHIFT != 0;
    // Option belongs to one chord: Opt+Shift+Cmd+V, the menu bar's key
    // equivalent for Paste and Match Style, which `host::page_command`
    // sends the page (`input::edit_key`). Shift+Cmd+V, which no menu
    // entry has, is the same command when the page leaves it alone.
    if modifiers & input::FLAG_ALT != 0 {
        return (key == 0x56 && shift).then_some(EditCommand::PastePlain);
    }
    match (key, shift) {
        (0x5A, false) => Some(EditCommand::Undo),
        (0x5A, true) => Some(EditCommand::Redo),
        (0x58, false) => Some(EditCommand::Cut),
        (0x43, false) => Some(EditCommand::Copy),
        (0x56, false) => Some(EditCommand::Paste),
        (0x56, true) => Some(EditCommand::PastePlain),
        (0x41, false) => Some(EditCommand::SelectAll),
        _ => None,
    }
}

wrap_find_handler! {
    struct TabFindHandler {
        view: Rc<ViewState>,
    }

    impl FindHandler {
        /// Where the search stands: Chromium reports as it counts, the
        /// count growing, then once more with `final_update`.
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            final_update: ::std::os::raw::c_int,
        ) {
            crate::guard::run("TabFindHandler::on_find_result", || {
                self.view.report(move |tab| EngineEvent::FindResult {
                    tab,
                    current: u32::try_from(active_match_ordinal).unwrap_or(0),
                    total: u32::try_from(count).unwrap_or(0),
                    final_update: final_update != 0,
                });
            })
        }
    }
}

// A closed tab whose browser stays for a download has its page unloaded
// (`DelegateState::close_view`), and that page can no longer ask anything:
// "Leave site?" is answered yes, and its other dialogs are not shown. For
// every other tab the answer is 0, CEF's own dialogs, as with no handler.
wrap_jsdialog_handler! {
    struct TabJsdialogHandler {
        view: Rc<ViewState>,
    }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            _dialog_type: JsdialogType,
            _message_text: Option<&CefString>,
            _default_prompt_text: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabJsdialogHandler::on_jsdialog", || {
                if self.view.lingering.get()
                    && let Some(suppress) = suppress_message
                {
                    *suppress = 1;
                }
                0
            })
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabJsdialogHandler::on_before_unload_dialog", || {
                match callback {
                    Some(callback) if self.view.lingering.get() => {
                        callback.cont(1, None);
                        1
                    }
                    _ => 0,
                }
            })
        }
    }
}

wrap_download_handler! {
    struct TabDownloadHandler {
        view: Rc<ViewState>,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("TabDownloadHandler::can_download", || 1)
        }

        /// Every download (a link to a file, "Save … as") goes to the
        /// directory the shell named, under its suggested name (made
        /// unique), or asks where to save when the shell said so (or
        /// said nothing yet).
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            // A panic leaves the download's callback unanswered, and the
            // answer is 0 (not handled).
            crate::guard::run("TabDownloadHandler::on_before_download", || {
                let suggested = suggested_name.map(CefString::to_string).unwrap_or_default();
                if let Some(item) = download_item {
                    // The run log names the download's address and type; the
                    // suggested name is a page's, and goes to stderr only.
                    log::info!(
                        "download started from {} ({})",
                        crate::logged_address(&CefString::from(&item.url()).to_string()),
                        crate::mime_token(&CefString::from(&item.mime_type()).to_string())
                    );
                    log::info!(
                        target: crate::PAGE_TEXT_TARGET,
                        "download suggested the name {suggested:?}"
                    );
                }
                let Some(callback) = callback else {
                    return 0;
                };
                let policy = self.view.delegate.download_policy.borrow().clone();
                // A Save As dialog belongs to the tab: that tab goes once the
                // place is chosen (`on_download_updated`).
                if policy.as_ref().is_some_and(|policy| !policy.ask) {
                    self.view.was_download();
                }
                match policy {
                    Some(policy) => {
                        let name = if suggested.is_empty() {
                            "download".to_string()
                        } else {
                            suggested
                        };
                        let path = unique_path(&policy.directory, &name);
                        callback.cont(
                            Some(&CefString::from(path.to_string_lossy().as_ref())),
                            i32::from(policy.ask),
                        );
                    }
                    None => callback.cont(None, 1),
                }
                1
            })
        }

        /// Every change goes to the model as a report; the callback that
        /// cancels, pauses or resumes is kept while the download goes.
        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            crate::guard::run("TabDownloadHandler::on_download_updated", || {
                let Some(item) = download_item else {
                    return;
                };
                let id = item.id();
                // The chosen path once known, else the suggested name, else
                // the URL's last segment.
                let last_segment = |text: String| {
                    text.rsplit(['/', '\\'])
                        .find(|part| !part.is_empty())
                        .map(|part| part.split('?').next().unwrap_or(part).to_string())
                        .unwrap_or_default()
                };
                let full_path = text(item.full_path());
                let mut name = last_segment(full_path.clone());
                if name.is_empty() {
                    name = text(item.suggested_file_name());
                }
                // The address the user asked for, not the signed one a
                // redirect landed on, so a retry works after it expires.
                let mut url_text = text(item.original_url());
                if url_text.is_empty() {
                    url_text = text(item.url());
                }
                if name.is_empty() {
                    name = last_segment(url_text.clone());
                }
                let state = if item.is_complete() != 0 {
                    DownloadState::Complete
                } else if item.is_canceled() != 0 {
                    DownloadState::Cancelled
                } else if item.is_interrupted() != 0 {
                    DownloadState::Interrupted(interrupt_text(item.interrupt_reason()))
                } else if item.is_paused() != 0 {
                    DownloadState::Paused
                } else {
                    DownloadState::InProgress
                };
                // What is displaced or removed is let go of after the borrow: it
                // holds a CEF callback.
                let displaced = {
                    let mut downloads = self.view.delegate.downloads.borrow_mut();
                    match (&state, callback) {
                        (DownloadState::InProgress | DownloadState::Paused, Some(callback)) => {
                            downloads.insert(id, callback.clone())
                        }
                        _ => downloads.remove(&id),
                    }
                };
                drop(displaced);
                let running = matches!(state, DownloadState::InProgress | DownloadState::Paused);
                self.view.note_download(id, running);
                if !full_path.is_empty() || !running {
                    self.view.was_download();
                }
                let Ok(url) = Url::parse(&url_text) else {
                    return;
                };
                let total = u64::try_from(item.total_bytes()).ok().filter(|t| *t > 0);
                self.view.push(EngineEvent::DownloadUpdated {
                    id,
                    report: DownloadReport {
                        name,
                        url,
                        path: (!full_path.is_empty()).then(|| PathBuf::from(full_path)),
                        received: u64::try_from(item.received_bytes()).unwrap_or(0),
                        total,
                        speed: u64::try_from(item.current_speed()).unwrap_or(0),
                        state,
                    },
                });
            })
        }
    }
}

/// `dir/name`, or `dir/name (2).ext` and so on when the name is taken.
fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("some number is free")
}

/// Chromium's interrupt reason as a short phrase ("file access denied"):
/// the variant's name (`DownloadInterruptReason(CEF_DOWNLOAD_INTERRUPT_
/// REASON_FILE_ACCESS_DENIED)` in its `Debug` form) without the prefix.
fn interrupt_text(reason: cef::DownloadInterruptReason) -> String {
    let raw = format!("{reason:?}");
    let inner = raw
        .split_once('(')
        .map(|(_, rest)| rest.trim_end_matches(')'))
        .unwrap_or(&raw);
    let name = inner.trim_start_matches("CEF_DOWNLOAD_INTERRUPT_REASON_");
    name.to_ascii_lowercase().replace('_', " ")
}

wrap_download_image_callback! {
    struct FaviconCallback {
        view: Rc<ViewState>,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: ::std::os::raw::c_int,
            image: Option<&mut Image>,
        ) {
            crate::guard::run("FaviconCallback::on_download_image_finished", || {
                let Some(image) = image else {
                    return;
                };
                if let Some(favicon) = image_from(image) {
                    self.view.report(move |tab| EngineEvent::FaviconChanged {
                        tab,
                        favicon,
                    });
                }
            })
        }
    }
}

// The image the user asked to copy ("Copy image"), once Chromium has
// it: the shell puts it on the clipboard.
wrap_download_image_callback! {
    pub(crate) struct ClipboardImageCallback {
        view: Rc<ViewState>,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            image_url: Option<&CefString>,
            _http_status_code: ::std::os::raw::c_int,
            image: Option<&mut Image>,
        ) {
            crate::guard::run("ClipboardImageCallback::on_download_image_finished", || {
                match image.and_then(image_from) {
                    Some(image) => self.view.push(EngineEvent::ClipboardImage(image)),
                    None => log::warn!(
                        "cannot copy the image at {}",
                        crate::logged_address(
                            &image_url.map(CefString::to_string).unwrap_or_default()
                        )
                    ),
                }
            })
        }
    }
}

/// The strings of a list CEF lent to a handler, read through the list's
/// raw handle. The obvious `list.clone().into_iter()` yields nothing:
/// the cef crate (154.5.0) clones a borrowed list by copying the
/// opaque struct behind its pointer, and the copy has no handle to
/// read from (`docs/upstream-issues.md`).
pub(crate) fn strings_of(list: &mut CefStringList) -> Vec<String> {
    let handle: *mut cef::sys::_cef_string_list_t = list.into();
    if handle.is_null() {
        return Vec::new();
    }
    // SAFETY: `handle` is the live list CEF passed to the handler, and
    // `value` is a zeroed string the list fills with its own copy,
    // which `cef_string_utf16_clear` releases once read.
    unsafe {
        let count = cef::sys::cef_string_list_size(handle);
        (0..count)
            .filter_map(|index| {
                let mut value: cef::sys::cef_string_utf16_t = std::mem::zeroed();
                if cef::sys::cef_string_list_value(handle, index, &mut value) == 0 {
                    return None;
                }
                let string = CefString::from(std::ptr::from_ref(&value)).to_string();
                cef::sys::cef_string_utf16_clear(&mut value);
                Some(string)
            })
            .collect()
    }
}

/// Chromium's image at scale 1 as straight RGBA8.
fn image_from(image: &mut Image) -> Option<RgbaImage> {
    if image.is_empty() != 0 {
        return None;
    }
    let (mut width, mut height) = (0, 0);
    let bitmap = image.as_bitmap(
        1.0,
        cef::ColorType::RGBA_8888,
        cef::AlphaType::POSTMULTIPLIED,
        Some(&mut width),
        Some(&mut height),
    )?;
    let size = bitmap.size();
    let mut rgba = vec![0u8; size];
    let copied = bitmap.data(Some(&mut rgba), 0);
    if copied != size || width <= 0 || height <= 0 || size != width as usize * height as usize * 4 {
        log::warn!("favicon bitmap has unexpected size");
        return None;
    }
    Some(RgbaImage {
        width: width as u32,
        height: height as u32,
        rgba: rgba.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::FRAME_RELEASE_AFTER;
    #[cfg(not(target_os = "macos"))]
    use super::strings_of;
    use super::{
        DelegateState, ENGINE_TOKEN, EditCommand, PopupPlan, ViewState, edit_command, failure_kind,
        media_request, popup_plan,
    };
    use crate::panel::PanelNotice;
    use cef::WindowOpenDisposition;
    use osmena_core::{
        EngineEvent, ExtensionReply, ExtensionRequest, SleepRefusal, SleepVerdict, TabId, WindowId,
    };
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    #[test]
    fn a_renderers_end_leaves_the_view_holding_nothing() {
        let delegate = Rc::new(DelegateState::default());
        let view = view(&delegate, TabId(3));
        // What can be built without Chromium: hovering files, a menu
        // point with no frame, the mark of a renderer that stopped
        // answering. A drag session and a media request hold CEF
        // objects; the same method takes them (read its body).
        view.files_over.set(true);
        view.files_seen.set(Some(std::time::Instant::now()));
        let displaced = view.context_menu.borrow_mut().replace(super::MenuPoint {
            frame: None,
            x: 30,
            y: 40,
            opened: std::time::Instant::now(),
        });
        drop(displaced);
        view.unresponsive_since.set(Some(std::time::Instant::now()));

        let ended = view.renderer_ended();
        assert_eq!(
            ended.names(),
            ["hovering files", "menu point", "unresponsive mark"]
        );
        assert!(!view.files_over.get());
        assert!(view.files_seen.get().is_none());
        assert!(view.context_menu.borrow().is_none());
        assert!(view.drag.borrow().is_none());
        assert!(view.media_requests.borrow().is_empty());
        assert!(view.unresponsive_since.get().is_none());
        assert!(view.unresponsive_callback.borrow().is_none());

        assert!(
            view.renderer_ended().names().is_empty(),
            "nothing is dropped twice"
        );
    }

    #[test]
    fn only_a_tab_says_its_page_stopped_answering() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        assert!(tab.accepts_unresponsive());
        tab.mark_unresponsive();
        assert!(tab.unresponsive_since.get().is_some());
        let events = delegate.drain();
        assert!(matches!(
            events.as_slice(),
            [EngineEvent::TabUnresponsive {
                tab: TabId(5),
                unresponsive: true
            }]
        ));

        tab.answers_again();
        assert!(tab.unresponsive_since.get().is_none());
        assert!(matches!(
            delegate.drain().as_slice(),
            [EngineEvent::TabUnresponsive {
                tab: TabId(5),
                unresponsive: false
            }]
        ));
        tab.answers_again();
        assert!(delegate.drain().is_empty(), "said once");

        // A side panel's view may not report it (`panel_reports`), so the
        // handler returns before it keeps a callback, and Chromium goes on waiting.
        let panel = panel_view(&delegate, TabId(9), Some(TabId(5)));
        assert!(!panel.accepts_unresponsive());
        assert!(panel.unresponsive_since.get().is_none());
        assert!(delegate.drain().is_empty());
    }

    fn painted(view: &ViewState) {
        view.frame.borrow_mut().paint_view(1, 1, &[1, 2, 3, 4], &[]);
    }

    #[test]
    fn a_view_hidden_long_enough_lets_its_frame_go() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let hidden_at = Instant::now();
        tab.note_hidden(hidden_at);
        let just_short = hidden_at + FRAME_RELEASE_AFTER - Duration::from_secs(1);
        assert!(!tab.release_frame(just_short));
        assert!(!tab.frame.borrow().is_empty());
        assert!(tab.release_frame(hidden_at + FRAME_RELEASE_AFTER));
        assert!(tab.frame.borrow().is_empty());
        assert!(
            !tab.release_frame(hidden_at + FRAME_RELEASE_AFTER * 2),
            "nothing left to let go"
        );
    }

    #[test]
    fn a_shown_view_keeps_its_frame_and_starts_over_when_hidden_again() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let start = Instant::now();
        tab.note_hidden(start);
        tab.note_shown();
        assert!(!tab.release_frame(start + FRAME_RELEASE_AFTER * 2), "shown");
        let again = start + FRAME_RELEASE_AFTER * 3;
        tab.note_hidden(again);
        assert!(
            !tab.release_frame(again + Duration::from_secs(5)),
            "a fresh wait"
        );
        assert!(tab.release_frame(again + FRAME_RELEASE_AFTER));
    }

    #[test]
    fn hiding_twice_keeps_the_first_time() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let start = Instant::now();
        tab.note_hidden(start);
        tab.note_hidden(start + Duration::from_secs(20));
        assert!(tab.release_frame(start + FRAME_RELEASE_AFTER));
    }

    #[test]
    fn a_debugged_or_paused_view_keeps_its_frame() {
        let delegate = Rc::new(DelegateState::default());
        let start = Instant::now();
        let late = start + FRAME_RELEASE_AFTER * 2;

        let debugged = view(&delegate, TabId(5));
        painted(&debugged);
        debugged.note_hidden(start);
        debugged.debugged.set(true);
        assert!(
            !debugged.release_frame(late),
            "a debugger keeps it painting"
        );
        debugged.debugged.set(false);
        assert!(debugged.release_frame(late));

        let paused = view(&delegate, TabId(6));
        painted(&paused);
        paused.note_hidden(start);
        paused.paused.set(true);
        assert!(!paused.release_frame(late), "paused for a popup widget");
    }

    #[test]
    fn the_tab_its_window_shows_keeps_its_frame_while_the_window_is_covered() {
        let delegate = Rc::new(DelegateState::default());
        let start = Instant::now();
        let late = start + FRAME_RELEASE_AFTER * 4;
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        // Hidden because its window was covered or minimised.
        tab.note_hidden(start);
        tab.covered.set(true);
        assert!(!tab.release_frame(late), "still its window's tab");
        assert!(!tab.frame.borrow().is_empty());
        // Another tab was switched to in the covered window: a plain hide.
        tab.note_hidden(late);
        assert!(!tab.covered.get(), "behind another tab now");
        assert!(tab.release_frame(late), "and hidden since the cover");
    }

    #[test]
    fn showing_a_view_ends_its_cover() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        tab.note_hidden(Instant::now());
        tab.covered.set(true);
        tab.note_shown();
        assert!(!tab.covered.get() && !tab.hidden.get());
    }

    /// A tab already hidden behind another, and then the window's active
    /// tab by a cover, keeps its frame however long the cover lasts; its
    /// first hidden time stands, so a later plain hide releases it at once.
    #[test]
    fn a_view_already_hidden_behind_another_keeps_its_frame_once_covered() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let start = Instant::now();
        tab.note_hidden(start);
        tab.note_covered(start + FRAME_RELEASE_AFTER - Duration::from_secs(1));
        assert!(tab.covered.get());
        let long_after = start + FRAME_RELEASE_AFTER * 4;
        assert!(
            !tab.release_frame(long_after),
            "the window's tab keeps it however long"
        );
        assert!(!tab.frame.borrow().is_empty());
        // Behind another tab again: the first hide stands, so the frame
        // is released at that very instant, not a second later.
        tab.note_hidden(start + FRAME_RELEASE_AFTER);
        assert!(!tab.covered.get(), "behind another again");
        assert!(
            tab.release_frame(start + FRAME_RELEASE_AFTER),
            "hidden since the first hide, 30 s before the cover ended"
        );
    }

    /// A view covered while shown starts its wait at the cover.
    #[test]
    fn a_view_covered_while_shown_waits_from_the_cover() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let start = Instant::now();
        tab.note_covered(start);
        assert!(tab.hidden.get(), "a covered view is hidden");
        assert!(tab.covered.get());
        assert!(
            !tab.release_frame(start + FRAME_RELEASE_AFTER * 2),
            "covered"
        );
        // A plain hide with no show in between: the wait began at the
        // cover, so it is over at this instant.
        tab.note_hidden(start + FRAME_RELEASE_AFTER);
        assert!(!tab.covered.get(), "behind another now");
        assert!(
            tab.release_frame(start + FRAME_RELEASE_AFTER),
            "hidden since the cover, 30 s before"
        );

        // A second view covered at the same instant and plain-hidden a
        // second short of the release: the wait runs from the cover, so it
        // is not yet released at the hide and is released at the instant
        // the cover's wait ends.
        let second = view(&delegate, TabId(6));
        painted(&second);
        second.note_covered(start);
        second.note_hidden(start + FRAME_RELEASE_AFTER - Duration::from_secs(1));
        assert!(
            !second.release_frame(start + FRAME_RELEASE_AFTER - Duration::from_secs(1)),
            "a second short of the cover's wait"
        );
        assert!(
            second.release_frame(start + FRAME_RELEASE_AFTER),
            "the cover's wait ends 30 s after the cover, not after the hide"
        );
    }

    /// A paint that arrives after the release (a debugger's, or one in
    /// flight when the view was hidden) fills the frame again, and the
    /// next sweep that finds it hidden long enough lets it go again.
    #[test]
    fn a_paint_after_the_release_fills_the_frame_and_the_next_sweep_lets_it_go() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        painted(&tab);
        let start = Instant::now();
        tab.note_hidden(start);
        let released_at = start + FRAME_RELEASE_AFTER;
        assert!(tab.release_frame(released_at));
        painted(&tab);
        assert!(!tab.frame.borrow().is_empty(), "the late paint is kept");
        assert!(
            tab.release_frame(released_at + Duration::from_secs(1)),
            "the next due sweep lets it go again"
        );
        assert!(tab.frame.borrow().is_empty());
    }

    #[test]
    fn a_popup_remembers_who_opened_it_until_it_is_gone() {
        let delegate = Rc::new(DelegateState::default());
        let opener = view(&delegate, TabId(5));
        let popup = opener.popup_of(TabId(5), false);
        assert!(popup.is_open_popup_of(TabId(5)));
        assert!(!popup.is_open_popup_of(TabId(6)));
        assert!(
            !opener.is_open_popup_of(TabId(5)),
            "a tab is not its own popup"
        );
        popup.gone.set(true);
        assert!(!popup.is_open_popup_of(TabId(5)));
        let closing = opener.popup_of(TabId(5), false);
        closing.closing.set(true);
        assert!(
            !closing.is_open_popup_of(TabId(5)),
            "a popup that is closing is not open, though it is not gone yet"
        );
    }

    #[test]
    fn a_tabs_running_downloads_are_counted_until_they_end() {
        let delegate = DelegateState::default();
        delegate.note_download(11, Some(TabId(5)), true);
        delegate.note_download(12, Some(TabId(5)), true);
        delegate.note_download(13, Some(TabId(6)), true);
        assert_eq!(delegate.downloads_of(TabId(5)), 2);
        delegate.note_download(11, Some(TabId(5)), false);
        assert_eq!(delegate.downloads_of(TabId(5)), 1);
        delegate.note_download(12, None, true);
        assert_eq!(
            delegate.downloads_of(TabId(5)),
            0,
            "a view with no tab owns nothing"
        );
        assert_eq!(delegate.downloads_of(TabId(6)), 1);
    }

    #[test]
    fn a_view_is_downloading_until_its_last_download_ends() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        assert!(!tab.downloading());
        tab.note_download(11, true);
        tab.note_download(12, true);
        tab.note_download(11, false);
        assert!(tab.downloading());
        assert_eq!(delegate.downloads_of(TabId(5)), 1);
        // The tab closes and the browser stays: the download is the
        // view's still, and no tab's.
        tab.linger();
        tab.note_download(12, true);
        assert!(tab.downloading());
        assert_eq!(delegate.downloads_of(TabId(5)), 0);
        tab.note_download(12, false);
        assert!(!tab.downloading());
    }

    #[test]
    fn a_closed_tabs_view_that_stays_reports_nothing_as_a_tab() {
        let delegate = Rc::new(DelegateState::default());
        let tab = view(&delegate, TabId(5));
        tab.report(EngineEvent::TabClosed);
        assert_eq!(delegate.drain().len(), 1);
        tab.linger();
        tab.report(EngineEvent::TabClosed);
        assert!(delegate.drain().is_empty());
    }

    #[test]
    fn only_a_tab_a_page_opened_that_never_had_a_page_was_a_download() {
        let was = |event: &EngineEvent| {
            matches!(
                event,
                EngineEvent::TabWasDownload {
                    tab: TabId(6),
                    opener: TabId(5)
                }
            )
        };
        let delegate = Rc::new(DelegateState::default());
        let opener = view(&delegate, TabId(5));
        // A tab the user opened keeps its place.
        opener.was_download();
        assert!(delegate.drain().is_empty());
        // A popup's is said once, and held until it is a tab.
        let popup = opener.popup_of(TabId(5), false);
        popup.was_download();
        popup.was_download();
        assert!(delegate.drain().is_empty());
        popup.adopt(TabId(6));
        let said = delegate.drain();
        assert!(said.len() == 1 && was(&said[0]), "{said:?}");
        // One that shows a page is a tab like any other.
        let page = opener.popup_of(TabId(5), false);
        page.adopt(TabId(6));
        page.paged.set(true);
        page.was_download();
        assert!(delegate.drain().is_empty());
    }

    fn sleep_answers(delegate: &DelegateState) -> Vec<(TabId, SleepVerdict)> {
        delegate
            .drain()
            .into_iter()
            .filter_map(|event| match event {
                EngineEvent::SleepAnswer { tab, verdict } => Some((tab, verdict)),
                _ => None,
            })
            .collect()
    }

    const MAY: &[u8] =
        br#"{"result":{"type":"object","value":{"audio":false,"edits":false,"document":false}}}"#;

    const EDITED: &[u8] =
        br#"{"result":{"type":"object","value":{"audio":false,"edits":true,"document":false}}}"#;

    /// A tab the engine knows nothing against, as the re-read finds it.
    fn quiet_reading() -> crate::sleep::SleepReading {
        crate::sleep::SleepReading {
            tab: true,
            ..crate::sleep::SleepReading::default()
        }
    }

    /// The engine's turn, with every tab still open and quiet.
    fn settle(delegate: &DelegateState, now: Instant) {
        delegate.settle_sleeps(now, &|_| Some(quiet_reading()));
    }

    /// A tab asked about again before its first question was answered:
    /// the first ends with nobody told, and its page's answer, however
    /// late, is never taken for the second's.
    #[test]
    fn a_second_question_for_a_tab_ends_the_first_and_takes_none_of_its_answer() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        // The first page's answer is in, not yet settled.
        delegate.sleep_answered(1_000_001, true, MAY);
        delegate.begin_sleep_ask(1_000_002, TabId(5), asked, None);
        assert_eq!(
            delegate.sleep_asks.borrow().len(),
            1,
            "one question per tab in flight"
        );
        assert!(
            sleep_answers(&delegate).is_empty(),
            "the first question is not answered: the model waits for the second's"
        );
        settle(&delegate, asked + Duration::from_millis(50));
        assert!(
            sleep_answers(&delegate).is_empty(),
            "the first page's waiting answer is dropped with its question"
        );
        // And one that comes after the second was asked.
        delegate.sleep_answered(1_000_001, true, MAY);
        settle(&delegate, asked + Duration::from_millis(60));
        assert!(
            sleep_answers(&delegate).is_empty(),
            "the first page's late answer is dropped too"
        );
        assert!(delegate.sleeps_pending(), "the second still waits");
        delegate.sleep_answered(1_000_002, true, EDITED);
        settle(&delegate, asked + Duration::from_millis(70));
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::Refused(SleepRefusal::FormEdits))],
            "the second question gets its own page's answer, once"
        );
        settle(&delegate, asked + Duration::from_secs(10));
        assert!(sleep_answers(&delegate).is_empty(), "answered once");
    }

    #[test]
    fn a_second_question_leaves_another_tabs_question_alone() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        delegate.begin_sleep_ask(1_000_003, TabId(5), asked, None);
        delegate.sleep_answered(1_000_002, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(6), SleepVerdict::May)]
        );
    }

    /// The page said yes, but while it answered the tab started something
    /// the engine refuses for (here a download): the refusal wins.
    #[test]
    fn a_yes_that_a_fresh_reading_refuses_is_a_refusal() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.sleep_answered(1_000_001, true, MAY);
        let reread = std::cell::Cell::new(0);
        delegate.settle_sleeps(asked + Duration::from_millis(50), &|tab| {
            reread.set(reread.get() + 1);
            assert_eq!(tab, TabId(5));
            Some(crate::sleep::SleepReading {
                downloads: 1,
                ..quiet_reading()
            })
        });
        assert_eq!(reread.get(), 1, "read again once, for the yes");
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::Refused(SleepRefusal::Download))]
        );
        assert!(!delegate.sleeps_pending());
    }

    /// Only a yes is read again: a page's own refusal and a question that
    /// ran out of time are answered as they are.
    #[test]
    fn only_a_yes_is_read_again() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        delegate.sleep_answered(1_000_001, true, EDITED);
        delegate.settle_sleeps(asked + crate::sleep::SLEEP_WAIT, &|_| {
            panic!("a refusal is not read again")
        });
        let mut answers = sleep_answers(&delegate);
        answers.sort_by_key(|(tab, _)| tab.0);
        assert_eq!(
            answers,
            vec![
                (TabId(5), SleepVerdict::Refused(SleepRefusal::FormEdits)),
                (TabId(6), SleepVerdict::Refused(SleepRefusal::NoAnswer)),
            ]
        );
    }

    /// The tab's view went while its page answered: it was closed, and a
    /// closed tab's question ends with nobody to tell.
    #[test]
    fn a_yes_for_a_view_that_is_gone_is_answered_to_nobody() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.sleep_answered(1_000_001, true, MAY);
        delegate.settle_sleeps(asked + Duration::from_millis(50), &|_| None);
        assert!(sleep_answers(&delegate).is_empty());
        assert!(!delegate.sleeps_pending(), "the question is over");
        settle(&delegate, asked + Duration::from_secs(10));
        assert!(sleep_answers(&delegate).is_empty(), "and stays so");
    }

    #[test]
    fn a_pages_answer_becomes_the_tabs_verdict_at_the_next_turn() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        assert!(
            delegate.sleeps_pending(),
            "a question is pending once asked"
        );
        delegate.sleep_answered(1_000_001, true, MAY);
        assert!(
            sleep_answers(&delegate).is_empty(),
            "not inside the callback"
        );
        assert!(
            delegate.sleeps_pending(),
            "still pending after the answer, until the turn settles it"
        );
        settle(&delegate, asked + Duration::from_millis(50));
        assert!(!delegate.sleeps_pending(), "settled at the turn");
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::May)]
        );
        settle(&delegate, asked + Duration::from_secs(10));
        assert!(sleep_answers(&delegate).is_empty(), "answered once");
    }

    #[test]
    fn a_result_for_another_question_is_not_this_ones() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.sleep_answered(1, true, MAY);
        delegate.sleep_answered(1_000_009, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        assert!(sleep_answers(&delegate).is_empty());
    }

    #[test]
    fn a_page_that_does_not_answer_in_time_is_no_answer() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        settle(
            &delegate,
            asked + crate::sleep::SLEEP_WAIT - Duration::from_millis(1),
        );
        assert!(sleep_answers(&delegate).is_empty());
        settle(&delegate, asked + crate::sleep::SLEEP_WAIT);
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::Refused(SleepRefusal::NoAnswer))]
        );
        // The page's answer, too late.
        delegate.sleep_answered(1_000_001, true, MAY);
        settle(&delegate, asked + Duration::from_secs(5));
        assert!(sleep_answers(&delegate).is_empty());
    }

    #[test]
    fn a_question_cef_renumbered_is_answered_under_its_new_number() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.renumber_sleep_ask(1_000_001, 1_000_040);
        delegate.sleep_answered(1_000_040, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::May)]
        );
    }

    #[test]
    fn two_questions_renumbered_onto_one_number_both_end_as_no_answer() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        delegate.renumber_sleep_ask(1_000_001, 1_000_002);
        let mut answers = sleep_answers(&delegate);
        answers.sort_by_key(|(tab, _)| tab.0);
        assert_eq!(
            answers,
            vec![
                (TabId(5), SleepVerdict::Refused(SleepRefusal::NoAnswer)),
                (TabId(6), SleepVerdict::Refused(SleepRefusal::NoAnswer)),
            ],
            "both questions end at once, each tab told once"
        );
        assert!(
            !delegate.sleeps_pending(),
            "nothing is left under the number"
        );
        // An answer under that number can be either tab's page's: no tab
        // gets it.
        delegate.sleep_answered(1_000_002, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        settle(&delegate, asked + Duration::from_secs(10));
        assert!(
            sleep_answers(&delegate).is_empty(),
            "an answer under the shared number is dropped"
        );
    }

    #[test]
    fn an_answer_waiting_under_a_number_is_dropped_when_questions_collide_on_it() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        // The second tab's page answered before the first question moved.
        delegate.sleep_answered(1_000_002, true, MAY);
        delegate.renumber_sleep_ask(1_000_001, 1_000_002);
        assert!(
            delegate.sleep_results.borrow().is_empty(),
            "the waiting answer is discarded by the renumbering"
        );
        settle(&delegate, asked + Duration::from_millis(50));
        settle(&delegate, asked + Duration::from_secs(10));
        let mut answers = sleep_answers(&delegate);
        answers.sort_by_key(|(tab, _)| tab.0);
        assert_eq!(
            answers,
            vec![
                (TabId(5), SleepVerdict::Refused(SleepRefusal::NoAnswer)),
                (TabId(6), SleepVerdict::Refused(SleepRefusal::NoAnswer)),
            ],
            "neither tab gets the waiting answer; each is told once"
        );
    }

    #[test]
    fn renumbering_a_question_onto_its_own_number_changes_nothing() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.renumber_sleep_ask(1_000_001, 1_000_001);
        assert!(sleep_answers(&delegate).is_empty(), "nothing is ended");
        delegate.sleep_answered(1_000_001, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::May)]
        );
    }

    #[test]
    fn renumbering_a_question_nobody_asked_changes_nothing() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        delegate.renumber_sleep_ask(1_000_001, 1_000_002);
        assert!(sleep_answers(&delegate).is_empty(), "nothing is ended");
        delegate.sleep_answered(1_000_002, true, MAY);
        settle(&delegate, asked + Duration::from_millis(50));
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(6), SleepVerdict::May)]
        );
    }

    #[test]
    fn a_question_that_could_not_be_sent_and_a_closed_tabs_question() {
        let delegate = DelegateState::default();
        let asked = Instant::now();
        delegate.begin_sleep_ask(1_000_001, TabId(5), asked, None);
        delegate.fail_sleep_ask(1_000_001);
        assert_eq!(
            sleep_answers(&delegate),
            vec![(TabId(5), SleepVerdict::Refused(SleepRefusal::NoAnswer))]
        );
        delegate.begin_sleep_ask(1_000_002, TabId(6), asked, None);
        delegate.forget_sleep_asks(TabId(6));
        settle(&delegate, asked + Duration::from_secs(10));
        assert!(
            sleep_answers(&delegate).is_empty(),
            "the tab is gone: nobody to tell"
        );
    }

    fn view(delegate: &Rc<DelegateState>, tab: TabId) -> ViewState {
        // SAFETY: a window handle is a pointer (or a pointer-sized id) on
        // every platform, and all-zero is its "no window"; nothing here
        // hands it to Chromium.
        let parent = unsafe { std::mem::zeroed() };
        ViewState::new(
            tab,
            delegate.clone(),
            parent,
            (800, 600),
            2.0,
            Rc::new(Cell::new((10, 20))),
        )
    }

    fn panel_view(delegate: &Rc<DelegateState>, view: TabId, shown: Option<TabId>) -> ViewState {
        // SAFETY: as in `view`: all-zero is "no window" and nothing here
        // hands it to Chromium.
        let parent = unsafe { std::mem::zeroed() };
        ViewState::panel(
            view,
            delegate.clone(),
            parent,
            (360, 600),
            2.0,
            Rc::new(Cell::new((930, 216))),
            Rc::new(Cell::new(shown)),
        )
    }

    #[test]
    fn a_panels_view_reports_its_pixels_and_its_end_but_is_no_tab() {
        let delegate = Rc::new(DelegateState::default());
        let panel = panel_view(&delegate, TabId(9), Some(TabId(4)));
        assert!(panel.is_panel());
        assert!(
            panel.hidden.get(),
            "a panel starts hidden, as create_view tells it"
        );
        assert_eq!(panel.tab(), Some(TabId(9)));
        panel.report(|tab| EngineEvent::TitleChanged {
            tab,
            title: "Panel".to_string(),
        });
        panel.report(|tab| EngineEvent::LoadStateChanged {
            tab,
            state: osmena_core::LoadState::Complete,
        });
        panel.report(EngineEvent::FrameReady);
        panel.report(EngineEvent::TabClosed);
        assert_eq!(
            delegate.drain(),
            [
                EngineEvent::FrameReady(TabId(9)),
                EngineEvent::TabClosed(TabId(9)),
            ]
        );
        // A tab's view is not filtered.
        assert!(!view(&delegate, TabId(4)).is_panel());
    }

    #[test]
    fn what_a_panel_opens_is_opened_by_the_windows_shown_tab() {
        let delegate = Rc::new(DelegateState::default());
        assert_eq!(view(&delegate, TabId(4)).opener(), Some(TabId(4)));
        assert_eq!(
            panel_view(&delegate, TabId(9), Some(TabId(4))).opener(),
            Some(TabId(4))
        );
        // No tab has been shown yet: nothing to open beside.
        assert_eq!(panel_view(&delegate, TabId(9), None).opener(), None);
    }

    #[test]
    fn a_panel_that_ends_by_itself_leaves_the_registry_once() {
        let delegate = Rc::new(DelegateState::default());
        let request = ExtensionRequest::OpenSidePanel {
            window: WindowId(1),
            tab: None,
            page: "panel.html".to_string(),
        };
        delegate.request_of_engine("ext", request.clone());
        let events = delegate.drain();
        let [
            EngineEvent::ExtensionRequest {
                token,
                extension,
                request: sent,
            },
        ] = &events[..]
        else {
            panic!("one request expected: {events:?}");
        };
        assert_ne!(token & ENGINE_TOKEN, 0);
        assert_eq!((extension.as_str(), sent), ("ext", &request));

        assert!(delegate.panel_opened(TabId(9), "ext", "panel.html"));
        // The engine's own token: the reply is the engine's to drop.
        assert!(delegate.note_reply(*token, &ExtensionReply::Done));
        assert_eq!(
            delegate.panels.borrow().window_of(TabId(9)),
            Some(WindowId(1))
        );

        let panel = panel_view(&delegate, TabId(9), None);
        panel.retire();
        panel.retire();
        assert!(panel.gone.get());
        assert!(panel.closing.get());
        assert_eq!(delegate.panels.borrow().window_of(TabId(9)), None);
        let notices = delegate.take_panel_notices();
        assert!(matches!(
            &notices[..],
            [PanelNotice::Opened(_), PanelNotice::Closed(_)]
        ));
        // An extension's own token is not the engine's.
        assert!(!delegate.note_reply(7, &ExtensionReply::Done));
    }

    #[test]
    fn a_popup_is_a_tab_chromium_creates_unless_it_asks_for_a_window() {
        assert_eq!(
            popup_plan(WindowOpenDisposition::NEW_POPUP),
            PopupPlan::Tab { background: false }
        );
        assert_eq!(
            popup_plan(WindowOpenDisposition::NEW_FOREGROUND_TAB),
            PopupPlan::Tab { background: false }
        );
        assert_eq!(
            popup_plan(WindowOpenDisposition::NEW_BACKGROUND_TAB),
            PopupPlan::Tab { background: true }
        );
        assert_eq!(
            popup_plan(WindowOpenDisposition::NEW_WINDOW),
            PopupPlan::Window
        );
    }

    #[test]
    fn a_tabs_view_reports_at_once() {
        let delegate = Rc::new(DelegateState::default());
        let view = view(&delegate, TabId(4));
        view.report(EngineEvent::FrameReady);
        assert_eq!(delegate.drain(), [EngineEvent::FrameReady(TabId(4))]);
    }

    #[test]
    fn a_painted_frame_is_announced_only_for_a_view_the_shell_shows() {
        let delegate = Rc::new(DelegateState::default());
        let view = view(&delegate, TabId(4));
        view.frame_painted();
        assert_eq!(delegate.drain(), [EngineEvent::FrameReady(TabId(4))]);
        // Behind another tab, painted only because a debugger is on it:
        // its frames redraw no window.
        view.hidden.set(true);
        view.debugged.set(true);
        assert!(!view.wants_hidden());
        view.frame_painted();
        assert_eq!(delegate.drain(), []);
        // Shown again, its next frame is announced.
        view.hidden.set(false);
        view.frame_painted();
        assert_eq!(delegate.drain(), [EngineEvent::FrameReady(TabId(4))]);
    }

    #[test]
    fn a_popups_view_holds_its_events_until_it_is_adopted_as_a_tab() {
        let delegate = Rc::new(DelegateState::default());
        let opener = view(&delegate, TabId(4));
        let popup = opener.popup_of(TabId(4), false);
        assert_eq!(popup.tab(), None);
        assert_eq!(popup.dip_size.get(), (800, 600));
        assert!(Rc::ptr_eq(&popup.origin, &opener.origin));

        // What the popup's browser says before the model knows it.
        popup.report(|tab| EngineEvent::TitleChanged {
            tab,
            title: "Sign in".to_string(),
        });
        popup.report(EngineEvent::TabClosed);
        assert!(delegate.drain().is_empty(), "no tab to report them for yet");

        popup.adopt(TabId(9));
        assert_eq!(popup.tab(), Some(TabId(9)));
        assert_eq!(
            delegate.drain(),
            [
                EngineEvent::TitleChanged {
                    tab: TabId(9),
                    title: "Sign in".to_string(),
                },
                EngineEvent::TabClosed(TabId(9)),
            ]
        );
        popup.report(EngineEvent::FrameReady);
        assert_eq!(delegate.drain(), [EngineEvent::FrameReady(TabId(9))]);
    }
    #[cfg(not(target_os = "macos"))]
    use cef::CefStringList;

    /// Chromium's bits: 1 the microphone, 2 the camera, 4 and 8 the
    /// screen's sound and picture.
    #[test]
    fn a_media_request_is_the_microphone_and_the_camera_or_nothing() {
        let mic = media_request(3, "https://a.example", 1).unwrap();
        assert_eq!((mic.id, mic.origin.as_str()), (3, "https://a.example"));
        assert!(mic.microphone && !mic.camera);
        let camera = media_request(4, "https://a.example", 2).unwrap();
        assert!(!camera.microphone && camera.camera);
        let both = media_request(5, "https://a.example", 3).unwrap();
        assert!(both.microphone && both.camera);
        // Screen capture, alone or with a device, and an empty request
        // are not asked about: Chromium's default refuses them.
        for other in [0, 4, 8, 12, 5, 10] {
            assert_eq!(media_request(6, "https://a.example", other), None);
        }
    }

    /// Calls into libcef, which on macOS is loaded at run time from the
    /// app bundle (`LibraryLoader` in `engine.rs`): a test binary there
    /// has no library to call and crashes, so the test runs elsewhere.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_lent_string_list_is_read_through_its_handle() {
        let mut list = CefStringList::new();
        assert!(list.append("https://a.test/icon.png"));
        assert!(list.append("https://a.test/icon.svg"));
        assert_eq!(
            strings_of(&mut list),
            ["https://a.test/icon.png", "https://a.test/icon.svg"]
        );
        assert!(strings_of(&mut CefStringList::new()).is_empty());
    }
    use crate::input::{FLAG_ALT, FLAG_COMMAND, FLAG_CONTROL, FLAG_SHIFT};

    #[test]
    fn a_failed_load_is_told_apart_by_what_the_user_can_do() {
        use cef::Errorcode;
        use osmena_core::LoadFailureKind as Kind;
        for (code, name, kind) in [
            (
                Errorcode::NAME_NOT_RESOLVED,
                "ERR_NAME_NOT_RESOLVED",
                Kind::NameNotFound,
            ),
            (
                Errorcode::INTERNET_DISCONNECTED,
                "ERR_INTERNET_DISCONNECTED",
                Kind::Offline,
            ),
            (
                Errorcode::CONNECTION_REFUSED,
                "ERR_CONNECTION_REFUSED",
                Kind::Refused,
            ),
            (
                Errorcode::CONNECTION_TIMED_OUT,
                "ERR_CONNECTION_TIMED_OUT",
                Kind::TimedOut,
            ),
            (
                Errorcode::CERT_DATE_INVALID,
                "ERR_CERT_DATE_INVALID",
                Kind::Insecure,
            ),
            (Errorcode::EMPTY_RESPONSE, "ERR_EMPTY_RESPONSE", Kind::Other),
        ] {
            assert_eq!(failure_kind(code, name), kind, "{name}");
        }
    }

    #[test]
    fn cmd_chords_name_the_edit_menu_commands() {
        assert_eq!(edit_command(FLAG_COMMAND, 0x43), Some(EditCommand::Copy));
        assert_eq!(edit_command(FLAG_COMMAND, 0x56), Some(EditCommand::Paste));
        assert_eq!(
            edit_command(FLAG_COMMAND | FLAG_SHIFT, 0x56),
            Some(EditCommand::PastePlain)
        );
        assert_eq!(edit_command(FLAG_COMMAND, 0x58), Some(EditCommand::Cut));
        assert_eq!(
            edit_command(FLAG_COMMAND, 0x41),
            Some(EditCommand::SelectAll)
        );
        assert_eq!(edit_command(FLAG_COMMAND, 0x5A), Some(EditCommand::Undo));
        assert_eq!(
            edit_command(FLAG_COMMAND | FLAG_SHIFT, 0x5A),
            Some(EditCommand::Redo)
        );
    }

    #[test]
    fn the_key_sent_for_an_editing_command_is_read_back_as_that_command() {
        // `host::page_command` sends the page the key (`input::edit_key`);
        // a page that leaves it alone hands it to `unhandled_key`, which
        // must read the same command off it, or the menu bar's Undo
        // would do nothing, or something else.
        use osmena_core::PageCommand;
        for (command, edit) in [
            (PageCommand::Undo, EditCommand::Undo),
            (PageCommand::Redo, EditCommand::Redo),
            (PageCommand::Cut, EditCommand::Cut),
            (PageCommand::Copy, EditCommand::Copy),
            (PageCommand::Paste, EditCommand::Paste),
            (PageCommand::PasteAsPlainText, EditCommand::PastePlain),
            (PageCommand::SelectAll, EditCommand::SelectAll),
        ] {
            let press = crate::input::edit_key(&command).expect("an editing key");
            let events = crate::input::key_events(&press);
            assert_eq!(
                edit_command(events[0].modifiers, events[0].windows_key_code),
                Some(edit),
                "{command:?}"
            );
        }
    }

    #[test]
    fn other_chords_are_left_alone() {
        // Ctrl+C is the renderer's own on Windows and Linux.
        assert_eq!(edit_command(FLAG_CONTROL, 0x43), None);
        // Cmd+Option+C and Cmd+Ctrl+C mean something else.
        assert_eq!(edit_command(FLAG_COMMAND | FLAG_ALT, 0x43), None);
        assert_eq!(edit_command(FLAG_COMMAND | FLAG_CONTROL, 0x43), None);
        // Option is part of one chord only, the menu bar's Paste and
        // Match Style: Opt+Shift+Cmd+V.
        assert_eq!(
            edit_command(FLAG_COMMAND | FLAG_ALT | FLAG_SHIFT, 0x56),
            Some(EditCommand::PastePlain)
        );
        assert_eq!(edit_command(FLAG_COMMAND | FLAG_ALT, 0x56), None);
        assert_eq!(
            edit_command(FLAG_COMMAND | FLAG_ALT | FLAG_SHIFT, 0x5A),
            None
        );
        assert_eq!(edit_command(FLAG_COMMAND | FLAG_ALT, 0x5A), None);
        assert_eq!(
            edit_command(FLAG_COMMAND | FLAG_ALT | FLAG_SHIFT | FLAG_CONTROL, 0x56),
            None
        );
        // Shift+Cmd+C is not a shortcut here.
        assert_eq!(edit_command(FLAG_COMMAND | FLAG_SHIFT, 0x43), None);
        assert_eq!(edit_command(FLAG_COMMAND, 0x42), None);
        assert_eq!(edit_command(0, 0x43), None);
    }

    use super::{blocked_navigation, external_link};
    use osmena_core::BlockedSites;

    fn blocking(site: &str) -> BlockedSites {
        let mut b = BlockedSites::default();
        b.add(site);
        b
    }

    #[test]
    fn a_main_frame_load_of_a_blocked_site_or_its_subdomain_is_cancelled() {
        let b = blocking("example.com");
        let hit = blocked_navigation(&b, "https://example.com/page", true).unwrap();
        assert_eq!(hit.as_str(), "https://example.com/page");
        assert!(blocked_navigation(&b, "https://www.example.com/", true).is_some());
        assert!(blocked_navigation(&b, "http://m.example.com:8080/x?y", true).is_some());
        assert!(blocked_navigation(&b, "https://notexample.com/", true).is_none());
        assert!(blocked_navigation(&b, "https://example.org/", true).is_none());
    }

    #[test]
    fn subframes_and_pages_without_a_site_pass() {
        let mut b = blocking("example.com");
        assert!(blocked_navigation(&b, "https://example.com/", false).is_none());
        // Even with the engine pages' "hosts" in the list, they pass:
        // only web pages have sites.
        b.add("extensions");
        b.add("devtools");
        b.add("abcdefghijklmnop");
        for url in [
            "about:blank",
            "data:text/html,<a href='https://example.com/'>x</a>",
            "view-source:https://example.com/",
            "chrome://extensions/",
            "devtools://devtools/bundled/inspector.html",
            "chrome-extension://abcdefghijklmnop/popup.html",
            "not a url",
        ] {
            assert!(blocked_navigation(&b, url, true).is_none(), "{url}");
        }
    }

    #[test]
    fn a_scheme_chromium_does_not_show_is_a_link_for_another_application() {
        for url in [
            "zoommtg://us06web.zoom.us/join?action=join&confno=1&pwd=x",
            "mailto:someone@example.com",
            "msteams:/l/meetup-join/x",
            "tel:+15551234567",
            "slack://open",
        ] {
            assert_eq!(
                external_link(url).map(|u| u.to_string()),
                Some(url.to_string()),
                "{url}"
            );
        }
        for url in [
            "https://zoom.us/j/1",
            "http://example.com/",
            "file:///tmp/a.html",
            "about:blank",
            "data:text/html,x",
            "blob:https://example.com/0",
            "javascript:void(0)",
            "view-source:https://example.com/",
            "chrome://extensions/",
            "chrome-error://chromewebdata/",
            "devtools://devtools/bundled/inspector.html",
            "chrome-extension://abcdefghijklmnop/popup.html",
            "not a url",
        ] {
            assert!(external_link(url).is_none(), "{url}");
        }
    }
}
