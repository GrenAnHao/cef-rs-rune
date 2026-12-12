//! Reference host event/hook implementations for `event-playground`:
//! - `ResourceInterceptor` + streaming `ResponseBodyFilter` (header injection, URL block, mock API, upload body inspection, body rewrite)
//! - `FileDialogService` upload file selection guard (extension & size validation)
//! - `CookieAccessPolicy`, `NavigationFilter`, `PopupFilter`, `DownloadService`, `AuthService`, `PermissionService`, `JsDialogService`

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use cef_rs_rune::{
    RuneUiDispatcher,
    contracts::{BrowserId, ResourceResponseInfo},
    core::custom_schemes::{
        InterceptAction, InterceptRequest, ResourceInterceptor, ResponseBodyFilter,
        ResponseFilterStep,
    },
    host_capabilities::{
        AuthCredentials, AuthDecision, AuthRequest, AuthService, CertificateErrorRequest,
        CertificateService, ClientCertificateRequest, CookieAccessPolicy, CookieFilterDecision,
        CookieFilterRequest, DownloadProgress, DownloadRequest, DownloadService,
        FileDialogDecision, FileDialogKind, FileDialogRequest, FileDialogService, HostRequestId,
        JsDialogRequest, JsDialogService, NavigationDecision, NavigationFilter, NavigationRequest,
        PermissionDecision, PermissionRequest, PermissionService, PopupDecision, PopupFilter,
        PopupRequest, RedactedSecret,
    },
    ports::UiDispatcher,
};

pub const MAX_EVENT_LOG_ENTRIES: usize = 200;
pub const MAX_UPLOAD_BODY_INSPECT_BYTES: usize = 512 * 1024;
pub const MAX_ALLOWED_UPLOAD_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const ALLOWED_UPLOAD_EXTENSIONS: &[&str] = &["txt", "json", "md", "png"];
pub const DANGEROUS_DOWNLOAD_EXTENSIONS: &[&str] = &["exe", "bat", "cmd", "ps1", "msi"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventCategory {
    Net,
    Upload,
    Policy,
    Jsb,
}

impl EventCategory {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Net => "NET",
            Self::Upload => "UPLOAD",
            Self::Policy => "POLICY",
            Self::Jsb => "JSB",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookEvent {
    pub seq: u64,
    pub category: EventCategory,
    pub action: String,
    pub summary: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDialogHookMode {
    GuardedOsPicker,
    AutoFixtureFile,
    BlockAll,
}

impl FileDialogHookMode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::GuardedOsPicker => "Guarded OS Picker",
            Self::AutoFixtureFile => "Auto Fixture File",
            Self::BlockAll => "Block All",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupHookMode {
    OpenInNewTab,
    NativePopup,
    BlockAll,
}

impl PopupHookMode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenInNewTab => "New Tab",
            Self::NativePopup => "Native Popup",
            Self::BlockAll => "Block All",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadHookMode {
    AllowSafe,
    BlockAll,
}

impl DownloadHookMode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::AllowSafe => "Allow Safe",
            Self::BlockAll => "Block All",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthHookMode {
    AutoDemoCreds,
    Deny,
}

impl AuthHookMode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoDemoCreds => "Auto (demo/secret)",
            Self::Deny => "Deny",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionHookMode {
    Deny,
    Allow,
}

impl PermissionHookMode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Deny => "Deny",
            Self::Allow => "Allow",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlaygroundPolicy {
    pub inject_headers: bool,
    pub block_url_pattern: bool,
    pub mock_api_enabled: bool,
    pub response_filter_enabled: bool,
    pub upload_inspect_enabled: bool,
    pub upload_block_all: bool,
    pub upload_max_bytes: usize,
    pub file_dialog_mode: FileDialogHookMode,
    pub block_tracker_cookies: bool,
    pub block_forbidden_nav: bool,
    pub popup_mode: PopupHookMode,
    pub download_mode: DownloadHookMode,
    pub auth_mode: AuthHookMode,
    pub permission_mode: PermissionHookMode,
}

impl Default for PlaygroundPolicy {
    fn default() -> Self {
        Self {
            inject_headers: true,
            block_url_pattern: true,
            mock_api_enabled: true,
            response_filter_enabled: true,
            upload_inspect_enabled: true,
            upload_block_all: false,
            upload_max_bytes: 32 * 1024,
            file_dialog_mode: FileDialogHookMode::GuardedOsPicker,
            block_tracker_cookies: true,
            block_forbidden_nav: true,
            popup_mode: PopupHookMode::OpenInNewTab,
            download_mode: DownloadHookMode::AllowSafe,
            auth_mode: AuthHookMode::AutoDemoCreds,
            permission_mode: PermissionHookMode::Deny,
        }
    }
}

#[derive(Default)]
pub struct HookCounters {
    pub requests_seen: AtomicU64,
    pub requests_blocked: AtomicU64,
    pub requests_mocked: AtomicU64,
    pub headers_injected: AtomicU64,
    pub responses_filtered: AtomicU64,
    pub uploads_inspected: AtomicU64,
    pub uploads_blocked: AtomicU64,
    pub file_dialogs_intercepted: AtomicU64,
    pub cookies_blocked: AtomicU64,
    pub navs_blocked: AtomicU64,
    pub popups_handled: AtomicU64,
    pub downloads_handled: AtomicU64,
    pub jsb_calls: AtomicU64,
}

#[derive(Default)]
pub struct PlaygroundQueues {
    pub file_dialogs: VecDeque<FileDialogRequest>,
    pub file_dialog_cancellations: VecDeque<HostRequestId>,
    pub js_dialogs: VecDeque<JsDialogRequest>,
    pub js_dialog_cancellations: VecDeque<HostRequestId>,
    pub downloads: VecDeque<DownloadRequest>,
    pub download_progress: VecDeque<DownloadProgress>,
    pub popups: VecDeque<PopupRequest>,
    pub auths: VecDeque<AuthRequest>,
    pub permissions: VecDeque<PermissionRequest>,
    pub cert_errors: VecDeque<CertificateErrorRequest>,
    pub client_certs: VecDeque<ClientCertificateRequest>,
}

pub struct PlaygroundShared {
    pub policy: Mutex<PlaygroundPolicy>,
    pub counters: HookCounters,
    pub logs: Mutex<VecDeque<HookEvent>>,
    next_log_seq: AtomicU64,
    pub queues: Mutex<PlaygroundQueues>,
    dispatcher: Arc<RuneUiDispatcher>,
}

impl PlaygroundShared {
    #[must_use]
    pub fn new(dispatcher: Arc<RuneUiDispatcher>) -> Arc<Self> {
        Arc::new(Self {
            policy: Mutex::new(PlaygroundPolicy::default()),
            counters: HookCounters::default(),
            logs: Mutex::new(VecDeque::with_capacity(MAX_EVENT_LOG_ENTRIES)),
            next_log_seq: AtomicU64::new(1),
            queues: Mutex::new(PlaygroundQueues::default()),
            dispatcher,
        })
    }

    pub fn log(
        &self,
        category: EventCategory,
        action: impl Into<String>,
        summary: impl Into<String>,
        detail: impl Into<String>,
    ) {
        let seq = self.next_log_seq.fetch_add(1, Ordering::Relaxed);
        let entry = HookEvent {
            seq,
            category,
            action: action.into(),
            summary: summary.into(),
            detail: detail.into(),
        };
        let mut guard = self
            .logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= MAX_EVENT_LOG_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(entry);
        drop(guard);
        let _ = self.dispatcher.wake();
    }

    pub fn clear_logs(&self) {
        self.logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    #[must_use]
    pub fn snapshot_logs(&self) -> Vec<HookEvent> {
        self.logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn policy_snapshot(&self) -> PlaygroundPolicy {
        self.policy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn update_policy(&self, f: impl FnOnce(&mut PlaygroundPolicy)) {
        let mut guard = self
            .policy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard);
    }
}

/// Streaming response body filter replacing `find` with `replace` across arbitrary chunk boundaries.
pub struct MarkerReplaceFilter {
    find: Vec<u8>,
    replace: Vec<u8>,
    tail: Vec<u8>,
    ready: VecDeque<u8>,
    eof_flushed: bool,
}

impl MarkerReplaceFilter {
    #[must_use]
    pub fn new(find: &[u8], replace: &[u8]) -> Self {
        Self {
            find: find.to_vec(),
            replace: replace.to_vec(),
            tail: Vec::new(),
            ready: VecDeque::new(),
            eof_flushed: false,
        }
    }

    fn process_tail(&mut self) {
        let needle_len = self.find.len();
        if needle_len == 0 {
            self.ready.extend(self.tail.drain(..));
            return;
        }
        let mut cursor = 0usize;
        while cursor + needle_len <= self.tail.len() {
            if let Some(rel) = self.tail[cursor..]
                .windows(needle_len)
                .position(|w| w == self.find.as_slice())
            {
                let match_start = cursor + rel;
                self.ready.extend(&self.tail[cursor..match_start]);
                self.ready.extend(&self.replace);
                cursor = match_start + needle_len;
            } else {
                break;
            }
        }
        let remaining = &self.tail[cursor..];
        let max_keep = (needle_len - 1).min(remaining.len());
        let mut keep = 0usize;
        for cand in (1..=max_keep).rev() {
            let suffix = &remaining[remaining.len() - cand..];
            if self.find.starts_with(suffix) {
                keep = cand;
                break;
            }
        }
        let flush_end = remaining.len() - keep;
        self.ready.extend(&remaining[..flush_end]);
        self.tail = remaining[flush_end..].to_vec();
    }
}

impl ResponseBodyFilter for MarkerReplaceFilter {
    fn init(&mut self) -> bool {
        self.tail.clear();
        self.ready.clear();
        self.eof_flushed = false;
        true
    }

    fn filter(&mut self, input: &[u8], output: &mut [u8]) -> (usize, usize, ResponseFilterStep) {
        let mut bytes_read = 0usize;
        if input.is_empty() {
            if !self.eof_flushed {
                self.ready.extend(self.tail.drain(..));
                self.eof_flushed = true;
            }
        } else if self.ready.len() < 64 * 1024 {
            self.tail.extend_from_slice(input);
            bytes_read = input.len();
            self.process_tail();
        }

        let writable = output.len().min(self.ready.len());
        for dst in output.iter_mut().take(writable) {
            *dst = self.ready.pop_front().unwrap_or_default();
        }

        let step = if input.is_empty() && self.eof_flushed && self.ready.is_empty() {
            ResponseFilterStep::Done
        } else {
            ResponseFilterStep::NeedMoreData
        };
        (bytes_read, writable, step)
    }
}

/// Reference `ResourceInterceptor` showcasing URL blocking, upload auditing/blocking,
/// mock responses, custom request header injection, and streaming response filters.
pub struct PlaygroundResourceInterceptor {
    shared: Arc<PlaygroundShared>,
}

impl PlaygroundResourceInterceptor {
    #[must_use]
    pub fn new(shared: Arc<PlaygroundShared>) -> Self {
        Self { shared }
    }
}

fn url_path(url: &str) -> &str {
    let without_scheme = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split_once('/')
        .map_or("/", |(_, path)| path);
    without_scheme.split(['?', '#']).next().unwrap_or("")
}

impl ResourceInterceptor for PlaygroundResourceInterceptor {
    fn intercept(&self, request: &InterceptRequest) -> InterceptAction {
        self.shared
            .counters
            .requests_seen
            .fetch_add(1, Ordering::Relaxed);
        let policy = self.shared.policy_snapshot();
        let path = url_path(&request.url);

        // 1. URL Blocklist
        if policy.block_url_pattern && path == "blocked" {
            self.shared
                .counters
                .requests_blocked
                .fetch_add(1, Ordering::Relaxed);
            self.shared.log(
                EventCategory::Net,
                "BLOCK_URL",
                format!("{} /{}", request.method, path),
                "Cancelled by block_url_pattern rule",
            );
            return InterceptAction::Cancel;
        }

        // 2. Upload Interception (POST / PUT body + multipart FILE elements + truncation guard)
        if matches!(request.method.as_str(), "POST" | "PUT") && path == "upload" {
            self.shared
                .counters
                .uploads_inspected
                .fetch_add(1, Ordering::Relaxed);
            let body_bytes = request.post_body.as_deref().unwrap_or(&[]);
            let file_bytes: u64 = request
                .uploaded_files
                .iter()
                .filter_map(|f| f.size_bytes)
                .sum();
            let total_payload_bytes: u64 = request
                .post_body_total_bytes
                .unwrap_or(body_bytes.len() as u64)
                .saturating_add(file_bytes);

            if policy.upload_block_all {
                self.shared
                    .counters
                    .uploads_blocked
                    .fetch_add(1, Ordering::Relaxed);
                self.shared.log(
                    EventCategory::Upload,
                    "BLOCK_ALL",
                    format!("{} /upload ({total_payload_bytes} B)", request.method),
                    "Blocked by upload_block_all switch",
                );
                return InterceptAction::Cancel;
            }

            if policy.upload_inspect_enabled {
                // Validate file-backed multipart uploads (`PostdataelementType::FILE`).
                if !request.uploaded_files.is_empty() {
                    let paths: Vec<PathBuf> = request
                        .uploaded_files
                        .iter()
                        .map(|f| f.path.clone())
                        .collect();
                    let (_, rejected) = validate_upload_files(paths, FileDialogKind::OpenMultiple);
                    if let Some(reason) = rejected.into_iter().next() {
                        self.shared
                            .counters
                            .uploads_blocked
                            .fetch_add(1, Ordering::Relaxed);
                        self.shared.log(
                            EventCategory::Upload,
                            "BLOCK_FILE",
                            format!("{} /upload (FILE element)", request.method),
                            reason.clone(),
                        );
                        let json = format!(
                            "{{\"ok\":false,\"intercepted\":true,\"blocked\":true,\"reason\":\"{}\"}}",
                            reason.replace('"', "'")
                        );
                        return InterceptAction::Respond {
                            status_code: 403,
                            mime_type: "application/json".into(),
                            headers: vec![("X-Upload-Guard".into(), "blocked-file".into())],
                            body: json.into_bytes(),
                        };
                    }
                }

                if total_payload_bytes > policy.upload_max_bytes as u64
                    || request.post_body_truncated
                {
                    self.shared
                        .counters
                        .uploads_blocked
                        .fetch_add(1, Ordering::Relaxed);
                    let detail = if request.post_body_truncated {
                        format!(
                            "Truncated payload ({total_payload_bytes} B > cap) exceeded limit {} B",
                            policy.upload_max_bytes
                        )
                    } else {
                        format!("Exceeded limit {} B", policy.upload_max_bytes)
                    };
                    self.shared.log(
                        EventCategory::Upload,
                        "BLOCK_SIZE",
                        format!("{} /upload ({total_payload_bytes} B)", request.method),
                        detail,
                    );
                    let json = format!(
                        "{{\"ok\":false,\"intercepted\":true,\"blocked\":true,\"reason\":\"Payload {} B exceeds {} B limit\"}}",
                        total_payload_bytes, policy.upload_max_bytes
                    );
                    return InterceptAction::Respond {
                        status_code: 403,
                        mime_type: "application/json".into(),
                        headers: vec![("X-Upload-Guard".into(), "blocked-size".into())],
                        body: json.into_bytes(),
                    };
                }

                let inspect_slice =
                    &body_bytes[..body_bytes.len().min(MAX_UPLOAD_BODY_INSPECT_BYTES)];
                let preview = String::from_utf8_lossy(inspect_slice);
                if preview.contains("CONFIDENTIAL") {
                    self.shared
                        .counters
                        .uploads_blocked
                        .fetch_add(1, Ordering::Relaxed);
                    self.shared.log(
                        EventCategory::Upload,
                        "BLOCK_KEYWORD",
                        format!("{} /upload ({total_payload_bytes} B)", request.method),
                        "Matched sensitive keyword CONFIDENTIAL",
                    );
                    return InterceptAction::Respond {
                        status_code: 403,
                        mime_type: "application/json".into(),
                        headers: vec![("X-Upload-Guard".into(), "blocked-keyword".into())],
                        body: br#"{"ok":false,"intercepted":true,"blocked":true,"reason":"Sensitive keyword CONFIDENTIAL detected by Rust interceptor"}"#.to_vec(),
                    };
                }
            }

            self.shared.log(
                EventCategory::Upload,
                "ALLOW_UPLOAD",
                format!("{} /upload ({} B)", request.method, body_bytes.len()),
                "Passed upload body inspection",
            );
        }

        // 3. Synthetic Mock Response
        if policy.mock_api_enabled && path == "api/mock" {
            self.shared
                .counters
                .requests_mocked
                .fetch_add(1, Ordering::Relaxed);
            self.shared.log(
                EventCategory::Net,
                "MOCK_RESP",
                "GET /api/mock",
                "Returned synthetic JSON from Rust memory",
            );
            return InterceptAction::Respond {
                status_code: 200,
                mime_type: "application/json".into(),
                headers: vec![("X-Mock-By".into(), "PlaygroundResourceInterceptor".into())],
                body: br#"{"ok":true,"source":"rust-mock-interceptor","message":"Served directly from Rust without touching the HTTP server"}"#.to_vec(),
            };
        }

        // 4. Custom Request Header Injection
        if policy.inject_headers {
            self.shared
                .counters
                .headers_injected
                .fetch_add(1, Ordering::Relaxed);
            if path == "echo-headers" {
                self.shared.log(
                    EventCategory::Net,
                    "ADD_HEADERS",
                    format!("{} /{}", request.method, path),
                    "Injected X-Playground-Hook and X-Trace-Source",
                );
            }
            return InterceptAction::AddHeaders(vec![
                ("X-Playground-Hook".into(), "active".into()),
                ("X-Trace-Source".into(), "cef-rs-rune".into()),
            ]);
        }

        InterceptAction::Continue
    }

    fn response_filter(&self, info: &ResourceResponseInfo) -> Option<Box<dyn ResponseBodyFilter>> {
        let policy = self.shared.policy_snapshot();
        if policy.response_filter_enabled && url_path(&info.url) == "filter-demo" {
            self.shared
                .counters
                .responses_filtered
                .fetch_add(1, Ordering::Relaxed);
            self.shared.log(
                EventCategory::Net,
                "RESP_FILTER",
                "GET /filter-demo",
                "Streaming body rewrite: RAW_SENSITIVE_MARKER -> [REDACTED_BY_HOST_FILTER]",
            );
            return Some(Box::new(MarkerReplaceFilter::new(
                b"RAW_SENSITIVE_MARKER",
                b"[REDACTED_BY_HOST_FILTER]",
            )));
        }
        None
    }
}

/// Reference `CookieAccessPolicy` blocking tracker cookies (`blocked_*`).
pub struct PlaygroundCookiePolicy {
    shared: Arc<PlaygroundShared>,
}

impl PlaygroundCookiePolicy {
    #[must_use]
    pub fn new(shared: Arc<PlaygroundShared>) -> Self {
        Self { shared }
    }
}

impl CookieAccessPolicy for PlaygroundCookiePolicy {
    fn can_send_cookie(&self, request: &CookieFilterRequest) -> CookieFilterDecision {
        let policy = self.shared.policy_snapshot();
        if policy.block_tracker_cookies && request.cookie_name.starts_with("blocked_") {
            self.shared
                .counters
                .cookies_blocked
                .fetch_add(1, Ordering::Relaxed);
            self.shared.log(
                EventCategory::Policy,
                "COOKIE_SEND_DENY",
                &request.cookie_name,
                format!("Blocked sending cookie to {}", request.url),
            );
            CookieFilterDecision::Block
        } else {
            CookieFilterDecision::Allow
        }
    }

    fn can_save_cookie(&self, request: &CookieFilterRequest) -> CookieFilterDecision {
        let policy = self.shared.policy_snapshot();
        if policy.block_tracker_cookies && request.cookie_name.starts_with("blocked_") {
            self.shared
                .counters
                .cookies_blocked
                .fetch_add(1, Ordering::Relaxed);
            self.shared.log(
                EventCategory::Policy,
                "COOKIE_SAVE_DENY",
                &request.cookie_name,
                format!("Blocked saving cookie from {}", request.url),
            );
            CookieFilterDecision::Block
        } else {
            CookieFilterDecision::Allow
        }
    }
}

/// Reference host capability service bundle logging all browser requests and
/// guarding file-upload selection, downloads, auth, permissions, and JS dialogs.
pub struct PlaygroundCapabilities {
    shared: Arc<PlaygroundShared>,
}

impl PlaygroundCapabilities {
    #[must_use]
    pub fn new(shared: Arc<PlaygroundShared>) -> Arc<Self> {
        Arc::new(Self { shared })
    }
}

impl FileDialogService for PlaygroundCapabilities {
    fn on_file_dialog(&self, request: FileDialogRequest) {
        self.shared
            .counters
            .file_dialogs_intercepted
            .fetch_add(1, Ordering::Relaxed);
        self.shared.log(
            EventCategory::Upload,
            "FILE_DIALOG",
            format!("{:?}", request.mode),
            format!("filters={:?}", request.accept_filters),
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .file_dialogs
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }

    fn on_file_dialog_cancelled(&self, id: HostRequestId) {
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .file_dialog_cancellations
            .push_back(id);
        let _ = self.shared.dispatcher.wake();
    }
}

impl JsDialogService for PlaygroundCapabilities {
    fn on_js_dialog(&self, request: JsDialogRequest) {
        self.shared.log(
            EventCategory::Policy,
            "JS_DIALOG",
            format!("{:?}", request.kind),
            &request.message_text,
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .js_dialogs
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }

    fn on_js_dialog_cancelled(&self, id: HostRequestId) {
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .js_dialog_cancellations
            .push_back(id);
        let _ = self.shared.dispatcher.wake();
    }
}

impl DownloadService for PlaygroundCapabilities {
    fn on_before_download(&self, request: DownloadRequest) {
        self.shared
            .counters
            .downloads_handled
            .fetch_add(1, Ordering::Relaxed);
        self.shared.log(
            EventCategory::Policy,
            "DOWNLOAD_REQ",
            &request.suggested_name,
            &request.url,
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .downloads
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }

    fn on_download_updated(&self, progress: DownloadProgress) {
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .download_progress
            .push_back(progress);
        let _ = self.shared.dispatcher.wake();
    }
}

impl AuthService for PlaygroundCapabilities {
    fn on_auth_credentials(&self, request: AuthRequest) {
        let mode = self.shared.policy_snapshot().auth_mode;
        self.shared.log(
            EventCategory::Policy,
            "HTTP_AUTH",
            format!("{}:{} ({})", request.host, request.port, mode.label()),
            format!("realm={}", request.realm),
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .auths
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }
}

impl CertificateService for PlaygroundCapabilities {
    fn on_certificate_error(&self, request: CertificateErrorRequest) {
        let fp_short = &request.cert_sha256_hex[..request.cert_sha256_hex.len().min(16)];
        self.shared.log(
            EventCategory::Policy,
            "CERT_ERR",
            &request.request_url,
            format!(
                "err={} subj={} issuer={} sha256={} self_signed={}",
                request.cert_error,
                request.cert_subject,
                request.cert_issuer,
                fp_short,
                request.is_self_signed
            ),
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cert_errors
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }

    fn on_select_client_certificate(&self, request: ClientCertificateRequest) {
        self.shared.log(
            EventCategory::Policy,
            "CLIENT_CERT",
            format!("{}:{}", request.host, request.port),
            format!("certs={}", request.certificates.len()),
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .client_certs
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }
}

impl PermissionService for PlaygroundCapabilities {
    fn on_permission_request(&self, request: PermissionRequest) {
        let mode = self.shared.policy_snapshot().permission_mode;
        self.shared.log(
            EventCategory::Policy,
            "PERMISSION",
            format!("{:?} ({})", request.kind, mode.label()),
            format!(
                "origin={} mask=0x{:x}",
                request.requesting_origin, request.requested_permissions
            ),
        );
        self.shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .permissions
            .push_back(request);
        let _ = self.shared.dispatcher.wake();
    }
}

/// Builds a `NavigationFilter` that blocks `/forbidden-nav` when `block_forbidden_nav` is ON.
#[must_use]
pub fn build_navigation_filter(shared: Arc<PlaygroundShared>) -> NavigationFilter {
    Arc::new(move |req: &NavigationRequest| {
        let policy = shared.policy_snapshot();
        if policy.block_forbidden_nav && url_path(&req.url) == "forbidden-nav" {
            shared.counters.navs_blocked.fetch_add(1, Ordering::Relaxed);
            shared.log(
                EventCategory::Policy,
                "NAV_DENY",
                &req.url,
                format!("main={} method={}", req.is_main_frame, req.method),
            );
            NavigationDecision::Cancel
        } else {
            NavigationDecision::Allow
        }
    })
}

/// Builds a `PopupFilter` supporting `OpenInNewTab`, `NativePopup`, or `BlockAll`.
#[must_use]
pub fn build_popup_filter(shared: Arc<PlaygroundShared>) -> PopupFilter {
    Arc::new(move |req: &PopupRequest| {
        shared
            .counters
            .popups_handled
            .fetch_add(1, Ordering::Relaxed);
        let mode = shared.policy_snapshot().popup_mode;
        match mode {
            PopupHookMode::OpenInNewTab => {
                shared.log(
                    EventCategory::Policy,
                    "POPUP_NEW_TAB",
                    &req.target_url,
                    "Redirected popup into new CefRuneHost tab",
                );
                shared
                    .queues
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .popups
                    .push_back(req.clone());
                let _ = shared.dispatcher.wake();
                PopupDecision::Cancel
            }
            PopupHookMode::NativePopup => {
                shared.log(
                    EventCategory::Policy,
                    "POPUP_NATIVE",
                    &req.target_url,
                    "Allowed native CEF popup window",
                );
                PopupDecision::AllowNativePopup {
                    no_javascript_access: false,
                }
            }
            PopupHookMode::BlockAll => {
                shared.log(
                    EventCategory::Policy,
                    "POPUP_DENY",
                    &req.target_url,
                    "Blocked by popup_mode = BlockAll",
                );
                PopupDecision::Cancel
            }
        }
    })
}

/// Validates file-picker selections for upload: enforces allowed extensions
/// (`txt`, `json`, `md`, `png`) and `MAX_ALLOWED_UPLOAD_FILE_BYTES` (2 MiB).
#[must_use]
pub fn validate_upload_files(
    paths: Vec<PathBuf>,
    kind: FileDialogKind,
) -> (FileDialogDecision, Vec<String>) {
    if kind == FileDialogKind::OpenFolder || kind == FileDialogKind::Save {
        return (cef_rs_rune::cap_file_dialog_paths(paths, kind), Vec::new());
    }
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for path in paths {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !ALLOWED_UPLOAD_EXTENSIONS.contains(&ext.as_str()) {
            rejected.push(format!(
                "{}: extension '.{ext}' not allowed",
                path.display()
            ));
            continue;
        }
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= MAX_ALLOWED_UPLOAD_FILE_BYTES => {
                accepted.push(path);
            }
            Ok(meta) if meta.len() > MAX_ALLOWED_UPLOAD_FILE_BYTES => {
                rejected.push(format!(
                    "{}: {} B exceeds {} B limit",
                    path.display(),
                    meta.len(),
                    MAX_ALLOWED_UPLOAD_FILE_BYTES
                ));
            }
            _ => {
                rejected.push(format!("{}: unreadable or not a file", path.display()));
            }
        }
    }
    (cef_rs_rune::cap_file_dialog_paths(accepted, kind), rejected)
}

/// Returns `true` if `suggested_name` carries a blocked executable/script extension.
#[must_use]
pub fn is_dangerous_download(suggested_name: &str) -> bool {
    let ext = Path::new(suggested_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    DANGEROUS_DOWNLOAD_EXTENSIONS.contains(&ext.as_str())
}

#[must_use]
pub fn demo_auth_decision(mode: AuthHookMode) -> AuthDecision {
    match mode {
        AuthHookMode::AutoDemoCreds => AuthDecision::Continue(AuthCredentials {
            username: RedactedSecret::new("demo"),
            password: RedactedSecret::new("secret"),
        }),
        AuthHookMode::Deny => AuthDecision::Cancel,
    }
}

#[must_use]
pub fn demo_permission_decision(mode: PermissionHookMode) -> PermissionDecision {
    match mode {
        PermissionHookMode::Allow => PermissionDecision::Allow { media_mask: 0b11 },
        PermissionHookMode::Deny => PermissionDecision::Deny,
    }
}

#[allow(dead_code)]
fn _keep_unused_imports_used(_b: BrowserId) {}

#[cfg(test)]
mod tests {
    use super::*;
    use cef_rs_rune::contracts::RuntimeGeneration;

    fn test_shared() -> Arc<PlaygroundShared> {
        PlaygroundShared::new(RuneUiDispatcher::new(None))
    }

    #[test]
    fn marker_replace_filter_handles_split_chunks() {
        let mut filter =
            MarkerReplaceFilter::new(b"RAW_SENSITIVE_MARKER", b"[REDACTED_BY_HOST_FILTER]");
        assert!(filter.init());
        let input = b"prefix RAW_SENSITIVE_MARKER suffix RAW_SENSITIVE_MARKER end";
        let mut out = Vec::new();
        let mut off = 0;
        loop {
            let end = (off + 5).min(input.len());
            let slice = if off < input.len() {
                &input[off..end]
            } else {
                &[]
            };
            let mut buf = [0u8; 7];
            let (read, written, step) = filter.filter(slice, &mut buf);
            off += read;
            out.extend_from_slice(&buf[..written]);
            if slice.is_empty() && step == ResponseFilterStep::Done {
                break;
            }
            assert_ne!(step, ResponseFilterStep::Error);
        }
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "prefix [REDACTED_BY_HOST_FILTER] suffix [REDACTED_BY_HOST_FILTER] end"
        );
    }

    #[test]
    fn interceptor_handles_url_block_mock_headers_and_upload_guard() {
        let shared = test_shared();
        let interceptor = PlaygroundResourceInterceptor::new(Arc::clone(&shared));

        let blocked = interceptor.intercept(&InterceptRequest::new(
            "http://127.0.0.1:9000/blocked",
            "GET",
            false,
        ));
        assert!(matches!(blocked, InterceptAction::Cancel));

        let mocked = interceptor.intercept(&InterceptRequest::new(
            "http://127.0.0.1:9000/api/mock",
            "GET",
            false,
        ));
        match mocked {
            InterceptAction::Respond {
                status_code, body, ..
            } => {
                assert_eq!(status_code, 200);
                assert!(String::from_utf8_lossy(&body).contains("rust-mock-interceptor"));
            }
            other => panic!("expected mock response, got {other:?}"),
        }

        let headers = interceptor.intercept(&InterceptRequest::new(
            "http://127.0.0.1:9000/echo-headers",
            "GET",
            false,
        ));
        assert!(matches!(headers, InterceptAction::AddHeaders(_)));

        let upload_blocked = interceptor.intercept(&{
            let mut r = InterceptRequest::new("http://127.0.0.1:9000/upload", "POST", false);
            r.post_body = Some(b"token=CONFIDENTIAL_SECRET".to_vec());
            r
        });
        assert!(matches!(
            upload_blocked,
            InterceptAction::Respond {
                status_code: 403,
                ..
            }
        ));

        let upload_ok = interceptor.intercept(&{
            let mut r = InterceptRequest::new("http://127.0.0.1:9000/upload", "POST", false);
            r.post_body = Some(b"{\"hello\":true}".to_vec());
            r
        });
        assert!(matches!(upload_ok, InterceptAction::AddHeaders(_)));
    }

    #[test]
    fn cookie_nav_and_upload_file_guards_enforce_rules() {
        let shared = test_shared();
        let cookie_policy = PlaygroundCookiePolicy::new(Arc::clone(&shared));
        let b = BrowserId::new(RuntimeGeneration::new(1), 1);

        assert_eq!(
            cookie_policy.can_save_cookie(&CookieFilterRequest {
                browser: Some(b),
                url: "http://127.0.0.1:8080/cookie-test".into(),
                cookie_name: "blocked_tracker".into(),
                cookie_domain: "127.0.0.1".into(),
                cookie_path: "/".into(),
                is_save: true,
            }),
            CookieFilterDecision::Block
        );
        assert_eq!(
            cookie_policy.can_save_cookie(&CookieFilterRequest {
                browser: Some(b),
                url: "http://127.0.0.1:8080/cookie-test".into(),
                cookie_name: "session_ok".into(),
                cookie_domain: "127.0.0.1".into(),
                cookie_path: "/".into(),
                is_save: true,
            }),
            CookieFilterDecision::Allow
        );

        let nav = build_navigation_filter(Arc::clone(&shared));
        assert_eq!(
            nav(&NavigationRequest {
                browser: b,
                url: "http://127.0.0.1:8080/forbidden-nav".into(),
                method: "GET".into(),
                is_main_frame: true,
                is_redirect: false,
                user_gesture: true,
                transition_type: 0,
            }),
            NavigationDecision::Cancel
        );

        let dir =
            std::env::temp_dir().join(format!("cef-playground-file-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let good = dir.join("allowed.txt");
        let bad = dir.join("blocked.exe");
        std::fs::write(&good, b"safe upload").unwrap();
        std::fs::write(&bad, b"MZ").unwrap();

        let (decision, rejected) = validate_upload_files(
            vec![good.clone(), bad.clone()],
            FileDialogKind::OpenMultiple,
        );
        assert_eq!(decision, FileDialogDecision::Accept(vec![good.clone()]));
        assert_eq!(rejected.len(), 1);
        assert!(is_dangerous_download("installer.exe"));
        assert!(!is_dangerous_download("report.txt"));

        let _ = std::fs::remove_file(&good);
        let _ = std::fs::remove_file(&bad);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn l2_upload_interceptor_blocks_disallowed_file_elements_and_truncated_bodies() {
        let shared = PlaygroundShared::new(RuneUiDispatcher::new(None));
        let interceptor = PlaygroundResourceInterceptor::new(Arc::clone(&shared));

        let mut file_req = InterceptRequest::new("http://127.0.0.1:9000/upload", "POST", false);
        file_req
            .uploaded_files
            .push(cef_rs_rune::core::custom_schemes::UploadedFileRef {
                path: PathBuf::from("C:\\temp\\malware.exe"),
                size_bytes: Some(128),
            });
        assert!(matches!(
            interceptor.intercept(&file_req),
            InterceptAction::Respond {
                status_code: 403,
                ..
            }
        ));

        let mut trunc_req = InterceptRequest::new("http://127.0.0.1:9000/upload", "POST", false);
        trunc_req.post_body = Some(vec![b'A'; 1024]);
        trunc_req.post_body_truncated = true;
        trunc_req.post_body_total_bytes = Some(256 * 1024);
        assert!(matches!(
            interceptor.intercept(&trunc_req),
            InterceptAction::Respond {
                status_code: 403,
                ..
            }
        ));
    }
}
