<div align="center">

# `cef-rs-rune`

**Windows x64 MSVC (`x86_64-pc-windows-msvc`) [Rune UI](https://github.com/anomalyco/rune) adapter & desktop browser host built on [`cef-rs-component`](https://github.com/GrenAnHao/cef-rs-component) (`CEF 156.0.31`)**

Drop-in native-handled browser component (`CefRuneHost`) plus fine-grained network, upload, policy, and JS bridge hooks built directly on `cef-rs-component`.

[![CI](https://img.shields.io/github/actions/workflow/status/GrenAnHao/cef-rs-rune/ci.yml?branch=main&label=CI&style=flat-square)](.github/workflows/ci.yml)
[![Release](https://img.shields.io/github/actions/workflow/status/GrenAnHao/cef-rs-rune/release.yml?label=Release&style=flat-square)](.github/workflows/release.yml)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64%20MSVC-1f6feb?style=flat-square)](#integration)
[![CEF](https://img.shields.io/badge/CEF-156.0.31-0969da?style=flat-square)](#pinned-versions)
[![Rune](https://img.shields.io/badge/Rune-ad96031c-8250df?style=flat-square)](#pinned-versions)
[![License: MIT](https://img.shields.io/badge/license-MIT-2da44e?style=flat-square)](LICENSE)

[Live Demos](#live-demos--headless-recordings) · [Drop-In Host](#drop-in-host-cefrunehost) · [Event Hooks & Architecture](#architecture--event-hooks) · [Downloads](#downloads) · [Integration](#integration) · [Quick Start](#quick-start) · [Repository Layout](#repository-layout)

</div>

---

## Why `cef-rs-rune`?

- **Zero-boilerplate drop-in embedding (`CefRuneHost`)** — `cef-rs-component` handles native IME, keyboard, pointer, focus, resize, scrolling, DPI, popup, and DevTools lifecycle out of the box, so Rune apps get a full browser with minimal glue.
- **2-layer upload & network interception** — Gate file selections in `FileDialogService` (L1), inspect `POST`/`PUT` bodies, redact HTTP response chunks in `ResponseBodyFilter`, short-circuit with in-memory mocks, or inject/cancel requests in `ResourceInterceptor` (L2).
- **Direct D3D11 → D3D12 OSR & Software texture rendering** — Supports zero-copy D3D11 shared-texture composition (`NativeSurface::push_shared`, `maps == 0`) on Windows x64 and bounded BGRA software OSR (`NativeSurface::push_bytes`) for fallback and headless capture.
- **Typed Rust ↔ JS bidirectional bridge** — Expose async Rust methods via `JsObjectRepository`, stream JSON payloads through `PostMessage`, and await `evaluate_script_async` results from Rust.
- **Headless deterministic verification** — Built on Rune's headless off-screen recorder (`rune-media` / H.264 `.mp4` + animated `.webp`), making CI regression tests and visual demos reproducible.

---

## Live Demos & Headless Recordings

All 7 demos below were recorded headlessly at `30 fps` directly from Rune's off-screen frame pipeline via [`scripts/record-examples.ps1`](scripts/record-examples.ps1). Each showcase preview below renders at **full page width** for legible UI text; click any animated preview to download or play the full-resolution H.264 `.mp4`.

### Showcase Apps

#### 1. `rune-cef-playground` — Network & 2-Layer Upload Interception Testbench

`1380×860 · 30 fps` · [HD MP4](docs/videos/rune-cef-playground.mp4) · [Source](examples/event-playground) · `.\scripts\run-playground.ps1`

Demonstrates the 4-hook network pipeline (`AddHeaders` / `Cancel` / `Mock` / `ResponseBodyFilter`), **L1 `FileDialogService` (`.exe` rejected, `.txt` accepted) + L2 `ResourceInterceptor` (`403 BLOCKED · KEYWORD` / `SIZE`, `200 ALLOWED`)**, host policy guards, Rust ↔ JS RPC, and live color-coded verdicts.

<p align="center">
  <a href="docs/videos/rune-cef-playground.mp4">
    <img src="docs/videos/rune-cef-playground.webp" alt="rune-cef-playground demo" width="100%" />
  </a>
</p>

<br />

#### 2. `simple-net-intercept` — Minimal Upload & Request Guard Starter

`1100×740 · 30 fps` · [HD MP4](docs/videos/simple-net-intercept.mp4) · [Source](examples/simple/src/bin/simple-net-intercept.rs) · `.\scripts\run-simple.ps1 -Example simple-net-intercept`

Single-file starter showing `Browser fetch() → Rust ResourceInterceptor → Verdict` with zero-hop `200 MOCKED`, upload body inspection (`200 ALLOWED` vs `403 BLOCKED`), and live Rune status bar counters.

<p align="center">
  <a href="docs/videos/simple-net-intercept.mp4">
    <img src="docs/videos/simple-net-intercept.webp" alt="simple-net-intercept demo" width="100%" />
  </a>
</p>

<br />

#### 3. `rune-cef-demo` — Zero-Copy D3D11 → D3D12 OSR & Diagnostics

`1280×820 · 30 fps` · [HD MP4](docs/videos/rune-cef-demo.mp4) · [Source](examples/rune-demo) · `.\scripts\run-rune.ps1`

Live GPU shared-texture / OSR composition with floating Find-in-Page bar, zoom telemetry, WebGL rendering, and real-time frame diagnostics inside Rune.

<p align="center">
  <a href="docs/videos/rune-cef-demo.mp4">
    <img src="docs/videos/rune-cef-demo.webp" alt="rune-cef-demo demo" width="100%" />
  </a>
</p>

<br />

#### 4. `rune-cef-example` — Multi-Tab Desktop Host & Inspector

`1240×820 · 30 fps` · [HD MP4](docs/videos/rune-cef-example.mp4) · [Source](examples/rune-demo/src/bin/rune-cef-example.rs) · `.\scripts\run-rune-example.ps1`

Desktop-class tabbed browser shell with menu bar, navigation controls, Tweak Rendering sliders, DevTools / Inspector sidebar, and bookmark/history state.

<p align="center">
  <a href="docs/videos/rune-cef-example.mp4">
    <img src="docs/videos/rune-cef-example.webp" alt="rune-cef-example demo" width="100%" />
  </a>
</p>

---

### Focused Starters (`examples/simple`)

<details>
<summary><b><code>simple-js-bridge</code></b> — Typed Rust ↔ JS RPC & Bidirectional Events (<code>1100×740 · 30 fps</code>)</summary>

<br />

[HD MP4](docs/videos/simple-js-bridge.mp4) · [Source](examples/simple/src/bin/simple-js-bridge.rs) · `.\scripts\run-simple.ps1 -Example simple-js-bridge`

<p align="center">
  <a href="docs/videos/simple-js-bridge.mp4">
    <img src="docs/videos/simple-js-bridge.webp" alt="simple-js-bridge demo" width="100%" />
  </a>
</p>

</details>

<details>
<summary><b><code>simple-tabs</code></b> — Multi-Tab Session Manager & Focus Switching (<code>1240×800 · 30 fps</code>)</summary>

<br />

[HD MP4](docs/videos/simple-tabs.mp4) · [Source](examples/simple/src/bin/simple-tabs.rs) · `.\scripts\run-simple.ps1 -Example simple-tabs`

<p align="center">
  <a href="docs/videos/simple-tabs.mp4">
    <img src="docs/videos/simple-tabs.webp" alt="simple-tabs demo" width="100%" />
  </a>
</p>

</details>

<details>
<summary><b><code>minimal-browser</code></b> — Zero-Boilerplate Drop-In <code>run_browser_app</code> (<code>1200×780 · 30 fps</code>)</summary>

<br />

[HD MP4](docs/videos/minimal-browser.mp4) · [Source](examples/simple/src/bin/minimal-browser.rs) · `.\scripts\run-simple.ps1 -Example minimal-browser`

<p align="center">
  <a href="docs/videos/minimal-browser.mp4">
    <img src="docs/videos/minimal-browser.webp" alt="minimal-browser demo" width="100%" />
  </a>
</p>

</details>

<details>
<summary>📷 High-Resolution Still Captures &amp; Reproducing Headless Recordings</summary>

<br />

**`rune-cef-demo` — Zero-Copy D3D11 → D3D12 OSR + HUD**
![rune-demo-osr](docs/images/rune-demo-osr.png)

**`rune-cef-demo` — In-App Viewport PNG Capture (`Shot`)**
![rune-demo-page-shot](docs/images/rune-demo-page-shot.png)

**`rune-cef-example` — Desktop Host & Inspector Sidebar**
![rune-example-home](docs/images/rune-example-home.png)

**`rune-cef-example` — Multi-Tab & Find-in-Page (`1 / 2`)**
![rune-example-features](docs/images/rune-example-features.png)

To regenerate all `.mp4` videos, animated `.webp` previews (`min(1200, iw)` px), and verification contact strips locally:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\record-examples.ps1 -OutputDir docs\videos -StripDir recordings -GenerateWebp
```

</details>

---

## Drop-In Host (`CefRuneHost`)

Embed a full native-handled Chromium instance in a Rune window using `run_browser_app` with zero manual mouse, keyboard, IME, or resize wiring:

```rust
use cef_rs_rune::{CefHostConfig, run_browser_app};

fn main() {
    run_browser_app(
        "Minimal CEF + Rune Browser",
        (1200.0, 780.0),
        CefHostConfig::new("https://www.rust-lang.org"),
    );
}
```

Need custom layout, tabs, or hook composition? Pair `CefRuneHost::new(config)` with `build_cef_app` and render `host.viewport_el(...)` anywhere inside your Rune view tree. See [`examples/simple`](examples/simple) for standalone binaries (`minimal-browser`, `simple-tabs`, `simple-js-bridge`, `simple-net-intercept`).

---

## Architecture & Event Hooks

### Render Paths

| Path | Mechanism | Best For |
| :--- | :--- | :--- |
| **D3D11 → D3D12 OSR** *(default)* | `OnAcceleratedPaint` quad-buffered NT handles + `D3d12NamedFence` into `NativeSurface::push_shared` (`maps == 0`) | Zero-copy hardware video, WebGL composition, HUDs & overlays |
| **Software OSR** | `RenderPreference::SoftwareRequired` with bounded CPU BGRA upload into `NativeSurface::push_bytes` | VM, headless video capture, or software GPU fallback |
| **Native Child HWND** | Opt-in Alloy `SetAsChild` (`RuneNativeCefBrowser`) for plain Win32 child hosting | Direct Win32 composition without OSR compositing |

### Event-Binding & Policy Surface

`cef-rs-rune` re-exports and wraps `cef-rs-component`'s layered hook traits so applications can intercept browser events without breaking native component ergonomics:

| Layer | Hook / Trait | What It Controls | Demonstrated In |
| :--- | :--- | :--- | :--- |
| **Network Pipeline** | `ResourceInterceptor`, `ResponseBodyFilter` | Inject headers (`X-*`), cancel matching URLs, serve zero-hop synthetic mocks, and stream-redact HTTP response bodies | [`rune-cef-playground`](examples/event-playground), [`simple-net-intercept`](examples/simple/src/bin/simple-net-intercept.rs) |
| **2-Layer Upload Guard** | `FileDialogService` (L1) + `ResourceInterceptor` (L2) | Validate extension/size/fixture at dialog selection (L1) and inspect `POST`/`PUT` upload payloads for oversized or confidential bytes (L2) | [`rune-cef-playground`](examples/event-playground), [`simple-net-intercept`](examples/simple/src/bin/simple-net-intercept.rs) |
| **Host Policy Guards** | `NavigationFilter`, `PopupFilter`, `CookieAccessPolicy`, `DownloadService`, `AuthService`, `PermissionService`, `JsDialogService`, `CertificateService` | Block forbidden routes, tame popups, gate cookies/downloads/mic permissions, and answer HTTP Basic Auth or JS prompts from Rust | [`rune-cef-playground`](examples/event-playground) |
| **Rust ↔ JS Bridge** | `JsObjectRepository`, `PostMessage`, `evaluate_script_async` | Expose sync/async Rust services (`window.playgroundBridge`), post structured events, and read async JS futures | [`simple-js-bridge`](examples/simple/src/bin/simple-js-bridge.rs), [`rune-cef-playground`](examples/event-playground) |

---

## Downloads

Ready-to-run Windows x64 archives (including `cef-rs-helper.exe` and CEF `156.0.31` runtime files) are published for every `v*` tag on [GitHub Releases](https://github.com/GrenAnHao/cef-rs-rune/releases) via [`.github/workflows/release.yml`](.github/workflows/release.yml):

- **`cef-rs-rune-demo-win-x64-<tag>.zip`** (+ `.sha256`): Multi-tab Rune browser demo (`rune-cef-demo.exe`)
- **`cef-rs-rune-example-win-x64-<tag>.zip`** (+ `.sha256`): Full `cef-rs-rune` showcase host (`rune-cef-example.exe`)

<details>
<summary>Automated Packaging (<code>scripts/package-component.ps1</code>)</summary>

Run [`scripts/package-component.ps1`](scripts/package-component.ps1) locally or in CI to assemble a distributable runtime bundle with `cef-rs-helper` and matching CEF binaries.

</details>

---

## Integration

Add `cef-rs-rune` and the matching pinned `rune` + `rune-media` crates to your workspace `Cargo.toml`:

```toml
[dependencies]
cef-rs-rune = { git = "https://github.com/GrenAnHao/cef-rs-rune", rev = "<commit-sha>" }
rune = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
rune-media = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }

[patch.crates-io]
winit = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
sctk-adwaita = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
parley_engine = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
wgpu-hal = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
naga = { git = "https://github.com/anomalyco/rune", rev = "ad96031c446920414335fa83d6bab767a2e0927b" }
```

Your app must ship the matching `cef-rs-helper.exe` built from the same pinned cohort:

```powershell
cargo install --locked --git https://github.com/GrenAnHao/cef-rs-rune --rev <commit-sha> cef-rs-rune-helper --bin cef-rs-helper
```

### Pinned Versions

| Dependency | Version / Commit SHA |
| :--- | :--- |
| **CEF SDK** | `156.0.31` |
| **`cef-rs`** | `7b6bf84e76e919790bd61df077e29dc4132eb5e2` |
| **`cef-rs-component`** | `be22e2e7873ac1ca899eefa7b1d7500225329fda` |
| **`rune`** | `ad96031c446920414335fa83d6bab767a2e0927b` |

---

## Quick Start

On Windows x64, use the bundled PowerShell scripts (they configure MSVC, Ninja, `CEF_PATH`, and `cef-rs-helper.exe` staging automatically):

```powershell
# Interactive event-binding & policy playground
powershell -ExecutionPolicy Bypass -File .\scripts\run-playground.ps1

# Headless E2E verification for playground hooks
powershell -ExecutionPolicy Bypass -File .\scripts\run-playground.ps1 -Verify

# Focused starters (examples/simple)
powershell -ExecutionPolicy Bypass -File .\scripts\run-simple.ps1 -Example simple-net-intercept
powershell -ExecutionPolicy Bypass -File .\scripts\run-simple.ps1 -Example minimal-browser
powershell -ExecutionPolicy Bypass -File .\scripts\run-simple.ps1 -Example simple-tabs
powershell -ExecutionPolicy Bypass -File .\scripts\run-simple.ps1 -Example simple-js-bridge

# Multi-tab WGPU composition & diagnostics demo
powershell -ExecutionPolicy Bypass -File .\scripts\run-rune.ps1

# Full desktop browser showcase & 16-stage E2E test suite
powershell -ExecutionPolicy Bypass -File .\scripts\run-rune-example.ps1
powershell -ExecutionPolicy Bypass -File .\scripts\run-rune-example.ps1 -Backend D3d11 -VerifyTests

# Record headless MP4 + WebP demos for all 7 examples
powershell -ExecutionPolicy Bypass -File .\scripts\record-examples.ps1 -OutputDir docs\videos -StripDir recordings -GenerateWebp
```

---

## Repository Layout

| Directory | Contents |
| :--- | :--- |
| [`src/`](src) | Core `cef-rs-rune` integration library (`CefRuneHost`, `run_browser_app`, GPU/OSR texture pipeline, Rune event glue) |
| [`helper/`](helper) | Multi-process `cef-rs-helper` executable crate |
| [`examples/event-playground/`](examples/event-playground) | Interactive 4-hook network, 2-layer upload guard, host policy, and Rust ↔ JS testbench (`--verify` E2E) |
| [`examples/rune-demo/`](examples/rune-demo) | Interactive WGPU browser composition (`rune-cef-demo`) & multi-tab browser shell (`rune-cef-example`) |
| [`examples/simple/`](examples/simple) | Focused starter binaries (`minimal-browser`, `simple-tabs`, `simple-js-bridge`, `simple-net-intercept`) |
| [`docs/videos/`](docs/videos) | Headless recorded `.mp4` and animated `.webp` demos for all 7 examples |
| [`docs/images/`](docs/images) | High-resolution still captures referenced above |
| [`scripts/`](scripts) | Build, headless recording, runtime packaging, and invariant lint scripts |

---

## License

Source code in this repository is released under the [MIT License](LICENSE). That license covers **this project's source only**, not Chromium Embedded Framework binaries you download, export, or distribute alongside builds (`LICENSE.txt` and Chromium `about:credits` in the CEF distribution).
