//! Declarative Rune UI for `rune-cef-example`:
//! menu bar (PopupMenu), multi-tab strip, nav toolbar, Find bar, browser
//! viewport, collapsible right JS/render sidebar, download inspector, status
//! bar, and native modal dialogs.

use std::path::PathBuf;

use cef_rs_rune::{
    contracts::zoom_level_to_percent, host_capabilities::JsDialogKind,
    host_capabilities::PermissionKind,
};
use rune::{
    Color, Cursor, Drag, El, Phase, PopupAnchor, PopupItem, PopupMenu, ScrollSpec, TextStyle, Tx,
    col, el, row, text, text_input,
};

use super::{
    ExampleAction, ExampleAppState,
    assets::{
        BASIC_SCHEME_TEST_URL, BEFORE_UNLOAD_TEST_URL, BENCHMARK_SUITE_URL,
        BINDING_TEST_SINGLE_URL, BINDING_TEST_URL, BINDING_TESTS_ASYNC_TASK_URL,
        CDM_SUPPORT_TEST_URL, CHROME_INTERNAL_URLS, CHROME_NET_INTERNAL_URLS,
        CHROME_PROCESS_INTERNAL_URLS, DESKTOP_UX_FIXTURES_URL, DRAG_DROP_CURSORS_TEST_URL,
        DRAGGABLE_REGION_TEST_URL, LEGACY_BINDING_TEST_URL, POPUP_PARENT_URL, POPUP_TEST_URL,
        POST_MESSAGE_TEST_URL, RESPONSE_FILTER_TEST_URL, TOOLTIP_TEST_URL,
    },
    model::{
        ExampleHostMode, ExampleTabModel, PendingAuthModal, PendingBeforeUnloadModal,
        PendingCertKind, PendingCertModal, PendingJsDialog, PendingPermissionModal,
        before_unload_copy, client_cert_row_label, format_find_counter, format_permission_flags,
    },
};

const BG_ROOT: Color = Color {
    r: 0.94,
    g: 0.95,
    b: 0.97,
    a: 1.0,
};
const BG_SURFACE: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const BG_MENU: Color = Color {
    r: 0.96,
    g: 0.96,
    b: 0.97,
    a: 1.0,
};
const BG_TAB_ACTIVE: Color = Color {
    r: 0.51,
    g: 0.83,
    b: 0.98,
    a: 1.0,
};
const BG_TAB_INACTIVE: Color = Color {
    r: 0.81,
    g: 0.85,
    b: 0.87,
    a: 1.0,
};
const BG_ACCENT: Color = Color {
    r: 0.37,
    g: 0.21,
    b: 0.69,
    a: 1.0,
};
const BG_ACCENT_SOFT: Color = Color {
    r: 0.93,
    g: 0.91,
    b: 0.96,
    a: 1.0,
};
const BG_BACKDROP: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.45,
};
const BG_SOURCE: Color = Color {
    r: 0.09,
    g: 0.11,
    b: 0.14,
    a: 1.0,
};
const BORDER_SUBTLE: Color = Color {
    r: 0.82,
    g: 0.84,
    b: 0.86,
    a: 1.0,
};
const FG_DARK: Color = Color {
    r: 0.13,
    g: 0.13,
    b: 0.14,
    a: 1.0,
};
const FG_MUTED: Color = Color {
    r: 0.38,
    g: 0.40,
    b: 0.44,
    a: 1.0,
};
const FG_WHITE: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const FG_WATERMARK: Color = Color {
    r: 0.15,
    g: 0.12,
    b: 0.25,
    a: 0.08,
};
const BG_SLIDER_TRACK: Color = Color {
    r: 0.82,
    g: 0.77,
    b: 0.91,
    a: 1.0,
};
const FG_ERR: Color = Color {
    r: 0.78,
    g: 0.16,
    b: 0.16,
    a: 1.0,
};

pub(crate) fn render_app(s: &ExampleAppState) -> El {
    let active_tab = s.model.active_tab();
    let tab_strip = render_tab_strip(s);
    let menu_bar = render_menu_bar();
    let nav_bar = render_nav_bar(s, active_tab);
    let find_bar = active_tab
        .filter(|t| t.find.open)
        .map(|t| render_find_bar(t));

    let mut content_row = row().key("main-content-row").w_full().grow(1.0).min_h(0.0);

    let mut viewport = col()
        .key("browser-viewport")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .fill(BG_ROOT)
        .on_layout_tx(|st: &mut ExampleAppState, rect, tx| {
            st.viewport_dip = Some(rect);
            st.window_scale = tx.scale().max(0.5);
            tx.live_only();
        })
        .child(render_viewport_watermark());

    if let Some(tab_model) = active_tab
        && let Some(rt_tab) = s.tabs.get(&tab_model.id)
    {
        viewport = viewport.child(rt_tab.view.el(format!("browser-{}", tab_model.id)));
    }
    content_row = content_row.child(viewport);

    if let Some(t) = active_tab {
        if t.show_download_info {
            content_row = content_row.child(render_download_panel(t));
        }
        if t.show_sidebar {
            content_row = content_row.child(render_sidebar(t));
        }
    }

    let status_bar = render_status_bar(s, active_tab);

    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .fill(BG_ROOT)
        .child(menu_bar)
        .child(tab_strip)
        .child(nav_bar);
    if let Some(fb) = find_bar {
        root = root.child(fb);
    }
    root = root.child(content_row).child(status_bar);

    if let Some(dlg) = &s.model.pending_js_dialog {
        root = root.child(render_js_dialog_modal(dlg));
    } else if let Some(bu) = s.model.pending_before_unload.front() {
        root = root.child(render_before_unload_modal(bu));
    } else if let Some(perm) = s.model.pending_permission.front() {
        root = root.child(render_permission_modal(perm));
    } else if let Some(auth) = s.model.pending_auth.front() {
        root = root.child(render_auth_modal(auth));
    } else if let Some(cert) = s.model.pending_cert.front() {
        root = root.child(render_certificate_modal(cert, s.selected_cert_index));
    } else if let Some(src) = &s.model.source_modal {
        root = root.child(render_source_modal(&src.text, src.bytes));
    } else if let Some(notice) = &s.model.notice_dialog {
        root = root.child(render_notice_modal(&notice.title, &notice.message));
    }

    root
}

fn action_btn(
    key: impl Into<String>,
    label: impl Into<String>,
    enabled: bool,
    primary: bool,
    on_press: impl Fn(&mut ExampleAppState, &mut Tx) + 'static,
) -> El {
    let bg = if !enabled {
        BG_MENU
    } else if primary {
        BG_ACCENT
    } else {
        BG_SURFACE
    };
    let fg = if !enabled {
        FG_MUTED
    } else if primary {
        FG_WHITE
    } else {
        FG_DARK
    };
    let border = if primary && enabled {
        BG_ACCENT
    } else {
        BORDER_SUBTLE
    };
    let mut e = row()
        .key(key)
        .px(10.0)
        .py(4.0)
        .radius(4.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(fg));
    if enabled {
        e = e.on_press(on_press);
    }
    e
}

fn menu_btn(
    key: &'static str,
    label: &'static str,
    build_menu: impl Fn(&ExampleAppState) -> PopupMenu + 'static,
) -> El {
    row()
        .key(key)
        .px(10.0)
        .py(4.0)
        .radius(3.0)
        .center()
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(FG_DARK))
        .on_press(move |s: &mut ExampleAppState, tx: &mut Tx| {
            let popup = build_menu(s);
            tx.popup_menu::<ExampleAppState>(
                popup,
                PopupAnchor::Key(key.to_owned()),
                |app, picked, tx| {
                    if let Some(id) = picked {
                        dispatch_menu_id(app, id, tx);
                    }
                },
            );
        })
}

fn render_menu_bar() -> El {
    row()
        .key("menu-bar")
        .w_full()
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .fill(BG_MENU)
        .border(1.0, BORDER_SUBTLE)
        .child(menu_btn("mb-file", "File", |_| {
            PopupMenu::new()
                .item(PopupItem::new("file.new_tab", "New Tab  (Ctrl+T)"))
                .item(PopupItem::new("file.close_tab", "Close Tab  (Ctrl+W)"))
                .separator()
                .item(PopupItem::new("file.devtools", "Open / Close DevTools"))
                .item(PopupItem::new("file.zoom_in", "Zoom In"))
                .item(PopupItem::new("file.zoom_out", "Zoom Out"))
                .item(PopupItem::new("file.zoom_reset", "Zoom Reset"))
                .item(PopupItem::new("file.mute", "Toggle Audio Mute"))
                .item(PopupItem::new(
                    "file.clear_auth",
                    "ClearHttpAuthCredentials",
                ))
                .item(PopupItem::new(
                    "file.screenshot",
                    "Capture Screenshot (PNG)",
                ))
                .separator()
                .item(PopupItem::new("file.exit", "Exit"))
        }))
        .child(menu_btn("mb-view", "View", |s| {
            let ask_item = PopupItem::new("view.ask_save_as", "Ask Save As (Downloads)")
                .checked(s.model.ask_save_as);
            PopupMenu::new()
                .item(PopupItem::new("view.sidebar", "Toggle Sidebar"))
                .item(PopupItem::new("view.download_info", "Toggle Download Info"))
                .separator()
                .item(PopupItem::new("view.find", "Find in Page  (Ctrl+F)"))
                .item(PopupItem::new("view.source", "View Source  (Ctrl+U)"))
                .item(ask_item)
        }))
        .child(menu_btn("mb-tests", "Tests", |_| {
            PopupMenu::new()
                .item(PopupItem::new("test.binding", "Binding Test"))
                .item(PopupItem::new("test.binding_single", "Binding Test Single"))
                .item(PopupItem::new("test.legacy_binding", "LegacyBinding Test"))
                .item(PopupItem::new("test.post_message", "Post Message Test"))
                .item(PopupItem::new("test.tooltip", "Tooltip Test"))
                .item(PopupItem::new("test.dnd", "Drag&Drop Cursors Test"))
                .item(PopupItem::new("test.popup", "Popup Test"))
                .item(PopupItem::new(
                    "test.popup_scheme",
                    "Popup Test Custom Scheme",
                ))
                .item(PopupItem::new("test.scheme", "Basic Scheme Test"))
                .item(PopupItem::new(
                    "test.response_filter",
                    "Response Filter Test",
                ))
                .item(PopupItem::new(
                    "test.draggable_region",
                    "Draggable Region Test",
                ))
                .item(PopupItem::new("test.fish_gl", "Fish Gl"))
                .item(PopupItem::new("test.ms_test_drive", "Microsoft Test Drive"))
                .item(PopupItem::new("test.drag_demo", "Drag Demo"))
                .item(PopupItem::new("test.pdf", "Print Current tab to PDF"))
                .item(PopupItem::new("test.custom_req", "Load Custom Request"))
                .item(PopupItem::new("test.cdm", "CDM/DRM Support Test"))
                .item(PopupItem::new(
                    "test.async_jsb_task",
                    "Async JSB Task Tests",
                ))
                .item(PopupItem::new("test.resize_hack", "Resize Hack Tests"))
                .item(PopupItem::new("test.sw_demo", "Google Service Worker Demo"))
                .separator()
                .item(PopupItem::new(
                    "test.bench_local",
                    "Benchmark Self-Test Suite (Local)",
                ))
                .item(PopupItem::new("test.bench_sp3", "Speedometer 3.0"))
                .item(PopupItem::new("test.bench_mm", "MotionMark 1.3"))
                .item(PopupItem::new("test.bench_js2", "JetStream 2.2"))
                .item(PopupItem::new("test.bench_h5", "HTML5test"))
                .item(PopupItem::new("test.bench_webgl", "WebGL Aquarium Sample"))
                .separator()
                .item(PopupItem::new("test.ux_fixtures", "Desktop UX Fixtures"))
                .item(PopupItem::new("test.before_unload", "BeforeUnload Test"))
        }))
        .child(menu_btn("mb-chrome", "Chrome Urls", |_| {
            PopupMenu::new()
                .item(PopupItem::new("chrome.urls", "List Internal Urls"))
                .item(PopupItem::new("chrome.net", "Net Internal Urls"))
                .item(PopupItem::new("chrome.proc", "Process Internal Urls"))
        }))
}

fn dispatch_menu_id(s: &mut ExampleAppState, id: &str, tx: &mut Tx) {
    let act = match id {
        "file.new_tab" => Some(ExampleAction::NewTab(None)),
        "file.close_tab" => s.model.active_tab.map(ExampleAction::CloseTab),
        "file.devtools" => Some(ExampleAction::ToggleDevTools),
        "file.zoom_in" => Some(ExampleAction::ZoomSteps(1)),
        "file.zoom_out" => Some(ExampleAction::ZoomSteps(-1)),
        "file.zoom_reset" => Some(ExampleAction::ZoomReset),
        "file.mute" => Some(ExampleAction::ToggleAudioMute),
        "file.clear_auth" => Some(ExampleAction::ClearHttpAuthCredentials),
        "file.screenshot" => Some(ExampleAction::CaptureScreenshot),
        "file.exit" => Some(ExampleAction::ExitApp),
        "view.sidebar" => Some(ExampleAction::ToggleSidebar),
        "view.download_info" => Some(ExampleAction::ToggleDownloadInfo),
        "view.find" => Some(ExampleAction::OpenFindBar),
        "view.source" => Some(ExampleAction::ViewSource),
        "view.ask_save_as" => Some(ExampleAction::ToggleAskSaveAs),
        "test.binding" => Some(ExampleAction::NewTab(Some(BINDING_TEST_URL.into()))),
        "test.binding_single" => Some(ExampleAction::NewTab(Some(BINDING_TEST_SINGLE_URL.into()))),
        "test.legacy_binding" => Some(ExampleAction::NewTabLegacy(LEGACY_BINDING_TEST_URL.into())),
        "test.post_message" => Some(ExampleAction::NewTab(Some(POST_MESSAGE_TEST_URL.into()))),
        "test.tooltip" => Some(ExampleAction::NewTab(Some(TOOLTIP_TEST_URL.into()))),
        "test.dnd" => Some(ExampleAction::NewTab(Some(
            DRAG_DROP_CURSORS_TEST_URL.into(),
        ))),
        "test.popup" => Some(ExampleAction::NewTab(Some(POPUP_PARENT_URL.into()))),
        "test.popup_scheme" => Some(ExampleAction::NewTab(Some(POPUP_TEST_URL.into()))),
        "test.scheme" => Some(ExampleAction::NewTab(Some(BASIC_SCHEME_TEST_URL.into()))),
        "test.response_filter" => {
            Some(ExampleAction::NewTab(Some(RESPONSE_FILTER_TEST_URL.into())))
        }
        "test.draggable_region" => Some(ExampleAction::NewTab(Some(
            DRAGGABLE_REGION_TEST_URL.into(),
        ))),
        "test.fish_gl" => Some(ExampleAction::NewTab(Some("http://www.fishgl.com/".into()))),
        "test.ms_test_drive" => Some(ExampleAction::NewTab(Some(
            "http://dev.modern.ie/testdrive/".into(),
        ))),
        "test.drag_demo" => Some(ExampleAction::NewTab(Some(
            "http://html5demos.com/drag".into(),
        ))),
        "test.pdf" => Some(ExampleAction::ExportPdfPrompt),
        "test.custom_req" => Some(ExampleAction::LoadCustomPost),
        "test.cdm" => Some(ExampleAction::NewTab(Some(CDM_SUPPORT_TEST_URL.into()))),
        "test.async_jsb_task" => Some(ExampleAction::NewTab(Some(
            BINDING_TESTS_ASYNC_TASK_URL.into(),
        ))),
        "test.resize_hack" => Some(ExampleAction::ResizeHackTests),
        "test.sw_demo" => Some(ExampleAction::NewTab(Some(
            "https://googlechrome.github.io/samples/service-worker/basic/".into(),
        ))),
        "test.bench_local" => Some(ExampleAction::NewTab(Some(BENCHMARK_SUITE_URL.into()))),
        "test.bench_sp3" => Some(ExampleAction::NewTab(Some(
            "https://browserbench.org/Speedometer3.0/".into(),
        ))),
        "test.bench_mm" => Some(ExampleAction::NewTab(Some(
            "https://browserbench.org/MotionMark1.3/".into(),
        ))),
        "test.bench_js2" => Some(ExampleAction::NewTab(Some(
            "https://browserbench.org/JetStream2.2/".into(),
        ))),
        "test.bench_h5" => Some(ExampleAction::NewTab(Some("https://html5test.co/".into()))),
        "test.bench_webgl" => Some(ExampleAction::NewTab(Some(
            "https://webglsamples.org/aquarium/aquarium.html".into(),
        ))),
        "test.ux_fixtures" => Some(ExampleAction::NewTab(Some(DESKTOP_UX_FIXTURES_URL.into()))),
        "test.before_unload" => Some(ExampleAction::NewTab(Some(BEFORE_UNLOAD_TEST_URL.into()))),
        "chrome.urls" => Some(ExampleAction::NewTab(Some(CHROME_INTERNAL_URLS.into()))),
        "chrome.net" => Some(ExampleAction::NewTab(Some(CHROME_NET_INTERNAL_URLS.into()))),
        "chrome.proc" => Some(ExampleAction::NewTab(Some(
            CHROME_PROCESS_INTERNAL_URLS.into(),
        ))),
        _ => None,
    };
    if let Some(action) = act {
        s.apply_action(action, tx);
    }
}

fn render_tab_strip(s: &ExampleAppState) -> El {
    let mut strip = row()
        .key("tab-strip")
        .w_full()
        .h(32.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .fill(BG_ROOT)
        .border(1.0, BORDER_SUBTLE);

    for tab in &s.model.tabs {
        let tid = tab.id;
        let active = Some(tid) == s.model.active_tab;
        let bg = if active {
            BG_TAB_ACTIVE
        } else {
            BG_TAB_INACTIVE
        };
        let label_raw = if tab.title.is_empty() {
            tab.address.as_str()
        } else {
            tab.title.as_str()
        };
        let label: String = if label_raw.chars().count() > 24 {
            label_raw.chars().take(23).collect::<String>() + "…"
        } else {
            label_raw.to_owned()
        };

        let mut chip = row()
            .key(format!("tab-{tid}"))
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .radius(4.0)
            .fill(bg)
            .center_y()
            .child(text(label).font(TextStyle::new(12.0, 500.0)).color(FG_DARK))
            .on_press(move |st: &mut ExampleAppState, tx: &mut Tx| {
                st.apply_action(ExampleAction::SwitchTab(tid), tx);
            });

        chip = chip.child(
            row()
                .key(format!("tab-close-{tid}"))
                .px(4.0)
                .radius(2.0)
                .center()
                .child(text("x").font(TextStyle::new(12.0, 600.0)).color(FG_DARK))
                .on_press(move |st: &mut ExampleAppState, tx: &mut Tx| {
                    st.apply_action(ExampleAction::CloseTab(tid), tx);
                }),
        );
        strip = strip.child(chip);
    }

    strip.child(action_btn(
        "new-tab-btn",
        "+",
        s.runtime.is_some(),
        false,
        |st, tx| {
            st.apply_action(ExampleAction::NewTab(None), tx);
        },
    ))
}

fn render_nav_bar(s: &ExampleAppState, active_tab: Option<&ExampleTabModel>) -> El {
    let can_back = active_tab.is_some_and(|t| t.can_go_back);
    let can_fwd = active_tab.is_some_and(|t| t.can_go_forward);
    let is_loading = active_tab.is_some_and(|t| t.is_loading);
    let zoom_pct = active_tab.map_or(100, |t| {
        zoom_level_to_percent(f64::from(t.zoom_level_milli) / 1000.0).round() as i32
    });
    let fallback_edit = rune::TextEdit::new("");
    let addr_edit = active_tab.map_or(&fallback_edit, |t| &t.address_edit);
    let backend_badge = match (s.config.host_mode, s.config.backend) {
        (ExampleHostMode::NativeHwnd, _) => "NativeHWND",
        (ExampleHostMode::Osr, cef_rs_rune::contracts::RenderPreference::D3d11Required) => {
            "OSR · D3D12 Zero-Copy"
        }
        (ExampleHostMode::Osr, cef_rs_rune::contracts::RenderPreference::SoftwareRequired) => {
            "OSR · Software"
        }
        (ExampleHostMode::Osr, _) => "OSR · Auto",
    };

    row()
        .key("nav-bar")
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(BG_SURFACE)
        .border(1.0, BORDER_SUBTLE)
        .child(action_btn(
            "nav-home",
            "Home",
            s.runtime.is_some(),
            false,
            |st, tx| {
                st.apply_action(ExampleAction::NavigateHome, tx);
            },
        ))
        .child(action_btn("nav-back", "<", can_back, false, |st, tx| {
            st.apply_action(ExampleAction::Back, tx);
        }))
        .child(action_btn("nav-fwd", ">", can_fwd, false, |st, tx| {
            st.apply_action(ExampleAction::Forward, tx);
        }))
        .child(action_btn(
            "nav-reload",
            if is_loading { "Stop" } else { "Reload" },
            s.runtime.is_some(),
            false,
            move |st, tx| {
                st.apply_action(
                    if is_loading {
                        ExampleAction::StopLoading
                    } else {
                        ExampleAction::Reload
                    },
                    tx,
                );
            },
        ))
        .child(
            text_input(addr_edit, TextStyle::new(13.0, 400.0))
                .key("url-bar")
                .label("Address bar")
                .single_line()
                .grow(1.0)
                .px(10.0)
                .py(5.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("Enter URL...", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .active_tab_mut()
                        .expect("active tab exists")
                        .address_edit
                })
                .on_submit(|st: &mut ExampleAppState, tx: &mut Tx| {
                    if let Some(url) = st.model.active_tab().map(|t| t.address_edit.text.clone()) {
                        st.apply_action(ExampleAction::NavigateActive(url), tx);
                    }
                }),
        )
        .child(action_btn(
            "nav-go",
            "Go",
            s.runtime.is_some(),
            true,
            |st, tx| {
                if let Some(url) = st.model.active_tab().map(|t| t.address_edit.text.clone()) {
                    st.apply_action(ExampleAction::NavigateActive(url), tx);
                }
            },
        ))
        .child(action_btn(
            "nav-shot",
            "Shot",
            s.runtime.is_some(),
            false,
            |st, tx| {
                st.apply_action(ExampleAction::CaptureScreenshot, tx);
            },
        ))
        .child(
            row()
                .key("backend-badge")
                .px(8.0)
                .py(4.0)
                .radius(4.0)
                .fill(BG_ACCENT_SOFT)
                .center()
                .child(
                    text(format!("{backend_badge} · {zoom_pct}%"))
                        .font(TextStyle::new(11.5, 600.0))
                        .color(BG_ACCENT),
                ),
        )
}

fn render_find_bar(tab: &ExampleTabModel) -> El {
    let counter = format_find_counter(&tab.find);
    let counter_color = if tab.find.quarantined || tab.find.last_error.is_some() {
        FG_ERR
    } else {
        FG_MUTED
    };

    row()
        .key("find-bar")
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .fill(BG_SURFACE)
        .border(1.0, BORDER_SUBTLE)
        .child(
            text("Find:")
                .font(TextStyle::new(12.0, 500.0))
                .color(FG_DARK),
        )
        .child(
            text_input(&tab.find.query_edit, TextStyle::new(12.0, 400.0))
                .key("find-query-input")
                .label("Find in page")
                .single_line()
                .w(220.0)
                .px(8.0)
                .py(4.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("Find in page...", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .active_tab_mut()
                        .expect("active tab exists")
                        .find
                        .query_edit
                })
                .on_submit(|st: &mut ExampleAppState, tx| {
                    st.apply_action(
                        ExampleAction::FindDispatch {
                            forward: true,
                            force_find_next: true,
                        },
                        tx,
                    );
                }),
        )
        .child(action_btn(
            "find-case",
            "Aa",
            true,
            tab.find.match_case,
            |st, tx| {
                st.apply_action(ExampleAction::FindToggleCase, tx);
            },
        ))
        .child(action_btn("find-prev", "Prev", true, false, |st, tx| {
            st.apply_action(
                ExampleAction::FindDispatch {
                    forward: false,
                    force_find_next: true,
                },
                tx,
            );
        }))
        .child(action_btn("find-next", "Next", true, false, |st, tx| {
            st.apply_action(
                ExampleAction::FindDispatch {
                    forward: true,
                    force_find_next: true,
                },
                tx,
            );
        }))
        .child(
            text(counter)
                .font(TextStyle::new(12.0, 500.0))
                .color(counter_color),
        )
        .child(row().grow(1.0))
        .child(action_btn("find-close", "×", true, false, |st, tx| {
            st.apply_action(ExampleAction::CloseFindBar, tx);
        }))
}

fn card_box(title: &'static str, body: El) -> El {
    col()
        .w_full()
        .fill(BG_SURFACE)
        .border(1.0, BORDER_SUBTLE)
        .radius(4.0)
        .child(
            row().w_full().px(10.0).py(5.0).fill(BG_ACCENT).child(
                text(title)
                    .font(TextStyle::new(12.0, 600.0))
                    .color(FG_WHITE),
            ),
        )
        .child(col().w_full().padding(8.0).gap(6.0).child(body))
}

fn slider_value_from_x(x: f32, width: f32, knob_d: f32, min: f32, max: f32, step: f32) -> f32 {
    let travel = (width - knob_d).max(0.0);
    let frac = if travel > 0.0 {
        ((x - knob_d * 0.5) / travel).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let raw = min + frac * (max - min);
    let snapped = if step > 0.0 && step.is_finite() {
        min + ((raw - min) / step).round() * step
    } else {
        raw
    };
    snapped.clamp(min, max)
}

fn render_slider(
    key: &'static str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    get_current: impl Fn(&ExampleAppState) -> f32 + 'static,
    on_change: impl Fn(&mut ExampleAppState, f32, &mut Tx) + 'static,
) -> El {
    let width = 136.0_f32;
    let height = 20.0_f32;
    let knob_d = 14.0_f32;
    let bar_h = 4.0_f32;
    let travel = (width - knob_d).max(0.0);
    let span = (max - min).max(f32::EPSILON);
    let frac = ((value - min) / span).clamp(0.0, 1.0);
    let fill_w = (knob_d * 0.5 + frac * travel).min(width);
    let knob_x = (frac * travel).clamp(0.0, travel);
    let track_y = (height - bar_h) * 0.5;
    let knob_y = (height - knob_d) * 0.5;

    el().key(key)
        .size(width, height)
        .cursor(Cursor::Pointer)
        .child(
            el().key(format!("{key}-track"))
                .size(width, bar_h)
                .absolute(0.0, track_y)
                .radius(bar_h * 0.5)
                .fill(BG_SLIDER_TRACK),
        )
        .child(
            el().key(format!("{key}-fill"))
                .size(fill_w, bar_h)
                .absolute(0.0, track_y)
                .radius(bar_h * 0.5)
                .fill(BG_ACCENT),
        )
        .child(
            el().key(format!("{key}-knob"))
                .size(knob_d, knob_d)
                .absolute(knob_x, knob_y)
                .radius(knob_d * 0.5)
                .fill(BG_ACCENT)
                .border(1.5, FG_WHITE),
        )
        .on_drag(move |st: &mut ExampleAppState, d: &mut Drag, tx: &mut Tx| {
            let w = if d.w > knob_d { d.w } else { width };
            let next = slider_value_from_x(d.x, w, knob_d, min, max, step);
            match d.phase {
                Phase::Down => {
                    d.data = get_current(st);
                    on_change(st, next, tx);
                }
                Phase::Move => {
                    tx.instant();
                    on_change(st, next, tx);
                }
                Phase::Up => {
                    let final_val = if d.cancelled() { d.data } else { next };
                    on_change(st, final_val, tx);
                }
            }
        })
}

fn render_viewport_watermark() -> El {
    let mut layer = col()
        .key("viewport-watermark")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .gap(32.0);
    for row_idx in 0..8 {
        let mut r = row()
            .key(format!("wm-row-{row_idx}"))
            .gap(48.0)
            .px(if row_idx % 2 == 0 { 16.0 } else { 96.0 });
        for col_idx in 0..4 {
            r = r.child(
                text("cef-rs-component Rocks!")
                    .key(format!("wm-{row_idx}-{col_idx}"))
                    .font(TextStyle::new(26.0, 700.0))
                    .color(FG_WATERMARK)
                    .rotate(-22.5_f32.to_radians()),
            );
        }
        layer = layer.child(r);
    }
    layer
}

fn render_sidebar(tab: &ExampleTabModel) -> El {
    let zoom_pct = zoom_level_to_percent(f64::from(tab.zoom_level_milli) / 1000.0).round() as i32;
    let angle_card = col()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .gap(6.0)
                .child(
                    row()
                        .key("sb-angle-reset")
                        .cursor(Cursor::Pointer)
                        .child(
                            text(format!("Angle: {:.0}°", tab.render_angle_deg))
                                .font(TextStyle::new(11.5, 500.0))
                                .color(FG_DARK),
                        )
                        .on_press(|st: &mut ExampleAppState, tx: &mut Tx| {
                            st.apply_action(ExampleAction::SetRenderAngle(0.0), tx);
                        }),
                )
                .child(render_slider(
                    "sb-angle-slider",
                    tab.render_angle_deg,
                    -180.0,
                    180.0,
                    1.0,
                    |st| st.model.active_tab().map_or(0.0, |t| t.render_angle_deg),
                    |st, val, tx| {
                        st.apply_action(ExampleAction::SetRenderAngle(val), tx);
                    },
                )),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .gap(6.0)
                .child(
                    row()
                        .key("sb-opacity-reset")
                        .cursor(Cursor::Pointer)
                        .child(
                            text(format!("Opacity: {:.0}%", tab.watermark_opacity * 100.0))
                                .font(TextStyle::new(11.5, 500.0))
                                .color(FG_DARK),
                        )
                        .on_press(|st: &mut ExampleAppState, tx: &mut Tx| {
                            st.apply_action(ExampleAction::SetWatermarkOpacity(1.0), tx);
                        }),
                )
                .child(render_slider(
                    "sb-opacity-slider",
                    tab.watermark_opacity,
                    0.0,
                    1.0,
                    0.01,
                    |st| st.model.active_tab().map_or(0.95, |t| t.watermark_opacity),
                    |st, val, tx| {
                        st.apply_action(ExampleAction::SetWatermarkOpacity(val), tx);
                    },
                )),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .gap(6.0)
                .child(
                    text(format!("Zoom: {zoom_pct}%"))
                        .font(TextStyle::new(11.5, 400.0))
                        .color(FG_DARK),
                )
                .child(
                    row()
                        .gap(4.0)
                        .child(action_btn("sb-z-", "-", true, false, |st, tx| {
                            st.apply_action(ExampleAction::ZoomSteps(-1), tx);
                        }))
                        .child(action_btn("sb-z0", "1:1", true, false, |st, tx| {
                            st.apply_action(ExampleAction::ZoomReset, tx);
                        }))
                        .child(action_btn("sb-z+", "+", true, false, |st, tx| {
                            st.apply_action(ExampleAction::ZoomSteps(1), tx);
                        })),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .gap(6.0)
                .child(
                    text(format!("Drag regions: {}", tab.draggable_region_count))
                        .font(TextStyle::new(11.0, 400.0))
                        .color(FG_MUTED),
                )
                .child(action_btn(
                    "sb-devtools",
                    if tab.devtools_open {
                        "DevTools*"
                    } else {
                        "DevTools"
                    },
                    true,
                    tab.devtools_open,
                    |st, tx| {
                        st.apply_action(ExampleAction::ToggleDevTools, tx);
                    },
                )),
        );

    let exec_card = col()
        .w_full()
        .gap(6.0)
        .child(
            text_input(&tab.execute_js_edit, TextStyle::new(12.0, 400.0))
                .key("sb-exec-input")
                .label("Execute JavaScript")
                .w_full()
                .h(58.0)
                .px(6.0)
                .py(4.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("<type JS to execute>", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .active_tab_mut()
                        .expect("active tab exists")
                        .execute_js_edit
                }),
        )
        .child(action_btn(
            "sb-exec-btn",
            "Execute",
            true,
            true,
            |st, tx| {
                if let Some(script) = st
                    .model
                    .active_tab()
                    .map(|t| t.execute_js_edit.text.clone())
                {
                    st.apply_action(ExampleAction::ExecuteJs(script), tx);
                }
            },
        ));

    let eval_card = col()
        .w_full()
        .gap(6.0)
        .child(
            text_input(&tab.evaluate_js_edit, TextStyle::new(12.0, 400.0))
                .key("sb-eval-input")
                .label("Evaluate JavaScript")
                .w_full()
                .h(46.0)
                .px(6.0)
                .py(4.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("<type JS expression>", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .active_tab_mut()
                        .expect("active tab exists")
                        .evaluate_js_edit
                }),
        )
        .child(action_btn(
            "sb-eval-btn",
            "Evaluate",
            true,
            true,
            |st, tx| {
                if let Some(script) = st
                    .model
                    .active_tab()
                    .map(|t| t.evaluate_js_edit.text.clone())
                {
                    st.apply_action(ExampleAction::EvaluateJs(script), tx);
                }
            },
        ))
        .child(
            text(format!("Result: {}", tab.evaluate_js_result))
                .font(TextStyle::new(11.5, 500.0))
                .color(FG_DARK),
        );

    let tests_card = action_btn(
        "sb-stress-btn",
        "Javascript Binding Stress Test",
        true,
        true,
        |st, tx| {
            st.apply_action(ExampleAction::RunBindingStressTest, tx);
        },
    );

    col()
        .key("right-sidebar")
        .w(304.0)
        .h_full()
        .min_h(0.0)
        .padding(6.0)
        .gap(6.0)
        .fill(BG_MENU)
        .border(1.0, BORDER_SUBTLE)
        .child(card_box("Tweak Rendering", angle_card))
        .child(card_box("Execute Javascript (Async)", exec_card))
        .child(card_box("Evaluate Javascript (Async)", eval_card))
        .child(card_box("Tests", tests_card))
}

fn render_download_panel(tab: &ExampleTabModel) -> El {
    let dl = &tab.download;
    let tab_id = tab.id;
    let can_cancel = dl.download_id.is_some() && !dl.is_complete && !dl.is_cancelled;
    let folder_path = (!dl.full_path.is_empty()).then(|| PathBuf::from(&dl.full_path));

    let dl_row = |k: &'static str, v: String| {
        row()
            .w_full()
            .justify_between()
            .gap(6.0)
            .child(text(k).font(TextStyle::new(11.0, 500.0)).color(FG_MUTED))
            .child(text(v).font(TextStyle::new(11.0, 400.0)).color(FG_DARK))
    };

    let mut body = col()
        .w_full()
        .gap(4.0)
        .child(dl_row("Last action:", dl.last_action.clone()))
        .child(dl_row("InProgress:", dl.is_in_progress.to_string()))
        .child(dl_row("Complete:", dl.is_complete.to_string()))
        .child(dl_row("Cancelled:", dl.is_cancelled.to_string()))
        .child(dl_row(
            "Percent:",
            dl.percent_complete.map_or("-".into(), |p| format!("{p}%")),
        ))
        .child(dl_row("Received:", dl.received_bytes.to_string()))
        .child(dl_row("Suggested:", dl.suggested_file_name.clone()))
        .child(dl_row("Path:", dl.full_path.clone()));

    if can_cancel {
        body = body.child(action_btn(
            "dl-cancel-btn",
            "Cancel Download",
            true,
            false,
            move |st, tx| {
                st.apply_action(ExampleAction::CancelDownload(tab_id), tx);
            },
        ));
    }
    if let Some(p) = folder_path {
        body = body.child(action_btn(
            "dl-open-folder-btn",
            "Open Containing Folder",
            true,
            false,
            move |st, tx| {
                st.apply_action(ExampleAction::OpenContainingFolder(p.clone()), tx);
            },
        ));
    }

    col()
        .key("download-panel")
        .w(260.0)
        .h_full()
        .min_h(0.0)
        .padding(6.0)
        .fill(BG_MENU)
        .border(1.0, BORDER_SUBTLE)
        .child(card_box("Download info", body))
}

fn render_status_bar(s: &ExampleAppState, active_tab: Option<&ExampleTabModel>) -> El {
    let active_rt = active_tab.and_then(|t| s.tabs.get(&t.id));
    let (gpu_frames, sw_frames) = match active_rt.and_then(|t| t.view.surface_stats()) {
        Some(st) => (st.gpu_frames_pushed, st.software_frames_pushed),
        None => (0, 0),
    };
    let maps = active_rt
        .and_then(|t| {
            s.runtime
                .as_ref()
                .and_then(|rt| rt.frame_capture_diagnostics(t.browser_id).ok())
        })
        .map_or(0, |d| d.maps);
    let drag_cnt = active_tab.map_or(0, |t| t.draggable_region_count);
    let msg = active_tab
        .map(|t| {
            if !t.status_message.is_empty() {
                t.status_message.as_str()
            } else {
                t.output_message.as_str()
            }
        })
        .unwrap_or(&s.status_note);

    row()
        .key("status-bar")
        .w_full()
        .h(24.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .fill(BG_MENU)
        .border(1.0, BORDER_SUBTLE)
        .child(
            text(format!(
                "GPU:{gpu_frames} SW:{sw_frames} Maps:{maps} Drag:{drag_cnt}"
            ))
            .font(TextStyle::new(11.0, 600.0))
            .color(FG_DARK),
        )
        .child(text(msg).font(TextStyle::new(11.0, 400.0)).color(FG_MUTED))
}

fn modal_shell(key: &'static str, title: &str, width: f32, body: El, buttons: Vec<El>) -> El {
    let mut footer = row().w_full().justify_end().gap(8.0);
    for btn in buttons {
        footer = footer.child(btn);
    }

    col()
        .key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(BG_BACKDROP)
        .child(
            col()
                .w(width)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .radius(6.0)
                .child(
                    row().w_full().px(14.0).py(8.0).fill(BG_ACCENT).child(
                        text(title)
                            .font(TextStyle::new(13.0, 600.0))
                            .color(FG_WHITE),
                    ),
                )
                .child(
                    col()
                        .w_full()
                        .padding(14.0)
                        .gap(10.0)
                        .child(body)
                        .child(footer),
                ),
        )
}

fn render_js_dialog_modal(dlg: &PendingJsDialog) -> El {
    let title = match dlg.kind {
        JsDialogKind::Alert => "JavaScript Alert",
        JsDialogKind::Confirm => "JavaScript Confirm",
        JsDialogKind::Prompt => "JavaScript Prompt",
    };
    let mut body = col()
        .w_full()
        .gap(8.0)
        .child(
            text(format!("Origin: {}", dlg.origin_url))
                .font(TextStyle::new(11.5, 400.0))
                .color(FG_MUTED),
        )
        .child(
            text(&dlg.message)
                .font(TextStyle::new(12.5, 400.0))
                .color(FG_DARK),
        );
    if dlg.kind == JsDialogKind::Prompt {
        body = body.child(
            text_input(&dlg.prompt_edit, TextStyle::new(12.0, 400.0))
                .key("js-prompt-input")
                .label("JavaScript prompt input")
                .single_line()
                .w_full()
                .px(8.0)
                .py(5.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .pending_js_dialog
                        .as_mut()
                        .expect("pending js dialog")
                        .prompt_edit
                })
                .on_submit(|st: &mut ExampleAppState, tx| {
                    st.apply_action(ExampleAction::ResolveJsDialog { accept: true }, tx);
                }),
        );
    }
    let mut btns = Vec::new();
    if dlg.kind != JsDialogKind::Alert {
        btns.push(action_btn(
            "js-dlg-cancel",
            "Cancel",
            true,
            false,
            |st, tx| {
                st.apply_action(ExampleAction::ResolveJsDialog { accept: false }, tx);
            },
        ));
    }
    btns.push(action_btn("js-dlg-ok", "OK", true, true, |st, tx| {
        st.apply_action(ExampleAction::ResolveJsDialog { accept: true }, tx);
    }));
    modal_shell("js-dialog-modal", title, 460.0, body, btns)
}

fn render_permission_modal(modal: &PendingPermissionModal) -> El {
    let title = match modal.request.kind {
        PermissionKind::MediaAccess => "Media Access Request",
        PermissionKind::PermissionPrompt => "Site Permission Request",
    };
    let flags = format_permission_flags(modal.request.kind, modal.request.requested_permissions);
    let body = col()
        .w_full()
        .gap(6.0)
        .child(
            text(format!("Origin: {}", modal.request.requesting_origin))
                .font(TextStyle::new(12.0, 400.0))
                .color(FG_DARK),
        )
        .child(
            text(format!("Requested: {flags}"))
                .font(TextStyle::new(12.0, 400.0))
                .color(FG_MUTED),
        );
    modal_shell(
        "perm-modal",
        title,
        460.0,
        body,
        vec![
            action_btn("perm-deny", "Deny", true, false, |st, tx| {
                st.apply_action(ExampleAction::ResolvePermission { allow: false }, tx);
            }),
            action_btn("perm-allow", "Allow", true, true, |st, tx| {
                st.apply_action(ExampleAction::ResolvePermission { allow: true }, tx);
            }),
        ],
    )
}

fn render_auth_modal(modal: &PendingAuthModal) -> El {
    let scope_kind = if modal.request.is_proxy {
        "Proxy"
    } else {
        "Origin Server"
    };
    let title = format!("Authentication Required ({scope_kind})");
    let body = col()
        .w_full()
        .gap(8.0)
        .child(
            text(format!(
                "{} {}:{}  (scheme: {}, realm: {})",
                scope_kind,
                modal.request.host,
                modal.request.port,
                modal.request.scheme,
                if modal.request.realm.is_empty() {
                    "<default>"
                } else {
                    &modal.request.realm
                }
            ))
            .font(TextStyle::new(12.0, 400.0))
            .color(FG_DARK),
        )
        .child(
            text_input(&modal.username_edit, TextStyle::new(12.0, 400.0))
                .key("auth-user-input")
                .label("Authentication username")
                .single_line()
                .w_full()
                .px(8.0)
                .py(5.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("Username", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .pending_auth
                        .front_mut()
                        .expect("pending auth")
                        .username_edit
                }),
        )
        .child(
            text_input(&modal.password_edit, TextStyle::new(12.0, 400.0))
                .key("auth-pass-input")
                .label("Authentication password")
                .secure()
                .single_line()
                .w_full()
                .px(8.0)
                .py(5.0)
                .radius(4.0)
                .fill(BG_SURFACE)
                .border(1.0, BORDER_SUBTLE)
                .color(FG_DARK)
                .placeholder("Password", FG_MUTED)
                .on_edit(|st: &mut ExampleAppState| {
                    &mut st
                        .model
                        .pending_auth
                        .front_mut()
                        .expect("pending auth")
                        .password_edit
                })
                .on_submit(|st: &mut ExampleAppState, tx| {
                    st.apply_action(ExampleAction::ResolveAuth { submit: true }, tx);
                }),
        );
    modal_shell(
        "auth-modal",
        &title,
        460.0,
        body,
        vec![
            action_btn("auth-cancel", "Cancel", true, false, |st, tx| {
                st.apply_action(ExampleAction::ResolveAuth { submit: false }, tx);
            }),
            action_btn("auth-submit", "Sign In", true, true, |st, tx| {
                st.apply_action(ExampleAction::ResolveAuth { submit: true }, tx);
            }),
        ],
    )
}

fn render_certificate_modal(modal: &PendingCertModal, selected_index: Option<usize>) -> El {
    match &modal.kind {
        PendingCertKind::ServerError(err) => {
            let body = col()
                .w_full()
                .gap(6.0)
                .child(
                    text(format!("Request URL: {}", err.request_url))
                        .font(TextStyle::new(12.0, 400.0))
                        .color(FG_DARK),
                )
                .child(
                    text(format!("Certificate error code: {}", err.cert_error))
                        .font(TextStyle::new(12.0, 400.0))
                        .color(FG_MUTED),
                );
            modal_shell(
                "cert-modal",
                "TLS Certificate Warning",
                500.0,
                body,
                vec![
                    action_btn("cert-cancel", "Cancel", true, false, |st, tx| {
                        st.apply_action(ExampleAction::ResolveCertificate { accept: false }, tx);
                    }),
                    action_btn("cert-proceed", "Proceed", true, true, |st, tx| {
                        st.apply_action(ExampleAction::ResolveCertificate { accept: true }, tx);
                    }),
                ],
            )
        }
        PendingCertKind::ClientSelect(req) => {
            let active_idx = selected_index
                .filter(|idx| req.certificates.iter().any(|c| c.index == *idx))
                .or_else(|| req.certificates.first().map(|c| c.index));
            let mut list = col()
                .key("client-cert-list")
                .w_full()
                .h(180.0)
                .min_h(0.0)
                .gap(4.0)
                .scroll(ScrollSpec::default());
            for cert in &req.certificates {
                let idx = cert.index;
                let selected = active_idx == Some(idx);
                list = list.child(
                    row()
                        .key(format!("client-cert-{idx}"))
                        .w_full()
                        .padding(6.0)
                        .radius(4.0)
                        .fill(if selected { BG_ACCENT_SOFT } else { BG_SURFACE })
                        .border(1.0, if selected { BG_ACCENT } else { BORDER_SUBTLE })
                        .child(
                            text(client_cert_row_label(cert))
                                .font(TextStyle::new(11.5, 400.0))
                                .color(FG_DARK),
                        )
                        .on_press(move |st: &mut ExampleAppState| {
                            st.selected_cert_index = Some(idx);
                        }),
                );
            }
            let body = col()
                .w_full()
                .gap(6.0)
                .child(
                    text(format!(
                        "{} {}:{}",
                        if req.is_proxy { "Proxy" } else { "Origin" },
                        req.host,
                        req.port
                    ))
                    .font(TextStyle::new(12.0, 400.0))
                    .color(FG_DARK),
                )
                .child(list);
            modal_shell(
                "cert-modal",
                "Select Client Certificate",
                520.0,
                body,
                vec![
                    action_btn("cert-cancel", "Cancel", true, false, |st, tx| {
                        st.apply_action(ExampleAction::ResolveCertificate { accept: false }, tx);
                    }),
                    action_btn("cert-accept", "Select", true, true, |st, tx| {
                        st.apply_action(ExampleAction::ResolveCertificate { accept: true }, tx);
                    }),
                ],
            )
        }
    }
}

fn render_before_unload_modal(modal: &PendingBeforeUnloadModal) -> El {
    let (title, msg) = before_unload_copy(modal.is_reload);
    let body = text(msg).font(TextStyle::new(12.0, 400.0)).color(FG_DARK);
    modal_shell(
        "before-unload-modal",
        title,
        440.0,
        col().w_full().child(body),
        vec![
            action_btn("bu-stay", "Stay", true, false, |st, tx| {
                st.apply_action(ExampleAction::ResolveBeforeUnload(false), tx);
            }),
            action_btn("bu-leave", "Leave", true, true, |st, tx| {
                st.apply_action(ExampleAction::ResolveBeforeUnload(true), tx);
            }),
        ],
    )
}

fn render_source_modal(source_text: &str, bytes: usize) -> El {
    let preview: String = source_text.chars().take(128 * 1024).collect();
    let body = col()
        .w_full()
        .gap(8.0)
        .child(
            text(format!("Page source — read only ({bytes} bytes)"))
                .font(TextStyle::new(12.0, 500.0))
                .color(FG_MUTED),
        )
        .child(
            col()
                .key("source-viewer-scroll")
                .w_full()
                .h(420.0)
                .min_h(0.0)
                .padding(10.0)
                .radius(4.0)
                .fill(BG_SOURCE)
                .scroll(ScrollSpec::default())
                .child(
                    text(preview)
                        .font(TextStyle::new(12.0, 400.0))
                        .color(FG_WHITE),
                ),
        );
    modal_shell(
        "source-modal",
        "Page Source",
        860.0,
        body,
        vec![action_btn("source-close", "Close", true, true, |st, tx| {
            st.apply_action(ExampleAction::CloseSourceViewer, tx);
        })],
    )
}

fn render_notice_modal(title: &str, message: &str) -> El {
    modal_shell(
        "notice-modal",
        title,
        460.0,
        col().w_full().child(
            text(message)
                .font(TextStyle::new(12.0, 400.0))
                .color(FG_DARK),
        ),
        vec![action_btn("notice-ok", "OK", true, true, |st, tx| {
            st.apply_action(ExampleAction::DismissNoticeDialog, tx);
        })],
    )
}

#[cfg(test)]
mod tests {
    use super::slider_value_from_x;

    #[test]
    fn slider_value_from_x_maps_edges_midpoints_and_clamps() {
        let w = 136.0;
        let knob = 14.0;
        assert_eq!(
            slider_value_from_x(-20.0, w, knob, -180.0, 180.0, 1.0),
            -180.0
        );
        assert_eq!(
            slider_value_from_x(7.0, w, knob, -180.0, 180.0, 1.0),
            -180.0
        );
        assert_eq!(slider_value_from_x(68.0, w, knob, -180.0, 180.0, 1.0), 0.0);
        assert_eq!(
            slider_value_from_x(129.0, w, knob, -180.0, 180.0, 1.0),
            180.0
        );
        assert_eq!(
            slider_value_from_x(200.0, w, knob, -180.0, 180.0, 1.0),
            180.0
        );

        assert_eq!(slider_value_from_x(0.0, w, knob, 0.0, 1.0, 0.01), 0.0);
        assert!((slider_value_from_x(68.0, w, knob, 0.0, 1.0, 0.01) - 0.5).abs() < 1e-6);
        assert_eq!(slider_value_from_x(136.0, w, knob, 0.0, 1.0, 0.01), 1.0);
    }
}
