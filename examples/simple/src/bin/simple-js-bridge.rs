//! Simple Rust <-> JS bidirectional bridge starter using `CustomSchemeConfig`,
//! `JsObjectRepository`, `PostMessage`, and `evaluate_script_async`.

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
  <pre id="out">Waiting...</pre>
  <script>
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
  </script>
</body>
</html>"#;

struct SimpleBridgeApp {
    host: CefRuneHost,
    last_message: Arc<Mutex<String>>,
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
            .with_js_repository(repo);

        Self {
            host: CefRuneHost::new(config),
            last_message,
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
        if let Some(fut) = self.pending_eval.as_mut()
            && let Some(res) = fut.try_take()
        {
            self.pending_eval = None;
            self.eval_result = format!("{res:?}");
            return true;
        }
        if self.pending_eval.is_some() {
            tx.wake_after(Duration::from_millis(16));
        }
        false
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
                "Last postMessage: {last}  |  Eval: {}",
                s.eval_result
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
