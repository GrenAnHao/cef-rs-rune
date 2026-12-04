//! Optional [`rune::Compositor`] helper demonstrating direct
//! `Frame::surface_texture` access and device-loss resource cleanup.

use rune::{
    Compositor, Frame,
    compose::DeviceKey,
    native_surface::{ImportedSurface, NativeSurface},
    wgpu,
};

/// Example compositor wrapper that imports a browser's [`NativeSurface`] as a
/// `wgpu::Texture` each frame via `Frame::surface_texture`, renders Rune's UI
/// layer normally via `Frame::draw_ui`, and cleans up cached GPU state across
/// device loss (`release_gpu`).
pub struct CefRuneCompositor {
    surface: NativeSurface,
    last_device: Option<DeviceKey>,
    last_imported: Option<ImportedSurface>,
}

impl CefRuneCompositor {
    #[must_use]
    pub fn new(surface: NativeSurface) -> Self {
        Self {
            surface,
            last_device: None,
            last_imported: None,
        }
    }

    #[must_use]
    pub fn last_imported(&self) -> Option<&ImportedSurface> {
        self.last_imported.as_ref()
    }
}

impl<S: 'static> Compositor<S> for CefRuneCompositor {
    fn features(&self) -> wgpu::Features {
        wgpu::Features::empty()
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let key = f.device_key();
        if self.last_device != Some(key) {
            self.last_imported = None;
            self.last_device = Some(key);
        }
        if let Ok(imported) = f.surface_texture(&self.surface) {
            self.last_imported = imported;
        }
        f.draw_ui();
    }

    fn release_gpu(&mut self) {
        self.last_device = None;
        self.last_imported = None;
    }
}
