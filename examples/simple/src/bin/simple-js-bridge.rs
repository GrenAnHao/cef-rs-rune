//! Simple Rust <-> JS bidirectional bridge starter using `CustomSchemeConfig`,
//! `PreloadScript`, `JsObjectRepository`, JSON `PostMessage`, zero-copy binary
//! shared-memory IPC (`postBinary` / `onBinaryMessage`), and `evaluate_script_async`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use cef_rs_rune::{
    AsyncOpFuture, BoundObject, CefHostConfig, CefHostState, CefRuneHost, JsBindingSettings,
    JsObjectRepository, JsValue, build_cef_app,
    core::custom_schemes::{CustomSchemeConfig, MemoryAsset, SchemeAssetSource},
    js_bridge::JsFrameScope,
};
use rune::{Color, Cursor, Cx, El, TextStyle, Tx, col, row, text};

const INDEX_HTML: &[u8] = br#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Simple JS Bridge</title>
  <style>
    body { font-family: Segoe UI, sans-serif; background: #0f172a; color: #e2e8f0; padding: 28px; }
    button { background: #6366f1; color: #fff; border: 0; border-radius: 6px; padding: 8px 14px; cursor: pointer; margin-right: 8px; }
    pre { background: #020617; border: 1px solid #1e293b; border-radius: 8px; padding: 12px; margin-top: 14px; }
  </style>
</head>
<body>
  <h1>Simple Rust &harr; JS Bridge</h1>
  <p>Served from custom scheme <code>app://simple/index.html</code>.</p>
  <button onclick="callGreeter()">Call greeter.hello() &amp; greeter.add()</button>
  <button onclick="sendMsg()">Send PostMessage to Rust</button>
  <button onclick="sendBinary()">Send Binary Shared-Memory Ping</button>
  <pre id="out">Waiting...</pre>
  <script>
    const preloadInfo = globalThis.__RUST_PRELOAD__
      ? `preload=${globalThis.__RUST_PRELOAD__.version}`
      : 'preload=missing';
    document.getElementById('out').textContent = `Booted (${preloadInfo})`;

    if (globalThis.rustCef && typeof globalThis.rustCef.onBinaryMessage === 'function') {
      globalThis.rustCef.onBinaryMessage(function(channel, buf) {
        const bytes = Array.from(new Uint8Array(buf))
          .map((b) => b.toString(16).padStart(2, '0'))
          .join(' ');
        document.getElementById('out').textContent =
          `${preloadInfo} | Binary pong [${channel}]: ${bytes}`;
      });
    }

    window.__fromRust = function(msg) {
      document.getElementById('out').textContent = 'From Rust eval: ' + msg;
      return 'js-ack:' + msg;
    };
    async function callGreeter() {
      await CefRsComponent.BindObjectAsync('greeter');
      const greeting = await greeter.hello('Rune');
      const sum = await greeter.add(19, 23);
      document.getElementById('out').textContent = JSON.stringify({ greeting, sum }, null, 2);
    }
    function sendMsg() {
      CefRsComponent.PostMessage({ event: 'clicked', at: Date.now() });
      document.getElementById('out').textContent = 'Sent PostMessage to Rust (see top bar)';
    }
    function sendBinary() {
      if (globalThis.rustCef && typeof globalThis.rustCef.postBinary === 'function') {
        const ping = new Uint8Array([0x01, 0x02, 0x03, 0x04, 0xCA, 0xFE]);
        globalThis.rustCef.postBinary('demo.ping', ping);
      }
    }
    // Exercise binary shared-memory round-trip immediately on load.
    sendBinary();
  </script>
</body>
</html>"#;

struct SimpleBridgeApp {
    host: CefRuneHost,
    last_message: Arc<Mutex<String>>,
    last_binary: String,
    pending_eval: Option<AsyncOpFuture<Option<String>>>,
    eval_result: String,
}

impl SimpleBridgeApp {
    fn new() -> Self {
        let last_message = Arc::new(Mutex::new("No postMessage received yet".to_owned()));
        let msg_log = Arc::clone(&last_message);

        let mut repo = JsObjectRepository::new(JsBindingSettings::default());
        repo.register(
            BoundObject::new("greeter")
                .with_method("hello", |_ctx, args| {
                    let name = args.first().and_then(JsValue::as_str).unwrap_or("world");
                    Ok(JsValue::String(format!("Hello, {name} from Rust!")))
                })
                .with_method("add", |_ctx, args| {
                    let a = args.first().and_then(JsValue::as_f64).unwrap_or(0.0);
                    let b = args.get(1).and_then(JsValue::as_f64).unwrap_or(0.0);
                    Ok(JsValue::Number(a + b))
                }),
        );
        repo.set_post_message_handler(move |ev, _| {
            let text = ev.raw_payload_json.to_json_string();
            *msg_log
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = text;
        });

        let mut assets = BTreeMap::new();
        assets.insert(
            "index.html".to_owned(),
            MemoryAsset::html(INDEX_HTML.to_vec()),
        );
        let mut scheme = CustomSchemeConfig::standard_app("app", Some("simple".into()));
        scheme.asset_source = Some(SchemeAssetSource::Memory(assets));

        let config = CefHostConfig::new("app://simple/index.html")
            .with_custom_scheme(scheme)
            .with_js_repository(repo)
            .with_preload_script(
                "sdk-preload.js",
                "globalThis.__RUST_PRELOAD__ = Object.freeze({ version: '2.0', ready: true });",
                true,
            );

        Self {
            host: CefRuneHost::new(config),
            last_message,
            last_binary: "none".to_owned(),
            pending_eval: None,
            eval_result: String::new(),
        }
    }

    fn call_js(&mut self, tx: &mut Tx) {
        if let Some(tab) = self.host.active_tab() {
            self.pending_eval = Some(tab.view.evaluate_script_async(
                "window.__fromRust('hello-from-rune-button')",
                JsFrameScope::MainFrame,
                Some(Duration::from_secs(4)),
            ));
            tx.wake_after(Duration::from_millis(16));
        }
    }
}

impl CefHostState for SimpleBridgeApp {
    fn cef_host(&self) -> &CefRuneHost {
        &self.host
    }

    fn cef_host_mut(&mut self) -> &mut CefRuneHost {
        &mut self.host
    }

    fn on_cef_poll(&mut self, _dt: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let incoming_bin: Vec<(u64, String, Vec<u8>)> = self
            .host
            .last_poll_events()
            .iter()
            .flat_map(|ev| {
                ev.summary
                    .binary_messages
                    .iter()
                    .map(move |b| (ev.tab_id, b.channel.clone(), b.payload.clone()))
            })
            .collect();
        for (tab_id, channel, mut payload) in incoming_bin {
            self.last_binary = format!("{channel} ({} B)", payload.len());
            payload.reverse();
            let _ = self
                .host
                .post_binary_message(Some(tab_id), "demo.pong", payload);
            changed = true;
        }
        if let Some(fut) = self.pending_eval.as_mut()
            && let Some(res) = fut.try_take()
        {
            self.pending_eval = None;
            self.eval_result = format!("{res:?}");
            changed = true;
        }
        if self.pending_eval.is_some() {
            tx.wake_after(Duration::from_millis(16));
        }
        changed
    }
}

fn view(s: &SimpleBridgeApp, _cx: &mut Cx<SimpleBridgeApp>) -> El {
    let last = s
        .last_message
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();

    let bar = row()
        .key("sb-bar")
        .w_full()
        .h(40.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .fill(Color {
            r: 0.11,
            g: 0.14,
            b: 0.21,
            a: 1.0,
        })
        .child(
            row()
                .key("sb-call-js")
                .px(10.0)
                .py(5.0)
                .radius(4.0)
                .fill(Color {
                    r: 0.38,
                    g: 0.40,
                    b: 0.94,
                    a: 1.0,
                })
                .cursor(Cursor::Pointer)
                .child(
                    text("Call JS from Rust")
                        .font(TextStyle::new(12.0, 500.0))
                        .color(Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        }),
                )
                .on_press(|st: &mut SimpleBridgeApp, tx: &mut Tx| st.call_js(tx)),
        )
        .child(
            text(format!(
                "Binary: {}  |  Last postMessage: {last}  |  Eval: {}",
                s.last_binary, s.eval_result
            ))
            .font(TextStyle::new(11.5, 400.0))
            .color(Color {
                r: 0.86,
                g: 0.89,
                b: 0.95,
                a: 1.0,
            }),
        );

    let shell = col()
        .key("sb-shell")
        .w_full()
        .h_full()
        .child(bar)
        .child(s.host.viewport_el::<SimpleBridgeApp>("sb-view"));
    s.host.wrap_root::<SimpleBridgeApp>(shell)
}

fn main() {
    build_cef_app(
        "Simple Rust <-> JS Bridge",
        (1100.0, 740.0),
        SimpleBridgeApp::new,
        view,
    )
    .run();
}
