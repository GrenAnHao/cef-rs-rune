//! State model, CLI parsing, Find/Source/Download/Dialog helpers, and URL
//! normalization for `rune-cef-example`.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cef_rs_rune::{
    ContextMenuMode, RuneUiDispatcher,
    contracts::{
        BrowserId, DraggableRegionRect, NavigationSnapshot, RenderPreference, ThreadMode,
        zoom_level_to_milli,
    },
    core::menu::ContextMenuRequestId,
    find::{
        FindFailure, FindOutcome, FindPhase, FindReceipt, FindRequest, FindResult, FindResultSink,
        FindStatus,
    },
    host_capabilities::{
        AuthCredentials, AuthDecision, AuthRequest, CertificateErrorRequest, ClientCertificateInfo,
        ClientCertificateRequest, DownloadId, DownloadProgress, DownloadRequest, DownloadState,
        FileDialogDecision, FileDialogKind, HostCapabilityError, HostRequestId, JsDialogKind,
        PermissionKind, PermissionRequest, RedactedSecret, SingleUseLedger,
        validate_download_destination,
    },
    ports::{EngineError, RequestId as BeforeUnloadRequestId, UiDispatcher as _},
    source_view::{
        SourceFailure, SourceOperationId, SourceOperationStatus, SourcePhase, SourceViewControl,
        SourceViewRequest, SourceViewSink,
    },
};
use rune::TextEdit;

use super::assets::format_runtime_summary;

pub const MAX_EXAMPLE_TABS: usize = 32;
pub const MAX_TEXT_BUFFER_BYTES: usize = 16 * 1024;
pub const MAX_FILE_DIALOG_PATHS: usize = 64;
const MAX_LEDGER_CAPACITY: usize = 128;
pub const MAX_FIND_QUERY_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExampleHostMode {
    #[default]
    Osr,
    NativeHwnd,
}

#[derive(Clone, Debug)]
pub struct ExampleConfig {
    pub bundle: PathBuf,
    pub helper: PathBuf,
    pub cache_root: PathBuf,
    pub mode: ThreadMode,
    pub backend: RenderPreference,
    pub host_mode: ExampleHostMode,
    pub context_menu_mode: ContextMenuMode,
    pub initial_url: Option<String>,
    pub smoke: Option<Duration>,
    pub verify_tests: bool,
    pub shot_out: Option<PathBuf>,
}

impl ExampleConfig {
    #[allow(dead_code)]
    pub fn parse_standalone_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Option<Self>, String> {
        let mut values = BTreeMap::new();
        let mut iter = args.into_iter().peekable();
        if iter.peek().is_some_and(|a| a == "--help") {
            iter.next();
            return if iter.next().is_none() {
                Ok(None)
            } else {
                Err("--help must be used alone".into())
            };
        }
        while let Some(arg) = iter.next() {
            let name = match arg.to_str() {
                Some(
                    n @ ("--bundle" | "--helper" | "--cache-root" | "--mode" | "--backend"
                    | "--host-mode" | "--context-menu" | "--url" | "--smoke-ms"
                    | "--verify-tests" | "--shot-out"),
                ) => n.to_owned(),
                _ => return Err(format!("unknown argument {arg:?}")),
            };
            let val = iter
                .next()
                .ok_or_else(|| format!("missing value for {name}"))?;
            if values.insert(name.clone(), val).is_some() {
                return Err(format!("duplicate option {name}"));
            }
        }

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let bundle = match values.remove("--bundle") {
            Some(v) => PathBuf::from(v),
            None => exe_dir.clone(),
        };
        if !bundle.is_absolute() {
            return Err("--bundle must be an explicit absolute path".into());
        }
        let helper = match values.remove("--helper") {
            Some(v) => PathBuf::from(v),
            None => bundle.join("cef-rs-helper.exe"),
        };
        if !helper.is_absolute() {
            return Err("--helper must be an explicit absolute path".into());
        }
        let cache_root = match values.remove("--cache-root") {
            Some(v) => PathBuf::from(v),
            None => default_cache_root(&bundle),
        };
        if !cache_root.is_absolute() {
            return Err("--cache-root must be an explicit absolute path".into());
        }

        let mode = match values.remove("--mode").as_ref().and_then(|v| v.to_str()) {
            None | Some("Threaded" | "threaded" | "multi") => ThreadMode::Threaded,
            Some("Integrated" | "integrated" | "external") => ThreadMode::Integrated,
            Some(_) => return Err("--mode must name Threaded or Integrated".into()),
        };
        let backend = match values.remove("--backend").as_ref().and_then(|v| v.to_str()) {
            None | Some("D3d11" | "d3d11" | "gpu") => RenderPreference::D3d11Required,
            Some("Software" | "software" | "cpu") => RenderPreference::SoftwareRequired,
            Some("Auto" | "auto") => RenderPreference::Auto,
            Some(_) => return Err("--backend must name D3d11, Software, or Auto".into()),
        };
        let host_mode = match values
            .remove("--host-mode")
            .as_ref()
            .and_then(|v| v.to_str())
        {
            None | Some("osr") => ExampleHostMode::Osr,
            Some("native-hwnd") => ExampleHostMode::NativeHwnd,
            Some(_) => return Err("--host-mode must be osr or native-hwnd".into()),
        };
        let context_menu_mode = match values
            .remove("--context-menu")
            .as_ref()
            .and_then(|v| v.to_str())
        {
            None | Some("cef" | "Cef" | "native" | "Native" | "false") => {
                ContextMenuMode::CefNative
            }
            Some("win32" | "Win32") => ContextMenuMode::Win32Native,
            Some("rune" | "Rune" | "true") => ContextMenuMode::RunePopup,
            Some(_) => {
                return Err("--context-menu must be cef, win32, rune, true, or false".into());
            }
        };
        let initial_url = values
            .remove("--url")
            .map(|v| {
                let raw = v
                    .into_string()
                    .map_err(|_| "--url must be valid UTF-8".to_owned())?;
                normalize_user_url(&raw).ok_or_else(|| "unsupported --url".to_owned())
            })
            .transpose()?;
        let smoke = values
            .remove("--smoke-ms")
            .map(|v| {
                v.to_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|ms| (100..=60000).contains(ms))
                    .map(Duration::from_millis)
                    .ok_or_else(|| "--smoke-ms must be an integer in 100..60000".to_owned())
            })
            .transpose()?;

        let verify_tests = match values
            .remove("--verify-tests")
            .as_ref()
            .and_then(|v| v.to_str())
        {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err("--verify-tests must be true or false".into()),
        };

        let shot_out = values
            .remove("--shot-out")
            .map(|v| {
                let raw = v
                    .into_string()
                    .map_err(|_| "--shot-out must be valid UTF-8".to_owned())?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err("--shot-out must not be empty".to_owned());
                }
                Ok(PathBuf::from(trimmed))
            })
            .transpose()?;

        Ok(Some(Self {
            bundle,
            helper,
            cache_root,
            mode,
            backend,
            host_mode,
            context_menu_mode,
            initial_url,
            smoke,
            verify_tests,
            shot_out,
        }))
    }
}

pub const STANDALONE_USAGE: &str = "rune-cef-example [--bundle <dir>] [--helper <exe>] [--cache-root <dir>] [--mode Threaded|Integrated] [--backend D3d11|Software|Auto] [--host-mode osr|native-hwnd] [--context-menu cef|win32|rune|true|false] [--url <url>] [--smoke-ms 100..60000] [--verify-tests true|false] [--shot-out <path>]";

fn default_cache_root(bundle: &Path) -> PathBuf {
    let cargo_root = PathBuf::from(r"E:\cargo-target\cef-rs-rune\tmp");
    if cargo_root.exists() {
        cargo_root.join("rune-cef-example-cache")
    } else {
        bundle
            .parent()
            .unwrap_or(bundle)
            .join("rune-cef-example-cache")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingFindFollowUp {
    StopClearSelection,
    Search {
        forward: bool,
        force_find_next: bool,
    },
}

#[derive(Clone, Debug)]
pub struct TabFindState {
    pub open: bool,
    pub open_flag: Arc<AtomicBool>,
    pub query_edit: TextEdit,
    pub match_case: bool,
    pub active_ordinal: i32,
    pub matches: i32,
    pub search_in_progress: bool,
    pub last_submitted_query: String,
    pub last_submitted_match_case: bool,
    pub latest_operation_seq: u64,
    pub last_error: Option<String>,
    pub quarantined: bool,
    pub pending_after_finish: Option<PendingFindFollowUp>,
}

impl Default for TabFindState {
    fn default() -> Self {
        Self {
            open: false,
            open_flag: Arc::new(AtomicBool::new(false)),
            query_edit: TextEdit::new(""),
            match_case: false,
            active_ordinal: 0,
            matches: 0,
            search_in_progress: false,
            last_submitted_query: String::new(),
            last_submitted_match_case: false,
            latest_operation_seq: 0,
            last_error: None,
            quarantined: false,
            pending_after_finish: None,
        }
    }
}

impl TabFindState {
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        self.open_flag.store(open, Ordering::Release);
    }

    pub fn on_document_navigated(&mut self) {
        self.last_submitted_query.clear();
        if !self.search_in_progress {
            self.active_ordinal = 0;
            self.matches = 0;
            if !self.quarantined {
                self.last_error = None;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindCommandKind {
    StopClearSelection,
    Start {
        query: String,
        forward: bool,
        match_case: bool,
        find_next: bool,
    },
}

pub fn plan_close_find_bar(state: &mut TabFindState) -> Option<FindCommandKind> {
    state.set_open(false);
    state.active_ordinal = 0;
    state.matches = 0;
    state.last_submitted_query.clear();
    if !state.quarantined {
        state.last_error = None;
    }
    if state.search_in_progress {
        state.pending_after_finish = Some(PendingFindFollowUp::StopClearSelection);
        None
    } else {
        state.pending_after_finish = None;
        Some(FindCommandKind::StopClearSelection)
    }
}

pub fn plan_find_command(
    state: &mut TabFindState,
    forward: bool,
    force_find_next: bool,
) -> Option<FindCommandKind> {
    if state.quarantined {
        state.last_error = Some("Quarantined".into());
        return None;
    }
    if state.query_edit.text.is_empty() {
        state.active_ordinal = 0;
        state.matches = 0;
        state.last_error = None;
        state.last_submitted_query.clear();
        if state.search_in_progress {
            state.pending_after_finish = Some(PendingFindFollowUp::StopClearSelection);
            return None;
        }
        state.pending_after_finish = None;
        return Some(FindCommandKind::StopClearSelection);
    }
    if state.query_edit.text.len() > MAX_FIND_QUERY_BYTES {
        state.last_error = Some(format!("Query too long (>{MAX_FIND_QUERY_BYTES} B)"));
        return None;
    }
    if state.search_in_progress {
        state.pending_after_finish = Some(PendingFindFollowUp::Search {
            forward,
            force_find_next,
        });
        if force_find_next {
            state.last_error = Some("Busy (strict serial)".into());
        } else if state.last_error.as_deref() == Some("Busy (strict serial)") {
            state.last_error = None;
        }
        return None;
    }
    let same_query = state.query_edit.text == state.last_submitted_query
        && state.match_case == state.last_submitted_match_case;
    if !force_find_next && same_query && state.last_error.is_none() {
        return None;
    }
    let find_next = force_find_next && same_query && state.matches > 1;
    state.search_in_progress = true;
    state.last_error = None;
    state.last_submitted_query = state.query_edit.text.clone();
    state.last_submitted_match_case = state.match_case;
    Some(FindCommandKind::Start {
        query: state.query_edit.text.clone(),
        forward,
        match_case: state.match_case,
        find_next,
    })
}

pub fn apply_find_status(state: &mut TabFindState, status: &FindStatus) -> Option<FindCommandKind> {
    if status.operation.sequence < state.latest_operation_seq {
        return None;
    }
    state.latest_operation_seq = status.operation.sequence;
    let suppress_stale_counts = !state.open
        || state.query_edit.text.is_empty()
        || matches!(
            state.pending_after_finish,
            Some(PendingFindFollowUp::StopClearSelection)
        );
    if !suppress_stale_counts && let Some(res) = &status.last_result {
        state.matches = res.matches.max(0);
        state.active_ordinal = res.active_ordinal.max(0);
    }
    if status.phase != FindPhase::Finished {
        return None;
    }
    state.search_in_progress = false;
    if matches!(status.first_failure, Some(FindFailure::Uncorrelated)) {
        state.quarantined = true;
        state.last_error = Some("Uncorrelated ID (quarantined)".into());
        state.pending_after_finish = None;
        return None;
    }
    if let Some(failure) = &status.first_failure {
        state.last_error = Some(format!("Find error: {failure:?}"));
    } else if suppress_stale_counts
        || (matches!(
            status.outcome,
            Some(FindOutcome::EmptySelection | FindOutcome::Cancelled)
        ) && status.last_result.is_none())
    {
        state.matches = 0;
        state.active_ordinal = 0;
    } else if status.outcome == Some(FindOutcome::Result) && state.matches == 0 {
        state.active_ordinal = 0;
    }
    if state.last_error.as_deref() == Some("Busy (strict serial)") {
        state.last_error = None;
    }
    match state.pending_after_finish.take() {
        Some(PendingFindFollowUp::StopClearSelection) => {
            state.matches = 0;
            state.active_ordinal = 0;
            state.last_submitted_query.clear();
            Some(FindCommandKind::StopClearSelection)
        }
        Some(PendingFindFollowUp::Search {
            forward,
            force_find_next,
        }) if state.open => plan_find_command(state, forward, force_find_next),
        _ if !state.open || state.query_edit.text.is_empty() => {
            state.matches = 0;
            state.active_ordinal = 0;
            state.last_submitted_query.clear();
            Some(FindCommandKind::StopClearSelection)
        }
        _ => None,
    }
}

pub fn handle_find_dispatch_error(state: &mut TabFindState, err: &EngineError) {
    state.search_in_progress = false;
    state.last_error = Some(match err {
        EngineError::Backpressure => "Busy (strict serial)".into(),
        EngineError::InvalidRequest => "Invalid query".into(),
        other => format!("{other:?}"),
    });
}

pub fn format_find_counter(state: &TabFindState) -> String {
    if state.quarantined {
        return "Quarantined".into();
    }
    if let Some(err) = &state.last_error {
        return err.clone();
    }
    if state.search_in_progress {
        return "Searching...".into();
    }
    format!("{} / {}", state.active_ordinal.max(0), state.matches.max(0))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadInfoView {
    pub last_action: String,
    pub browser_id: Option<BrowserId>,
    pub download_id: Option<DownloadId>,
    pub id: Option<u64>,
    pub url: String,
    pub original_url: String,
    pub suggested_file_name: String,
    pub mime_type: String,
    pub full_path: String,
    pub is_in_progress: bool,
    pub is_complete: bool,
    pub is_cancelled: bool,
    pub cancelled_reason: Option<String>,
    pub current_speed: i64,
    pub percent_complete: Option<i32>,
    pub total_bytes: Option<u64>,
    pub received_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct PendingJsDialog {
    pub id: HostRequestId,
    pub kind: JsDialogKind,
    pub origin_url: String,
    pub message: String,
    pub prompt_edit: TextEdit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPermissionModal {
    pub tab_id: u64,
    pub browser_id: BrowserId,
    pub request: PermissionRequest,
}

#[derive(Clone)]
pub struct PendingAuthModal {
    pub tab_id: u64,
    pub browser_id: BrowserId,
    pub request: AuthRequest,
    pub username_edit: TextEdit,
    pub password_edit: TextEdit,
}

impl fmt::Debug for PendingAuthModal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingAuthModal")
            .field("tab_id", &self.tab_id)
            .field("browser_id", &self.browser_id)
            .field("request", &self.request)
            .field("username_edit", &"<redacted>")
            .field("password_edit", &"<redacted>")
            .finish()
    }
}

impl PendingAuthModal {
    pub fn wipe_inputs(&mut self) {
        self.username_edit.replace_text("");
        self.password_edit.replace_text("");
    }
}

pub fn build_auth_decision_and_wipe(modal: &mut PendingAuthModal, submit: bool) -> AuthDecision {
    if !submit {
        modal.wipe_inputs();
        return AuthDecision::Cancel;
    }
    let creds = AuthCredentials {
        username: RedactedSecret::new(modal.username_edit.text.clone()),
        password: RedactedSecret::new(modal.password_edit.text.clone()),
    };
    modal.wipe_inputs();
    AuthDecision::Continue(creds)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingCertKind {
    ServerError(CertificateErrorRequest),
    ClientSelect(ClientCertificateRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCertModal {
    pub tab_id: u64,
    pub browser_id: BrowserId,
    pub kind: PendingCertKind,
}

impl PendingCertModal {
    pub fn request_id(&self) -> HostRequestId {
        match &self.kind {
            PendingCertKind::ServerError(r) => r.id,
            PendingCertKind::ClientSelect(r) => r.id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingBeforeUnloadModal {
    pub tab_id: u64,
    pub browser_id: BrowserId,
    pub request: BeforeUnloadRequestId,
    pub is_reload: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeDialog {
    pub title: String,
    pub message: String,
}

pub struct SourceModalView {
    pub operation: SourceOperationId,
    pub browser_id: BrowserId,
    pub text: String,
    pub bytes: usize,
    pub control: Arc<dyn SourceViewControl>,
}

#[derive(Clone, Debug)]
pub struct ExampleTabModel {
    pub id: u64,
    pub title: String,
    pub address: String,
    pub address_edit: TextEdit,
    pub status_message: String,
    pub output_message: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub loading_progress_per_mille: u16,
    pub zoom_level_milli: i32,
    pub audio_muted: bool,
    pub devtools_open: bool,
    pub show_sidebar: bool,
    pub show_download_info: bool,
    pub watermark_opacity: f32,
    pub render_angle_deg: f32,
    pub execute_js_edit: TextEdit,
    pub evaluate_js_edit: TextEdit,
    pub evaluate_js_result: String,
    pub draggable_region_count: usize,
    pub draggable_regions: Vec<DraggableRegionRect>,
    pub download: DownloadInfoView,
    pub find: TabFindState,
    pub closing_pending: bool,
}

impl ExampleTabModel {
    pub fn new(id: u64, initial_url: String, show_sidebar: bool) -> Self {
        Self {
            id,
            title: "Loading...".into(),
            address_edit: TextEdit::new(&initial_url),
            address: initial_url,
            status_message: String::new(),
            output_message: format_runtime_summary(""),
            is_loading: true,
            can_go_back: false,
            can_go_forward: false,
            loading_progress_per_mille: 0,
            zoom_level_milli: 0,
            audio_muted: false,
            devtools_open: false,
            show_sidebar,
            show_download_info: false,
            watermark_opacity: 0.95,
            render_angle_deg: 0.0,
            execute_js_edit: TextEdit::new("document.body.style.backgroundColor = 'red';"),
            evaluate_js_edit: TextEdit::new("1 + 1"),
            evaluate_js_result: String::new(),
            draggable_region_count: 0,
            draggable_regions: Vec::new(),
            download: DownloadInfoView {
                last_action: "None".into(),
                ..DownloadInfoView::default()
            },
            find: TabFindState::default(),
            closing_pending: false,
        }
    }

    pub fn apply_snapshot(&mut self, nav: &NavigationSnapshot) {
        if !nav.title.is_empty() {
            self.title = nav.title.clone();
        }
        if !nav.address.is_empty() && nav.address != self.address {
            let doc_changed = self.address.split('#').next() != nav.address.split('#').next();
            self.address = nav.address.clone();
            self.address_edit.replace_text(&nav.address);
            if doc_changed {
                self.find.on_document_navigated();
            }
        }
        self.is_loading = nav.is_loading;
        self.can_go_back = nav.can_go_back;
        self.can_go_forward = nav.can_go_forward;
        self.loading_progress_per_mille = nav.loading_progress_per_mille.min(1000);
        self.audio_muted = nav.audio_muted;
        if nav.zoom_level_milli != self.zoom_level_milli {
            self.zoom_level_milli = nav.zoom_level_milli;
        }
        if !nav.status_message.is_empty() {
            self.status_message = nav.status_message.clone();
        }
    }

    #[allow(dead_code)]
    pub fn sync_zoom_from_view(&mut self, level: f64) {
        if let Ok(milli) = zoom_level_to_milli(level) {
            self.zoom_level_milli = milli;
        }
    }

    pub fn apply_download_request(&mut self, browser_id: BrowserId, req: &DownloadRequest) {
        self.download.last_action = "OnBeforeDownload".into();
        self.download.browser_id = Some(browser_id);
        self.download.download_id = Some(req.id);
        self.download.id = Some(req.id.sequence);
        self.download.url = req.url.clone();
        self.download.original_url = req.original_url.clone();
        self.download.suggested_file_name = req.suggested_name.clone();
        self.download.mime_type = req.mime_type.clone();
        self.download.total_bytes = req.total_bytes;
        self.download.received_bytes = 0;
        self.download.current_speed = 0;
        self.download.percent_complete = None;
        self.download.is_in_progress = true;
        self.download.is_complete = false;
        self.download.is_cancelled = false;
        self.download.cancelled_reason = None;
    }

    pub fn apply_download_progress(&mut self, p: &DownloadProgress) {
        self.download.last_action = "OnDownloadUpdated".into();
        self.download.browser_id = Some(p.id.browser);
        self.download.download_id = Some(p.id);
        self.download.id = Some(p.id.sequence);
        self.download.received_bytes = p.received_bytes;
        self.download.total_bytes = p.total_bytes;
        self.download.current_speed = p.current_speed;
        self.download.percent_complete = (p.percent_complete >= 0).then_some(p.percent_complete);
        self.download.is_in_progress = p.state == DownloadState::InProgress;
        self.download.is_complete = p.state == DownloadState::Complete;
        self.download.is_cancelled = matches!(
            p.state,
            DownloadState::Canceled | DownloadState::Interrupted
        );
        if self.download.is_cancelled {
            self.download
                .cancelled_reason
                .get_or_insert_with(|| format!("{:?}", p.state));
        } else if self.download.is_in_progress || self.download.is_complete {
            self.download.cancelled_reason = None;
        }
        if let Some(full) = &p.full_path {
            self.download.full_path = full.to_string_lossy().into_owned();
        }
    }

    pub fn mark_download_cancelled(&mut self, reason: impl Into<String>) {
        self.download.is_in_progress = false;
        self.download.is_cancelled = true;
        self.download.cancelled_reason = Some(reason.into());
        self.download.last_action = "Cancelled".into();
    }
}

#[derive(Default)]
pub struct ExampleAppModel {
    pub tabs: Vec<ExampleTabModel>,
    pub active_tab: Option<u64>,
    pub ask_save_as: bool,
    pub active_native_file_dialog: Option<HostRequestId>,
    pub active_save_as_download: Option<DownloadId>,
    pub pending_js_dialog: Option<PendingJsDialog>,
    pub pending_permission: VecDeque<PendingPermissionModal>,
    pub pending_auth: VecDeque<PendingAuthModal>,
    pub pending_cert: VecDeque<PendingCertModal>,
    pub pending_before_unload: VecDeque<PendingBeforeUnloadModal>,
    pub notice_dialog: Option<NoticeDialog>,
    pub source_modal: Option<SourceModalView>,
    pub window_close_pending: bool,
    pub quit_requested: bool,
    pub active_find_open: Arc<AtomicBool>,
}

impl ExampleAppModel {
    pub fn add_tab(&mut self, id: u64, url: String, show_sidebar: bool) -> bool {
        if self.tabs.len() >= MAX_EXAMPLE_TABS || self.tabs.iter().any(|t| t.id == id) {
            return false;
        }
        self.tabs.push(ExampleTabModel::new(id, url, show_sidebar));
        self.active_tab = Some(id);
        self.sync_active_find_flag();
        true
    }

    pub fn switch_tab(&mut self, id: u64) -> bool {
        if self.tabs.iter().any(|t| t.id == id) {
            self.active_tab = Some(id);
            self.sync_active_find_flag();
            true
        } else {
            false
        }
    }

    pub fn close_tab(&mut self, id: u64) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let browser_id = self.tabs[idx].download.browser_id;
        self.tabs.remove(idx);
        self.clear_modals_for_tab(id, browser_id);
        if self.tabs.is_empty() {
            self.active_tab = None;
            self.window_close_pending = false;
            self.quit_requested = true;
            self.sync_active_find_flag();
            return true;
        }
        if self.active_tab == Some(id) {
            let next_idx = idx.min(self.tabs.len() - 1);
            self.active_tab = Some(self.tabs[next_idx].id);
        }
        self.sync_active_find_flag();
        true
    }

    pub fn sync_active_find_flag(&self) {
        let open = self.active_tab().is_some_and(|t| t.find.open);
        self.active_find_open.store(open, Ordering::Release);
    }

    pub fn has_blocking_modal(&self) -> bool {
        self.pending_js_dialog.is_some()
            || self.notice_dialog.is_some()
            || self.source_modal.is_some()
            || self.active_native_file_dialog.is_some()
            || self.active_save_as_download.is_some()
            || !self.pending_permission.is_empty()
            || !self.pending_auth.is_empty()
            || !self.pending_cert.is_empty()
            || !self.pending_before_unload.is_empty()
    }

    pub fn enqueue_permission(&mut self, modal: PendingPermissionModal) {
        if !self
            .pending_permission
            .iter()
            .any(|m| m.request.id == modal.request.id)
        {
            self.pending_permission.push_back(modal);
        }
    }

    pub fn cancel_permission(&mut self, id: HostRequestId) -> bool {
        let before = self.pending_permission.len();
        self.pending_permission.retain(|m| m.request.id != id);
        self.pending_permission.len() != before
    }

    pub fn pop_front_permission(&mut self) -> Option<PendingPermissionModal> {
        self.pending_permission.pop_front()
    }

    pub fn enqueue_auth(&mut self, modal: PendingAuthModal) {
        if !self
            .pending_auth
            .iter()
            .any(|m| m.request.id == modal.request.id)
        {
            self.pending_auth.push_back(modal);
        }
    }

    pub fn cancel_auth(&mut self, id: HostRequestId) -> bool {
        let mut removed = false;
        let mut kept = VecDeque::with_capacity(self.pending_auth.len());
        while let Some(mut modal) = self.pending_auth.pop_front() {
            if modal.request.id == id {
                modal.wipe_inputs();
                removed = true;
            } else {
                kept.push_back(modal);
            }
        }
        self.pending_auth = kept;
        removed
    }

    pub fn pop_front_auth(&mut self) -> Option<PendingAuthModal> {
        self.pending_auth.pop_front()
    }

    pub fn enqueue_cert(&mut self, modal: PendingCertModal) {
        let id = modal.request_id();
        if !self.pending_cert.iter().any(|m| m.request_id() == id) {
            self.pending_cert.push_back(modal);
        }
    }

    pub fn cancel_cert(&mut self, id: HostRequestId) -> bool {
        let before = self.pending_cert.len();
        self.pending_cert.retain(|m| m.request_id() != id);
        self.pending_cert.len() != before
    }

    pub fn pop_front_cert(&mut self) -> Option<PendingCertModal> {
        self.pending_cert.pop_front()
    }

    pub fn enqueue_before_unload(&mut self, modal: PendingBeforeUnloadModal) {
        if !self
            .pending_before_unload
            .iter()
            .any(|m| m.browser_id == modal.browser_id && m.request == modal.request)
        {
            self.pending_before_unload.push_back(modal);
        }
    }

    pub fn pop_front_before_unload(&mut self) -> Option<PendingBeforeUnloadModal> {
        self.pending_before_unload.pop_front()
    }

    pub fn clear_active_file_dialog_if(&mut self, id: HostRequestId) -> bool {
        if self.active_native_file_dialog == Some(id) {
            self.active_native_file_dialog = None;
            true
        } else {
            false
        }
    }

    pub fn clear_modals_for_tab(&mut self, tab_id: u64, browser_id: Option<BrowserId>) {
        let matches_target =
            |tid: u64, bid: BrowserId| tid == tab_id || browser_id.is_some_and(|b| b == bid);
        self.pending_permission
            .retain(|m| !matches_target(m.tab_id, m.browser_id));
        let mut kept_auth = VecDeque::with_capacity(self.pending_auth.len());
        while let Some(mut m) = self.pending_auth.pop_front() {
            if matches_target(m.tab_id, m.browser_id) {
                m.wipe_inputs();
            } else {
                kept_auth.push_back(m);
            }
        }
        self.pending_auth = kept_auth;
        self.pending_cert
            .retain(|m| !matches_target(m.tab_id, m.browser_id));
        self.pending_before_unload
            .retain(|m| !matches_target(m.tab_id, m.browser_id));
        if let Some(bid) = browser_id {
            if self
                .active_native_file_dialog
                .is_some_and(|id| id.browser == bid)
            {
                self.active_native_file_dialog = None;
            }
            if self
                .active_save_as_download
                .is_some_and(|id| id.browser == bid)
            {
                self.active_save_as_download = None;
            }
            if self
                .pending_js_dialog
                .as_ref()
                .is_some_and(|d| d.id.browser == bid)
            {
                self.pending_js_dialog = None;
            }
            if self
                .source_modal
                .as_ref()
                .is_some_and(|s| s.browser_id == bid)
                && let Some(modal) = self.source_modal.take()
            {
                let _ = modal.control.closed();
            }
        }
    }

    pub fn active_tab(&self) -> Option<&ExampleTabModel> {
        let id = self.active_tab?;
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab(&self, id: u64) -> Option<&ExampleTabModel> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut ExampleTabModel> {
        let id = self.active_tab?;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u64) -> Option<&mut ExampleTabModel> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
}

pub fn normalize_user_url(input: &str) -> Option<String> {
    if input.bytes().any(|b| b == 0 || b.is_ascii_control()) || input.len() > MAX_TEXT_BUFFER_BYTES
    {
        return None;
    }
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "about:blank" {
        return Some("about:blank".into());
    }
    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("custom://")
        || trimmed.starts_with("test://")
        || trimmed.starts_with("chrome://")
    {
        return Some(trimmed.to_owned());
    }
    if !trimmed.contains("://") && !trimmed.contains(char::is_whitespace) {
        let authority = trimmed.split('/').next().unwrap_or("");
        if let Some((host, port)) = authority.split_once(':')
            && (host.is_empty() || port.is_empty() || port.parse::<u16>().is_err())
        {
            return None;
        }
        return Some(format!("https://{trimmed}"));
    }
    None
}

#[allow(dead_code)]
pub fn is_point_draggable(regions: &[DraggableRegionRect], x_dip: i32, y_dip: i32) -> bool {
    let contains = |r: &DraggableRegionRect| -> bool {
        r.width > 0
            && r.height > 0
            && x_dip >= r.x
            && x_dip < r.x.saturating_add(r.width)
            && y_dip >= r.y
            && y_dip < r.y.saturating_add(r.height)
    };
    let in_drag = regions.iter().any(|r| r.draggable && contains(r));
    let in_no_drag = regions.iter().any(|r| !r.draggable && contains(r));
    in_drag && !in_no_drag
}

pub struct FileDialogTracker {
    ledger: SingleUseLedger<HostRequestId>,
    active_order: Vec<HostRequestId>,
    cancelled: BTreeSet<HostRequestId>,
}

impl Default for FileDialogTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl FileDialogTracker {
    pub fn new() -> Self {
        Self {
            ledger: SingleUseLedger::new(MAX_LEDGER_CAPACITY),
            active_order: Vec::new(),
            cancelled: BTreeSet::new(),
        }
    }

    pub fn record_request(&mut self, id: HostRequestId) -> bool {
        if self.cancelled.remove(&id) {
            return false;
        }
        if self.ledger.insert(id).is_ok() {
            self.active_order.push(id);
            true
        } else {
            false
        }
    }

    pub fn cancel_request(&mut self, id: HostRequestId) -> bool {
        if self.ledger.take(&id).is_ok() {
            self.active_order.retain(|x| *x != id);
            true
        } else {
            self.cancelled.insert(id);
            false
        }
    }

    pub fn take_for_resolution(&mut self, id: HostRequestId) -> bool {
        if self.ledger.take(&id).is_ok() {
            self.active_order.retain(|x| *x != id);
            true
        } else {
            false
        }
    }

    pub fn clear_for_browser(&mut self, browser: BrowserId) -> Vec<HostRequestId> {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.active_order.len());
        for id in self.active_order.drain(..) {
            if id.browser == browser {
                let _ = self.ledger.take(&id);
                removed.push(id);
            } else {
                kept.push(id);
            }
        }
        self.active_order = kept;
        self.cancelled.retain(|id| id.browser != browser);
        removed
    }

    #[allow(dead_code)]
    pub fn active_count(&self) -> usize {
        self.ledger.len()
    }
}

pub fn split_save_default_path(raw: &str, fallback_dir: &Path) -> (PathBuf, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return (fallback_dir.to_path_buf(), None);
    }
    let path = Path::new(trimmed);
    let suggested = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(':') && *s != "." && *s != "..")
        .map(ToOwned::to_owned);
    let dir = path
        .parent()
        .filter(|p| p.is_absolute() && p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| fallback_dir.to_path_buf());
    (dir, suggested)
}

pub fn cap_selected_paths(paths: Vec<PathBuf>, kind: FileDialogKind) -> FileDialogDecision {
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

pub fn format_permission_flags(kind: PermissionKind, mask: u32) -> String {
    if mask == 0 {
        return match kind {
            PermissionKind::MediaAccess => "Unspecified media access".into(),
            PermissionKind::PermissionPrompt => "Unspecified site permission".into(),
        };
    }
    let mut parts: Vec<&'static str> = Vec::new();
    match kind {
        PermissionKind::MediaAccess => {
            if mask & (1 << 0) != 0 {
                parts.push("Audio Capture (Microphone)");
            }
            if mask & (1 << 1) != 0 {
                parts.push("Video Capture (Camera)");
            }
            if mask & (1 << 2) != 0 {
                parts.push("Desktop Audio Capture");
            }
            if mask & (1 << 3) != 0 {
                parts.push("Desktop Video Capture");
            }
        }
        PermissionKind::PermissionPrompt => {
            if mask & (1 << 0) != 0 {
                parts.push("Accessibility");
            }
            if mask & (1 << 6) != 0 {
                parts.push("Camera");
            }
            if mask & (1 << 7) != 0 {
                parts.push("Microphone");
            }
            if mask & (1 << 8) != 0 {
                parts.push("Clipboard Read/Write");
            }
            if mask & (1 << 10) != 0 {
                parts.push("Geolocation");
            }
            if mask & (1 << 14) != 0 {
                parts.push("Notifications");
            }
        }
    }
    if parts.is_empty() {
        format!("Permission mask 0x{mask:08x}")
    } else {
        format!("{} (0x{mask:08x})", parts.join(", "))
    }
}

pub fn client_cert_row_label(info: &ClientCertificateInfo) -> String {
    format!(
        "[{}] {} — Issuer: {}",
        info.index, info.subject, info.issuer
    )
}

pub fn before_unload_copy(is_reload: bool) -> (&'static str, &'static str) {
    if is_reload {
        (
            "Confirm Page Reload",
            "This page asks whether you want to reload. Unsaved changes may be lost.",
        )
    } else {
        (
            "Confirm Leave Tab",
            "This page asks whether you want to leave. Unsaved changes may be lost.",
        )
    }
}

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

pub fn resolve_download_destination(
    base_dir: &Path,
    seq: u64,
    suggested_name: &str,
    user_chosen_path: Option<PathBuf>,
    forbidden_roots: &[PathBuf],
) -> Result<PathBuf, HostCapabilityError> {
    let candidate = match user_chosen_path {
        Some(chosen) => chosen,
        None => {
            let clean = sanitize_download_filename(suggested_name);
            base_dir.join(format!("{seq}-{clean}"))
        }
    };
    validate_download_destination(&candidate, forbidden_roots)
}

pub fn cancel_active_download_on_close(
    dl: &mut DownloadInfoView,
    browser_id: BrowserId,
) -> Option<DownloadId> {
    if dl.browser_id != Some(browser_id) || dl.is_complete || dl.is_cancelled {
        return None;
    }
    let id = dl.download_id?;
    dl.is_in_progress = false;
    dl.is_cancelled = true;
    dl.cancelled_reason = Some("Tab closed".into());
    dl.last_action = "Cancelled".into();
    Some(id)
}

pub fn format_source_failure(op: SourceOperationId, failure: &SourceFailure) -> (String, String) {
    match failure {
        SourceFailure::Budget => (
            "Page source too large".into(),
            format!(
                "Page source for browser {:?} exceeded the configured byte budget.",
                op.browser
            ),
        ),
        other => (
            "View Source failed".into(),
            format!("Unable to load page source ({other:?})."),
        ),
    }
}

struct DirectFindSlot {
    receipt: Option<Arc<dyn FindReceipt>>,
    latest: Option<FindStatus>,
    dirty: bool,
}

#[derive(Default)]
struct DirectFindState {
    slots: BTreeMap<BrowserId, DirectFindSlot>,
}

pub struct DirectFindBook {
    state: Arc<Mutex<DirectFindState>>,
    wake: Arc<RuneUiDispatcher>,
}

struct DirectFindSink {
    browser: BrowserId,
    state: Weak<Mutex<DirectFindState>>,
    wake: Arc<RuneUiDispatcher>,
}

impl FindResultSink for DirectFindSink {
    fn started(
        &self,
        request: FindRequest,
        receipt: Arc<dyn FindReceipt>,
    ) -> Result<(), EngineError> {
        let snapshot = receipt.status();
        let Some(state) = self.state.upgrade() else {
            return Err(EngineError::Closed);
        };
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.slots.insert(
                request.operation.browser,
                DirectFindSlot {
                    receipt: Some(receipt),
                    latest: Some(snapshot),
                    dirty: true,
                },
            );
        }
        let _ = self.wake.wake();
        Ok(())
    }

    fn update(&self, result: FindResult) -> Result<(), EngineError> {
        let Some(state) = self.state.upgrade() else {
            return Err(EngineError::Closed);
        };
        let receipt = {
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .slots
                .get(&result.operation.browser)
                .and_then(|s| s.receipt.clone())
        };
        let snapshot = receipt.as_ref().map(|r| r.status());
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = guard.slots.get_mut(&self.browser)
                && let Some(s) = snapshot
            {
                slot.latest = Some(s);
                slot.dirty = true;
            }
        }
        let _ = self.wake.wake();
        Ok(())
    }

    fn finished(&self, status: FindStatus) -> Result<(), EngineError> {
        let Some(state) = self.state.upgrade() else {
            return Ok(());
        };
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            let slot = guard.slots.entry(self.browser).or_insert(DirectFindSlot {
                receipt: None,
                latest: None,
                dirty: false,
            });
            slot.latest = Some(status);
            slot.dirty = true;
        }
        let _ = self.wake.wake();
        Ok(())
    }
}

impl DirectFindBook {
    pub fn new(wake: Arc<RuneUiDispatcher>) -> Self {
        Self {
            state: Arc::new(Mutex::new(DirectFindState::default())),
            wake,
        }
    }

    pub fn sink_for(&self, browser: BrowserId) -> Arc<dyn FindResultSink> {
        Arc::new(DirectFindSink {
            browser,
            state: Arc::downgrade(&self.state),
            wake: Arc::clone(&self.wake),
        })
    }

    pub fn drain_updates(&self) -> Vec<(BrowserId, FindStatus)> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut updates = Vec::new();
        for (&browser, slot) in &mut guard.slots {
            if slot.dirty
                && let Some(status) = slot.latest.clone()
            {
                slot.dirty = false;
                updates.push((browser, status));
            }
        }
        updates
    }

    pub fn unregister(&self, browser: BrowserId) {
        let old = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots
            .remove(&browser);
        drop(old);
    }
}

pub enum DirectSourceEvent {
    Open {
        request: SourceViewRequest,
        control: Arc<dyn SourceViewControl>,
    },
    Close {
        operation: SourceOperationId,
        control: Arc<dyn SourceViewControl>,
    },
}

struct DirectSourceState {
    max_source_bytes: usize,
    active_ops: BTreeMap<SourceOperationId, Arc<dyn SourceViewControl>>,
    events: VecDeque<DirectSourceEvent>,
}

pub struct DirectSourceBook {
    state: Arc<Mutex<DirectSourceState>>,
    wake: Arc<RuneUiDispatcher>,
}

struct DirectSourceSink {
    browser: BrowserId,
    state: Weak<Mutex<DirectSourceState>>,
    wake: Arc<RuneUiDispatcher>,
}

impl SourceViewSink for DirectSourceSink {
    fn started(
        &self,
        id: SourceOperationId,
        _menu: ContextMenuRequestId,
        control: Arc<dyn SourceViewControl>,
    ) -> Result<(), EngineError> {
        if id.browser != self.browser {
            return Err(EngineError::InvalidRequest);
        }
        let Some(state) = self.state.upgrade() else {
            return Err(EngineError::Closed);
        };
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.active_ops.insert(id, control);
        }
        let _ = self.wake.wake();
        Ok(())
    }

    fn publish(
        &self,
        request: SourceViewRequest,
        control: Arc<dyn SourceViewControl>,
    ) -> Result<(), EngineError> {
        let Some(state) = self.state.upgrade() else {
            return Err(EngineError::Closed);
        };
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if request.source.as_str().len() > guard.max_source_bytes {
                return Err(EngineError::InvalidRequest);
            }
            guard
                .events
                .push_back(DirectSourceEvent::Open { request, control });
        }
        let _ = self.wake.wake();
        Ok(())
    }

    fn close(
        &self,
        id: SourceOperationId,
        control: Arc<dyn SourceViewControl>,
    ) -> Result<(), EngineError> {
        let Some(state) = self.state.upgrade() else {
            return Ok(());
        };
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.events.push_back(DirectSourceEvent::Close {
                operation: id,
                control,
            });
        }
        let _ = self.wake.wake();
        Ok(())
    }
}

impl DirectSourceBook {
    pub fn new(wake: Arc<RuneUiDispatcher>, max_source_bytes: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(DirectSourceState {
                max_source_bytes,
                active_ops: BTreeMap::new(),
                events: VecDeque::new(),
            })),
            wake,
        }
    }

    pub fn viewer_for(&self, browser: BrowserId) -> Arc<dyn SourceViewSink> {
        Arc::new(DirectSourceSink {
            browser,
            state: Arc::downgrade(&self.state),
            wake: Arc::clone(&self.wake),
        })
    }

    pub fn drain_events(
        &self,
    ) -> (
        Vec<DirectSourceEvent>,
        Vec<(BrowserId, SourceOperationStatus)>,
    ) {
        let (events, tracked) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let events: Vec<_> = guard.events.drain(..).collect();
            let tracked: Vec<_> = guard
                .active_ops
                .iter()
                .map(|(&id, c)| (id, c.clone()))
                .collect();
            (events, tracked)
        };
        let mut failures = Vec::new();
        let mut finished_ids = Vec::new();
        for (id, control) in tracked {
            let status = control.status();
            if status.phase == SourcePhase::Finished {
                finished_ids.push(id);
                if status.first_failure.is_some() {
                    failures.push((id.browser, status));
                }
            }
        }
        if !finished_ids.is_empty() {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for id in finished_ids {
                guard.active_ops.remove(&id);
            }
        }
        (events, failures)
    }

    pub fn unregister_browser(&self, browser: BrowserId) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.active_ops.retain(|id, _| id.browser != browser);
        guard.events.retain(|ev| match ev {
            DirectSourceEvent::Open { request, .. } => request.operation.browser != browser,
            DirectSourceEvent::Close { operation, .. } => operation.browser != browser,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::assets::DEFAULT_HOME_URL;
    use super::*;
    use cef_rs_rune::contracts::RuntimeGeneration;

    fn test_browser(local: u64) -> BrowserId {
        BrowserId::new(RuntimeGeneration::new(1), local)
    }

    #[test]
    fn url_normalization_handles_cef_rs_component_and_web_urls() {
        assert_eq!(
            normalize_user_url("  https://cef-rs-component.example/home.html "),
            Some("https://cef-rs-component.example/home.html".into())
        );
        assert_eq!(
            normalize_user_url("custom://cef-rs-component/SchemeTest.html"),
            Some("custom://cef-rs-component/SchemeTest.html".into())
        );
        assert_eq!(
            normalize_user_url("cef-rs-component.example/BindingTest.html"),
            Some("https://cef-rs-component.example/BindingTest.html".into())
        );
        assert_eq!(
            normalize_user_url("chrome://chrome-urls"),
            Some("chrome://chrome-urls".into())
        );
        assert_eq!(normalize_user_url("javascript:alert(1)"), None);
        assert_eq!(normalize_user_url("  "), None);
    }

    #[test]
    fn app_model_manages_tabs_and_quits_when_last_closed() {
        let mut model = ExampleAppModel::default();
        assert!(model.add_tab(1, DEFAULT_HOME_URL.into(), true));
        assert!(model.add_tab(2, "custom://cef-rs-component/SchemeTest.html".into(), false));
        assert_eq!(model.active_tab, Some(2));
        assert!(model.switch_tab(1));
        assert!(model.active_tab().unwrap().show_sidebar);
        assert!(model.close_tab(1));
        assert_eq!(model.active_tab, Some(2));
        assert!(!model.quit_requested);
        assert!(model.close_tab(2));
        assert!(model.quit_requested);
    }

    #[test]
    fn standalone_cli_accepts_zero_args_and_explicit_overrides() {
        let cfg = ExampleConfig::parse_standalone_args(Vec::<OsString>::new())
            .unwrap()
            .unwrap();
        assert_eq!(cfg.mode, ThreadMode::Threaded);
        assert_eq!(cfg.backend, RenderPreference::D3d11Required);
        assert_eq!(cfg.host_mode, ExampleHostMode::Osr);
        assert_eq!(cfg.context_menu_mode, ContextMenuMode::CefNative);
        assert!(cfg.smoke.is_none());

        let rune_cfg =
            ExampleConfig::parse_standalone_args([OsString::from("--context-menu"), "rune".into()])
                .unwrap()
                .unwrap();
        assert_eq!(rune_cfg.context_menu_mode, ContextMenuMode::RunePopup);

        let custom = ExampleConfig::parse_standalone_args([
            OsString::from("--mode"),
            OsString::from("Integrated"),
            OsString::from("--backend"),
            OsString::from("Software"),
            OsString::from("--host-mode"),
            OsString::from("native-hwnd"),
            OsString::from("--context-menu"),
            OsString::from("win32"),
            OsString::from("--smoke-ms"),
            OsString::from("1500"),
            OsString::from("--verify-tests"),
            OsString::from("true"),
            OsString::from("--url"),
            OsString::from("custom://cef-rs-component/diagnostics.html"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(custom.mode, ThreadMode::Integrated);
        assert_eq!(custom.backend, RenderPreference::SoftwareRequired);
        assert_eq!(custom.host_mode, ExampleHostMode::NativeHwnd);
        assert_eq!(custom.context_menu_mode, ContextMenuMode::Win32Native);
        assert_eq!(custom.smoke, Some(Duration::from_millis(1500)));
        assert!(custom.verify_tests);
        assert_eq!(
            custom.initial_url.as_deref(),
            Some("custom://cef-rs-component/diagnostics.html")
        );
    }

    #[test]
    fn auth_decision_wraps_redacted_secrets_and_wipes_buffers() {
        let b = test_browser(4);
        let mut pw = TextEdit::new("hunter2_secret");
        pw.set_secure(true);
        let mut modal = PendingAuthModal {
            tab_id: 1,
            browser_id: b,
            request: AuthRequest {
                id: HostRequestId {
                    browser: b,
                    sequence: 7,
                },
                origin_url: "https://internal.test".into(),
                is_proxy: true,
                host: "proxy.test".into(),
                port: 8080,
                realm: "Corp".into(),
                scheme: "basic".into(),
            },
            username_edit: TextEdit::new("secret_user"),
            password_edit: pw,
        };

        let dbg = format!("{modal:?}");
        assert!(!dbg.contains("secret_user") && !dbg.contains("hunter2_secret"));

        let decision = build_auth_decision_and_wipe(&mut modal, true);
        assert!(modal.username_edit.text.is_empty());
        assert!(modal.password_edit.text.is_empty());
        match decision {
            AuthDecision::Continue(creds) => {
                assert_eq!(creds.username.expose(), "secret_user");
                assert_eq!(creds.password.expose(), "hunter2_secret");
            }
            AuthDecision::Cancel => panic!("expected Continue"),
        }
    }

    #[test]
    fn file_dialog_tracker_enforces_single_use_cancellation_and_tab_cleanup() {
        let b1 = test_browser(1);
        let b2 = test_browser(2);
        let r1 = HostRequestId {
            browser: b1,
            sequence: 1,
        };
        let r2 = HostRequestId {
            browser: b1,
            sequence: 2,
        };
        let r3 = HostRequestId {
            browser: b2,
            sequence: 3,
        };
        let mut tracker = FileDialogTracker::new();
        assert!(tracker.record_request(r1));
        assert!(!tracker.record_request(r1));
        assert!(tracker.take_for_resolution(r1));
        assert!(!tracker.take_for_resolution(r1));
        assert!(tracker.record_request(r2));
        assert!(tracker.cancel_request(r2));
        assert!(!tracker.take_for_resolution(r2));
        assert!(tracker.record_request(r3));
        assert_eq!(tracker.clear_for_browser(b2), vec![r3]);
        assert_eq!(tracker.active_count(), 0);
    }

    #[test]
    fn find_state_machine_plans_serial_search_and_close() {
        let mut find = TabFindState::default();
        find.set_open(true);
        find.query_edit.replace_text("foo");
        assert!(matches!(
            plan_find_command(&mut find, true, false),
            Some(FindCommandKind::Start {
                find_next: false,
                ..
            })
        ));
        assert!(find.search_in_progress);
        assert!(plan_close_find_bar(&mut find).is_none());
        assert_eq!(
            find.pending_after_finish,
            Some(PendingFindFollowUp::StopClearSelection)
        );
    }

    #[test]
    fn draggable_region_hit_test_respects_no_drag_holes() {
        let regions = vec![
            DraggableRegionRect {
                x: 20,
                y: 20,
                width: 400,
                height: 200,
                draggable: true,
            },
            DraggableRegionRect {
                x: 60,
                y: 60,
                width: 120,
                height: 80,
                draggable: false,
            },
        ];
        assert!(is_point_draggable(&regions, 30, 30));
        assert!(!is_point_draggable(&regions, 80, 90));
    }

    #[test]
    fn download_destination_validates_bounds_and_cancels_on_tab_close() {
        let temp_root = std::env::temp_dir().join("rune_cef_example_dl_test");
        std::fs::create_dir_all(&temp_root).unwrap();
        let forbidden = temp_root.join("forbidden");
        std::fs::create_dir_all(&forbidden).unwrap();
        let dest =
            resolve_download_destination(&temp_root, 1, "..\\..\\report.txt", None, &[forbidden])
                .expect("sanitized dest");
        assert!(dest.ends_with("1-report.txt"));

        let b1 = test_browser(1);
        let mut dl = DownloadInfoView::default();
        dl.browser_id = Some(b1);
        dl.download_id = Some(DownloadId {
            browser: b1,
            cef_id: 1,
            sequence: 1,
        });
        assert!(cancel_active_download_on_close(&mut dl, b1).is_some());
        assert!(dl.is_cancelled);
    }
}
