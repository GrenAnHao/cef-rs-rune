<div align="center">

# cef-rs-rune

**Windows x64 [Rune](https://github.com/anomalyco/rune) UI adapter & desktop browser host built on [`cef-rs-component`](https://github.com/GrenAnHao/cef-rs-component).**

[![CI](https://github.com/GrenAnHao/cef-rs-rune/actions/workflows/ci.yml/badge.svg)](https://github.com/GrenAnHao/cef-rs-rune/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/GrenAnHao/cef-rs-rune?color=6366f1&label=Release)](https://github.com/GrenAnHao/cef-rs-rune/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%20x64%20MSVC-0078d4)](https://github.com/GrenAnHao/cef-rs-rune)
[![CEF](https://img.shields.io/badge/CEF-156.0.31-4285f4)](https://github.com/tauri-apps/cef-rs/tree/7b6bf84e76e919790bd61df077e29dc4132eb5e2)
[![License: MIT](https://img.shields.io/badge/License-MIT-22c55e)](LICENSE)

[Showcase](#showcase) · [Features](#features) · [Downloads](#downloads) · [Integration](#integration) · [Quick Start](#quick-start)

</div>

## Showcase

Headlessly captured on Windows x64 (`D3D11 → D3D12` shared-texture OSR on `NVIDIA GeForce RTX 3080 Ti Laptop GPU`) via Rune's `--snap` renderer and `CefRuneBrowser::capture_screenshot_png`:

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/images/rune-demo-osr.png">
        <img src="docs/images/rune-demo-osr.png" alt="rune-cef-demo zero-copy OSR with HUD overlay and Find bar" width="100%" />
      </a>
      <br />
      <b><code>rune-cef-demo</code> · Zero-Copy OSR + HUD</b>
      <br />
      <sub>D3D11 → D3D12 shared textures (<code>GPU:1 SW:0 Maps:0</code>), translucent Rune HUD overlay, floating Find bar &amp; live <code>Shot</code> status.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/images/rune-demo-page-shot.png">
        <img src="docs/images/rune-demo-page-shot.png" alt="rune-cef-demo in-app viewport PNG capture" width="100%" />
      </a>
      <br />
      <b>In-App Viewport Capture (<code>Shot</code>)</b>
      <br />
      <sub>Browser-only PNG exported directly via <code>CefRuneBrowser::capture_screenshot_png()</code> and <code>--shot-out</code>.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/images/rune-example-home.png">
        <img src="docs/images/rune-example-home.png" alt="rune-cef-example Home and Inspector Sidebar" width="100%" />
      </a>
      <br />
      <b><code>rune-cef-example</code> · Desktop Host &amp; Inspector</b>
      <br />
      <sub>Menu bar, multi-tab strip, Tweak Rendering sliders, and async JS execution/eval sidebar.</sub>
    </td>
    <td width="50%" valign="top">
      <a href="docs/images/rune-example-features.png">
        <img src="docs/images/rune-example-features.png" alt="rune-cef-example Multi-tab and Find-in-Page" width="100%" />
      </a>
      <br />
      <b>Multi-Tab, Find-in-Page &amp; UX Fixtures</b>
      <br />
      <sub>Live Chromium Find highlights (<code>1 / 2</code>), file dialogs, permissions, downloads, and status bar.</sub>
    </td>
  </tr>
</table>

<details>
<summary>Screenshot &amp; Headless Capture CLI</summary>

- **In-app PNG capture:** Click **Shot** in the toolbar (or **File → Capture Screenshot (PNG)** in `rune-cef-example`) to save the active Chromium viewport as a PNG. Pass `--shot-out <path.png>` to specify the output path.
- **Full-window headless capture (debug builds):**

```powershell
.\rune-cef-demo.exe --backend auto --shot-out page-shot.png --snap full-window.png --realtime --at 6.0 --scale 1.0 --settle
```

</details>

## Features

| Render Path | Mechanism | Best For |
| --- | --- | --- |
| **D3D11 → D3D12 OSR** *(default)* | `OnAcceleratedPaint` quad-buffered NT handles + named fences (`D3d12NamedFence`) &amp; `--use-adapter-luid` into `NativeSurface::push_shared` (`maps == 0`) | Zero-copy desktop UI overlays, HUDs &amp; transforms |
| **Software OSR** | `RenderPreference::SoftwareRequired` with bounded CPU BGRA upload into `NativeSurface::push_bytes` | VM / headless / software GPU fallback |
| **Native Child HWND** | Opt-in Alloy `SetAsChild` (`RuneNativeCefBrowser`) for plain Win32 child hosting | Direct Win32 composition without OSR compositing |

- **Desktop Input &amp; Windowing:** Keymap translation, IMM32/IME composition, cursor sync, and Win32 per-monitor DPI drag guard (`install_win32_dpi_drag_guard`).
- **Browser Chrome &amp; Capabilities:** Rune/Win32/CEF context menus, Find-in-Page, View Source modal, PDF export, and PNG screenshot capture.
- **Host / JS Bridge &amp; Async Ops:** Bounded JS Object Repository RPC and cancellation-safe async requests (`AsyncOpLedger`).

## Downloads

Ready-to-run Windows x64 archives are published for every `v*` tag on [GitHub Releases](https://github.com/GrenAnHao/cef-rs-rune/releases) via [Release CI](.github/workflows/release.yml).

| Artifact | Contents |
| --- | --- |
| `cef-rs-rune-demo-win-x64-v<version>.zip` | `rune-cef-demo.exe` + `cef-rs-helper.exe` + CEF `156.0.31` runtime + `component-runtime.json` |
| `cef-rs-rune-example-win-x64-v<version>.zip` | `rune-cef-example.exe` + `cef-rs-helper.exe` + CEF `156.0.31` runtime + `component-runtime.json` |
| `SHA256SUMS.txt` / `*.sha256` | SHA-256 checksums for all release archives |

```powershell
# Verify archive integrity, extract, and launch
Get-FileHash .\cef-rs-rune-demo-win-x64-v0.1.0.zip -Algorithm SHA256
.\rune-cef-demo.exe
.\rune-cef-example.exe
```

## Integration

Add `cef-rs-rune`, official `rune`, and Rune's required `[patch.crates-io]` entries to your workspace `Cargo.toml` *(Cargo does not inherit `[patch.crates-io]` from dependencies)*:

```toml
[dependencies]
cef-rs-rune = { git = "https://github.com/GrenAnHao/cef-rs-rune", rev = "<commit-sha>" }
rune = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
rune-media = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }

[patch.crates-io]
winit = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
sctk-adwaita = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
parley_engine = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
wgpu-hal = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
naga = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
accesskit_windows = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
accesskit_macos = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
accesskit_atspi_common = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
accesskit_unix = { git = "https://github.com/anomalyco/rune", rev = "579565039d2920c60641f24608928ddd0286ee68" }
```

Your app must ship the matching `cef-rs-helper.exe` from the same `cef-rs-runtime` cohort (`CEF-RS-COMPONENT|helper|schema=1|...`):

```powershell
cargo install --locked --git https://github.com/GrenAnHao/cef-rs-rune --rev <commit-sha> cef-rs-rune-helper --bin cef-rs-helper
```

Then bundle your executable, `cef-rs-helper.exe`, and CEF `156.0.31` runtime files with [`scripts/package-component.ps1`](scripts/package-component.ps1).

<details>
<summary>Pinned Versions &amp; Upstream Commits</summary>

| Dependency | Pinned Reference |
| --- | --- |
| Platform | Windows x64 MSVC (`x86_64-pc-windows-msvc`) |
| [`cef-rs-component`](https://github.com/GrenAnHao/cef-rs-component) | `9ddc3a795b8c83d312053d1353505978834a5c75` |
| [`anomalyco/rune`](https://github.com/anomalyco/rune) | `579565039d2920c60641f24608928ddd0286ee68` |
| [`cef-rs`](https://github.com/tauri-apps/cef-rs/tree/7b6bf84e76e919790bd61df077e29dc4132eb5e2) / CEF | `156.7.0+156.0.31` (`7b6bf84e76e919790bd61df077e29dc4132eb5e2`) |

</details>

## Quick Start

**Prerequisites (Windows x64):** Rust (`x86_64-pc-windows-msvc`), Visual Studio C++ Build Tools, CMake, native Ninja, and Git *(first build exports CEF `156.0.31` into `.cef/156.0.31_windows_x86_64`)*.

```powershell
# Launch the Rune multi-tab demo (D3D11 -> D3D12 zero-copy OSR)
.\scripts\run-rune.ps1

# Launch the full example & 16-stage E2E test suite
.\scripts\run-rune-example.ps1
.\scripts\run-rune-example.ps1 -Backend D3d11 -VerifyTests

# Workspace checks & unit tests
cargo fmt --all -- --check
cargo check --locked --workspace --target x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc -p cef-rs-rune --lib
cargo test --locked --target x86_64-pc-windows-msvc -p cef-rs-rune-examples --bin rune-cef-example
```

<details>
<summary>More Modes &amp; Build Flags</summary>

```powershell
.\scripts\run-rune.ps1 -Backend D3d11 -SmokeSeconds 8
.\scripts\run-rune.ps1 -Backend Software -SmokeSeconds 8
.\scripts\run-rune.ps1 -NativeHwnd -SmokeSeconds 6
.\scripts\run-rune.ps1 -ContextMenu Win32
.\scripts\run-rune.ps1 -Release -BuildOnly
```

</details>

> [!NOTE]
> On Windows PowerShell 5.1, `AmsiScanBuffer` (`0xc0000005`) can occasionally crash Cargo's test runner. Prefer PowerShell 7 (`pwsh`) if you encounter that.

## Repository Layout

| Path | Role |
| --- | --- |
| [`src/`](src) | `cef-rs-rune` adapter library (`CefRuneBrowser`, `RuneNativeCefBrowser`, `RuneSurfaceTarget`, IME/keymap/menu/DPI guard) |
| [`helper/`](helper) | `cef-rs-rune-helper` subprocess executable (`cef-rs-helper.exe`) |
| [`examples/rune-demo/`](examples/rune-demo) | Multi-tab browser (`rune-cef-demo`) &amp; full showcase / verification host (`rune-cef-example`) |
| [`docs/images/`](docs/images) | Verified headless render &amp; in-app capture screenshots |
| [`scripts/`](scripts) | Build, staging, and [`package-component.ps1`](scripts/package-component.ps1) packaging helpers |

## License

Source code in this repository is released under the [MIT License](LICENSE). That license covers **this project's source only**, not Chromium Embedded Framework binaries you download, export, or distribute alongside builds (`LICENSE.txt` and Chromium `about:credits` in the CEF distribution).
