//! Declarative Rune UI for `event-playground`:
//! top tab strip, navigation bar, `CefRuneHost::viewport_el`, and a collapsible
//! right-hand Event Hook Inspector & Policy Panel.

use std::sync::atomic::Ordering;

use rune::{Color, Cursor, El, ScrollSpec, TextStyle, col, row, text, text_input};

use crate::{
    InspectorTab, LogFilter, PlaygroundApp,
    hooks::{
        AuthHookMode, DownloadHookMode, EventCategory, FileDialogHookMode, PermissionHookMode,
        PopupHookMode,
    },
};

const BG_WINDOW: Color = Color {
    r: 0.08,
    g: 0.10,
    b: 0.14,
    a: 1.0,
};
const BG_BAR: Color = Color {
    r: 0.11,
    g: 0.14,
    b: 0.20,
    a: 1.0,
};
const BG_PANEL: Color = Color {
    r: 0.09,
    g: 0.12,
    b: 0.17,
    a: 1.0,
};
const BG_CARD: Color = Color {
    r: 0.13,
    g: 0.17,
    b: 0.24,
    a: 1.0,
};
const BG_ACCENT: Color = Color {
    r: 0.38,
    g: 0.40,
    b: 0.94,
    a: 1.0,
};
const BG_ON: Color = Color {
    r: 0.11,
    g: 0.48,
    b: 0.30,
    a: 1.0,
};
const BG_OFF: Color = Color {
    r: 0.22,
    g: 0.25,
    b: 0.32,
    a: 1.0,
};
const BORDER: Color = Color {
    r: 0.20,
    g: 0.25,
    b: 0.34,
    a: 1.0,
};
const FG_TEXT: Color = Color {
    r: 0.92,
    g: 0.94,
    b: 0.98,
    a: 1.0,
};
const FG_MUTED: Color = Color {
    r: 0.60,
    g: 0.66,
    b: 0.76,
    a: 1.0,
};

pub fn render_app(s: &PlaygroundApp) -> El {
    let ux = s.host.active_ux();
    let ready = s.host.is_ready();

    let tab_strip = render_tab_strip(s);
    let toolbar = render_toolbar(s, ready, ux.can_go_back, ux.can_go_forward);

    let mut content = row().key("pg-content").w_full().grow(1.0).min_h(0.0);
    content = content.child(s.host.viewport_el::<PlaygroundApp>("pg-browser"));
    if s.inspector_open {
        content = content.child(render_inspector(s));
    }

    let status_bar = render_status_bar(s);

    let shell = col()
        .key("pg-shell")
        .w_full()
        .h_full()
        .fill(BG_WINDOW)
        .child(tab_strip)
        .child(toolbar)
        .child(content)
        .child(status_bar);

    s.host.wrap_root::<PlaygroundApp>(shell)
}

fn btn(
    key: impl Into<String>,
    label: impl Into<String>,
    enabled: bool,
    bg: Color,
    on_press: impl Fn(&mut PlaygroundApp, &mut rune::Tx) + 'static,
) -> El {
    let mut e = row()
        .key(key)
        .px(9.0)
        .py(4.0)
        .radius(4.0)
        .fill(if enabled { bg } else { BG_BAR })
        .border(1.0, BORDER)
        .center()
        .child(
            text(label)
                .font(TextStyle::new(11.5, 500.0))
                .color(if enabled { FG_TEXT } else { FG_MUTED }),
        );
    if enabled {
        e = e.cursor(Cursor::Pointer).on_press(on_press);
    }
    e
}

fn render_tab_strip(s: &PlaygroundApp) -> El {
    let active_id = s.host.active_tab_id();
    let tab_count = s.host.tabs().len();
    let mut strip = row()
        .key("pg-tab-strip")
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(BG_WINDOW);

    for tab in s.host.tabs() {
        let tid = tab.id;
        let is_active = Some(tid) == active_id;
        let title = {
            let t = tab.view.ux().title;
            if t.is_empty() {
                format!("Tab {tid}")
            } else {
                t.chars().take(24).collect()
            }
        };
        let mut chip = row()
            .key(format!("pg-tab-{tid}"))
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .radius(5.0)
            .fill(if is_active { BG_CARD } else { BG_BAR })
            .border(1.0, if is_active { BG_ACCENT } else { BORDER })
            .center_y()
            .cursor(Cursor::Pointer)
            .child(text(title).font(TextStyle::new(11.5, 500.0)).color(FG_TEXT))
            .on_press(move |st: &mut PlaygroundApp| {
                st.host.switch_tab(tid);
            });
        if tab_count > 1 {
            chip = chip.child(
                text("x")
                    .font(TextStyle::new(11.5, 600.0))
                    .color(FG_MUTED)
                    .on_press(move |st: &mut PlaygroundApp| {
                        st.host.close_tab(tid);
                    }),
            );
        }
        strip = strip.child(chip);
    }

    strip.child(btn(
        "pg-new-tab",
        "+ Tab",
        s.host.is_ready(),
        BG_CARD,
        |st, _| {
            let url = st.lab_home_url();
            let _ = st.host.open_tab(url);
        },
    ))
}

fn render_toolbar(s: &PlaygroundApp, ready: bool, can_back: bool, can_fwd: bool) -> El {
    row()
        .key("pg-toolbar")
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(BG_BAR)
        .border(1.0, BORDER)
        .child(btn("pg-back", "<", can_back, BG_CARD, |st, _| {
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.go_back();
            }
        }))
        .child(btn("pg-fwd", ">", can_fwd, BG_CARD, |st, _| {
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.go_forward();
            }
        }))
        .child(btn("pg-reload", "Reload", ready, BG_CARD, |st, _| {
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.reload();
            }
        }))
        .child(btn("pg-home", "Lab Home", ready, BG_CARD, |st, _| {
            let url = st.lab_home_url();
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.navigate(url);
            }
        }))
        .child(
            text_input(&s.url_edit, TextStyle::new(12.0, 400.0))
                .key("pg-url-input")
                .label("Address")
                .single_line()
                .grow(1.0)
                .px(8.0)
                .py(4.0)
                .radius(4.0)
                .fill(BG_WINDOW)
                .border(1.0, BORDER)
                .color(FG_TEXT)
                .on_edit(|st: &mut PlaygroundApp| &mut st.url_edit)
                .on_submit(|st: &mut PlaygroundApp, _| {
                    st.navigate_from_bar();
                }),
        )
        .child(btn("pg-go", "Go", ready, BG_ACCENT, |st, _| {
            st.navigate_from_bar();
        }))
        .child(btn("pg-devtools", "DevTools", ready, BG_CARD, |st, _| {
            if let (Some(rt), Some(tab)) = (st.host.runtime(), st.host.active_tab()) {
                let _ = tab.view.open_devtools(rt);
            }
        }))
        .child(btn(
            "pg-toggle-inspector",
            if s.inspector_open {
                "Hide Hooks"
            } else {
                "Show Hooks"
            },
            true,
            BG_CARD,
            |st, _| {
                st.inspector_open = !st.inspector_open;
            },
        ))
}

fn render_inspector(s: &PlaygroundApp) -> El {
    let tab_bar = row()
        .key("pg-insp-tabs")
        .w_full()
        .gap(6.0)
        .child(btn(
            "pg-insp-rules",
            "Rules",
            true,
            if s.inspector_tab == InspectorTab::Rules {
                BG_ACCENT
            } else {
                BG_CARD
            },
            |st, _| st.inspector_tab = InspectorTab::Rules,
        ))
        .child(btn(
            "pg-insp-events",
            "Event Log",
            true,
            if s.inspector_tab == InspectorTab::Events {
                BG_ACCENT
            } else {
                BG_CARD
            },
            |st, _| st.inspector_tab = InspectorTab::Events,
        ))
        .child(btn(
            "pg-insp-js",
            "JS Eval",
            true,
            if s.inspector_tab == InspectorTab::JsEval {
                BG_ACCENT
            } else {
                BG_CARD
            },
            |st, _| st.inspector_tab = InspectorTab::JsEval,
        ));

    let body = match s.inspector_tab {
        InspectorTab::Rules => render_rules_tab(s),
        InspectorTab::Events => render_events_tab(s),
        InspectorTab::JsEval => render_js_eval_tab(s),
    };

    let demo_bar = row()
        .key("pg-demo-bar")
        .w_full()
        .gap(6.0)
        .child(row().grow(1.0).child(btn(
            "pg-run-net-demo",
            "Run Net Demo",
            s.host.active_tab().is_some(),
            Color {
                r: 0.06,
                g: 0.42,
                b: 0.54,
                a: 1.0,
            },
            |st, _| st.trigger_net_demo(),
        )))
        .child(row().grow(1.0).child(btn(
            "pg-run-upload-demo",
            "Run Upload Demo",
            s.host.active_tab().is_some(),
            Color {
                r: 0.56,
                g: 0.34,
                b: 0.09,
                a: 1.0,
            },
            |st, _| st.trigger_upload_demo(),
        )));

    col()
        .key("pg-inspector")
        .w(390.0)
        .h_full()
        .min_h(0.0)
        .padding(10.0)
        .gap(8.0)
        .fill(BG_PANEL)
        .border(1.0, BORDER)
        .child(
            text("Event Hook Inspector")
                .font(TextStyle::new(13.5, 600.0))
                .color(FG_TEXT),
        )
        .child(demo_bar)
        .child(tab_bar)
        .child(body)
}

fn toggle_row(
    key: &'static str,
    label: &'static str,
    on: bool,
    toggle: fn(&mut crate::hooks::PlaygroundPolicy),
) -> El {
    row()
        .key(key)
        .w_full()
        .justify_between()
        .center_y()
        .px(8.0)
        .py(5.0)
        .radius(4.0)
        .fill(BG_CARD)
        .child(text(label).font(TextStyle::new(11.5, 400.0)).color(FG_TEXT))
        .child(btn(
            format!("{key}-btn"),
            if on { "ON" } else { "OFF" },
            true,
            if on { BG_ON } else { BG_OFF },
            move |st, _| {
                st.shared.update_policy(toggle);
            },
        ))
}

fn cycle_row(
    key: &'static str,
    label: &'static str,
    value_label: &str,
    cycle: fn(&mut crate::hooks::PlaygroundPolicy),
) -> El {
    row()
        .key(key)
        .w_full()
        .justify_between()
        .center_y()
        .px(8.0)
        .py(5.0)
        .radius(4.0)
        .fill(BG_CARD)
        .child(text(label).font(TextStyle::new(11.5, 400.0)).color(FG_TEXT))
        .child(btn(
            format!("{key}-btn"),
            value_label,
            true,
            BG_ACCENT,
            move |st, _| {
                st.shared.update_policy(cycle);
            },
        ))
}

fn kpi_pill(label: &str, value: u64, accent: Color) -> El {
    row()
        .px(5.0)
        .py(3.0)
        .radius(4.0)
        .fill(BG_WINDOW)
        .border(1.0, accent)
        .child(
            text(format!("{label}:{value}"))
                .font(TextStyle::new(10.0, 600.0))
                .color(accent),
        )
}

fn verdict_pill_color(action: &str) -> Color {
    if action.starts_with("BLOCK")
        || action.ends_with("REJECTED")
        || action.ends_with("DENY")
        || action.ends_with("BLOCKED")
    {
        Color {
            r: 0.94,
            g: 0.36,
            b: 0.36,
            a: 1.0,
        }
    } else if action.starts_with("MOCK") {
        Color {
            r: 0.74,
            g: 0.52,
            b: 0.98,
            a: 1.0,
        }
    } else if action.starts_with("RESP_FILTER") {
        Color {
            r: 0.96,
            g: 0.70,
            b: 0.24,
            a: 1.0,
        }
    } else {
        Color {
            r: 0.32,
            g: 0.84,
            b: 0.55,
            a: 1.0,
        }
    }
}

fn render_rules_tab(s: &PlaygroundApp) -> El {
    let p = s.shared.policy_snapshot();
    let c = &s.shared.counters;

    let metrics = row()
        .key("pg-metrics")
        .w_full()
        .padding(6.0)
        .gap(4.0)
        .radius(4.0)
        .fill(BG_CARD)
        .border(1.0, BORDER)
        .child(kpi_pill(
            "Req",
            c.requests_seen.load(Ordering::Relaxed),
            Color {
                r: 0.45,
                g: 0.76,
                b: 0.98,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "Inj",
            c.headers_injected.load(Ordering::Relaxed),
            Color {
                r: 0.22,
                g: 0.80,
                b: 0.86,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "Blk",
            c.requests_blocked.load(Ordering::Relaxed),
            Color {
                r: 0.94,
                g: 0.42,
                b: 0.42,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "Mock",
            c.requests_mocked.load(Ordering::Relaxed),
            Color {
                r: 0.74,
                g: 0.52,
                b: 0.98,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "Filt",
            c.responses_filtered.load(Ordering::Relaxed),
            Color {
                r: 0.96,
                g: 0.70,
                b: 0.24,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "UpBlk",
            c.uploads_blocked.load(Ordering::Relaxed),
            Color {
                r: 0.96,
                g: 0.48,
                b: 0.36,
                a: 1.0,
            },
        ))
        .child(kpi_pill(
            "Dlg",
            c.file_dialogs_intercepted.load(Ordering::Relaxed),
            Color {
                r: 0.34,
                g: 0.84,
                b: 0.58,
                a: 1.0,
            },
        ));

    let recent_logs = s.shared.snapshot_logs();
    let mut live_verdicts = col()
        .key("pg-live-verdicts")
        .w_full()
        .padding(7.0)
        .gap(4.0)
        .radius(4.0)
        .fill(BG_WINDOW)
        .border(1.0, BORDER)
        .child(
            text("Live Hook Verdicts (latest)")
                .font(TextStyle::new(11.0, 600.0))
                .color(FG_MUTED),
        );
    if recent_logs.is_empty() {
        live_verdicts = live_verdicts.child(
            text("No hook events captured yet.")
                .font(TextStyle::new(10.5, 400.0))
                .color(FG_MUTED),
        );
    } else {
        for ev in recent_logs.iter().rev().take(4) {
            let color = verdict_pill_color(&ev.action);
            live_verdicts = live_verdicts.child(
                row()
                    .key(format!("pg-lv-{}", ev.seq))
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(&ev.action)
                            .font(TextStyle::new(10.0, 700.0))
                            .color(color),
                    )
                    .child(
                        text(&ev.summary)
                            .font(TextStyle::new(10.5, 400.0))
                            .color(FG_TEXT),
                    ),
            );
        }
    }

    col()
        .key("pg-rules-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(6.0)
        .scroll(ScrollSpec::default())
        .child(metrics)
        .child(toggle_row(
            "rule-headers",
            "Inject X-Playground-Hook",
            p.inject_headers,
            |pol| pol.inject_headers = !pol.inject_headers,
        ))
        .child(toggle_row(
            "rule-block-url",
            "Block /blocked URL",
            p.block_url_pattern,
            |pol| pol.block_url_pattern = !pol.block_url_pattern,
        ))
        .child(toggle_row(
            "rule-mock-api",
            "Mock /api/mock Response",
            p.mock_api_enabled,
            |pol| pol.mock_api_enabled = !pol.mock_api_enabled,
        ))
        .child(toggle_row(
            "rule-resp-filter",
            "ResponseBodyFilter (/filter-demo)",
            p.response_filter_enabled,
            |pol| pol.response_filter_enabled = !pol.response_filter_enabled,
        ))
        .child(toggle_row(
            "rule-upload-inspect",
            "Inspect POST/PUT /upload Body",
            p.upload_inspect_enabled,
            |pol| pol.upload_inspect_enabled = !pol.upload_inspect_enabled,
        ))
        .child(toggle_row(
            "rule-upload-block-all",
            "Hard-Block All /upload",
            p.upload_block_all,
            |pol| pol.upload_block_all = !pol.upload_block_all,
        ))
        .child(cycle_row(
            "rule-file-dlg",
            "FileDialog Upload Guard",
            p.file_dialog_mode.label(),
            |pol| {
                pol.file_dialog_mode = match pol.file_dialog_mode {
                    FileDialogHookMode::GuardedOsPicker => FileDialogHookMode::AutoFixtureFile,
                    FileDialogHookMode::AutoFixtureFile => FileDialogHookMode::BlockAll,
                    FileDialogHookMode::BlockAll => FileDialogHookMode::GuardedOsPicker,
                };
            },
        ))
        .child(toggle_row(
            "rule-cookies",
            "Block blocked_* Cookies",
            p.block_tracker_cookies,
            |pol| pol.block_tracker_cookies = !pol.block_tracker_cookies,
        ))
        .child(toggle_row(
            "rule-nav",
            "Block /forbidden-nav",
            p.block_forbidden_nav,
            |pol| pol.block_forbidden_nav = !pol.block_forbidden_nav,
        ))
        .child(cycle_row(
            "rule-popup",
            "Popup Disposition",
            p.popup_mode.label(),
            |pol| {
                pol.popup_mode = match pol.popup_mode {
                    PopupHookMode::OpenInNewTab => PopupHookMode::NativePopup,
                    PopupHookMode::NativePopup => PopupHookMode::BlockAll,
                    PopupHookMode::BlockAll => PopupHookMode::OpenInNewTab,
                };
            },
        ))
        .child(cycle_row(
            "rule-download",
            "Download Policy",
            p.download_mode.label(),
            |pol| {
                pol.download_mode = match pol.download_mode {
                    DownloadHookMode::AllowSafe => DownloadHookMode::BlockAll,
                    DownloadHookMode::BlockAll => DownloadHookMode::AllowSafe,
                };
            },
        ))
        .child(cycle_row(
            "rule-auth",
            "HTTP Basic Auth",
            p.auth_mode.label(),
            |pol| {
                pol.auth_mode = match pol.auth_mode {
                    AuthHookMode::AutoDemoCreds => AuthHookMode::Deny,
                    AuthHookMode::Deny => AuthHookMode::AutoDemoCreds,
                };
            },
        ))
        .child(cycle_row(
            "rule-perm",
            "Media Permission",
            p.permission_mode.label(),
            |pol| {
                pol.permission_mode = match pol.permission_mode {
                    PermissionHookMode::Deny => PermissionHookMode::Allow,
                    PermissionHookMode::Allow => PermissionHookMode::Deny,
                };
            },
        ))
        .child(live_verdicts)
}

fn render_events_tab(s: &PlaygroundApp) -> El {
    let filter_bar = row()
        .key("pg-log-filters")
        .w_full()
        .gap(4.0)
        .child(filter_chip("All", LogFilter::All, s.log_filter))
        .child(filter_chip("NET", LogFilter::Net, s.log_filter))
        .child(filter_chip("UPLOAD", LogFilter::Upload, s.log_filter))
        .child(filter_chip("POLICY", LogFilter::Policy, s.log_filter))
        .child(filter_chip("JSB", LogFilter::Jsb, s.log_filter))
        .child(row().grow(1.0))
        .child(btn("pg-log-clear", "Clear", true, BG_CARD, |st, _| {
            st.shared.clear_logs();
        }));

    let logs = s.shared.snapshot_logs();
    let mut feed = col()
        .key("pg-log-feed")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(5.0)
        .scroll(ScrollSpec::default());

    for ev in logs.iter().rev() {
        let matches = match s.log_filter {
            LogFilter::All => true,
            LogFilter::Net => ev.category == EventCategory::Net,
            LogFilter::Upload => ev.category == EventCategory::Upload,
            LogFilter::Policy => ev.category == EventCategory::Policy,
            LogFilter::Jsb => ev.category == EventCategory::Jsb,
        };
        if !matches {
            continue;
        }
        let cat_color = match ev.category {
            EventCategory::Net => Color {
                r: 0.22,
                g: 0.56,
                b: 0.92,
                a: 1.0,
            },
            EventCategory::Upload => Color {
                r: 0.85,
                g: 0.55,
                b: 0.14,
                a: 1.0,
            },
            EventCategory::Policy => Color {
                r: 0.65,
                g: 0.36,
                b: 0.88,
                a: 1.0,
            },
            EventCategory::Jsb => Color {
                r: 0.14,
                g: 0.68,
                b: 0.45,
                a: 1.0,
            },
        };
        feed = feed.child(
            col()
                .key(format!("pg-ev-{}", ev.seq))
                .w_full()
                .padding(7.0)
                .gap(2.0)
                .radius(4.0)
                .fill(BG_CARD)
                .border(1.0, BORDER)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(format!("#{} [{}]", ev.seq, ev.category.label()))
                                .font(TextStyle::new(10.5, 700.0))
                                .color(cat_color),
                        )
                        .child(
                            text(&ev.action)
                                .font(TextStyle::new(11.0, 600.0))
                                .color(FG_TEXT),
                        ),
                )
                .child(
                    text(&ev.summary)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(FG_TEXT),
                )
                .child(
                    text(&ev.detail)
                        .font(TextStyle::new(10.5, 400.0))
                        .color(FG_MUTED),
                ),
        );
    }

    col()
        .key("pg-events-tab")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(8.0)
        .child(filter_bar)
        .child(feed)
}

fn filter_chip(label: &'static str, target: LogFilter, active: LogFilter) -> El {
    btn(
        format!("pg-flt-{label}"),
        label,
        true,
        if target == active { BG_ACCENT } else { BG_CARD },
        move |st, _| st.log_filter = target,
    )
}

fn render_js_eval_tab(s: &PlaygroundApp) -> El {
    col()
        .key("pg-js-eval-tab")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(8.0)
        .child(
            text_input(&s.js_eval_edit, TextStyle::new(11.5, 400.0))
                .key("pg-js-eval-input")
                .label("JavaScript expression")
                .w_full()
                .h(96.0)
                .padding(8.0)
                .radius(4.0)
                .fill(BG_WINDOW)
                .border(1.0, BORDER)
                .color(FG_TEXT)
                .on_edit(|st: &mut PlaygroundApp| &mut st.js_eval_edit)
                .on_submit(|st: &mut PlaygroundApp, tx| {
                    st.run_js_eval(tx);
                }),
        )
        .child(btn(
            "pg-js-eval-run",
            "Evaluate in Main Frame",
            s.host.active_tab().is_some(),
            BG_ACCENT,
            |st, tx| st.run_js_eval(tx),
        ))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(8.0)
                .radius(4.0)
                .fill(BG_WINDOW)
                .border(1.0, BORDER)
                .scroll(ScrollSpec::default())
                .child(
                    text(&s.js_eval_output)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(FG_TEXT),
                ),
        )
}

fn render_status_bar(s: &PlaygroundApp) -> El {
    let c = &s.shared.counters;
    let stats_str = s
        .host
        .active_tab()
        .and_then(|t| t.view.surface_stats())
        .map_or_else(
            || "NativeHwnd".to_owned(),
            |st| {
                format!(
                    "GPU:{} SW:{}",
                    st.gpu_frames_pushed, st.software_frames_pushed
                )
            },
        );

    row()
        .key("pg-status-bar")
        .w_full()
        .h(26.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .fill(BG_BAR)
        .border(1.0, BORDER)
        .child(
            text(format!(
                "{} | {} | Req:{} UpBlk:{}",
                s.server.base_url(),
                stats_str,
                c.requests_seen.load(Ordering::Relaxed),
                c.uploads_blocked.load(Ordering::Relaxed),
            ))
            .font(TextStyle::new(11.0, 500.0))
            .color(FG_TEXT),
        )
        .child(
            text(s.host.status_text())
                .font(TextStyle::new(11.0, 400.0))
                .color(FG_MUTED),
        )
}
