//! Optional [`rune::Compositor`] helper supporting single- and multi-surface
//! `Frame::surface_texture` import (e.g. primary browser view + popups/tabs)
//! and device-loss resource cleanup (`release_gpu`).

use std::collections::BTreeMap;

use rune::{
    Compositor, Frame,
    compose::DeviceKey,
    native_surface::{ImportedSurface, NativeSurface},
    wgpu,
};

/// Default surface slot key for [`CefRuneCompositor::new`].
pub const PRIMARY_SURFACE_KEY: &str = "primary";

/// Multi-surface Rune [`Compositor`] wrapper that imports registered browser
/// [`NativeSurface`]s as `wgpu::Texture`s each frame via `Frame::surface_texture`,
/// renders Rune's UI layer via `Frame::draw_ui`, and clears cached GPU state on
/// adapter/device change or `release_gpu`.
pub struct CefRuneCompositor {
    surfaces: BTreeMap<String, NativeSurface>,
    last_device: Option<DeviceKey>,
    imported: BTreeMap<String, ImportedSurface>,
    features: wgpu::Features,
}

impl CefRuneCompositor {
    /// Creates a compositor tracking a single primary [`NativeSurface`] under
    /// [`PRIMARY_SURFACE_KEY`].
    #[must_use]
    pub fn new(surface: NativeSurface) -> Self {
        let mut surfaces = BTreeMap::new();
        surfaces.insert(PRIMARY_SURFACE_KEY.to_owned(), surface);
        Self {
            surfaces,
            last_device: None,
            imported: BTreeMap::new(),
            features: wgpu::Features::empty(),
        }
    }

    /// Creates an empty multi-surface compositor; attach surfaces via
    /// [`Self::with_surface`] or [`Self::register_surface`].
    #[must_use]
    pub fn empty() -> Self {
        Self {
            surfaces: BTreeMap::new(),
            last_device: None,
            imported: BTreeMap::new(),
            features: wgpu::Features::empty(),
        }
    }

    /// Builder helper registering a named [`NativeSurface`] (e.g. `"popup"` or `"tab-2"`).
    #[must_use]
    pub fn with_surface(mut self, name: impl Into<String>, surface: NativeSurface) -> Self {
        self.register_surface(name, surface);
        self
    }

    /// Requests additional `wgpu::Features` on the compositor device.
    #[must_use]
    pub fn with_features(mut self, features: wgpu::Features) -> Self {
        self.features = features;
        self
    }

    /// Registers or replaces a named [`NativeSurface`].
    pub fn register_surface(&mut self, name: impl Into<String>, surface: NativeSurface) {
        let key = name.into();
        self.imported.remove(&key);
        self.surfaces.insert(key, surface);
    }

    /// Removes a previously registered surface and drops its cached import.
    pub fn unregister_surface(&mut self, name: &str) -> bool {
        self.imported.remove(name);
        self.surfaces.remove(name).is_some()
    }

    /// Lists currently registered surface keys.
    #[must_use]
    pub fn surface_names(&self) -> Vec<&str> {
        self.surfaces.keys().map(String::as_str).collect()
    }

    /// Returns the most recently imported primary surface texture, if available.
    #[must_use]
    pub fn last_imported(&self) -> Option<&ImportedSurface> {
        self.imported.get(PRIMARY_SURFACE_KEY)
    }

    /// Returns the most recently imported texture for `name`, if available.
    #[must_use]
    pub fn imported(&self, name: &str) -> Option<&ImportedSurface> {
        self.imported.get(name)
    }
}

impl<S: 'static> Compositor<S> for CefRuneCompositor {
    fn features(&self) -> wgpu::Features {
        self.features
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let key = f.device_key();
        if self.last_device != Some(key) {
            self.imported.clear();
            self.last_device = Some(key);
        }
        for (name, surface) in &self.surfaces {
            match f.surface_texture(surface) {
                Ok(Some(imported)) => {
                    self.imported.insert(name.clone(), imported);
                }
                Ok(None) | Err(_) => {
                    self.imported.remove(name);
                }
            }
        }
        f.draw_ui();
    }

    fn release_gpu(&mut self) {
        self.last_device = None;
        self.imported.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_registers_and_unregisters_named_surfaces() {
        let mut comp = CefRuneCompositor::new(NativeSurface::new())
            .with_surface("popup", NativeSurface::new());
        assert_eq!(comp.surface_names(), vec!["popup", "primary"]);
        assert!(comp.last_imported().is_none());
        assert!(comp.imported("popup").is_none());
        assert!(comp.unregister_surface("popup"));
        assert_eq!(comp.surface_names(), vec!["primary"]);
    }
}
