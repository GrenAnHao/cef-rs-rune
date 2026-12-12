//! Browser UX state, Find/Source/BeforeUnload state, and Rune event callbacks.

use cef_rs_core::{
    contracts::{
        BrowserCursor, ConsoleSeverity, DraggableRegionRect, NavigationSnapshot, RenderPreference,
        ShortcutId, zoom_level_to_milli,
    },
    find::FindStatus,
    host_capabilities::PopupRequest,
    js_bridge::{EvalOutcome, EvalRequestId},
    outbound_drag::{DragOperationMask, OutboundDragStart},
    ports::{BrowserEvent, PolicyAction, RequestId},
};

/// Current observable UI/navigation state of a [`crate::CefRuneBrowser`] or [`crate::RuneNativeCefBrowser`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserUxState {
    pub title: String,
    pub address: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub zoom_level_milli: i32,
    pub loading_progress_per_mille: u16,
    pub status_message: String,
    pub tooltip: String,
    pub audio_muted: bool,
    pub fullscreen: bool,
    pub favicon_urls: Vec<String>,
    pub cursor: BrowserCursor,
    pub focused: bool,
    pub policy_denied_count: u64,
    pub last_policy_denied: Option<PolicyAction>,
    pub renderer_crashed: bool,
    pub renderer_unresponsive: bool,
    pub gpu_device_lost: bool,
    pub gpu_recovery_count: u64,
    pub observed_backend: Option<RenderPreference>,
    pub draggable_regions: Vec<DraggableRegionRect>,
}

impl BrowserUxState {
    pub fn apply_snapshot(&mut self, nav: &NavigationSnapshot) {
        self.title = nav.title.clone();
        self.address = nav.address.clone();
        self.is_loading = nav.is_loading;
        self.can_go_back = nav.can_go_back;
        self.can_go_forward = nav.can_go_forward;
        self.zoom_level_milli = nav.zoom_level_milli;
        self.cursor = nav.cursor;
        self.audio_muted = nav.audio_muted;
        self.fullscreen = nav.fullscreen;
    }

    #[must_use]
    pub fn zoom_percent(&self) -> u32 {
        let level = f64::from(self.zoom_level_milli) / 1000.0;
        (1.2_f64.powf(level) * 100.0).round().clamp(25.0, 500.0) as u32
    }

    pub fn set_zoom_level(&mut self, level: f64) {
        if let Ok(milli) = zoom_level_to_milli(level) {
            self.zoom_level_milli = milli;
        }
    }
}

/// Current Find-in-Page UI state.
#[derive(Clone, Debug, Default)]
pub struct FindUiState {
    pub active: bool,
    pub query: String,
    pub last_status: Option<FindStatus>,
}

/// Current View-Source capture UI state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceViewState {
    pub last_source: Option<String>,
    pub last_error: Option<String>,
}

/// Pending JS `beforeunload` prompt waiting for host decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeforeUnloadPrompt {
    pub request: RequestId,
    pub is_reload: bool,
}

/// Binary shared-memory IPC frame delivered from `window.rustCef.postBinary(...)`.
#[derive(Clone, PartialEq, Eq)]
pub struct BinaryMessageItem {
    pub origin: String,
    pub channel: String,
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for BinaryMessageItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinaryMessageItem")
            .field("origin", &self.origin)
            .field("channel", &self.channel)
            .field("payload_bytes", &self.payload.len())
            .finish()
    }
}

/// Summary returned from [`crate::CefRuneBrowser::poll`] and [`crate::RuneNativeCefBrowser::poll`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserPollSummary {
    pub frame_updated: bool,
    pub ux_changed: bool,
    pub js_events: usize,
    pub before_unload_prompt: Option<BeforeUnloadPrompt>,
    pub popup_requested: Vec<PopupRequest>,
    pub shortcuts_triggered: Vec<ShortcutId>,
    pub close_cancelled: bool,
    pub draggable_regions_changed: bool,
    pub console_messages: Vec<ConsoleLogItem>,
    pub js_messages: Vec<String>,
    pub binary_messages: Vec<BinaryMessageItem>,
    pub eval_completed: Vec<(EvalRequestId, EvalOutcome)>,
    pub renderer_terminated: bool,
    pub gpu_device_lost: bool,
    pub gpu_recovered: bool,
    pub gpu_recovery_failed: bool,
}

/// Console log item forwarded through [`RuneBrowserCallbacks`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleLogItem {
    pub severity: ConsoleSeverity,
    pub message: String,
    pub line: i32,
}

/// Plain Rust callbacks invoked during `poll` (outside any internal `RefCell` borrow).
#[derive(Default)]
#[allow(clippy::type_complexity)]
pub struct RuneBrowserCallbacks {
    pub on_address_changed: Option<Box<dyn FnMut(&str)>>,
    pub on_title_changed: Option<Box<dyn FnMut(&str)>>,
    pub on_popup_requested: Option<Box<dyn FnMut(PopupRequest)>>,
    pub on_console_message: Option<Box<dyn FnMut(ConsoleLogItem)>>,
    pub on_js_message: Option<Box<dyn FnMut(String)>>,
    pub on_binary_message: Option<Box<dyn FnMut(&str, &[u8])>>,
    pub on_eval_completed: Option<Box<dyn FnMut(EvalRequestId, EvalOutcome)>>,
    pub on_take_focus: Option<Box<dyn FnMut(bool)>>,
    pub on_before_unload: Option<Box<dyn FnMut(BeforeUnloadPrompt)>>,
    pub on_shortcut: Option<Box<dyn FnMut(ShortcutId)>>,
    pub on_close_cancelled: Option<Box<dyn FnMut()>>,
    pub on_draggable_regions_changed: Option<Box<dyn FnMut(&[DraggableRegionRect])>>,
}

#[derive(Default)]
pub(crate) struct UxEventBatch {
    pub address: Option<String>,
    pub title: Option<String>,
    pub console: Vec<ConsoleLogItem>,
    pub focus: Option<bool>,
    pub popups: Vec<PopupRequest>,
    pub shortcuts: Vec<ShortcutId>,
    pub close_cancelled: bool,
    pub draggable_regions_changed: bool,
    pub outbound_drag_starts: Vec<OutboundDragStart>,
    pub outbound_drag_cursor: Option<DragOperationMask>,
    pub renderer_terminated: bool,
    pub gpu_device_lost: bool,
    pub gpu_recovered: bool,
    pub gpu_recovery_failed: bool,
}

/// Dispatches non-surface [`BrowserEvent`]s into [`BrowserUxState`] and
/// collects side-effect callbacks for execution after state borrows release.
pub(crate) fn apply_ux_event(
    ux: &mut BrowserUxState,
    pending_before_unload: &mut Option<BeforeUnloadPrompt>,
    batch: &mut UxEventBatch,
    event: BrowserEvent,
) {
    match event {
        BrowserEvent::TitleChanged(t) => {
            ux.title = t.clone();
            batch.title = Some(t);
        }
        BrowserEvent::AddressChanged(a) => {
            ux.address = a.clone();
            batch.address = Some(a);
        }
        BrowserEvent::StatusMessageChanged(s) => {
            ux.status_message = s;
        }
        BrowserEvent::TooltipChanged(t) => {
            ux.tooltip = t;
        }
        BrowserEvent::FaviconUrlsChanged(urls) => {
            ux.favicon_urls = urls;
        }
        BrowserEvent::FullscreenModeChanged(fs) => {
            ux.fullscreen = fs;
        }
        BrowserEvent::LoadingProgressChanged(per_mille) => {
            ux.loading_progress_per_mille = per_mille;
        }
        BrowserEvent::LoadingChanged {
            loading,
            can_go_back,
            can_go_forward,
        } => {
            ux.is_loading = loading;
            ux.can_go_back = can_go_back;
            ux.can_go_forward = can_go_forward;
        }
        BrowserEvent::ZoomLevelChanged(milli) => {
            ux.zoom_level_milli = milli;
        }
        BrowserEvent::AudioMutedChanged(muted) => {
            ux.audio_muted = muted;
        }
        BrowserEvent::FocusTaken { next } => {
            ux.focused = false;
            batch.focus = Some(next);
        }
        BrowserEvent::GotFocus => {
            ux.focused = true;
        }
        BrowserEvent::PopupRequested(req) => {
            batch.popups.push(req);
        }
        BrowserEvent::ConsoleMessage {
            severity,
            message,
            line,
        } => {
            batch.console.push(ConsoleLogItem {
                severity,
                message,
                line,
            });
        }
        BrowserEvent::PolicyDenied { action } => {
            ux.policy_denied_count = ux.policy_denied_count.saturating_add(1);
            ux.last_policy_denied = Some(action);
        }
        BrowserEvent::CursorChanged(cursor) => {
            ux.cursor = cursor;
        }
        BrowserEvent::RenderViewReady => {
            ux.renderer_crashed = false;
            ux.renderer_unresponsive = false;
        }
        BrowserEvent::Unresponsive => {
            ux.renderer_unresponsive = true;
        }
        BrowserEvent::Responsive => {
            ux.renderer_unresponsive = false;
        }
        BrowserEvent::RendererTerminated { .. } => {
            ux.renderer_crashed = true;
            ux.renderer_unresponsive = false;
            batch.renderer_terminated = true;
        }
        BrowserEvent::CaptureFailed(cef_rs_core::ports::EngineError::Capture {
            kind: cef_rs_core::ports::CaptureFailureKind::DeviceRemoved,
            ..
        }) => {
            ux.gpu_device_lost = true;
            batch.gpu_device_lost = true;
        }
        BrowserEvent::GpuCaptureRecovered => {
            ux.gpu_device_lost = false;
            ux.gpu_recovery_count = ux.gpu_recovery_count.saturating_add(1);
            batch.gpu_recovered = true;
        }
        BrowserEvent::GpuCaptureRecoveryFailed { .. } => {
            ux.gpu_device_lost = true;
            batch.gpu_recovery_failed = true;
        }
        BrowserEvent::HostShortcutTriggered { id } => {
            batch.shortcuts.push(id);
        }
        BrowserEvent::DraggableRegionsChanged(regions) => {
            ux.draggable_regions = regions;
            batch.draggable_regions_changed = true;
        }
        BrowserEvent::CloseCancelled => {
            *pending_before_unload = None;
            batch.close_cancelled = true;
        }
        BrowserEvent::BeforeUnloadRequested { request, is_reload } => {
            *pending_before_unload = Some(BeforeUnloadPrompt { request, is_reload });
        }
        BrowserEvent::StartOutboundDrag(start) => {
            batch.outbound_drag_starts.push(start);
        }
        BrowserEvent::OutboundDragCursorChanged(op) => {
            batch.outbound_drag_cursor = Some(op);
        }
        _ => {}
    }
}

pub(crate) fn invoke_ux_callbacks(
    callbacks: &mut RuneBrowserCallbacks,
    batch: &UxEventBatch,
    draggable_regions: &[DraggableRegionRect],
    before_unload: Option<BeforeUnloadPrompt>,
    js_msgs: &[String],
    binary_msgs: &[BinaryMessageItem],
    eval_cbs: &[(EvalRequestId, EvalOutcome)],
) {
    if let Some(addr) = batch.address.as_deref()
        && let Some(cb) = callbacks.on_address_changed.as_mut()
    {
        cb(addr);
    }
    if let Some(title) = batch.title.as_deref()
        && let Some(cb) = callbacks.on_title_changed.as_mut()
    {
        cb(title);
    }
    if let Some(cb) = callbacks.on_console_message.as_mut() {
        for item in &batch.console {
            cb(item.clone());
        }
    }
    if let Some(next) = batch.focus
        && let Some(cb) = callbacks.on_take_focus.as_mut()
    {
        cb(next);
    }
    if let Some(cb) = callbacks.on_popup_requested.as_mut() {
        for req in &batch.popups {
            cb(req.clone());
        }
    }
    if let Some(cb) = callbacks.on_shortcut.as_mut() {
        for id in &batch.shortcuts {
            cb(*id);
        }
    }
    if batch.close_cancelled
        && let Some(cb) = callbacks.on_close_cancelled.as_mut()
    {
        cb();
    }
    if batch.draggable_regions_changed
        && let Some(cb) = callbacks.on_draggable_regions_changed.as_mut()
    {
        cb(draggable_regions);
    }
    if let Some(prompt) = before_unload
        && let Some(cb) = callbacks.on_before_unload.as_mut()
    {
        cb(prompt);
    }
    if let Some(cb) = callbacks.on_js_message.as_mut() {
        for msg in js_msgs {
            cb(msg.clone());
        }
    }
    if let Some(cb) = callbacks.on_binary_message.as_mut() {
        for item in binary_msgs {
            cb(&item.channel, &item.payload);
        }
    }
    if let Some(cb) = callbacks.on_eval_completed.as_mut() {
        for (id, outcome) in eval_cbs {
            cb(*id, outcome.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cef_rs_core::contracts::{BrowserId, RuntimeGeneration};

    #[test]
    fn apply_ux_event_handles_shortcuts_draggable_regions_and_close_cancelled() {
        let b = BrowserId::new(RuntimeGeneration::new(1), 1);
        let mut ux = BrowserUxState::default();
        let mut pending = Some(BeforeUnloadPrompt {
            request: RequestId {
                browser: b,
                sequence: 9,
            },
            is_reload: false,
        });
        let mut batch = UxEventBatch::default();

        apply_ux_event(
            &mut ux,
            &mut pending,
            &mut batch,
            BrowserEvent::HostShortcutTriggered { id: ShortcutId(4) },
        );
        apply_ux_event(
            &mut ux,
            &mut pending,
            &mut batch,
            BrowserEvent::DraggableRegionsChanged(vec![DraggableRegionRect {
                x: 10,
                y: 20,
                width: 100,
                height: 30,
                draggable: true,
            }]),
        );
        apply_ux_event(
            &mut ux,
            &mut pending,
            &mut batch,
            BrowserEvent::CloseCancelled,
        );

        assert_eq!(batch.shortcuts, vec![ShortcutId(4)]);
        assert!(batch.draggable_regions_changed);
        assert_eq!(ux.draggable_regions.len(), 1);
        assert!(batch.close_cancelled);
        assert_eq!(pending, None);
    }

    #[test]
    fn apply_ux_event_captures_outbound_drag_start_and_cursor() {
        use cef_rs_core::outbound_drag::{
            DRAG_OP_COPY, DRAG_OP_MOVE, DragSessionId, DraggedPayload,
        };

        let b = BrowserId::new(RuntimeGeneration::new(1), 2);
        let mut ux = BrowserUxState::default();
        let mut pending = None;
        let mut batch = UxEventBatch::default();

        let start = OutboundDragStart {
            drag_id: DragSessionId {
                browser: b,
                sequence: 7,
            },
            payload: DraggedPayload::bounded(Some("drag me"), None, None, Vec::new()),
            allowed_ops: DragOperationMask(DRAG_OP_COPY | DRAG_OP_MOVE),
            x: 24,
            y: 48,
        };
        apply_ux_event(
            &mut ux,
            &mut pending,
            &mut batch,
            BrowserEvent::StartOutboundDrag(start.clone()),
        );
        apply_ux_event(
            &mut ux,
            &mut pending,
            &mut batch,
            BrowserEvent::OutboundDragCursorChanged(DragOperationMask::MOVE),
        );

        assert_eq!(batch.outbound_drag_starts, vec![start]);
        assert_eq!(batch.outbound_drag_cursor, Some(DragOperationMask::MOVE));
    }
}

/// Returns true for lifecycle/fault events delivered exclusively via `take_view_events()`
/// (avoiding duplicate processing of UX events that are already drained by `take_ux_events()`).
#[must_use]
pub(crate) fn is_view_lifecycle_or_fault_event(event: &BrowserEvent) -> bool {
    matches!(
        event,
        BrowserEvent::Created
            | BrowserEvent::CreateFailed(_)
            | BrowserEvent::Closed
            | BrowserEvent::CloseCancelled
            | BrowserEvent::BeforeUnloadRequested { .. }
            | BrowserEvent::RenderViewReady
            | BrowserEvent::RendererTerminated { .. }
            | BrowserEvent::Unresponsive
            | BrowserEvent::Responsive
            | BrowserEvent::PolicyDenied { .. }
            | BrowserEvent::LoadStarted { .. }
            | BrowserEvent::LoadFinished { .. }
            | BrowserEvent::LoadFailed { .. }
            | BrowserEvent::LoadCancelled { .. }
            | BrowserEvent::LoadingChanged { .. }
            | BrowserEvent::CaptureFailed(_)
            | BrowserEvent::GpuCaptureRecovered
            | BrowserEvent::GpuCaptureRecoveryFailed { .. }
    )
}
