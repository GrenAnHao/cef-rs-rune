//! CLI argument parsing for `rune-cef-demo` via `rune::extra_args()`.

use cef_rs_rune::ContextMenuMode;
use cef_rs_rune::contracts::{RenderPreference, ThreadMode};

#[derive(Clone, Debug)]
pub struct CliOptions {
    pub thread_mode: ThreadMode,
    pub render_preference: RenderPreference,
    pub native_hwnd: bool,
    pub context_menu_mode: ContextMenuMode,
    pub initial_url: Option<String>,
    pub smoke_ms: Option<u64>,
    pub shot_out: Option<std::path::PathBuf>,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            thread_mode: ThreadMode::Threaded,
            render_preference: RenderPreference::Auto,
            native_hwnd: false,
            context_menu_mode: ContextMenuMode::CefNative,
            initial_url: None,
            smoke_ms: None,
            shot_out: None,
        }
    }
}

impl CliOptions {
    #[must_use]
    pub fn parse() -> Self {
        let mut opts = Self::default();
        let args = rune::extra_args();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            let next = args.get(i + 1).map(String::as_str);
            match arg {
                "--mode" => {
                    if let Some(val) = next {
                        opts.thread_mode = match val.to_ascii_lowercase().as_str() {
                            "external" | "externalpump" | "external-pump" | "integrated" => {
                                ThreadMode::Integrated
                            }
                            _ => ThreadMode::Threaded,
                        };
                        i += 1;
                    }
                }
                "--backend" => {
                    if let Some(val) = next {
                        opts.render_preference = match val.to_ascii_lowercase().as_str() {
                            "software" | "cpu" => RenderPreference::SoftwareRequired,
                            "d3d11" | "gpu" => RenderPreference::D3d11Required,
                            _ => RenderPreference::Auto,
                        };
                        i += 1;
                    }
                }
                "--native-hwnd" => {
                    opts.native_hwnd = true;
                }
                "--context-menu" => {
                    if let Some(val) = next {
                        opts.context_menu_mode = match val.to_ascii_lowercase().as_str() {
                            "cef" | "native" | "false" => ContextMenuMode::CefNative,
                            "win32" => ContextMenuMode::Win32Native,
                            "rune" | "true" => ContextMenuMode::RunePopup,
                            _ => ContextMenuMode::CefNative,
                        };
                        i += 1;
                    }
                }
                "--url" => {
                    if let Some(val) = next {
                        let trimmed = val.trim();
                        if !trimmed.is_empty() {
                            opts.initial_url = Some(trimmed.to_owned());
                        }
                        i += 1;
                    }
                }
                "--smoke-ms" => {
                    if let Some(val) = next {
                        if let Ok(ms) = val.parse::<u64>() {
                            opts.smoke_ms = Some(ms.max(500));
                        }
                        i += 1;
                    }
                }
                "--shot-out" => {
                    if let Some(val) = next {
                        let trimmed = val.trim();
                        if !trimmed.is_empty() {
                            opts.shot_out = Some(std::path::PathBuf::from(trimmed));
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        opts
    }
}
