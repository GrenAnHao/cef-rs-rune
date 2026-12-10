//! Minimal zero-boilerplate CEF + Rune browser example.
//!
//! Uses `run_browser_app` directly with no manual event, IME, DPI, OLE drag,
//! context-menu, or shutdown boilerplate.

use std::{
    process::ExitCode,
    sync::atomic::{AtomicI32, Ordering},
    time::{Duration, Instant},
};

use cef_rs_rune::{
    CefHostConfig, CefHostState, CefHostView, CefRuneHost, build_cef_app, run_browser_app,
};
use rune::{Cx, El, Tx};

static SMOKE_EXIT: AtomicI32 = AtomicI32::new(0);

const WELCOME_DATA_URL: &str = "data:text/html;charset=utf-8,\
<!doctype html><html><body style='font-family:Segoe UI,sans-serif;background:%230f172a;color:%23e2e8f0;padding:36px'>\
<h1>Minimal CEF + Rune Browser</h1>\
<p>Launched via <code>cef_rs_rune::run_browser_app</code> with zero manual event wiring.</p>\
</body></html>";

struct SmokeWrapper {
    host: CefRuneHost,
    smoke_ms: u64,
    started: Instant,
    done: bool,
}

impl CefHostState for SmokeWrapper {
    fn cef_host(&self) -> &CefRuneHost {
        &self.host
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        &mut self.host
    }

    fn on_cef_poll(&mut self, _dt: f64, tx: &mut Tx) -> bool {
        if self.done {
            return false;
        }
        tx.wake_after(Duration::from_millis(32));
        if let Some(tab) = self.host.active_tab() {
            let painted = match &tab.view {
                CefHostView::Osr(_) => tab
                    .view
                    .surface_stats()
                    .is_some_and(|st| st.gpu_frames_pushed + st.software_frames_pushed >= 1),
                CefHostView::Native(_) => true,
            };
            if painted && !tab.view.ux().is_loading && !tab.view.ux().address.is_empty() {
                println!("SIMPLE_SMOKE_OK url_len={}", tab.view.ux().address.len());
                SMOKE_EXIT.store(0, Ordering::Release);
                self.done = true;
                self.host.begin_shutdown(tx);
                return true;
            }
        }
        if self.started.elapsed() >= Duration::from_millis(self.smoke_ms) {
            eprintln!("SIMPLE_SMOKE_FAIL=timeout");
            SMOKE_EXIT.store(1, Ordering::Release);
            self.done = true;
            self.host.begin_shutdown(tx);
            return true;
        }
        false
    }
}

fn smoke_view(s: &SmokeWrapper, _cx: &mut Cx<SmokeWrapper>) -> El {
    s.host
        .wrap_root::<SmokeWrapper>(s.host.viewport_el::<SmokeWrapper>("browser"))
}

fn main() -> ExitCode {
    let mut url = WELCOME_DATA_URL.to_owned();
    let mut smoke_ms: Option<u64> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => {
                if let Some(val) = args.next() {
                    url = val;
                }
            }
            "--smoke-ms" => {
                if let Some(val) = args.next()
                    && let Ok(ms) = val.parse::<u64>()
                {
                    smoke_ms = Some(ms.clamp(200, 60_000));
                }
            }
            _ => {}
        }
    }

    let config = CefHostConfig::new(url);
    if let Some(ms) = smoke_ms {
        SMOKE_EXIT.store(0, Ordering::Release);
        build_cef_app(
            "Minimal CEF + Rune Browser",
            (1200.0, 780.0),
            move || SmokeWrapper {
                host: CefRuneHost::new(config),
                smoke_ms: ms,
                started: Instant::now(),
                done: false,
            },
            smoke_view,
        )
        .run();
        return ExitCode::from(SMOKE_EXIT.load(Ordering::Acquire).clamp(0, 255) as u8);
    }

    run_browser_app("Minimal CEF + Rune Browser", (1200.0, 780.0), config);
    ExitCode::SUCCESS
}
