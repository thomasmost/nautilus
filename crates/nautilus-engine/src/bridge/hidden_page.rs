//! A hidden page: a windowless browser nobody paints, in which the engine
//! evaluates scripts (each bridged extension's relay page, and the helper
//! extension's page). Its CEF handlers report to the `Bridge` that owns it,
//! each naming the page by its key and generation. A handler hands the
//! bridge a copy of its key and calls through a clone of its `Rc`: the
//! bridge can close the page inside the call, which drops the handler.

use std::cell::Cell;
use std::rc::Rc;

use cef::rc::Rc as _;
use cef::{
    Browser, BrowserSettings, CefString, Client, DevToolsMessageObserver, DialogHandler,
    DisplayHandler, Frame, ImplBrowser, ImplBrowserHost, ImplClient, ImplDevToolsMessageObserver,
    ImplDisplayHandler, ImplFrame, ImplLifeSpanHandler, ImplLoadHandler, ImplRenderHandler,
    ImplRequestHandler, LifeSpanHandler, LoadHandler, LogSeverity, Rect, Registration,
    RenderHandler, RequestHandler, TerminationStatus, WindowInfo, WrapClient,
    WrapDevToolsMessageObserver, WrapDisplayHandler, WrapLifeSpanHandler, WrapLoadHandler,
    WrapRenderHandler, WrapRequestHandler, wrap_client, wrap_dev_tools_message_observer,
    wrap_display_handler, wrap_life_span_handler, wrap_load_handler, wrap_render_handler,
    wrap_request_handler,
};

use super::relay::Bridge;
use crate::delegate::DelegateState;

#[cfg(target_os = "macos")]
fn no_window() -> cef::sys::cef_window_handle_t {
    std::ptr::null_mut()
}

#[cfg(windows)]
fn no_window() -> cef::sys::cef_window_handle_t {
    cef::sys::HWND(std::ptr::null_mut())
}

/// A page in a windowless browser that is never shown.
pub(super) struct HiddenPage {
    pub(super) browser: Browser,
    /// Tells this page from an earlier one under the same key: a callback
    /// from a page that is gone must not change its successor.
    pub(super) generation: u64,
    /// The DevTools observer stays registered while this lives.
    _devtools: Option<Registration>,
    /// Its main frame finished loading.
    pub(super) ready: Cell<bool>,
}

impl HiddenPage {
    pub(super) fn open(
        bridge: &Rc<Bridge>,
        key: &str,
        url: &str,
        generation: u64,
    ) -> Option<HiddenPage> {
        let mut client = PageClient::new(
            PageRender::new(),
            PageLife::new(
                bridge.delegate.clone(),
                bridge.clone(),
                key.to_string(),
                generation,
            ),
            PageLoad::new(bridge.clone(), key.to_string(), generation),
            PageDisplay::new(key.to_string()),
            bridge.delegate.dialog_handler(),
            PageRequest::new(bridge.clone(), key.to_string(), generation),
        );
        let window_info = WindowInfo::default().set_as_windowless(no_window());
        let settings = BrowserSettings {
            windowless_frame_rate: 1,
            ..BrowserSettings::default()
        };
        let mut context = bridge.delegate.request_context();
        let browser = cef::browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&CefString::from(url)),
            Some(&settings),
            None,
            context.as_mut(),
        )?;
        let mut observer = PageDevTools::new(bridge.clone(), key.to_string(), generation);
        let devtools = browser
            .host()
            .and_then(|host| host.add_dev_tools_message_observer(Some(&mut observer)));
        log::debug!(
            "bridge: page {key} opening at {}",
            crate::logged_address(url)
        );
        // Told it is hidden, for good: nothing here needs a frame. A
        // windowless view that is not hidden counts as showing, whoever
        // looks at it: against the surfaces Chromium keeps for hidden
        // tabs (C16) and against a popup widget's painting (C15).
        if let Some(host) = browser.host() {
            host.was_hidden(1);
        }
        Some(HiddenPage {
            browser,
            generation,
            _devtools: devtools,
            ready: Cell::new(false),
        })
    }

    /// Evaluate `expression` (a promise is awaited, the value returned
    /// by value) as DevTools message `id`; the id the answer will carry.
    pub(super) fn evaluate(browser: &Browser, id: i32, expression: &str) -> Option<i32> {
        // CEF keeps `id` when it is not below this browser's next id, and
        // otherwise uses that next id (`Bridge::evaluate` has the rule).
        crate::devtools::evaluate(&browser.host()?, id, expression)
    }

    pub(super) fn close(&self) {
        if let Some(host) = self.browser.host() {
            host.close_browser(1);
        }
    }
}

wrap_client! {
    struct PageClient {
        render: RenderHandler,
        life: LifeSpanHandler,
        load: LoadHandler,
        display: DisplayHandler,
        dialog: DialogHandler,
        request: RequestHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            crate::guard::run("PageClient::render_handler", || Some(self.render.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            crate::guard::run("PageClient::life_span_handler", || Some(self.life.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            crate::guard::run("PageClient::load_handler", || Some(self.load.clone()))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            crate::guard::run("PageClient::display_handler", || Some(self.display.clone()))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            crate::guard::run("PageClient::dialog_handler", || Some(self.dialog.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            crate::guard::run("PageClient::request_handler", || Some(self.request.clone()))
        }
    }
}

// A windowless browser must have a render handler that names a view
// rectangle; nothing is done with what it paints.
wrap_render_handler! {
    struct PageRender;

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            crate::guard::run("PageRender::view_rect", || {
                if let Some(rect) = rect {
                    rect.x = 0;
                    rect.y = 0;
                    rect.width = 16;
                    rect.height = 16;
                }
            })
        }
    }
}

wrap_life_span_handler! {
    struct PageLife {
        delegate: Rc<DelegateState>,
        bridge: Rc<Bridge>,
        key: String,
        generation: u64,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("PageLife::on_after_created", || {
                self.delegate.add_live(1);
            })
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("PageLife::on_before_close", || {
                self.delegate.add_live(-1);
                // Closed by the engine, the page is already gone and this is
                // a no-op; closed underneath (an extension reload), it goes.
                let (bridge, key) = (self.bridge.clone(), self.key.clone());
                bridge.page_gone(&key, self.generation, "it closed", false);
            })
        }
    }
}

// A renderer that terminates takes the page's script with it; the browser
// itself stays until it is closed, so the page is closed too.
wrap_request_handler! {
    struct PageRequest {
        bridge: Rc<Bridge>,
        key: String,
        generation: u64,
    }

    impl RequestHandler {
        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: ::std::os::raw::c_int,
            _error_string: Option<&CefString>,
        ) {
            crate::guard::run("PageRequest::on_render_process_terminated", || {
                let (bridge, key) = (self.bridge.clone(), self.key.clone());
                bridge.page_gone(&key, self.generation, "its renderer terminated", true);
            })
        }
    }
}

wrap_load_handler! {
    struct PageLoad {
        bridge: Rc<Bridge>,
        key: String,
        generation: u64,
    }

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: ::std::os::raw::c_int,
        ) {
            crate::guard::run("PageLoad::on_load_end", || {
                if frame.is_some_and(|f| f.is_main() != 0) {
                    let (bridge, key) = (self.bridge.clone(), self.key.clone());
                    bridge.page_ready(&key, self.generation);
                }
            })
        }
    }
}

wrap_display_handler! {
    struct PageDisplay {
        key: String,
    }

    impl DisplayHandler {
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            crate::guard::run("PageDisplay::on_console_message", || {
                log::debug!(
                    target: crate::PAGE_TEXT_TARGET,
                    "bridge: page {} says: {}",
                    self.key,
                    message.map(CefString::to_string).unwrap_or_default()
                );
                1
            })
        }
    }
}

wrap_dev_tools_message_observer! {
    struct PageDevTools {
        bridge: Rc<Bridge>,
        key: String,
        generation: u64,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            crate::guard::run("PageDevTools::on_dev_tools_method_result", || {
                // The bridge may close this page inside the call (a delivery
                // that was not acknowledged, a page with no script), and that
                // drops this observer: it is given copies, never `self`'s own.
                let (bridge, key) = (self.bridge.clone(), self.key.clone());
                bridge.page_result(
                    &key,
                    self.generation,
                    message_id,
                    success != 0,
                    result.unwrap_or_default(),
                );
            })
        }

        /// The page's DevTools session ended: the results still pending
        /// will never arrive (CEF's header says so), so they are dropped
        /// and what was waiting for them is asked again.
        fn on_dev_tools_agent_detached(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("PageDevTools::on_dev_tools_agent_detached", || {
                let (bridge, key) = (self.bridge.clone(), self.key.clone());
                bridge.page_detached(&key, self.generation);
            })
        }
    }
}

#[cfg(test)]
mod tests {
    /// A handler's call into the bridge can close the very page the handler
    /// belongs to (`Bridge::close_relay`, from a delivery that was not
    /// acknowledged or a page with no script), and closing drops the
    /// handler while its callback is still running: CEF holds no reference
    /// of its own across the call. A key lent from the handler is then
    /// freed memory in the bridge's hands (seen as an extension id of 32
    /// bytes of 0xCD in a retried delivery's log line). So a handler gives
    /// the bridge copies, and calls it through a clone of its `Rc`.
    #[test]
    fn a_handler_lends_the_bridge_nothing_of_its_own() {
        let source = include_str!("hidden_page.rs");
        // Built from parts, so that this test's own text is not a match.
        let lent_key = ["&self", ".key"].concat();
        let own_bridge = ["self", ".bridge", ".page_"].concat();
        let own_bridge_wrapped = ["self", ".bridge", "\n"].concat();
        for forbidden in [lent_key, own_bridge, own_bridge_wrapped] {
            assert!(
                !source.contains(&forbidden),
                "a handler passes {forbidden:?} into the bridge"
            );
        }
    }
}
