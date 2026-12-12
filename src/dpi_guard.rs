//! Win32 per-monitor DPI drag guard for standard-frame Rune windows.
//!
//! Works around a double-shrink bug when dragging a standard-frame Rune/winit
//! window across monitors with different DPI scales:
//!
//! 1. Rune's `dpi_drag::subclass` intercepts `WM_DPICHANGED` during a modal
//!    size-move drag, forwards to winit, and then issues a second
//!    `SetWindowPos` to Windows' suggested `RECT`.
//! 2. During the boundary nudge inside winit's `SetWindowPos`, Windows can emit a
//!    duplicate/re-entrant `WM_DPICHANGED` with the same target DPI and a
//!    double-scaled `suggested` rect. winit ignores the duplicate, while Rune's
//!    subclass unconditionally applies the double-scaled rect.
//! 3. Standard-frame Rune windows do not answer `WM_GETDPISCALEDSIZE`, so
//!    Windows' default `suggested` rect scales the outer window rect rather than
//!    scaling the client area and adding non-client borders for the new DPI.
//!
//! Installing [`install_win32_dpi_drag_guard`] (or
//! [`install_win32_dpi_drag_guard_hwnd`]) adds an outer per-HWND subclass that:
//! - computes accurate client-preserving outer dimensions on `WM_GETDPISCALEDSIZE`
//!   for standard-frame windows (leaving custom-framed windows untouched),
//! - drops duplicate `WM_DPICHANGED` messages when `new_dpi == last_dpi`, and
//! - redirects winit's `SetWindowPos` during a genuine drag `WM_DPICHANGED` to
//!   the suggested `RECT` while suppressing Rune's redundant second `SetWindowPos`.

use std::{cell::RefCell, num::NonZeroUsize, rc::Rc};

const SUBCLASS_ID: usize = 0x4345_4644; // "CEFD"
const BASE_DPI: u32 = 96;

const WM_WINDOWPOSCHANGING: u32 = 0x0046;
const WM_NCDESTROY: u32 = 0x0082;
const WM_ENTERSIZEMOVE: u32 = 0x0231;
const WM_EXITSIZEMOVE: u32 = 0x0232;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_GETDPISCALEDSIZE: u32 = 0x02E4;

const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_CHILD: u32 = 0x4000_0000;

const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;

/// UTF-16 NUL-terminated property name used to make subclass installation
/// idempotent per-HWND without global or thread-local state.
const GUARD_PROP_UTF16: &[u16] = &[
    b'C' as u16,
    b'e' as u16,
    b'f' as u16,
    b'R' as u16,
    b's' as u16,
    b'R' as u16,
    b'u' as u16,
    b'n' as u16,
    b'e' as u16,
    b'.' as u16,
    b'D' as u16,
    b'p' as u16,
    b'i' as u16,
    b'D' as u16,
    b'r' as u16,
    b'a' as u16,
    b'g' as u16,
    b'G' as u16,
    b'u' as u16,
    b'a' as u16,
    b'r' as u16,
    b'd' as u16,
    0,
];

/// Win32 rectangle coordinates in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WinRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Positive non-client border thicknesses around a window's client area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WinBorders {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DpiChangedDecision {
    IgnoreDuplicate,
    ForwardRedirectingWindowPos,
    ForwardUnmodified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowPosAction {
    ApplySuggested(WinRect),
    SuppressRedundantMoveSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveDpiOverride {
    suggested: WinRect,
    applied_once: bool,
}

/// Pure, unit-testable state machine governing `WM_DPICHANGED` deduplication
/// and single-application `WM_WINDOWPOSCHANGING` redirection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DpiDragGuardLogic {
    last_dpi: u32,
    in_size_move: bool,
    active_override: Option<ActiveDpiOverride>,
}

impl DpiDragGuardLogic {
    #[must_use]
    pub(crate) fn new(initial_dpi: u32) -> Self {
        Self {
            last_dpi: initial_dpi.max(BASE_DPI / 2),
            in_size_move: false,
            active_override: None,
        }
    }

    pub(crate) fn on_enter_size_move(&mut self) {
        self.in_size_move = true;
    }

    pub(crate) fn on_exit_size_move(&mut self) {
        self.in_size_move = false;
        self.active_override = None;
    }

    pub(crate) fn on_dpi_changed(
        &mut self,
        new_dpi: u32,
        is_zoomed: bool,
        has_caption: bool,
    ) -> DpiChangedDecision {
        if new_dpi == 0 || new_dpi == self.last_dpi {
            return DpiChangedDecision::IgnoreDuplicate;
        }
        self.last_dpi = new_dpi;
        if self.in_size_move && !is_zoomed && has_caption {
            DpiChangedDecision::ForwardRedirectingWindowPos
        } else {
            DpiChangedDecision::ForwardUnmodified
        }
    }

    fn begin_override(&mut self, suggested: WinRect) -> Option<ActiveDpiOverride> {
        self.active_override.replace(ActiveDpiOverride {
            suggested,
            applied_once: false,
        })
    }

    fn end_override(&mut self, previous: Option<ActiveDpiOverride>) {
        self.active_override = previous;
    }

    pub(crate) fn on_window_pos_changing(&mut self, flags: u32) -> Option<WindowPosAction> {
        // Ignore frame-only / Z-order-only updates (such as SWP_FRAMECHANGED)
        // so they do not consume the active move/size override.
        if (flags & (SWP_NOMOVE | SWP_NOSIZE)) == (SWP_NOMOVE | SWP_NOSIZE) {
            return None;
        }
        let active = self.active_override.as_mut()?;
        if !active.applied_once {
            active.applied_once = true;
            Some(WindowPosAction::ApplySuggested(active.suggested))
        } else {
            Some(WindowPosAction::SuppressRedundantMoveSize)
        }
    }

    #[cfg(test)]
    pub(crate) fn last_dpi(&self) -> u32 {
        self.last_dpi
    }
}

/// Computes the scaled outer window size `(cx, cy)` for `WM_GETDPISCALEDSIZE` on
/// standard-frame windows so client size preserves its logical dimensions across
/// DPI transitions without drifting over repeated round trips.
///
/// Returns `None` if the current outer/client delta does not match standard OS
/// borders (e.g. a custom-framed window), allowing `DefSubclassProc` to handle
/// it instead.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_dpi_scaled_outer_size(
    client_w: i32,
    client_h: i32,
    outer_w: i32,
    outer_h: i32,
    old_win_dpi: u32,
    base_dpi: u32,
    new_dpi: u32,
    old_std_borders: WinBorders,
    new_std_borders: WinBorders,
) -> Option<(i32, i32)> {
    if client_w <= 0 || client_h <= 0 || new_dpi == 0 {
        return None;
    }
    let std_bw = old_std_borders.left + old_std_borders.right;
    let std_bh = old_std_borders.top + old_std_borders.bottom;
    if (outer_w - client_w - std_bw).abs() > 2 || (outer_h - client_h - std_bh).abs() > 2 {
        return None;
    }

    let scale_from = if base_dpi > 0 { base_dpi } else { old_win_dpi };
    if scale_from == 0 {
        return None;
    }
    let (scaled_cw, scaled_ch) = if new_dpi == scale_from {
        (client_w, client_h)
    } else {
        let ratio = f64::from(new_dpi) / f64::from(scale_from);
        (
            (f64::from(client_w) * ratio).round().max(1.0) as i32,
            (f64::from(client_h) * ratio).round().max(1.0) as i32,
        )
    };
    Some((
        (scaled_cw + new_std_borders.left + new_std_borders.right).max(1),
        (scaled_ch + new_std_borders.top + new_std_borders.bottom).max(1),
    ))
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(clippy::upper_case_acronyms)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(clippy::upper_case_acronyms)]
struct SIZE {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[allow(clippy::upper_case_acronyms)]
struct WINDOWPOS {
    hwnd: isize,
    hwnd_insert_after: isize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
}

type SubclassProc = unsafe extern "system" fn(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    id_subclass: usize,
    ref_data: usize,
) -> isize;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn AdjustWindowRectExForDpi(
        lp_rect: *mut RECT,
        dw_style: u32,
        b_menu: i32,
        dw_ex_style: u32,
        dpi: u32,
    ) -> i32;
    fn GetClientRect(hwnd: isize, lp_rect: *mut RECT) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn GetMenu(hwnd: isize) -> isize;
    fn GetPropW(hwnd: isize, lp_string: *const u16) -> isize;
    fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
    fn GetWindowRect(hwnd: isize, lp_rect: *mut RECT) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    fn IsWindow(hwnd: isize) -> i32;
    fn IsZoomed(hwnd: isize) -> i32;
    fn RemovePropW(hwnd: isize, lp_string: *const u16) -> isize;
    fn SetPropW(hwnd: isize, lp_string: *const u16, h_data: isize) -> i32;
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn DefSubclassProc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn RemoveWindowSubclass(hwnd: isize, pfn_subclass: Option<SubclassProc>, id: usize) -> i32;
    fn SetWindowSubclass(
        hwnd: isize,
        pfn_subclass: Option<SubclassProc>,
        id: usize,
        ref_data: usize,
    ) -> i32;
}

struct GuardState {
    logic: RefCell<DpiDragGuardLogic>,
}

/// Installs the Win32 DPI drag guard on a Rune window handle.
///
/// Safe to call repeatedly on the same window; subsequent calls are no-ops.
/// Returns `true` if the window is guarded (either newly installed or already
/// guarded), and `false` if the native Win32 HWND is unavailable or owned by a
/// different thread.
pub fn install_win32_dpi_drag_guard(window: &rune::WindowHandle) -> bool {
    let Some(hwnd) = crate::surface::window_hwnd(window) else {
        return false;
    };
    install_win32_dpi_drag_guard_hwnd(hwnd)
}

/// Installs the Win32 DPI drag guard on a live Win32 `HWND` owned by the
/// calling UI thread.
///
/// Safe to call repeatedly on the same `HWND`. Returns `true` if the subclass
/// is installed or was already present, `false` otherwise.
pub fn install_win32_dpi_drag_guard_hwnd(hwnd: NonZeroUsize) -> bool {
    let raw_hwnd = hwnd.get() as isize;
    // SAFETY: `IsWindow`, `GetWindowThreadProcessId`, `GetCurrentThreadId`,
    // `GetPropW`, `GetDpiForWindow`, `SetWindowSubclass`, and `SetPropW` are
    // invoked on the thread verified to own `raw_hwnd`, and `Rc<GuardState>` is
    // strictly reclaimed either on `SetWindowSubclass` failure or `WM_NCDESTROY`.
    unsafe {
        if IsWindow(raw_hwnd) == 0 {
            return false;
        }
        let owner_tid = GetWindowThreadProcessId(raw_hwnd, std::ptr::null_mut());
        if owner_tid == 0 || owner_tid != GetCurrentThreadId() {
            return false;
        }
        if GetPropW(raw_hwnd, GUARD_PROP_UTF16.as_ptr()) != 0 {
            return true;
        }
        let initial_dpi = match GetDpiForWindow(raw_hwnd) {
            0 => BASE_DPI,
            dpi => dpi,
        };
        let state = Rc::new(GuardState {
            logic: RefCell::new(DpiDragGuardLogic::new(initial_dpi)),
        });
        let ptr = Rc::into_raw(state);
        if SetWindowSubclass(raw_hwnd, Some(subclass_proc), SUBCLASS_ID, ptr as usize) == 0 {
            drop(Rc::from_raw(ptr));
            return false;
        }
        if SetPropW(raw_hwnd, GUARD_PROP_UTF16.as_ptr(), 1) == 0 {
            if RemoveWindowSubclass(raw_hwnd, Some(subclass_proc), SUBCLASS_ID) != 0 {
                drop(Rc::from_raw(ptr));
            }
            return false;
        }
        true
    }
}

unsafe fn query_standard_borders(hwnd: isize, dpi: u32) -> WinBorders {
    // SAFETY: Caller passes a live HWND on the owning UI thread.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let has_menu = (style & WS_CHILD) == 0 && GetMenu(hwnd) != 0;
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        AdjustWindowRectExForDpi(&mut r, style, i32::from(has_menu), ex_style, dpi);
        WinBorders {
            left: -r.left,
            top: -r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

unsafe fn query_has_caption(hwnd: isize) -> bool {
    // SAFETY: Caller passes a live HWND on the owning UI thread.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 };
    (style & WS_CAPTION) == WS_CAPTION
}

unsafe extern "system" fn subclass_proc(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _id_subclass: usize,
    ref_data: usize,
) -> isize {
    let ptr = ref_data as *const GuardState;
    if msg == WM_NCDESTROY {
        // SAFETY: Runs on the owning thread during window teardown; removes property
        // and subclass and reclaims the `Rc` ownership created on install.
        unsafe {
            let _ = RemovePropW(hwnd, GUARD_PROP_UTF16.as_ptr());
            if RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) != 0 && !ptr.is_null() {
                drop(Rc::from_raw(ptr));
            }
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
    }
    if ptr.is_null() {
        // SAFETY: Fallback pass-through if subclass data is missing.
        return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    }

    // Hold a strong reference across the callback in case DefSubclassProc triggers
    // re-entrant WM_NCDESTROY.
    // SAFETY: `ptr` stays valid until `RemoveWindowSubclass` reclaims it in `WM_NCDESTROY`.
    let state: Rc<GuardState> = unsafe {
        Rc::increment_strong_count(ptr);
        Rc::from_raw(ptr)
    };

    let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        handle_message(hwnd, msg, wparam, lparam, &state)
    }));

    match handled {
        Ok(Some(res)) => res,
        Ok(None) | Err(_) => {
            // SAFETY: Forwards unhandled messages (or trapped panics) cleanly.
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
    }
}

unsafe fn handle_message(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    state: &GuardState,
) -> Option<isize> {
    match msg {
        WM_ENTERSIZEMOVE => {
            state.logic.borrow_mut().on_enter_size_move();
            None
        }
        WM_EXITSIZEMOVE => {
            state.logic.borrow_mut().on_exit_size_move();
            None
        }
        WM_GETDPISCALEDSIZE if unsafe { IsZoomed(hwnd) == 0 && query_has_caption(hwnd) } => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let mut outer = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: Validated live HWND on UI thread; `lparam` points to `SIZE`.
            unsafe {
                if GetClientRect(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut outer) == 0 {
                    return None;
                }
                let win_dpi = GetDpiForWindow(hwnd);
                let base_dpi = state.logic.borrow().last_dpi;
                let old_borders = query_standard_borders(hwnd, win_dpi);
                let new_borders = query_standard_borders(hwnd, new_dpi);
                if let Some((cx, cy)) = compute_dpi_scaled_outer_size(
                    client.right - client.left,
                    client.bottom - client.top,
                    outer.right - outer.left,
                    outer.bottom - outer.top,
                    win_dpi,
                    base_dpi,
                    new_dpi,
                    old_borders,
                    new_borders,
                ) && !lparam_is_null(lparam)
                {
                    let out = &mut *(lparam as *mut SIZE);
                    *out = SIZE { cx, cy };
                    return Some(1);
                }
            }
            None
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            // SAFETY: `IsZoomed` and `query_has_caption` read live HWND state on UI thread.
            let (is_zoomed, has_caption) =
                unsafe { (IsZoomed(hwnd) != 0, query_has_caption(hwnd)) };
            let decision = state
                .logic
                .borrow_mut()
                .on_dpi_changed(new_dpi, is_zoomed, has_caption);
            match decision {
                DpiChangedDecision::IgnoreDuplicate => Some(0),
                DpiChangedDecision::ForwardUnmodified => None,
                DpiChangedDecision::ForwardRedirectingWindowPos => {
                    if lparam_is_null(lparam) {
                        return None;
                    }
                    // SAFETY: `WM_DPICHANGED`'s `lparam` points to a readable `RECT`.
                    let raw_rect = unsafe { *(lparam as *const RECT) };
                    let suggested = WinRect {
                        left: raw_rect.left,
                        top: raw_rect.top,
                        right: raw_rect.right,
                        bottom: raw_rect.bottom,
                    };
                    let prev = state.logic.borrow_mut().begin_override(suggested);
                    // SAFETY: Forward to Rune's/winit's subclass chain, restoring the
                    // prior override slot even if nested messages occurred.
                    let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                    state.logic.borrow_mut().end_override(prev);
                    Some(res)
                }
            }
        }
        WM_WINDOWPOSCHANGING if !lparam_is_null(lparam) => {
            // SAFETY: `WM_WINDOWPOSCHANGING`'s `lparam` points to a mutable `WINDOWPOS`.
            let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
            let action = state.logic.borrow_mut().on_window_pos_changing(pos.flags);
            match action {
                Some(WindowPosAction::ApplySuggested(r)) => {
                    pos.x = r.left;
                    pos.y = r.top;
                    pos.cx = (r.right - r.left).max(1);
                    pos.cy = (r.bottom - r.top).max(1);
                    pos.flags &= !(SWP_NOMOVE | SWP_NOSIZE);
                }
                Some(WindowPosAction::SuppressRedundantMoveSize) => {
                    pos.flags |= SWP_NOMOVE | SWP_NOSIZE;
                }
                None => {}
            }
            None
        }
        _ => None,
    }
}

#[inline]
const fn lparam_is_null(lparam: isize) -> bool {
    lparam == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const BORDERS_96: WinBorders = WinBorders {
        left: 8,
        top: 31,
        right: 8,
        bottom: 8,
    };
    const BORDERS_120: WinBorders = WinBorders {
        left: 9,
        top: 38,
        right: 9,
        bottom: 9,
    };
    const BORDERS_144: WinBorders = WinBorders {
        left: 11,
        top: 45,
        right: 11,
        bottom: 11,
    };
    const BORDERS_192: WinBorders = WinBorders {
        left: 13,
        top: 58,
        right: 13,
        bottom: 13,
    };

    #[test]
    fn duplicate_dpi_changed_during_drag_is_ignored_without_shrinking() {
        let mut guard = DpiDragGuardLogic::new(144);
        guard.on_enter_size_move();

        // First genuine transition: 144 -> 96
        assert_eq!(
            guard.on_dpi_changed(96, false, true),
            DpiChangedDecision::ForwardRedirectingWindowPos
        );
        assert_eq!(guard.last_dpi(), 96);

        // Windows sends a duplicate/re-entrant WM_DPICHANGED with 96 DPI and a
        // double-scaled 560x383 rect while the window straddles the edge.
        assert_eq!(
            guard.on_dpi_changed(96, false, true),
            DpiChangedDecision::IgnoreDuplicate
        );
        assert_eq!(guard.last_dpi(), 96);
    }

    #[test]
    fn genuine_dpi_changed_during_drag_redirects_first_swp_and_suppresses_second() {
        let mut guard = DpiDragGuardLogic::new(144);
        guard.on_enter_size_move();

        assert_eq!(
            guard.on_dpi_changed(96, false, true),
            DpiChangedDecision::ForwardRedirectingWindowPos
        );
        let suggested = WinRect {
            left: -268,
            top: 600,
            right: -268 + 1256,
            bottom: 600 + 859,
        };
        let prev = guard.begin_override(suggested);

        // SWP_NOMOVE | SWP_NOSIZE (e.g. SWP_FRAMECHANGED) must not consume the override.
        assert_eq!(guard.on_window_pos_changing(SWP_NOMOVE | SWP_NOSIZE), None);

        // First real move/size (winit's nudge SetWindowPos) is redirected onto suggested rect.
        assert_eq!(
            guard.on_window_pos_changing(0x0014),
            Some(WindowPosAction::ApplySuggested(suggested))
        );

        // Second move/size inside the same WM_DPICHANGED (Rune's dpi_drag.rs:565) is suppressed.
        assert_eq!(
            guard.on_window_pos_changing(0x0014),
            Some(WindowPosAction::SuppressRedundantMoveSize)
        );

        guard.end_override(prev);
        assert_eq!(guard.on_window_pos_changing(0x0014), None);

        guard.on_exit_size_move();
    }

    #[test]
    fn dpi_changed_outside_drag_or_maximized_forwards_unmodified_and_updates_dpi() {
        let mut guard = DpiDragGuardLogic::new(144);

        // Outside drag (e.g. Win+Shift+Arrow): forward normally and update last_dpi.
        assert_eq!(
            guard.on_dpi_changed(96, false, true),
            DpiChangedDecision::ForwardUnmodified
        );
        assert_eq!(guard.last_dpi(), 96);
        assert_eq!(
            guard.on_dpi_changed(96, false, true),
            DpiChangedDecision::IgnoreDuplicate
        );

        // Inside drag while maximized or captionless: do not force suggested rect.
        guard.on_enter_size_move();
        assert_eq!(
            guard.on_dpi_changed(144, true, true),
            DpiChangedDecision::ForwardUnmodified
        );
        assert_eq!(guard.last_dpi(), 144);
        assert_eq!(
            guard.on_dpi_changed(96, false, false),
            DpiChangedDecision::ForwardUnmodified
        );
        assert_eq!(guard.last_dpi(), 96);
    }

    #[test]
    fn dpi_scaled_outer_size_preserves_client_size_over_100_round_trips() {
        // 144 DPI <-> 96 DPI (1.5x <-> 1.0x), starting at 1240x820 logical.
        let mut cw = 1860;
        let mut ch = 1230;
        let mut ow = cw + BORDERS_144.left + BORDERS_144.right;
        let mut oh = ch + BORDERS_144.top + BORDERS_144.bottom;

        for _ in 0..100 {
            let (ow_96, oh_96) = compute_dpi_scaled_outer_size(
                cw,
                ch,
                ow,
                oh,
                144,
                144,
                96,
                BORDERS_144,
                BORDERS_96,
            )
            .expect("standard frame at 144 -> 96");
            let cw_96 = ow_96 - (BORDERS_96.left + BORDERS_96.right);
            let ch_96 = oh_96 - (BORDERS_96.top + BORDERS_96.bottom);
            assert_eq!((cw_96, ch_96), (1240, 820));

            // Duplicate WM_GETDPISCALEDSIZE with base_dpi == new_dpi must NOT double-scale.
            let dup = compute_dpi_scaled_outer_size(
                cw_96, ch_96, ow_96, oh_96, 96, 96, 96, BORDERS_96, BORDERS_96,
            );
            assert_eq!(dup, Some((ow_96, oh_96)));

            let (ow_144, oh_144) = compute_dpi_scaled_outer_size(
                cw_96,
                ch_96,
                ow_96,
                oh_96,
                96,
                96,
                144,
                BORDERS_96,
                BORDERS_144,
            )
            .expect("standard frame at 96 -> 144");
            cw = ow_144 - (BORDERS_144.left + BORDERS_144.right);
            ch = oh_144 - (BORDERS_144.top + BORDERS_144.bottom);
            ow = ow_144;
            oh = oh_144;
            assert_eq!((cw, ch), (1860, 1230));
        }

        // Also check 120 <-> 96 and 192 <-> 96 stay drift-free across 100 round trips.
        for (hi_dpi, hi_borders, init_cw, init_ch) in [
            (120, BORDERS_120, 1550, 1025),
            (192, BORDERS_192, 2480, 1640),
        ] {
            let mut cur_cw = init_cw;
            let mut cur_ch = init_ch;
            for _ in 0..100 {
                let cur_ow = cur_cw + hi_borders.left + hi_borders.right;
                let cur_oh = cur_ch + hi_borders.top + hi_borders.bottom;
                let (ow_lo, oh_lo) = compute_dpi_scaled_outer_size(
                    cur_cw, cur_ch, cur_ow, cur_oh, hi_dpi, hi_dpi, 96, hi_borders, BORDERS_96,
                )
                .unwrap();
                let cw_lo = ow_lo - (BORDERS_96.left + BORDERS_96.right);
                let ch_lo = oh_lo - (BORDERS_96.top + BORDERS_96.bottom);
                assert_eq!((cw_lo, ch_lo), (1240, 820));

                let (ow_hi, oh_hi) = compute_dpi_scaled_outer_size(
                    cw_lo, ch_lo, ow_lo, oh_lo, 96, 96, hi_dpi, BORDERS_96, hi_borders,
                )
                .unwrap();
                cur_cw = ow_hi - (hi_borders.left + hi_borders.right);
                cur_ch = oh_hi - (hi_borders.top + hi_borders.bottom);
                assert_eq!((cur_cw, cur_ch), (init_cw, init_ch));
            }
        }

        // CustomFrame (0 top inset -> top border missing) returns None so CustomFrame handles it.
        assert_eq!(
            compute_dpi_scaled_outer_size(
                1860,
                1230,
                1860 + 22,
                1230 + 11, // custom frame has 0 top border instead of 45
                144,
                144,
                96,
                BORDERS_144,
                BORDERS_96,
            ),
            None
        );
    }
}
