//! Embedded offline interactive HTML fixture for `rune-cef-demo`.

const FIXTURE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Rune + CEF Demo</title>
<style>
  :root { color-scheme: dark; }
  body {
    margin: 0;
    font-family: system-ui, -apple-system, Segoe UI, sans-serif;
    background: linear-gradient(135deg, #0f172a 0%, #1e293b 55%, #0f172a 100%);
    color: #e2e8f0;
    padding: 24px;
    min-height: 140vh;
  }
  .card {
    background: rgba(30, 41, 59, 0.85);
    border: 1px solid rgba(148, 163, 184, 0.25);
    border-radius: 12px;
    padding: 18px 20px;
    margin-bottom: 16px;
    max-width: 760px;
  }
  h1 { margin: 0 0 8px 0; font-size: 22px; color: #f8fafc; }
  p { margin: 6px 0; color: #cbd5e1; line-height: 1.5; }
  input, button, select {
    font: inherit;
    padding: 8px 12px;
    border-radius: 8px;
    border: 1px solid #475569;
    background: #0f172a;
    color: #f8fafc;
    margin-right: 8px;
  }
  button { background: #2563eb; border-color: #3b82f6; cursor: pointer; }
  button:hover { background: #1d4ed8; }
  .scroll-box {
    height: 120px;
    overflow-y: auto;
    border: 1px dashed #475569;
    padding: 10px;
    border-radius: 8px;
    background: rgba(15, 23, 42, 0.6);
  }
</style>
</head>
<body>
  <div class="card">
    <h1>Rune + CEF Zero-Copy Offscreen Host</h1>
    <p>Interactive offline verification page: typing/IME, scroll wheel, HTML &lt;select&gt; popup, context menu, JS eval, and zoom.</p>
  </div>
  <div class="card">
    <label for="ime-box">Text &amp; IME Input:</label>
    <input id="ime-box" type="text" placeholder="Type text or CJK IME here..." value="Hello Rune + CEF" />
    <select aria-label="Mode">
      <option>D3D12 Zero-Copy</option>
      <option>Software BGRA</option>
      <option>Native Child HWND</option>
    </select>
    <button id="ping-btn" onclick="onPing()">JS Ping</button>
    <p id="ping-status">Clicks: 0</p>
  </div>
  <div class="card">
    <p>Right-click anywhere on this page to test the Rune/Win32/CEF context menu, or scroll below:</p>
    <div class="scroll-box" id="scroll-box">
      <p>Scrollable line 1</p><p>Scrollable line 2</p><p>Scrollable line 3</p>
      <p>Scrollable line 4</p><p>Scrollable line 5</p><p>Scrollable line 6</p>
      <p>Scrollable line 7</p><p>Scrollable line 8</p><p>Scrollable line 9</p>
    </div>
  </div>
  <script>
    let clicks = 0;
    function onPing() {
      clicks += 1;
      document.getElementById('ping-status').textContent = 'Clicks: ' + clicks;
    }
    window.__runeDemoReady = true;
  </script>
</body>
</html>
"#;

#[must_use]
pub fn default_fixture_data_url() -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for &b in FIXTURE_HTML.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                let hi = b >> 4;
                let lo = b & 0x0F;
                out.push(char::from(if hi < 10 { b'0' + hi } else { b'A' + hi - 10 }));
                out.push(char::from(if lo < 10 { b'0' + lo } else { b'A' + lo - 10 }));
            }
        }
    }
    out
}
