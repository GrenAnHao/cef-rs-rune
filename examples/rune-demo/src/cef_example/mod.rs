//! Full multi-tab desktop browser example & test suite built over public
//! `cef-rs-rune` and `cef-rs-component` APIs.

pub(crate) use cef_rs_rune::core as cef_core;

pub mod assets;
pub mod jsb_rpc;
pub mod model;
pub mod ui;
pub mod verify;

use std::{
    collections::{BTreeMap, VecDeque},
    num::NonZeroUsize,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use cef_rs_rune::{
    AsyncOpFuture, CefRuneBrowser, ContextMenuConfig, ContextMenuMode, PdfExportStatus,
    PdfExportTicket, RuneNativeCefBrowser, RuneSurfaceStats, RuneUiDispatcher, Runtime,
    RuntimeServices, ShutdownStatus, ShutdownTicket, StartError, adapter_luid,
    contracts::{
        BrowserConfig, BrowserId, BrowserKeyEventKind, BrowserOptions, BrowserSurfaceMode,
        CefFeatureState, NativeChildHwndConfig, PixelRect, ProfileStorage, RenderPreference,
        RuntimeConfig, RuntimeFiles, RuntimeSettings, SessionState, SharedTextureExportMode,
        ShortcutFilter, ShortcutId, ShortcutRule, ThreadMode, TrustedContentPolicy, Viewport,
    },
    core::{
        keymap::{EVENTFLAG_ALT_DOWN, EVENTFLAG_COMMAND_DOWN, EVENTFLAG_CONTROL_DOWN},
        menu::MenuLimits,
        outbound_drag::OutboundDragPolicy,
        source_view::SourceViewLimits,
    },
    find::FindLimits,
    host_capabilities::{
        AuthDecision, AuthRequest, AuthService, CertificateDecision, CertificateErrorRequest,
        CertificateService, ClientCertificateRequest, DownloadId, DownloadProgress,
        DownloadRequest, DownloadService, FileDialogDecision, FileDialogKind, FileDialogRequest,
        FileDialogService, HostCapabilities, HostRequestId, JsDialogDecision, JsDialogKind,
        JsDialogRequest, JsDialogService, PdfExportOptions, PermissionDecision, PermissionRequest,
        PermissionService, PopupDecision, PopupDisposition, PopupPolicy, PopupRequest,
        PopupService, PreKeyDecision,
    },
    install_win32_dpi_drag_guard, install_win32_ole_drag,
    js_bridge::{EvalOutcome, EvalRequestId, JsBridgeConfig, JsFrameScope, MAX_JS_PAYLOAD_BYTES},
    menu_context::MenuContextLimits,
    ports::{
        BrowserEvent, BrowserEventEnvelope, BrowserEventSink, CloseMode, FrameSink, OwnedFrame,
        PublishResult, RequestId as BeforeUnloadRequestId, UiDispatcher as _,
    },
    uninstall_win32_ole_drag, window_hwnd,
};
use rune::{
    App, AppSpec, CloseResponse, CpuFirst, Cx, El, FileDialogOptions, Ime, Key, KeyEvent,
    PhysicalKeyCode, Tx, Waker,
};

use assets::{
    BENCHMARK_SUITE_URL, BINDING_TEST_URL, CUSTOM_POST_URL, DEFAULT_HOME_URL,
    ExampleResourceInterceptor, RESPONSE_FILTER_TEST_URL, build_custom_schemes,
    format_runtime_summary,
};
use jsb_rpc::CefRsComponentRpcHost;
use model::{
    DirectFindBook, DirectSourceBook, DirectSourceEvent, ExampleAppModel, ExampleConfig,
    ExampleHostMode, FileDialogTracker, FindCommandKind, NoticeDialog, PendingAuthModal,
    PendingBeforeUnloadModal, PendingCertKind, PendingCertModal, PendingJsDialog,
    PendingPermissionModal, SourceModalView, apply_find_status, build_auth_decision_and_wipe,
    cancel_active_download_on_close, cap_selected_paths, format_source_failure,
    handle_find_dispatch_error, normalize_user_url, plan_close_find_bar, plan_find_command,
    resolve_download_destination, sanitize_download_filename, split_save_default_path,
};
use verify::VerifyDriver;

const MAX_EXAMPLE_TABS: usize = model::MAX_EXAMPLE_TABS;
const DRAIN_BUDGET: Duration = Duration::from_secs(15);

static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

#[derive(Clone, Debug)]
pub(crate) enum ExampleAction {
    NewTab(Option<String>),
    NewTabLegacy(String),
    SwitchTab(u64),
    CloseTab(u64),
    NavigateHome,
    NavigateActive(String),
    Back,
    Forward,
    Reload,
    StopLoading,
    ZoomSteps(i32),
    ZoomReset,
    ToggleAudioMute,
    ToggleDevTools,
    ClearHttpAuthCredentials,
    ToggleSidebar,
    ToggleDownloadInfo,
    ExecuteJs(String),
    EvaluateJs(String),
    SetRenderAngle(f32),
    SetWatermarkOpacity(f32),
    LoadCustomPost,
    RunBindingStressTest,
    ResizeHackTests,
    ExportPdfPrompt,
    ExportPdfToPath(PathBuf),
    DismissNoticeDialog,
    CloseSourceViewer,
    ResolveJsDialog {
        accept: bool,
    },
    OpenFindBar,
    CloseFindBar,
    FindToggleCase,
    FindDispatch {
        forward: bool,
        force_find_next: bool,
    },
    ViewSource,
    ToggleAskSaveAs,
    CancelDownload(u64),
    OpenContainingFolder(PathBuf),
    ResolvePermission {
        allow: bool,
    },
    ResolveAuth {
        submit: bool,
    },
    ResolveCertificate {
        accept: bool,
    },
    ResolveBeforeUnload(bool),
    CaptureScreenshot,
    ExitApp,
}

#[derive(Clone)]
pub(crate) enum ExampleTabView {
    Osr(CefRuneBrowser),
    Native(RuneNativeCefBrowser),
}

impl ExampleTabView {
    pub(crate) fn el(&self, key: impl Into<String>) -> El {
        match self {
            Self::Osr(b) => b.el::<ExampleAppState>(key),
            Self::Native(n) => n.el(key),
        }
    }

    pub(crate) fn poll(&self, tx: Option<&mut Tx>) -> cef_rs_rune::BrowserPollSummary {
        match self {
            Self::Osr(b) => b.poll::<ExampleAppState>(tx),
            Self::Native(n) => n.poll(),
        }
    }

    pub(crate) fn handle(&self) -> cef_rs_rune::ports::BrowserHandle {
        match self {
            Self::Osr(b) => b.handle(),
            Self::Native(n) => n.handle(),
        }
    }

    pub(crate) fn ux(&self) -> cef_rs_rune::BrowserUxState {
        match self {
            Self::Osr(b) => b.ux(),
            Self::Native(n) => n.ux(),
        }
    }

    pub(crate) fn surface_stats(&self) -> Option<RuneSurfaceStats> {
        match self {
            Self::Osr(b) => Some(b.surface_stats()),
            Self::Native(_) => None,
        }
    }

    pub(crate) fn viewport_scale(&self) -> f32 {
        match self {
            Self::Osr(b) => b.viewport_scale(),
            Self::Native(_) => 1.0,
        }
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        match self {
            Self::Osr(b) => {
                let _ = b.set_visible(visible);
            }
            Self::Native(n) => n.set_visible(visible),
        }
    }

    pub(crate) fn navigate(&self, url: String) {
        match self {
            Self::Osr(b) => {
                let _ = b.navigate(url);
            }
            Self::Native(n) => {
                let _ = n.navigate(url);
            }
        }
    }

    pub(crate) fn load_url_with_post_data(
        &self,
        url: String,
        post_data: Vec<u8>,
        content_type: Option<String>,
    ) {
        match self {
            Self::Osr(b) => {
                let _ = b.load_url_with_post_data(url, post_data, content_type);
            }
            Self::Native(n) => {
                let _ = n.load_url_with_post_data(url, post_data, content_type);
            }
        }
    }

    pub(crate) fn go_back(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.go_back();
            }
            Self::Native(n) => {
                let _ = n.go_back();
            }
        }
    }

    pub(crate) fn go_forward(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.go_forward();
            }
            Self::Native(n) => {
                let _ = n.go_forward();
            }
        }
    }

    pub(crate) fn reload(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.reload();
            }
            Self::Native(n) => {
                let _ = n.reload();
            }
        }
    }

    pub(crate) fn stop_load(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.stop_load();
            }
            Self::Native(n) => {
                let _ = n.stop_load();
            }
        }
    }

    pub(crate) fn step_zoom(&self, steps: i32) {
        match self {
            Self::Osr(b) => {
                let _ = b.step_zoom(steps);
            }
            Self::Native(n) => {
                let _ = n.step_zoom(steps);
            }
        }
    }

    pub(crate) fn reset_zoom(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.reset_zoom();
            }
            Self::Native(n) => {
                let _ = n.reset_zoom();
            }
        }
    }

    pub(crate) fn toggle_audio_muted(&self) {
        match self {
            Self::Osr(b) => {
                let _ = b.set_audio_muted(!b.audio_muted());
            }
            Self::Native(n) => {
                let _ = n.set_audio_muted(!n.audio_muted());
            }
        }
    }

    pub(crate) fn execute_javascript(&self, script: String) {
        match self {
            Self::Osr(b) => {
                let _ = b.execute_javascript(script, JsFrameScope::MainFrame);
            }
            Self::Native(n) => {
                let _ = n.execute_javascript(script, JsFrameScope::MainFrame);
            }
        }
    }

    pub(crate) fn evaluate_script(&self, script: String, timeout_ms: u64) -> Option<EvalRequestId> {
        match self {
            Self::Osr(b) => b
                .evaluate_script(script, JsFrameScope::MainFrame, timeout_ms)
                .ok(),
            Self::Native(n) => n
                .evaluate_script(script, JsFrameScope::MainFrame, timeout_ms)
                .ok(),
        }
    }

    pub(crate) fn post_js_message(&self, payload_json: String) {
        match self {
            Self::Osr(b) => {
                let _ = b.post_js_message(payload_json);
            }
            Self::Native(n) => {
                let _ = n.post_js_message(payload_json);
            }
        }
    }

    pub(crate) fn sync_osr_rendering(&self, angle_deg: f32, opacity: f32) {
        if let Self::Osr(b) = self {
            b.set_rotation_angle_deg(angle_deg);
            b.set_surface_opacity(opacity);
        }
    }

    pub(crate) fn open_devtools(&self, rt: &Runtime) {
        match self {
            Self::Osr(b) => {
                let _ = b.open_devtools(rt);
            }
            Self::Native(n) => {
                let _ = n.open_devtools(rt);
            }
        }
    }

    pub(crate) fn close_devtools(&self, rt: &Runtime) {
        match self {
            Self::Osr(b) => {
                let _ = b.close_devtools(rt);
            }
            Self::Native(n) => {
                let _ = n.close_devtools(rt);
            }
        }
    }

    pub(crate) fn resolve_before_unload(&self, req: BeforeUnloadRequestId, allow: bool) {
        match self {
            Self::Osr(b) => {
                let _ = b.resolve_before_unload_request(req, allow);
            }
            Self::Native(n) => {
                let _ = n.resolve_before_unload_request(req, allow);
            }
        }
    }

    pub(crate) fn retire(&self) {
        match self {
            Self::Osr(b) => b.retire(),
            Self::Native(n) => n.retire(),
        }
    }

    pub(crate) fn request_close(&self, mode: CloseMode) {
        match self {
            Self::Osr(b) => {
                let _ = b.request_close(mode);
            }
            Self::Native(n) => {
                let _ = n.request_close(mode);
            }
        }
    }

    pub(crate) fn capture_screenshot_png(
        &self,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<Vec<u8>> {
        match self {
            Self::Osr(b) => b.capture_screenshot_png(timeout),
            Self::Native(n) => n.capture_screenshot_png(timeout),
        }
    }
}

pub(crate) struct TabRuntime {
    pub browser_id: BrowserId,
    pub view: ExampleTabView,
    pub first_paint: bool,
    pub closing_pending: bool,
    pub smoke_eval_id: Option<EvalRequestId>,
    pub smoke_rf_eval_id: Option<EvalRequestId>,
    pub smoke_bench_eval_id: Option<EvalRequestId>,
    pub smoke_post_eval_id: Option<EvalRequestId>,
}

#[derive(Default)]
struct ExampleCapQueues {
    downloads: Mutex<VecDeque<(u64, DownloadRequest)>>,
    progress: Mutex<VecDeque<DownloadProgress>>,
    file_dialogs: Mutex<VecDeque<FileDialogRequest>>,
    file_dialog_cancellations: Mutex<VecDeque<HostRequestId>>,
    js_dialogs: Mutex<VecDeque<JsDialogRequest>>,
    js_dialog_cancellations: Mutex<VecDeque<HostRequestId>>,
    permissions: Mutex<VecDeque<PermissionRequest>>,
    permission_cancellations: Mutex<VecDeque<HostRequestId>>,
    auths: Mutex<VecDeque<AuthRequest>>,
    auth_cancellations: Mutex<VecDeque<HostRequestId>>,
    cert_errors: Mutex<VecDeque<CertificateErrorRequest>>,
    client_certs: Mutex<VecDeque<ClientCertificateRequest>>,
    cert_cancellations: Mutex<VecDeque<HostRequestId>>,
    popups: Mutex<VecDeque<PopupRequest>>,
    escape_find_tabs: Mutex<VecDeque<u64>>,
}

struct ExampleCapAdapter {
    queues: Arc<ExampleCapQueues>,
    wake: Arc<RuneUiDispatcher>,
}

fn push_queue<T>(queue: &Mutex<VecDeque<T>>, wake: &RuneUiDispatcher, item: T) {
    queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(item);
    let _ = wake.wake();
}

impl DownloadService for ExampleCapAdapter {
    fn on_before_download(&self, request: DownloadRequest) {
        let seq = request.id.sequence;
        push_queue(&self.queues.downloads, &self.wake, (seq, request));
    }

    fn on_download_updated(&self, progress: DownloadProgress) {
        push_queue(&self.queues.progress, &self.wake, progress);
    }
}

impl FileDialogService for ExampleCapAdapter {
    fn on_file_dialog(&self, request: FileDialogRequest) {
        push_queue(&self.queues.file_dialogs, &self.wake, request);
    }

    fn on_file_dialog_cancelled(&self, id: HostRequestId) {
        push_queue(&self.queues.file_dialog_cancellations, &self.wake, id);
    }
}

impl JsDialogService for ExampleCapAdapter {
    fn on_js_dialog(&self, request: JsDialogRequest) {
        push_queue(&self.queues.js_dialogs, &self.wake, request);
    }

    fn on_js_dialog_cancelled(&self, id: HostRequestId) {
        push_queue(&self.queues.js_dialog_cancellations, &self.wake, id);
    }
}

impl PermissionService for ExampleCapAdapter {
    fn on_permission_request(&self, request: PermissionRequest) {
        push_queue(&self.queues.permissions, &self.wake, request);
    }

    fn on_permission_cancelled(&self, id: HostRequestId) {
        push_queue(&self.queues.permission_cancellations, &self.wake, id);
    }
}

impl PopupService for ExampleCapAdapter {
    fn on_popup_request(&self, request: PopupRequest) {
        push_queue(&self.queues.popups, &self.wake, request);
    }
}

impl AuthService for ExampleCapAdapter {
    fn on_auth_credentials(&self, request: AuthRequest) {
        push_queue(&self.queues.auths, &self.wake, request);
    }

    fn on_auth_cancelled(&self, id: HostRequestId) {
        push_queue(&self.queues.auth_cancellations, &self.wake, id);
    }
}

impl CertificateService for ExampleCapAdapter {
    fn on_certificate_error(&self, request: CertificateErrorRequest) {
        push_queue(&self.queues.cert_errors, &self.wake, request);
    }

    fn on_select_client_certificate(&self, request: ClientCertificateRequest) {
        push_queue(&self.queues.client_certs, &self.wake, request);
    }

    fn on_certificate_cancelled(&self, id: HostRequestId) {
        push_queue(&self.queues.cert_cancellations, &self.wake, id);
    }
}

struct ExampleObservations {
    strict_capture: bool,
    created: AtomicU64,
    closed: AtomicU64,
    first_fault: Mutex<Option<String>>,
}

impl ExampleObservations {
    fn new(strict_capture: bool) -> Self {
        Self {
            strict_capture,
            created: AtomicU64::new(0),
            closed: AtomicU64::new(0),
            first_fault: Mutex::new(None),
        }
    }
}

impl BrowserEventSink for ExampleObservations {
    fn publish(&self, event: BrowserEventEnvelope) -> PublishResult {
        match event.event {
            BrowserEvent::Created => {
                self.created.fetch_add(1, Ordering::Release);
            }
            BrowserEvent::Closed => {
                self.closed.fetch_add(1, Ordering::Release);
            }
            BrowserEvent::CaptureFailed(ref err)
                if !self.strict_capture && err.is_recoverable_capture() => {}
            BrowserEvent::RendererTerminated { .. } if !self.strict_capture => {}
            fault @ (BrowserEvent::CreateFailed(_)
            | BrowserEvent::CaptureFailed(_)
            | BrowserEvent::RendererTerminated { .. }) => {
                let message = format!("rune example Browser {:?}: {fault:?}", event.browser);
                self.first_fault
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_or_insert(message);
            }
            _ => {}
        }
        PublishResult::Published
    }
}

struct IgnoreFrame;
impl FrameSink for IgnoreFrame {
    fn publish(&self, _: OwnedFrame) -> PublishResult {
        PublishResult::Published
    }
}

#[derive(Default)]
pub(crate) struct ExampleAccounting {
    tabs_opened: u64,
    tabs_closed: u64,
}

pub(crate) struct ExampleAppState {
    pub config: ExampleConfig,
    pub output_dir: PathBuf,
    pub waker: Option<Waker>,
    pub dispatcher: Arc<RuneUiDispatcher>,
    pub window_hwnd: Option<NonZeroUsize>,
    pub adapter_luid: Option<(i32, u32)>,
    pub window_scale: f32,
    pub viewport_dip: Option<[f32; 4]>,
    pub runtime: Option<Runtime>,
    pub shutdown_ticket: Option<ShutdownTicket>,
    pub shutdown_deadline: Option<Instant>,
    pub startup_failed: bool,
    pub model: ExampleAppModel,
    pub tabs: BTreeMap<u64, TabRuntime>,
    pub next_tab_id: u64,
    pub accounting: ExampleAccounting,
    obs: Arc<ExampleObservations>,
    cap_queues: Arc<ExampleCapQueues>,
    cap_adapter: Arc<ExampleCapAdapter>,
    direct_finds: DirectFindBook,
    direct_sources: DirectSourceBook,
    reported_source_ops: Vec<(BrowserId, u64)>,
    file_dialogs: FileDialogTracker,
    pending_file_dialogs: BTreeMap<HostRequestId, FileDialogKind>,
    pending_save_as: BTreeMap<DownloadId, (u64, u64, String, DownloadRequest)>,
    active_pdf: Option<(u64, PathBuf, PdfExportTicket)>,
    pub rpc_host: CefRsComponentRpcHost,
    pub selected_cert_index: Option<usize>,
    pub status_note: String,
    pending_initial_url: Option<String>,
    smoke_stage: u8,
    smoke_deadline: Option<Instant>,
    smoke_eval_ok: bool,
    smoke_rf_ok: bool,
    smoke_bench_ok: bool,
    smoke_post_ok: bool,
    smoke_finished: bool,
    verify_driver: Option<VerifyDriver>,
    verify_finished: bool,
    stress_test: Option<(u64, u8, Instant)>,
    resize_hack: Option<(u8, Instant)>,
    headless_started: bool,
    shot_seq: u64,
    pending_shot: Option<(u64, AsyncOpFuture<Vec<u8>>)>,
    run_error: Option<String>,
}

impl Drop for ExampleAppState {
    fn drop(&mut self) {
        self.shutdown_sync();
    }
}

impl ExampleAppState {
    fn new(config: ExampleConfig) -> Self {
        let dispatcher = RuneUiDispatcher::new(None);
        let output_dir = config
            .cache_root
            .parent()
            .unwrap_or(&config.cache_root)
            .join("rune-example-downloads");
        let _ = std::fs::create_dir_all(&output_dir);
        let cap_queues = Arc::new(ExampleCapQueues::default());
        let cap_adapter = Arc::new(ExampleCapAdapter {
            queues: Arc::clone(&cap_queues),
            wake: Arc::clone(&dispatcher),
        });
        let obs = Arc::new(ExampleObservations::new(config.smoke.is_some()));
        let direct_finds = DirectFindBook::new(Arc::clone(&dispatcher));
        let direct_sources = DirectSourceBook::new(Arc::clone(&dispatcher), 2 * 1024 * 1024);
        let verify_driver = config.verify_tests.then(VerifyDriver::new);
        let smoke_deadline = config
            .smoke
            .map(|d| Instant::now() + d + Duration::from_secs(20));

        Self {
            config,
            output_dir,
            waker: None,
            dispatcher,
            window_hwnd: None,
            adapter_luid: None,
            window_scale: 1.0,
            viewport_dip: None,
            runtime: None,
            shutdown_ticket: None,
            shutdown_deadline: None,
            startup_failed: false,
            model: ExampleAppModel::default(),
            tabs: BTreeMap::new(),
            next_tab_id: 1,
            accounting: ExampleAccounting::default(),
            obs,
            cap_queues,
            cap_adapter,
            direct_finds,
            direct_sources,
            reported_source_ops: Vec::new(),
            file_dialogs: FileDialogTracker::new(),
            pending_file_dialogs: BTreeMap::new(),
            pending_save_as: BTreeMap::new(),
            active_pdf: None,
            rpc_host: CefRsComponentRpcHost::default(),
            selected_cert_index: None,
            status_note: "Starting CEF...".to_owned(),
            pending_initial_url: None,
            smoke_stage: 0,
            smoke_deadline,
            smoke_eval_ok: false,
            smoke_rf_ok: false,
            smoke_bench_ok: false,
            smoke_post_ok: false,
            smoke_finished: false,
            verify_driver,
            verify_finished: false,
            stress_test: None,
            resize_hack: None,
            headless_started: false,
            shot_seq: 0,
            pending_shot: None,
            run_error: None,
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
        for tab in self.tabs.values() {
            if let ExampleTabView::Osr(b) = &tab.view {
                b.set_owner_hwnd(hwnd);
            }
        }
        if self.runtime.is_some() || self.startup_failed {
            return;
        }

        let mut settings = RuntimeSettings::default();
        settings.windowless_rendering_enabled = self.config.host_mode == ExampleHostMode::Osr;
        settings.uncaught_exception_stack_size = Some(10);
        settings.custom_schemes = build_custom_schemes();

        let mut policy = TrustedContentPolicy::allow_all_http_https(true);
        policy
            .allowed_origins
            .push("custom://cef-rs-component".into());
        policy
            .allowed_origins
            .push("test://cef-rs-component".into());

        let default_profile = if std::fs::create_dir_all(&self.config.cache_root).is_ok() {
            ProfileStorage::Persistent {
                directory: self.config.cache_root.clone(),
            }
        } else {
            ProfileStorage::Memory
        };

        let mut builder = RuntimeConfig::builder()
            .files(RuntimeFiles {
                directory: self.config.bundle.clone(),
                helper_executable: self.config.helper.clone(),
            })
            .root_cache_path(self.config.cache_root.clone())
            .thread_mode(self.config.mode)
            .default_profile(default_profile)
            .content_policy(policy)
            .settings(settings);

        if let Some((high, low)) = luid {
            builder = builder.target_adapter_luid(high, low);
        }

        let runtime_cfg = match builder.build() {
            Ok(cfg) => cfg,
            Err(err) => {
                self.fail_and_close(format!("RuntimeConfig invalid: {err}"), tx);
                return;
            }
        };

        let rt = match Runtime::start(
            runtime_cfg,
            RuntimeServices {
                events: self.obs.clone(),
                frames: Arc::new(IgnoreFrame),
                ui: self.dispatcher.clone(),
            },
        ) {
            Ok(rt) => rt,
            Err(err) => {
                let code = match err {
                    StartError::ProcessExitRequired { exit_code }
                    | StartError::InitializeFailed { exit_code } => {
                        exit_code.filter(|c| *c != 0).unwrap_or(1)
                    }
                    _ => 1,
                };
                EXIT_CODE.store(code, Ordering::Release);
                self.fail_and_close(
                    format!("rune-cef-example runtime start failed: {err:?}"),
                    tx,
                );
                return;
            }
        };

        let nz = |n: usize| NonZeroUsize::new(n).expect("non-zero");
        let _ = rt.set_resource_interceptor(Some(Arc::new(ExampleResourceInterceptor)));
        rt.set_allow_chrome_internal_urls(true);
        rt.set_js_bridge_allow_subframes(true);
        let _ = rt.set_host_capabilities(HostCapabilities {
            download: Some(self.cap_adapter.clone()),
            file_dialog: Some(self.cap_adapter.clone()),
            js_dialog: Some(self.cap_adapter.clone()),
            permission: Some(self.cap_adapter.clone()),
            auth: Some(self.cap_adapter.clone()),
            certificate: Some(self.cap_adapter.clone()),
            ..Default::default()
        });
        let _ = rt.configure_devtools(nz(MAX_EXAMPLE_TABS));
        let _ = rt.configure_finds(FindLimits {
            capacity: nz(MAX_EXAMPLE_TABS),
            max_query_bytes: nz(256),
        });
        let _ = rt.configure_source_views(SourceViewLimits {
            capacity: nz(MAX_EXAMPLE_TABS),
            max_source_bytes: nz(2 * 1024 * 1024),
        });
        if self.config.host_mode == ExampleHostMode::Osr
            && self.config.context_menu_mode != ContextMenuMode::CefNative
        {
            let _ = rt.configure_context_menus(ContextMenuConfig {
                capacity: nz(MAX_EXAMPLE_TABS),
                model_limits: MenuLimits {
                    max_entries: nz(64),
                    max_label_bytes: nz(512),
                    max_total_label_bytes: nz(16384),
                },
                context_limits: MenuContextLimits {
                    max_frame_id_bytes: nz(512),
                    max_text_bytes: nz(16384),
                    max_suggestions: nz(32),
                    max_total_bytes: nz(65536),
                },
            });
            let _ = rt.configure_menu_navigation(true);
            let _ = rt.configure_menu_structure(true);
        }

        self.runtime = Some(rt);
        let initial_url = self
            .config
            .initial_url
            .clone()
            .unwrap_or_else(|| DEFAULT_HOME_URL.into());
        self.pending_initial_url = Some(initial_url);
        self.status_note = "Initializing CEF context...".to_owned();
        tx.wake_after(Duration::from_millis(16));
    }

    fn fail_and_close(&mut self, msg: String, tx: &mut Tx) {
        eprintln!("{msg}");
        self.status_note = msg.clone();
        self.run_error.get_or_insert(msg);
        self.startup_failed = true;
        EXIT_CODE
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .ok();
        if self.runtime.is_some() {
            self.begin_runtime_shutdown(tx);
        } else {
            tx.close_window();
        }
    }

    pub(crate) fn open_tab_internal(
        &mut self,
        url: String,
        show_sidebar: bool,
        legacy_binding: bool,
    ) -> Result<u64, String> {
        let rt = self.runtime.as_mut().ok_or("Runtime absent")?;
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;

        let accelerated = self.config.host_mode == ExampleHostMode::Osr
            && self.config.backend != RenderPreference::SoftwareRequired;

        let mut options = BrowserOptions::default()
            .with_accelerated_osr(accelerated)
            .with_shared_texture_export(SharedTextureExportMode::D3d12NamedFence)
            .with_tooltip_events(true)
            .with_outbound_drag_policy(OutboundDragPolicy::AllowAsync)
            .with_accessibility_state(CefFeatureState::Enabled)
            .with_shortcut_filter(example_shortcut_filter())
            .with_headless_cdp(self.config.host_mode == ExampleHostMode::NativeHwnd)
            .with_js_bridge(JsBridgeConfig {
                enabled: true,
                allowed_origins: vec![
                    "https://*".into(),
                    "http://*".into(),
                    "custom://cef-rs-component".into(),
                    "test://cef-rs-component".into(),
                ],
                max_message_bytes: MAX_JS_PAYLOAD_BYTES,
                ..Default::default()
            });

        let scale = self.window_scale.max(0.5);
        let default_w = if show_sidebar { 936.0 } else { 1240.0 };
        let default_h = 696.0;
        let (vp_x_dip, vp_y_dip, vp_w_dip, vp_h_dip) = match self.viewport_dip {
            Some([rx, ry, rw, rh]) if rw >= 1.0 && rh >= 1.0 => (rx, ry, rw, rh),
            _ => (0.0, 100.0, default_w, default_h),
        };
        let initial_viewport = Viewport {
            width: vp_w_dip.round().max(1.0) as i32,
            height: vp_h_dip.round().max(1.0) as i32,
            scale,
        };

        match self.config.host_mode {
            ExampleHostMode::Osr => {
                if let Some(hwnd) = self.window_hwnd {
                    options = options.with_parent_hwnd(hwnd);
                }
            }
            ExampleHostMode::NativeHwnd => {
                let parent_hwnd = self.window_hwnd.ok_or("parent HWND unavailable")?;
                options = options.with_surface_mode(BrowserSurfaceMode::NativeChildHwnd(
                    NativeChildHwndConfig {
                        parent_hwnd,
                        initial_bounds: PixelRect {
                            x: (vp_x_dip * scale).round() as i32,
                            y: (vp_y_dip * scale).round() as i32,
                            width: (vp_w_dip * scale).round().max(1.0) as u32,
                            height: (vp_h_dip * scale).round().max(1.0) as u32,
                        },
                        activate_on_creation: false,
                    },
                ));
            }
        }

        if legacy_binding {
            rt.set_next_browser_legacy_binding(true);
        }
        let profile = Some(rt.default_profile_handle());
        let handle = rt
            .create_browser(BrowserConfig {
                initial_url: url.clone(),
                profile,
                render_preference: self.config.backend,
                viewport: initial_viewport,
                options,
            })
            .map_err(|e| format!("create tab {tab_id}: {e:?}"))?;
        let attachment = rt
            .attach_browser(&handle)
            .map_err(|e| format!("attach tab {tab_id}: {e:?}"))?;
        let browser_id = attachment.browser();

        let view = match self.config.host_mode {
            ExampleHostMode::Osr => {
                let b = CefRuneBrowser::new(attachment, 1, self.config.context_menu_mode);
                b.set_owner_hwnd(self.window_hwnd);
                if let Some(w) = &self.waker {
                    b.bind_waker(w.clone());
                }
                let _ = b.bind_context_menu(rt);
                ExampleTabView::Osr(b)
            }
            ExampleHostMode::NativeHwnd => {
                let parent_hwnd = self.window_hwnd.ok_or("parent HWND unavailable")?;
                let n = RuneNativeCefBrowser::new(attachment, parent_hwnd, 1)
                    .map_err(|e| format!("native view tab {tab_id}: {e:?}"))?;
                ExampleTabView::Native(n)
            }
        };

        self.model.add_tab(tab_id, url, show_sidebar);
        let find_open_flag = self
            .model
            .tab(tab_id)
            .expect("newly added tab exists")
            .find
            .open_flag
            .clone();

        let cap_queues = Arc::clone(&self.cap_queues);
        let wake = Arc::clone(&self.dispatcher);
        let popup_cap = Arc::clone(&self.cap_adapter);

        let handle_ref = view.handle();
        handle_ref.set_popup_policy(PopupPolicy::AllowNativePopup);
        handle_ref.set_popup_filter(Some(Arc::new(move |req| {
            if !req.policy_allowed {
                return PopupDecision::Cancel;
            }
            match req.disposition {
                PopupDisposition::NewForegroundTab | PopupDisposition::NewBackgroundTab => {
                    popup_cap.on_popup_request(req.clone());
                    PopupDecision::Cancel
                }
                _ => PopupDecision::AllowNativePopup {
                    no_javascript_access: false,
                },
            }
        })));
        handle_ref.set_pre_key_filter(Some(Arc::new(move |_browser, key| {
            if key.kind != BrowserKeyEventKind::KeyUp
                && key.windows_key_code == 0x1B
                && (key.modifiers
                    & (EVENTFLAG_CONTROL_DOWN | EVENTFLAG_ALT_DOWN | EVENTFLAG_COMMAND_DOWN))
                    == 0
                && find_open_flag.load(Ordering::Acquire)
            {
                push_queue(&cap_queues.escape_find_tabs, &wake, tab_id);
                return PreKeyDecision::Handled;
            }
            PreKeyDecision::PassThrough
        })));

        let _ = rt.set_find_sink(browser_id, Some(self.direct_finds.sink_for(browser_id)));
        let _ = rt.set_source_viewer(browser_id, Some(self.direct_sources.viewer_for(browser_id)));

        self.accounting.tabs_opened += 1;
        self.tabs.insert(
            tab_id,
            TabRuntime {
                browser_id,
                view,
                first_paint: false,
                closing_pending: false,
                smoke_eval_id: None,
                smoke_rf_eval_id: None,
                smoke_bench_eval_id: None,
                smoke_post_eval_id: None,
            },
        );
        self.sync_tab_visibility();
        Ok(tab_id)
    }

    pub(crate) fn sync_tab_visibility(&self) {
        let active = self.model.active_tab;
        let blocked = self.model.has_blocking_modal();
        for (id, t) in &self.tabs {
            let visible = if self.config.host_mode == ExampleHostMode::NativeHwnd {
                !blocked && active == Some(*id)
            } else {
                active == Some(*id)
            };
            t.view.set_visible(visible);
        }
    }

    fn begin_close_tab(&mut self, tab_id: u64) {
        let Some(t_rt) = self.tabs.get_mut(&tab_id) else {
            return;
        };
        if t_rt.closing_pending {
            return;
        }
        t_rt.closing_pending = true;
        if let Some(t) = self.model.tab_mut(tab_id) {
            t.closing_pending = true;
        }
        let _ = t_rt.view.handle().request_close(CloseMode::Graceful);
    }

    pub(crate) fn finalize_close_tab(&mut self, tab_id: u64, force_close: bool) {
        let Some(tab_rt) = self.tabs.remove(&tab_id) else {
            return;
        };
        let mut cancelled_downloads = Vec::new();
        if let Some(dl_id) = self
            .model
            .tab_mut(tab_id)
            .and_then(|t| cancel_active_download_on_close(&mut t.download, tab_rt.browser_id))
        {
            cancelled_downloads.push(dl_id);
        }
        let pending_ids: Vec<DownloadId> = self
            .pending_save_as
            .keys()
            .copied()
            .filter(|id| id.browser == tab_rt.browser_id)
            .collect();
        for dl_id in pending_ids {
            self.pending_save_as.remove(&dl_id);
            if !cancelled_downloads.contains(&dl_id) {
                cancelled_downloads.push(dl_id);
            }
        }
        if let Some(rt) = self.runtime.as_ref() {
            for dl_id in cancelled_downloads {
                let _ = rt.cancel_download(dl_id);
            }
            let _ = rt.set_find_sink(tab_rt.browser_id, None);
            let _ = rt.set_source_viewer(tab_rt.browser_id, None);
        }
        self.file_dialogs.clear_for_browser(tab_rt.browser_id);
        self.direct_finds.unregister(tab_rt.browser_id);
        self.direct_sources.unregister_browser(tab_rt.browser_id);

        let devtools_open = self.model.tab(tab_id).is_some_and(|t| t.devtools_open);
        if devtools_open && let Some(rt) = self.runtime.as_ref() {
            let _ = rt.close_dev_tools(tab_rt.browser_id);
        }

        self.model.close_tab(tab_id);
        if self.model.pending_cert.is_empty() {
            self.selected_cert_index = None;
        }

        if force_close && tab_rt.view.handle().snapshot().state != SessionState::Closed {
            tab_rt.view.request_close(CloseMode::Force);
        } else {
            tab_rt.view.retire();
        }
        self.sync_tab_visibility();
        self.accounting.tabs_closed += 1;
    }

    fn begin_window_close(&mut self, tx: &mut Tx) {
        if self.config.smoke.is_some() || self.config.verify_tests || self.tabs.is_empty() {
            self.begin_runtime_shutdown(tx);
            return;
        }
        if !self.model.window_close_pending {
            self.model.window_close_pending = true;
            let open_ids: Vec<u64> = self.tabs.keys().copied().collect();
            for id in open_ids {
                self.begin_close_tab(id);
            }
        }
        tx.wake_after(Duration::from_millis(16));
    }

    fn begin_runtime_shutdown(&mut self, tx: &mut Tx) {
        if self.shutdown_ticket.is_some() {
            return;
        }
        let open_ids: Vec<u64> = self.tabs.keys().copied().collect();
        for id in open_ids {
            self.finalize_close_tab(id, true);
        }
        if let Some(rt) = self.runtime.as_mut() {
            let deadline = Instant::now() + DRAIN_BUDGET;
            self.shutdown_deadline = Some(deadline);
            let ticket = rt.request_shutdown(CloseMode::Graceful, deadline);
            self.shutdown_ticket = Some(ticket);
            self.status_note = "Shutting down CEF...".to_owned();
            tx.wake_after(Duration::from_millis(16));
        } else {
            tx.close_window();
        }
    }

    pub(crate) fn apply_action(&mut self, action: ExampleAction, tx: &mut Tx) {
        match action {
            ExampleAction::NewTab(opt_url) => {
                let url = opt_url.unwrap_or_else(|| DEFAULT_HOME_URL.into());
                if let Err(err) = self.open_tab_internal(url, false, false) {
                    self.status_note = err;
                }
            }
            ExampleAction::NewTabLegacy(url) => {
                if let Err(err) = self.open_tab_internal(url, false, true) {
                    self.status_note = err;
                }
            }
            ExampleAction::SwitchTab(id) => {
                self.model.switch_tab(id);
                self.sync_tab_visibility();
            }
            ExampleAction::CloseTab(id) => {
                self.begin_close_tab(id);
            }
            ExampleAction::NavigateHome => {
                self.apply_action(ExampleAction::NavigateActive(DEFAULT_HOME_URL.into()), tx);
            }
            ExampleAction::NavigateActive(raw) => {
                if let Some(url) = normalize_user_url(&raw)
                    && let Some(id) = self.model.active_tab
                    && let Some(rt_tab) = self.tabs.get(&id)
                {
                    if let Some(t) = self.model.tab_mut(id) {
                        t.address_edit.replace_text(&url);
                    }
                    rt_tab.view.navigate(url);
                }
            }
            ExampleAction::Back => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.go_back();
                }
            }
            ExampleAction::Forward => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.go_forward();
                }
            }
            ExampleAction::Reload => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.reload();
                }
            }
            ExampleAction::StopLoading => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.stop_load();
                }
            }
            ExampleAction::ZoomSteps(steps) => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.step_zoom(steps);
                }
            }
            ExampleAction::ZoomReset => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.reset_zoom();
                }
            }
            ExampleAction::ToggleAudioMute => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.toggle_audio_muted();
                }
            }
            ExampleAction::ToggleDevTools => {
                if let (Some(id), Some(rt)) = (self.model.active_tab, self.runtime.as_ref())
                    && let Some(t_rt) = self.tabs.get(&id)
                    && let Some(t_model) = self.model.tab_mut(id)
                {
                    t_model.devtools_open = !t_model.devtools_open;
                    if t_model.devtools_open {
                        t_rt.view.open_devtools(rt);
                    } else {
                        t_rt.view.close_devtools(rt);
                    }
                }
            }
            ExampleAction::ClearHttpAuthCredentials => {
                if let Some(rt) = self.runtime.as_ref() {
                    let profile = rt.default_profile_handle();
                    let _ = rt.clear_profile_http_auth_credentials(profile);
                    if let Some(t) = self.model.active_tab_mut() {
                        t.output_message = "Cleared HTTP auth credentials".into();
                    }
                }
            }
            ExampleAction::ToggleSidebar => {
                if let Some(t) = self.model.active_tab_mut() {
                    t.show_sidebar = !t.show_sidebar;
                }
            }
            ExampleAction::ToggleDownloadInfo => {
                if let Some(t) = self.model.active_tab_mut() {
                    t.show_download_info = !t.show_download_info;
                }
            }
            ExampleAction::ExecuteJs(script) => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    t.view.execute_javascript(script);
                }
            }
            ExampleAction::EvaluateJs(script) => {
                if let Some(t) = self.model.active_tab.and_then(|id| self.tabs.get(&id)) {
                    let _ = t.view.evaluate_script(script, 5000);
                }
            }
            ExampleAction::SetRenderAngle(deg) => {
                if let Some(id) = self.model.active_tab
                    && let Some(t_model) = self.model.tab_mut(id)
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    t_model.render_angle_deg = deg.clamp(-180.0, 180.0);
                    t_rt.view
                        .sync_osr_rendering(t_model.render_angle_deg, t_model.watermark_opacity);
                }
            }
            ExampleAction::SetWatermarkOpacity(op) => {
                if let Some(id) = self.model.active_tab
                    && let Some(t_model) = self.model.tab_mut(id)
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    t_model.watermark_opacity = op.clamp(0.0, 1.0);
                    t_rt.view
                        .sync_osr_rendering(t_model.render_angle_deg, t_model.watermark_opacity);
                }
            }
            ExampleAction::LoadCustomPost => {
                if let Some(id) = self.model.active_tab
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    if let Some(t_model) = self.model.tab_mut(id) {
                        t_model.address_edit.replace_text(CUSTOM_POST_URL);
                        t_model.output_message =
                            format_runtime_summary("Submitting Load Custom Request POST...");
                    }
                    t_rt.view.load_url_with_post_data(
                        CUSTOM_POST_URL.into(),
                        b"test=123&data=456".to_vec(),
                        Some("application/x-www-form-urlencoded".into()),
                    );
                }
            }
            ExampleAction::RunBindingStressTest => {
                if let Some(id) = self.model.active_tab
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    if let Some(t_model) = self.model.tab_mut(id) {
                        t_model.address_edit.replace_text(BINDING_TEST_URL);
                        t_model.output_message =
                            format_runtime_summary("Running Javascript Binding Stress Test...");
                    }
                    t_rt.view.navigate(BINDING_TEST_URL.into());
                    self.stress_test = Some((id, 1, Instant::now() + Duration::from_millis(2500)));
                    tx.wake_after(Duration::from_millis(32));
                }
            }
            ExampleAction::ResizeHackTests => {
                let _ = self.open_tab_internal(DEFAULT_HOME_URL.into(), true, false);
                let _ = self.open_tab_internal(BINDING_TEST_URL.into(), false, false);
                self.resize_hack = Some((0, Instant::now() + Duration::from_millis(90)));
                tx.wake_after(Duration::from_millis(32));
            }
            ExampleAction::ExportPdfPrompt => {
                let options = FileDialogOptions {
                    title: "Export PDF".into(),
                    directory: Some(self.output_dir.clone()),
                    file_name: Some("PrintToPdf.pdf".into()),
                    filters: vec![("PDF Document".into(), vec!["pdf".into()])],
                    ..Default::default()
                };
                tx.save_file(options, |s: &mut ExampleAppState, result, tx| {
                    if let Ok(Some(mut path)) = result {
                        let has_pdf = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
                        if !has_pdf {
                            let mut os = path.into_os_string();
                            os.push(".pdf");
                            path = PathBuf::from(os);
                        }
                        s.apply_action(ExampleAction::ExportPdfToPath(path), tx);
                    }
                });
            }
            ExampleAction::ExportPdfToPath(dest) => {
                if let (Some(id), Some(rt)) = (self.model.active_tab, self.runtime.as_ref())
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    match rt.print_to_pdf(
                        t_rt.browser_id,
                        dest.clone(),
                        PdfExportOptions::default(),
                    ) {
                        Ok(ticket) => {
                            self.active_pdf = Some((id, dest.clone(), ticket));
                            if let Some(t) = self.model.tab_mut(id) {
                                t.output_message = format!("Printing PDF -> {}", dest.display());
                            }
                            tx.wake_after(Duration::from_millis(16));
                        }
                        Err(err) => {
                            let msg = format!("Unable to save Pdf ({}) ({err:?})", dest.display());
                            self.model.notice_dialog = Some(NoticeDialog {
                                title: "Print Current tab to PDF".into(),
                                message: msg.clone(),
                            });
                            if let Some(t) = self.model.tab_mut(id) {
                                t.output_message = msg;
                            }
                            self.sync_tab_visibility();
                        }
                    }
                }
            }
            ExampleAction::DismissNoticeDialog => {
                self.model.notice_dialog = None;
                self.sync_tab_visibility();
            }
            ExampleAction::CloseSourceViewer => {
                if let Some(modal) = self.model.source_modal.take() {
                    let _ = modal.control.closed();
                }
                self.sync_tab_visibility();
            }
            ExampleAction::ResolveJsDialog { accept } => {
                if let Some(dlg) = self.model.pending_js_dialog.take()
                    && let Some(rt) = self.runtime.as_ref()
                {
                    let decision = if accept {
                        JsDialogDecision::Accept {
                            prompt_input: (dlg.kind == JsDialogKind::Prompt)
                                .then(|| dlg.prompt_edit.text.clone()),
                        }
                    } else {
                        JsDialogDecision::Cancel
                    };
                    let _ = rt.resolve_js_dialog(dlg.id, decision);
                }
                self.sync_tab_visibility();
            }
            ExampleAction::OpenFindBar => {
                if let Some(id) = self.model.active_tab
                    && self.open_find_bar_for_tab(id)
                {
                    self.trigger_find_for_tab(id, true, false);
                }
            }
            ExampleAction::CloseFindBar => {
                if let Some(id) = self.model.active_tab {
                    self.close_find_bar_for_tab(id);
                }
            }
            ExampleAction::FindToggleCase => {
                if let Some(id) = self.model.active_tab
                    && let Some(t) = self.model.tab_mut(id)
                {
                    t.find.match_case = !t.find.match_case;
                    self.trigger_find_for_tab(id, true, false);
                }
            }
            ExampleAction::FindDispatch {
                forward,
                force_find_next,
            } => {
                if let Some(id) = self.model.active_tab {
                    let was_open = self.model.tab(id).is_some_and(|t| t.find.open);
                    if !was_open {
                        let _ = self.open_find_bar_for_tab(id);
                    }
                    self.trigger_find_for_tab(id, forward, force_find_next);
                }
            }
            ExampleAction::ViewSource => {
                if let (Some(id), Some(rt)) = (self.model.active_tab, self.runtime.as_ref())
                    && let Some(t_rt) = self.tabs.get(&id)
                    && let Err(err) = rt.view_source(t_rt.browser_id)
                    && let Some(t_model) = self.model.tab_mut(id)
                {
                    t_model.output_message = format!("View Source failed: {err:?}");
                }
            }
            ExampleAction::ToggleAskSaveAs => {
                self.model.ask_save_as = !self.model.ask_save_as;
            }
            ExampleAction::CancelDownload(tab_id) => {
                if let Some(dl_id) = self.model.tab_mut(tab_id).and_then(|t| {
                    if t.download.is_complete || t.download.is_cancelled {
                        return None;
                    }
                    let id = t.download.download_id?;
                    t.mark_download_cancelled("Cancelled by user");
                    Some(id)
                }) {
                    if self.model.active_save_as_download == Some(dl_id) {
                        self.model.active_save_as_download = None;
                    }
                    self.pending_save_as.remove(&dl_id);
                    if let Some(rt) = self.runtime.as_ref() {
                        let _ = rt.cancel_download(dl_id);
                    }
                    self.sync_tab_visibility();
                }
            }
            ExampleAction::OpenContainingFolder(path) => {
                let _ = tx.reveal_path(path);
            }
            ExampleAction::ResolvePermission { allow } => {
                if let Some(modal) = self.model.pop_front_permission()
                    && let Some(rt) = self.runtime.as_ref()
                {
                    let _ = rt.resolve_permission(
                        modal.request.id,
                        if allow {
                            PermissionDecision::Allow {
                                media_mask: modal.request.requested_permissions,
                            }
                        } else {
                            PermissionDecision::Deny
                        },
                    );
                }
                self.sync_tab_visibility();
            }
            ExampleAction::ResolveAuth { submit } => {
                if let Some(mut modal) = self.model.pop_front_auth()
                    && let Some(rt) = self.runtime.as_ref()
                {
                    let req_id = modal.request.id;
                    let decision = build_auth_decision_and_wipe(&mut modal, submit);
                    let _ = rt.resolve_auth(req_id, decision);
                }
                self.sync_tab_visibility();
            }
            ExampleAction::ResolveCertificate { accept } => {
                if let Some(modal) = self.model.pop_front_cert()
                    && let Some(rt) = self.runtime.as_ref()
                {
                    let req_id = modal.request_id();
                    let decision = match (&modal.kind, accept) {
                        (_, false) => CertificateDecision::Cancel,
                        (PendingCertKind::ServerError(_), true) => CertificateDecision::Accept {
                            certificate_index: None,
                        },
                        (PendingCertKind::ClientSelect(req), true) => {
                            let chosen = self
                                .selected_cert_index
                                .filter(|idx| req.certificates.iter().any(|c| c.index == *idx))
                                .or_else(|| req.certificates.first().map(|c| c.index));
                            match chosen {
                                Some(index) => CertificateDecision::Accept {
                                    certificate_index: Some(index),
                                },
                                None => CertificateDecision::Cancel,
                            }
                        }
                    };
                    let _ = rt.resolve_certificate(req_id, decision);
                }
                self.selected_cert_index =
                    self.model.pending_cert.front().and_then(|c| match &c.kind {
                        PendingCertKind::ClientSelect(req) => {
                            req.certificates.first().map(|x| x.index)
                        }
                        PendingCertKind::ServerError(_) => None,
                    });
                self.sync_tab_visibility();
            }
            ExampleAction::ResolveBeforeUnload(allow) => {
                if let Some(modal) = self.model.pop_front_before_unload() {
                    if !allow {
                        if let Some(t) = self.model.tab_mut(modal.tab_id) {
                            t.closing_pending = false;
                        }
                        self.model.window_close_pending = false;
                        if let Some(t_rt) = self.tabs.get_mut(&modal.tab_id) {
                            t_rt.closing_pending = false;
                        }
                    }
                    if let Some(t_rt) = self.tabs.get(&modal.tab_id) {
                        t_rt.view.resolve_before_unload(modal.request, allow);
                    }
                }
                self.sync_tab_visibility();
            }
            ExampleAction::CaptureScreenshot => {
                if let Some(id) = self.model.active_tab
                    && let Some(t_rt) = self.tabs.get(&id)
                {
                    let fut = t_rt
                        .view
                        .capture_screenshot_png(Some(Duration::from_secs(4)));
                    self.pending_shot = Some((id, fut));
                    self.status_note = "Capturing PNG screenshot...".to_owned();
                    tx.wake_after(Duration::from_millis(16));
                }
            }
            ExampleAction::ExitApp => {
                self.begin_window_close(tx);
            }
        }
    }

    pub(crate) fn open_find_bar_for_tab(&mut self, tab_id: u64) -> bool {
        if self.model.active_tab != Some(tab_id) {
            self.model.switch_tab(tab_id);
        }
        let mut should_search = false;
        if let Some(t) = self.model.tab_mut(tab_id) {
            let was_open = t.find.open;
            t.find.set_open(true);
            if !t.find.quarantined {
                t.find.last_error = None;
            }
            should_search = !was_open && !t.find.query_edit.text.is_empty() && !t.find.quarantined;
        }
        self.model.sync_active_find_flag();
        self.sync_tab_visibility();
        should_search
    }

    pub(crate) fn close_find_bar_for_tab(&mut self, tab_id: u64) {
        let planned = self
            .model
            .tab_mut(tab_id)
            .and_then(|t| plan_close_find_bar(&mut t.find));
        self.model.sync_active_find_flag();
        if let Some(cmd) = planned {
            self.dispatch_find_command(tab_id, cmd);
        }
    }

    pub(crate) fn trigger_find_for_tab(
        &mut self,
        tab_id: u64,
        forward: bool,
        force_find_next: bool,
    ) {
        let planned = self
            .model
            .tab_mut(tab_id)
            .and_then(|t| plan_find_command(&mut t.find, forward, force_find_next));
        if let Some(cmd) = planned {
            self.dispatch_find_command(tab_id, cmd);
        }
    }

    fn dispatch_find_command(&mut self, tab_id: u64, cmd: FindCommandKind) {
        let Some(browser_id) = self.tabs.get(&tab_id).map(|t| t.browser_id) else {
            return;
        };
        let Some(rt) = self.runtime.as_ref() else {
            return;
        };
        match cmd {
            FindCommandKind::Start {
                query,
                forward,
                match_case,
                find_next,
            } => {
                if let Err(err) = rt.find(browser_id, &query, forward, match_case, find_next)
                    && let Some(t) = self.model.tab_mut(tab_id)
                {
                    handle_find_dispatch_error(&mut t.find, &err);
                }
            }
            FindCommandKind::StopClearSelection => {
                let _ = rt.stop_finding(browser_id, true);
            }
        }
    }

    fn complete_file_dialog(&mut self, request_id: HostRequestId, paths: Option<Vec<PathBuf>>) {
        self.model.clear_active_file_dialog_if(request_id);
        let mode = self.pending_file_dialogs.remove(&request_id);
        if self.file_dialogs.take_for_resolution(request_id)
            && let Some(kind) = mode
            && let Some(rt) = self.runtime.as_ref()
        {
            let decision = match paths {
                Some(list) => cap_selected_paths(list, kind),
                None => FileDialogDecision::Cancel,
            };
            let _ = rt.resolve_file_dialog(request_id, decision);
        }
        self.sync_tab_visibility();
    }

    fn complete_save_as_download(&mut self, request_id: DownloadId, chosen: Option<PathBuf>) {
        if self.model.active_save_as_download == Some(request_id) {
            self.model.active_save_as_download = None;
        }
        let Some((tab_id, seq, clean_name, req)) = self.pending_save_as.remove(&request_id) else {
            return;
        };
        let Some(path) = chosen else {
            if let Some(t) = self.model.tab_mut(tab_id) {
                t.mark_download_cancelled("Save dialog cancelled");
            }
            if let Some(rt) = self.runtime.as_ref() {
                let _ = rt.cancel_download(request_id);
            }
            self.sync_tab_visibility();
            return;
        };
        match resolve_download_destination(&self.output_dir, seq, &clean_name, Some(path), &[]) {
            Ok(dest) => {
                if let Some(t) = self.model.tab_mut(tab_id) {
                    t.download.full_path = dest.to_string_lossy().into_owned();
                }
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.confirm_download(req.id, dest);
                }
            }
            Err(err) => {
                if let Some(t) = self.model.tab_mut(tab_id) {
                    t.mark_download_cancelled(format!("Invalid destination: {err:?}"));
                }
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.cancel_download(req.id);
                }
            }
        }
        self.sync_tab_visibility();
    }

    fn find_owner_tab(&self, browser: BrowserId) -> Option<u64> {
        self.tabs
            .iter()
            .find(|(_, t)| t.browser_id == browser)
            .map(|(id, _)| *id)
    }

    fn drain_capabilities(&mut self, tx: &mut Tx) {
        for id in self
            .cap_queues
            .file_dialog_cancellations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            self.file_dialogs.cancel_request(id);
            self.pending_file_dialogs.remove(&id);
            self.model.clear_active_file_dialog_if(id);
        }
        for id in self
            .cap_queues
            .js_dialog_cancellations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            if self
                .model
                .pending_js_dialog
                .as_ref()
                .is_some_and(|d| d.id == id)
            {
                self.model.pending_js_dialog = None;
            }
        }
        for id in self
            .cap_queues
            .permission_cancellations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            self.model.cancel_permission(id);
        }
        for id in self
            .cap_queues
            .auth_cancellations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            self.model.cancel_auth(id);
        }
        for id in self
            .cap_queues
            .cert_cancellations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            if self.model.cancel_cert(id) {
                self.selected_cert_index =
                    self.model.pending_cert.front().and_then(|c| match &c.kind {
                        PendingCertKind::ClientSelect(req) => {
                            req.certificates.first().map(|x| x.index)
                        }
                        PendingCertKind::ServerError(_) => None,
                    });
            }
        }
        let escape_tabs: Vec<_> = self
            .cap_queues
            .escape_find_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for tab_id in escape_tabs {
            self.close_find_bar_for_tab(tab_id);
        }

        let file_reqs: Vec<_> = self
            .cap_queues
            .file_dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in file_reqs {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                }
            } else if !self.file_dialogs.record_request(req.id) {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                }
            } else {
                self.pending_file_dialogs.insert(req.id, req.mode);
                self.model.active_native_file_dialog = Some(req.id);
                let req_id = req.id;
                let kind = req.mode;
                match kind {
                    FileDialogKind::Save => {
                        let (dir, suggested) =
                            split_save_default_path(&req.default_file_path, &self.output_dir);
                        let opts = FileDialogOptions {
                            title: "Save File".into(),
                            directory: Some(dir),
                            file_name: suggested,
                            ..Default::default()
                        };
                        tx.save_file(opts, move |s: &mut ExampleAppState, res, _| {
                            let paths = res.ok().flatten().map(|p| vec![p]);
                            s.complete_file_dialog(req_id, paths);
                        });
                    }
                    FileDialogKind::OpenMultiple => {
                        tx.open_files(
                            FileDialogOptions::default(),
                            move |s: &mut ExampleAppState, res, _| {
                                let paths = res.ok().flatten();
                                s.complete_file_dialog(req_id, paths);
                            },
                        );
                    }
                    FileDialogKind::OpenFolder => {
                        tx.open_folder(
                            FileDialogOptions::default(),
                            move |s: &mut ExampleAppState, res, _| {
                                let paths = res.ok().flatten().map(|p| vec![p]);
                                s.complete_file_dialog(req_id, paths);
                            },
                        );
                    }
                    FileDialogKind::Open => {
                        tx.open_file(
                            FileDialogOptions::default(),
                            move |s: &mut ExampleAppState, res, _| {
                                let paths = res.ok().flatten().map(|p| vec![p]);
                                s.complete_file_dialog(req_id, paths);
                            },
                        );
                    }
                }
            }
        }

        let perms: Vec<_> = self
            .cap_queues
            .permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in perms {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_permission(req.id, PermissionDecision::Deny);
                }
            } else {
                let owner_id = self.find_owner_tab(req.id.browser);
                let tab_id = owner_id.or(self.model.active_tab).unwrap_or(0);
                self.model.enqueue_permission(PendingPermissionModal {
                    tab_id,
                    browser_id: req.id.browser,
                    request: req,
                });
            }
        }

        let auths: Vec<_> = self
            .cap_queues
            .auths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in auths {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_auth(req.id, AuthDecision::Cancel);
                }
            } else {
                let owner_id = self.find_owner_tab(req.id.browser);
                let tab_id = owner_id.or(self.model.active_tab).unwrap_or(0);
                let mut pw = rune::TextEdit::new("");
                pw.set_secure(true);
                self.model.enqueue_auth(PendingAuthModal {
                    tab_id,
                    browser_id: req.id.browser,
                    request: req,
                    username_edit: rune::TextEdit::new(""),
                    password_edit: pw,
                });
            }
        }

        let cert_errs: Vec<_> = self
            .cap_queues
            .cert_errors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in cert_errs {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_certificate(req.id, CertificateDecision::Cancel);
                }
            } else {
                let owner_id = self.find_owner_tab(req.id.browser);
                let tab_id = owner_id.or(self.model.active_tab).unwrap_or(0);
                self.model.enqueue_cert(PendingCertModal {
                    tab_id,
                    browser_id: req.id.browser,
                    kind: PendingCertKind::ServerError(req),
                });
                if self.model.pending_cert.len() == 1 {
                    self.selected_cert_index = None;
                }
            }
        }

        let client_certs: Vec<_> = self
            .cap_queues
            .client_certs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in client_certs {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt.resolve_certificate(req.id, CertificateDecision::Cancel);
                }
            } else {
                let owner_id = self.find_owner_tab(req.id.browser);
                let tab_id = owner_id.or(self.model.active_tab).unwrap_or(0);
                let first_idx = req.certificates.first().map(|c| c.index);
                self.model.enqueue_cert(PendingCertModal {
                    tab_id,
                    browser_id: req.id.browser,
                    kind: PendingCertKind::ClientSelect(req),
                });
                if self.model.pending_cert.len() == 1 {
                    self.selected_cert_index = first_idx;
                }
            }
        }

        let js_dlgs: Vec<_> = self
            .cap_queues
            .js_dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for req in js_dlgs {
            if self.config.smoke.is_some() || self.config.verify_tests {
                if let Some(rt) = self.runtime.as_ref() {
                    let _ = rt
                        .resolve_js_dialog(req.id, JsDialogDecision::Accept { prompt_input: None });
                }
            } else {
                self.model.pending_js_dialog = Some(PendingJsDialog {
                    id: req.id,
                    kind: req.kind,
                    origin_url: req.origin_url,
                    message: req.message_text,
                    prompt_edit: rune::TextEdit::new(&req.default_prompt_text),
                });
            }
        }

        let dls: Vec<_> = self
            .cap_queues
            .downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for (seq, req) in dls {
            let clean_name = sanitize_download_filename(&req.suggested_name);
            let owner_id = self.find_owner_tab(req.id.browser);
            let ask_save_as =
                self.model.ask_save_as && self.config.smoke.is_none() && !self.config.verify_tests;
            if ask_save_as {
                let tid = owner_id.or(self.model.active_tab).unwrap_or(0);
                if let Some(t) = self.model.tab_mut(tid) {
                    t.apply_download_request(req.id.browser, &req);
                    t.download.last_action = "PromptSaveAs".into();
                    t.download.suggested_file_name = clean_name.clone();
                    t.download.full_path.clear();
                    t.show_download_info = true;
                }
                self.model.active_save_as_download = Some(req.id);
                let dl_id = req.id;
                self.pending_save_as
                    .insert(dl_id, (tid, seq, clean_name.clone(), req));
                let opts = FileDialogOptions {
                    title: "Save Download As".into(),
                    directory: Some(self.output_dir.clone()),
                    file_name: Some(clean_name),
                    ..Default::default()
                };
                tx.save_file(opts, move |s: &mut ExampleAppState, res, _| {
                    s.complete_save_as_download(dl_id, res.ok().flatten());
                });
            } else {
                match resolve_download_destination(
                    &self.output_dir,
                    seq,
                    &req.suggested_name,
                    None,
                    &[],
                ) {
                    Ok(dest) => {
                        let tid = owner_id.or(self.model.active_tab);
                        if let Some(t) = tid.and_then(|id| self.model.tab_mut(id)) {
                            t.apply_download_request(req.id.browser, &req);
                            t.download.suggested_file_name = clean_name.clone();
                            t.download.full_path = dest.to_string_lossy().into_owned();
                            t.show_download_info = true;
                        }
                        if let Some(rt) = self.runtime.as_ref() {
                            let _ = rt.confirm_download(req.id, dest);
                        }
                    }
                    Err(err) => {
                        let tid = owner_id.or(self.model.active_tab);
                        if let Some(t) = tid.and_then(|id| self.model.tab_mut(id)) {
                            t.apply_download_request(req.id.browser, &req);
                            t.mark_download_cancelled(format!("Invalid destination: {err:?}"));
                            t.show_download_info = true;
                        }
                        if let Some(rt) = self.runtime.as_ref() {
                            let _ = rt.cancel_download(req.id);
                        }
                    }
                }
            }
        }

        let progs: Vec<_> = self
            .cap_queues
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for prog in progs {
            let owner_id = self.find_owner_tab(prog.id.browser);
            let tid = owner_id.or(self.model.active_tab);
            if let Some(t) = tid.and_then(|id| self.model.tab_mut(id)) {
                t.apply_download_progress(&prog);
                if t.download.is_complete {
                    t.output_message = format!("Download complete: {}", t.download.full_path);
                }
            }
        }

        let popups: Vec<_> = self
            .cap_queues
            .popups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for popup in popups {
            if let Err(err) = self.open_tab_internal(popup.target_url, false, false) {
                self.run_error.get_or_insert(err);
                break;
            }
        }

        self.sync_tab_visibility();
    }

    fn step_smoke(&mut self, tx: &mut Tx) {
        if self.config.smoke.is_none() || self.smoke_finished || self.shutdown_ticket.is_some() {
            return;
        }
        tx.wake_after(Duration::from_millis(32));
        if self.smoke_stage == 0
            && let Some(t1) = self.tabs.get(&1)
            && t1.first_paint
            && !t1.view.handle().snapshot().navigation.is_loading
        {
            if self.config.host_mode == ExampleHostMode::Osr
                && self.config.backend == RenderPreference::D3d11Required
            {
                let stats = t1.view.surface_stats().unwrap_or_default();
                let maps = self
                    .runtime
                    .as_ref()
                    .and_then(|rt| rt.frame_capture_diagnostics(t1.browser_id).ok())
                    .map_or(0, |d| d.maps);
                if let Some(err) = stats.last_error {
                    self.run_error = Some(format!("NativeSurface error: {err}"));
                    self.smoke_finished = true;
                    return;
                }
                if stats.gpu_frames_pushed == 0 || maps > 0 {
                    self.run_error = Some(format!(
                        "D3d11 constraint failed: gpu={} maps={maps}",
                        stats.gpu_frames_pushed
                    ));
                    self.smoke_finished = true;
                    return;
                }
            }
            if let Some(m1) = self.model.tab_mut(1) {
                m1.render_angle_deg = -28.0;
                m1.watermark_opacity = 0.55;
            }
            if let Some(t1) = self.tabs.get(&1) {
                t1.view.sync_osr_rendering(-28.0, 0.55);
                if self.config.host_mode == ExampleHostMode::Osr {
                    println!("RUNE_EXAMPLE_TRANSFORM angle=-28.0 opacity=0.55");
                }
                let eval_id = t1.view.evaluate_script(
                    "(() => ({ sum: 1 + 1, skipFn: () => 99 }))().sum".into(),
                    5000,
                );
                if let Some(t1_mut) = self.tabs.get_mut(&1) {
                    t1_mut.smoke_eval_id = eval_id;
                }
            }
            self.smoke_stage = 1;
        } else if self.smoke_stage == 1 && self.smoke_eval_ok {
            if let Err(err) = self.open_tab_internal(RESPONSE_FILTER_TEST_URL.into(), false, false)
            {
                self.run_error = Some(err);
                self.smoke_finished = true;
                return;
            }
            self.smoke_stage = 2;
        } else if self.smoke_stage == 2
            && let Some(t2) = self.tabs.get(&2)
            && t2.first_paint
            && !t2.view.handle().snapshot().navigation.is_loading
            && t2
                .view
                .handle()
                .snapshot()
                .navigation
                .address
                .starts_with(RESPONSE_FILTER_TEST_URL)
        {
            let eval_id = t2.view.evaluate_script(
                "(document.body.innerText.includes('This is the replaced string!') && !document.body.innerText.includes('REPLACE_THIS_STRING')) ? 'FILTER_VERIFIED' : 'FILTER_MISSING'".into(),
                5000,
            );
            if let Some(t2_mut) = self.tabs.get_mut(&2) {
                t2_mut.smoke_rf_eval_id = eval_id;
            }
            self.smoke_stage = 3;
        } else if self.smoke_stage == 3 && self.smoke_rf_ok {
            println!("RUNE_EXAMPLE_RESPONSE_FILTER ok=true");
            if let Err(err) = self.open_tab_internal(BENCHMARK_SUITE_URL.into(), false, false) {
                self.run_error = Some(err);
                self.smoke_finished = true;
                return;
            }
            self.smoke_stage = 4;
        } else if self.smoke_stage == 4
            && let Some(t3) = self.tabs.get(&3)
            && t3.first_paint
            && !t3.view.handle().snapshot().navigation.is_loading
            && t3
                .view
                .handle()
                .snapshot()
                .navigation
                .address
                .starts_with(BENCHMARK_SUITE_URL)
            && t3
                .view
                .handle()
                .snapshot()
                .navigation
                .title
                .starts_with("BenchmarkSuite:")
        {
            let eval_id = t3.view.evaluate_script(
                "(window.__benchmarkSummary && window.__benchmarkSummary.ok === true) ? 'BENCHMARK_OK' : JSON.stringify(window.__benchmarkSummary)".into(),
                2500,
            );
            if let Some(t3_mut) = self.tabs.get_mut(&3) {
                t3_mut.smoke_bench_eval_id = eval_id;
            }
            self.smoke_stage = 5;
        } else if self.smoke_stage == 5 && self.smoke_bench_ok {
            println!("RUNE_EXAMPLE_BENCHMARK ok=true");
            if let Some(m3) = self.model.tab_mut(3) {
                m3.address_edit.replace_text(CUSTOM_POST_URL);
            }
            if let Some(t3) = self.tabs.get(&3) {
                t3.view.load_url_with_post_data(
                    CUSTOM_POST_URL.into(),
                    b"test=123&data=456".to_vec(),
                    Some("application/x-www-form-urlencoded".into()),
                );
            }
            self.smoke_stage = 6;
        } else if self.smoke_stage == 6
            && let Some(t3) = self.tabs.get(&3)
            && !t3.view.handle().snapshot().navigation.is_loading
            && t3.view.handle().snapshot().navigation.address == CUSTOM_POST_URL
        {
            let eval_id = t3.view.evaluate_script(
                "(document.body && document.body.innerText.includes('Post Data: test=123&data=456')) ? 'POST_OK' : (document.body ? document.body.innerText : 'NO_BODY')".into(),
                2500,
            );
            if let Some(t3_mut) = self.tabs.get_mut(&3) {
                t3_mut.smoke_post_eval_id = eval_id;
            }
            self.smoke_stage = 7;
        } else if self.smoke_stage == 7 && self.smoke_post_ok {
            println!("RUNE_EXAMPLE_CUSTOM_POST ok=true");
            self.smoke_finished = true;
            self.begin_runtime_shutdown(tx);
            return;
        }

        if self.smoke_deadline.is_some_and(|dl| Instant::now() >= dl) {
            self.smoke_finished = true;
            self.run_error = Some(format!(
                "rune-cef-example smoke timed out (stage={} eval_ok={} rf_ok={} bench_ok={} post_ok={})",
                self.smoke_stage,
                self.smoke_eval_ok,
                self.smoke_rf_ok,
                self.smoke_bench_ok,
                self.smoke_post_ok
            ));
            self.begin_runtime_shutdown(tx);
        }
    }
}

fn example_shortcut_filter() -> ShortcutFilter {
    ShortcutFilter::new(vec![
        ShortcutRule {
            id: ShortcutId(1),
            windows_key_code: 0x46, // Ctrl+F
            shift: false,
            control: true,
            alt: false,
            platform: false,
        },
        ShortcutRule {
            id: ShortcutId(2),
            windows_key_code: 0x72, // F3
            shift: false,
            control: false,
            alt: false,
            platform: false,
        },
        ShortcutRule {
            id: ShortcutId(3),
            windows_key_code: 0x72, // Shift+F3
            shift: true,
            control: false,
            alt: false,
            platform: false,
        },
        ShortcutRule {
            id: ShortcutId(4),
            windows_key_code: 0x55, // Ctrl+U
            shift: false,
            control: true,
            alt: false,
            platform: false,
        },
        ShortcutRule {
            id: ShortcutId(5),
            windows_key_code: 0x54, // Ctrl+T
            shift: false,
            control: true,
            alt: false,
            platform: false,
        },
        ShortcutRule {
            id: ShortcutId(6),
            windows_key_code: 0x57, // Ctrl+W
            shift: false,
            control: true,
            alt: false,
            platform: false,
        },
    ])
    .expect("valid shortcut filter")
}

fn on_setup(s: &mut ExampleAppState, waker: Waker) {
    s.waker = Some(waker.clone());
    s.dispatcher.bind_waker(waker);
}

fn on_poll(s: &mut ExampleAppState, _dt: f64, tx: &mut Tx) -> bool {
    let mut changed = s.dispatcher.take_dirty();

    if rune::is_headless()
        && !s.headless_started
        && s.runtime.is_none()
        && !s.startup_failed
        && s.shutdown_ticket.is_none()
    {
        s.headless_started = true;
        s.on_window_ready(None, adapter_luid(), tx.scale().max(0.5), tx);
        changed = true;
    }

    if s.config.mode == ThreadMode::Integrated
        && let Some(rt) = s.runtime.as_mut()
    {
        let _ = rt.pump();
        tx.wake_after(Duration::from_millis(8));
    }

    if let Some(ticket) = s.shutdown_ticket.as_ref()
        && let Some(rt) = s.runtime.as_mut()
    {
        let status = rt.poll_shutdown(ticket);
        match status {
            ShutdownStatus::Ready | ShutdownStatus::Stopped => {
                if let Err(err) = rt.finish_shutdown() {
                    eprintln!("rune-cef-example finish_shutdown: {err:?}");
                    EXIT_CODE.store(1, Ordering::Release);
                } else if s.run_error.is_none() {
                    let d = rt.diagnostics();
                    let created = s.obs.created.load(Ordering::Acquire);
                    let closed = s.obs.closed.load(Ordering::Acquire);
                    if d.cef_shutdown_calls != 1
                        || d.native_calls_after_shutdown != 0
                        || created != closed
                    {
                        eprintln!(
                            "rune-cef-example shutdown audit mismatch: {d:?} created={created} closed={closed}"
                        );
                        EXIT_CODE.store(1, Ordering::Release);
                    } else {
                        println!(
                            "RUNE_EXAMPLE_STOP mode={:?} backend={:?} tabs={} created={} closed={} final_cpu=0 shutdown={} native_after={}",
                            d.mode,
                            d.observed_backend,
                            s.accounting.tabs_opened,
                            created,
                            closed,
                            d.cef_shutdown_calls,
                            d.native_calls_after_shutdown
                        );
                    }
                }
                s.shutdown_ticket = None;
                s.runtime = None;
                tx.close_window();
                return true;
            }
            ShutdownStatus::Draining { .. } | ShutdownStatus::Blocked { .. } => {
                if s.shutdown_deadline.is_some_and(|dl| Instant::now() >= dl) {
                    eprintln!("rune-cef-example shutdown timed out: {status:?}");
                    EXIT_CODE.store(1, Ordering::Release);
                    s.shutdown_ticket = None;
                    if let Some(rt_leaked) = s.runtime.take() {
                        std::mem::forget(rt_leaked);
                    }
                    tx.close_window();
                    return true;
                }
                tx.wake_after(Duration::from_millis(16));
                return changed;
            }
            other => {
                eprintln!("rune-cef-example shutdown failed: {other:?}");
                EXIT_CODE.store(1, Ordering::Release);
                s.shutdown_ticket = None;
                if let Some(rt_leaked) = s.runtime.take() {
                    std::mem::forget(rt_leaked);
                }
                tx.close_window();
                return true;
            }
        }
    }

    let first_fault = s
        .obs
        .first_fault
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(err) = first_fault
        && s.run_error.is_none()
    {
        s.run_error = Some(err);
        EXIT_CODE.store(1, Ordering::Release);
        eprintln!("{}", s.run_error.as_deref().unwrap_or_default());
        s.begin_runtime_shutdown(tx);
        return true;
    }

    if s.runtime.as_ref().is_some_and(Runtime::is_ready)
        && let Some(url) = s.pending_initial_url.take()
    {
        if let Err(err) = s.open_tab_internal(url, true, false) {
            s.run_error = Some(err.clone());
            EXIT_CODE.store(1, Ordering::Release);
            eprintln!("{err}");
            s.begin_runtime_shutdown(tx);
            return true;
        }
        s.status_note = "Ready".to_owned();
        changed = true;
    } else if s.pending_initial_url.is_some() && s.runtime.is_some() {
        tx.wake_after(Duration::from_millis(16));
    }

    s.drain_capabilities(tx);

    let tab_ids: Vec<u64> = s.tabs.keys().copied().collect();
    let mut incoming_rpcs = VecDeque::new();
    let mut shortcuts_batch = Vec::new();

    for tab_id in tab_ids {
        let Some(t_rt) = s.tabs.get_mut(&tab_id) else {
            continue;
        };
        if t_rt.view.handle().snapshot().state == SessionState::Closed {
            s.finalize_close_tab(tab_id, false);
            changed = true;
            continue;
        }
        let active_tx = if s.model.active_tab == Some(tab_id) {
            Some(&mut *tx)
        } else {
            None
        };
        let summary = t_rt.view.poll(active_tx);
        if summary.frame_updated || summary.ux_changed || summary.js_events > 0 {
            changed = true;
        }
        if !t_rt.first_paint {
            match s.config.host_mode {
                ExampleHostMode::Osr => {
                    if let Some(stats) = t_rt.view.surface_stats()
                        && stats.gpu_frames_pushed + stats.software_frames_pushed > 0
                    {
                        t_rt.first_paint = true;
                        let (pw, ph) = stats.view_size.unwrap_or((0, 0));
                        let scale = t_rt.view.viewport_scale();
                        println!(
                            "RUNE_EXAMPLE_PAINT tab={} browser={} gpu={} sw={} size={}x{} scale={:.2}",
                            tab_id,
                            t_rt.browser_id.local(),
                            stats.gpu_frames_pushed,
                            stats.software_frames_pushed,
                            pw,
                            ph,
                            scale
                        );
                        changed = true;
                    }
                }
                ExampleHostMode::NativeHwnd => {
                    let snap = t_rt.view.handle().snapshot();
                    let child_hwnd = s
                        .runtime
                        .as_ref()
                        .and_then(|rt| rt.native_browser_hwnd(t_rt.browser_id));
                    if snap.state == SessionState::Alive
                        && !snap.navigation.is_loading
                        && !snap.navigation.address.is_empty()
                        && let Some(hwnd) = child_hwnd
                    {
                        t_rt.first_paint = true;
                        println!(
                            "RUNE_EXAMPLE_NATIVE_READY tab={} browser={} child_hwnd=0x{:x}",
                            tab_id,
                            t_rt.browser_id.local(),
                            hwnd.get()
                        );
                        changed = true;
                    }
                }
            }
        }

        let nav = t_rt.view.handle().snapshot().navigation;
        let ux = t_rt.view.ux();
        if let Some(t_model) = s.model.tab_mut(tab_id) {
            t_model.apply_snapshot(&nav);
            if summary.draggable_regions_changed {
                t_model.draggable_region_count = ux.draggable_regions.len();
                t_model.draggable_regions = ux.draggable_regions.clone();
            }
            if let Some(item) = summary.console_messages.last() {
                if s.config.verify_tests {
                    println!(
                        "RUNE_EXAMPLE_CONSOLE tab={} {:?}:{} {}",
                        tab_id, item.severity, item.line, item.message
                    );
                }
                t_model.output_message = format!(
                    "Console ({:?}:{}): {}",
                    item.severity, item.line, item.message
                );
            }
        }

        if let Some(prompt) = summary.before_unload_prompt {
            let exists = s
                .model
                .pending_before_unload
                .iter()
                .any(|m| m.tab_id == tab_id && m.request == prompt.request);
            if !exists {
                if s.config.smoke.is_some() || s.config.verify_tests {
                    t_rt.view.resolve_before_unload(prompt.request, true);
                } else {
                    s.model.enqueue_before_unload(PendingBeforeUnloadModal {
                        tab_id,
                        browser_id: t_rt.browser_id,
                        request: prompt.request,
                        is_reload: prompt.is_reload,
                    });
                }
            }
        }

        if summary.close_cancelled {
            t_rt.closing_pending = false;
            s.model.window_close_pending = false;
            if let Some(t_model) = s.model.tab_mut(tab_id) {
                t_model.closing_pending = false;
            }
        }

        for id in summary.shortcuts_triggered {
            shortcuts_batch.push((tab_id, id));
        }

        for payload in summary.js_messages {
            incoming_rpcs.push_back((tab_id, payload.clone()));
            if let Some(t_model) = s.model.tab_mut(tab_id) {
                t_model.output_message = format_runtime_summary(&format!("JS msg: {payload}"));
            }
        }

        for (eval_id, outcome) in summary.eval_completed {
            let result_str = match &outcome {
                EvalOutcome::Value(v) => v.clone(),
                EvalOutcome::Err(e) => format!("Error: {e:?}"),
            };
            if let Some(t_model) = s.model.tab_mut(tab_id) {
                t_model.evaluate_js_result = result_str.clone();
            }
            if tab_id == 1 && result_str == "2" {
                s.smoke_eval_ok = true;
                println!(
                    "RUNE_EXAMPLE_EVAL id={} result={}",
                    eval_id.sequence, result_str
                );
            }
            if tab_id == 2 && result_str == "\"FILTER_VERIFIED\"" {
                s.smoke_rf_ok = true;
            }
            if tab_id == 3 && result_str == "\"BENCHMARK_OK\"" {
                s.smoke_bench_ok = true;
            }
            if tab_id == 3 && result_str == "\"POST_OK\"" {
                s.smoke_post_ok = true;
            }
            if let Some(driver) = s.verify_driver.as_mut() {
                driver.record_eval(tab_id, eval_id.sequence, outcome);
            }
        }
    }

    // Drain Find-in-Page updates.
    for (browser_id, status) in s.direct_finds.drain_updates() {
        if let Some(tab_id) = s.find_owner_tab(browser_id)
            && let Some(t_model) = s.model.tab_mut(tab_id)
        {
            let next_cmd = apply_find_status(&mut t_model.find, &status);
            changed = true;
            if let Some(cmd) = next_cmd {
                s.dispatch_find_command(tab_id, cmd);
            }
        }
    }

    // Drain View Source events & failures.
    let (src_events, src_failures) = s.direct_sources.drain_events();
    for ev in src_events {
        match ev {
            DirectSourceEvent::Open { request, control } => {
                if control.is_current()
                    && !control.status().cancelled
                    && control.presented().is_ok()
                {
                    if let Some(prev) = s.model.source_modal.take() {
                        let _ = prev.control.closed();
                    }
                    let text = request.source.as_str().to_owned();
                    let bytes = text.len();
                    s.model.source_modal = Some(SourceModalView {
                        operation: request.operation,
                        browser_id: request.operation.browser,
                        text,
                        bytes,
                        control,
                    });
                    changed = true;
                } else {
                    let _ = control.closed();
                }
            }
            DirectSourceEvent::Close { operation, control } => {
                if s.model
                    .source_modal
                    .as_ref()
                    .is_some_and(|m| m.operation == operation)
                    && let Some(prev) = s.model.source_modal.take()
                {
                    let _ = prev.control.closed();
                }
                let _ = control.closed();
                changed = true;
            }
        }
    }
    for (browser_id, status) in src_failures {
        if let Some(ref failure) = status.first_failure {
            let key = (status.operation.browser, status.operation.sequence);
            if !s.reported_source_ops.contains(&key) {
                s.reported_source_ops.push(key);
                let (title, message) = format_source_failure(status.operation, failure);
                if let Some(tid) = s.find_owner_tab(browser_id)
                    && let Some(t) = s.model.tab_mut(tid)
                {
                    t.output_message = message.clone();
                }
                s.model.notice_dialog = Some(NoticeDialog { title, message });
                changed = true;
            }
        }
    }

    // Dispatch host shortcuts caught inside the browser.
    if !s.model.has_blocking_modal() {
        for (tab_id, sc_id) in shortcuts_batch {
            changed = true;
            match sc_id.0 {
                1 => {
                    if s.open_find_bar_for_tab(tab_id) {
                        s.trigger_find_for_tab(tab_id, true, false);
                    }
                }
                2 => {
                    let is_open = s.model.tab(tab_id).is_some_and(|t| t.find.open);
                    if !is_open {
                        if s.open_find_bar_for_tab(tab_id) {
                            s.trigger_find_for_tab(tab_id, true, false);
                        }
                    } else {
                        s.trigger_find_for_tab(tab_id, true, true);
                    }
                }
                3 => {
                    let is_open = s.model.tab(tab_id).is_some_and(|t| t.find.open);
                    if !is_open {
                        if s.open_find_bar_for_tab(tab_id) {
                            s.trigger_find_for_tab(tab_id, true, false);
                        }
                    } else {
                        s.trigger_find_for_tab(tab_id, false, true);
                    }
                }
                4 => {
                    if let (Some(t_rt), Some(rt)) = (s.tabs.get(&tab_id), s.runtime.as_ref()) {
                        let _ = rt.view_source(t_rt.browser_id);
                    }
                }
                5 => {
                    let _ = s.open_tab_internal(DEFAULT_HOME_URL.into(), false, false);
                }
                6 => {
                    s.begin_close_tab(tab_id);
                }
                _ => {}
            }
        }
    }

    // Dispatch JS Object Repository RPC messages and timers/downloads.
    {
        let mut rpc_out = Vec::new();
        if !incoming_rpcs.is_empty() {
            s.rpc_host.handle_incoming_messages(
                &mut incoming_rpcs,
                s.runtime.as_ref(),
                &mut rpc_out,
            );
        }
        s.rpc_host.poll_timers_and_downloads(&mut rpc_out);
        for (target_tab, payload_json) in rpc_out {
            if let Some(t_rt) = s.tabs.get(&target_tab) {
                t_rt.view.post_js_message(payload_json);
            }
        }
        if s.rpc_host.has_pending_work() {
            tx.wake_after(Duration::from_millis(16));
        }
    }

    // Poll active PDF export ticket.
    if let Some((tab_id, dest, ticket)) = s.active_pdf.take() {
        match ticket.poll() {
            PdfExportStatus::Pending => {
                s.active_pdf = Some((tab_id, dest, ticket));
                tx.wake_after(Duration::from_millis(16));
            }
            PdfExportStatus::Completed(outcome) => {
                changed = true;
                if outcome.ok {
                    if let Some(t) = s.model.tab_mut(tab_id) {
                        t.output_message = format!("Saved PDF: {}", dest.display());
                    }
                } else {
                    s.model.notice_dialog = Some(NoticeDialog {
                        title: "Print Current tab to PDF".into(),
                        message: format!("Unable to save Pdf ({})", dest.display()),
                    });
                }
            }
            PdfExportStatus::Failed(err) => {
                changed = true;
                s.model.notice_dialog = Some(NoticeDialog {
                    title: "Print Current tab to PDF".into(),
                    message: format!("Unable to save Pdf ({}: {:?})", dest.display(), err),
                });
            }
        }
    }

    // Poll timed stress test reloads and resize-hack choreography.
    if let Some((tab_id, round, due)) = s.stress_test {
        if Instant::now() >= due {
            changed = true;
            let on_binding = s
                .model
                .tab(tab_id)
                .is_some_and(|t| t.address.starts_with(BINDING_TEST_URL));
            if on_binding && let Some(t_rt) = s.tabs.get(&tab_id) {
                t_rt.view.reload();
                if let Some(t_model) = s.model.tab_mut(tab_id) {
                    t_model.output_message =
                        format_runtime_summary(&format!("Binding stress reload #{round}/4"));
                }
                s.stress_test = if round < 4 {
                    Some((
                        tab_id,
                        round + 1,
                        Instant::now() + Duration::from_millis(2500),
                    ))
                } else {
                    None
                };
            } else {
                s.stress_test = None;
            }
        } else {
            tx.wake_after(Duration::from_millis(32));
        }
    }

    if let Some((step, due)) = s.resize_hack {
        if Instant::now() >= due {
            changed = true;
            let sizes = [(1180.0_f32, 740.0_f32), (1290.0, 810.0), (1240.0, 780.0)];
            let (w, h) = sizes[(step as usize) % sizes.len()];
            tx.resize_window((w, h));
            let active = s.model.active_tab;
            if let Some(next_id) = s
                .model
                .tabs
                .iter()
                .map(|t| t.id)
                .find(|id| Some(*id) != active)
            {
                s.model.switch_tab(next_id);
                s.sync_tab_visibility();
            }
            if let Some(t) = s.model.active_tab_mut() {
                t.output_message =
                    format_runtime_summary(&format!("Resize Hack Tests step {}/18", step + 1));
            }
            if step + 1 < 18 {
                s.resize_hack = Some((step + 1, Instant::now() + Duration::from_millis(90)));
                tx.wake_after(Duration::from_millis(32));
            } else {
                tx.resize_window((1240.0, 780.0));
                s.resize_hack = None;
            }
        } else {
            tx.wake_after(Duration::from_millis(32));
        }
    }

    s.sync_tab_visibility();

    // Poll in-app PNG screenshot future.
    if let Some((tab_id, mut fut)) = s.pending_shot.take() {
        match fut.try_take() {
            Some(Ok(bytes)) => {
                s.shot_seq += 1;
                let out_path = s.config.shot_out.clone().unwrap_or_else(|| {
                    s.config
                        .cache_root
                        .join("screenshots")
                        .join(format!("tab-{tab_id}-{}.png", s.shot_seq))
                });
                if let Some(parent) = out_path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&out_path, &bytes) {
                    Ok(()) => {
                        let name = out_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("shot.png");
                        let msg = format!("Saved PNG ({} B): {name}", bytes.len());
                        s.status_note = msg.clone();
                        if let Some(t) = s.model.tab_mut(tab_id) {
                            t.output_message = msg;
                            t.status_message.clear();
                        }
                        println!(
                            "RUNE_EXAMPLE_SHOT_SAVED={} bytes={}",
                            out_path.display(),
                            bytes.len()
                        );
                    }
                    Err(err) => {
                        s.status_note = format!("Screenshot save failed: {err}");
                    }
                }
                changed = true;
            }
            Some(Err(err)) => {
                s.status_note = format!("Screenshot failed: {err:?}");
                changed = true;
            }
            None => {
                s.pending_shot = Some((tab_id, fut));
                tx.wake_after(Duration::from_millis(16));
            }
        }
    }

    // Quit cleanly when user closes last tab.
    if (s.model.quit_requested || (s.model.window_close_pending && s.tabs.is_empty()))
        && s.config.smoke.is_none()
        && !s.config.verify_tests
    {
        s.begin_runtime_shutdown(tx);
        return true;
    }

    // Automated smoke runner.
    s.step_smoke(tx);
    if let Some(err) = s.run_error.clone()
        && s.config.smoke.is_some()
        && s.shutdown_ticket.is_none()
    {
        eprintln!("{err}");
        EXIT_CODE.store(1, Ordering::Release);
        s.begin_runtime_shutdown(tx);
        return true;
    }

    // Automated full verification runner (`--verify-tests true`).
    if !s.verify_finished && s.verify_driver.is_some() && s.shutdown_ticket.is_none() {
        tx.wake_after(Duration::from_millis(16));
        let mut driver = s.verify_driver.take().unwrap();
        let step_res = driver.step(s);
        let done = driver.is_done();
        s.verify_driver = Some(driver);
        match step_res {
            Ok(()) if done => {
                s.verify_finished = true;
                s.begin_runtime_shutdown(tx);
                return true;
            }
            Ok(()) => {}
            Err(err) => {
                eprintln!("{err}");
                s.run_error = Some(err);
                EXIT_CODE.store(1, Ordering::Release);
                s.verify_finished = true;
                s.begin_runtime_shutdown(tx);
                return true;
            }
        }
    }

    changed
}

fn on_key_capture(s: &mut ExampleAppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = tx.mods();
    let blocked = s.model.has_blocking_modal();

    if mods.ctrl && !mods.alt && !mods.logo && !blocked {
        let phys = tx.physical_key();
        let ch = match ev.key {
            Key::Command(c) => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        if phys == Some(PhysicalKeyCode::KeyT) || ch == Some('t') {
            s.apply_action(ExampleAction::NewTab(None), tx);
            return true;
        }
        if phys == Some(PhysicalKeyCode::KeyW) || ch == Some('w') {
            if let Some(id) = s.model.active_tab {
                s.apply_action(ExampleAction::CloseTab(id), tx);
            }
            return true;
        }
        if phys == Some(PhysicalKeyCode::KeyF) || ch == Some('f') {
            s.apply_action(ExampleAction::OpenFindBar, tx);
            return true;
        }
        if phys == Some(PhysicalKeyCode::KeyU) || ch == Some('u') {
            s.apply_action(ExampleAction::ViewSource, tx);
            return true;
        }
    }

    if !mods.ctrl
        && !mods.alt
        && !mods.logo
        && !blocked
        && (ev.key == Key::Function(3) || tx.physical_key() == Some(PhysicalKeyCode::F3))
    {
        s.apply_action(
            ExampleAction::FindDispatch {
                forward: !mods.shift,
                force_find_next: true,
            },
            tx,
        );
        return true;
    }

    if ev.key == Key::Escape {
        if s.model.notice_dialog.is_some() {
            s.apply_action(ExampleAction::DismissNoticeDialog, tx);
            return true;
        }
        if s.model.source_modal.is_some() {
            s.apply_action(ExampleAction::CloseSourceViewer, tx);
            return true;
        }
        if s.model.pending_js_dialog.is_some() {
            s.apply_action(ExampleAction::ResolveJsDialog { accept: false }, tx);
            return true;
        }
        if !s.model.pending_before_unload.is_empty() {
            s.apply_action(ExampleAction::ResolveBeforeUnload(false), tx);
            return true;
        }
        if !s.model.pending_permission.is_empty() {
            s.apply_action(ExampleAction::ResolvePermission { allow: false }, tx);
            return true;
        }
        if !s.model.pending_auth.is_empty() {
            s.apply_action(ExampleAction::ResolveAuth { submit: false }, tx);
            return true;
        }
        if !s.model.pending_cert.is_empty() {
            s.apply_action(ExampleAction::ResolveCertificate { accept: false }, tx);
            return true;
        }
        if s.model.active_tab().is_some_and(|t| t.find.open) {
            s.apply_action(ExampleAction::CloseFindBar, tx);
            return true;
        }
    }

    false
}

fn on_ime(s: &mut ExampleAppState, ime: &Ime, _tx: &mut Tx) -> bool {
    if s.model.has_blocking_modal() {
        return false;
    }
    if let Some(id) = s.model.active_tab
        && let Some(rt_tab) = s.tabs.get(&id)
        && let ExampleTabView::Osr(b) = &rt_tab.view
    {
        return b.handle_ime(ime);
    }
    false
}

fn on_visibility(s: &mut ExampleAppState, visible: bool, _tx: &mut Tx) {
    if !visible {
        for t in s.tabs.values() {
            t.view.set_visible(false);
        }
    } else {
        s.sync_tab_visibility();
    }
}

fn on_close_request(s: &mut ExampleAppState, tx: &mut Tx) -> CloseResponse {
    if s.runtime.is_none() {
        CloseResponse::Close
    } else {
        s.begin_window_close(tx);
        CloseResponse::Defer
    }
}

impl ExampleAppState {
    fn shutdown_sync(&mut self) {
        if self.runtime.is_none() {
            self.tabs.clear();
            return;
        }
        for t in self.tabs.values() {
            t.view.retire();
        }
        self.tabs.clear();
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
}

fn on_quit(s: &mut ExampleAppState, _tx: &mut Tx) {
    s.shutdown_sync();
}

fn view(s: &ExampleAppState, _cx: &mut Cx<ExampleAppState>) -> El {
    ui::render_app(s)
}

static INITIAL_CONFIG: Mutex<Option<ExampleConfig>> = Mutex::new(None);

fn init_state() -> ExampleAppState {
    let cfg = INITIAL_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .expect("ExampleConfig must be set before App::run");
    ExampleAppState::new(cfg)
}

pub fn run(config: ExampleConfig) -> i32 {
    EXIT_CODE.store(0, Ordering::Release);
    let title = match config.host_mode {
        ExampleHostMode::Osr => "cef-rs-component Example (Rune OSR)",
        ExampleHostMode::NativeHwnd => "cef-rs-component Example (Rune Native HWND)",
    };

    let osr_mode = config.host_mode == ExampleHostMode::Osr;
    *INITIAL_CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(config);
    let spec = AppSpec {
        setup: Some(on_setup),
        poll: Some(on_poll),
        ..AppSpec::new(title, (1240.0, 820.0), init_state, view)
    };
    let app = App::new(spec)
        .cpu_first(CpuFirst::Off)
        .on_key_capture(on_key_capture)
        .on_ime(on_ime)
        .on_visibility(on_visibility)
        .on_close_request(on_close_request)
        .on_quit(on_quit);

    let app_handle_win = app.handle();
    let app_handle_rel = app.handle();

    let app = app
        .on_window(move |win| {
            let _ = install_win32_dpi_drag_guard(win);
            if osr_mode {
                let _ = install_win32_ole_drag(win);
            }
            let hwnd = window_hwnd(win);
            let luid = adapter_luid();
            let scale = win.scale().map_or(1.0, |s| (s as f32).max(0.5));
            app_handle_win.update(move |s, tx| {
                s.on_window_ready(hwnd, luid, scale, tx);
            });
        })
        .on_window_released(move |win| {
            if osr_mode {
                uninstall_win32_ole_drag(win);
            }
            app_handle_rel.update(|s, _tx| {
                s.window_hwnd = None;
                for tab in s.tabs.values() {
                    if let ExampleTabView::Osr(b) = &tab.view {
                        b.set_owner_hwnd(None);
                    }
                }
            });
        });

    app.run();
    EXIT_CODE.load(Ordering::Acquire)
}
