//! Full multi-tab desktop browser demo hosting `cef-rs-rune` inside Rune.

mod cli;
mod fixture;
mod ui;

use std::{
    num::NonZeroUsize,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::{Duration, Instant},
};

use cef_rs_rune::{
    AsyncOpError, AsyncOpFuture, CefRuneBrowser, ContextMenuConfig, ContextMenuMode,
    RuneNativeCefBrowser, RuneUiDispatcher, Runtime, ShutdownStatus, ShutdownTicket, adapter_luid,
    contracts::{
        BrowserConfig, BrowserId, BrowserOptions, BrowserSurfaceMode, NativeChildHwndConfig,
        PixelRect, ProfileStorage, RenderPreference, RuntimeConfig, RuntimeFiles,
        SharedTextureExportMode, ThreadMode, TrustedContentPolicy, Viewport,
    },
    core::menu::MenuLimits,
    core::outbound_drag::OutboundDragPolicy,
    install_win32_dpi_drag_guard, install_win32_ole_drag,
    js_bridge::JsFrameScope,
    menu_context::MenuContextLimits,
    ports::{
        BrowserEventEnvelope, BrowserEventSink, CloseMode, FrameSink, OwnedFrame, PublishResult,
    },
    uninstall_win32_ole_drag, window_hwnd,
};
use rune::{
    App, AppSpec, CloseResponse, CpuFirst, Cx, El, Ime, TextEdit, TextStyle, Tx, Waker, col, row,
    text,
};

use crate::{
    cli::CliOptions,
    fixture::default_fixture_data_url,
    ui::{
        BG_BAR, BG_HUD, BG_ROOT, BG_TAB_ACTIVE, BORDER_SUBTLE, FG_MUTED, FG_TEXT, TabView,
        backend_name, render_find_input, render_hud_overlay, render_url_input, toolbar_button,
    },
};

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

struct TabEntry {
    id: u64,
    browser_id: BrowserId,
    view: TabView,
}

static SMOKE_EXIT_CODE: AtomicI32 = AtomicI32::new(0);

struct AppState {
    cli: CliOptions,
    waker: Option<Waker>,
    dispatcher: Arc<RuneUiDispatcher>,
    window_hwnd: Option<NonZeroUsize>,
    adapter_luid: Option<(i32, u32)>,
    window_scale: f32,
    viewport_dip: Option<[f32; 4]>,
    runtime: Option<Runtime>,
    shutdown_ticket: Option<ShutdownTicket>,
    tabs: Vec<TabEntry>,
    active_tab: usize,
    next_tab_id: u64,
    url_edit: TextEdit,
    last_synced_url: String,
    find_open: bool,
    find_edit: TextEdit,
    status_note: String,
    start_instant: Option<Instant>,
    pending_initial_url: Option<String>,
    smoke_eval: Option<AsyncOpFuture<Option<String>>>,
    smoke_finished: bool,
    headless_started: bool,
    shot_seq: u64,
    last_shot_bytes: Option<usize>,
    pending_shot: Option<AsyncOpFuture<Vec<u8>>>,
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.shutdown_sync();
    }
}

impl AppState {
    fn new(cli: CliOptions) -> Self {
        let dispatcher = RuneUiDispatcher::new(None);
        let initial = cli
            .initial_url
            .clone()
            .unwrap_or_else(default_fixture_data_url);
        let label = if cli.initial_url.is_some() {
            initial.as_str()
        } else {
            "about:rune-demo"
        };
        Self {
            cli,
            waker: None,
            dispatcher,
            window_hwnd: None,
            adapter_luid: None,
            window_scale: 1.0,
            viewport_dip: None,
            runtime: None,
            shutdown_ticket: None,
            tabs: Vec::new(),
            active_tab: 0,
            next_tab_id: 1,
            url_edit: TextEdit::new(label),
            last_synced_url: initial,
            find_open: false,
            find_edit: TextEdit::new(""),
            status_note: "Starting CEF...".to_owned(),
            start_instant: None,
            pending_initial_url: None,
            smoke_eval: None,
            smoke_finished: false,
            headless_started: false,
            shot_seq: 0,
            last_shot_bytes: None,
            pending_shot: None,
        }
    }

    fn active_tab(&self) -> Option<&TabEntry> {
        self.tabs.get(self.active_tab)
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
        for tab in &self.tabs {
            if let TabView::Osr(b) = &tab.view {
                b.set_owner_hwnd(hwnd);
            }
        }
        if self.runtime.is_some() {
            return;
        }

        let exe_path = match std::env::current_exe() {
            Ok(p) => p,
            Err(err) => {
                self.fail_startup(format!("current_exe failed: {err}"), tx);
                return;
            }
        };
        let bundle_dir = exe_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        let helper_exe = bundle_dir.join("cef-rs-helper.exe");
        let cache_dir =
            std::env::temp_dir().join(format!("cef-rs-rune-cache-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&cache_dir);

        let content_policy = if self.cli.initial_url.is_some() {
            TrustedContentPolicy::allow_all_http_https(true)
        } else {
            TrustedContentPolicy {
                allowed_origins: Vec::new(),
                allow_embedded_data: true,
            }
        };

        let mut builder = RuntimeConfig::builder()
            .thread_mode(self.cli.thread_mode)
            .files(RuntimeFiles {
                directory: bundle_dir,
                helper_executable: helper_exe,
            })
            .root_cache_path(cache_dir)
            .default_profile(ProfileStorage::Memory)
            .content_policy(content_policy)
            .windowless_rendering_enabled(!self.cli.native_hwnd);

        if let Some((high, low)) = luid {
            builder = builder.target_adapter_luid(high, low);
        }

        let config = match builder.build() {
            Ok(cfg) => cfg,
            Err(err) => {
                self.fail_startup(format!("RuntimeConfig invalid: {err}"), tx);
                return;
            }
        };

        let services = cef_rs_rune::RuntimeServices {
            events: Arc::new(NoopEventSink),
            frames: Arc::new(NoopFrameSink),
            ui: self.dispatcher.clone(),
        };

        match Runtime::start(config, services) {
            Ok(rt) => {
                let _ = rt.configure_devtools(NonZeroUsize::new(4).expect("non-zero"));
                if !self.cli.native_hwnd && self.cli.context_menu_mode != ContextMenuMode::CefNative
                {
                    let _ = rt.configure_context_menus(ContextMenuConfig {
                        capacity: NonZeroUsize::new(8).expect("non-zero"),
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
                self.runtime = Some(rt);
                self.start_instant = Some(Instant::now());
                let initial_url = self
                    .cli
                    .initial_url
                    .clone()
                    .unwrap_or_else(default_fixture_data_url);
                self.pending_initial_url = Some(initial_url);
                self.status_note = "Initializing CEF context...".to_owned();
                tx.wake_after(Duration::from_millis(16));
            }
            Err(err) => {
                self.fail_startup(format!("Runtime::start failed: {err:?}"), tx);
            }
        }
    }

    fn fail_startup(&mut self, msg: String, tx: &mut Tx) {
        self.status_note = msg.clone();
        if self.cli.smoke_ms.is_some() && !self.smoke_finished {
            self.smoke_finished = true;
            eprintln!("RUNE_SMOKE_FAIL={msg}");
            SMOKE_EXIT_CODE.store(1, Ordering::Release);
            tx.close_window();
        }
    }

    fn open_tab(&mut self, url: String) {
        let Some(rt) = self.runtime.as_mut() else {
            return;
        };
        let accelerated = !self.cli.native_hwnd
            && self.cli.render_preference != RenderPreference::SoftwareRequired;
        let mut options = BrowserOptions::default()
            .with_accelerated_osr(accelerated)
            .with_shared_texture_export(SharedTextureExportMode::D3d12NamedFence)
            .with_headless_cdp(self.cli.native_hwnd)
            .with_outbound_drag_policy(OutboundDragPolicy::AllowAsync);

        let scale = self.window_scale.max(0.5);
        let (vp_x_dip, vp_y_dip, vp_w_dip, vp_h_dip) = match self.viewport_dip {
            Some([rx, ry, rw, rh]) if rw >= 1.0 && rh >= 1.0 => (rx, ry, rw, rh),
            _ => (0.0, 78.0, 1280.0, 700.0),
        };
        let initial_viewport = Viewport {
            width: vp_w_dip.round().max(1.0) as i32,
            height: vp_h_dip.round().max(1.0) as i32,
            scale,
        };

        if let Some(hwnd) = self.window_hwnd {
            if self.cli.native_hwnd {
                options = options.with_surface_mode(BrowserSurfaceMode::NativeChildHwnd(
                    NativeChildHwndConfig {
                        parent_hwnd: hwnd,
                        initial_bounds: PixelRect {
                            x: (vp_x_dip * scale).round() as i32,
                            y: (vp_y_dip * scale).round() as i32,
                            width: (vp_w_dip * scale).round().max(1.0) as u32,
                            height: (vp_h_dip * scale).round().max(1.0) as u32,
                        },
                        activate_on_creation: true,
                    },
                ));
            } else {
                options.parent_hwnd = Some(hwnd);
            }
        }

        let cfg = BrowserConfig {
            initial_url: url,
            profile: None,
            render_preference: self.cli.render_preference,
            viewport: initial_viewport,
            options,
        };

        let handle = match rt.create_browser(cfg) {
            Ok(h) => h,
            Err(err) => {
                self.status_note = format!("create_browser error: {err:?}");
                return;
            }
        };
        let attachment = match rt.attach_browser(&handle) {
            Ok(att) => att,
            Err(err) => {
                self.status_note = format!("attach_browser error: {err:?}");
                return;
            }
        };
        let browser_id = attachment.browser();
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;

        let view = if self.cli.native_hwnd {
            let Some(hwnd) = self.window_hwnd else {
                return;
            };
            match RuneNativeCefBrowser::new(attachment, hwnd, 1) {
                Ok(n) => TabView::Native(n),
                Err(err) => {
                    self.status_note = format!("NativeSlot error: {err:?}");
                    return;
                }
            }
        } else {
            let b = CefRuneBrowser::new(attachment, 1, self.cli.context_menu_mode);
            b.set_owner_hwnd(self.window_hwnd);
            if let Some(waker) = &self.waker {
                b.bind_waker(waker.clone());
            }
            let _ = b.bind_context_menu(rt);
            TabView::Osr(b)
        };

        for t in &self.tabs {
            if let TabView::Native(n) = &t.view {
                n.set_visible(false);
            }
        }
        self.tabs.push(TabEntry {
            id: tab_id,
            browser_id,
            view,
        });
        self.active_tab = self.tabs.len() - 1;
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.active_tab = index;
        for (idx, t) in self.tabs.iter().enumerate() {
            let vis = idx == index;
            match &t.view {
                TabView::Osr(b) => {
                    let _ = b.set_visible(vis);
                }
                TabView::Native(n) => {
                    n.set_visible(vis);
                }
            }
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || self.tabs.len() <= 1 {
            return;
        }
        let tab = self.tabs.remove(index);
        match tab.view {
            TabView::Osr(b) => {
                let _ = b.request_close(CloseMode::Graceful);
            }
            TabView::Native(n) => {
                let _ = n.request_close(CloseMode::Graceful);
            }
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len().saturating_sub(1);
        }
        self.switch_tab(self.active_tab);
    }

    fn begin_shutdown(&mut self, tx: &mut Tx) {
        if self.shutdown_ticket.is_some() || self.runtime.is_none() {
            return;
        }
        for tab in &self.tabs {
            match &tab.view {
                TabView::Osr(b) => {
                    let _ = b.request_close(CloseMode::Graceful);
                }
                TabView::Native(n) => {
                    let _ = n.request_close(CloseMode::Graceful);
                }
            }
        }
        if let Some(rt) = self.runtime.as_mut() {
            let ticket =
                rt.request_shutdown(CloseMode::Graceful, Instant::now() + Duration::from_secs(5));
            self.shutdown_ticket = Some(ticket);
            self.status_note = "Shutting down CEF...".to_owned();
        }
        tx.wake_after(Duration::from_millis(16));
    }

    fn shutdown_sync(&mut self) {
        if self.runtime.is_none() {
            self.tabs.clear();
            return;
        }
        for tab in &self.tabs {
            match &tab.view {
                TabView::Osr(b) => b.retire(),
                TabView::Native(n) => n.retire(),
            }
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

fn on_setup(s: &mut AppState, waker: Waker) {
    s.waker = Some(waker.clone());
    s.dispatcher.bind_waker(waker);
}

fn on_poll(s: &mut AppState, _dt: f64, tx: &mut Tx) -> bool {
    let mut changed = s.dispatcher.take_dirty();

    if rune::is_headless()
        && !s.headless_started
        && s.runtime.is_none()
        && s.shutdown_ticket.is_none()
    {
        s.headless_started = true;
        s.on_window_ready(None, adapter_luid(), tx.scale().max(0.5), tx);
        changed = true;
    }

    if let Some(rt) = s.runtime.as_mut() {
        if s.cli.thread_mode == ThreadMode::Integrated {
            let _ = rt.pump();
            tx.wake_after(Duration::from_millis(8));
        }

        if let Some(ticket) = s.shutdown_ticket.as_ref() {
            match rt.poll_shutdown(ticket) {
                ShutdownStatus::Ready | ShutdownStatus::Stopped => {
                    let _ = rt.finish_shutdown();
                    s.shutdown_ticket = None;
                    s.runtime = None;
                    tx.close_window();
                    return true;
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

    if s.runtime.as_ref().is_some_and(Runtime::is_ready)
        && let Some(url) = s.pending_initial_url.take()
    {
        s.open_tab(url);
        s.status_note = "Ready".to_owned();
        changed = true;
    } else if s.pending_initial_url.is_some() && s.runtime.is_some() {
        tx.wake_after(Duration::from_millis(16));
    }

    let active_idx = s.active_tab;
    for (idx, tab) in s.tabs.iter().enumerate() {
        let is_active = idx == active_idx;
        let summary = match &tab.view {
            TabView::Osr(b) => b.poll::<AppState>(is_active.then_some(&mut *tx)),
            TabView::Native(n) => n.poll(),
        };
        if summary.frame_updated || summary.ux_changed {
            changed = true;
        }
    }

    if let Some(active) = s.active_tab() {
        let ux = active.view.ux();
        if !ux.address.is_empty() && ux.address != s.last_synced_url {
            s.last_synced_url = ux.address.clone();
            if !ux.address.starts_with("data:") {
                s.url_edit = TextEdit::new(&ux.address);
                changed = true;
            }
        }
    }

    if let Some(fut) = s.pending_shot.as_mut()
        && let Some(res) = fut.try_take()
    {
        s.pending_shot = None;
        match res {
            Ok(bytes) => {
                s.shot_seq += 1;
                let out_path = s.cli.shot_out.clone().unwrap_or_else(|| {
                    std::env::temp_dir().join(format!(
                        "cef-rs-rune-shot-{}-{}.png",
                        std::process::id(),
                        s.shot_seq
                    ))
                });
                if let Some(parent) = out_path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&out_path, &bytes) {
                    Ok(()) => {
                        s.last_shot_bytes = Some(bytes.len());
                        let name = out_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("shot.png");
                        s.status_note = format!("Saved PNG ({} B): {name}", bytes.len());
                        println!(
                            "RUNE_DEMO_SHOT_SAVED={} bytes={}",
                            out_path.display(),
                            bytes.len()
                        );
                    }
                    Err(err) => {
                        s.status_note = format!("Screenshot save failed: {err}");
                    }
                }
            }
            Err(err) => {
                s.status_note = format!("Screenshot failed: {err:?}");
            }
        }
        changed = true;
    }
    if s.pending_shot.is_some() {
        tx.wake_after(Duration::from_millis(16));
    }

    // Smoke test driver
    if let Some(smoke_ms) = s.cli.smoke_ms
        && !s.smoke_finished
        && s.shutdown_ticket.is_none()
    {
        tx.wake_after(Duration::from_millis(32));
        if let Some((active_browser_id, active_view)) =
            s.active_tab().map(|t| (t.browser_id, t.view.clone()))
        {
            let ux = active_view.ux();
            let frame_ready = match &active_view {
                TabView::Osr(b) => {
                    let st = b.surface_stats();
                    match s.cli.render_preference {
                        RenderPreference::D3d11Required => st.gpu_frames_pushed >= 1,
                        RenderPreference::SoftwareRequired => st.software_frames_pushed >= 1,
                        RenderPreference::Auto => {
                            st.gpu_frames_pushed + st.software_frames_pushed >= 1
                        }
                    }
                }
                TabView::Native(_) => !ux.is_loading && !ux.address.is_empty(),
            };

            if frame_ready && !ux.is_loading && s.smoke_eval.is_none() {
                let fut = match &active_view {
                    TabView::Osr(b) => b.evaluate_script_async(
                        "1 + 1",
                        JsFrameScope::MainFrame,
                        Some(Duration::from_secs(4)),
                    ),
                    TabView::Native(n) => n.evaluate_script_async(
                        "1 + 1",
                        JsFrameScope::MainFrame,
                        Some(Duration::from_secs(4)),
                    ),
                };
                s.smoke_eval = Some(fut);
            }

            if let Some(eval_fut) = s.smoke_eval.as_mut()
                && let Some(eval_res) = eval_fut.try_take()
            {
                s.smoke_eval = None;
                s.smoke_finished = true;
                match eval_res {
                    Ok(Some(val)) => {
                        let (gpu_frames, sw_frames, last_err, observed) = match &active_view {
                            TabView::Osr(b) => {
                                let st = b.surface_stats();
                                (
                                    st.gpu_frames_pushed,
                                    st.software_frames_pushed,
                                    st.last_error,
                                    st.observed_backend,
                                )
                            }
                            TabView::Native(_) => (0, 0, None, None),
                        };
                        let maps = s
                            .runtime
                            .as_ref()
                            .and_then(|rt| rt.frame_capture_diagnostics(active_browser_id).ok())
                            .map_or(0, |d| d.maps);
                        let bname =
                            backend_name(s.cli.native_hwnd, observed, s.cli.render_preference);

                        println!("RUNE_SMOKE_BACKEND={bname}");
                        println!("RUNE_SMOKE_GPU_FRAMES={gpu_frames}");
                        println!("RUNE_SMOKE_SW_FRAMES={sw_frames}");
                        println!("RUNE_SMOKE_MAPS={maps}");
                        println!("RUNE_SMOKE_EVAL={val}");

                        let fail_reason = if let Some(err) = last_err {
                            Some(format!("NativeSurface error: {err}"))
                        } else if s.cli.render_preference == RenderPreference::D3d11Required
                            && (gpu_frames == 0 || maps > 0)
                        {
                            Some(format!(
                                "D3d11 constraint failed: gpu={gpu_frames} maps={maps}"
                            ))
                        } else if val != "2" {
                            Some(format!("unexpected eval result: {val}"))
                        } else {
                            None
                        };

                        if let Some(reason) = fail_reason {
                            eprintln!("RUNE_SMOKE_FAIL={reason}");
                            SMOKE_EXIT_CODE.store(1, Ordering::Release);
                        } else {
                            println!("RUNE_SMOKE_OK");
                            SMOKE_EXIT_CODE.store(0, Ordering::Release);
                        }
                    }
                    Ok(None) | Err(AsyncOpError::Closed) => {
                        eprintln!("RUNE_SMOKE_FAIL=eval returned empty or closed");
                        SMOKE_EXIT_CODE.store(1, Ordering::Release);
                    }
                    Err(err) => {
                        eprintln!("RUNE_SMOKE_FAIL=eval error: {err:?}");
                        SMOKE_EXIT_CODE.store(1, Ordering::Release);
                    }
                }
                s.begin_shutdown(tx);
                return true;
            }
        }

        if let Some(started) = s.start_instant
            && started.elapsed() >= Duration::from_millis(smoke_ms)
        {
            s.smoke_finished = true;
            eprintln!("RUNE_SMOKE_FAIL=timeout after {smoke_ms}ms");
            SMOKE_EXIT_CODE.store(1, Ordering::Release);
            s.begin_shutdown(tx);
            return true;
        }
    }

    changed
}

fn on_ime(s: &mut AppState, ime: &Ime, _tx: &mut Tx) -> bool {
    if let Some(TabEntry {
        view: TabView::Osr(b),
        ..
    }) = s.active_tab()
    {
        return b.handle_ime(ime);
    }
    false
}

fn on_focus(_s: &mut AppState, _focused: bool, _tx: &mut Tx) {}

fn on_visibility(s: &mut AppState, visible: bool, _tx: &mut Tx) {
    if let Some(tab) = s.active_tab() {
        match &tab.view {
            TabView::Osr(b) => {
                let _ = b.set_visible(visible);
            }
            TabView::Native(n) => {
                n.set_visible(visible);
            }
        }
    }
}

fn on_close_request(s: &mut AppState, tx: &mut Tx) -> CloseResponse {
    if s.runtime.is_none() {
        CloseResponse::Close
    } else {
        s.begin_shutdown(tx);
        CloseResponse::Defer
    }
}

fn on_quit(s: &mut AppState, _tx: &mut Tx) {
    s.shutdown_sync();
}

fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let active = s.active_tab();
    let ux = active.map(|t| t.view.ux()).unwrap_or_default();
    let can_go_back = ux.can_go_back;
    let can_go_forward = ux.can_go_forward;
    let zoom_pct = ux.zoom_percent();

    let (gpu_frames, sw_frames, observed) = match active.map(|t| &t.view) {
        Some(TabView::Osr(b)) => {
            let st = b.surface_stats();
            (
                st.gpu_frames_pushed,
                st.software_frames_pushed,
                st.observed_backend,
            )
        }
        _ => (0, 0, None),
    };
    let maps = active
        .and_then(|t| {
            s.runtime
                .as_ref()
                .and_then(|rt| rt.frame_capture_diagnostics(t.browser_id).ok())
        })
        .map_or(0, |d| d.maps);
    let bname = backend_name(s.cli.native_hwnd, observed, s.cli.render_preference);

    // 1. Tab Strip
    let mut tab_strip = row()
        .key("tab-strip")
        .w_full()
        .h(36.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(BG_ROOT);

    for (idx, tab) in s.tabs.iter().enumerate() {
        let active_tab = idx == s.active_tab;
        let bg = if active_tab { BG_TAB_ACTIVE } else { BG_BAR };
        let title_str = {
            let t = tab.view.ux().title;
            if t.is_empty() {
                format!("Tab {}", tab.id)
            } else {
                t.chars().take(22).collect()
            }
        };
        let mut chip = row()
            .key(format!("tab-{}", tab.id))
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .radius(6.0)
            .fill(bg)
            .center_y()
            .child(
                text(title_str)
                    .font(TextStyle::new(12.0, 500.0))
                    .color(FG_TEXT),
            )
            .on_press(move |s: &mut AppState| s.switch_tab(idx));
        if s.tabs.len() > 1 {
            chip = chip.child(
                text("x")
                    .font(TextStyle::new(12.0, 500.0))
                    .color(FG_MUTED)
                    .on_press(move |s: &mut AppState| s.close_tab(idx)),
            );
        }
        tab_strip = tab_strip.child(chip);
    }
    tab_strip = tab_strip.child(toolbar_button(
        "new-tab",
        "+",
        s.runtime.is_some(),
        |s: &mut AppState, _tx| {
            s.open_tab(default_fixture_data_url());
        },
    ));

    // 2. Navigation & Action Toolbar
    let toolbar = row()
        .key("toolbar")
        .w_full()
        .h(42.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(BG_BAR)
        .border(1.0, BORDER_SUBTLE)
        .child(toolbar_button(
            "back",
            "<",
            can_go_back,
            |s: &mut AppState, _| {
                if let Some(t) = s.active_tab() {
                    match &t.view {
                        TabView::Osr(b) => {
                            let _ = b.go_back();
                        }
                        TabView::Native(n) => {
                            let _ = n.go_back();
                        }
                    }
                }
            },
        ))
        .child(toolbar_button(
            "fwd",
            ">",
            can_go_forward,
            |s: &mut AppState, _| {
                if let Some(t) = s.active_tab() {
                    match &t.view {
                        TabView::Osr(b) => {
                            let _ = b.go_forward();
                        }
                        TabView::Native(n) => {
                            let _ = n.go_forward();
                        }
                    }
                }
            },
        ))
        .child(toolbar_button(
            "reload",
            "Reload",
            s.runtime.is_some(),
            |s: &mut AppState, _| {
                if let Some(t) = s.active_tab() {
                    match &t.view {
                        TabView::Osr(b) => {
                            let _ = b.reload();
                        }
                        TabView::Native(n) => {
                            let _ = n.reload();
                        }
                    }
                }
            },
        ))
        .child(render_url_input::<AppState>(
            &s.url_edit,
            |s| &mut s.url_edit,
            |s, _| navigate_url_bar(s),
        ))
        .child(toolbar_button(
            "go",
            "Go",
            s.runtime.is_some(),
            |s: &mut AppState, _| {
                navigate_url_bar(s);
            },
        ))
        .child(toolbar_button(
            "zoom-out",
            "-",
            !s.cli.native_hwnd,
            |s: &mut AppState, _| {
                if let Some(TabEntry {
                    view: TabView::Osr(b),
                    ..
                }) = s.active_tab()
                {
                    let _ = b.step_zoom(-1);
                }
            },
        ))
        .child(toolbar_button(
            "zoom-reset",
            format!("{zoom_pct}%"),
            !s.cli.native_hwnd,
            |s: &mut AppState, _| {
                if let Some(TabEntry {
                    view: TabView::Osr(b),
                    ..
                }) = s.active_tab()
                {
                    let _ = b.reset_zoom();
                }
            },
        ))
        .child(toolbar_button(
            "zoom-in",
            "+",
            !s.cli.native_hwnd,
            |s: &mut AppState, _| {
                if let Some(TabEntry {
                    view: TabView::Osr(b),
                    ..
                }) = s.active_tab()
                {
                    let _ = b.step_zoom(1);
                }
            },
        ))
        .child(toolbar_button(
            "find-toggle",
            "Find",
            s.runtime.is_some(),
            |s: &mut AppState, _| {
                s.find_open = !s.find_open;
                if !s.find_open
                    && let (
                        Some(rt),
                        Some(TabEntry {
                            view: TabView::Osr(b),
                            ..
                        }),
                    ) = (&s.runtime, s.active_tab())
                {
                    let _ = b.stop_finding(rt, true);
                }
            },
        ))
        .child(toolbar_button(
            "devtools",
            "DevTools",
            s.runtime.is_some(),
            |s: &mut AppState, _| {
                if let (
                    Some(rt),
                    Some(TabEntry {
                        view: TabView::Osr(b),
                        ..
                    }),
                ) = (&s.runtime, s.active_tab())
                {
                    let _ = b.open_devtools(rt);
                }
            },
        ))
        .child(toolbar_button(
            "shot",
            "Shot",
            s.runtime.is_some(),
            |s: &mut AppState, _| {
                if let Some(t) = s.active_tab() {
                    let fut = match &t.view {
                        TabView::Osr(b) => b.capture_screenshot_png(Some(Duration::from_secs(3))),
                        TabView::Native(n) => {
                            n.capture_screenshot_png(Some(Duration::from_secs(3)))
                        }
                    };
                    s.pending_shot = Some(fut);
                }
            },
        ));

    // 3. Viewport + Overlays (floating HUD + Find bar over OSR)
    let mut viewport = col()
        .key("viewport")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(BG_ROOT)
        .on_layout_tx(|st: &mut AppState, rect, tx| {
            st.viewport_dip = Some(rect);
            st.window_scale = tx.scale().max(0.5);
            tx.live_only();
        });

    if let Some(tab) = active {
        let view_el = match &tab.view {
            TabView::Osr(b) => b.el::<AppState>(format!("browser-{}", tab.id)),
            TabView::Native(n) => n.el(format!("native-browser-{}", tab.id)),
        };
        viewport = viewport.child(view_el);
    }

    if !s.cli.native_hwnd {
        viewport = viewport.child(render_hud_overlay(
            false, bname, gpu_frames, sw_frames, maps, zoom_pct,
        ));
        if s.find_open {
            let find_bar = row()
                .key("find-bar")
                .absolute(14.0, 68.0)
                .px(10.0)
                .py(6.0)
                .gap(6.0)
                .radius(8.0)
                .fill(BG_HUD)
                .border(1.0, BORDER_SUBTLE)
                .center_y()
                .child(render_find_input::<AppState>(
                    &s.find_edit,
                    |s| &mut s.find_edit,
                    |s, _| run_find(s, true),
                ))
                .child(toolbar_button(
                    "find-prev",
                    "Prev",
                    true,
                    |s: &mut AppState, _| {
                        run_find(s, false);
                    },
                ))
                .child(toolbar_button(
                    "find-next",
                    "Next",
                    true,
                    |s: &mut AppState, _| {
                        run_find(s, true);
                    },
                ))
                .child(toolbar_button(
                    "find-close",
                    "Close",
                    true,
                    |s: &mut AppState, _| {
                        s.find_open = false;
                        if let (
                            Some(rt),
                            Some(TabEntry {
                                view: TabView::Osr(b),
                                ..
                            }),
                        ) = (&s.runtime, s.active_tab())
                        {
                            let _ = b.stop_finding(rt, true);
                        }
                    },
                ));
            viewport = viewport.child(find_bar);
        }
    }

    // 4. Bottom Status Bar
    let shot_label = s
        .last_shot_bytes
        .map_or(String::new(), |n| format!("  ·  Shot {n}B"));
    let status_bar = row()
        .key("status-bar")
        .w_full()
        .h(26.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .fill(BG_BAR)
        .border(1.0, BORDER_SUBTLE)
        .child(
            text(format!(
                "{bname} | GPU:{gpu_frames} SW:{sw_frames} Maps:{maps} | Zoom:{zoom_pct}%{shot_label}"
            ))
            .font(TextStyle::new(11.5, 500.0))
            .color(FG_TEXT),
        )
        .child(
            text(if s.status_note.is_empty() {
                ux.address
            } else {
                s.status_note.clone()
            })
            .font(TextStyle::new(11.5, 400.0))
            .color(FG_MUTED),
        );

    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(BG_ROOT)
        .child(tab_strip)
        .child(toolbar)
        .child(viewport)
        .child(status_bar)
}

fn navigate_url_bar(s: &mut AppState) {
    let raw = s.url_edit.text.trim().to_owned();
    if raw.is_empty() {
        return;
    }
    let url = if raw.contains("://") || raw.starts_with("data:") {
        raw
    } else {
        format!("https://{raw}")
    };
    if let Some(t) = s.active_tab() {
        match &t.view {
            TabView::Osr(b) => {
                let _ = b.navigate(url);
            }
            TabView::Native(n) => {
                let _ = n.navigate(url);
            }
        }
    }
}

fn run_find(s: &mut AppState, forward: bool) {
    let query = s.find_edit.text.clone();
    if query.is_empty() {
        return;
    }
    if let (
        Some(rt),
        Some(TabEntry {
            view: TabView::Osr(b),
            ..
        }),
    ) = (&s.runtime, s.active_tab())
    {
        let _ = b.find(rt, &query, forward, false, true);
    }
}

fn init_state() -> AppState {
    AppState::new(CliOptions::parse())
}

fn main() -> ExitCode {
    SMOKE_EXIT_CODE.store(0, Ordering::Release);

    let spec = AppSpec {
        setup: Some(on_setup),
        poll: Some(on_poll),
        ..AppSpec::new(
            "Rune + CEF Desktop Browser",
            (1280.0, 820.0),
            init_state,
            view,
        )
    };

    let app = App::new(spec)
        .cpu_first(CpuFirst::Off)
        .on_ime(on_ime)
        .on_focus(on_focus)
        .on_visibility(on_visibility)
        .on_close_request(on_close_request)
        .on_quit(on_quit);

    let app_handle_win = app.handle();
    let app_handle_rel = app.handle();
    let ole_osr = !CliOptions::parse().native_hwnd;

    let app = app
        .on_window(move |win| {
            let _ = install_win32_dpi_drag_guard(win);
            if ole_osr {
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
            if ole_osr {
                uninstall_win32_ole_drag(win);
            }
            app_handle_rel.update(|s, _tx| {
                s.window_hwnd = None;
                for tab in &s.tabs {
                    if let TabView::Osr(b) = &tab.view {
                        b.set_owner_hwnd(None);
                    }
                }
            });
        });

    app.run();

    let code = SMOKE_EXIT_CODE.load(Ordering::Acquire).clamp(0, 255) as u8;
    ExitCode::from(code)
}
