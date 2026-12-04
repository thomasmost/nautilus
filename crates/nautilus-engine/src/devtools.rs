//! A tab's developer tools ("Inspect" in the page's context menu): a
//! windowed browser Chromium opens in a top-level window of its own.
//! Closing the tab closes them; the live-browser count keeps shutdown
//! waiting for them like for any browser.
//!
//! Also here: `evaluate`, the DevTools call the engine runs scripts in
//! its own hidden pages with, and `evaluate_with_command_line_api`, the
//! same with the console's Command Line API, for the sleep question.

use std::rc::Rc;

use cef::rc::Rc as _;

use cef::{
    Browser, BrowserHost, BrowserSettings, CefString, Client, DialogHandler, ImplBrowserHost,
    ImplClient, ImplDictionaryValue, ImplLifeSpanHandler, LifeSpanHandler, Point, WindowInfo,
    WrapClient, WrapLifeSpanHandler, wrap_client, wrap_life_span_handler,
};

use crate::delegate::DelegateState;

/// `Runtime.evaluate` of `expression` through `host`'s DevTools agent: a
/// promise is awaited and the value comes back by value, to the browser's
/// DevTools observer (`bridge::evaluation` reads it). `id` is the message
/// id to use, or 0 for the browser's next one. Returns the id the answer
/// will carry, or `None` when the call was not sent.
pub(crate) fn evaluate(host: &BrowserHost, id: i32, expression: &str) -> Option<i32> {
    evaluate_in(host, id, expression, false)
}

/// `evaluate` with the DevTools console's Command Line API in scope
/// (`includeCommandLineAPI`): `getEventListeners` and the rest, which a
/// page's own scripts never see. For the sleep question alone
/// (`sleep_check.js` asks for a page's `beforeunload` listeners); the
/// bridge's scripts run without it.
pub(crate) fn evaluate_with_command_line_api(
    host: &BrowserHost,
    id: i32,
    expression: &str,
) -> Option<i32> {
    evaluate_in(host, id, expression, true)
}

fn evaluate_in(
    host: &BrowserHost,
    id: i32,
    expression: &str,
    command_line_api: bool,
) -> Option<i32> {
    let mut params = cef::dictionary_value_create()?;
    params.set_string(
        Some(&"expression".into()),
        Some(&CefString::from(expression)),
    );
    params.set_bool(Some(&"awaitPromise".into()), 1);
    params.set_bool(Some(&"returnByValue".into()), 1);
    if command_line_api {
        params.set_bool(Some(&"includeCommandLineAPI".into()), 1);
    }
    let sent =
        host.execute_dev_tools_method(id, Some(&"Runtime.evaluate".into()), Some(&mut params));
    (sent != 0).then_some(sent)
}

/// Open the developer tools of `host`'s browser, inspecting the element
/// at `point` (logical pixels from the view's top left) if given.
pub(crate) fn open(delegate: &Rc<DelegateState>, host: &BrowserHost, point: Option<(i32, i32)>) {
    let window_info = dev_tools_window();
    let mut client = DevToolsClient::new(
        DevToolsLife::new(delegate.clone()),
        delegate.dialog_handler(),
    );
    let settings = BrowserSettings::default();
    let point = point.map(|(x, y)| Point { x, y });
    host.show_dev_tools(
        Some(&window_info),
        Some(&mut client),
        Some(&settings),
        point.as_ref(),
    );
}

/// A top-level window of Chromium's own, titled for the tools.
#[cfg(windows)]
fn dev_tools_window() -> WindowInfo {
    WindowInfo::default().set_as_popup(cef::sys::HWND(std::ptr::null_mut()), "Developer Tools")
}

#[cfg(not(windows))]
fn dev_tools_window() -> WindowInfo {
    WindowInfo {
        window_name: cef::CefString::from("Developer Tools"),
        bounds: cef::Rect {
            x: 80,
            y: 80,
            width: 1000,
            height: 700,
        },
        ..WindowInfo::default()
    }
}

wrap_client! {
    struct DevToolsClient {
        life: LifeSpanHandler,
        dialog: DialogHandler,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            crate::guard::run("DevToolsClient::life_span_handler", || Some(self.life.clone()))
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            crate::guard::run("DevToolsClient::dialog_handler", || Some(self.dialog.clone()))
        }
    }
}

wrap_life_span_handler! {
    struct DevToolsLife {
        delegate: Rc<DelegateState>,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("DevToolsLife::on_after_created", || {
                self.delegate.add_live(1);
            })
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            crate::guard::run("DevToolsLife::on_before_close", || {
                self.delegate.add_live(-1);
            })
        }
    }
}
