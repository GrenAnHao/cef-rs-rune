//! Full-featured Rune offscreen browser element (`CefRuneBrowser`).
//!
//! Bridges `cef_rs_ui::SurfacePipeline` (OSR software BGRA or D3D11→D3D12
//! zero-copy `NativeSurface`), input, IME, cursor, popup overlay, context menus,
//! file drops, zoom, Find-in-Page, View-Source, JS evaluation/repository, and
//! beforeunload handling into Rune's declarative `El` tree.

use std::{cell::RefCell, num::NonZeroUsize, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use cef_rs_core::{
    contracts::{
        BrowserId, MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL, SessionState, Viewport,
        step_canonical_zoom_level, zoom_level_to_milli,
    },
    file_drop::FileDropPaths,
    find::FindOperationId,
    host_capabilities::{PopupFilter, PopupPolicy, PreKeyFilter},
    input::{InputKind, InputResetReason, MAX_INPUT_TEXT_UTF16, MouseButton, Utf16Range},
    js_bridge::{EvalRequestId, JsFrameScope},
    keymap::ScrollWheelAccumulator,
    ports::{
        BrowserCommand, BrowserEvent, BrowserHandle, CloseMode, CloseTicket, CommandId,
        EngineError, OwnedFrame, RequestId, WindowBinding,
    },
};
use cef_rs_runtime::{
    FrameTextKind, RuntimeBrowserBridge, attachment::BrowserAttachment, runtime::Runtime,
};
use cef_rs_ui::{SurfacePipeline, ime_geometry::composition_anchor};
use rune::{
    Align, El, Ime, MagnifyEvent, Phase, PointerButton, PointerEvent, SurfaceFit, Tx, Waker,
    WheelEvent, el,
};

use crate::{
    async_ops::{
        AsyncOpError, AsyncOpFuture, AsyncOpLedger, InitialLoadResult, ScreenshotBgra,
        capture_osr_bgra, capture_osr_png, request_frame_text_async,
    },
    cursor::rune_cursor_for,
    events::{
        BeforeUnloadPrompt, BrowserPollSummary, BrowserUxState, FindUiState, RuneBrowserCallbacks,
        SourceViewState, UxEventBatch, apply_ux_event, invoke_ux_callbacks,
    },
    js_repository::JsObjectRepository,
    keymap::{key_event_to_cef_inputs, mouse_modifiers_from_rune},
    menu::{ContextMenuMode, RuneMenuPresenter},
    surface::{RuneSurfaceStats, RuneSurfaceTarget},
};

struct PendingGeometrySync {
    desired_viewport: Option<Viewport>,
    sent_viewport: Option<Viewport>,
    desired_client_offset: Option<[f32; 2]>,
    sent_client_offset: Option<[f32; 2]>,
    screen_origin_pt: Option<[f32; 2]>,
    desired_screen_origin: Option<(i32, i32)>,
    sent_screen_origin: Option<(i32, i32)>,
    desired_visible: bool,
    sent_visible: Option<bool>,
}

impl Default for PendingGeometrySync {
    fn default() -> Self {
        Self {
            desired_viewport: None,
            sent_viewport: None,
            desired_client_offset: None,
            sent_client_offset: None,
            screen_origin_pt: None,
            desired_screen_origin: None,
            sent_screen_origin: None,
            desired_visible: true,
            sent_visible: None,
        }
    }
}

impl PendingGeometrySync {
    fn set_layout(&mut self, rect_dip: [f32; 4], scale: f32) {
        self.desired_client_offset = Some([rect_dip[0], rect_dip[1]]);
        self.desired_viewport = Some(Viewport {
            width: rect_dip[2].round().max(1.0) as i32,
            height: rect_dip[3].round().max(1.0) as i32,
            scale,
        });
        if let Some(pt) = self.screen_origin_pt {
            self.desired_screen_origin = Some((
                (pt[0] * scale).round() as i32,
                (pt[1] * scale).round() as i32,
            ));
        }
    }

    fn set_screen_origin_pt(&mut self, origin_pt: [f32; 2], scale: f32) {
        self.screen_origin_pt = Some(origin_pt);
        self.desired_screen_origin = Some((
            (origin_pt[0] * scale).round() as i32,
            (origin_pt[1] * scale).round() as i32,
        ));
    }

    fn set_visible(&mut self, visible: bool) {
        self.desired_visible = visible;
    }

    fn has_pending(&self) -> bool {
        self.sent_visible != Some(self.desired_visible)
            || (self.desired_client_offset.is_some()
                && self.desired_client_offset != self.sent_client_offset)
            || (self.desired_screen_origin.is_some()
                && self.desired_screen_origin != self.sent_screen_origin)
            || (self.desired_viewport.is_some() && self.desired_viewport != self.sent_viewport)
    }

    fn reconcile<F>(&mut self, mut submit: F) -> bool
    where
        F: FnMut(BrowserCommand) -> Result<(), EngineError>,
    {
        let mut sent_any = false;
        if self.sent_visible != Some(self.desired_visible) {
            match submit(BrowserCommand::SetVisible(self.desired_visible)) {
                Ok(()) => {
                    self.sent_visible = Some(self.desired_visible);
                    sent_any = true;
                }
                Err(EngineError::NotReady) => return sent_any,
                Err(_) => {}
            }
        }
        if let Some(offset) = self.desired_client_offset
            && self.sent_client_offset != Some(offset)
        {
            match submit(BrowserCommand::SetClientOffset {
                x_dip: offset[0],
                y_dip: offset[1],
            }) {
                Ok(()) => {
                    self.sent_client_offset = Some(offset);
                    sent_any = true;
                }
                Err(EngineError::NotReady) => return sent_any,
                Err(_) => {}
            }
        }
        if let Some(origin) = self.desired_screen_origin
            && self.sent_screen_origin != Some(origin)
        {
            match submit(BrowserCommand::SetScreenOrigin {
                x_px: origin.0,
                y_px: origin.1,
            }) {
                Ok(()) => {
                    self.sent_screen_origin = Some(origin);
                    sent_any = true;
                }
                Err(EngineError::NotReady) => return sent_any,
                Err(_) => {}
            }
        }
        if let Some(vp) = self.desired_viewport
            && self.sent_viewport != Some(vp)
        {
            match submit(BrowserCommand::SetViewport(vp)) {
                Ok(()) => {
                    self.sent_viewport = Some(vp);
                    sent_any = true;
                }
                Err(EngineError::NotReady) => return sent_any,
                Err(_) => {}
            }
        }
        sent_any
    }
}

struct BrowserInner {
    browser_id: BrowserId,
    window_id: u64,
    owner_hwnd: Option<NonZeroUsize>,
    pipeline: SurfacePipeline,
    target: RuneSurfaceTarget,
    bridge: Option<RuntimeBrowserBridge>,
    menu: Option<RuneMenuPresenter>,
    ux: BrowserUxState,
    find_state: FindUiState,
    source_state: SourceViewState,
    pending_before_unload: Option<BeforeUnloadPrompt>,
    async_ops: Arc<AsyncOpLedger>,
    js_repo: Option<JsObjectRepository>,
    callbacks: RuneBrowserCallbacks,
    scroll_accum: ScrollWheelAccumulator,
    view_rect_dip: [f32; 4],
    scale: f32,
    sync: PendingGeometrySync,
    last_hover_dip: [f32; 2],
    composition: Option<String>,
    composition_selection: std::ops::Range<usize>,
    drag_paths: Vec<PathBuf>,
    drag_active: bool,
    rotation_angle_deg: f32,
    surface_opacity: f32,
    visible: bool,
    closed: bool,
}

impl BrowserInner {
    fn sync_geometry(&mut self) -> bool {
        if self.closed
            || !self.pipeline.token().is_live()
            || self.pipeline.handle().snapshot().state != SessionState::Alive
        {
            return false;
        }
        let pipeline = &self.pipeline;
        self.sync.reconcile(|cmd| match cmd {
            BrowserCommand::SetViewport(vp) => pipeline.resize(vp),
            other => pipeline.handle().submit(other).map(|_| ()),
        })
    }
}

/// Rune offscreen CEF browser view component (`Rc`-shared, UI-thread only).
#[derive(Clone)]
pub struct CefRuneBrowser {
    inner: Rc<RefCell<BrowserInner>>,
}

impl CefRuneBrowser {
    /// Creates a new offscreen Rune browser component claiming `attachment`.
    #[must_use]
    pub fn new(attachment: BrowserAttachment, window_id: u64, menu_mode: ContextMenuMode) -> Self {
        let browser_id = attachment.browser();
        let bridge = attachment.runtime_bridge().cloned();
        let pipeline = SurfacePipeline::new(attachment, window_id);
        let nav = pipeline.handle().snapshot().navigation;
        let mut ux = BrowserUxState::default();
        ux.apply_snapshot(&nav);
        let async_ops = AsyncOpLedger::new();
        let binding = WindowBinding {
            browser: browser_id,
            window: window_id,
        };
        let menu = RuneMenuPresenter::new(binding, menu_mode).ok();
        let target = RuneSurfaceTarget::new();
        pipeline.handle().set_popup_ui_listener_active(true);

        Self {
            inner: Rc::new(RefCell::new(BrowserInner {
                browser_id,
                window_id,
                owner_hwnd: None,
                pipeline,
                target,
                bridge,
                menu,
                ux,
                find_state: FindUiState::default(),
                source_state: SourceViewState::default(),
                pending_before_unload: None,
                async_ops,
                js_repo: None,
                callbacks: RuneBrowserCallbacks::default(),
                scroll_accum: ScrollWheelAccumulator::default(),
                view_rect_dip: [0.0, 0.0, 800.0, 600.0],
                scale: 1.0,
                sync: PendingGeometrySync::default(),
                last_hover_dip: [0.0, 0.0],
                composition: None,
                composition_selection: 0..0,
                drag_paths: Vec::new(),
                drag_active: false,
                rotation_angle_deg: 0.0,
                surface_opacity: 1.0,
                visible: true,
                closed: false,
            })),
        }
    }

    /// Associates the owning Win32 top-level window handle (used by `Win32Native` context menus).
    pub fn set_owner_hwnd(&self, hwnd: Option<NonZeroUsize>) {
        self.inner.borrow_mut().owner_hwnd = hwnd;
    }

    /// Binds Rune's window [`Waker`] to view/popup surfaces and context menu inbox.
    pub fn bind_waker(&self, waker: Waker) {
        let inner = self.inner.borrow();
        inner.target.bind_waker(waker.clone());
        if let Some(menu) = &inner.menu {
            menu.bind_waker(waker);
        }
    }

    /// Registers the host context menu presenter with `runtime` (when not `CefNative`).
    pub fn bind_context_menu(&self, runtime: &Runtime) -> Result<(), EngineError> {
        let mut inner = self.inner.borrow_mut();
        if let Some(menu) = inner.menu.as_mut() {
            menu.register_with_runtime(runtime)?;
        }
        Ok(())
    }

    /// Installs plain Rust UX/JS callbacks.
    pub fn set_callbacks(&self, callbacks: RuneBrowserCallbacks) {
        self.inner.borrow_mut().callbacks = callbacks;
    }

    /// Installs or clears the optional CefSharp-style [`JsObjectRepository`].
    pub fn set_js_repository(&self, repo: Option<JsObjectRepository>) {
        self.inner.borrow_mut().js_repo = repo;
    }

    /// Polls CEF frames, UX events, JS events, async ops, and pending context menus.
    ///
    /// Call this inside `AppSpec::poll` (passing `Some(tx)`) or before rendering.
    pub fn poll<S: 'static>(&self, mut tx: Option<&mut Tx>) -> BrowserPollSummary {
        let mut summary = BrowserPollSummary::default();
        let (
            mut callbacks,
            mut menu,
            view_origin,
            scale,
            owner_hwnd,
            batch,
            draggable_regions,
            js_msgs,
            eval_cbs,
            before_unload_cb,
            needs_sync_wake,
        ) = {
            let Ok(mut inner) = self.inner.try_borrow_mut() else {
                return summary;
            };
            let inner = &mut *inner;

            let _ = inner.sync_geometry();

            if let Ok(report) = inner.pipeline.poll_frames(&mut inner.target) {
                summary.frame_updated =
                    report.view_presented || report.popup_presented || report.popup_hidden;
                if report.browser_closed {
                    inner.closed = true;
                }
            }

            let stats = inner.target.stats();
            if stats.observed_backend.is_some() {
                inner.ux.observed_backend = stats.observed_backend;
            }

            let nav = inner.pipeline.handle().snapshot().navigation;
            let prev_ux = inner.ux.clone();
            inner.ux.apply_snapshot(&nav);
            if inner.ux != prev_ux {
                summary.ux_changed = true;
            }

            let mut batch = UxEventBatch::default();
            let ux_events = inner.pipeline.handle().take_ux_events();
            for ev in ux_events {
                inner.async_ops.on_browser_event(&ev);
                if matches!(ev, BrowserEvent::Closed) {
                    inner.closed = true;
                }
                apply_ux_event(
                    &mut inner.ux,
                    &mut inner.pending_before_unload,
                    &mut batch,
                    ev,
                );
                summary.ux_changed = true;
            }
            summary.popup_requested = batch.popups.clone();
            summary.shortcuts_triggered = batch.shortcuts.clone();
            summary.close_cancelled = batch.close_cancelled;
            summary.draggable_regions_changed = batch.draggable_regions_changed;
            summary.console_messages = batch.console.clone();
            summary.before_unload_prompt = inner.pending_before_unload;

            let mut js_msgs = Vec::new();
            let mut eval_cbs = Vec::new();
            let js_events = inner.pipeline.handle().take_js_events();
            summary.js_events = js_events.len();
            for ev in js_events {
                match ev {
                    BrowserEvent::JsMessageReceived { payload_json, .. } => {
                        let _ = &inner.js_repo;
                        js_msgs.push(payload_json);
                    }
                    BrowserEvent::EvalCompleted { id, outcome } => {
                        inner.async_ops.on_eval_completed(id, &outcome);
                        eval_cbs.push((id, outcome));
                    }
                    _ => {}
                }
            }
            summary.js_messages = js_msgs.clone();
            summary.eval_completed = eval_cbs.clone();

            let before_unload_cb = if summary.ux_changed {
                inner.pending_before_unload
            } else {
                None
            };

            let callbacks = std::mem::take(&mut inner.callbacks);
            let menu = inner.menu.take();
            let view_origin = [inner.view_rect_dip[0], inner.view_rect_dip[1]];
            let scale = inner.scale;
            let owner_hwnd = inner.owner_hwnd;
            let draggable_regions = inner.ux.draggable_regions.clone();
            let needs_sync_wake =
                !inner.closed && inner.pipeline.token().is_live() && inner.sync.has_pending();

            (
                callbacks,
                menu,
                view_origin,
                scale,
                owner_hwnd,
                batch,
                draggable_regions,
                js_msgs,
                eval_cbs,
                before_unload_cb,
                needs_sync_wake,
            )
        };

        invoke_ux_callbacks(
            &mut callbacks,
            &batch,
            &draggable_regions,
            before_unload_cb,
            &js_msgs,
            &eval_cbs,
        );

        if let Some(tx_mut) = tx.as_deref_mut() {
            if let Some(presenter) = menu.as_mut() {
                presenter.flush_pending::<S>(tx_mut, view_origin, scale, owner_hwnd);
            }
            if needs_sync_wake {
                tx_mut.wake_after(Duration::from_millis(16));
            }
        }

        let mut inner = self.inner.borrow_mut();
        inner.callbacks = callbacks;
        if inner.menu.is_none() {
            inner.menu = menu;
        }
        summary
    }

    /// Builds the interactive Rune [`El`] displaying the browser's `NativeSurface`
    /// plus popup overlay and IME composition caret.
    #[must_use]
    pub fn el<S: 'static>(&self, key: impl Into<String>) -> El {
        let key_str = key.into();
        let inner = self.inner.borrow();
        let cursor = rune_cursor_for(inner.ux.cursor);
        let view_surface = inner.target.view_surface().clone();
        let popup_surface = inner.target.popup_surface().clone();
        let stats = inner.target.stats();
        let focused = inner.ux.focused;
        let ime_caret = compute_ime_caret_dip(&inner);
        let rotation_angle_deg = inner.rotation_angle_deg;
        let surface_opacity = inner.surface_opacity;
        drop(inner);

        let key_focus = key_str.clone();
        let inner_layout = Rc::clone(&self.inner);
        let inner_screen = Rc::clone(&self.inner);
        let inner_vis = Rc::clone(&self.inner);
        let inner_drag = Rc::clone(&self.inner);
        let inner_move = Rc::clone(&self.inner);
        let inner_hover = Rc::clone(&self.inner);
        let inner_wheel = Rc::clone(&self.inner);
        let inner_magnify = Rc::clone(&self.inner);
        let inner_focus = Rc::clone(&self.inner);
        let inner_focus_lost = Rc::clone(&self.inner);
        let inner_key_down = Rc::clone(&self.inner);
        let inner_key_up = Rc::clone(&self.inner);
        let inner_drop_hover = Rc::clone(&self.inner);
        let inner_drop_move = Rc::clone(&self.inner);
        let inner_drop_files = Rc::clone(&self.inner);

        let mut root = el()
            .key(key_str.clone())
            .w_full()
            .h_full()
            .clip_rounded(0.0)
            .focusable(true)
            .cursor(cursor)
            .native_surface(&view_surface, SurfaceFit::Fit)
            .surface_anchor(Align::Start, Align::Start)
            .surface_unscaled(true)
            .on_layout_any(move |rect, tx| {
                let mut inner = inner_layout.borrow_mut();
                let scale = tx.scale().max(0.5);
                inner.view_rect_dip = rect;
                inner.scale = scale;
                inner.sync.set_layout(rect, scale);
                let _ = inner.sync_geometry();
                if inner.sync.has_pending() {
                    tx.wake_after(Duration::from_millis(16));
                }
                tx.live_only();
            })
            .on_screen_layout::<S>(move |_s, rect| {
                let mut inner = inner_screen.borrow_mut();
                let scale = inner.scale;
                inner.sync.set_screen_origin_pt([rect[0], rect[1]], scale);
                let _ = inner.sync_geometry();
            })
            .on_visible_any(move |visible, _tx| {
                let mut inner = inner_vis.borrow_mut();
                inner.visible = visible;
                inner.sync.set_visible(visible);
                let _ = inner.sync_geometry();
                if let Some(menu) = inner.menu.as_mut() {
                    menu.set_visible(visible);
                }
            })
            .pointer_buttons([
                PointerButton::Secondary,
                PointerButton::Middle,
                PointerButton::Back,
                PointerButton::Forward,
            ])
            .on_drag_any(move |drag, tx| {
                let Some(btn) = map_pointer_button(tx.button()) else {
                    return;
                };
                let mut inner = inner_drag.borrow_mut();
                let (x, y) = clamp_local_point(
                    drag.x,
                    drag.y,
                    inner.view_rect_dip[2],
                    inner.view_rect_dip[3],
                );
                let mods = mouse_modifiers_from_rune(tx.mods());
                let win_id = inner.window_id;
                let click_count = drag.clicks.clamp(1, 3) as u8;
                match drag.phase {
                    Phase::Down => {
                        tx.focus(key_focus.clone(), false);
                        inner.ux.focused = true;
                        let _ = inner
                            .pipeline
                            .handle()
                            .submit(BrowserCommand::SetFocus(true));
                        let handle = inner.pipeline.handle().clone();
                        let _ = inner.pipeline.input_mut().submit(
                            &handle,
                            win_id,
                            InputKind::MouseButton {
                                x,
                                y,
                                button: btn,
                                up: false,
                                click_count,
                                modifiers: mods,
                            },
                            btn == MouseButton::Left,
                            None,
                        );
                    }
                    Phase::Move => {
                        inner.last_hover_dip = [drag.x, drag.y];
                        let handle = inner.pipeline.handle().clone();
                        let _ = inner
                            .pipeline
                            .input_mut()
                            .submit_mouse_move_fast(&handle, x, y, false, mods);
                    }
                    Phase::Up => {
                        if drag.cancelled() {
                            let _ = inner
                                .pipeline
                                .handle()
                                .submit(BrowserCommand::ResetInput(InputResetReason::FocusLost));
                        } else {
                            let handle = inner.pipeline.handle().clone();
                            let _ = inner.pipeline.input_mut().submit(
                                &handle,
                                win_id,
                                InputKind::MouseButton {
                                    x,
                                    y,
                                    button: btn,
                                    up: true,
                                    click_count,
                                    modifiers: mods,
                                },
                                false,
                                None,
                            );
                        }
                    }
                }
            })
            .on_pointer_move_local::<S>(move |_s, p: PointerEvent, tx| {
                let mut inner = inner_move.borrow_mut();
                inner.last_hover_dip = [p.x, p.y];
                let (x, y) =
                    clamp_local_point(p.x, p.y, inner.view_rect_dip[2], inner.view_rect_dip[3]);
                let mods = mouse_modifiers_from_rune(tx.mods());
                let handle = inner.pipeline.handle().clone();
                let _ = inner
                    .pipeline
                    .input_mut()
                    .submit_mouse_move_fast(&handle, x, y, false, mods);
            })
            .on_hover_change::<S>(move |_s, inside, tx| {
                if !inside {
                    let mut inner = inner_hover.borrow_mut();
                    let [hx, hy] = inner.last_hover_dip;
                    let (x, y) =
                        clamp_local_point(hx, hy, inner.view_rect_dip[2], inner.view_rect_dip[3]);
                    let mods = mouse_modifiers_from_rune(tx.mods());
                    let handle = inner.pipeline.handle().clone();
                    let _ = inner
                        .pipeline
                        .input_mut()
                        .submit_mouse_move_fast(&handle, x, y, true, mods);
                }
            })
            .on_wheel_any(move |w: WheelEvent, _tx| {
                let mut inner = inner_wheel.borrow_mut();
                if w.mods.ctrl {
                    let base = f64::from(inner.ux.zoom_level_milli) / 1000.0;
                    let steps = if w.dy > 0.0 {
                        1
                    } else if w.dy < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if steps != 0 {
                        let next = step_canonical_zoom_level(base, steps);
                        inner.ux.set_zoom_level(next);
                        let _ = inner.pipeline.handle().submit_zoom_level_fast(next);
                    }
                    return true;
                }
                let (x, y) =
                    clamp_local_point(w.x, w.y, inner.view_rect_dip[2], inner.view_rect_dip[3]);
                let (dx, dy) = if w.precise {
                    inner.scroll_accum.accumulate_pixels((w.dx, w.dy))
                } else {
                    inner
                        .scroll_accum
                        .accumulate_lines((w.dx / 24.0, w.dy / 24.0))
                };
                if dx != 0 || dy != 0 {
                    let mods = mouse_modifiers_from_rune(w.mods);
                    let handle = inner.pipeline.handle().clone();
                    let _ = inner
                        .pipeline
                        .input_mut()
                        .submit_mouse_wheel_fast(&handle, x, y, dx, dy, mods);
                }
                true
            })
            .on_magnify_any(move |m: MagnifyEvent, _tx| {
                let mut inner = inner_magnify.borrow_mut();
                let base = f64::from(inner.ux.zoom_level_milli) / 1000.0;
                let steps = if m.delta > 0.0 {
                    1
                } else if m.delta < 0.0 {
                    -1
                } else {
                    0
                };
                if steps != 0 {
                    let next = step_canonical_zoom_level(base, steps);
                    inner.ux.set_zoom_level(next);
                    let _ = inner.pipeline.handle().submit_zoom_level_fast(next);
                }
                true
            })
            .on_focus_change_any(move |focused, _tx| {
                let mut inner = inner_focus.borrow_mut();
                inner.ux.focused = focused;
                let _ = inner
                    .pipeline
                    .handle()
                    .submit(BrowserCommand::SetFocus(focused));
                if !focused && inner.composition.take().is_some() {
                    let win_id = inner.window_id;
                    let handle = inner.pipeline.handle().clone();
                    let _ = inner.pipeline.input_mut().submit(
                        &handle,
                        win_id,
                        InputKind::ImeCancel,
                        false,
                        None,
                    );
                }
            })
            .on_focus_lost::<S>(move |_s, _tx| {
                let mut inner = inner_focus_lost.borrow_mut();
                inner.ux.focused = false;
                let _ = inner
                    .pipeline
                    .handle()
                    .submit(BrowserCommand::SetFocus(false));
                if inner.composition.take().is_some() {
                    let win_id = inner.window_id;
                    let handle = inner.pipeline.handle().clone();
                    let _ = inner.pipeline.input_mut().submit(
                        &handle,
                        win_id,
                        InputKind::ImeCancel,
                        false,
                        None,
                    );
                }
            })
            .on_key_any(move |ev, tx| {
                let mut inner = inner_key_down.borrow_mut();
                let inputs = key_event_to_cef_inputs(
                    ev,
                    tx.physical_key(),
                    tx.key_modifier_state(),
                    tx.key_base(),
                    tx.key_repeat(),
                    false,
                );
                if inputs.is_empty() {
                    return false;
                }
                let win_id = inner.window_id;
                let handle = inner.pipeline.handle().clone();
                for kind in inputs {
                    let _ = inner
                        .pipeline
                        .input_mut()
                        .submit(&handle, win_id, kind, false, None);
                }
                true
            })
            .on_key_up::<S>(move |_s, ev, tx| {
                let mut inner = inner_key_up.borrow_mut();
                let inputs = key_event_to_cef_inputs(
                    ev,
                    tx.physical_key(),
                    tx.key_modifier_state(),
                    tx.key_base(),
                    false,
                    true,
                );
                if inputs.is_empty() {
                    return false;
                }
                let win_id = inner.window_id;
                let handle = inner.pipeline.handle().clone();
                for kind in inputs {
                    let _ = inner
                        .pipeline
                        .input_mut()
                        .submit(&handle, win_id, kind, false, None);
                }
                true
            })
            .accepts_drag::<S>(move |_s, paths| FileDropPaths::copy_from_slice(paths).is_ok())
            .on_drop_hover::<S>(move |_s, over, tx| {
                let mut inner = inner_drop_hover.borrow_mut();
                if !over && inner.drag_active {
                    inner.drag_active = false;
                    inner.drag_paths.clear();
                    let win_id = inner.window_id;
                    let handle = inner.pipeline.handle().clone();
                    let _ = inner.pipeline.input_mut().submit(
                        &handle,
                        win_id,
                        InputKind::FileDragLeave,
                        false,
                        None,
                    );
                } else if over {
                    inner.drag_active = true;
                    if let Some(pt) = tx.drop_point() {
                        inner.last_hover_dip = [pt.x, pt.y];
                    }
                }
            })
            .on_drop_move::<S>(move |_s, p, tx| {
                let mut inner = inner_drop_move.borrow_mut();
                let (x, y) =
                    clamp_local_point(p.x, p.y, inner.view_rect_dip[2], inner.view_rect_dip[3]);
                let mods = mouse_modifiers_from_rune(tx.mods());
                let win_id = inner.window_id;
                let handle = inner.pipeline.handle().clone();
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::FileDragOver {
                        x,
                        y,
                        modifiers: mods,
                    },
                    false,
                    None,
                );
            })
            .on_drop_files::<S>(move |_s, files, tx| {
                let Ok(drop_paths) = FileDropPaths::copy_from_slice(files) else {
                    return;
                };
                let mut inner = inner_drop_files.borrow_mut();
                let pt = tx.drop_point();
                let [lx, ly] = pt.map_or(inner.last_hover_dip, |p| [p.x, p.y]);
                let (x, y) =
                    clamp_local_point(lx, ly, inner.view_rect_dip[2], inner.view_rect_dip[3]);
                let mods = mouse_modifiers_from_rune(tx.mods());
                let win_id = inner.window_id;
                let handle = inner.pipeline.handle().clone();
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::FileDragEnter {
                        paths: drop_paths,
                        x,
                        y,
                        modifiers: mods,
                    },
                    false,
                    None,
                );
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::FileDragOver {
                        x,
                        y,
                        modifiers: mods,
                    },
                    false,
                    None,
                );
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::FileDrop {
                        x,
                        y,
                        modifiers: mods,
                    },
                    false,
                    None,
                );
                inner.drag_active = false;
                inner.drag_paths.clear();
            });

        if stats.popup_visible
            && let Some(bounds) = stats.popup_bounds
        {
            root = root.child(
                el().key(format!("{key_str}#popup"))
                    .absolute(bounds.x as f32, bounds.y as f32)
                    .size(bounds.width.max(1) as f32, bounds.height.max(1) as f32)
                    .native_surface(&popup_surface, SurfaceFit::Fit)
                    .surface_anchor(Align::Start, Align::Start)
                    .surface_unscaled(true),
            );
        }

        if focused {
            let [cx, cy, ch] = ime_caret;
            root = root.child(
                el().key(format!("{key_str}#ime"))
                    .absolute(cx, cy)
                    .size(1.0, ch.max(12.0))
                    .ime_cursor(),
            );
        }

        if surface_opacity < 0.999 {
            root = root.opacity(surface_opacity.clamp(0.0, 1.0));
        }
        if rotation_angle_deg.abs() > 0.01 {
            root = root.rotate(rotation_angle_deg.to_radians());
        }

        root
    }

    /// Processes a [`rune::Ime`] event from `App::on_ime` when this browser is focused.
    pub fn handle_ime(&self, ime: &Ime) -> bool {
        let mut inner = self.inner.borrow_mut();
        if !inner.ux.focused {
            return false;
        }
        let win_id = inner.window_id;
        let handle = inner.pipeline.handle().clone();
        match ime {
            Ime::Preedit(text, cursor, _) => {
                if text.is_empty() {
                    inner.composition = None;
                    inner.composition_selection = 0..0;
                    let _ = inner.pipeline.input_mut().submit(
                        &handle,
                        win_id,
                        InputKind::ImeCancel,
                        false,
                        None,
                    );
                } else {
                    if text.encode_utf16().count() > MAX_INPUT_TEXT_UTF16 {
                        return false;
                    }
                    let utf16_len = text.encode_utf16().count();
                    let sel = match cursor {
                        Some((start, end)) => {
                            let s16 = text[..(*start).min(text.len())].encode_utf16().count();
                            let e16 = text[..(*end).min(text.len())].encode_utf16().count();
                            s16.min(e16)..e16.max(s16)
                        }
                        None => utf16_len..utf16_len,
                    };
                    inner.composition = Some(text.clone());
                    inner.composition_selection = sel.clone();
                    let _ = inner.pipeline.input_mut().submit(
                        &handle,
                        win_id,
                        InputKind::ImeSet {
                            text: text.clone(),
                            selection: Utf16Range {
                                start: sel.start.min(u32::MAX as usize) as u32,
                                end: sel.end.min(u32::MAX as usize) as u32,
                            },
                            replacement: None,
                        },
                        false,
                        None,
                    );
                }
                true
            }
            Ime::Commit(text) => {
                inner.composition = None;
                inner.composition_selection = 0..0;
                if text.encode_utf16().count() > MAX_INPUT_TEXT_UTF16 {
                    return false;
                }
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::Text(text.clone()),
                    false,
                    None,
                );
                true
            }
            Ime::Disabled => {
                inner.composition = None;
                inner.composition_selection = 0..0;
                let _ = inner.pipeline.input_mut().submit(
                    &handle,
                    win_id,
                    InputKind::ImeCancel,
                    false,
                    None,
                );
                true
            }
            Ime::Enabled | Ime::Select(_) => true,
        }
    }

    #[must_use]
    pub fn browser_id(&self) -> BrowserId {
        self.inner.borrow().browser_id
    }

    #[must_use]
    pub fn handle(&self) -> BrowserHandle {
        self.inner.borrow().pipeline.handle().clone()
    }

    #[must_use]
    pub fn view_surface(&self) -> rune::native_surface::NativeSurface {
        self.inner.borrow().target.view_surface().clone()
    }

    #[must_use]
    pub fn ux(&self) -> BrowserUxState {
        self.inner.borrow().ux.clone()
    }

    #[must_use]
    pub fn surface_stats(&self) -> RuneSurfaceStats {
        self.inner.borrow().target.stats()
    }

    #[must_use]
    pub fn find_state(&self) -> FindUiState {
        self.inner.borrow().find_state.clone()
    }

    #[must_use]
    pub fn source_state(&self) -> SourceViewState {
        self.inner.borrow().source_state.clone()
    }

    #[must_use]
    pub fn pending_before_unload(&self) -> Option<BeforeUnloadPrompt> {
        self.inner.borrow().pending_before_unload
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        let inner = self.inner.borrow();
        inner.closed || !inner.pipeline.token().is_live()
    }

    pub fn navigate(&self, url: impl Into<String>) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::Navigate(url.into()))
    }

    pub fn load_url_with_post_data(
        &self,
        url: impl Into<String>,
        post_data: Vec<u8>,
        content_type: Option<String>,
    ) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::LoadUrlWithPostData {
            url: url.into(),
            post_data,
            content_type,
        })
    }

    pub fn set_audio_muted(&self, muted: bool) -> Result<CommandId, EngineError> {
        self.inner.borrow_mut().ux.audio_muted = muted;
        self.handle().submit(BrowserCommand::SetAudioMuted(muted))
    }

    #[must_use]
    pub fn audio_muted(&self) -> bool {
        self.inner.borrow().ux.audio_muted
    }

    pub fn set_rotation_angle_deg(&self, deg: f32) {
        self.inner.borrow_mut().rotation_angle_deg = if deg.is_finite() { deg } else { 0.0 };
    }

    pub fn set_surface_opacity(&self, opacity: f32) {
        self.inner.borrow_mut().surface_opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
    }

    pub fn set_popup_policy(&self, policy: PopupPolicy) {
        self.handle().set_popup_policy(policy);
    }

    pub fn set_popup_filter(&self, filter: Option<PopupFilter>) {
        self.handle().set_popup_filter(filter);
    }

    pub fn set_pre_key_filter(&self, filter: Option<PreKeyFilter>) {
        self.handle().set_pre_key_filter(filter);
    }

    pub fn go_back(&self) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::Back)
    }

    pub fn go_forward(&self) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::Forward)
    }

    pub fn reload(&self) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::Reload)
    }

    pub fn stop_load(&self) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::StopLoading)
    }

    #[must_use]
    pub fn viewport_scale(&self) -> f32 {
        self.inner.borrow().scale
    }

    pub fn set_visible(&self, visible: bool) -> Result<CommandId, EngineError> {
        let mut inner = self.inner.borrow_mut();
        inner.visible = visible;
        inner.sync.set_visible(visible);
        if let Some(menu) = inner.menu.as_mut() {
            menu.set_visible(visible);
        }
        let res = inner
            .pipeline
            .handle()
            .submit(BrowserCommand::SetVisible(visible));
        if res.is_ok() {
            inner.sync.sent_visible = Some(visible);
        }
        res
    }

    pub fn set_zoom_level(&self, level: f64) -> Result<CommandId, EngineError> {
        let clamped = level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        let mut inner = self.inner.borrow_mut();
        if let Ok(milli) = zoom_level_to_milli(clamped) {
            inner.ux.zoom_level_milli = milli;
        }
        inner
            .pipeline
            .handle()
            .submit(BrowserCommand::SetZoomLevel(clamped))
    }

    pub fn step_zoom(&self, steps: i32) -> Result<CommandId, EngineError> {
        let base = f64::from(self.inner.borrow().ux.zoom_level_milli) / 1000.0;
        let next = step_canonical_zoom_level(base, steps);
        self.set_zoom_level(next)
    }

    pub fn reset_zoom(&self) -> Result<CommandId, EngineError> {
        self.set_zoom_level(0.0)
    }

    pub fn execute_javascript(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
    ) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::ExecuteJavaScript {
            script: script.into(),
            frame_scope,
        })
    }

    pub fn evaluate_script(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
        timeout_ms: u64,
    ) -> Result<EvalRequestId, EngineError> {
        self.handle()
            .evaluate_script(script.into(), frame_scope, timeout_ms)
    }

    pub fn evaluate_script_async(
        &self,
        script: impl Into<String>,
        frame_scope: JsFrameScope,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<Option<String>> {
        let (handle, ledger) = {
            let inner = self.inner.borrow();
            (
                inner.pipeline.handle().clone(),
                Arc::clone(&inner.async_ops),
            )
        };
        let dur = timeout.unwrap_or(crate::async_ops::DEFAULT_ASYNC_OP_TIMEOUT);
        let timeout_ms = dur.as_millis().clamp(1, i64::MAX as u128) as u64;
        let id = match handle.evaluate_script(script.into(), frame_scope, timeout_ms) {
            Ok(id) => id,
            Err(err) => return AsyncOpFuture::ready(Err(AsyncOpError::Runtime(err))),
        };
        match ledger.begin_eval(id, Some(dur)) {
            Ok(fut) => fut,
            Err(err) => AsyncOpFuture::ready(Err(err)),
        }
    }

    pub fn get_source_async(
        &self,
        frame_scope: JsFrameScope,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<String> {
        let inner = self.inner.borrow();
        request_frame_text_async(
            &inner.async_ops,
            inner.bridge.as_ref(),
            FrameTextKind::Source,
            frame_scope,
            timeout,
        )
    }

    pub fn get_text_async(
        &self,
        frame_scope: JsFrameScope,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<String> {
        let inner = self.inner.borrow();
        request_frame_text_async(
            &inner.async_ops,
            inner.bridge.as_ref(),
            FrameTextKind::Text,
            frame_scope,
            timeout,
        )
    }

    pub fn wait_for_initial_load_async(
        &self,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<InitialLoadResult> {
        let inner = self.inner.borrow();
        let nav = inner.pipeline.handle().snapshot().navigation;
        let hint = (!nav.is_loading && !nav.address.is_empty()).then_some(InitialLoadResult {
            http_status_code: 200,
        });
        inner.async_ops.wait_for_initial_load(
            hint,
            Some(timeout.unwrap_or(crate::async_ops::DEFAULT_ASYNC_OP_TIMEOUT)),
        )
    }

    #[must_use]
    pub fn latest_osr_frame(&self) -> Option<Arc<OwnedFrame>> {
        self.inner.borrow().target.last_view_frame()
    }

    pub fn capture_screenshot_bgra(
        &self,
        timeout: Option<Duration>,
    ) -> AsyncOpFuture<ScreenshotBgra> {
        let (ledger, bridge, frame) = {
            let inner = self.inner.borrow();
            (
                Arc::clone(&inner.async_ops),
                inner.bridge.clone(),
                inner.target.last_view_frame(),
            )
        };
        capture_osr_bgra(&ledger, bridge.as_ref(), frame, timeout)
    }

    pub fn capture_screenshot_png(&self, timeout: Option<Duration>) -> AsyncOpFuture<Vec<u8>> {
        let (ledger, bridge, frame) = {
            let inner = self.inner.borrow();
            (
                Arc::clone(&inner.async_ops),
                inner.bridge.clone(),
                inner.target.last_view_frame(),
            )
        };
        capture_osr_png(&ledger, bridge.as_ref(), frame, timeout)
    }

    pub fn post_js_message(
        &self,
        payload_json: impl Into<String>,
    ) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::PostJsMessage {
            payload_json: payload_json.into(),
        })
    }

    pub fn find(
        &self,
        runtime: &Runtime,
        search_text: &str,
        forward: bool,
        match_case: bool,
        find_next: bool,
    ) -> Result<FindOperationId, EngineError> {
        let mut inner = self.inner.borrow_mut();
        inner.find_state.active = true;
        inner.find_state.query = search_text.to_owned();
        runtime.find(
            inner.browser_id,
            search_text,
            forward,
            match_case,
            find_next,
        )
    }

    pub fn stop_finding(
        &self,
        runtime: &Runtime,
        clear_selection: bool,
    ) -> Result<(), EngineError> {
        let mut inner = self.inner.borrow_mut();
        inner.find_state.active = false;
        inner.find_state.last_status = None;
        runtime.stop_finding(inner.browser_id, clear_selection)
    }

    pub fn resolve_before_unload(&self, allow: bool) -> Result<CommandId, EngineError> {
        let mut inner = self.inner.borrow_mut();
        let prompt = inner
            .pending_before_unload
            .take()
            .ok_or(EngineError::InvalidRequest)?;
        inner
            .pipeline
            .handle()
            .submit(BrowserCommand::ResolveBeforeUnload {
                request: prompt.request,
                allow,
            })
    }

    pub fn resolve_before_unload_request(
        &self,
        request: RequestId,
        allow: bool,
    ) -> Result<CommandId, EngineError> {
        let mut inner = self.inner.borrow_mut();
        if inner
            .pending_before_unload
            .is_some_and(|p| p.request == request)
        {
            inner.pending_before_unload = None;
        }
        inner
            .pipeline
            .handle()
            .submit(BrowserCommand::ResolveBeforeUnload { request, allow })
    }

    pub fn open_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        runtime.open_devtools(self.browser_id())
    }

    pub fn close_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        runtime.close_dev_tools(self.browser_id())
    }

    pub fn retire(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.closed = true;
        inner.pipeline.retire();
        inner.target.clear_view();
        if let Some(menu) = inner.menu.as_mut() {
            menu.retire();
        }
        inner.async_ops.retire_and_cancel_all();
    }

    pub fn request_close(&self, mode: CloseMode) -> CloseTicket {
        let handle = self.handle();
        let ticket = handle.request_close(mode);
        self.retire();
        ticket
    }
}

fn clamp_local_point(x: f32, y: f32, width: f32, height: f32) -> (i32, i32) {
    let max_x = (width.round() - 1.0).max(0.0);
    let max_y = (height.round() - 1.0).max(0.0);
    let cx = if x.is_finite() {
        x.clamp(0.0, max_x)
    } else {
        0.0
    };
    let cy = if y.is_finite() {
        y.clamp(0.0, max_y)
    } else {
        0.0
    };
    (cx.round() as i32, cy.round() as i32)
}

fn map_pointer_button(button: PointerButton) -> Option<MouseButton> {
    match button {
        PointerButton::Primary => Some(MouseButton::Left),
        PointerButton::Secondary => Some(MouseButton::Right),
        PointerButton::Middle => Some(MouseButton::Middle),
        PointerButton::Back => Some(MouseButton::Back),
        PointerButton::Forward => Some(MouseButton::Forward),
        _ => None,
    }
}

fn compute_ime_caret_dip(inner: &BrowserInner) -> [f32; 3] {
    if let Some(comp) = &inner.composition {
        let utf16_len = comp.encode_utf16().count();
        if let Ok(snap) = inner.pipeline.handle().ime_snapshot()
            && let Ok(input_snap) = inner.pipeline.handle().input_snapshot()
            && let Some(geom) = composition_anchor(
                &snap,
                inner.browser_id,
                input_snap.epoch,
                inner.composition_selection.clone(),
                utf16_len,
                (
                    inner.view_rect_dip[0],
                    inner.view_rect_dip[1],
                    inner.view_rect_dip[2],
                    inner.view_rect_dip[3],
                ),
            )
        {
            return [geom.x.max(0.0), geom.y.max(0.0), geom.height.max(12.0)];
        }
    }
    [0.0, 0.0, 18.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_geometry_retries_after_not_ready_and_deduplicates_once_sent() {
        let mut sync = PendingGeometrySync::default();
        sync.set_layout([0.0, 74.0, 1240.0, 696.0], 1.5);
        sync.set_screen_origin_pt([10.0, 20.0], 1.5);
        assert!(sync.has_pending());

        // First attempt while browser is still Creating returns NotReady.
        let mut calls = 0usize;
        let sent = sync.reconcile(|_cmd| {
            calls += 1;
            Err(EngineError::NotReady)
        });
        assert!(!sent);
        assert_eq!(calls, 1);
        assert!(sync.has_pending());

        // Second attempt partially succeeds (visible + offset) then hits NotReady.
        let mut cmds = Vec::new();
        let sent = sync.reconcile(|cmd| {
            cmds.push(cmd);
            if cmds.len() >= 3 {
                Err(EngineError::NotReady)
            } else {
                Ok(())
            }
        });
        assert!(sent);
        assert_eq!(cmds.len(), 3);
        assert!(sync.has_pending());

        // Third attempt only sends remaining origin + viewport.
        let mut rest = Vec::new();
        let sent = sync.reconcile(|cmd| {
            rest.push(cmd);
            Ok(())
        });
        assert!(sent);
        assert!(matches!(
            rest.as_slice(),
            [
                BrowserCommand::SetScreenOrigin { x_px: 15, y_px: 30 },
                BrowserCommand::SetViewport(Viewport {
                    width: 1240,
                    height: 696,
                    scale,
                }),
            ] if (*scale - 1.5).abs() < 1e-6
        ));
        assert!(!sync.has_pending());

        // Subsequent reconcile without changes submits nothing.
        let sent_again = sync.reconcile(|_| panic!("should not submit duplicate commands"));
        assert!(!sent_again);
    }

    #[test]
    fn screen_origin_scales_from_points_to_physical_pixels_and_updates_on_dpi_change() {
        let mut sync = PendingGeometrySync::default();
        sync.set_screen_origin_pt([100.0, 200.0], 1.5);
        let mut recorded = Vec::new();
        sync.reconcile(|cmd| {
            recorded.push(cmd);
            Ok(())
        });
        assert!(recorded.iter().any(|c| matches!(
            c,
            BrowserCommand::SetScreenOrigin {
                x_px: 150,
                y_px: 300
            }
        )));

        // Display scale changes (e.g., 1.5 -> 2.0): layout updates scale even if
        // screen origin points haven't fired a new callback yet.
        sync.set_layout([0.0, 74.0, 1240.0, 696.0], 2.0);
        assert!(sync.has_pending());
        let mut updated = Vec::new();
        sync.reconcile(|cmd| {
            updated.push(cmd);
            Ok(())
        });
        assert!(updated.iter().any(|c| matches!(
            c,
            BrowserCommand::SetScreenOrigin {
                x_px: 200,
                y_px: 400
            }
        )));
    }
}
