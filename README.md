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

All 7 demos below were recorded headlessly at `30 fps` directly from Rune's off-screen frame pipeline via [`scripts/record-examples.ps1`](scripts/record-examples.ps1). Click any preview to open the full `.mp4`, or expand the player below each card.

### Showcase Apps

<table>
<tr>
<td width="50%" valign="top">

#### 1. `rune-cef-playground` — Event-Binding & Policy Testbench
[![rune-cef-playground](docs/videos/rune-cef-playground.webp)](docs/videos/rune-cef-playground.mp4)

4-hook network pipeline (`AddHeaders` / `Cancel` / `Mock` / `ResponseBodyFilter`), **L1 `FileDialogService` + L2 `ResourceInterceptor` upload guard**, host policy switches, Rust ↔ JS RPC, and live color-coded verdict feed.

<details>
<summary>▶ Play HD MP4 (30 fps, 1380×860) · <a href="examples/event-playground">Source</a></summary>

<video src="docs/videos/rune-cef-playground.mp4" controls muted loop playsinline width="100%"></video>

</details>

</td>
<td width="50%" valign="top">

#### 2. `simple-net-intercept` — Upload & Request Guard Starter
[![simple-net-intercept](docs/videos/simple-net-intercept.webp)](docs/videos/simple-net-intercept.mp4)

Minimal 1-file starter demonstrating `Browser fetch() → Rust ResourceInterceptor → Verdict`: in-memory `200 MOCKED`, upload body inspection (`200 ALLOWED` vs `403 BLOCKED`), and live status bar counters.

<details>
<summary>▶ Play HD MP4 (30 fps, 1100×740) · <a href="examples/simple/src/bin/simple-net-intercept.rs">Source</a></summary>

<video src="docs/videos/simple-net-intercept.mp4" controls muted loop playsinline width="100%"></video>

</details>

</td>
</tr>
<tr>
<td width="50%" valign="top">

#### 3. `rune-cef-demo` — Interactive WGPU Composition & Diagnostics
[![rune-cef-demo](docs/videos/rune-cef-demo.webp)](docs/videos/rune-cef-demo.mp4)

Live GPU shared-texture / OSR rendering with interactive WebGL diagnostics, smooth scrolling, and real-time frame/input telemetry inside Rune.

<details>
<summary>▶ Play HD MP4 (30 fps, 1280×820) · <a href="examples/rune-demo">Source</a></summary>

<video src="docs/videos/rune-cef-demo.mp4" controls muted loop playsinline width="100%"></video>

</details>

</td>
<td width="50%" valign="top">

#### 4. `rune-cef-example` — Multi-Tab Browser & Full API Showcase
[![rune-cef-example](docs/videos/rune-cef-example.webp)](docs/videos/rune-cef-example.mp4)

Desktop-class tabbed browser shell with navigation bar, DevTools drawer, bookmarks/history state, and interactive Rune-driven page controls.

<details>
<summary>▶ Play HD MP4 (30 fps, 1240×820) · <a href="examples/rune-demo/src/bin/rune-cef-example.rs">Source</a></summary>

<video src="docs/videos/rune-cef-example.mp4" controls muted loop playsinline width="100%"></video>

</details>

</td>
</tr>
</table>

### Focused Starters (`examples/simple`)

| `minimal-browser` (Drop-In `run_browser_app`) | `simple-tabs` (Multi-Tab Manager) | `simple-js-bridge` (Rust ↔ JS RPC) |
| :---: | :---: | :---: |
| [![minimal-browser](docs/videos/minimal-browser.webp)](docs/videos/minimal-browser.mp4) | [![simple-tabs](docs/videos/simple-tabs.webp)](docs/videos/simple-tabs.mp4) | [![simple-js-bridge](docs/videos/simple-js-bridge.webp)](docs/videos/simple-js-bridge.mp4) |
| Minimal Rune window + toolbar + URL bar with zero manual input boilerplate · [MP4](docs/videos/minimal-browser.mp4) | Independent tab sessions, URL routing, and active-view focus switching · [MP4](docs/videos/simple-tabs.mp4) | Typed Rust host bindings invoked directly from DOM buttons and async JS · [MP4](docs/videos/simple-js-bridge.mp4) |

<details>
<summary>📷 High-Resolution Still Captures & Reproducing Headless Recordings</summary>

| `rune-cef-demo` (GPU OSR Canvas) | `rune-cef-demo` (Page Capture) | `rune-cef-example` (Browser Home) | `rune-cef-example` (Features View) |
| :---: | :---: | :---: | :---: |
| ![rune-demo-osr](docs/images/rune-demo-osr.png) | ![rune-demo-page-shot](docs/images/rune-demo-page-shot.png) | ![rune-example-home](docs/images/rune-example-home.png) | ![rune-example-features](docs/images/rune-example-features.png) |

To regenerate all `.mp4` videos, animated `.webp` previews, and verification contact strips locally:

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
| **`cef-rs-component`** | `9ddc3a795b8c83d312053d1353505978834a5c75` |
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
