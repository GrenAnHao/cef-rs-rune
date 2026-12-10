//! `rune-cef-playground`: Event-binding reference testbed built on `CefRuneHost`.
//!
//! Demonstrates real-time network interception, POST/file-picker upload guards,
//! cookie/navigation/popup/download/auth/permission hooks, and Rust <-> JS RPC.

mod hooks;
mod js_bridge;
mod server;
mod ui;
mod web_ui;

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::{Duration, Instant},
};

use cef_rs_rune::{
    AsyncOpFuture, CefHostConfig, CefHostState, CefHostSurfaceMode, CefRuneHost, RuneUiDispatcher,
    build_cef_app,
    contracts::{RenderPreference, TrustedContentPolicy},
    host_capabilities::{
        CertificateDecision, FileDialogDecision, FileDialogKind, HostCapabilities, HostRequestId,
        JsDialogDecision, validate_download_destination,
    },
    js_bridge::JsFrameScope,
    js_repository::{JsonVal, parse_json},
    sanitize_download_filename, unique_download_path,
};
use rune::{Cx, El, FileDialogOptions, TextEdit, Tx};

use crate::{
    hooks::{
        ALLOWED_UPLOAD_EXTENSIONS, EventCategory, FileDialogHookMode, PlaygroundCapabilities,
        PlaygroundCookiePolicy, PlaygroundResourceInterceptor, PlaygroundShared,
        build_navigation_filter, build_popup_filter, demo_auth_decision, demo_permission_decision,
        is_dangerous_download, validate_upload_files,
    },
    js_bridge::build_playground_js_repository,
    server::LoopbackServer,
};

static PLAYGROUND_EXIT_CODE: AtomicI32 = AtomicI32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorTab {
    Rules,
    Events,
    JsEval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFilter {
    All,
    Net,
    Upload,
    Policy,
    Jsb,
}

struct PlaygroundCli {
    surface_mode: CefHostSurfaceMode,
    render_preference: RenderPreference,
    smoke_ms: Option<u64>,
    verify: bool,
}

impl PlaygroundCli {
    fn parse() -> Self {
        let mut surface_mode = CefHostSurfaceMode::Osr;
        let mut render_preference = RenderPreference::Auto;
        let mut smoke_ms = None;
        let mut verify = false;

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--native-hwnd" => surface_mode = CefHostSurfaceMode::NativeHwnd,
                "--verify" => verify = true,
                "--backend" => {
                    if let Some(val) = args.next() {
                        render_preference = match val.to_ascii_lowercase().as_str() {
                            "d3d11" | "gpu" => RenderPreference::D3d11Required,
                            "software" | "cpu" => RenderPreference::SoftwareRequired,
                            _ => RenderPreference::Auto,
                        };
                    }
                }
                "--smoke-ms" => {
                    if let Some(val) = args.next()
                        && let Ok(ms) = val.parse::<u64>()
                    {
                        smoke_ms = Some(ms.clamp(100, 120_000));
                    }
                }
                _ => {}
            }
        }
        Self {
            surface_mode,
            render_preference,
            smoke_ms,
            verify,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerifyStage {
    WaitDashboard,
    RunJsSuite,
    WaitJsSuite,
    CheckForbiddenNav,
    Done,
}

pub struct PlaygroundApp {
    pub host: CefRuneHost,
    pub server: LoopbackServer,
    pub shared: Arc<PlaygroundShared>,
    pub url_edit: TextEdit,
    pub last_synced_url: String,
    pub inspector_open: bool,
    pub inspector_tab: InspectorTab,
    pub log_filter: LogFilter,
    pub js_eval_edit: TextEdit,
    pub js_eval_output: String,
    pending_eval: Option<AsyncOpFuture<Option<String>>>,
    pending_file_dialogs: std::collections::BTreeMap<HostRequestId, FileDialogKind>,
    download_seq: u64,
    cli: PlaygroundCli,
    started_at: Instant,
    verify_stage: VerifyStage,
    verify_eval: Option<AsyncOpFuture<Option<String>>>,
    verify_nav_tab: Option<u64>,
    verify_nav_started: Option<Instant>,
    finished: bool,
}

impl PlaygroundApp {
    fn new(cli: PlaygroundCli) -> Self {
        let server = LoopbackServer::start().expect("start loopback playground HTTP server");
        let base_url = server.base_url().to_owned();
        let initial_url = format!("{base_url}/");
        let dispatcher = RuneUiDispatcher::new(None);
        let shared = PlaygroundShared::new(Arc::clone(&dispatcher));

        let caps_impl = PlaygroundCapabilities::new(Arc::clone(&shared));
        let capabilities = HostCapabilities {
            download: Some(caps_impl.clone()),
            file_dialog: Some(caps_impl.clone()),
            js_dialog: Some(caps_impl.clone()),
            permission: Some(caps_impl.clone()),
            auth: Some(caps_impl.clone()),
            certificate: Some(caps_impl),
            cookie_access: Some(Arc::new(PlaygroundCookiePolicy::new(Arc::clone(&shared)))),
            ..Default::default()
        };

        let mut content_policy = TrustedContentPolicy::allow_all_http_https(true);
        if !content_policy.allowed_origins.contains(&base_url) {
            content_policy.allowed_origins.push(base_url.clone());
        }

        let config = CefHostConfig::new(&initial_url)
            .with_surface_mode(cli.surface_mode)
            .with_render_preference(cli.render_preference)
            .with_content_policy(content_policy)
            .with_js_bridge_origins(vec![base_url, "http://*".into(), "https://*".into()])
            .with_js_repository(build_playground_js_repository(Arc::clone(&shared)))
            .with_resource_interceptor(Arc::new(PlaygroundResourceInterceptor::new(Arc::clone(
                &shared,
            ))))
            .with_capabilities(capabilities)
            .with_navigation_filter(build_navigation_filter(Arc::clone(&shared)))
            .with_popup_filter(build_popup_filter(Arc::clone(&shared)));

        let host = CefRuneHost::with_dispatcher(config, dispatcher);

        Self {
            host,
            server,
            shared,
            url_edit: TextEdit::new(&initial_url),
            last_synced_url: initial_url,
            inspector_open: true,
            inspector_tab: InspectorTab::Rules,
            log_filter: LogFilter::All,
            js_eval_edit: TextEdit::new(
                "(() => { testEchoHeaders(); return { ok: true, action: 'testEchoHeaders' }; })()",
            ),
            js_eval_output: "Ready.".into(),
            pending_eval: None,
            pending_file_dialogs: std::collections::BTreeMap::new(),
            download_seq: 0,
            cli,
            started_at: Instant::now(),
            verify_stage: VerifyStage::WaitDashboard,
            verify_eval: None,
            verify_nav_tab: None,
            verify_nav_started: None,
            finished: false,
        }
    }

    pub fn lab_home_url(&self) -> String {
        format!("{}/", self.server.base_url())
    }

    pub fn navigate_from_bar(&mut self) {
        let raw = self.url_edit.text.trim().to_owned();
        if raw.is_empty() {
            return;
        }
        let url = if raw.contains("://") || raw.starts_with("data:") {
            raw
        } else {
            format!("http://{raw}")
        };
        if let Some(tab) = self.host.active_tab() {
            let _ = tab.view.navigate(url);
        }
    }

    pub fn run_js_eval(&mut self, tx: &mut Tx) {
        let script = self.js_eval_edit.text.clone();
        if script.trim().is_empty() {
            return;
        }
        if let Some(tab) = self.host.active_tab() {
            self.pending_eval = Some(tab.view.evaluate_script_async(
                script,
                JsFrameScope::MainFrame,
                Some(Duration::from_secs(4)),
            ));
            self.js_eval_output = "Evaluating...".into();
            tx.wake_after(Duration::from_millis(16));
        }
    }

    pub fn trigger_net_demo(&mut self) {
        let _ = self.host.execute_javascript(
            "if (window.runNetworkPipelineDemo) { window.runNetworkPipelineDemo(); }",
            JsFrameScope::MainFrame,
        );
    }

    pub fn trigger_upload_demo(&mut self) {
        let _ = self.host.execute_javascript(
            "if (window.runUploadPipelineDemo) { window.runUploadPipelineDemo(); }",
            JsFrameScope::MainFrame,
        );
    }

    fn complete_file_dialog(&mut self, req_id: HostRequestId, chosen: Option<Vec<PathBuf>>) {
        let Some(kind) = self.pending_file_dialogs.remove(&req_id) else {
            return;
        };
        let decision = match chosen {
            Some(paths) => {
                let (dec, rejected) = validate_upload_files(paths, kind);
                for reason in &rejected {
                    self.shared.log(
                        EventCategory::Upload,
                        "FILE_REJECTED",
                        "Upload picker rule",
                        reason,
                    );
                }
                if let FileDialogDecision::Accept(ref accepted) = dec {
                    self.shared.log(
                        EventCategory::Upload,
                        "FILE_ALLOWED",
                        format!("{} file(s)", accepted.len()),
                        accepted
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                dec
            }
            None => {
                self.shared.log(
                    EventCategory::Upload,
                    "FILE_CANCELLED",
                    "User cancelled picker",
                    "",
                );
                FileDialogDecision::Cancel
            }
        };
        if let Some(rt) = self.host.runtime() {
            let _ = rt.resolve_file_dialog(req_id, decision);
        }
    }

    fn drain_playground_queues(&mut self, tx: &mut Tx) -> bool {
        let (
            file_reqs,
            file_cancels,
            js_reqs,
            js_cancels,
            dl_reqs,
            dl_progs,
            popups,
            auths,
            perms,
            cert_errs,
            client_certs,
        ) = {
            let mut q = self
                .shared
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                q.file_dialogs.drain(..).collect::<Vec<_>>(),
                q.file_dialog_cancellations.drain(..).collect::<Vec<_>>(),
                q.js_dialogs.drain(..).collect::<Vec<_>>(),
                q.js_dialog_cancellations.drain(..).collect::<Vec<_>>(),
                q.downloads.drain(..).collect::<Vec<_>>(),
                q.download_progress.drain(..).collect::<Vec<_>>(),
                q.popups.drain(..).collect::<Vec<_>>(),
                q.auths.drain(..).collect::<Vec<_>>(),
                q.permissions.drain(..).collect::<Vec<_>>(),
                q.cert_errors.drain(..).collect::<Vec<_>>(),
                q.client_certs.drain(..).collect::<Vec<_>>(),
            )
        };

        let mut changed = false;
        let policy = self.shared.policy_snapshot();

        for id in file_cancels {
            if self.pending_file_dialogs.remove(&id).is_some() {
                changed = true;
            }
        }

        for req in file_reqs {
            changed = true;
            if self.cli.verify {
                if let Some(rt) = self.host.runtime() {
                    let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                }
                continue;
            }
            match policy.file_dialog_mode {
                FileDialogHookMode::BlockAll => {
                    self.shared.log(
                        EventCategory::Upload,
                        "FILE_BLOCKED",
                        "Picker blocked by FileDialogHookMode::BlockAll",
                        "",
                    );
                    if let Some(rt) = self.host.runtime() {
                        let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                    }
                }
                FileDialogHookMode::AutoFixtureFile => {
                    let dir = std::env::temp_dir();
                    let allowed = dir.join("cef-playground-report.txt");
                    let blocked = dir.join("cef-playground-blocked.exe");
                    let _ = std::fs::write(
                        &allowed,
                        b"Auto-selected fixture file from event-playground\n",
                    );
                    let _ = std::fs::write(&blocked, b"MZ-disallowed-executable-fixture");
                    let (decision, rejected) =
                        validate_upload_files(vec![blocked, allowed.clone()], req.mode);
                    for reason in &rejected {
                        self.shared.log(
                            EventCategory::Upload,
                            "FILE_REJECTED",
                            "FileDialogService blocked .exe",
                            reason,
                        );
                    }
                    self.shared.log(
                        EventCategory::Upload,
                        "FILE_ALLOWED",
                        "cef-playground-report.txt",
                        allowed.display().to_string(),
                    );
                    if let Some(rt) = self.host.runtime() {
                        let _ = rt.resolve_file_dialog(req.id, decision);
                    }
                }
                FileDialogHookMode::GuardedOsPicker => {
                    if rune::is_headless() {
                        self.shared.log(
                            EventCategory::Upload,
                            "FILE_CANCELLED",
                            "No OS picker in headless mode",
                            "Switch FileDialog Upload Guard to Auto Fixture (.txt)",
                        );
                        if let Some(rt) = self.host.runtime() {
                            let _ = rt.resolve_file_dialog(req.id, FileDialogDecision::Cancel);
                        }
                        continue;
                    }
                    let req_id = req.id;
                    let mode = req.mode;
                    self.pending_file_dialogs.insert(req_id, mode);
                    let opts = FileDialogOptions {
                        title: "Playground Guarded File Picker".into(),
                        ..Default::default()
                    }
                    .filter("Allowed Upload Files", ALLOWED_UPLOAD_EXTENSIONS);
                    match mode {
                        FileDialogKind::OpenMultiple => {
                            tx.open_files(opts, move |s: &mut PlaygroundApp, res, _| {
                                s.complete_file_dialog(req_id, res.ok().flatten());
                            });
                        }
                        FileDialogKind::Save => {
                            tx.save_file(opts, move |s: &mut PlaygroundApp, res, _| {
                                s.complete_file_dialog(req_id, res.ok().flatten().map(|p| vec![p]));
                            });
                        }
                        FileDialogKind::OpenFolder => {
                            tx.open_folder(opts, move |s: &mut PlaygroundApp, res, _| {
                                s.complete_file_dialog(req_id, res.ok().flatten().map(|p| vec![p]));
                            });
                        }
                        FileDialogKind::Open => {
                            tx.open_file(opts, move |s: &mut PlaygroundApp, res, _| {
                                s.complete_file_dialog(req_id, res.ok().flatten().map(|p| vec![p]));
                            });
                        }
                    }
                }
            }
        }

        for id in js_cancels {
            self.host.cancel_js_dialog(id);
            changed = true;
        }
        for req in js_reqs {
            changed = true;
            if self.cli.verify || rune::is_headless() {
                if let Some(rt) = self.host.runtime() {
                    let _ = rt.resolve_js_dialog(
                        req.id,
                        JsDialogDecision::Accept {
                            prompt_input: Some("verified".into()),
                        },
                    );
                }
            } else {
                self.host.enqueue_js_dialog(req);
            }
        }

        for req in dl_reqs {
            changed = true;
            let block = policy.download_mode == hooks::DownloadHookMode::BlockAll
                || is_dangerous_download(&req.suggested_name);
            if block {
                self.shared.log(
                    EventCategory::Policy,
                    "DOWNLOAD_DENY",
                    &req.suggested_name,
                    "Blocked by download policy / dangerous extension rule",
                );
                if let Some(rt) = self.host.runtime() {
                    let _ = rt.cancel_download(req.id);
                }
                continue;
            }
            self.download_seq = self.download_seq.saturating_add(1);
            let dir = std::env::temp_dir().join("cef-rs-rune-playground-downloads");
            let _ = std::fs::create_dir_all(&dir);
            let clean = sanitize_download_filename(&req.suggested_name);
            let candidate = unique_download_path(&dir, self.download_seq, &clean);
            match validate_download_destination(&candidate, &[]) {
                Ok(dest) => {
                    self.shared.log(
                        EventCategory::Policy,
                        "DOWNLOAD_ALLOW",
                        &clean,
                        dest.display().to_string(),
                    );
                    if let Some(rt) = self.host.runtime() {
                        let _ = rt.confirm_download(req.id, dest);
                    }
                }
                Err(err) => {
                    self.shared.log(
                        EventCategory::Policy,
                        "DOWNLOAD_ERR",
                        &clean,
                        format!("{err:?}"),
                    );
                    if let Some(rt) = self.host.runtime() {
                        let _ = rt.cancel_download(req.id);
                    }
                }
            }
        }

        for prog in dl_progs {
            changed = true;
            if prog.state == cef_rs_rune::host_capabilities::DownloadState::Complete {
                self.shared.log(
                    EventCategory::Policy,
                    "DOWNLOAD_DONE",
                    format!("{} B", prog.received_bytes),
                    prog.full_path
                        .as_ref()
                        .map_or_else(String::new, |p| p.display().to_string()),
                );
            }
        }

        for popup in popups {
            changed = true;
            let _ = self.host.open_tab(popup.target_url);
        }

        for req in auths {
            changed = true;
            if let Some(rt) = self.host.runtime() {
                let _ = rt.resolve_auth(req.id, demo_auth_decision(policy.auth_mode));
            }
        }

        for req in perms {
            changed = true;
            if let Some(rt) = self.host.runtime() {
                let _ =
                    rt.resolve_permission(req.id, demo_permission_decision(policy.permission_mode));
            }
        }

        for req in cert_errs {
            changed = true;
            if let Some(rt) = self.host.runtime() {
                let _ = rt.resolve_certificate(req.id, CertificateDecision::Cancel);
            }
        }

        for req in client_certs {
            changed = true;
            if let Some(rt) = self.host.runtime() {
                let _ = rt.resolve_certificate(req.id, CertificateDecision::Cancel);
            }
        }

        changed
    }

    fn step_automation(&mut self, tx: &mut Tx) {
        if self.finished {
            return;
        }
        if let Some(smoke_ms) = self.cli.smoke_ms
            && !self.cli.verify
        {
            tx.wake_after(Duration::from_millis(32));
            if let Some(tab) = self.host.active_tab()
                && !tab.view.ux().is_loading
                && !tab.view.ux().address.is_empty()
                && self.started_at.elapsed() >= Duration::from_millis(800)
            {
                println!("PLAYGROUND_SMOKE_OK url={}", tab.view.ux().address);
                PLAYGROUND_EXIT_CODE.store(0, Ordering::Release);
                self.finished = true;
                self.host.begin_shutdown(tx);
                return;
            }
            if self.started_at.elapsed() >= Duration::from_millis(smoke_ms) {
                eprintln!("PLAYGROUND_SMOKE_FAIL=timeout");
                PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                self.finished = true;
                self.host.begin_shutdown(tx);
            }
            return;
        }

        if !self.cli.verify {
            return;
        }
        tx.wake_after(Duration::from_millis(32));
        if self.started_at.elapsed() >= Duration::from_secs(30) {
            eprintln!("PLAYGROUND_VERIFY_FAIL=timeout at {:?}", self.verify_stage);
            PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
            self.finished = true;
            self.host.begin_shutdown(tx);
            return;
        }

        match self.verify_stage {
            VerifyStage::WaitDashboard => {
                if let Some(tab) = self.host.active_tab() {
                    let ux = tab.view.ux();
                    let painted = match &tab.view {
                        cef_rs_rune::CefHostView::Osr(_) => {
                            tab.view.surface_stats().is_some_and(|st| {
                                st.gpu_frames_pushed + st.software_frames_pushed >= 1
                            })
                        }
                        cef_rs_rune::CefHostView::Native(_) => true,
                    };
                    if painted && !ux.is_loading && ux.address.starts_with(self.server.base_url()) {
                        self.verify_stage = VerifyStage::RunJsSuite;
                    }
                }
            }
            VerifyStage::RunJsSuite => {
                if let Some(tab) = self.host.active_tab() {
                    let script = r#"
                        (() => {
                            if (window.__pgVerifyStarted) return 'ALREADY';
                            window.__pgVerifyStarted = true;
                            (async () => {
                                const echo = await testEchoHeaders();
                                const blocked = await testBlockedUrl();
                                const mock = await testMockApi();
                                const filtered = await testResponseFilter();
                                const upBlocked = await uploadJson('secret');
                                const upOk = await uploadJson('safe');
                                const cookies = await testCookies();
                                const auth = await testAuth();
                                const ping = await testJsbPing();
                                const pm = await testPostMessage();
                                const checks = {
                                    headerInject: Boolean(echo && echo.headers && echo.headers['x-playground-hook'] === 'active'),
                                    urlBlock: Boolean(blocked && blocked.blocked === true),
                                    mockApi: Boolean(mock && mock.source === 'rust-mock-interceptor'),
                                    responseFilter: Boolean(typeof filtered === 'string' && filtered.includes('[REDACTED_BY_HOST_FILTER]') && !filtered.includes('RAW_SENSITIVE_MARKER')),
                                    uploadBlock: Boolean(upBlocked && upBlocked.status === 403 && upBlocked.body && upBlocked.body.blocked === true),
                                    uploadAllow: Boolean(upOk && upOk.status === 200 && upOk.body && upOk.body.source === 'real-server'),
                                    cookieFilter: Boolean(cookies && String(cookies.documentCookie).includes('session_ok=playground') && !String(cookies.documentCookie).includes('blocked_tracker') && String(cookies.secondRequestCookieHeader).includes('session_ok=playground') && !String(cookies.secondRequestCookieHeader).includes('blocked_tracker')),
                                    httpAuth: Boolean(auth && auth.status === 200 && auth.body && auth.body.authenticated === true),
                                    jsbPing: Boolean(ping && ping.ok === true && ping.echo === 'hello-from-web'),
                                    postMessage: Boolean(pm && pm.ack === true),
                                };
                                checks.allOk = Object.values(checks).every(Boolean);
                                window.__pgVerifyResult = checks;
                            })().catch((e) => {
                                window.__pgVerifyResult = { allOk: false, error: String(e) };
                            });
                            return 'STARTED';
                        })()
                    "#;
                    self.verify_eval = Some(tab.view.evaluate_script_async(
                        script,
                        JsFrameScope::MainFrame,
                        Some(Duration::from_secs(8)),
                    ));
                    self.verify_stage = VerifyStage::WaitJsSuite;
                }
            }
            VerifyStage::WaitJsSuite => {
                if let Some(fut) = self.verify_eval.as_mut() {
                    if let Some(res) = fut.try_take() {
                        self.verify_eval = None;
                        match res {
                            Ok(Some(raw)) if raw.contains("allOk") => {
                                let outer = parse_json(&raw);
                                let parsed = match outer {
                                    Ok(JsonVal::Str(inner)) => parse_json(&inner),
                                    other => other,
                                };
                                match parsed {
                                    Ok(val)
                                        if val.obj_get("allOk").and_then(JsonVal::as_bool)
                                            == Some(true) =>
                                    {
                                        println!("PLAYGROUND_VERIFY_JS={}", val.to_json_string());
                                        let nav_url =
                                            format!("{}/forbidden-nav", self.server.base_url());
                                        match self.host.open_tab(nav_url) {
                                            Ok(tid) => {
                                                self.verify_nav_tab = Some(tid);
                                                self.verify_nav_started = Some(Instant::now());
                                                self.verify_stage = VerifyStage::CheckForbiddenNav;
                                            }
                                            Err(err) => {
                                                eprintln!("PLAYGROUND_VERIFY_FAIL=open_tab {err}");
                                                PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                                                self.finished = true;
                                                self.host.begin_shutdown(tx);
                                            }
                                        }
                                    }
                                    Ok(val) => {
                                        eprintln!(
                                            "PLAYGROUND_VERIFY_FAIL=checks failed: {}",
                                            val.to_json_string()
                                        );
                                        PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                                        self.finished = true;
                                        self.host.begin_shutdown(tx);
                                    }
                                    Err(err) => {
                                        eprintln!("PLAYGROUND_VERIFY_FAIL=parse {err} raw={raw}");
                                        PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                                        self.finished = true;
                                        self.host.begin_shutdown(tx);
                                    }
                                }
                            }
                            Ok(_) => {
                                if let Some(tab) = self.host.active_tab() {
                                    self.verify_eval = Some(tab.view.evaluate_script_async(
                                        "window.__pgVerifyResult ? JSON.stringify(window.__pgVerifyResult) : null",
                                        JsFrameScope::MainFrame,
                                        Some(Duration::from_secs(4)),
                                    ));
                                }
                            }
                            Err(err) => {
                                eprintln!("PLAYGROUND_VERIFY_FAIL=eval error {err:?}");
                                PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                                self.finished = true;
                                self.host.begin_shutdown(tx);
                            }
                        }
                    }
                } else if let Some(tab) = self.host.active_tab() {
                    self.verify_eval = Some(tab.view.evaluate_script_async(
                        "window.__pgVerifyResult ? JSON.stringify(window.__pgVerifyResult) : null",
                        JsFrameScope::MainFrame,
                        Some(Duration::from_secs(4)),
                    ));
                }
            }
            VerifyStage::CheckForbiddenNav => {
                if self.shared.counters.navs_blocked.load(Ordering::Relaxed) >= 1 {
                    println!(
                        "PLAYGROUND_VERIFY_OK navs_blocked={} requests_seen={} uploads_blocked={}",
                        self.shared.counters.navs_blocked.load(Ordering::Relaxed),
                        self.shared.counters.requests_seen.load(Ordering::Relaxed),
                        self.shared.counters.uploads_blocked.load(Ordering::Relaxed),
                    );
                    self.verify_stage = VerifyStage::Done;
                    PLAYGROUND_EXIT_CODE.store(0, Ordering::Release);
                    self.finished = true;
                    self.host.begin_shutdown(tx);
                } else if self
                    .verify_nav_started
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(5))
                {
                    eprintln!(
                        "PLAYGROUND_VERIFY_FAIL=NavigationFilter did not block /forbidden-nav"
                    );
                    PLAYGROUND_EXIT_CODE.store(1, Ordering::Release);
                    self.finished = true;
                    self.host.begin_shutdown(tx);
                }
            }
            VerifyStage::Done => {}
        }
    }
}

impl CefHostState for PlaygroundApp {
    fn cef_host(&self) -> &CefRuneHost {
        &self.host
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        &mut self.host
    }

    fn on_cef_poll(&mut self, _dt: f64, tx: &mut Tx) -> bool {
        let mut changed = self.drain_playground_queues(tx);

        if let Some(fut) = self.pending_eval.as_mut()
            && let Some(res) = fut.try_take()
        {
            self.pending_eval = None;
            self.js_eval_output = match res {
                Ok(Some(v)) => v,
                Ok(None) => "<null>".into(),
                Err(e) => format!("Eval error: {e:?}"),
            };
            changed = true;
        }
        if self.pending_eval.is_some() {
            tx.wake_after(Duration::from_millis(16));
        }

        if let Some(tab) = self.host.active_tab() {
            let addr = tab.view.ux().address;
            if !addr.is_empty() && addr != self.last_synced_url {
                self.last_synced_url = addr.clone();
                self.url_edit = TextEdit::new(&addr);
                changed = true;
            }
        }

        self.step_automation(tx);
        changed
    }
}

fn view(s: &PlaygroundApp, _cx: &mut Cx<PlaygroundApp>) -> El {
    ui::render_app(s)
}

fn main() -> ExitCode {
    PLAYGROUND_EXIT_CODE.store(0, Ordering::Release);
    let cli = PlaygroundCli::parse();
    build_cef_app(
        "cef-rs-rune Event-Binding Playground",
        (1380.0, 860.0),
        move || PlaygroundApp::new(cli),
        view,
    )
    .run();

    let code = PLAYGROUND_EXIT_CODE.load(Ordering::Acquire).clamp(0, 255) as u8;
    ExitCode::from(code)
}
