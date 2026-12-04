//! Declarative Rune desktop browser UI (tab strip, toolbar, viewport, floating HUD, status bar).

use cef_rs_rune::contracts::RenderPreference;
use cef_rs_rune::{CefRuneBrowser, RuneNativeCefBrowser};
use rune::{Color, El, TextEdit, TextStyle, Tx, col, oklch, row, text, text_input};

pub const BG_ROOT: Color = Color {
    r: 0.08,
    g: 0.09,
    b: 0.12,
    a: 1.0,
};
pub const BG_BAR: Color = Color {
    r: 0.12,
    g: 0.14,
    b: 0.18,
    a: 1.0,
};
pub const BG_BTN: Color = Color {
    r: 0.18,
    g: 0.21,
    b: 0.27,
    a: 1.0,
};
pub const BG_TAB_ACTIVE: Color = Color {
    r: 0.21,
    g: 0.26,
    b: 0.36,
    a: 1.0,
};
pub const BG_HUD: Color = Color {
    r: 0.07,
    g: 0.09,
    b: 0.13,
    a: 0.84,
};
pub const BORDER_SUBTLE: Color = Color {
    r: 0.25,
    g: 0.30,
    b: 0.38,
    a: 1.0,
};
pub const FG_TEXT: Color = Color {
    r: 0.93,
    g: 0.95,
    b: 0.98,
    a: 1.0,
};
pub const FG_MUTED: Color = Color {
    r: 0.65,
    g: 0.70,
    b: 0.78,
    a: 1.0,
};

#[derive(Clone)]
pub enum TabView {
    Osr(CefRuneBrowser),
    Native(RuneNativeCefBrowser),
}

impl TabView {
    #[must_use]
    pub fn ux(&self) -> cef_rs_rune::BrowserUxState {
        match self {
            Self::Osr(b) => b.ux(),
            Self::Native(b) => b.ux(),
        }
    }
}

pub fn toolbar_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    enabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let fg = if enabled { FG_TEXT } else { FG_MUTED };
    let mut e = row()
        .key(key)
        .px(10.0)
        .py(5.0)
        .radius(6.0)
        .fill(BG_BTN)
        .center()
        .child(text(label).font(TextStyle::new(12.5, 500.0)).color(fg));
    if enabled {
        e = e.on_press_tx(on_press);
    }
    e
}

pub fn render_url_input<S: 'static>(
    edit: &TextEdit,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    text_input(edit, TextStyle::new(13.0, 400.0))
        .key("url-bar")
        .single_line()
        .grow(1.0)
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(Color {
            r: 0.07,
            g: 0.09,
            b: 0.12,
            a: 1.0,
        })
        .border(1.0, BORDER_SUBTLE)
        .color(FG_TEXT)
        .placeholder("Enter URL...", FG_MUTED)
        .on_edit(access)
        .on_submit(move |s, tx| on_submit(s, tx))
}

pub fn render_find_input<S: 'static>(
    edit: &TextEdit,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    text_input(edit, TextStyle::new(12.5, 400.0))
        .key("find-bar-input")
        .single_line()
        .w(200.0)
        .px(8.0)
        .py(4.0)
        .radius(5.0)
        .fill(BG_ROOT)
        .border(1.0, BORDER_SUBTLE)
        .color(FG_TEXT)
        .placeholder("Find in page...", FG_MUTED)
        .on_edit(access)
        .on_submit(move |s, tx| on_submit(s, tx))
}

#[must_use]
pub fn render_hud_overlay(
    native_hwnd: bool,
    backend_label: &str,
    gpu_frames: u64,
    sw_frames: u64,
    maps: u64,
    zoom_pct: u32,
) -> El {
    let badge = if native_hwnd {
        "NativeChildHwnd (Airspace)"
    } else if matches!(backend_label, "D3d11") {
        "D3D11 -> D3D12 Zero-Copy"
    } else {
        backend_label
    };
    col()
        .key("hud-overlay")
        .absolute(14.0, 14.0)
        .px(12.0)
        .py(8.0)
        .radius(10.0)
        .fill(BG_HUD)
        .border(1.0, oklch(0.65, 0.15, 250.0).alpha(0.55))
        .gap(2.0)
        .child(
            text(format!("Rune HUD · {badge}"))
                .font(TextStyle::new(12.0, 600.0))
                .color(FG_TEXT),
        )
        .child(
            text(format!(
                "GPU: {gpu_frames}  SW: {sw_frames}  Maps: {maps}  Zoom: {zoom_pct}%"
            ))
            .font(TextStyle::new(11.5, 400.0))
            .color(FG_MUTED),
        )
}

#[must_use]
pub fn backend_name(
    native_hwnd: bool,
    observed: Option<RenderPreference>,
    pref: RenderPreference,
) -> &'static str {
    if native_hwnd {
        "NativeHwnd"
    } else {
        match observed.unwrap_or(pref) {
            RenderPreference::D3d11Required => "D3d11",
            RenderPreference::SoftwareRequired => "Software",
            RenderPreference::Auto => "Auto",
        }
    }
}
