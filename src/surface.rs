//! Rune `NativeSurface` target over `cef_rs_ui::SurfaceTarget`.
//!
//! Supports both CPU software BGRA uploads (`NativeSurface::push_bytes`) and
//! zero-copy D3D11→D3D12 shared textures with named fences
//! (`NativeSurface::push_shared`).

use std::{num::NonZeroUsize, sync::Arc};

use cef_rs_core::contracts::RenderPreference;
use cef_rs_core::ports::{D3d12NamedExport, FramePayload, OwnedFrame, PixelFormat};
use cef_rs_ui::{SurfaceBounds, SurfaceTarget};
use raw_window_handle::RawWindowHandle;
use rune_media::native_surface::{ByteFrame, ColorInfo, Format, NativeSurface, windows};

/// Returns the active D3D12 adapter LUID from Rune's initialized window GPU,
/// if available (`CpuFirst::Off` / GPU mode).
#[must_use]
pub fn adapter_luid() -> Option<(i32, u32)> {
    windows::adapter_luid()
}

/// Extracts the Win32 `HWND` from a [`rune::WindowHandle`], if present.
#[must_use]
pub fn window_hwnd(window: &rune::WindowHandle) -> Option<NonZeroUsize> {
    window
        .with_raw_handle(|raw| match raw.as_raw() {
            RawWindowHandle::Win32(win32) => NonZeroUsize::new(win32.hwnd.get() as usize),
            _ => None,
        })
        .ok()
        .flatten()
}

/// Snapshot of surface presentation counters and last observed backend/error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuneSurfaceStats {
    pub gpu_frames_pushed: u64,
    pub gpu_acquire_fences_attached: u64,
    pub software_frames_pushed: u64,
    pub popup_frames_pushed: u64,
    pub observed_backend: Option<RenderPreference>,
    pub last_error: Option<String>,
    pub popup_visible: bool,
    pub popup_bounds: Option<SurfaceBounds>,
    pub view_size: Option<(u32, u32)>,
}

/// Bridges CEF `SurfacePipeline` frames into view and popup [`NativeSurface`]s.
pub struct RuneSurfaceTarget {
    view_surface: NativeSurface,
    popup_surface: NativeSurface,
    last_view_submitted: u64,
    last_popup_submitted: u64,
    last_view_export: Option<D3d12NamedExport>,
    last_popup_export: Option<D3d12NamedExport>,
    last_view_frame: Option<Arc<OwnedFrame>>,
    stats: RuneSurfaceStats,
}

impl Default for RuneSurfaceTarget {
    fn default() -> Self {
        Self::new()
    }
}

impl RuneSurfaceTarget {
    #[must_use]
    pub fn new() -> Self {
        Self {
            view_surface: NativeSurface::new(),
            popup_surface: NativeSurface::new(),
            last_view_submitted: 0,
            last_popup_submitted: 0,
            last_view_export: None,
            last_popup_export: None,
            last_view_frame: None,
            stats: RuneSurfaceStats::default(),
        }
    }

    #[must_use]
    pub fn last_view_frame(&self) -> Option<Arc<OwnedFrame>> {
        self.last_view_frame.clone()
    }

    #[must_use]
    pub fn view_surface(&self) -> &NativeSurface {
        &self.view_surface
    }

    #[must_use]
    pub fn popup_surface(&self) -> &NativeSurface {
        &self.popup_surface
    }

    pub fn bind_waker(&self, waker: rune::Waker) {
        self.view_surface.set_waker(waker.clone());
        self.popup_surface.set_waker(waker);
    }

    #[must_use]
    pub fn stats(&self) -> RuneSurfaceStats {
        let mut stats = self.stats.clone();
        if stats.last_error.is_none() {
            stats.last_error = self
                .view_surface
                .last_error()
                .or_else(|| self.popup_surface.last_error());
        }
        stats
    }

    /// Clears the view surface and releases any unsubmitted D3D12 named-fence
    /// gate held on the previous frame.
    pub fn clear_view(&mut self) {
        Self::clear_unsubmitted_export(
            &self.view_surface,
            &mut self.last_view_submitted,
            &mut self.last_view_export,
        );
        self.view_surface.clear();
        self.last_view_frame = None;
        self.stats.view_size = None;
    }

    fn clear_unsubmitted_export(
        surface: &NativeSurface,
        last_submitted: &mut u64,
        last_export: &mut Option<D3d12NamedExport>,
    ) {
        let submitted_now = surface.counts().0;
        if let Some(prev) = last_export.take()
            && submitted_now == *last_submitted
        {
            prev.clear_if_unsubmitted();
        }
        *last_submitted = submitted_now;
    }

    fn push_frame_to_surface(
        surface: &NativeSurface,
        last_submitted: &mut u64,
        last_export: &mut Option<D3d12NamedExport>,
        frame: &Arc<OwnedFrame>,
    ) -> Result<(RenderPreference, (u32, u32), bool), String> {
        Self::clear_unsubmitted_export(surface, last_submitted, last_export);
        let submitted_before = surface.counts().0;
        let frame_id = frame.info.sequence;

        match &frame.payload {
            FramePayload::GpuSharedTexture(gpu) => {
                let Some(named) = gpu.named_export.as_ref() else {
                    return Err(
                        "GPU shared texture missing D3d12NamedExport metadata (enable SharedTextureExportMode::D3d12NamedFence)"
                            .to_owned(),
                    );
                };
                named.note_pushed();
                let mut shared = windows::SharedTexture::named(
                    named.texture_name.as_ref(),
                    gpu.width,
                    gpu.height,
                )
                .release_fence(named.release_fence_name.as_ref(), named.release_fence_value);
                let mut attached_acquire = false;
                if let Some(acq_name) = named.acquire_fence_name.as_ref()
                    && named.acquire_fence_value > 0
                {
                    shared = shared.acquire_fence(acq_name.as_ref(), named.acquire_fence_value);
                    attached_acquire = true;
                }
                if let Err(err) = surface.push_shared(shared, frame_id) {
                    named.clear_if_unsubmitted();
                    return Err(err);
                }
                *last_submitted = submitted_before;
                *last_export = Some(named.clone());
                Ok((
                    RenderPreference::D3d11Required,
                    (gpu.width, gpu.height),
                    attached_acquire,
                ))
            }
            FramePayload::CpuBgra {
                buffer,
                width,
                height,
                format,
            } => {
                if *format != PixelFormat::PremultipliedBgra8 {
                    return Err(format!("unsupported pixel format {format:?}"));
                }
                let expected = (*width as usize)
                    .checked_mul(*height as usize)
                    .and_then(|px| px.checked_mul(4))
                    .ok_or_else(|| "CPU frame dimensions overflow".to_owned())?;
                let bytes = buffer.as_slice();
                if bytes.len() < expected {
                    return Err(format!(
                        "CPU frame buffer truncated: got {} expected at least {}",
                        bytes.len(),
                        expected
                    ));
                }
                let byte_frame = ByteFrame {
                    width: *width,
                    height: *height,
                    format: Format::Bgra,
                    color: ColorInfo::default(),
                    planes: [bytes[..expected].to_vec(), Vec::new()],
                };
                surface.push_bytes(byte_frame, frame_id)?;
                *last_submitted = submitted_before;
                Ok((RenderPreference::SoftwareRequired, (*width, *height), false))
            }
        }
    }
}

impl SurfaceTarget for RuneSurfaceTarget {
    type Error = String;

    fn present_view(&mut self, frame: Arc<OwnedFrame>) -> Result<(), Self::Error> {
        match Self::push_frame_to_surface(
            &self.view_surface,
            &mut self.last_view_submitted,
            &mut self.last_view_export,
            &frame,
        ) {
            Ok((backend, size, attached_acquire)) => {
                self.last_view_frame = Some(frame);
                self.stats.view_size = Some(size);
                self.stats.observed_backend = Some(backend);
                match backend {
                    RenderPreference::D3d11Required => {
                        self.stats.gpu_frames_pushed =
                            self.stats.gpu_frames_pushed.saturating_add(1);
                        if attached_acquire {
                            self.stats.gpu_acquire_fences_attached =
                                self.stats.gpu_acquire_fences_attached.saturating_add(1);
                        }
                    }
                    RenderPreference::SoftwareRequired | RenderPreference::Auto => {
                        self.stats.software_frames_pushed =
                            self.stats.software_frames_pushed.saturating_add(1);
                    }
                }
                Ok(())
            }
            Err(err) => {
                self.stats.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    fn present_popup(
        &mut self,
        bounds: SurfaceBounds,
        frame: Arc<OwnedFrame>,
    ) -> Result<(), Self::Error> {
        match Self::push_frame_to_surface(
            &self.popup_surface,
            &mut self.last_popup_submitted,
            &mut self.last_popup_export,
            &frame,
        ) {
            Ok(_) => {
                self.stats.popup_visible = true;
                self.stats.popup_bounds = Some(bounds);
                self.stats.popup_frames_pushed = self.stats.popup_frames_pushed.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.stats.last_error = Some(err.clone());
                Err(err)
            }
        }
    }

    fn hide_popup(&mut self) -> Result<(), Self::Error> {
        Self::clear_unsubmitted_export(
            &self.popup_surface,
            &mut self.last_popup_submitted,
            &mut self.last_popup_export,
        );
        self.popup_surface.clear();
        self.stats.popup_visible = false;
        self.stats.popup_bounds = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cef_rs_core::{
        contracts::{BrowserId, RuntimeGeneration},
        frame_budget::FrameBudget,
        ports::{
            FrameInfo, GpuSharedTextureFrame, SharedTextureSlotTracker, SurfaceKind, TextureFormat,
        },
    };
    use std::sync::atomic::AtomicU64;

    fn test_browser_id() -> BrowserId {
        BrowserId::new(RuntimeGeneration::new(1), 1)
    }

    fn test_cpu_frame(sequence: u64, width: u32, height: u32) -> Arc<OwnedFrame> {
        let budget = FrameBudget::new(16 * 1024 * 1024);
        let mut buf = budget
            .allocate((width * height * 4) as usize)
            .expect("budgeted frame bytes fit limit");
        buf.as_mut_slice().fill(0x7f);
        let budgeted = buf.freeze();
        Arc::new(OwnedFrame::from_cpu_pixels(
            FrameInfo {
                browser: test_browser_id(),
                surface: SurfaceKind::View,
                surface_generation: 1,
                sequence,
                width,
                height,
                format: PixelFormat::PremultipliedBgra8,
            },
            budgeted,
        ))
    }

    #[test]
    fn push_bytes_updates_software_stats_and_clears_previous_unsubmitted_export() {
        let mut target = RuneSurfaceTarget::new();
        let pushed_val = Arc::new(AtomicU64::new(0));
        let export = D3d12NamedExport::new(
            Arc::from("Local\\test-tex"),
            Arc::from("Local\\test-fence"),
            7,
            Some((0, 1)),
            Arc::clone(&pushed_val),
        );
        export.note_pushed();
        assert_eq!(pushed_val.load(std::sync::atomic::Ordering::Acquire), 7);
        target.last_view_export = Some(export);
        target.last_view_submitted = target.view_surface.counts().0;

        target
            .present_view(test_cpu_frame(1, 4, 4))
            .expect("present CPU frame");

        // Because the previous GPU export was never submitted to D3D12 (counts.0 unchanged),
        // replacing it cleared pushed_release_value back to 0.
        assert_eq!(pushed_val.load(std::sync::atomic::Ordering::Acquire), 0);
        let stats = target.stats();
        assert_eq!(stats.software_frames_pushed, 1);
        assert_eq!(stats.gpu_frames_pushed, 0);
        assert_eq!(
            stats.observed_backend,
            Some(RenderPreference::SoftwareRequired)
        );
        assert_eq!(stats.view_size, Some((4, 4)));
    }

    #[test]
    fn clear_view_and_hide_popup_reset_unsubmitted_export() {
        let mut target = RuneSurfaceTarget::new();
        let view_val = Arc::new(AtomicU64::new(12));
        let popup_val = Arc::new(AtomicU64::new(19));

        target.last_view_submitted = target.view_surface.counts().0;
        target.last_view_export = Some(D3d12NamedExport::new(
            Arc::from("Local\\view"),
            Arc::from("Local\\fence"),
            12,
            None,
            Arc::clone(&view_val),
        ));
        target.last_popup_submitted = target.popup_surface.counts().0;
        target.last_popup_export = Some(D3d12NamedExport::new(
            Arc::from("Local\\popup"),
            Arc::from("Local\\fence"),
            19,
            None,
            Arc::clone(&popup_val),
        ));

        target.clear_view();
        target.hide_popup().expect("hide popup");

        assert_eq!(view_val.load(std::sync::atomic::Ordering::Acquire), 0);
        assert_eq!(popup_val.load(std::sync::atomic::Ordering::Acquire), 0);
        assert!(!target.stats().popup_visible);
    }

    #[test]
    fn gpu_frame_without_named_export_returns_descriptive_error() {
        let mut target = RuneSurfaceTarget::new();
        let tracker = Arc::new(SharedTextureSlotTracker::new());
        let lease = tracker.lease(0);
        let frame = Arc::new(OwnedFrame {
            info: FrameInfo {
                browser: test_browser_id(),
                surface: SurfaceKind::View,
                surface_generation: 1,
                sequence: 1,
                width: 8,
                height: 8,
                format: PixelFormat::PremultipliedBgra8,
            },
            payload: FramePayload::GpuSharedTexture(GpuSharedTextureFrame {
                pool_id: 1,
                shared_handle: 0,
                is_nt_handle: true,
                keyed_mutex_key: None,
                named_export: None,
                width: 8,
                height: 8,
                format: TextureFormat::Bgra8888,
                frame_seq: 1,
                slot_index: 0,
                generation: 1,
                resource_keepalive: std::sync::Weak::new(),
                handle_owner: Arc::new(()),
                lease,
            }),
        });
        let err = target
            .present_view(frame)
            .expect_err("requires named export");
        assert!(err.contains("D3d12NamedExport"));
        assert!(target.stats().last_error.is_some());
    }

    #[test]
    fn named_export_with_acquire_fence_preserves_fence_name_and_value() {
        let pushed_val = Arc::new(AtomicU64::new(0));
        let export = D3d12NamedExport::new(
            Arc::from("Local\\test-tex"),
            Arc::from("Local\\test-rel"),
            5,
            Some((0, 1)),
            pushed_val,
        )
        .with_acquire_fence(Arc::from("Local\\test-acq"), 42);
        assert_eq!(
            export.acquire_fence_name.as_deref(),
            Some("Local\\test-acq")
        );
        assert_eq!(export.acquire_fence_value, 42);
    }
}
