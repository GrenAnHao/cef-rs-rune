//! Interactive HTML/JS test dashboard served at `http://127.0.0.1:<port>/`.

#[must_use]
pub fn render_dashboard_html(base_url: &str) -> String {
    DASHBOARD_TEMPLATE.replace("__BASE_URL__", base_url)
}

const DASHBOARD_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>cef-rs-rune Event-Binding Playground</title>
  <style>
    :root {
      color-scheme: dark;
      --bg: #0b1120;
      --card: #111827;
      --border: #1e293b;
      --accent: #6366f1;
      --accent-soft: rgba(99, 102, 241, 0.16);
      --text: #e2e8f0;
      --muted: #94a3b8;
      --ok: #22c55e;
      --warn: #f59e0b;
      --err: #ef4444;
      --cyan: #06b6d4;
      --purple: #a855f7;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      padding: 18px;
      font-family: "Segoe UI", system-ui, sans-serif;
      background: var(--bg);
      color: var(--text);
      line-height: 1.4;
    }
    header {
      display: flex;
      justify-content: space-between;
      align-items: center;
      margin-bottom: 14px;
      padding-bottom: 10px;
      border-bottom: 1px solid var(--border);
    }
    h1 { margin: 0; font-size: 19px; font-weight: 600; }
    .sub { color: var(--muted); font-size: 12.5px; margin-top: 2px; }
    .badge {
      background: var(--accent-soft);
      color: #a5b4fc;
      border: 1px solid rgba(99, 102, 241, 0.35);
      padding: 4px 10px;
      border-radius: 999px;
      font-size: 11.5px;
      font-family: ui-monospace, Consolas, monospace;
    }
    .grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(360px, 1fr));
      gap: 14px;
    }
    .card {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 14px;
      display: flex;
      flex-direction: column;
      gap: 9px;
    }
    .card-head {
      display: flex;
      justify-content: space-between;
      align-items: center;
      gap: 8px;
    }
    .card h2 {
      margin: 0;
      font-size: 14.5px;
      font-weight: 600;
      color: #f8fafc;
    }
    .card p {
      margin: 0;
      font-size: 12px;
      color: var(--muted);
    }
    .layers {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 6px;
      padding: 7px 9px;
      background: #0a101d;
      border: 1px solid #1e293b;
      border-radius: 7px;
      font-size: 11px;
    }
    .layer-tag {
      background: rgba(6, 182, 212, 0.14);
      border: 1px solid rgba(6, 182, 212, 0.35);
      color: #67e8f9;
      padding: 2px 7px;
      border-radius: 5px;
      font-weight: 600;
    }
    .layer-arrow { color: #64748b; font-weight: 700; }
    .actions {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
      align-items: center;
    }
    button, .link-btn, .picker-btn {
      background: #1e293b;
      color: var(--text);
      border: 1px solid #334155;
      border-radius: 6px;
      padding: 6px 10px;
      font-size: 12px;
      cursor: pointer;
      text-decoration: none;
      display: inline-flex;
      align-items: center;
      gap: 5px;
      font-weight: 500;
    }
    button:hover, .link-btn:hover, .picker-btn:hover { background: #293548; border-color: #475569; }
    button.primary, .picker-btn.primary {
      background: var(--accent);
      border-color: var(--accent);
      color: #fff;
    }
    button.primary:hover, .picker-btn.primary:hover { background: #4f46e5; }
    button.run-all {
      background: #0e7490;
      border-color: #06b6d4;
      color: #fff;
      font-size: 11.5px;
      padding: 4px 9px;
    }
    button.run-all:hover { background: #0891b2; }
    .picker-row {
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
      background: #0a101d;
      border: 1px dashed #334155;
      border-radius: 7px;
      padding: 7px 9px;
    }
    .sr-file-input {
      position: absolute;
      width: 1px;
      height: 1px;
      opacity: 0;
      pointer-events: none;
    }
    .chip-list {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
      font-size: 11.5px;
      color: var(--muted);
    }
    .file-chip {
      background: rgba(34, 197, 94, 0.14);
      border: 1px solid rgba(34, 197, 94, 0.4);
      color: #86efac;
      padding: 2px 8px;
      border-radius: 999px;
      font-family: ui-monospace, Consolas, monospace;
      font-size: 11px;
    }
    .feed {
      display: flex;
      flex-direction: column;
      gap: 6px;
      background: #060a14;
      border: 1px solid var(--border);
      border-radius: 7px;
      padding: 8px;
      min-height: 112px;
      max-height: 185px;
      overflow-y: auto;
    }
    .feed-empty {
      color: #64748b;
      font-size: 11.5px;
      font-family: ui-monospace, Consolas, monospace;
      padding: 4px;
    }
    .verdict-row {
      display: flex;
      flex-direction: column;
      gap: 4px;
      padding: 7px 9px;
      border-radius: 6px;
      background: #0d1526;
      border: 1px solid #1e293b;
      border-left: 3px solid var(--accent);
      font-size: 11.5px;
    }
    .verdict-row.ok { border-left-color: var(--ok); }
    .verdict-row.cyan { border-left-color: var(--cyan); }
    .verdict-row.purple { border-left-color: var(--purple); }
    .verdict-row.warn { border-left-color: var(--warn); }
    .verdict-row.err { border-left-color: var(--err); }
    .verdict-top {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }
    .verdict-route {
      font-family: ui-monospace, Consolas, monospace;
      color: #f8fafc;
      font-weight: 600;
      font-size: 11.5px;
    }
    .pill {
      padding: 1px 7px;
      border-radius: 999px;
      font-size: 10.5px;
      font-weight: 700;
      letter-spacing: 0.2px;
      white-space: nowrap;
    }
    .pill.ok { background: rgba(34, 197, 94, 0.2); color: #86efac; border: 1px solid rgba(34, 197, 94, 0.45); }
    .pill.cyan { background: rgba(6, 182, 212, 0.2); color: #67e8f9; border: 1px solid rgba(6, 182, 212, 0.45); }
    .pill.purple { background: rgba(168, 85, 247, 0.22); color: #d8b4fe; border: 1px solid rgba(168, 85, 247, 0.45); }
    .pill.warn { background: rgba(245, 158, 11, 0.2); color: #fcd34d; border: 1px solid rgba(245, 158, 11, 0.45); }
    .pill.err { background: rgba(239, 68, 68, 0.22); color: #fca5a5; border: 1px solid rgba(239, 68, 68, 0.45); }
    .verdict-detail {
      color: #cbd5e1;
      font-family: ui-monospace, Consolas, monospace;
      font-size: 11px;
      word-break: break-word;
    }
    .strike {
      color: #fca5a5;
      text-decoration: line-through;
      margin-right: 6px;
    }
    .redacted {
      color: #86efac;
      background: rgba(34, 197, 94, 0.14);
      padding: 0 4px;
      border-radius: 3px;
    }
    pre {
      margin: 0;
      padding: 10px;
      background: #060a14;
      border: 1px solid var(--border);
      border-radius: 6px;
      font-size: 11.5px;
      font-family: ui-monospace, Consolas, monospace;
      color: #cbd5e1;
      white-space: pre-wrap;
      word-break: break-word;
      max-height: 150px;
      overflow-y: auto;
    }
  </style>
</head>
<body>
  <header>
    <div>
      <h1>cef-rs-rune Event-Binding Playground</h1>
      <div class="sub">Interactive testbed for network interception, 2-layer upload guards, host policies, and Rust &harr; JS RPC</div>
    </div>
    <span class="badge">__BASE_URL__</span>
  </header>

  <div class="grid">
    <section class="card">
      <div class="card-head">
        <h2>1. Network Request Interception</h2>
        <button id="btn-net-all" class="run-all" onclick="runNetworkPipelineDemo()">Run All 4 Network Hooks</button>
      </div>
      <div class="layers">
        <span class="layer-tag">AddHeaders</span>
        <span class="layer-arrow">&bull;</span>
        <span class="layer-tag">Cancel</span>
        <span class="layer-arrow">&bull;</span>
        <span class="layer-tag">Respond (Mock)</span>
        <span class="layer-arrow">&bull;</span>
        <span class="layer-tag">ResponseBodyFilter</span>
      </div>
      <div class="actions">
        <button id="btn-echo" class="primary" onclick="testEchoHeaders()">Echo Headers (/echo-headers)</button>
        <button id="btn-blocked" onclick="testBlockedUrl()">Blocked URL (/blocked)</button>
        <button id="btn-mock" onclick="testMockApi()">Mock API (/api/mock)</button>
        <button id="btn-filter" onclick="testResponseFilter()">Response Filter (/filter-demo)</button>
      </div>
      <div id="net-feed" class="feed">
        <div class="feed-empty">Ready. Click any network test or &ldquo;Run All 4 Network Hooks&rdquo;.</div>
      </div>
    </section>

    <section class="card">
      <div class="card-head">
        <h2>2. Upload &amp; File Selection Interception</h2>
        <button id="btn-upload-all" class="run-all" onclick="runUploadPipelineDemo()">Run Upload Guard Demo</button>
      </div>
      <div class="layers">
        <span class="layer-tag">L1 FileDialogService (.txt/.json/.md/.png, &le;2MB)</span>
        <span class="layer-arrow">&rarr;</span>
        <span class="layer-tag">L2 ResourceInterceptor (POST &le;32KB, no SECRET)</span>
      </div>
      <div class="picker-row">
        <input id="file-picker" class="sr-file-input" type="file" multiple onchange="onPickedFilesChanged()" />
        <label id="btn-pick-file" for="file-picker" class="picker-btn primary">Pick File (FileDialogService Guard)</label>
        <div id="picked-files" class="chip-list">No file staged yet.</div>
      </div>
      <div class="actions">
        <button id="btn-upload-file" onclick="uploadPickedFile()">Re-upload Picked</button>
        <button id="btn-upload-safe" onclick="uploadJson('safe')">Safe POST (/upload)</button>
        <button id="btn-upload-secret" onclick="uploadJson('secret')">Sensitive POST (CONFIDENTIAL)</button>
        <button id="btn-upload-large" onclick="uploadLarge()">Oversized POST (40 KB)</button>
      </div>
      <div id="upload-feed" class="feed">
        <div class="feed-empty">Ready. Pick a file or click &ldquo;Run Upload Guard Demo&rdquo;.</div>
      </div>
    </section>

    <section class="card">
      <h2>3. Host Policy &amp; Capability Hooks</h2>
      <p>Tests <code>NavigationFilter</code>, <code>PopupFilter</code>, <code>CookieAccessPolicy</code>, <code>DownloadService</code>, <code>AuthService</code>, <code>JsDialogService</code>, and <code>PermissionService</code>.</p>
      <div class="actions">
        <a class="link-btn" href="/forbidden-nav">Nav: /forbidden-nav</a>
        <a class="link-btn" href="/ok-nav">Nav: /ok-nav</a>
        <button onclick="window.open('/popup-target', '_blank')">Open Popup</button>
        <button onclick="testCookies()">Test Cookies</button>
        <a class="link-btn" href="/download/report.txt">Download Report</a>
        <button onclick="testAuth()">HTTP Basic Auth (/auth)</button>
        <button onclick="testJsDialogs()">JS Alert / Prompt</button>
        <button onclick="testMicPerm()">Mic Permission</button>
      </div>
      <pre id="policy-out">Ready. Trigger any policy hook above.</pre>
    </section>

    <section class="card">
      <h2>4. Rust &harr; JS Bidirectional Bridge</h2>
      <p>Uses <code>CefRsComponent.BindObjectAsync('playgroundBridge')</code> and <code>CefRsComponent.PostMessage</code>.</p>
      <div class="actions">
        <button class="primary" onclick="testJsbPing()">Call playgroundBridge.ping()</button>
        <button onclick="testJsbPolicy()">Call playgroundBridge.getPolicy()</button>
        <button onclick="testJsbCallback()">Test Rust &rarr; JS Callback</button>
        <button onclick="testPostMessage()">Send PostMessage</button>
      </div>
      <pre id="jsb-out">Ready.</pre>
    </section>
  </div>

  <script>
    function show(id, data) {
      var el = document.getElementById(id);
      if (el) el.textContent = typeof data === 'string' ? data : JSON.stringify(data, null, 2);
    }

    function escapeHtml(s) {
      return String(s)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');
    }

    function pushVerdict(feedId, cls, route, pillText, detailHtml) {
      var feed = document.getElementById(feedId);
      if (!feed) return;
      var empty = feed.querySelector('.feed-empty');
      if (empty) feed.innerHTML = '';
      var row = document.createElement('div');
      row.className = 'verdict-row ' + cls;
      row.innerHTML =
        '<div class="verdict-top">' +
          '<span class="verdict-route">' + escapeHtml(route) + '</span>' +
          '<span class="pill ' + cls + '">' + escapeHtml(pillText) + '</span>' +
        '</div>' +
        '<div class="verdict-detail">' + detailHtml + '</div>';
      feed.prepend(row);
      while (feed.children.length > 6) {
        feed.removeChild(feed.lastElementChild);
      }
    }

    async function testEchoHeaders() {
      try {
        var r = await fetch('/echo-headers');
        var j = await r.json();
        var hk = j.headers['x-playground-hook'] || 'none';
        var tr = j.headers['x-trace-source'] || 'none';
        pushVerdict(
          'net-feed',
          'cyan',
          'GET /echo-headers -> HTTP ' + r.status,
          'INJECTED BY RUST',
          'X-Playground-Hook=' + escapeHtml(hk) + ' | X-Trace-Source=' + escapeHtml(tr)
        );
        return j;
      } catch (e) {
        pushVerdict('net-feed', 'err', 'GET /echo-headers', 'ERROR', escapeHtml(e));
        return { error: String(e) };
      }
    }

    async function testBlockedUrl() {
      try {
        var r = await fetch('/blocked');
        var j = await r.json();
        pushVerdict(
          'net-feed',
          'ok',
          'GET /blocked -> HTTP ' + r.status,
          'ALLOWED',
          escapeHtml(JSON.stringify(j))
        );
        return { blocked: false, response: j };
      } catch (e) {
        pushVerdict(
          'net-feed',
          'err',
          'GET /blocked',
          'CANCELLED BY RUST',
          'InterceptAction::Cancel aborted request before hitting network (' + escapeHtml(e.message || e) + ')'
        );
        return { blocked: true, error: String(e) };
      }
    }

    async function testMockApi() {
      try {
        var r = await fetch('/api/mock');
        var j = await r.json();
        pushVerdict(
          'net-feed',
          'purple',
          'GET /api/mock -> HTTP ' + r.status,
          'MOCKED IN RUST (0 NET HOPS)',
          'source=' + escapeHtml(j.source) + ' | x-mock-by=' + escapeHtml(r.headers.get('x-mock-by'))
        );
        return j;
      } catch (e) {
        pushVerdict('net-feed', 'err', 'GET /api/mock', 'ERROR', escapeHtml(e));
        return { error: String(e) };
      }
    }

    async function testResponseFilter() {
      try {
        var r = await fetch('/filter-demo');
        var txt = await r.text();
        var hasRedacted = txt.indexOf('[REDACTED_BY_HOST_FILTER]') !== -1;
        var detail = hasRedacted
          ? '<span class="strike">RAW_SENSITIVE_MARKER</span><span class="redacted">[REDACTED_BY_HOST_FILTER]</span>'
          : escapeHtml(txt);
        pushVerdict(
          'net-feed',
          hasRedacted ? 'warn' : 'ok',
          'GET /filter-demo -> HTTP ' + r.status,
          hasRedacted ? 'STREAM REDACTED' : 'PASSTHROUGH',
          detail
        );
        return txt;
      } catch (e) {
        pushVerdict('net-feed', 'err', 'GET /filter-demo', 'ERROR', escapeHtml(e));
        return String(e);
      }
    }

    async function runNetworkPipelineDemo() {
      var feed = document.getElementById('net-feed');
      if (feed) feed.innerHTML = '';
      await testEchoHeaders();
      await new Promise(function(r) { setTimeout(r, 200); });
      await testBlockedUrl();
      await new Promise(function(r) { setTimeout(r, 200); });
      await testMockApi();
      await new Promise(function(r) { setTimeout(r, 200); });
      await testResponseFilter();
      return 'NET_DEMO_DONE';
    }

    function onPickedFilesChanged() {
      var input = document.getElementById('file-picker');
      var chips = document.getElementById('picked-files');
      if (!input || !chips) return;
      if (!input.files || input.files.length === 0) {
        chips.textContent = 'No file selected (cancelled/blocked).';
        pushVerdict(
          'upload-feed',
          'err',
          'FileDialogService',
          'CANCELLED',
          'File picker cancelled or rejected by host FileDialogService'
        );
        return;
      }
      var names = [];
      for (var i = 0; i < input.files.length; i++) {
        var f = input.files[i];
        names.push('<span class="file-chip">L1 OK: ' + escapeHtml(f.name) + ' (' + f.size + ' B)</span>');
      }
      chips.innerHTML = names.join('');
      pushVerdict(
        'upload-feed',
        'cyan',
        'FileDialogService Guard',
        'ACCEPTED ' + input.files.length + ' FILE(S)',
        'Host rejected disallowed .exe &amp; resolved allowed .txt -> uploading through L2...'
      );
      uploadPickedFile();
    }

    async function uploadPickedFile() {
      var input = document.getElementById('file-picker');
      if (!input.files || input.files.length === 0) {
        pushVerdict(
          'upload-feed',
          'warn',
          'Upload Picked File',
          'NO FILE',
          'Pick a file first using FileDialogService Guard.'
        );
        return;
      }
      var fd = new FormData();
      var label = [];
      for (var i = 0; i < input.files.length; i++) {
        fd.append('file', input.files[i]);
        label.push(input.files[i].name + ' (' + input.files[i].size + ' B)');
      }
      try {
        var r = await fetch('/upload', { method: 'POST', body: fd });
        var j = await r.json();
        var cls = r.status === 200 ? 'ok' : 'err';
        var pill = r.status === 200 ? 'L2 ALLOWED 200' : 'L2 BLOCKED ' + r.status;
        pushVerdict(
          'upload-feed',
          cls,
          'POST /upload (FormData: ' + label.join(', ') + ')',
          pill,
          'bodyBytes=' + escapeHtml(j.bytes) + ' | preview=' + escapeHtml(j.preview || j.reason || '')
        );
      } catch (e) {
        pushVerdict('upload-feed', 'err', 'POST /upload', 'CANCELLED', escapeHtml(e));
      }
    }

    async function uploadJson(kind) {
      var payload = kind === 'secret'
        ? { user: 'alice', note: 'CONFIDENTIAL_API_KEY_123' }
        : { user: 'alice', note: 'normal-public-upload' };
      var label = kind === 'secret' ? 'POST /upload (CONFIDENTIAL)' : 'POST /upload (safe JSON)';
      try {
        var r = await fetch('/upload', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(payload)
        });
        var j = await r.json();
        var cls = r.status === 200 ? 'ok' : 'err';
        var pill = r.status === 200 ? '200 ALLOWED' : '403 BLOCKED · KEYWORD';
        pushVerdict(
          'upload-feed',
          cls,
          label + ' -> HTTP ' + r.status,
          pill,
          escapeHtml(j.reason || ('Accepted ' + j.bytes + ' B by ' + j.source))
        );
        return { status: r.status, body: j };
      } catch (e) {
        pushVerdict('upload-feed', 'err', label, 'HARD BLOCKED', escapeHtml(e));
        return { blockedByInterceptor: true, error: String(e) };
      }
    }

    async function uploadLarge() {
      var payload = 'X'.repeat(40 * 1024);
      var label = 'POST /upload (40 KB > 32 KB limit)';
      try {
        var r = await fetch('/upload', {
          method: 'POST',
          headers: { 'Content-Type': 'text/plain' },
          body: payload
        });
        var j = await r.json();
        var cls = r.status === 200 ? 'ok' : 'err';
        var pill = r.status === 200 ? '200 ALLOWED' : '403 BLOCKED · SIZE';
        pushVerdict(
          'upload-feed',
          cls,
          label + ' -> HTTP ' + r.status,
          pill,
          escapeHtml(j.reason || ('Accepted ' + j.bytes + ' B'))
        );
        return { status: r.status, body: j };
      } catch (e) {
        pushVerdict('upload-feed', 'err', label, 'HARD BLOCKED', escapeHtml(e));
        return { blockedByInterceptor: true, error: String(e) };
      }
    }

    async function runUploadPipelineDemo() {
      await uploadJson('safe');
      await new Promise(function(r) { setTimeout(r, 200); });
      await uploadJson('secret');
      await new Promise(function(r) { setTimeout(r, 200); });
      await uploadLarge();
      return 'UPLOAD_DEMO_DONE';
    }

    async function testCookies() {
      try {
        var r1 = await fetch('/cookie-test');
        var j1 = await r1.json();
        var r2 = await fetch('/cookie-test');
        var j2 = await r2.json();
        var out = {
          documentCookie: document.cookie,
          secondRequestCookieHeader: j2.receivedCookieHeader,
          firstResponse: j1
        };
        show('policy-out', out);
        return out;
      } catch (e) {
        show('policy-out', 'Cookie error: ' + e);
        return { error: String(e) };
      }
    }

    async function testAuth() {
      try {
        var r = await fetch('/auth');
        var j = await r.json();
        show('policy-out', { status: r.status, body: j });
        return { status: r.status, body: j };
      } catch (e) {
        show('policy-out', 'Auth error: ' + e);
        return { error: String(e) };
      }
    }

    function testJsDialogs() {
      var val = prompt('Enter test note for JS prompt:', 'hello-cef');
      show('policy-out', { promptResult: val });
    }

    function testMicPerm() {
      if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
        show('policy-out', 'navigator.mediaDevices.getUserMedia unavailable');
        return;
      }
      navigator.mediaDevices.getUserMedia({ audio: true })
        .then(function(stream) {
          stream.getTracks().forEach(function(t) { t.stop(); });
          show('policy-out', 'Microphone permission ALLOWED');
        })
        .catch(function(err) {
          show('policy-out', 'Microphone permission DENIED: ' + err);
        });
    }

    async function ensureBridge() {
      if (!globalThis.playgroundBridge && globalThis.CefRsComponent) {
        await globalThis.CefRsComponent.BindObjectAsync('playgroundBridge');
      }
      return globalThis.playgroundBridge;
    }

    async function testJsbPing() {
      try {
        var b = await ensureBridge();
        var res = await b.ping('hello-from-web');
        show('jsb-out', res);
        return res;
      } catch (e) {
        show('jsb-out', 'JSB ping error: ' + e);
        return { error: String(e) };
      }
    }

    async function testJsbPolicy() {
      try {
        var b = await ensureBridge();
        var res = await b.getPolicy();
        show('jsb-out', res);
        return res;
      } catch (e) {
        show('jsb-out', 'JSB policy error: ' + e);
        return { error: String(e) };
      }
    }

    function testJsbCallback() {
      return new Promise(async function(resolve) {
        try {
          var b = await ensureBridge();
          await b.invokeWithCallback('demo-cb', function(payload) {
            show('jsb-out', { callbackPayload: payload });
            resolve(payload);
          });
        } catch (e) {
          show('jsb-out', 'JSB callback error: ' + e);
          resolve({ error: String(e) });
        }
      });
    }

    function testPostMessage() {
      return new Promise(function(resolve) {
        if (!globalThis.CefRsComponent) {
          show('jsb-out', 'CefRsComponent unavailable');
          resolve({ error: 'CefRsComponent unavailable' });
          return;
        }
        globalThis.CefRsComponent.PostMessage({
          topic: 'playground-ping',
          ts: Date.now(),
          callback: function(ack) {
            show('jsb-out', { postMessageAck: ack });
            resolve(ack);
          }
        });
      });
    }

    if (globalThis.rustCef && typeof globalThis.rustCef.onMessage === 'function') {
      globalThis.rustCef.onMessage(function(raw) {
        try {
          var parsed = JSON.parse(raw);
          if (parsed && parsed.__cefKind === 'playgroundAck') {
            show('jsb-out', parsed);
          }
        } catch (_) {}
      });
    }
  </script>
</body>
</html>
"##;
