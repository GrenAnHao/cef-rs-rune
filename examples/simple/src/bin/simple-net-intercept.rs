//! Simple network & upload interception starter built over `CefRuneHost`.
//!
//! Demonstrates a compact `ResourceInterceptor` that:
//! 1. Serves an in-memory page at `https://demo.local/index.html`
//! 2. Injects `X-Simple-Demo: 1` on outbound requests
//! 3. Serves a synthetic mock JSON endpoint at `https://demo.local/api/hello`
//! 4. Inspects POST payloads to `https://demo.local/api/upload` and blocks `"secret"` with HTTP 403

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use cef_rs_rune::{
    CefHostConfig, CefHostState, CefRuneHost, build_cef_app,
    core::custom_schemes::{InterceptAction, InterceptRequest, ResourceInterceptor},
};
use rune::{Color, Cx, El, TextStyle, col, row, text};

const INDEX_HTML: &[u8] = br#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Simple Net Intercept</title>
  <style>
    * { box-sizing: border-box; }
    body { font-family: Segoe UI, sans-serif; background: #0f172a; color: #e2e8f0; padding: 24px; margin: 0; }
    h1 { margin: 0 0 8px 0; font-size: 20px; }
    .flow {
      display: flex; align-items: center; gap: 8px; flex-wrap: wrap;
      background: #0b1222; border: 1px solid #1e293b; border-radius: 8px;
      padding: 10px 12px; margin-bottom: 14px; font-size: 12.5px;
    }
    .step { background: rgba(14,165,233,0.16); border: 1px solid rgba(14,165,233,0.4); color: #7dd3fc; padding: 3px 9px; border-radius: 6px; font-weight: 600; }
    .actions { display: flex; gap: 10px; flex-wrap: wrap; margin-bottom: 14px; }
    button { border: 0; border-radius: 6px; padding: 8px 14px; font-size: 13px; font-weight: 600; color: #fff; cursor: pointer; }
    .btn-mock { background: #7c3aed; }
    .btn-safe { background: #16a34a; }
    .btn-block { background: #dc2626; }
    #log { background: #020617; border: 1px solid #1e293b; border-radius: 8px; padding: 10px; min-height: 220px; display: flex; flex-direction: column; gap: 7px; }
    .row { background: #0f172a; border: 1px solid #1e293b; border-left: 3px solid #38bdf8; border-radius: 6px; padding: 8px 10px; font-family: Consolas, monospace; font-size: 12px; }
    .row.mock { border-left-color: #a855f7; }
    .row.ok { border-left-color: #22c55e; }
    .row.err { border-left-color: #ef4444; }
    .badge { display: inline-block; padding: 1px 7px; border-radius: 999px; font-size: 11px; font-weight: 700; margin-right: 8px; }
    .mock .badge { background: rgba(168,85,247,0.22); color: #d8b4fe; }
    .ok .badge { background: rgba(34,197,94,0.22); color: #86efac; }
    .err .badge { background: rgba(239,68,68,0.22); color: #fca5a5; }
  </style>
</head>
<body>
  <h1>Simple Network &amp; Upload Interception</h1>
  <div class="flow">
    <span class="step">Browser fetch()</span>
    <span>&rarr;</span>
    <span class="step">Rust ResourceInterceptor</span>
    <span>&rarr;</span>
    <span class="step">Mock 200 / Allow 200 / Block Secret 403</span>
  </div>
  <div class="actions">
    <button class="btn-mock" onclick="fetchMock()">Mock GET /api/hello</button>
    <button class="btn-safe" onclick="postUpload('hello')">Safe POST /api/upload</button>
    <button class="btn-block" onclick="postUpload('secret token')">Secret POST /api/upload -&gt; 403</button>
  </div>
  <div id="log"><div class="row">Ready. Click any button above to watch live Rust verdicts.</div></div>
  <script>
    function appendRow(cls, badge, detail) {
      const log = document.getElementById('log');
      if (log.children.length === 1 && !log.children[0].querySelector('.badge')) log.innerHTML = '';
      const row = document.createElement('div');
      row.className = 'row ' + cls;
      row.innerHTML = '<span class="badge">' + badge + '</span>' + detail;
      log.prepend(row);
    }
    async function fetchMock() {
      const r = await fetch('/api/hello');
      appendRow('mock', '200 MOCKED', 'GET /api/hello &rarr; ' + await r.text());
    }
    async function postUpload(payload) {
      const r = await fetch('/api/upload', { method: 'POST', body: payload });
      const body = await r.text();
      const cls = r.status === 200 ? 'ok' : 'err';
      const badge = r.status === 200 ? '200 ALLOWED' : '403 BLOCKED';
      appendRow(cls, badge, 'POST /api/upload (' + JSON.stringify(payload) + ') &rarr; ' + body);
    }
  </script>
</body>
</html>"#;

struct SimpleInterceptor {
    total_requests: Arc<AtomicU64>,
    mocked_requests: Arc<AtomicU64>,
    allowed_uploads: Arc<AtomicU64>,
    blocked_uploads: Arc<AtomicU64>,
}

impl ResourceInterceptor for SimpleInterceptor {
    fn intercept(&self, req: &InterceptRequest) -> InterceptAction {
        self.total_requests.fetch_add(1, Ordering::Relaxed);
        if req.url == "https://demo.local/index.html" {
            return InterceptAction::Respond {
                status_code: 200,
                mime_type: "text/html".into(),
                headers: Vec::new(),
                body: INDEX_HTML.to_vec(),
            };
        }
        if req.url == "https://demo.local/api/hello" {
            self.mocked_requests.fetch_add(1, Ordering::Relaxed);
            return InterceptAction::Respond {
                status_code: 200,
                mime_type: "application/json".into(),
                headers: Vec::new(),
                body: br#"{"ok":true,"from":"SimpleInterceptor"}"#.to_vec(),
            };
        }
        if req.method == "POST" && req.url == "https://demo.local/api/upload" {
            let body = req.post_body.as_deref().unwrap_or(&[]);
            if String::from_utf8_lossy(body).contains("secret") {
                self.blocked_uploads.fetch_add(1, Ordering::Relaxed);
                return InterceptAction::Respond {
                    status_code: 403,
                    mime_type: "application/json".into(),
                    headers: Vec::new(),
                    body: br#"{"ok":false,"blocked":"contains secret"}"#.to_vec(),
                };
            }
            self.allowed_uploads.fetch_add(1, Ordering::Relaxed);
            return InterceptAction::Respond {
                status_code: 200,
                mime_type: "application/json".into(),
                headers: Vec::new(),
                body: format!("{{\"ok\":true,\"acceptedBytes\":{}}}", body.len()).into_bytes(),
            };
        }
        InterceptAction::AddHeaders(vec![("X-Simple-Demo".into(), "1".into())])
    }
}

struct SimpleNetApp {
    host: CefRuneHost,
    total_requests: Arc<AtomicU64>,
    mocked_requests: Arc<AtomicU64>,
    allowed_uploads: Arc<AtomicU64>,
    blocked_uploads: Arc<AtomicU64>,
}

impl SimpleNetApp {
    fn new() -> Self {
        let total_requests = Arc::new(AtomicU64::new(0));
        let mocked_requests = Arc::new(AtomicU64::new(0));
        let allowed_uploads = Arc::new(AtomicU64::new(0));
        let blocked_uploads = Arc::new(AtomicU64::new(0));
        let interceptor = Arc::new(SimpleInterceptor {
            total_requests: Arc::clone(&total_requests),
            mocked_requests: Arc::clone(&mocked_requests),
            allowed_uploads: Arc::clone(&allowed_uploads),
            blocked_uploads: Arc::clone(&blocked_uploads),
        });
        let config = CefHostConfig::new("https://demo.local/index.html")
            .with_resource_interceptor(interceptor);
        Self {
            host: CefRuneHost::new(config),
            total_requests,
            mocked_requests,
            allowed_uploads,
            blocked_uploads,
        }
    }
}

impl CefHostState for SimpleNetApp {
    fn cef_host(&self) -> &CefRuneHost {
        &self.host
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        &mut self.host
    }
}

fn view(s: &SimpleNetApp, _cx: &mut Cx<SimpleNetApp>) -> El {
    let status = row()
        .key("sn-bar")
        .w_full()
        .h(32.0)
        .px(10.0)
        .center_y()
        .fill(Color {
            r: 0.11,
            g: 0.14,
            b: 0.21,
            a: 1.0,
        })
        .child(
            text(format!(
                "Intercepted: {}  |  Mocked: {}  |  Uploads Allowed: {}  |  Uploads Blocked: {}",
                s.total_requests.load(Ordering::Relaxed),
                s.mocked_requests.load(Ordering::Relaxed),
                s.allowed_uploads.load(Ordering::Relaxed),
                s.blocked_uploads.load(Ordering::Relaxed),
            ))
            .font(TextStyle::new(12.0, 500.0))
            .color(Color {
                r: 0.90,
                g: 0.93,
                b: 0.98,
                a: 1.0,
            }),
        );

    let shell = col()
        .key("sn-shell")
        .w_full()
        .h_full()
        .child(s.host.viewport_el::<SimpleNetApp>("sn-view"))
        .child(status);
    s.host.wrap_root::<SimpleNetApp>(shell)
}

fn main() {
    build_cef_app(
        "Simple Network & Upload Interception",
        (1100.0, 740.0),
        SimpleNetApp::new,
        view,
    )
    .run();
}
