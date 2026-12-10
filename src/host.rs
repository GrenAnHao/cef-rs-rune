//! Zero-boilerplate high-level Rune host (`CefRuneHost`, `CefHostState`,
//! `build_cef_app`, `run_browser_app`) built on [`crate::CefRuneBrowser`] and
//! [`crate::RuneNativeCefBrowser`].
//!
//! Automatically wires window lifecycle, OSR/HWND creation, DPI drag guard,
//! Win32 OLE drag-and-drop, IME, context menus, JS Object Repository routing,
//! and desktop default handlers for file dialogs, JS dialogs, `beforeunload`
//! prompts, and downloads—while preserving opt-in overrides for any capability
//! or filter.

use std::{
    collections::{BTreeMap, VecDeque},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use cef_rs_core::{
    contracts::{
        BrowserConfig, BrowserId, BrowserOptions, BrowserSurfaceMode, NativeChildHwndConfig,
        PixelRect, ProfileStorage, RenderPreference, RuntimeConfig, RuntimeFiles, RuntimeSettings,
        SharedTextureExportMode, ThreadMode, TrustedContentPolicy, Viewport,
    },
    custom_schemes::{CustomSchemeConfig, ResourceInterceptor},
    host_capabilities::{
        DownloadId, DownloadProgress, DownloadRequest, DownloadService, DownloadState,
        FileDialogDecision, FileDialogKind, FileDialogRequest, FileDialogService, HostCapabilities,
        HostRequestId, JsDialogDecision, JsDialogKind, JsDialogRequest, JsDialogService,
        MAX_FILE_DIALOG_PATHS, NavigationFilter, PopupFilter, PopupPolicy, PreKeyFilter,
        ProtocolExecutionFilter, validate_download_destination,
    },
    js_bridge::{EvalRequestId, JsBridgeConfig, JsFrameScope, MAX_JS_PAYLOAD_BYTES},
    menu::MenuLimits,
    menu_context::MenuContextLimits,
    outbound_drag::OutboundDragPolicy,
    ports::{
        BrowserEventEnvelope, BrowserEventSink, CloseMode, CloseTicket, CommandId, EngineError,
        FrameSink, OwnedFrame, PublishResult, RequestId, UiDispatcher,
    },
};
use cef_rs_runtime::runtime::{
    Runtime, RuntimeServices, ShutdownStatus, ShutdownTicket, StartError,
};
use rune::{
    App, AppSpec, CloseResponse, Color, CpuFirst, Cx, El, FileDialogOptions, Ime, TextEdit,
    TextStyle, Tx, Waker, col, el, row, text, text_input,
};

use crate::{
    AsyncOpFuture, CefRuneBrowser, ContextMenuConfig, ContextMenuMode, RuneNativeCefBrowser,
    RuneSurfaceStats, RuneUiDispatcher, adapter_luid,
    events::{BeforeUnloadPrompt, BrowserPollSummary, BrowserUxState},
    install_win32_dpi_drag_guard, install_win32_ole_drag_hwnd,
    js_repository::JsObjectRepository,
    uninstall_win32_ole_drag, window_hwnd,
};

const MAX_RETAINED_DOWNLOADS: usize = 64;

struct NoopEventSink;
impl BrowserEventSink for NoopEventSink {
    fn publish(&self, _event: BrowserEventEnvelope) -> PublishResult {
        PublishResult::Published
    }
}

struct NoopFrameSink;
impl FrameSink for NoopFrameSink {
    fn publish(&self, _frame: OwnedFrame) -> PublishResult {
        PublishResult::Published
    }
}

/// Surface hosting mode for [`CefRuneHost`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CefHostSurfaceMode {
    /// Offscreen rendering (`CefRuneBrowser`, D3D11->D3D12 zero-copy or software BGRA).
    #[default]
    Osr,
    /// Native Win32 child `HWND` (`RuneNativeCefBrowser`).
    NativeHwnd,
}

/// Controls which built-in desktop capability handlers [`CefRuneHost`] installs
/// as fallbacks when [`CefHostConfig::capabilities`] leaves a slot `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CefDesktopDefaults {
    pub file_dialogs: bool,
    pub js_dialogs: bool,
    pub downloads: bool,
    pub before_unload_dialog: bool,
    pub download_dir: Option<PathBuf>,
}

impl Default for CefDesktopDefaults {
    fn default() -> Self {
        Self {
            file_dialogs: true,
            js_dialogs: true,
            downloads: true,
            before_unload_dialog: true,
            download_dir: None,
        }
    }
}

impl CefDesktopDefaults {
    /// Disables every built-in desktop capability handler (strict fail-closed).
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            file_dialogs: false,
            js_dialogs: false,
            downloads: false,
            before_unload_dialog: false,
            download_dir: None,
        }
    }

    fn effective_download_dir(&self) -> PathBuf {
        self.download_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("cef-rs-rune-downloads"))
    }
}

/// Configuration for [`CefRuneHost`].
pub struct CefHostConfig {
    pub initial_url: String,
    pub surface_mode: CefHostSurfaceMode,
    pub thread_mode: ThreadMode,
    pub render_preference: RenderPreference,
    pub context_menu_mode: ContextMenuMode,
    pub content_policy: TrustedContentPolicy,
    pub bundle_dir: Option<PathBuf>,
    pub helper_executable: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub profile_storage: Option<ProfileStorage>,
    pub custom_schemes: Vec<CustomSchemeConfig>,
    pub allow_chrome_internal_urls: bool,
    pub js_bridge: Option<JsBridgeConfig>,
    pub js_bridge_allow_subframes: bool,
    pub popup_policy: PopupPolicy,
    pub enable_tooltip_events: bool,
    pub enable_outbound_drag: bool,
    pub enable_devtools: bool,
    pub max_tabs: usize,
    pub desktop_defaults: CefDesktopDefaults,
    pub resource_interceptor: Option<Arc<dyn ResourceInterceptor>>,
    pub capabilities: HostCapabilities,
    pub js_repository: Option<JsObjectRepository>,
    pub navigation_filter: Option<NavigationFilter>,
    pub popup_filter: Option<PopupFilter>,
    pub pre_key_filter: Option<PreKeyFilter>,
    pub protocol_execution_filter: Option<ProtocolExecutionFilter>,
    pub extended_event_mask: u32,
}

impl CefHostConfig {
    /// Creates a ready-to-run desktop browser configuration targeting `initial_url`.
    #[must_use]
    pub fn new(initial_url: impl Into<String>) -> Self {
        Self {
            initial_url: initial_url.into(),
            surface_mode: CefHostSurfaceMode::Osr,
            thread_mode: ThreadMode::Threaded,
            render_preference: RenderPreference::Auto,
            context_menu_mode: ContextMenuMode::CefNative,
            content_policy: TrustedContentPolicy::allow_all_http_https(true),
            bundle_dir: None,
            helper_executable: None,
            cache_dir: None,
            profile_storage: None,
            custom_schemes: Vec::new(),
            allow_chrome_internal_urls: false,
            js_bridge: None,
            js_bridge_allow_subframes: false,
            popup_policy: PopupPolicy::Auto,
            enable_tooltip_events: true,
            enable_outbound_drag: true,
            enable_devtools: true,
            max_tabs: 16,
            desktop_defaults: CefDesktopDefaults::default(),
            resource_interceptor: None,
            capabilities: HostCapabilities::default(),
            js_repository: None,
            navigation_filter: None,
            popup_filter: None,
            pre_key_filter: None,
            protocol_execution_filter: None,
            extended_event_mask: 0,
        }
    }

    #[must_use]
    pub fn with_surface_mode(mut self, mode: CefHostSurfaceMode) -> Self {
        self.surface_mode = mode;
        self
    }

    #[must_use]
    pub fn with_thread_mode(mut self, mode: ThreadMode) -> Self {
        self.thread_mode = mode;
        self
    }

    #[must_use]
    pub fn with_render_preference(mut self, pref: RenderPreference) -> Self {
        self.render_preference = pref;
        self
    }

    #[must_use]
    pub fn with_context_menu_mode(mut self, mode: ContextMenuMode) -> Self {
        self.context_menu_mode = mode;
        self
    }

    #[must_use]
    pub fn with_content_policy(mut self, policy: TrustedContentPolicy) -> Self {
        self.content_policy = policy;
        self
    }

    #[must_use]
    pub fn with_bundle_and_helper(
        mut self,
        bundle_dir: PathBuf,
        helper_executable: PathBuf,
    ) -> Self {
        self.bundle_dir = Some(bundle_dir);
        self.helper_executable = Some(helper_executable);
        self
    }

    #[must_use]
    pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
        self.cache_dir = Some(cache_dir);
        self
    }

    #[must_use]
    pub fn with_profile_storage(mut self, storage: ProfileStorage) -> Self {
        self.profile_storage = Some(storage);
        self
    }

    /// Registers a custom scheme and adds its canonical origin (`scheme://domain` or
    /// `scheme://*`) to `content_policy.allowed_origins` (and `js_bridge.allowed_origins`
    /// if already configured).
    #[must_use]
    pub fn with_custom_scheme(mut self, scheme: CustomSchemeConfig) -> Self {
        let origin = scheme_origin(&scheme);
        if !self.content_policy.allowed_origins.contains(&origin) {
            self.content_policy.allowed_origins.push(origin.clone());
        }
        if let Some(cfg) = self.js_bridge.as_mut()
            && !cfg.allowed_origins.contains(&origin)
        {
            cfg.allowed_origins.push(origin);
        }
        self.custom_schemes.push(scheme);
        self
    }

    #[must_use]
    pub fn with_allow_chrome_internal_urls(mut self, allow: bool) -> Self {
        self.allow_chrome_internal_urls = allow;
        self
    }

    #[must_use]
    pub fn with_js_bridge(mut self, config: JsBridgeConfig) -> Self {
        self.js_bridge = Some(config);
        self
    }

    #[must_use]
    pub fn with_js_bridge_origins(mut self, origins: Vec<String>) -> Self {
        self.js_bridge = Some(JsBridgeConfig {
            enabled: true,
            allowed_origins: origins,
            max_message_bytes: MAX_JS_PAYLOAD_BYTES,
            ..Default::default()
        });
        self
    }

    #[must_use]
    pub fn with_js_bridge_allow_subframes(mut self, allow: bool) -> Self {
        self.js_bridge_allow_subframes = allow;
        self
    }

    #[must_use]
    pub fn with_js_repository(mut self, repo: JsObjectRepository) -> Self {
        self.js_repository = Some(repo);
        self
    }

    #[must_use]
    pub fn with_popup_policy(mut self, policy: PopupPolicy) -> Self {
        self.popup_policy = policy;
        self
    }

    #[must_use]
    pub fn with_tooltip_events(mut self, enabled: bool) -> Self {
        self.enable_tooltip_events = enabled;
        self
    }

    #[must_use]
    pub fn with_outbound_drag(mut self, enabled: bool) -> Self {
        self.enable_outbound_drag = enabled;
        self
    }

    #[must_use]
    pub fn with_devtools(mut self, enabled: bool) -> Self {
        self.enable_devtools = enabled;
        self
    }

    #[must_use]
    pub fn with_max_tabs(mut self, max_tabs: usize) -> Self {
        self.max_tabs = max_tabs.max(1);
        self
    }

    #[must_use]
    pub fn with_desktop_defaults(mut self, defaults: CefDesktopDefaults) -> Self {
        self.desktop_defaults = defaults;
        self
    }

    #[must_use]
    pub fn with_download_dir(mut self, dir: PathBuf) -> Self {
        self.desktop_defaults.download_dir = Some(dir);
        self
    }

    #[must_use]
    pub fn with_resource_interceptor(mut self, interceptor: Arc<dyn ResourceInterceptor>) -> Self {
        self.resource_interceptor = Some(interceptor);
        self
    }

    #[must_use]
    pub fn with_capabilities(mut self, capabilities: HostCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    #[must_use]
    pub fn with_navigation_filter(mut self, filter: NavigationFilter) -> Self {
        self.navigation_filter = Some(filter);
        self
    }

    #[must_use]
    pub fn with_popup_filter(mut self, filter: PopupFilter) -> Self {
        self.popup_filter = Some(filter);
        self
    }

    #[must_use]
    pub fn with_pre_key_filter(mut self, filter: PreKeyFilter) -> Self {
        self.pre_key_filter = Some(filter);
        self
    }

    #[must_use]
    pub fn with_protocol_execution_filter(mut self, filter: ProtocolExecutionFilter) -> Self {
        self.protocol_execution_filter = Some(filter);
        self
    }

    #[must_use]
    pub fn with_extended_event_mask(mut self, mask: u32) -> Self {
        self.extended_event_mask = mask;
        self
    }
}

fn scheme_origin(scheme: &CustomSchemeConfig) -> String {
    match scheme.domain.as_deref() {
        Some(dom) if !dom.is_empty() => format!("{}://{}", scheme.scheme, dom),
        _ => format!("{}://*", scheme.scheme),
    }
}

/// Unified handle over either an offscreen Rune browser ([`CefRuneBrowser`]) or
/// a native child-HWND browser ([`RuneNativeCefBrowser`]).
#[derive(Clone)]
pub enum CefHostView {
    Osr(CefRuneBrowser),
    Native(RuneNativeCefBrowser),
}

impl CefHostView {
    #[must_use]
    pub fn el<S: 'static>(&self, key: impl Into<String>) -> El {
        match self {
            Self::Osr(b) => b.el::<S>(key),
            Self::Native(n) => n.el(key),
        }
    }

    pub fn poll<S: 'static>(&self, tx: Option<&mut Tx>) -> BrowserPollSummary {
        match self {
            Self::Osr(b) => b.poll::<S>(tx),
            Self::Native(n) => n.poll(),
        }
    }

    #[must_use]
    pub fn handle(&self) -> cef_rs_core::ports::BrowserHandle {
        match self {
            Self::Osr(b) => b.handle(),
            Self::Native(n) => n.handle(),
        }
    }

    #[must_use]
    pub fn ux(&self) -> BrowserUxState {
        match self {
            Self::Osr(b) => b.ux(),
            Self::Native(n) => n.ux(),
        }
    }

    #[must_use]
    pub fn surface_stats(&self) -> Option<RuneSurfaceStats> {
        match self {
            Self::Osr(b) => Some(b.surface_stats()),
            Self::Native(_) => None,
        }
    }

    pub fn set_visible(&self, visible: bool) {
        match self {
            Self::Osr(b) => {
                let _ = b.set_visible(visible);
            }
            Self::Native(n) => n.set_visible(visible),
        }
    }

    pub fn navigate(&self, url: impl Into<String>) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.navigate(url),
            Self::Native(n) => n.navigate(url),
        }
    }

    pub fn go_back(&self) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.go_back(),
            Self::Native(n) => n.go_back(),
        }
    }

    pub fn go_forward(&self) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.go_forward(),
            Self::Native(n) => n.go_forward(),
        }
    }

    pub fn reload(&self) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.reload(),
            Self::Native(n) => n.reload(),
        }
    }

    pub fn stop_load(&self) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.stop_load(),
            Self::Native(n) => n.stop_load(),
        }
    }

    pub fn step_zoom(&self, steps: i32) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.step_zoom(steps),
            Self::Native(n) => n.step_zoom(steps),
        }
    }

    pub fn reset_zoom(&self) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.reset_zoom(),
            Self::Native(n) => n.reset_zoom(),
        }
    }

    pub fn set_audio_muted(&self, muted: bool) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.set_audio_muted(muted),
            Self::Native(n) => n.set_audio_muted(muted),
        }
    }

    pub fn execute_javascript(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
    ) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.execute_javascript(script, frame_scope),
            Self::Native(n) => n.execute_javascript(script, frame_scope),
        }
    }

    pub fn evaluate_script(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
        timeout_ms: u64,
    ) -> Result<EvalRequestId, EngineError> {
        match self {
            Self::Osr(b) => b.evaluate_script(script, frame_scope, timeout_ms),
            Self::Native(n) => n.evaluate_script(script, frame_scope, timeout_ms),
        }
    }

    pub fn evaluate_script_async(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<Option<String>> {
        match self {
            Self::Osr(b) => b.evaluate_script_async(script, frame_scope, timeout),
            Self::Native(n) => n.evaluate_script_async(script, frame_scope, timeout),
        }
    }

    pub fn post_js_message(
        &self,
        payload_json: impl Into<String>,
    ) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.post_js_message(payload_json),
            Self::Native(n) => n.post_js_message(payload_json),
        }
    }

    pub fn load_url_with_post_data(
        &self,
        url: impl Into<String>,
        post_data: Vec<u8>,
        content_type: Option<String>,
    ) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.load_url_with_post_data(url, post_data, content_type),
            Self::Native(n) => n.load_url_with_post_data(url, post_data, content_type),
        }
    }

    pub fn capture_screenshot_png(&self, timeout: Option<Duration>) -> AsyncOpFuture<Vec<u8>> {
        match self {
            Self::Osr(b) => b.capture_screenshot_png(timeout),
            Self::Native(n) => n.capture_screenshot_png(timeout),
        }
    }

    pub fn resolve_before_unload_request(
        &self,
        request: RequestId,
        allow: bool,
    ) -> Result<CommandId, EngineError> {
        match self {
            Self::Osr(b) => b.resolve_before_unload_request(request, allow),
            Self::Native(n) => n.resolve_before_unload_request(request, allow),
        }
    }

    pub fn open_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        match self {
            Self::Osr(b) => b.open_devtools(runtime),
            Self::Native(n) => n.open_devtools(runtime),
        }
    }

    pub fn close_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        match self {
            Self::Osr(b) => b.close_devtools(runtime),
            Self::Native(n) => n.close_devtools(runtime),
        }
    }

    pub fn retire(&self) {
        match self {
            Self::Osr(b) => b.retire(),
            Self::Native(n) => n.retire(),
        }
    }

    pub fn request_close(&self, mode: CloseMode) -> CloseTicket {
        match self {
            Self::Osr(b) => b.request_close(mode),
            Self::Native(n) => n.request_close(mode),
        }
    }
}

/// A live browser tab managed by [`CefRuneHost`].
pub struct CefHostTab {
    pub id: u64,
    pub browser_id: BrowserId,
    pub view: CefHostView,
}

/// Per-tab poll output captured during the latest [`CefRuneHost`] poll pass.
#[derive(Clone, Debug)]
pub struct CefHostTabPoll {
    pub tab_id: u64,
    pub browser_id: BrowserId,
    pub summary: BrowserPollSummary,
}

/// Download item tracked by [`CefRuneHost`]'s built-in desktop download handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDownloadItem {
    pub id: DownloadId,
    pub url: String,
    pub suggested_name: String,
    pub full_path: PathBuf,
    pub state: DownloadState,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent_complete: i32,
}

#[derive(Default)]
struct DefaultCapQueues {
    file_dialogs: Mutex<VecDeque<FileDialogRequest>>,
    file_dialog_cancellations: Mutex<VecDeque<HostRequestId>>,
    js_dialogs: Mutex<VecDeque<JsDialogRequest>>,
    js_dialog_cancellations: Mutex<VecDeque<HostRequestId>>,
    downloads: Mutex<VecDeque<DownloadRequest>>,
    download_progress: Mutex<VecDeque<DownloadProgress>>,
}

struct DefaultCapAdapter {
    queues: Arc<DefaultCapQueues>,
    dispatcher: Arc<RuneUiDispatcher>,
}

impl FileDialogService for DefaultCapAdapter {
    fn on_file_dialog(&self, request: FileDialogRequest) {
        self.queues
            .file_dialogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(request);
        let _ = self.dispatcher.wake();
    }

    fn on_file_dialog_cancelled(&self, id: HostRequestId) {
        self.queues
            .file_dialog_cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(id);
        let _ = self.dispatcher.wake();
    }
}

impl JsDialogService for DefaultCapAdapter {
    fn on_js_dialog(&self, request: JsDialogRequest) {
        self.queues
            .js_dialogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(request);
        let _ = self.dispatcher.wake();
    }

    fn on_js_dialog_cancelled(&self, id: HostRequestId) {
        self.queues
            .js_dialog_cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(id);
        let _ = self.dispatcher.wake();
    }
}

impl DownloadService for DefaultCapAdapter {
    fn on_before_download(&self, request: DownloadRequest) {
        self.queues
            .downloads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(request);
        let _ = self.dispatcher.wake();
    }

    fn on_download_updated(&self, progress: DownloadProgress) {
        self.queues
            .download_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(progress);
        let _ = self.dispatcher.wake();
    }
}

/// Application state trait for zero-boilerplate [`build_cef_app`] integration.
pub trait CefHostState: 'static {
    fn cef_host(&self) -> &CefRuneHost;
    fn cef_host_mut(&mut self) -> &mut CefRuneHost;

    fn on_cef_setup(&mut self, _waker: &Waker) {}
    fn on_cef_runtime_ready(&mut self, _tx: &mut Tx) {}
    fn on_cef_poll(&mut self, _dt: f64, _tx: &mut Tx) -> bool {
        false
    }
}

impl CefHostState for CefRuneHost {
    fn cef_host(&self) -> &CefRuneHost {
        self
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        self
    }
}

/// High-level Rune browser host managing `Runtime`, tabs, input/IME/OLE/DPI,
/// JS Object Repository dispatch, and default desktop capability modals.
pub struct CefRuneHost {
    config: CefHostConfig,
    dispatcher: Arc<RuneUiDispatcher>,
    waker: Option<Waker>,
    window_hwnd: Option<NonZeroUsize>,
    adapter_luid: Option<(i32, u32)>,
    window_scale: f32,
    viewport_dip: Option<[f32; 4]>,
    runtime: Option<Runtime>,
    runtime_ready_notified: bool,
    shutdown_ticket: Option<ShutdownTicket>,
    pending_window_close: bool,
    tabs: Vec<CefHostTab>,
    active_tab_id: Option<u64>,
    next_tab_id: u64,
    pending_initial_url: Option<String>,
    startup_error: Option<String>,
    status_text: String,
    js_repository: Option<JsObjectRepository>,
    last_poll_events: Vec<CefHostTabPoll>,
    default_cap_queues: Arc<DefaultCapQueues>,
    pending_file_dialogs: BTreeMap<HostRequestId, FileDialogKind>,
    pending_js_dialogs: VecDeque<JsDialogRequest>,
    /// Dedicated input state bound to the built-in JS `prompt()` overlay.
    pub js_prompt_edit: TextEdit,
    pending_before_unload: VecDeque<(u64, BeforeUnloadPrompt)>,
    downloads: Vec<HostDownloadItem>,
    download_seq: u64,
    headless_started: bool,
}

impl Drop for CefRuneHost {
    fn drop(&mut self) {
        self.shutdown_sync();
    }
}

impl CefRuneHost {
    /// Creates a new [`CefRuneHost`] from `config`.
    #[must_use]
    pub fn new(config: CefHostConfig) -> Self {
        Self::with_dispatcher(config, RuneUiDispatcher::new(None))
    }

    /// Creates a new [`CefRuneHost`] sharing a caller-created [`RuneUiDispatcher`].
    #[must_use]
    pub fn with_dispatcher(mut config: CefHostConfig, dispatcher: Arc<RuneUiDispatcher>) -> Self {
        let js_repository = config.js_repository.take();
        let initial_url = config.initial_url.clone();
        Self {
            config,
            dispatcher,
            waker: None,
            window_hwnd: None,
            adapter_luid: None,
            window_scale: 1.0,
            viewport_dip: None,
            runtime: None,
            runtime_ready_notified: false,
            shutdown_ticket: None,
            pending_window_close: false,
            tabs: Vec::new(),
            active_tab_id: None,
            next_tab_id: 1,
            pending_initial_url: (!initial_url.is_empty()).then_some(initial_url),
            startup_error: None,
            status_text: "Starting CEF...".to_owned(),
            js_repository,
            last_poll_events: Vec::new(),
            default_cap_queues: Arc::new(DefaultCapQueues::default()),
            pending_file_dialogs: BTreeMap::new(),
            pending_js_dialogs: VecDeque::new(),
            js_prompt_edit: TextEdit::new(""),
            pending_before_unload: VecDeque::new(),
            downloads: Vec::new(),
            download_seq: 0,
            headless_started: false,
        }
    }

    #[must_use]
    pub fn config(&self) -> &CefHostConfig {
        &self.config
    }

    #[must_use]
    pub fn dispatcher(&self) -> &Arc<RuneUiDispatcher> {
        &self.dispatcher
    }

    #[must_use]
    pub fn runtime(&self) -> Option<&Runtime> {
        self.runtime.as_ref()
    }

    #[must_use]
    pub fn runtime_mut(&mut self) -> Option<&mut Runtime> {
        self.runtime.as_mut()
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.runtime.as_ref().is_some_and(Runtime::is_ready)
    }

    #[must_use]
    pub fn startup_error(&self) -> Option<&str> {
        self.startup_error.as_deref()
    }

    #[must_use]
    pub fn status_text(&self) -> &str {
        &self.status_text
    }

    #[must_use]
    pub fn tabs(&self) -> &[CefHostTab] {
        &self.tabs
    }

    #[must_use]
    pub fn active_tab_id(&self) -> Option<u64> {
        self.active_tab_id
    }

    #[must_use]
    pub fn active_tab(&self) -> Option<&CefHostTab> {
        let id = self.active_tab_id?;
        self.tabs.iter().find(|t| t.id == id)
    }

    #[must_use]
    pub fn tab(&self, tab_id: u64) -> Option<&CefHostTab> {
        self.tabs.iter().find(|t| t.id == tab_id)
    }

    #[must_use]
    pub fn active_ux(&self) -> BrowserUxState {
        self.active_tab().map(|t| t.view.ux()).unwrap_or_default()
    }

    #[must_use]
    pub fn downloads(&self) -> &[HostDownloadItem] {
        &self.downloads
    }

    #[must_use]
    pub fn last_poll_events(&self) -> &[CefHostTabPoll] {
        &self.last_poll_events
    }

    #[must_use]
    pub fn js_repository(&self) -> Option<&JsObjectRepository> {
        self.js_repository.as_ref()
    }

    pub fn js_repository_mut(&mut self) -> Option<&mut JsObjectRepository> {
        self.js_repository.as_mut()
    }

    #[must_use]
    pub fn has_blocking_modal(&self) -> bool {
        !self.pending_file_dialogs.is_empty()
            || !self.pending_js_dialogs.is_empty()
            || !self.pending_before_unload.is_empty()
    }

    #[must_use]
    pub fn active_browser_id(&self) -> Option<BrowserId> {
        self.active_tab().map(|t| t.browser_id)
    }

    #[must_use]
    pub fn active_surface_stats(&self) -> Option<RuneSurfaceStats> {
        self.active_tab().and_then(|t| t.view.surface_stats())
    }

    /// Takes ownership of the tab poll summaries collected during the last poll pass.
    pub fn take_poll_events(&mut self) -> Vec<CefHostTabPoll> {
        std::mem::take(&mut self.last_poll_events)
    }

    pub fn navigate(&self, url: impl Into<String>) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .navigate(url)
    }

    pub fn go_back(&self) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .go_back()
    }

    pub fn go_forward(&self) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .go_forward()
    }

    pub fn reload(&self) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .reload()
    }

    pub fn stop_load(&self) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .stop_load()
    }

    pub fn step_zoom(&self, steps: i32) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .step_zoom(steps)
    }

    pub fn reset_zoom(&self) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .reset_zoom()
    }

    pub fn set_audio_muted(&self, muted: bool) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .set_audio_muted(muted)
    }

    pub fn execute_javascript(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
    ) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .execute_javascript(script, frame_scope)
    }

    #[must_use]
    pub fn evaluate_script_async(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
        timeout: Option<Duration>,
    ) -> Option<AsyncOpFuture<Option<String>>> {
        self.active_tab()
            .map(|t| t.view.evaluate_script_async(script, frame_scope, timeout))
    }

    pub fn post_js_message(
        &self,
        payload_json: impl Into<String>,
    ) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .post_js_message(payload_json)
    }

    pub fn load_url_with_post_data(
        &self,
        url: impl Into<String>,
        post_data: Vec<u8>,
        content_type: Option<String>,
    ) -> Result<CommandId, EngineError> {
        self.active_tab()
            .ok_or(EngineError::NotReady)?
            .view
            .load_url_with_post_data(url, post_data, content_type)
    }

    #[must_use]
    pub fn capture_screenshot_png(
        &self,
        timeout: Option<Duration>,
    ) -> Option<AsyncOpFuture<Vec<u8>>> {
        self.active_tab()
            .map(|t| t.view.capture_screenshot_png(timeout))
    }

    pub fn open_devtools(&self) -> Result<(), EngineError> {
        let rt = self.runtime.as_ref().ok_or(EngineError::NotReady)?;
        let tab = self.active_tab().ok_or(EngineError::NotReady)?;
        tab.view.open_devtools(rt)
    }

    pub fn close_devtools(&self) -> Result<(), EngineError> {
        let rt = self.runtime.as_ref().ok_or(EngineError::NotReady)?;
        let tab = self.active_tab().ok_or(EngineError::NotReady)?;
        tab.view.close_devtools(rt)
    }

    pub fn set_resource_interceptor(&mut self, interceptor: Option<Arc<dyn ResourceInterceptor>>) {
        self.config.resource_interceptor = interceptor.clone();
        if let Some(rt) = self.runtime.as_ref() {
            let _ = rt.set_resource_interceptor(interceptor);
        }
    }

    pub fn set_js_repository(&mut self, repo: Option<JsObjectRepository>) {
        self.js_repository = repo;
        if let (Some(rt), Some(repo)) = (self.runtime.as_ref(), self.js_repository.as_ref()) {
            let _ = repo.apply_to_runtime(rt);
        }
    }

    pub fn set_navigation_filter(&mut self, filter: Option<NavigationFilter>) {
        self.config.navigation_filter = filter.clone();
        for tab in &self.tabs {
            tab.view.handle().set_navigation_filter(filter.clone());
        }
    }

    pub fn set_popup_filter(&mut self, filter: Option<PopupFilter>) {
        self.config.popup_filter = filter.clone();
        for tab in &self.tabs {
            tab.view.handle().set_popup_filter(filter.clone());
        }
    }

    pub fn set_pre_key_filter(&mut self, filter: Option<PreKeyFilter>) {
        self.config.pre_key_filter = filter.clone();
        for tab in &self.tabs {
            tab.view.handle().set_pre_key_filter(filter.clone());
        }
    }

    pub fn set_protocol_execution_filter(&mut self, filter: Option<ProtocolExecutionFilter>) {
        self.config.protocol_execution_filter = filter.clone();
        for tab in &self.tabs {
            tab.view
                .handle()
                .set_protocol_execution_filter(filter.clone());
        }
    }

    /// Enqueues a JS dialog into the built-in modal overlay (useful when a
    /// custom [`JsDialogService`] observes/logs requests and wants [`CefRuneHost`]
    /// to render the prompt UI).
    pub fn enqueue_js_dialog(&mut self, request: JsDialogRequest) {
        if !self.pending_js_dialogs.iter().any(|r| r.id == request.id) {
            let was_empty = self.pending_js_dialogs.is_empty();
            self.pending_js_dialogs.push_back(request);
            if was_empty {
                self.sync_js_prompt_edit();
            }
        }
    }

    /// Cancels a queued JS dialog from the built-in modal overlay.
    pub fn cancel_js_dialog(&mut self, id: HostRequestId) {
        let was_front = self.pending_js_dialogs.front().is_some_and(|r| r.id == id);
        self.pending_js_dialogs.retain(|r| r.id != id);
        if was_front {
            self.sync_js_prompt_edit();
        }
    }

    /// Updates layout bounds used when creating new tabs or sizing NativeHwnd views.
    pub fn note_viewport_layout(&mut self, rect_dip: [f32; 4], scale: f32) {
        self.viewport_dip = Some(rect_dip);
        self.window_scale = scale.max(0.5);
    }

    fn setup_waker(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.dispatcher.bind_waker(waker.clone());
        for tab in &self.tabs {
            if let CefHostView::Osr(b) = &tab.view {
                b.bind_waker(waker.clone());
            }
        }
    }

    fn on_window_ready(
        &mut self,
        hwnd: Option<NonZeroUsize>,
        luid: Option<(i32, u32)>,
        scale: f32,
        tx: &mut Tx,
    ) {
        self.window_hwnd = hwnd;
        self.adapter_luid = luid;
        self.window_scale = scale.max(0.5);

        if self.config.surface_mode == CefHostSurfaceMode::Osr
            && self.config.enable_outbound_drag
            && let Some(h) = hwnd
        {
            let _ = install_win32_ole_drag_hwnd(h);
        }

        for tab in &self.tabs {
            if let CefHostView::Osr(b) = &tab.view {
                b.set_owner_hwnd(hwnd);
            }
        }

        if self.runtime.is_some() || self.startup_error.is_some() {
            return;
        }

        let bundle_dir = match self.config.bundle_dir.clone() {
            Some(dir) => dir,
            None => match std::env::current_exe() {
                Ok(exe) => exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf(),
                Err(err) => {
                    self.fail_startup(format!("current_exe failed: {err}"));
                    return;
                }
            },
        };
        let helper_exe = self
            .config
            .helper_executable
            .clone()
            .unwrap_or_else(|| bundle_dir.join("cef-rs-helper.exe"));
        let cache_dir = self.config.cache_dir.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("cef-rs-rune-host-{}", std::process::id()))
        });
        let _ = std::fs::create_dir_all(&cache_dir);

        let default_profile = self
            .config
            .profile_storage
            .clone()
            .unwrap_or(ProfileStorage::Memory);

        let mut settings = RuntimeSettings::default();
        settings.windowless_rendering_enabled = self.config.surface_mode == CefHostSurfaceMode::Osr;
        settings.uncaught_exception_stack_size = Some(10);
        settings.custom_schemes = self.config.custom_schemes.clone();

        let mut builder = RuntimeConfig::builder()
            .thread_mode(self.config.thread_mode)
            .files(RuntimeFiles {
                directory: bundle_dir,
                helper_executable: helper_exe,
            })
            .root_cache_path(cache_dir)
            .default_profile(default_profile)
            .content_policy(self.config.content_policy.clone())
            .settings(settings);

        if let Some((high, low)) = luid {
            builder = builder.target_adapter_luid(high, low);
        }

        let runtime_cfg = match builder.build() {
            Ok(cfg) => cfg,
            Err(err) => {
                self.fail_startup(format!("RuntimeConfig invalid: {err}"));
                return;
            }
        };

        let services = RuntimeServices {
            events: Arc::new(NoopEventSink),
            frames: Arc::new(NoopFrameSink),
            ui: Arc::clone(&self.dispatcher) as Arc<dyn UiDispatcher>,
        };

        let rt = match Runtime::start(runtime_cfg, services) {
            Ok(rt) => rt,
            Err(err) => {
                self.fail_startup(Self::format_start_error(&err));
                return;
            }
        };

        let cap = NonZeroUsize::new(self.config.max_tabs.max(1)).expect("non-zero");
        if self.config.enable_devtools {
            let _ = rt.configure_devtools(cap);
        }
        let _ = rt.configure_finds(cef_rs_core::find::FindLimits {
            capacity: cap,
            max_query_bytes: NonZeroUsize::new(256).expect("non-zero"),
        });

        if self.config.surface_mode == CefHostSurfaceMode::Osr
            && self.config.context_menu_mode != ContextMenuMode::CefNative
        {
            let _ = rt.configure_context_menus(ContextMenuConfig {
                capacity: cap,
                model_limits: MenuLimits {
                    max_entries: NonZeroUsize::new(64).expect("non-zero"),
                    max_label_bytes: NonZeroUsize::new(512).expect("non-zero"),
                    max_total_label_bytes: NonZeroUsize::new(16384).expect("non-zero"),
                },
                context_limits: MenuContextLimits {
                    max_frame_id_bytes: NonZeroUsize::new(512).expect("non-zero"),
                    max_text_bytes: NonZeroUsize::new(16384).expect("non-zero"),
                    max_suggestions: NonZeroUsize::new(32).expect("non-zero"),
                    max_total_bytes: NonZeroUsize::new(65536).expect("non-zero"),
                },
            });
            let _ = rt.configure_menu_navigation(true);
        }

        if self.config.allow_chrome_internal_urls {
            rt.set_allow_chrome_internal_urls(true);
        }
        if self.config.js_bridge_allow_subframes {
            rt.set_js_bridge_allow_subframes(true);
        }
        if let Some(interceptor) = &self.config.resource_interceptor {
            let _ = rt.set_resource_interceptor(Some(Arc::clone(interceptor)));
        }
        if let Some(repo) = &self.js_repository {
            let _ = repo.apply_to_runtime(&rt);
        }

        let default_adapter = Arc::new(DefaultCapAdapter {
            queues: Arc::clone(&self.default_cap_queues),
            dispatcher: Arc::clone(&self.dispatcher),
        });
        let fallback_caps = HostCapabilities {
            download: self
                .config
                .desktop_defaults
                .downloads
                .then(|| Arc::clone(&default_adapter) as Arc<dyn DownloadService>),
            file_dialog: self
                .config
                .desktop_defaults
                .file_dialogs
                .then(|| Arc::clone(&default_adapter) as Arc<dyn FileDialogService>),
            js_dialog: self
                .config
                .desktop_defaults
                .js_dialogs
                .then(|| Arc::clone(&default_adapter) as Arc<dyn JsDialogService>),
            ..Default::default()
        };
        let effective_caps = self.config.capabilities.merge_fallback(&fallback_caps);
        let _ = rt.set_host_capabilities(effective_caps);

        self.runtime = Some(rt);
        self.status_text = "Initializing CEF context...".to_owned();
        tx.wake_after(Duration::from_millis(16));
    }

    fn format_start_error(err: &StartError) -> String {
        format!("Runtime::start failed: {err:?}")
    }

    fn fail_startup(&mut self, message: String) {
        self.status_text = message.clone();
        self.startup_error = Some(message);
    }

    /// Opens a new tab navigated to `url`, returning the assigned tab ID.
    pub fn open_tab(&mut self, url: impl Into<String>) -> Result<u64, String> {
        if self.runtime.is_none() {
            return Err("Runtime not ready".to_owned());
        }
        if self.tabs.len() >= self.config.max_tabs {
            return Err(format!("Tab limit ({}) reached", self.config.max_tabs));
        }

        let js_cfg_opt = self.effective_js_bridge_config();
        let rt = self
            .runtime
            .as_mut()
            .ok_or_else(|| "Runtime not ready".to_owned())?;
        let url = url.into();
        let accelerated = self.config.surface_mode == CefHostSurfaceMode::Osr
            && self.config.render_preference != RenderPreference::SoftwareRequired;

        let mut options = BrowserOptions::default()
            .with_accelerated_osr(accelerated)
            .with_shared_texture_export(SharedTextureExportMode::D3d12NamedFence)
            .with_tooltip_events(self.config.enable_tooltip_events)
            .with_headless_cdp(self.config.surface_mode == CefHostSurfaceMode::NativeHwnd)
            .with_popup_policy(self.config.popup_policy);

        if self.config.enable_outbound_drag {
            options = options.with_outbound_drag_policy(OutboundDragPolicy::AllowAsync);
        }
        if let Some(js_cfg) = js_cfg_opt {
            options = options.with_js_bridge(js_cfg);
        }

        let scale = self.window_scale.max(0.5);
        let (vp_x_dip, vp_y_dip, vp_w_dip, vp_h_dip) = match self.viewport_dip {
            Some([rx, ry, rw, rh]) if rw >= 1.0 && rh >= 1.0 => (rx, ry, rw, rh),
            _ => (0.0, 72.0, 1240.0, 720.0),
        };
        let initial_viewport = Viewport {
            width: vp_w_dip.round().max(1.0) as i32,
            height: vp_h_dip.round().max(1.0) as i32,
            scale,
        };

        match self.config.surface_mode {
            CefHostSurfaceMode::Osr => {
                if let Some(hwnd) = self.window_hwnd {
                    options = options.with_parent_hwnd(hwnd);
                }
            }
            CefHostSurfaceMode::NativeHwnd => {
                let parent_hwnd = self
                    .window_hwnd
                    .ok_or_else(|| "NativeHwnd requires an active window HWND".to_owned())?;
                options = options.with_surface_mode(BrowserSurfaceMode::NativeChildHwnd(
                    NativeChildHwndConfig {
                        parent_hwnd,
                        initial_bounds: PixelRect {
                            x: (vp_x_dip * scale).round() as i32,
                            y: (vp_y_dip * scale).round() as i32,
                            width: (vp_w_dip * scale).round().max(1.0) as u32,
                            height: (vp_h_dip * scale).round().max(1.0) as u32,
                        },
                        activate_on_creation: true,
                    },
                ));
            }
        }

        let cfg = BrowserConfig {
            initial_url: url,
            profile: None,
            render_preference: self.config.render_preference,
            viewport: initial_viewport,
            options,
        };

        let handle = rt
            .create_browser(cfg)
            .map_err(|e| format!("create_browser failed: {e:?}"))?;
        let attachment = rt
            .attach_browser(&handle)
            .map_err(|e| format!("attach_browser failed: {e:?}"))?;
        let browser_id = attachment.browser();

        let tab_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);

        let view = match self.config.surface_mode {
            CefHostSurfaceMode::Osr => {
                let browser = CefRuneBrowser::new(attachment, 1, self.config.context_menu_mode);
                browser.set_owner_hwnd(self.window_hwnd);
                if let Some(waker) = &self.waker {
                    browser.bind_waker(waker.clone());
                }
                let _ = browser.bind_context_menu(rt);
                CefHostView::Osr(browser)
            }
            CefHostSurfaceMode::NativeHwnd => {
                let parent_hwnd = self
                    .window_hwnd
                    .ok_or_else(|| "NativeHwnd requires an active window HWND".to_owned())?;
                let native = RuneNativeCefBrowser::new(attachment, parent_hwnd, 1)
                    .map_err(|e| format!("RuneNativeCefBrowser failed: {e:?}"))?;
                CefHostView::Native(native)
            }
        };

        let browser_handle = view.handle();
        if let Some(filter) = &self.config.popup_filter {
            browser_handle.set_popup_filter(Some(Arc::clone(filter)));
        }
        if let Some(filter) = &self.config.navigation_filter {
            browser_handle.set_navigation_filter(Some(Arc::clone(filter)));
        }
        if let Some(filter) = &self.config.pre_key_filter {
            browser_handle.set_pre_key_filter(Some(Arc::clone(filter)));
        }
        if let Some(filter) = &self.config.protocol_execution_filter {
            browser_handle.set_protocol_execution_filter(Some(Arc::clone(filter)));
        }
        if self.config.extended_event_mask != 0 {
            browser_handle.set_extended_event_mask(self.config.extended_event_mask);
        }

        self.tabs.push(CefHostTab {
            id: tab_id,
            browser_id,
            view,
        });
        self.active_tab_id = Some(tab_id);
        self.sync_tab_visibility();
        Ok(tab_id)
    }

    fn effective_js_bridge_config(&self) -> Option<JsBridgeConfig> {
        if let Some(mut cfg) = self.config.js_bridge.clone() {
            for scheme in &self.config.custom_schemes {
                let origin = scheme_origin(scheme);
                if !cfg.allowed_origins.contains(&origin) {
                    cfg.allowed_origins.push(origin);
                }
            }
            return Some(cfg);
        }
        if self.js_repository.is_some() {
            let mut origins: Vec<String> = self
                .config
                .custom_schemes
                .iter()
                .map(scheme_origin)
                .collect();
            for o in &self.config.content_policy.allowed_origins {
                if !origins.contains(o) {
                    origins.push(o.clone());
                }
            }
            return Some(JsBridgeConfig {
                enabled: true,
                allowed_origins: origins,
                max_message_bytes: MAX_JS_PAYLOAD_BYTES,
                ..Default::default()
            });
        }
        None
    }

    /// Switches the active tab to `tab_id`.
    pub fn switch_tab(&mut self, tab_id: u64) -> bool {
        if !self.tabs.iter().any(|t| t.id == tab_id) {
            return false;
        }
        self.active_tab_id = Some(tab_id);
        self.sync_tab_visibility();
        true
    }

    /// Closes `tab_id`. Returns `true` if the tab existed and was closed.
    pub fn close_tab(&mut self, tab_id: u64) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        let tab = self.tabs.remove(idx);
        let browser_id = tab.browser_id;
        if let Some(rt) = self.runtime.as_ref() {
            for item in &self.downloads {
                if item.id.browser == browser_id && item.state == DownloadState::InProgress {
                    let _ = rt.cancel_download(item.id);
                }
            }
        }
        let _ = tab.view.request_close(CloseMode::Graceful);

        self.pending_file_dialogs
            .retain(|id, _| id.browser != browser_id);
        let was_front = self
            .pending_js_dialogs
            .front()
            .is_some_and(|d| d.id.browser == browser_id);
        self.pending_js_dialogs
            .retain(|d| d.id.browser != browser_id);
        if was_front {
            self.sync_js_prompt_edit();
        }
        self.pending_before_unload.retain(|(tid, _)| *tid != tab_id);
        if let Some(repo) = self.js_repository.as_mut() {
            repo.purge_browser(tab_id);
        }

        if self.active_tab_id == Some(tab_id) {
            self.active_tab_id = if self.tabs.is_empty() {
                None
            } else {
                Some(self.tabs[idx.min(self.tabs.len() - 1)].id)
            };
        }
        self.sync_tab_visibility();
        true
    }

    fn sync_tab_visibility(&self) {
        let active = self.active_tab_id;
        let blocked =
            self.config.surface_mode == CefHostSurfaceMode::NativeHwnd && self.has_blocking_modal();
        for tab in &self.tabs {
            let visible = !blocked && active == Some(tab.id);
            tab.view.set_visible(visible);
        }
    }

    /// Initiates graceful CEF shutdown and window close.
    pub fn begin_shutdown(&mut self, tx: &mut Tx) {
        if self.pending_window_close {
            return;
        }
        let Some(rt) = self.runtime.as_mut() else {
            tx.close_window();
            return;
        };
        self.pending_window_close = true;
        for tab in &self.tabs {
            let _ = tab.view.request_close(CloseMode::Graceful);
        }
        self.tabs.clear();
        self.active_tab_id = None;
        if self.shutdown_ticket.is_none() {
            let ticket =
                rt.request_shutdown(CloseMode::Graceful, Instant::now() + Duration::from_secs(5));
            self.shutdown_ticket = Some(ticket);
            self.status_text = "Shutting down CEF...".to_owned();
        }
        tx.wake_after(Duration::from_millis(16));
    }

    /// Synchronously retires all tabs and shuts down `Runtime` on exit/drop.
    pub fn shutdown_sync(&mut self) {
        if self.runtime.is_none() {
            self.tabs.clear();
            return;
        }
        for tab in &self.tabs {
            tab.view.retire();
        }
        self.tabs.clear();
        self.active_tab_id = None;
        if let Some(mut rt) = self.runtime.take() {
            let ticket =
                rt.request_shutdown(CloseMode::Force, Instant::now() + Duration::from_secs(2));
            for _ in 0..50 {
                if matches!(
                    rt.poll_shutdown(&ticket),
                    ShutdownStatus::Ready | ShutdownStatus::Stopped
                ) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = rt.finish_shutdown();
        }
        self.shutdown_ticket = None;
    }

    fn sync_js_prompt_edit(&mut self) {
        let default_text = self
            .pending_js_dialogs
            .front()
            .map(|d| d.default_prompt_text.as_str())
            .unwrap_or("");
        self.js_prompt_edit = TextEdit::new(default_text);
    }

    /// Resolves the front-most pending JS dialog (if any).
    pub fn resolve_front_js_dialog(&mut self, accept: bool) {
        let Some(req) = self.pending_js_dialogs.pop_front() else {
            return;
        };
        let prompt_input = if accept && req.kind == JsDialogKind::Prompt {
            Some(self.js_prompt_edit.text.clone())
        } else {
            None
        };
        if let Some(rt) = self.runtime.as_ref() {
            let decision = if accept {
                JsDialogDecision::Accept { prompt_input }
            } else {
                JsDialogDecision::Cancel
            };
            let _ = rt.resolve_js_dialog(req.id, decision);
        }
        self.sync_js_prompt_edit();
        self.sync_tab_visibility();
    }

    /// Resolves the front-most pending `beforeunload` confirmation (if any).
    pub fn resolve_front_before_unload(&mut self, allow: bool) {
        let Some((tab_id, prompt)) = self.pending_before_unload.pop_front() else {
            return;
        };
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            let _ = tab
                .view
                .resolve_before_unload_request(prompt.request, allow);
        }
        if !allow && self.shutdown_ticket.is_none() {
            self.pending_window_close = false;
        }
        self.sync_tab_visibility();
    }

    fn complete_default_file_dialog(
        &mut self,
        request_id: HostRequestId,
        chosen: Option<Vec<PathBuf>>,
    ) {
        let Some(kind) = self.pending_file_dialogs.remove(&request_id) else {
            return;
        };
        if let Some(rt) = self.runtime.as_ref() {
            let decision = chosen
                .map(|paths| cap_file_dialog_paths(paths, kind))
                .unwrap_or(FileDialogDecision::Cancel);
            let _ = rt.resolve_file_dialog(request_id, decision);
        }
        self.sync_tab_visibility();
    }

    fn poll_inner<S: CefHostState>(&mut self, _dt: f64, tx: &mut Tx) -> (bool, bool) {
        let mut changed = self.dispatcher.take_dirty();
        let mut runtime_just_ready = false;
        self.last_poll_events.clear();

        if rune::is_headless()
            && !self.headless_started
            && self.runtime.is_none()
            && self.shutdown_ticket.is_none()
            && self.startup_error.is_none()
        {
            self.headless_started = true;
            self.on_window_ready(None, adapter_luid(), tx.scale().max(0.5), tx);
            changed = true;
        }

        if let Some(rt) = self.runtime.as_mut() {
            if self.config.thread_mode == ThreadMode::Integrated {
                let _ = rt.pump();
                tx.wake_after(Duration::from_millis(8));
            }
            if let Some(ticket) = self.shutdown_ticket.as_ref() {
                match rt.poll_shutdown(ticket) {
                    ShutdownStatus::Ready | ShutdownStatus::Stopped => {
                        let _ = rt.finish_shutdown();
                        self.shutdown_ticket = None;
                        self.runtime = None;
                        tx.close_window();
                        return (true, false);
                    }
                    ShutdownStatus::NotRequested
                    | ShutdownStatus::Draining { .. }
                    | ShutdownStatus::Blocked { .. }
                    | ShutdownStatus::ProcessExitRequired { .. } => {
                        tx.wake_after(Duration::from_millis(16));
                    }
                }
            }
        }

        if self.is_ready() && !self.runtime_ready_notified {
            self.runtime_ready_notified = true;
            runtime_just_ready = true;
            if let Some(initial) = self.pending_initial_url.take() {
                match self.open_tab(initial) {
                    Ok(_) => self.status_text = "Ready".to_owned(),
                    Err(err) => self.status_text = err,
                }
            } else {
                self.status_text = "Ready".to_owned();
            }
            changed = true;
        } else if self.pending_initial_url.is_some()
            && self.runtime.is_some()
            && !self.pending_window_close
        {
            tx.wake_after(Duration::from_millis(16));
        }

        let active_id = self.active_tab_id;
        let mut incoming_js: Vec<(u64, String)> = Vec::new();
        let mut new_before_unloads: Vec<(u64, BeforeUnloadPrompt)> = Vec::new();
        let mut closed_tabs: Vec<u64> = Vec::new();

        for tab in &self.tabs {
            let is_active = Some(tab.id) == active_id;
            let summary = tab.view.poll::<S>(is_active.then_some(&mut *tx));
            if summary.frame_updated || summary.ux_changed {
                changed = true;
            }
            if let Some(prompt) = summary.before_unload_prompt {
                new_before_unloads.push((tab.id, prompt));
            }
            for msg in &summary.js_messages {
                incoming_js.push((tab.id, msg.clone()));
            }
            let closed_now = match &tab.view {
                CefHostView::Osr(b) => b.is_closed(),
                CefHostView::Native(n) => n.is_closed(),
            };
            if closed_now {
                closed_tabs.push(tab.id);
            }
            self.last_poll_events.push(CefHostTabPoll {
                tab_id: tab.id,
                browser_id: tab.browser_id,
                summary,
            });
        }

        for (tab_id, prompt) in new_before_unloads {
            if rune::is_headless() || !self.config.desktop_defaults.before_unload_dialog {
                if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                    let _ = tab.view.resolve_before_unload_request(prompt.request, true);
                }
            } else if !self
                .pending_before_unload
                .iter()
                .any(|(tid, p)| *tid == tab_id && p.request == prompt.request)
            {
                self.pending_before_unload.push_back((tab_id, prompt));
                changed = true;
            }
        }

        if let Some(repo) = self.js_repository.as_mut() {
            let mut outbound = Vec::new();
            for (tab_id, raw_json) in incoming_js {
                let _ = repo.handle_incoming(tab_id, &raw_json, &mut outbound);
            }
            outbound.extend(repo.drain_outbound());
            for (target_tab, payload_json) in outbound {
                if let Some(tab) = self.tabs.iter().find(|t| t.id == target_tab) {
                    let _ = tab.view.post_js_message(payload_json);
                }
            }
        }

        for tab_id in closed_tabs {
            self.close_tab(tab_id);
            changed = true;
        }

        if self.drain_default_capabilities::<S>(tx) {
            changed = true;
        }

        if let Some(active) = self.active_tab() {
            let ux = active.view.ux();
            if !ux.status_message.is_empty() {
                self.status_text = ux.status_message;
            } else if ux.is_loading {
                self.status_text = "Loading...".to_owned();
            } else if !ux.address.is_empty() && self.status_text == "Loading..." {
                self.status_text = "Ready".to_owned();
            }
        }

        (changed, runtime_just_ready)
    }

    fn drain_default_capabilities<S: CefHostState>(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;

        let cancelled_files: Vec<_> = self
            .default_cap_queues
            .file_dialog_cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for id in cancelled_files {
            if self.pending_file_dialogs.remove(&id).is_some() {
                changed = true;
            }
        }

        let file_reqs: Vec<_> = self
            .default_cap_queues
            .file_dialogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for req in file_reqs {
            if rune::is_headless() {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                }
                continue;
            }
            let req_id = req.id;
            let mode = req.mode;
            self.pending_file_dialogs.insert(req_id, mode);
            let mut opts = FileDialogOptions::default();
            if !req.title.is_empty() {
                opts.title = req.title;
            }
            let exts = parse_accept_filters(&req.accept_filters);
            if !exts.is_empty() {
                let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
                opts = opts.filter("Allowed Files", &ext_refs);
            }
            match mode {
                FileDialogKind::Save => {
                    if !req.default_file_path.is_empty() {
                        let p = Path::new(&req.default_file_path);
                        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                            opts.file_name = Some(name.to_owned());
                        }
                        if let Some(dir) = p.parent().filter(|d| d.is_absolute() && d.is_dir()) {
                            opts.directory = Some(dir.to_path_buf());
                        }
                    }
                    tx.save_file(opts, move |s: &mut S, res, _| {
                        let chosen = res.ok().flatten().map(|p| vec![p]);
                        s.cef_host_mut()
                            .complete_default_file_dialog(req_id, chosen);
                    });
                }
                FileDialogKind::OpenMultiple => {
                    tx.open_files(opts, move |s: &mut S, res, _| {
                        s.cef_host_mut()
                            .complete_default_file_dialog(req_id, res.ok().flatten());
                    });
                }
                FileDialogKind::OpenFolder => {
                    tx.open_folder(opts, move |s: &mut S, res, _| {
                        let chosen = res.ok().flatten().map(|p| vec![p]);
                        s.cef_host_mut()
                            .complete_default_file_dialog(req_id, chosen);
                    });
                }
                FileDialogKind::Open => {
                    tx.open_file(opts, move |s: &mut S, res, _| {
                        let chosen = res.ok().flatten().map(|p| vec![p]);
                        s.cef_host_mut()
                            .complete_default_file_dialog(req_id, chosen);
                    });
                }
            }
            changed = true;
        }

        let cancelled_js: Vec<_> = self
            .default_cap_queues
            .js_dialog_cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for id in cancelled_js {
            self.cancel_js_dialog(id);
            changed = true;
        }

        let js_reqs: Vec<_> = self
            .default_cap_queues
            .js_dialogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for req in js_reqs {
            if rune::is_headless() {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt
                        .resolve_js_dialog(req.id, JsDialogDecision::Accept { prompt_input: None });
                }
                continue;
            }
            self.enqueue_js_dialog(req);
            changed = true;
        }

        let dl_reqs: Vec<_> = self
            .default_cap_queues
            .downloads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for req in dl_reqs {
            self.download_seq = self.download_seq.saturating_add(1);
            let dir = self.config.desktop_defaults.effective_download_dir();
            let _ = std::fs::create_dir_all(&dir);
            let clean_name = sanitize_download_filename(&req.suggested_name);
            let candidate = unique_download_path(&dir, self.download_seq, &clean_name);
            match validate_download_destination(&candidate, &[]) {
                Ok(dest) => {
                    self.record_download(HostDownloadItem {
                        id: req.id,
                        url: req.url,
                        suggested_name: clean_name,
                        full_path: dest.clone(),
                        state: DownloadState::InProgress,
                        received_bytes: 0,
                        total_bytes: req.total_bytes,
                        percent_complete: 0,
                    });
                    if let Some(rt) = self.runtime.as_ref() {
                        let _ = rt.confirm_download(req.id, dest);
                    }
                    self.status_text = format!("Downloading {}...", req.suggested_name);
                }
                Err(_) => {
                    if let Some(rt) = self.runtime.as_ref() {
                        let _ = rt.cancel_download(req.id);
                    }
                }
            }
            changed = true;
        }

        let dl_progs: Vec<_> = self
            .default_cap_queues
            .download_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for prog in dl_progs {
            if let Some(item) = self.downloads.iter_mut().find(|d| d.id == prog.id) {
                item.state = prog.state;
                item.received_bytes = prog.received_bytes;
                item.total_bytes = prog.total_bytes;
                item.percent_complete = prog.percent_complete;
                if let Some(path) = prog.full_path {
                    item.full_path = path;
                }
                if prog.state == DownloadState::Complete {
                    self.status_text = format!("Downloaded: {}", item.full_path.display());
                }
                changed = true;
            }
        }

        if changed {
            self.sync_tab_visibility();
        }
        changed
    }

    fn record_download(&mut self, item: HostDownloadItem) {
        if self.downloads.len() >= MAX_RETAINED_DOWNLOADS {
            self.downloads.remove(0);
        }
        self.downloads.push(item);
    }

    /// Renders the active browser viewport with automatic layout tracking.
    #[must_use]
    pub fn viewport_el<S: CefHostState>(&self, key: impl Into<String>) -> El {
        let key_str = key.into();
        let mut container = col()
            .key(key_str.clone())
            .grow(1.0)
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .clip_rounded(0.0)
            .fill(Color {
                r: 0.96,
                g: 0.97,
                b: 0.98,
                a: 1.0,
            })
            .on_layout_tx(|s: &mut S, rect, tx| {
                s.cef_host_mut()
                    .note_viewport_layout(rect, tx.scale().max(0.5));
                tx.live_only();
            });

        if let Some(err) = &self.startup_error {
            container = container.center().child(
                text(format!("CEF failed to start: {err}"))
                    .font(TextStyle::new(14.0, 500.0))
                    .color(Color {
                        r: 0.78,
                        g: 0.16,
                        b: 0.16,
                        a: 1.0,
                    }),
            );
        } else if let Some(tab) = self.active_tab() {
            container = container.child(tab.view.el::<S>(format!("{key_str}-tab-{}", tab.id)));
        } else {
            container = container.center().child(
                text(&self.status_text)
                    .font(TextStyle::new(13.0, 400.0))
                    .color(Color {
                        r: 0.38,
                        g: 0.40,
                        b: 0.45,
                        a: 1.0,
                    }),
            );
        }

        container
    }

    /// Returns a built-in modal overlay element when a JS dialog or
    /// `beforeunload` prompt is awaiting user response.
    #[must_use]
    pub fn overlay_el<S: CefHostState>(&self) -> Option<El> {
        if let Some(dlg) = self.pending_js_dialogs.front() {
            return Some(render_js_dialog_overlay::<S>(dlg, &self.js_prompt_edit));
        }
        if let Some((_, bu)) = self.pending_before_unload.front() {
            return Some(render_before_unload_overlay::<S>(bu));
        }
        None
    }

    /// Wraps `content` in a full-size container and layers any active built-in
    /// modal overlay (`JS dialog` / `beforeunload`) on top.
    #[must_use]
    pub fn wrap_root<S: CefHostState>(&self, content: El) -> El {
        let mut root = el().key("cef-host-root").w_full().h_full().child(content);
        if let Some(modal) = self.overlay_el::<S>() {
            root = root.child(modal);
        }
        root
    }
}

fn on_host_setup<S: CefHostState>(s: &mut S, waker: Waker) {
    s.cef_host_mut().setup_waker(waker.clone());
    s.on_cef_setup(&waker);
}

fn on_host_poll<S: CefHostState>(s: &mut S, dt: f64, tx: &mut Tx) -> bool {
    let (mut changed, just_ready) = s.cef_host_mut().poll_inner::<S>(dt, tx);
    if just_ready {
        s.on_cef_runtime_ready(tx);
        changed = true;
    }
    if s.on_cef_poll(dt, tx) {
        changed = true;
    }
    changed
}

fn on_host_ime<S: CefHostState>(s: &mut S, ime: &Ime, _tx: &mut Tx) -> bool {
    if let Some(tab) = s.cef_host().active_tab()
        && let CefHostView::Osr(b) = &tab.view
    {
        return b.handle_ime(ime);
    }
    false
}

fn on_host_visibility<S: CefHostState>(s: &mut S, visible: bool, _tx: &mut Tx) {
    let host = s.cef_host();
    if !visible {
        for tab in &host.tabs {
            tab.view.set_visible(false);
        }
    } else {
        host.sync_tab_visibility();
    }
}

fn on_host_close_request<S: CefHostState>(s: &mut S, tx: &mut Tx) -> CloseResponse {
    if s.cef_host().runtime.is_none() {
        CloseResponse::Close
    } else {
        s.cef_host_mut().begin_shutdown(tx);
        CloseResponse::Defer
    }
}

fn on_host_quit<S: CefHostState>(s: &mut S, _tx: &mut Tx) {
    s.cef_host_mut().shutdown_sync();
}

/// Builds a Rune [`App`] with every CEF lifecycle, window, IME, visibility,
/// DPI drag guard, OLE drag-and-drop, and shutdown hook pre-wired.
#[must_use]
pub fn build_cef_app<S: CefHostState>(
    title: &'static str,
    size: (f32, f32),
    init: impl FnOnce() -> S + 'static,
    view: fn(&S, &mut Cx<S>) -> El,
) -> App<S> {
    fn placeholder_init<S: 'static>() -> S {
        panic!("build_cef_app always overrides AppSpec::init with App::init")
    }

    let spec = AppSpec {
        setup: Some(on_host_setup::<S>),
        poll: Some(on_host_poll::<S>),
        ..AppSpec::new(title, size, placeholder_init::<S>, view)
    };
    let app = App::new(spec)
        .init(init)
        .cpu_first(CpuFirst::Off)
        .on_ime(on_host_ime::<S>)
        .on_visibility(on_host_visibility::<S>)
        .on_close_request(on_host_close_request::<S>)
        .on_quit(on_host_quit::<S>);

    let app_handle_win = app.handle();
    let app_handle_rel = app.handle();

    app.on_window(move |win| {
        let _ = install_win32_dpi_drag_guard(win);
        let hwnd = window_hwnd(win);
        let luid = adapter_luid();
        let scale = win.scale().map_or(1.0, |s| (s as f32).max(0.5));
        app_handle_win.update(move |s, tx| {
            s.cef_host_mut().on_window_ready(hwnd, luid, scale, tx);
        });
    })
    .on_window_released(move |win| {
        uninstall_win32_ole_drag(win);
        app_handle_rel.update(|s, _tx| {
            let host = s.cef_host_mut();
            host.window_hwnd = None;
            for tab in &host.tabs {
                if let CefHostView::Osr(b) = &tab.view {
                    b.set_owner_hwnd(None);
                }
            }
        });
    })
}

/// Runs a standalone single-window browser with zero manual event wiring.
pub fn run_browser_app(title: &'static str, size: (f32, f32), config: CefHostConfig) {
    fn view(host: &CefRuneHost, _cx: &mut Cx<CefRuneHost>) -> El {
        host.wrap_root::<CefRuneHost>(host.viewport_el::<CefRuneHost>("browser"))
    }
    build_cef_app(title, size, move || CefRuneHost::new(config), view).run();
}

/// Sanitizes a suggested download filename against path traversal and reserved names.
#[must_use]
pub fn sanitize_download_filename(suggested: &str) -> String {
    Path::new(suggested)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| {
            !s.is_empty() && !s.contains('\0') && !s.contains(':') && *s != "." && *s != ".."
        })
        .unwrap_or("download.bin")
        .to_owned()
}

/// Allocates a collision-free destination file path inside `base_dir`.
#[must_use]
pub fn unique_download_path(base_dir: &Path, seq: u64, clean_name: &str) -> PathBuf {
    let direct = base_dir.join(clean_name);
    if !direct.exists() {
        return direct;
    }
    base_dir.join(format!("{seq}-{clean_name}"))
}

/// Caps file dialog selections according to dialog mode and [`MAX_FILE_DIALOG_PATHS`].
#[must_use]
pub fn cap_file_dialog_paths(paths: Vec<PathBuf>, kind: FileDialogKind) -> FileDialogDecision {
    if paths.is_empty() {
        return FileDialogDecision::Cancel;
    }
    let limit = match kind {
        FileDialogKind::Open | FileDialogKind::OpenFolder | FileDialogKind::Save => 1,
        FileDialogKind::OpenMultiple => MAX_FILE_DIALOG_PATHS,
    };
    let bounded: Vec<PathBuf> = paths.into_iter().take(limit).collect();
    if bounded.is_empty() {
        FileDialogDecision::Cancel
    } else {
        FileDialogDecision::Accept(bounded)
    }
}

/// Converts CEF `accept_filters` entries (`.png`, `*.json`, `text/plain`, etc.)
/// into plain file extensions suitable for [`FileDialogOptions::filter`].
#[must_use]
pub fn parse_accept_filters(filters: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in filters {
        for part in raw.split([',', ';']) {
            let trimmed = part.trim();
            if trimmed.is_empty() || trimmed.contains('/') {
                continue;
            }
            let ext = trimmed.trim_start_matches('*').trim_start_matches('.');
            if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                let lower = ext.to_ascii_lowercase();
                if !out.contains(&lower) {
                    out.push(lower);
                }
            }
        }
    }
    out
}

fn modal_overlay_shell(key: &str, title: &str, body: El, buttons: Vec<El>) -> El {
    let bg_backdrop = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.45,
    };
    let bg_card = Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let border = Color {
        r: 0.80,
        g: 0.82,
        b: 0.86,
        a: 1.0,
    };
    let title_bg = Color {
        r: 0.16,
        g: 0.22,
        b: 0.36,
        a: 1.0,
    };
    let fg_white = Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    let mut btn_row = row().w_full().gap(8.0).justify_end();
    for btn in buttons {
        btn_row = btn_row.child(btn);
    }

    el().key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(bg_backdrop)
        .center()
        .child(
            col()
                .w(440.0)
                .fill(bg_card)
                .border(1.0, border)
                .radius(6.0)
                .child(
                    row().w_full().px(14.0).py(10.0).fill(title_bg).child(
                        text(title)
                            .font(TextStyle::new(13.0, 600.0))
                            .color(fg_white),
                    ),
                )
                .child(
                    col()
                        .w_full()
                        .padding(14.0)
                        .gap(12.0)
                        .child(body)
                        .child(btn_row),
                ),
        )
}

fn typed_overlay_btn<S: CefHostState>(
    key: &str,
    label: &str,
    primary: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let bg = if primary {
        Color {
            r: 0.22,
            g: 0.40,
            b: 0.82,
            a: 1.0,
        }
    } else {
        Color {
            r: 0.94,
            g: 0.95,
            b: 0.97,
            a: 1.0,
        }
    };
    let fg = if primary {
        Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        }
    } else {
        Color {
            r: 0.15,
            g: 0.16,
            b: 0.18,
            a: 1.0,
        }
    };
    let border = if primary {
        bg
    } else {
        Color {
            r: 0.80,
            g: 0.82,
            b: 0.86,
            a: 1.0,
        }
    };
    row()
        .key(key)
        .px(12.0)
        .py(6.0)
        .radius(4.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(fg))
        .on_press(on_press)
}

fn render_js_dialog_overlay<S: CefHostState>(req: &JsDialogRequest, prompt_edit: &TextEdit) -> El {
    let title = match req.kind {
        JsDialogKind::Alert => "Page Alert",
        JsDialogKind::Confirm => "Page Confirm",
        JsDialogKind::Prompt => "Page Prompt",
    };
    let fg_dark = Color {
        r: 0.14,
        g: 0.15,
        b: 0.18,
        a: 1.0,
    };
    let fg_muted = Color {
        r: 0.42,
        g: 0.45,
        b: 0.50,
        a: 1.0,
    };
    let mut body = col()
        .w_full()
        .gap(8.0)
        .child(
            text(format!("Origin: {}", req.origin_url))
                .font(TextStyle::new(11.5, 400.0))
                .color(fg_muted),
        )
        .child(
            text(&req.message_text)
                .font(TextStyle::new(12.5, 400.0))
                .color(fg_dark),
        );
    if req.kind == JsDialogKind::Prompt {
        body = body.child(
            text_input(prompt_edit, TextStyle::new(12.0, 400.0))
                .key("cef-host-js-prompt-input")
                .label("JavaScript prompt input")
                .single_line()
                .w_full()
                .px(8.0)
                .py(5.0)
                .radius(4.0)
                .fill(Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                })
                .border(
                    1.0,
                    Color {
                        r: 0.78,
                        g: 0.80,
                        b: 0.84,
                        a: 1.0,
                    },
                )
                .color(fg_dark)
                .on_edit(|s: &mut S| &mut s.cef_host_mut().js_prompt_edit)
                .on_submit(|s: &mut S, _tx| {
                    s.cef_host_mut().resolve_front_js_dialog(true);
                }),
        );
    }

    let mut btns = Vec::new();
    if req.kind != JsDialogKind::Alert {
        btns.push(typed_overlay_btn::<S>(
            "cef-host-js-cancel",
            "Cancel",
            false,
            |s, _tx| {
                s.cef_host_mut().resolve_front_js_dialog(false);
            },
        ));
    }
    btns.push(typed_overlay_btn::<S>(
        "cef-host-js-ok",
        "OK",
        true,
        |s, _tx| {
            s.cef_host_mut().resolve_front_js_dialog(true);
        },
    ));
    modal_overlay_shell("cef-host-js-dialog", title, body, btns)
}

fn render_before_unload_overlay<S: CefHostState>(prompt: &BeforeUnloadPrompt) -> El {
    let (title, msg) = if prompt.is_reload {
        (
            "Confirm Page Reload",
            "This page asks whether you want to reload. Unsaved changes may be lost.",
        )
    } else {
        (
            "Confirm Leave Page",
            "This page asks whether you want to leave. Unsaved changes may be lost.",
        )
    };
    let body = text(msg).font(TextStyle::new(12.5, 400.0)).color(Color {
        r: 0.14,
        g: 0.15,
        b: 0.18,
        a: 1.0,
    });
    modal_overlay_shell(
        "cef-host-before-unload",
        title,
        col().w_full().child(body),
        vec![
            typed_overlay_btn::<S>("cef-host-bu-stay", "Stay", false, |s, _tx| {
                s.cef_host_mut().resolve_front_before_unload(false);
            }),
            typed_overlay_btn::<S>("cef-host-bu-leave", "Leave", true, |s, _tx| {
                s.cef_host_mut().resolve_front_before_unload(true);
            }),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_download_filename_rejects_traversal_and_reserved_names() {
        assert_eq!(sanitize_download_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_download_filename(".."), "download.bin");
        assert_eq!(sanitize_download_filename("."), "download.bin");
        assert_eq!(sanitize_download_filename("C:foo.txt"), "foo.txt");
        assert_eq!(sanitize_download_filename("foo:stream.txt"), "download.bin");
        assert_eq!(sanitize_download_filename("  report.pdf "), "report.pdf");
        assert_eq!(sanitize_download_filename(""), "download.bin");
    }

    #[test]
    fn unique_download_path_deduplicates_existing_files() {
        let dir =
            std::env::temp_dir().join(format!("cef-rs-rune-host-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let first = unique_download_path(&dir, 1, "sample.txt");
        assert_eq!(first, dir.join("sample.txt"));
        std::fs::write(&first, b"x").expect("write marker file");

        let second = unique_download_path(&dir, 2, "sample.txt");
        assert_eq!(second, dir.join("2-sample.txt"));

        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn cap_file_dialog_paths_respects_mode_and_limit() {
        let empty = cap_file_dialog_paths(Vec::new(), FileDialogKind::Open);
        assert_eq!(empty, FileDialogDecision::Cancel);

        let two = vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")];
        assert_eq!(
            cap_file_dialog_paths(two.clone(), FileDialogKind::Open),
            FileDialogDecision::Accept(vec![PathBuf::from("a.txt")])
        );
        assert_eq!(
            cap_file_dialog_paths(two, FileDialogKind::OpenMultiple),
            FileDialogDecision::Accept(vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")])
        );

        let many: Vec<PathBuf> = (0..(MAX_FILE_DIALOG_PATHS + 10))
            .map(|i| PathBuf::from(format!("f{i}.txt")))
            .collect();
        match cap_file_dialog_paths(many, FileDialogKind::OpenMultiple) {
            FileDialogDecision::Accept(list) => assert_eq!(list.len(), MAX_FILE_DIALOG_PATHS),
            FileDialogDecision::Cancel => panic!("expected accept"),
        }
    }

    #[test]
    fn parse_accept_filters_extracts_extensions_cleanly() {
        let filters = vec![
            ".png, *.jpg;image/*".to_owned(),
            "json".to_owned(),
            "PNG".to_owned(),
        ];
        assert_eq!(
            parse_accept_filters(&filters),
            vec!["png".to_owned(), "jpg".to_owned(), "json".to_owned()]
        );
    }

    #[test]
    fn host_config_defaults_enable_desktop_defaults_and_custom_caps_override() {
        struct CustomFileDlg;
        impl FileDialogService for CustomFileDlg {
            fn on_file_dialog(&self, _request: FileDialogRequest) {}
        }

        let cfg = CefHostConfig::new("https://example.com")
            .with_custom_scheme(CustomSchemeConfig::standard_app("app", Some("demo".into())));
        assert!(cfg.desktop_defaults.file_dialogs);
        assert!(cfg.desktop_defaults.js_dialogs);
        assert!(cfg.desktop_defaults.downloads);
        assert!(cfg.desktop_defaults.before_unload_dialog);
        assert!(
            cfg.content_policy
                .allowed_origins
                .contains(&"app://demo".to_owned())
        );

        let default_adapter = Arc::new(DefaultCapAdapter {
            queues: Arc::new(DefaultCapQueues::default()),
            dispatcher: RuneUiDispatcher::new(None),
        });
        let fallback = HostCapabilities {
            file_dialog: Some(default_adapter.clone()),
            js_dialog: Some(default_adapter.clone()),
            download: Some(default_adapter),
            ..Default::default()
        };
        let custom = HostCapabilities {
            file_dialog: Some(Arc::new(CustomFileDlg)),
            ..Default::default()
        };
        let merged = custom.merge_fallback(&fallback);
        assert!(merged.file_dialog.is_some());
        assert!(merged.js_dialog.is_some());
        assert!(merged.download.is_some());

        let custom_ptr = Arc::as_ptr(custom.file_dialog.as_ref().unwrap());
        let merged_ptr = Arc::as_ptr(merged.file_dialog.as_ref().unwrap());
        assert!(std::ptr::addr_eq(custom_ptr, merged_ptr));
    }
}
