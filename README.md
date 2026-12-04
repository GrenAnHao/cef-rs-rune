# cef-rs-rune

A **Windows x64** [Rune](https://github.com/anomalyco/rune) UI adapter and desktop browser host built on [`cef-rs-component`](https://github.com/GrenAnHao/cef-rs-component) (`CEF 156.0.31` / `cef-rs 156.7.0`).

- **Zero-copy D3D11 → D3D12 OSR (default):** CEF `OnAcceleratedPaint` exports quad-buffered shared NT handles synchronized via named D3D11/D3D12 fences (`SharedTextureExportMode::D3d12NamedFence`) and `--use-adapter-luid` directly into `rune_media::native_surface::NativeSurface::push_shared` with zero CPU pixel map/readback (`maps == 0`).
- **Software OSR fallback (`RenderPreference::SoftwareRequired`):** Bounded CPU BGRA upload into `NativeSurface::push_bytes`.
- **Native child HWND (opt-in):** Alloy `SetAsChild` (`RuneNativeCefBrowser`) for plain Win32 child-window hosting.
- **Full desktop integration:** Input & keymap, IMM32/IME composition, cursor sync, Win32 per-monitor DPI drag guard (`install_win32_dpi_drag_guard`), Rune/Win32/CEF context menus, JS Object Repository bridge, and async operations (`AsyncOpLedger`).

| Item | Value |
| --- | --- |
| Platform | Windows x64 MSVC (`x86_64-pc-windows-msvc`) |
| Core scaffold | [`cef-rs-component`](https://github.com/GrenAnHao/cef-rs-component) (`9ddc3a795b8c83d312053d1353505978834a5c75`) |
| UI framework | Official [`anomalyco/rune`](https://github.com/anomalyco/rune) (`579565039d2920c60641f24608928ddd0286ee68`) |
| CEF / Rust bindings | `156.0.31` / [`cef-rs`](https://github.com/tauri-apps/cef-rs/tree/7b6bf84e76e919790bd61df077e29dc4132eb5e2) `156.7.0+156.0.31` |
| Prebuilt binaries | [GitHub Releases](https://github.com/GrenAnHao/cef-rs-rune/releases) (Windows x64 `.zip` + `SHA256SUMS.txt`) |
| License | [MIT](LICENSE) |

---

## Screenshots

Captured headlessly on Windows x64 (`D3D11 -> D3D12` shared-texture OSR on `NVIDIA GeForce RTX 3080 Ti Laptop GPU`) via Rune's `--snap` / `--realtime` headless renderer and `CefRuneBrowser::capture_screenshot_png`:

### 1. Multi-Tab Rune Browser (`rune-cef-demo`)

- Zero-copy D3D11 → D3D12 OSR (`GPU:1 SW:0 Maps:0`), translucent Rune HUD overlay (`Rune HUD · D3D11 -> D3D12 Zero-Copy`), floating Find bar, and live in-app PNG screenshot (`Shot` button):

![rune-cef-demo zero-copy OSR with HUD overlay and Find bar](docs/images/rune-demo-osr.png)

- Viewport-only PNG exported directly from CEF via the in-app **Shot** button (`CefRuneBrowser::capture_screenshot_png` / `--shot-out`):

![rune-cef-demo in-app viewport PNG capture](docs/images/rune-demo-page-shot.png)

### 2. Full Feature & Test Host (`rune-cef-example`)

| Getting Started & Inspector Sidebar | Multi-Tab, Find-in-Page & Desktop UX Fixtures |
| :---: | :---: |
| ![rune-cef-example Home and Inspector Sidebar](docs/images/rune-example-home.png) | ![rune-cef-example Multi-tab and Find-in-Page](docs/images/rune-example-features.png) |

- **Built-in screenshot tools:**
  - Click **Shot** in the toolbar (or **File → Capture Screenshot (PNG)** in `rune-cef-example`) to save a PNG of the browser viewport; pass `--shot-out <path.png>` to control the output path.
  - Debug builds also support Rune's headless snapshot driver directly:

```powershell
# Example: capture full window UI + live Chromium OSR frame headlessly
.\rune-cef-demo.exe --backend auto --shot-out page-shot.png --snap full-window.png --realtime --at 6.0 --scale 1.0 --settle
```

---

## Prebuilt Binaries (GitHub Releases)

Every `v*` tag builds and publishes ready-to-run Windows x64 archives via [GitHub Actions Release CI](.github/workflows/release.yml) on the [Releases page](https://github.com/GrenAnHao/cef-rs-rune/releases):

| Artifact | Contents |
| --- | --- |
| `cef-rs-rune-demo-win-x64-v<version>.zip` | `rune-cef-demo.exe` + `cef-rs-helper.exe` + CEF `156.0.31` runtime + `component-runtime.json` |
| `cef-rs-rune-example-win-x64-v<version>.zip` | `rune-cef-example.exe` + `cef-rs-helper.exe` + CEF `156.0.31` runtime + `component-runtime.json` |
| `SHA256SUMS.txt` / `*.sha256` | SHA-256 checksums for all release archives |

Verify checksum and launch after extracting:

```powershell
Get-FileHash .\cef-rs-rune-demo-win-x64-v0.1.0.zip -Algorithm SHA256
# Then extract and run:
.\rune-cef-demo.exe
# Or launch the full test host:
.\rune-cef-example.exe
```

---

## Use `cef-rs-rune` in Your Own Rune App

Add `cef-rs-rune`, official `rune`, and Rune's required `[patch.crates-io]` entries to your workspace `Cargo.toml` (Cargo does not inherit `[patch.crates-io]` from dependencies):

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

### Subprocess helper (`cef-rs-helper.exe`) & Packaging

Your app needs the matching `cef-rs-helper.exe` built from the same `cef-rs-runtime` cohort (`CEF-RS-COMPONENT|helper|schema=1|...`):

```powershell
cargo install --locked --git https://github.com/GrenAnHao/cef-rs-rune --rev <commit-sha> cef-rs-rune-helper --bin cef-rs-helper
```

Then stage your app executable, `cef-rs-helper.exe`, and the CEF `156.0.31` runtime into one directory using [`scripts/package-component.ps1`](scripts/package-component.ps1).

---

## Quick Start (Examples & Tests)

Prerequisites on Windows x64: Rust (`x86_64-pc-windows-msvc`), Visual Studio C++ Build Tools, CMake, native Ninja, and Git. First build exports CEF `156.0.31` into `.cef/156.0.31_windows_x86_64` (several GB).

```powershell
# 1. Run the multi-tab Rune desktop browser (D3D11 -> D3D12 zero-copy OSR by default)
.\scripts\run-rune.ps1

# Modes & backends
.\scripts\run-rune.ps1 -Backend D3d11 -SmokeSeconds 8
.\scripts\run-rune.ps1 -Backend Software -SmokeSeconds 8
.\scripts\run-rune.ps1 -NativeHwnd -SmokeSeconds 6
.\scripts\run-rune.ps1 -ContextMenu Win32
.\scripts\run-rune.ps1 -Release -BuildOnly

# 2. Run the full Rune example & 16-stage E2E test suite
.\scripts\run-rune-example.ps1
.\scripts\run-rune-example.ps1 -Backend D3d11 -VerifyTests

# 3. Unit tests & checks
cargo fmt --all -- --check
cargo check --locked --workspace --target x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc -p cef-rs-rune --lib
cargo test --locked --target x86_64-pc-windows-msvc -p cef-rs-rune-examples --bin rune-cef-example
```

> **Note:** On Windows PowerShell 5.1, `AmsiScanBuffer` (`0xc0000005`) can occasionally crash Cargo's test runner. Prefer PowerShell 7 (`pwsh`) if you encounter that.

---

## Repository Layout

```text
  src/                     cef-rs-rune library (CefRuneBrowser, RuneNativeCefBrowser, RuneSurfaceTarget, IME/keymap/menu/DPI guard)
  helper/                  cef-rs-rune-helper crate building cef-rs-helper.exe
  examples/rune-demo/      Multi-tab browser (rune-cef-demo) & full test host (rune-cef-example)
  scripts/                 Build, staging, and packaging helpers
```

---

## License

Source code in this repository is released under the [MIT License](LICENSE).

That MIT license covers **this project's source**, not the Chromium Embedded Framework binaries you download, export, or ship beside the executables. CEF and Chromium have their **own licenses and attribution requirements** (`LICENSE.txt` and Chromium `about:credits` in the CEF distribution).
