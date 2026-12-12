//! Rune rendering, input, IME, drag, context-menu, and window adapter over
//! `cef-rs-component`.

pub use cef_rs_component::*;

#[cfg(target_os = "windows")]
pub mod async_ops;
#[cfg(target_os = "windows")]
pub mod browser;
#[cfg(target_os = "windows")]
pub mod compose;
#[cfg(target_os = "windows")]
pub mod cursor;
#[cfg(target_os = "windows")]
pub mod dispatcher;
#[cfg(target_os = "windows")]
pub mod dpi_guard;
#[cfg(target_os = "windows")]
pub mod events;
#[cfg(target_os = "windows")]
pub mod host;
#[cfg(target_os = "windows")]
pub mod js_repository;
#[cfg(target_os = "windows")]
pub mod keymap;
#[cfg(target_os = "windows")]
pub mod menu;
#[cfg(target_os = "windows")]
pub mod native_view;
#[cfg(target_os = "windows")]
pub mod ole_drag;
#[cfg(target_os = "windows")]
pub mod surface;

#[cfg(target_os = "windows")]
pub use async_ops::{
    AsyncOpError, AsyncOpFuture, AsyncOpLedger, InitialLoadResult, ScreenshotBgra,
};
#[cfg(target_os = "windows")]
pub use browser::CefRuneBrowser;
#[cfg(target_os = "windows")]
pub use compose::{CefRuneCompositor, PRIMARY_SURFACE_KEY};
#[cfg(target_os = "windows")]
pub use cursor::rune_cursor_for;
#[cfg(target_os = "windows")]
pub use dispatcher::RuneUiDispatcher;
#[cfg(target_os = "windows")]
pub use dpi_guard::{install_win32_dpi_drag_guard, install_win32_dpi_drag_guard_hwnd};
#[cfg(target_os = "windows")]
pub use events::{
    BeforeUnloadPrompt, BinaryMessageItem, BrowserPollSummary, BrowserUxState, ConsoleLogItem,
    FindUiState, RuneBrowserCallbacks, SourceViewState,
};
#[cfg(target_os = "windows")]
pub use host::{
    AxNodeMatch, CefDesktopDefaults, CefHostConfig, CefHostState, CefHostSurfaceMode, CefHostTab,
    CefHostTabPoll, CefHostView, CefRuneHost, HostDownloadItem, build_cef_app,
    cap_file_dialog_paths, parse_accept_filters, query_ax_snapshot, run_browser_app,
    sanitize_download_filename, unique_download_path,
};
#[cfg(target_os = "windows")]
pub use js_repository::{
    BoundObject, BoundProperty, CallbackReplyKind, JsBindingOptions, JsBindingSettings,
    JsCallContext, JsCallbackHandle, JsDate, JsInvocationOutcome, JsInvocationToken,
    JsNameConverter, JsObjectRepository, JsValue, JsonParser, JsonVal, OutboundCallbackRequest,
    PostMessageEvent, parse_json,
};
#[cfg(target_os = "windows")]
pub use keymap::{cef_event_flags, key_event_to_cef_inputs, mouse_modifiers_from_rune};
#[cfg(target_os = "windows")]
pub use menu::{ContextMenuMode, RuneMenuPresenter, menu_model_to_popup};
#[cfg(target_os = "windows")]
pub use native_view::RuneNativeCefBrowser;
#[cfg(target_os = "windows")]
pub use ole_drag::{
    install_win32_ole_drag, install_win32_ole_drag_hwnd, uninstall_win32_ole_drag,
    uninstall_win32_ole_drag_hwnd,
};
#[cfg(target_os = "windows")]
pub use surface::{RuneSurfaceStats, RuneSurfaceTarget, adapter_luid, window_hwnd};
