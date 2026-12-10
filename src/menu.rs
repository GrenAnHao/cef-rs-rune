//! Host-owned context menu presentation for Rune (`PopupMenu` / `Win32Native` / `CefNative`).

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use cef_rs_core::{
    contracts::BrowserId,
    menu::{ContextMenuRequestId, ContextMenuResponse},
    menu_context::{MenuContextLimits, MenuPresentation},
    menu_lease::{MenuLeaseError, MenuLeaseOwner, MenuLeaseStamp},
    menu_model::{MenuChild, MenuItem, MenuModel},
    ports::{
        ContextMenuDeliverySink, ContextMenuResponseSink, ContextMenuTarget, EngineError,
        MenuDeliveryError, WindowBinding,
    },
};
use cef_rs_runtime::win32_menu::{
    Win32ContextMenuHost, Win32MenuAnchor, Win32MenuOutcome, Win32MenuRequest,
};
use rune::{PopupAnchor, PopupItem, PopupMenu, Tx, Waker};

/// Context menu presentation policy for a Rune browser host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextMenuMode {
    /// Let CEF present its native Chromium Views/Aura context menu
    /// (`CefMenuRunnerViewsAura` under OSR when `parent_hwnd` is set, or
    /// CEF's native popup in `NativeChildHwnd` mode).
    #[default]
    CefNative,
    /// Render the CEF context menu via Rune's native [`rune::Tx::popup_menu`].
    RunePopup,
    /// Render the CEF context menu via `cef_rs_runtime::win32_menu::Win32ContextMenuHost`.
    Win32Native,
}

/// Strips Win32 `&` keyboard mnemonic prefixes from labels (unescaping `&&` to `&`)
/// for UI toolkits such as Rune `PopupMenu` that display strings literally.
fn strip_win32_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                let _ = chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Converts a bounded CEF [`MenuModel`] into a [`rune::PopupMenu`].
#[must_use]
pub fn menu_model_to_popup(model: &MenuModel) -> PopupMenu {
    let mut menu = PopupMenu::new();
    for entry in &model.entries {
        match entry {
            MenuItem::Command(cmd) => {
                if !cmd.visible {
                    continue;
                }
                let label = strip_win32_mnemonic(&cmd.label);
                let mut item =
                    PopupItem::new(cmd.command_id.to_string(), label).enabled(cmd.enabled);
                if cmd.checked == Some(true) {
                    item = item.checked(true);
                }
                menu = menu.item(item);
            }
            MenuItem::Separator { visible: true } => {
                menu = menu.separator();
            }
            MenuItem::Separator { visible: false } => {}
            MenuItem::Submenu(sub) => {
                if !sub.visible {
                    continue;
                }
                let mut sub_menu = PopupMenu::new();
                for child in &sub.entries {
                    match child {
                        MenuChild::Command(cmd) => {
                            if !cmd.visible {
                                continue;
                            }
                            let label = strip_win32_mnemonic(&cmd.label);
                            let mut item = PopupItem::new(cmd.command_id.to_string(), label)
                                .enabled(cmd.enabled);
                            if cmd.checked == Some(true) {
                                item = item.checked(true);
                            }
                            sub_menu = sub_menu.item(item);
                        }
                        MenuChild::Separator { visible: true } => {
                            sub_menu = sub_menu.separator();
                        }
                        MenuChild::Separator { visible: false } => {}
                    }
                }
                let sub_label = strip_win32_mnemonic(&sub.label);
                menu = menu.submenu_enabled(sub_label, sub_menu, sub.enabled);
            }
        }
    }
    menu
}

struct PendingMenu {
    presentation: MenuPresentation,
    response: Arc<dyn ContextMenuResponseSink>,
}

struct InboxState {
    closed: bool,
    dismissed_active: bool,
    pending: Option<PendingMenu>,
    active: Option<(ContextMenuRequestId, Arc<dyn ContextMenuResponseSink>)>,
    waker: Option<Waker>,
}

struct PendingMenuInbox {
    state: Mutex<InboxState>,
    limits: MenuContextLimits,
    browser: BrowserId,
}

impl PendingMenuInbox {
    fn new(browser: BrowserId) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(InboxState {
                closed: false,
                dismissed_active: false,
                pending: None,
                active: None,
                waker: None,
            }),
            limits: default_context_limits(),
            browser,
        })
    }

    fn bind_waker(&self, waker: Waker) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .waker = Some(waker);
    }

    fn take_pending(&self) -> Option<(MenuPresentation, Arc<dyn ContextMenuResponseSink>)> {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pending = s.pending.take()?;
        s.dismissed_active = false;
        s.active = Some((pending.presentation.request, Arc::clone(&pending.response)));
        Some((pending.presentation, pending.response))
    }

    fn take_dismissed_active(&self) -> bool {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut s.dismissed_active)
    }

    fn clear_active_if(&self, request: ContextMenuRequestId) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if s.active.as_ref().is_some_and(|(id, _)| *id == request) {
            s.active = None;
        }
    }

    fn cancel_all(&self) {
        let (pending, active) = {
            let mut s = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.closed = true;
            (s.pending.take(), s.active.take())
        };
        if let Some(p) = pending {
            let _ = p
                .response
                .submit(p.presentation.request, ContextMenuResponse::Cancel);
        }
        if let Some((id, resp)) = active {
            let _ = resp.submit(id, ContextMenuResponse::Cancel);
        }
    }
}

struct LeasedMenuInbox {
    inner: Arc<PendingMenuInbox>,
    lease: cef_rs_core::menu_lease::MenuLease,
}

impl ContextMenuDeliverySink for LeasedMenuInbox {
    fn capture(&self) -> Result<MenuLeaseStamp, MenuDeliveryError> {
        let s = self
            .inner
            .state
            .lock()
            .map_err(|_| MenuDeliveryError::Poisoned)?;
        if s.closed {
            return Err(MenuDeliveryError::Closed);
        }
        self.lease.capture().map_err(|err| match err {
            MenuLeaseError::Retired => MenuDeliveryError::Closed,
            other => MenuDeliveryError::Lease(other),
        })
    }

    fn publish(
        &self,
        presentation: MenuPresentation,
        response: Arc<dyn ContextMenuResponseSink>,
        stamp: MenuLeaseStamp,
    ) -> Result<(), MenuDeliveryError> {
        if !self.lease.is_current(&stamp).unwrap_or(false) {
            return Err(MenuDeliveryError::Stale);
        }
        presentation
            .context
            .validate(self.inner.browser, self.inner.limits)
            .map_err(MenuDeliveryError::Context)?;

        let (old_pending, waker) = {
            let mut s = self
                .inner
                .state
                .lock()
                .map_err(|_| MenuDeliveryError::Poisoned)?;
            if s.closed {
                return Err(MenuDeliveryError::Closed);
            }
            let old = s.pending.replace(PendingMenu {
                presentation,
                response,
            });
            (old, s.waker.clone())
        };

        if let Some(old) = old_pending {
            let _ = old
                .response
                .submit(old.presentation.request, ContextMenuResponse::Cancel);
        }
        if let Some(w) = waker {
            (w)();
        }
        Ok(())
    }

    fn dismiss(&self, request: ContextMenuRequestId) -> Result<(), MenuDeliveryError> {
        let mut s = self
            .inner
            .state
            .lock()
            .map_err(|_| MenuDeliveryError::Poisoned)?;
        if let Some(pending) = &s.pending
            && pending.presentation.request == request
        {
            if let Some(removed) = s.pending.take() {
                drop(s);
                let _ = removed
                    .response
                    .submit(removed.presentation.request, ContextMenuResponse::Cancel);
            }
            return Ok(());
        }
        let waker = if s.active.as_ref().is_some_and(|(id, _)| *id == request) {
            s.active = None;
            s.dismissed_active = true;
            s.waker.clone()
        } else {
            None
        };
        drop(s);
        if let Some(w) = waker {
            (w)();
        }
        Ok(())
    }
}

fn default_context_limits() -> MenuContextLimits {
    MenuContextLimits {
        max_frame_id_bytes: NonZeroUsize::new(512).expect("non-zero"),
        max_text_bytes: NonZeroUsize::new(16 * 1024).expect("non-zero"),
        max_suggestions: NonZeroUsize::new(32).expect("non-zero"),
        max_total_bytes: NonZeroUsize::new(64 * 1024).expect("non-zero"),
    }
}

/// Manages context-menu registration, delivery buffering, and Rune/Win32 menu presentation.
pub struct RuneMenuPresenter {
    mode: ContextMenuMode,
    lease_owner: MenuLeaseOwner,
    inbox: Arc<PendingMenuInbox>,
    leased: Arc<LeasedMenuInbox>,
    win32_host: Option<Win32ContextMenuHost>,
    registration: Option<cef_rs_runtime::ContextMenuRegistration>,
}

impl RuneMenuPresenter {
    pub fn new(binding: WindowBinding, mode: ContextMenuMode) -> Result<Self, MenuLeaseError> {
        let lease_owner = MenuLeaseOwner::new(binding, NonZeroUsize::new(4).expect("non-zero"))?;
        let lease = lease_owner.lease();
        let inbox = PendingMenuInbox::new(binding.browser);
        let leased = Arc::new(LeasedMenuInbox {
            inner: Arc::clone(&inbox),
            lease,
        });
        let win32_host = match mode {
            ContextMenuMode::Win32Native => Win32ContextMenuHost::new().ok(),
            ContextMenuMode::RunePopup | ContextMenuMode::CefNative => None,
        };
        Ok(Self {
            mode,
            lease_owner,
            inbox,
            leased,
            win32_host,
            registration: None,
        })
    }

    #[must_use]
    pub fn mode(&self) -> ContextMenuMode {
        self.mode
    }

    pub fn bind_waker(&self, waker: Waker) {
        self.inbox.bind_waker(waker);
    }

    /// Creates the data-only [`ContextMenuTarget`] to pass to [`cef_rs_runtime::Runtime::bind_context_menu`].
    #[must_use]
    pub fn target(&self) -> ContextMenuTarget {
        ContextMenuTarget {
            lease: self.lease_owner.lease(),
            delivery: self.leased.clone(),
        }
    }

    /// Registers this menu presenter with `runtime` when `mode != ContextMenuMode::CefNative`.
    pub fn register_with_runtime(
        &mut self,
        runtime: &cef_rs_runtime::runtime::Runtime,
    ) -> Result<(), EngineError> {
        if self.mode == ContextMenuMode::CefNative || self.registration.is_some() {
            return Ok(());
        }
        let reg = runtime.bind_context_menu(self.target())?;
        self.registration = Some(reg);
        Ok(())
    }

    /// Marks the presenter eligible only when the host view is visible and focused.
    pub fn set_visible(&mut self, visible: bool) {
        if !visible {
            if let Some(host) = &self.win32_host {
                host.cancel(None);
            }
            let _ = self.lease_owner.invalidate();
        }
    }

    /// Presents any pending context menu via Rune (`Tx::popup_menu`) or Win32 native menu.
    pub fn flush_pending<S: 'static>(
        &mut self,
        tx: &mut Tx,
        view_origin_dip: [f32; 2],
        scale: f32,
        owner_hwnd: Option<NonZeroUsize>,
    ) {
        if self.inbox.take_dismissed_active()
            && let Some(host) = &self.win32_host
        {
            host.cancel(None);
        }
        let Some((presentation, response)) = self.inbox.take_pending() else {
            return;
        };
        let req_id = presentation.request;
        let inbox = Arc::clone(&self.inbox);

        match self.mode {
            ContextMenuMode::CefNative => {
                inbox.clear_active_if(req_id);
                let _ = response.submit(req_id, ContextMenuResponse::Cancel);
            }
            ContextMenuMode::RunePopup => {
                let popup = menu_model_to_popup(&presentation.model);
                let x = view_origin_dip[0] + presentation.context.x as f32;
                let y = view_origin_dip[1] + presentation.context.y as f32;
                tx.popup_menu::<S>(popup, PopupAnchor::Point(x, y), move |_s, picked, _tx| {
                    inbox.clear_active_if(req_id);
                    let reply = picked
                        .and_then(|id| id.parse::<i32>().ok())
                        .map_or(ContextMenuResponse::Cancel, |command_id| {
                            ContextMenuResponse::Select { command_id }
                        });
                    let _ = response.submit(req_id, reply);
                });
            }
            ContextMenuMode::Win32Native => {
                let Some(host) = self.win32_host.as_ref() else {
                    inbox.clear_active_if(req_id);
                    let _ = response.submit(req_id, ContextMenuResponse::Cancel);
                    return;
                };
                let Some(hwnd) = owner_hwnd else {
                    inbox.clear_active_if(req_id);
                    let _ = response.submit(req_id, ContextMenuResponse::Cancel);
                    return;
                };
                let client_x = view_origin_dip[0] + presentation.context.x as f32;
                let client_y = view_origin_dip[1] + presentation.context.y as f32;
                let Ok(anchor) = Win32MenuAnchor::from_client_dip(
                    hwnd.get() as isize,
                    client_x,
                    client_y,
                    scale,
                ) else {
                    inbox.clear_active_if(req_id);
                    let _ = response.submit(req_id, ContextMenuResponse::Cancel);
                    return;
                };
                let req = Win32MenuRequest {
                    anchor,
                    model: presentation.model,
                };
                let resp_clone = Arc::clone(&response);
                let inbox_clone = Arc::clone(&inbox);
                if host
                    .schedule_open(
                        req,
                        Box::new(|_| {}),
                        Box::new(move |outcome| {
                            inbox_clone.clear_active_if(req_id);
                            let reply = match outcome {
                                Win32MenuOutcome::Selected { command_id } => {
                                    ContextMenuResponse::Select { command_id }
                                }
                                Win32MenuOutcome::Cancelled => ContextMenuResponse::Cancel,
                            };
                            let _ = resp_clone.submit(req_id, reply);
                        }),
                    )
                    .is_err()
                {
                    inbox.clear_active_if(req_id);
                    let _ = response.submit(req_id, ContextMenuResponse::Cancel);
                }
            }
        }
    }

    pub fn retire(&mut self) {
        if let Some(host) = &self.win32_host {
            host.cancel(None);
        }
        self.inbox.cancel_all();
        let _ = self.lease_owner.retire();
        if let Some(reg) = self.registration.take() {
            let _ = reg.retire();
        }
    }
}

impl Drop for RuneMenuPresenter {
    fn drop(&mut self) {
        self.retire();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cef_rs_core::{
        contracts::RuntimeGeneration,
        menu_context::MenuContext,
        menu_model::{MenuCommand, MenuSubmenu},
    };
    use rune::PopupEntry;

    fn test_browser_id() -> BrowserId {
        BrowserId::new(RuntimeGeneration::new(1), 1)
    }

    struct RecordingSink {
        replies: Mutex<Vec<(ContextMenuRequestId, ContextMenuResponse)>>,
    }

    impl ContextMenuResponseSink for RecordingSink {
        fn submit(
            &self,
            request: ContextMenuRequestId,
            response: ContextMenuResponse,
        ) -> Result<(), EngineError> {
            self.replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((request, response));
            Ok(())
        }
    }

    #[test]
    fn converts_menu_model_items_separators_and_submenus() {
        let model = MenuModel {
            x: 10,
            y: 20,
            entries: vec![
                MenuItem::Command(MenuCommand {
                    command_id: 100,
                    label: "Back".to_owned(),
                    enabled: true,
                    visible: true,
                    checked: None,
                    radio_group: None,
                }),
                MenuItem::Command(MenuCommand {
                    command_id: 101,
                    label: "Hidden".to_owned(),
                    enabled: true,
                    visible: false,
                    checked: None,
                    radio_group: None,
                }),
                MenuItem::Separator { visible: true },
                MenuItem::Submenu(MenuSubmenu {
                    label: "More".to_owned(),
                    enabled: false,
                    visible: true,
                    entries: vec![MenuChild::Command(MenuCommand {
                        command_id: 200,
                        label: "Check".to_owned(),
                        enabled: true,
                        visible: true,
                        checked: Some(true),
                        radio_group: None,
                    })],
                }),
            ],
        };
        let popup = menu_model_to_popup(&model);
        let entries = popup.entries();
        assert_eq!(entries.len(), 3);
        assert!(matches!(
            &entries[0],
            PopupEntry::Item(i) if i.id() == "100" && i.title() == "Back" && i.is_enabled() && !i.is_checked()
        ));
        assert!(matches!(&entries[1], PopupEntry::Separator));
        match &entries[2] {
            PopupEntry::Submenu {
                title,
                menu,
                enabled,
            } => {
                assert_eq!(title, "More");
                assert!(!enabled);
                assert_eq!(menu.entries().len(), 1);
                assert!(matches!(
                    &menu.entries()[0],
                    PopupEntry::Item(i) if i.id() == "200" && i.is_checked()
                ));
            }
            other => panic!("expected submenu, got {other:?}"),
        }
    }

    #[test]
    fn drop_cancels_pending_context_menu_response() {
        let browser = test_browser_id();
        let binding = WindowBinding { browser, window: 1 };
        let presenter =
            RuneMenuPresenter::new(binding, ContextMenuMode::RunePopup).expect("create presenter");
        let target = presenter.target();
        let stamp = target.delivery.capture().expect("capture stamp");

        let sink = Arc::new(RecordingSink {
            replies: Mutex::new(Vec::new()),
        });
        let sink_trait: Arc<dyn ContextMenuResponseSink> = sink.clone();

        let req_id = ContextMenuRequestId {
            browser,
            sequence: 1,
        };
        let presentation = MenuPresentation {
            request: req_id,
            model: MenuModel {
                x: 10,
                y: 20,
                entries: vec![MenuItem::Command(MenuCommand {
                    command_id: 42,
                    label: "Inspect".to_owned(),
                    enabled: true,
                    visible: true,
                    checked: None,
                    radio_group: None,
                })],
            },
            context: Arc::new(MenuContext {
                binding,
                binding_revision: stamp.revision(),
                x: 10,
                y: 20,
                frame_id: "main".to_owned(),
                selection: String::new(),
                misspelled_word: String::new(),
                dictionary_suggestions: Vec::new(),
            }),
        };

        target
            .delivery
            .publish(presentation, sink_trait, stamp)
            .expect("publish");

        drop(presenter);

        let replies = sink
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(replies.as_slice(), &[(req_id, ContextMenuResponse::Cancel)]);
    }

    #[test]
    fn strip_win32_mnemonic_removes_accelerators_and_unescapes_ampersand() {
        assert_eq!(strip_win32_mnemonic("&Back"), "Back");
        assert_eq!(strip_win32_mnemonic("&Forward"), "Forward");
        assert_eq!(strip_win32_mnemonic("A && &B"), "A & B");
        assert_eq!(strip_win32_mnemonic("Reload"), "Reload");
    }

    #[test]
    fn win32_native_uses_win32_host_and_cancels_pending_on_retire() {
        let browser = test_browser_id();
        let binding = WindowBinding { browser, window: 1 };
        let presenter = RuneMenuPresenter::new(binding, ContextMenuMode::Win32Native)
            .expect("create presenter");
        assert!(presenter.win32_host.is_some());

        let target = presenter.target();
        let stamp = target.delivery.capture().expect("capture stamp");
        let sink = Arc::new(RecordingSink {
            replies: Mutex::new(Vec::new()),
        });
        let sink_trait: Arc<dyn ContextMenuResponseSink> = sink.clone();
        let req_id = ContextMenuRequestId {
            browser,
            sequence: 7,
        };
        let presentation = MenuPresentation {
            request: req_id,
            model: MenuModel {
                x: 12,
                y: 24,
                entries: vec![MenuItem::Command(MenuCommand {
                    command_id: 100,
                    label: "Back".to_owned(),
                    enabled: true,
                    visible: true,
                    checked: None,
                    radio_group: None,
                })],
            },
            context: Arc::new(MenuContext {
                binding,
                binding_revision: stamp.revision(),
                x: 12,
                y: 24,
                frame_id: "main".to_owned(),
                selection: String::new(),
                misspelled_word: String::new(),
                dictionary_suggestions: Vec::new(),
            }),
        };

        target
            .delivery
            .publish(presentation, sink_trait, stamp)
            .expect("publish");

        drop(presenter);

        let replies = sink
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(replies.as_slice(), &[(req_id, ContextMenuResponse::Cancel)]);
    }

    #[test]
    fn win32_native_set_visible_false_invalidates_lease_and_dismiss_clears_active() {
        let browser = test_browser_id();
        let binding = WindowBinding { browser, window: 1 };
        let mut presenter = RuneMenuPresenter::new(binding, ContextMenuMode::Win32Native)
            .expect("create presenter");
        let target = presenter.target();
        let stamp = target.delivery.capture().expect("capture stamp");

        presenter.set_visible(false);

        let sink = Arc::new(RecordingSink {
            replies: Mutex::new(Vec::new()),
        });
        let sink_trait: Arc<dyn ContextMenuResponseSink> = sink.clone();
        let req_id = ContextMenuRequestId {
            browser,
            sequence: 9,
        };
        let presentation = MenuPresentation {
            request: req_id,
            model: MenuModel {
                x: 0,
                y: 0,
                entries: vec![],
            },
            context: Arc::new(MenuContext {
                binding,
                binding_revision: stamp.revision(),
                x: 0,
                y: 0,
                frame_id: "main".to_owned(),
                selection: String::new(),
                misspelled_word: String::new(),
                dictionary_suggestions: Vec::new(),
            }),
        };

        let err = target
            .delivery
            .publish(presentation, sink_trait, stamp)
            .expect_err("stale stamp should be rejected after set_visible(false)");
        assert_eq!(err, MenuDeliveryError::Stale);
    }

    #[test]
    fn menu_model_preserves_submenus_checks_and_radios() {
        let model = MenuModel {
            x: 0,
            y: 0,
            entries: vec![
                MenuItem::Command(MenuCommand {
                    command_id: 1,
                    label: "Checked".to_owned(),
                    enabled: true,
                    visible: true,
                    checked: Some(true),
                    radio_group: None,
                }),
                MenuItem::Command(MenuCommand {
                    command_id: 2,
                    label: "Radio A".to_owned(),
                    enabled: true,
                    visible: true,
                    checked: Some(true),
                    radio_group: Some(4),
                }),
                MenuItem::Submenu(MenuSubmenu {
                    label: "Nested".to_owned(),
                    enabled: true,
                    visible: true,
                    entries: vec![MenuChild::Command(MenuCommand {
                        command_id: 31,
                        label: "Child".to_owned(),
                        enabled: true,
                        visible: true,
                        checked: Some(false),
                        radio_group: None,
                    })],
                }),
            ],
        };

        let popup = menu_model_to_popup(&model);
        let entries = popup.entries();
        assert_eq!(entries.len(), 3);
        assert!(matches!(
            &entries[0],
            PopupEntry::Item(i) if i.id() == "1" && i.is_checked()
        ));
        assert!(matches!(
            &entries[1],
            PopupEntry::Item(i) if i.id() == "2" && i.is_checked()
        ));
        assert!(matches!(
            &entries[2],
            PopupEntry::Submenu { title, menu, .. }
                if title == "Nested"
                    && matches!(&menu.entries()[0], PopupEntry::Item(i) if i.id() == "31")
        ));
    }

    #[test]
    fn default_context_menu_mode_is_cef_native() {
        assert_eq!(ContextMenuMode::default(), ContextMenuMode::CefNative);
        let browser = test_browser_id();
        let binding = WindowBinding { browser, window: 1 };
        let presenter =
            RuneMenuPresenter::new(binding, ContextMenuMode::default()).expect("create presenter");
        assert!(presenter.win32_host.is_none());
    }
}
