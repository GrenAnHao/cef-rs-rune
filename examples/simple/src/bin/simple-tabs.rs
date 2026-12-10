//! Simple multi-tab browser with custom Rune chrome built over `CefRuneHost`.

use cef_rs_rune::{CefHostConfig, CefHostState, CefRuneHost, build_cef_app};
use rune::{Color, Cursor, Cx, El, TextEdit, TextStyle, Tx, col, row, text, text_input};

const HOME_DATA_URL: &str = "data:text/html;charset=utf-8,\
<!doctype html><html><body style='font-family:Segoe UI,sans-serif;padding:32px;background:%23f8fafc;color:%230f172a'>\
<h1>Simple Multi-Tab Browser</h1>\
<p>Open new tabs with <b>+</b>, switch tabs, or navigate to any <code>https://</code> URL.</p>\
</body></html>";

struct SimpleTabsApp {
    host: CefRuneHost,
    url_edit: TextEdit,
    last_synced_url: String,
}

impl SimpleTabsApp {
    fn new() -> Self {
        Self {
            host: CefRuneHost::new(CefHostConfig::new(HOME_DATA_URL)),
            url_edit: TextEdit::new("about:home"),
            last_synced_url: String::new(),
        }
    }

    fn navigate_bar(&mut self) {
        let raw = self.url_edit.text.trim().to_owned();
        if raw.is_empty() {
            return;
        }
        let url = if raw.contains("://") || raw.starts_with("data:") {
            raw
        } else {
            format!("https://{raw}")
        };
        if let Some(tab) = self.host.active_tab() {
            let _ = tab.view.navigate(url);
        }
    }
}

impl CefHostState for SimpleTabsApp {
    fn cef_host(&self) -> &CefRuneHost {
        &self.host
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        &mut self.host
    }

    fn on_cef_poll(&mut self, _dt: f64, _tx: &mut Tx) -> bool {
        if let Some(tab) = self.host.active_tab() {
            let addr = tab.view.ux().address;
            if !addr.is_empty() && addr != self.last_synced_url {
                self.last_synced_url = addr.clone();
                if !addr.starts_with("data:") {
                    self.url_edit = TextEdit::new(&addr);
                }
                return true;
            }
        }
        false
    }
}

fn bar_btn(
    key: impl Into<String>,
    label: impl Into<String>,
    enabled: bool,
    on_press: impl Fn(&mut SimpleTabsApp, &mut Tx) + 'static,
) -> El {
    let mut e = row()
        .key(key)
        .px(10.0)
        .py(4.0)
        .radius(4.0)
        .fill(Color {
            r: 0.94,
            g: 0.95,
            b: 0.97,
            a: 1.0,
        })
        .border(
            1.0,
            Color {
                r: 0.80,
                g: 0.83,
                b: 0.88,
                a: 1.0,
            },
        )
        .center()
        .child(
            text(label)
                .font(TextStyle::new(12.0, 500.0))
                .color(if enabled {
                    Color {
                        r: 0.10,
                        g: 0.12,
                        b: 0.16,
                        a: 1.0,
                    }
                } else {
                    Color {
                        r: 0.55,
                        g: 0.58,
                        b: 0.64,
                        a: 1.0,
                    }
                }),
        );
    if enabled {
        e = e.cursor(Cursor::Pointer).on_press(on_press);
    }
    e
}

fn view(s: &SimpleTabsApp, _cx: &mut Cx<SimpleTabsApp>) -> El {
    let ux = s.host.active_ux();
    let active_id = s.host.active_tab_id();
    let tab_count = s.host.tabs().len();

    let mut tabs = row()
        .key("st-tabs")
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(Color {
            r: 0.89,
            g: 0.91,
            b: 0.95,
            a: 1.0,
        });

    for tab in s.host.tabs() {
        let tid = tab.id;
        let is_active = Some(tid) == active_id;
        let title = {
            let t = tab.view.ux().title;
            if t.is_empty() {
                format!("Tab {tid}")
            } else {
                t.chars().take(20).collect()
            }
        };
        let mut chip = row()
            .key(format!("st-tab-{tid}"))
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .radius(5.0)
            .fill(if is_active {
                Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                }
            } else {
                Color {
                    r: 0.83,
                    g: 0.86,
                    b: 0.91,
                    a: 1.0,
                }
            })
            .center_y()
            .cursor(Cursor::Pointer)
            .child(text(title).font(TextStyle::new(11.5, 500.0)).color(Color {
                r: 0.12,
                g: 0.14,
                b: 0.18,
                a: 1.0,
            }))
            .on_press(move |st: &mut SimpleTabsApp| {
                st.host.switch_tab(tid);
            });
        if tab_count > 1 {
            chip = chip.child(
                text("x")
                    .font(TextStyle::new(11.5, 500.0))
                    .color(Color {
                        r: 0.45,
                        g: 0.48,
                        b: 0.54,
                        a: 1.0,
                    })
                    .on_press(move |st: &mut SimpleTabsApp| {
                        st.host.close_tab(tid);
                    }),
            );
        }
        tabs = tabs.child(chip);
    }
    tabs = tabs.child(bar_btn("st-new", "+", s.host.is_ready(), |st, _| {
        let _ = st.host.open_tab(HOME_DATA_URL);
    }));

    let nav = row()
        .key("st-nav")
        .w_full()
        .h(38.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(Color {
            r: 0.97,
            g: 0.98,
            b: 0.99,
            a: 1.0,
        })
        .child(bar_btn("st-back", "<", ux.can_go_back, |st, _| {
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.go_back();
            }
        }))
        .child(bar_btn("st-fwd", ">", ux.can_go_forward, |st, _| {
            if let Some(t) = st.host.active_tab() {
                let _ = t.view.go_forward();
            }
        }))
        .child(bar_btn(
            "st-reload",
            "Reload",
            s.host.is_ready(),
            |st, _| {
                if let Some(t) = st.host.active_tab() {
                    let _ = t.view.reload();
                }
            },
        ))
        .child(
            text_input(&s.url_edit, TextStyle::new(12.0, 400.0))
                .key("st-url")
                .label("URL")
                .single_line()
                .grow(1.0)
                .px(8.0)
                .py(4.0)
                .radius(4.0)
                .fill(Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                })
                .border(
                    1.0,
                    Color {
                        r: 0.80,
                        g: 0.83,
                        b: 0.88,
                        a: 1.0,
                    },
                )
                .color(Color {
                    r: 0.12,
                    g: 0.14,
                    b: 0.18,
                    a: 1.0,
                })
                .on_edit(|st: &mut SimpleTabsApp| &mut st.url_edit)
                .on_submit(|st: &mut SimpleTabsApp, _| {
                    st.navigate_bar();
                }),
        )
        .child(bar_btn("st-go", "Go", s.host.is_ready(), |st, _| {
            st.navigate_bar();
        }));

    let shell = col()
        .key("st-shell")
        .w_full()
        .h_full()
        .child(tabs)
        .child(nav)
        .child(s.host.viewport_el::<SimpleTabsApp>("st-view"));

    s.host.wrap_root::<SimpleTabsApp>(shell)
}

fn main() {
    build_cef_app(
        "Simple Multi-Tab Browser",
        (1240.0, 800.0),
        SimpleTabsApp::new,
        view,
    )
    .run();
}
