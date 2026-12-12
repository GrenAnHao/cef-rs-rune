//! Native Win32 Alloy child-HWND browser slot adapter for Rune.

use std::{cell::RefCell, num::NonZeroUsize, rc::Rc, sync::Arc, time::Duration};

use cef_rs_core::{
    contracts::{
        BrowserId, MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL, PixelRect, step_canonical_zoom_level,
        zoom_level_to_milli,
    },
    find::FindOperationId,
    host_capabilities::{PopupFilter, PopupPolicy, PreKeyFilter},
    js_bridge::{EvalRequestId, JsFrameScope},
    ports::{
        BrowserCommand, BrowserEvent, BrowserHandle, CloseMode, CloseTicket, CommandId,
        EngineError, RequestId,
    },
};
use cef_rs_runtime::{attachment::BrowserAttachment, runtime::Runtime};
use cef_rs_ui::{NativeSlotController, NativeSlotError};
use rune::{El, el};

use crate::{
    async_ops::{AsyncOpError, AsyncOpFuture, AsyncOpLedger, capture_native_cdp_png},
    events::{
        BeforeUnloadPrompt, BrowserPollSummary, BrowserUxState, RuneBrowserCallbacks, UxEventBatch,
        apply_ux_event, invoke_ux_callbacks,
    },
};

struct NativeInner {
    browser_id: BrowserId,
    controller: NativeSlotController,
    ux: BrowserUxState,
    pending_before_unload: Option<BeforeUnloadPrompt>,
    callbacks: RuneBrowserCallbacks,
    async_ops: Arc<AsyncOpLedger>,
    last_rect_dip: Option<[f32; 4]>,
    scale: f32,
    closed: bool,
}

/// Thin Rune layout-slot adapter for an Alloy `NativeChildHwnd` browser.
#[derive(Clone)]
pub struct RuneNativeCefBrowser {
    inner: Rc<RefCell<NativeInner>>,
}

impl RuneNativeCefBrowser {
    pub fn new(
        attachment: BrowserAttachment,
        parent_hwnd: NonZeroUsize,
        window_id: u64,
    ) -> Result<Self, NativeSlotError> {
        let browser_id = attachment.browser();
        let controller = NativeSlotController::from_attachment(attachment, parent_hwnd, window_id)?;
        let nav = controller.handle().snapshot().navigation;
        let mut ux = BrowserUxState::default();
        ux.apply_snapshot(&nav);
        Ok(Self {
            inner: Rc::new(RefCell::new(NativeInner {
                browser_id,
                controller,
                ux,
                pending_before_unload: None,
                callbacks: RuneBrowserCallbacks::default(),
                async_ops: AsyncOpLedger::new(),
                last_rect_dip: None,
                scale: 1.0,
                closed: false,
            })),
        })
    }

    pub fn set_callbacks(&self, callbacks: RuneBrowserCallbacks) {
        self.inner.borrow_mut().callbacks = callbacks;
    }

    pub fn poll(&self) -> BrowserPollSummary {
        let mut summary = BrowserPollSummary::default();
        let (
            mut callbacks,
            batch,
            draggable_regions,
            js_msgs,
            binary_msgs,
            eval_cbs,
            before_unload_cb,
        ) = {
            let Ok(mut inner) = self.inner.try_borrow_mut() else {
                return summary;
            };
            let _ = inner.controller.sync();

            let nav = inner.controller.handle().snapshot().navigation;
            let prev = inner.ux.clone();
            inner.ux.apply_snapshot(&nav);
            if inner.ux != prev {
                summary.ux_changed = true;
            }

            let mut batch = UxEventBatch::default();
            let inner_ref = &mut *inner;
            let mut combined = inner_ref.controller.handle().take_ux_events();
            combined.extend(
                inner_ref
                    .controller
                    .handle()
                    .take_view_events()
                    .into_iter()
                    .filter(crate::events::is_view_lifecycle_or_fault_event),
            );
            for ev in combined {
                inner_ref.async_ops.on_browser_event(&ev);
                if matches!(ev, BrowserEvent::Closed) {
                    inner_ref.closed = true;
                }
                apply_ux_event(
                    &mut inner_ref.ux,
                    &mut inner_ref.pending_before_unload,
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
            summary.before_unload_prompt = inner_ref.pending_before_unload;
            summary.renderer_terminated = batch.renderer_terminated;
            summary.gpu_device_lost = batch.gpu_device_lost;
            summary.gpu_recovered = batch.gpu_recovered;
            summary.gpu_recovery_failed = batch.gpu_recovery_failed;

            let mut js_msgs = Vec::new();
            let mut binary_msgs = Vec::new();
            let mut eval_cbs = Vec::new();
            let js_events = inner_ref.controller.handle().take_js_events();
            summary.js_events = js_events.len();
            for ev in js_events {
                match ev {
                    BrowserEvent::JsMessageReceived { payload_json, .. } => {
                        js_msgs.push(payload_json);
                    }
                    BrowserEvent::BinaryMessageReceived {
                        origin,
                        channel,
                        payload,
                    } => {
                        binary_msgs.push(crate::events::BinaryMessageItem {
                            origin,
                            channel,
                            payload,
                        });
                    }
                    BrowserEvent::EvalCompleted { id, outcome } => {
                        inner_ref.async_ops.on_eval_completed(id, &outcome);
                        eval_cbs.push((id, outcome));
                    }
                    _ => {}
                }
            }
            summary.js_messages = js_msgs.clone();
            summary.binary_messages = binary_msgs.clone();
            summary.eval_completed = eval_cbs.clone();

            let before_unload_cb = if summary.ux_changed {
                inner_ref.pending_before_unload
            } else {
                None
            };
            let callbacks = std::mem::take(&mut inner_ref.callbacks);
            let draggable_regions = inner_ref.ux.draggable_regions.clone();
            (
                callbacks,
                batch,
                draggable_regions,
                js_msgs,
                binary_msgs,
                eval_cbs,
                before_unload_cb,
            )
        };

        invoke_ux_callbacks(
            &mut callbacks,
            &batch,
            &draggable_regions,
            before_unload_cb,
            &js_msgs,
            &binary_msgs,
            &eval_cbs,
        );

        self.inner.borrow_mut().callbacks = callbacks;
        summary
    }

    #[must_use]
    pub fn el(&self, key: impl Into<String>) -> El {
        let inner_layout = Rc::clone(&self.inner);
        let inner_vis = Rc::clone(&self.inner);
        el().key(key.into())
            .w_full()
            .h_full()
            .on_layout_any(move |rect, tx| {
                let mut inner = inner_layout.borrow_mut();
                let scale = tx.scale().max(0.5);
                if inner.last_rect_dip == Some(rect) && (inner.scale - scale).abs() < 1e-4 {
                    return;
                }
                inner.last_rect_dip = Some(rect);
                inner.scale = scale;
                let px_rect = PixelRect {
                    x: (rect[0] * scale).round() as i32,
                    y: (rect[1] * scale).round() as i32,
                    width: (rect[2] * scale).round().max(1.0) as u32,
                    height: (rect[3] * scale).round().max(1.0) as u32,
                };
                let _ = inner.controller.set_bounds(px_rect);
                let _ = inner.controller.sync();
                tx.live_only();
            })
            .on_visible_any(move |visible, _tx| {
                let mut inner = inner_vis.borrow_mut();
                let _ = inner.controller.set_visible(visible);
                let _ = inner.controller.sync();
            })
    }

    pub fn set_visible(&self, visible: bool) {
        let mut inner = self.inner.borrow_mut();
        let _ = inner.controller.set_visible(visible);
        let _ = inner.controller.sync();
    }

    pub fn set_focus(&self, focused: bool) {
        let mut inner = self.inner.borrow_mut();
        let _ = inner.controller.set_focus(focused);
    }

    pub fn notify_parent_moved(&self) {
        let mut inner = self.inner.borrow_mut();
        let _ = inner.controller.notify_parent_moved();
    }

    #[must_use]
    pub fn browser_id(&self) -> BrowserId {
        self.inner.borrow().browser_id
    }

    #[must_use]
    pub fn handle(&self) -> BrowserHandle {
        self.inner.borrow().controller.handle().clone()
    }

    #[must_use]
    pub fn ux(&self) -> BrowserUxState {
        self.inner.borrow().ux.clone()
    }

    #[must_use]
    pub fn pending_before_unload(&self) -> Option<BeforeUnloadPrompt> {
        self.inner.borrow().pending_before_unload
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        let inner = self.inner.borrow();
        inner.closed || !inner.controller.is_live()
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

    pub fn set_zoom_level(&self, level: f64) -> Result<CommandId, EngineError> {
        let clamped = level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        let mut inner = self.inner.borrow_mut();
        if let Ok(milli) = zoom_level_to_milli(clamped) {
            inner.ux.zoom_level_milli = milli;
        }
        inner
            .controller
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

    pub fn set_audio_muted(&self, muted: bool) -> Result<CommandId, EngineError> {
        self.inner.borrow_mut().ux.audio_muted = muted;
        self.handle().submit(BrowserCommand::SetAudioMuted(muted))
    }

    #[must_use]
    pub fn audio_muted(&self) -> bool {
        self.inner.borrow().ux.audio_muted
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
                inner.controller.handle().clone(),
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

    pub fn post_js_message(
        &self,
        payload_json: impl Into<String>,
    ) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::PostJsMessage {
            payload_json: payload_json.into(),
        })
    }

    /// Sends a zero-copy shared-memory binary payload to `window.rustCef.onBinaryMessage`.
    pub fn post_binary_message(
        &self,
        channel: impl Into<String>,
        payload: Vec<u8>,
    ) -> Result<CommandId, EngineError> {
        self.handle().submit(BrowserCommand::PostBinaryMessage {
            channel: channel.into(),
            payload,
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
        runtime.find(
            self.browser_id(),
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
        runtime.stop_finding(self.browser_id(), clear_selection)
    }

    pub fn open_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        runtime.open_devtools(self.browser_id())
    }

    pub fn close_devtools(&self, runtime: &Runtime) -> Result<(), EngineError> {
        runtime.close_dev_tools(self.browser_id())
    }

    pub fn resolve_before_unload(&self, allow: bool) -> Result<CommandId, EngineError> {
        let mut inner = self.inner.borrow_mut();
        let prompt = inner
            .pending_before_unload
            .take()
            .ok_or(EngineError::InvalidRequest)?;
        inner
            .controller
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
            .controller
            .handle()
            .submit(BrowserCommand::ResolveBeforeUnload { request, allow })
    }

    pub fn capture_screenshot_png(&self, timeout: Option<Duration>) -> AsyncOpFuture<Vec<u8>> {
        let inner = self.inner.borrow();
        capture_native_cdp_png(
            &inner.async_ops,
            inner.controller.runtime_bridge().as_ref(),
            timeout,
        )
    }

    pub fn retire(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.closed = true;
        inner.controller.retire();
        inner.async_ops.retire_and_cancel_all();
    }

    pub fn request_close(&self, mode: CloseMode) -> CloseTicket {
        let handle = self.handle();
        let ticket = handle.request_close(mode);
        self.retire();
        ticket
    }
}
