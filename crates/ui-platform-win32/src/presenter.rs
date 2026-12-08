//! The swap chain and the scene that fills it: the engine's [`SceneTarget`] on Windows.

use std::sync::{
    Arc, Mutex, Weak as ArcWeak,
    atomic::{AtomicU64, Ordering},
};

use ui_core::Damage;
use ui_core::foundation::colour::{
    Chromaticities, Destination, Domain, OutputEncoding, ToneMapping, WhiteAdaptation,
    gamut_matrix_adapted,
};
use ui_core::render::draw::{CompositionList, DrawList, ExternalVisualId};
use ui_gpu_d3d11::D3d11Device;
use ui_gpu_scene::{AtlasUpload, CanvasUpload, Device, GpuRenderer, RenderTarget, TargetId};
use ui_platform::present::{CanvasFrame, PresentStats, SceneTarget};
use ui_platform::text_pass::TextPass;
use ui_platform::window::ColourPolicy;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionEffectGroup, IDCompositionTarget,
    IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709,
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGIOutput, IDXGISwapChain1,
    IDXGISwapChain2, IDXGISwapChain3,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};
use windows::core::Interface as _;
use windows_numerics::Matrix3x2;

use crate::WindowError;
use crate::outputs::HdrOutput;
use crate::render::HeldAtlases;
use crate::window::Win32Window;

/// Buffers the flip model needs to overlap the next frame with the one on screen.
const BUFFERS: u32 = 2;

/// A window's swap chain and the renderer that fills it.
///
/// The painter draws into a target of its own and the frame is copied into the back buffer.
/// D3D11 hides a flip chain's rotation: buffer 0 is always the buffer to draw into, even
/// though its storage changes with every `Present`. A persistent target keeps the painter's
/// damage bands honest — they assume the target they hand over holds the previous frame —
/// and the copy writes every pixel, so a discarded back buffer never shows through.
pub struct Win32Presenter {
    frame_gate: ui_platform::present::FrameGate,
    production_ready: bool,
    window: isize,
    device: D3d11Device,
    renderer: GpuRenderer,
    chain: IDXGISwapChain1,
    /// The flags the chain was opened with: `ResizeBuffers` must repeat them exactly, and
    /// the waitable one cannot be added later.
    chain_flags: u32,
    format: DXGI_FORMAT,
    /// The output the chain declares HDR for, with how that light is encoded; `None` on an
    /// 8-bit SDR surface.
    hdr: Option<(HdrOutput, OutputEncoding)>,
    /// Held for the life of the surface: composed frames stop showing when it drops.
    composition: Composition,
    /// The chain's frame-latency event, when the driver gave it one: the handle turns
    /// "this chain can take a frame now" into something a thread can wait on.
    latency: Option<HANDLE>,
    /// The back buffer as a target; released before the chain resizes.
    buffer: TargetId,
    /// The persistent target the painter draws into.
    frame: TargetId,
    /// Logical-to-physical factor used for native visual placement.
    composition_scale: f32,
    /// Surface extent in physical pixels, also the frame target's.
    size: (u32, u32),
    /// Set for the next frame: read the back buffer before presenting it.
    capture: bool,
    /// The last captured frame, top-down RGBA8.
    captured: Option<Vec<u8>>,
    /// The version of each atlas page this renderer holds; `None` until one lands.
    atlas_version: Option<u64>,
    color_atlas_version: Option<u64>,
    /// Frames presented since the loop last read the count.
    presented: u32,
}

impl Drop for Win32Presenter {
    fn drop(&mut self) {
        // DXGI hands this handle to whoever asks; the chain keeps the object it waits on, so
        // an unclosed handle is a surface's worth of leak with nothing else holding it.
        if let Some(handle) = self.latency.take() {
            // SAFETY: the handle is this presenter's own, and nothing waits on it any more.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

impl Win32Presenter {
    /// Build the device and open a swap chain on `window`, paced by its own presents.
    ///
    /// Callers that drive a loop themselves use this; the session hands the same work to a
    /// render thread through [`open_raw`](Self::open_raw).
    pub fn new(window: &Win32Window) -> Result<Self, WindowError> {
        let size = window.client_size();
        if size.0 == 0 || size.1 == 0 {
            return Err(WindowError::Win32(String::from(
                "the window has no client area to present into",
            )));
        }
        let mut presenter =
            Self::open_raw(window.visual_hwnd(), size, window.alpha(), window.colour())?;
        presenter.composition_scale = window.scale().max(f32::EPSILON);
        Ok(presenter)
    }

    /// Build the device and open a swap chain on a raw window handle.
    ///
    /// Nothing here touches the window, so this is what runs on the GPU thread; the
    /// window must outlive the presenter. The caller decides how the frame is paced, so
    /// this type holds no pacing policy of its own.
    pub(crate) fn open_raw(
        hwnd: HWND,
        size: (u32, u32),
        alpha: Alpha,
        colour: ColourPolicy,
    ) -> Result<Self, WindowError> {
        let external_visuals = ExternalVisualHost::default();
        Self::open_raw_with_visuals(hwnd, size, alpha, colour, external_visuals)
    }

    pub(crate) fn open_raw_with_visuals(
        hwnd: HWND,
        size: (u32, u32),
        alpha: Alpha,
        colour: ColourPolicy,
        external_visuals: ExternalVisualHost,
    ) -> Result<Self, WindowError> {
        if size.0 == 0 || size.1 == 0 {
            return Err(WindowError::Win32(String::from(
                "the window has no client area to present into",
            )));
        }
        log::debug!("ui-platform-win32: creating the D3D11 device");
        let mut device = D3d11Device::new()
            .map_err(|error| WindowError::Gpu(format!("D3D11 device: {error}")))?;
        log::debug!("ui-platform-win32: creating the GPU renderer");
        let mut renderer = GpuRenderer::new(&mut device)
            .map_err(|error| WindowError::Gpu(format!("renderer: {error}")))?;
        log::debug!("ui-platform-win32: creating the composition chain");
        let opened = open_chain(
            device.raw_device(),
            hwnd,
            size,
            alpha,
            colour,
            external_visuals.clone(),
        )?;
        log::debug!("ui-platform-win32: the composition chain is open");
        // One frame in flight: a present waits at the next blank, and a second queued frame
        // would only add a display of latency to every frame after it. The same event is what
        // lets one thread present several chains without blocking on any single one.
        let mut latency = None;
        if let (true, Ok(chain2)) = (opened.waitable, opened.chain.cast::<IDXGISwapChain2>()) {
            // A latency the chain refuses is not fatal: it only leaves the default in place.
            let _ = unsafe { chain2.SetMaximumFrameLatency(1) };
            let handle = unsafe { chain2.GetFrameLatencyWaitableObject() };
            if !handle.is_invalid() {
                latency = Some(handle);
            }
        }
        // Before the frame target exists: its format follows the destination.
        if let Some((output, encoding)) = opened.hdr {
            aim_at_hdr(&mut renderer, output, encoding);
        }
        let chain_flags = if opened.waitable {
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
        } else {
            0
        };
        let mut this = Self {
            frame_gate: ui_platform::present::FrameGate::default(),
            production_ready: false,
            window: hwnd.0 as isize,
            device,
            renderer,
            chain: opened.chain,
            chain_flags,
            format: opened.format,
            hdr: opened.hdr,
            composition: opened.composition,
            latency,
            buffer: TargetId(0),
            frame: TargetId(0),
            composition_scale: 1.0,
            size,
            capture: false,
            captured: None,
            atlas_version: None,
            color_atlas_version: None,
            presented: 0,
        };
        log::debug!("ui-platform-win32: allocating presentation targets");
        this.allocate_targets()?;
        log::debug!("ui-platform-win32: presentation targets are ready");
        Ok(this)
    }

    /// Follow a new client extent and DPI scale; a no-op when neither changed.
    pub fn resize(&mut self, size: (u32, u32), scale: f32) -> Result<(), WindowError> {
        self.composition_scale = scale.max(f32::EPSILON);
        self.renderer.set_scale(scale);
        if size.0 == 0 || size.1 == 0 || size == self.size {
            return Ok(());
        }
        // Every reference to the old back buffer has to go before DXGI will resize, including
        // the one the command stream may still hold.
        self.device.finish();
        self.device.bind_target(None);
        self.device.release_target(self.buffer);
        self.buffer = TargetId(0);
        unsafe {
            self.chain.ResizeBuffers(
                BUFFERS,
                size.0,
                size.1,
                self.format,
                DXGI_SWAP_CHAIN_FLAG(self.chain_flags as i32),
            )
        }
        .map_err(|error| WindowError::Gpu(format!("ResizeBuffers: {error}")))?;
        self.size = size;
        self.captured = None;
        self.allocate_targets()
    }

    /// Surface extent in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The HDR the swap chain declares; `None` when it presents an SDR surface.
    pub fn hdr(&self) -> Option<HdrOutput> {
        self.hdr.map(|(output, _)| output)
    }

    /// How the chain encodes linear light, which decides what its buffer holds.
    pub fn hdr_encoding(&self) -> Option<OutputEncoding> {
        self.hdr.map(|(_, encoding)| encoding)
    }

    /// The scene renderer, for knobs only the scene knows about such as supersampling.
    pub fn renderer_mut(&mut self) -> &mut GpuRenderer {
        &mut self.renderer
    }

    /// The event that says the chain can take another frame, when the driver gave one.
    ///
    /// A presenter that waits on this and then presents with no interval never blocks in
    /// `Present`, so one thread can keep several windows' chains going without holding any
    /// of them behind another's blank.
    pub(crate) fn latency_event(&self) -> Option<HANDLE> {
        self.latency
    }

    /// Why the device behind this surface went away, `None` while it still draws.
    ///
    /// Every later call on a removed device fails the same way, so a surface that sees a
    /// GPU error asks this to tell a refused call from a device that has to be rebuilt.
    pub fn device_loss(&self) -> Option<String> {
        self.device.removal_reason()
    }

    /// Drain the GPU: every command submitted so far has finished when this returns.
    pub fn finish(&mut self) {
        self.device.finish();
    }

    /// Frames presented since the last call.
    pub fn take_presented(&mut self) -> u32 {
        std::mem::take(&mut self.presented)
    }

    /// Write the last composited frame as a PPM, top-down RGBA8 sampled into RGB.
    ///
    /// The frame target keeps the scene after the copy into the back buffer, so this works
    /// without asking the next present to capture anything.
    pub fn dump_frame_ppm(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.device.finish();
        let pixels = self
            .device
            .read_pixels(self.frame, self.size.0, self.size.1);
        write_ppm(path, self.size, &pixels)
    }

    /// Ask the next `present_scene` to read the back buffer back before presenting it.
    pub fn capture_next_frame(&mut self) {
        self.capture = true;
    }

    /// The frame captured by the last `present_scene`, top-down RGBA8.
    pub fn take_capture(&mut self) -> Option<Vec<u8>> {
        self.captured.take()
    }

    /// Adopt the back buffer and give the frame target its storage.
    fn allocate_targets(&mut self) -> Result<(), WindowError> {
        let texture: ID3D11Texture2D = unsafe { self.chain.GetBuffer(0) }
            .map_err(|error| WindowError::Gpu(format!("GetBuffer: {error}")))?;
        let (width, height, format) = (self.size.0, self.size.1, self.format);
        self.buffer = if self.buffer.0 == 0 {
            self.device
                .adopt_target(&texture, width, height, format)
                .map_err(|error| WindowError::Gpu(format!("adopt back buffer: {error}")))?
        } else {
            self.device
                .retarget(self.buffer, &texture, width, height, format)
                .map_err(|error| WindowError::Gpu(format!("retarget: {error}")))?;
            self.buffer
        };
        let format = self.renderer.frame_format();
        if self.frame.0 == 0 {
            let (target, _sampled) = self
                .device
                .create_target(self.size.0, self.size.1, format)
                .map_err(|error| WindowError::Gpu(format!("frame target: {error}")))?;
            self.frame = target;
        } else {
            self.device
                .resize_target(self.frame, self.size.0, self.size.1, format);
        }
        Ok(())
    }

    /// Upload the glyph atlases if the text pass changed them.
    fn sync_atlas(&mut self, pass: &TextPass) -> Result<(), WindowError> {
        if Some(pass.version()) != self.atlas_version {
            let (width, height) = pass.dimensions();
            self.renderer
                .set_atlas(
                    &mut self.device,
                    AtlasUpload {
                        width,
                        height,
                        data: pass.atlas().to_vec(),
                    },
                )
                .map_err(|error| WindowError::Gpu(format!("atlas upload: {error}")))?;
            // Only an upload that landed is a page this renderer holds.
            self.atlas_version = Some(pass.version());
        }
        // The colour page is tracked separately: a new text glyph must not re-upload it.
        if Some(pass.color_version()) != self.color_atlas_version {
            if !pass.color_atlas().is_empty() {
                let (width, height) = pass.color_dimensions();
                self.renderer
                    .set_color_atlas(
                        &mut self.device,
                        AtlasUpload {
                            width,
                            height,
                            data: pass.color_atlas().to_vec(),
                        },
                    )
                    .map_err(|error| WindowError::Gpu(format!("colour atlas upload: {error}")))?;
            }
            self.color_atlas_version = Some(pass.color_version());
        }
        Ok(())
    }
}

impl SceneTarget for Win32Presenter {
    fn acquire_frame(&mut self) -> Option<ui_platform::present::FramePermit> {
        let window = HWND(self.window as *mut core::ffi::c_void);
        let mut rect = RECT::default();
        if !unsafe { IsWindow(Some(window)) }.as_bool() || unsafe { IsIconic(window) }.as_bool() {
            return None;
        }
        if let Err(error) = unsafe { GetClientRect(window, &mut rect) } {
            log::error!("ui-platform-win32: the presentation extent is unavailable: {error}");
            return None;
        }
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        if !self.production_ready {
            self.production_ready = self
                .latency
                .is_none_or(|handle| (unsafe { WaitForSingleObject(handle, 0) }) == WAIT_OBJECT_0);
        }
        self.frame_gate
            .acquire(self.production_ready && self.size.0 > 0 && self.size.1 > 0)
    }
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn present_scene(
        &mut self,
        scene: &DrawList,
        text: &TextPass,
        damage: &Damage,
        canvases: &[CanvasFrame],
    ) -> Result<PresentStats, String> {
        self.sync_atlas(text).map_err(|error| error.to_string())?;
        // A caller that drives this itself pays the blank here; the GPU thread passes its own.
        self.present_uploads(scene, damage, canvases, None, None, 1)
    }

    fn present_scene_with_compositions(
        &mut self,
        scene: &DrawList,
        text: &TextPass,
        damage: &Damage,
        canvases: &[CanvasFrame],
        compositions: &CompositionList,
    ) -> Result<PresentStats, String> {
        self.sync_atlas(text).map_err(|error| error.to_string())?;
        self.present_uploads_with_compositions(scene, damage, canvases, None, None, 1, compositions)
    }
}

/// A glyph atlas the loop copied out of its text pass for the render thread.
///
/// The text pass itself belongs to the loop — it is `Rc`-based, shaped per frame, and never
/// leaves the thread that owns the app — so a frame crossing to the renderer carries the
/// bytes and the version they identify instead.
pub(crate) struct AtlasUpdate {
    pub version: u64,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Win32Presenter {
    /// Render and present a frame whose atlases are already on the loop's side.
    ///
    /// `atlas` and `color_atlas` are present only when the loop found the renderer holds
    /// another version; a rebuilt device holds none, so it is owed both again.
    pub(crate) fn present_uploads(
        &mut self,
        scene: &DrawList,
        damage: &Damage,
        canvases: &[CanvasFrame],
        atlas: Option<AtlasUpdate>,
        color_atlas: Option<AtlasUpdate>,
        interval: u32,
    ) -> Result<PresentStats, String> {
        self.present_uploads_with_compositions(
            scene,
            damage,
            canvases,
            atlas,
            color_atlas,
            interval,
            &CompositionList::default(),
        )
    }

    pub(crate) fn present_uploads_with_compositions(
        &mut self,
        scene: &DrawList,
        damage: &Damage,
        canvases: &[CanvasFrame],
        atlas: Option<AtlasUpdate>,
        color_atlas: Option<AtlasUpdate>,
        interval: u32,
        compositions: &CompositionList,
    ) -> Result<PresentStats, String> {
        if let Some(atlas) = atlas {
            self.renderer
                .set_atlas(
                    &mut self.device,
                    AtlasUpload {
                        width: atlas.width,
                        height: atlas.height,
                        data: atlas.data,
                    },
                )
                .map_err(|error| format!("atlas upload: {error}"))?;
            // Only an upload that landed is a page this renderer holds.
            self.atlas_version = Some(atlas.version);
        }
        if let Some(atlas) = color_atlas {
            // An empty page is nothing to upload: the update acknowledges a version, so the
            // loop stops offering it every frame.
            if !atlas.data.is_empty() {
                self.renderer
                    .set_color_atlas(
                        &mut self.device,
                        AtlasUpload {
                            width: atlas.width,
                            height: atlas.height,
                            data: atlas.data,
                        },
                    )
                    .map_err(|error| format!("colour atlas upload: {error}"))?;
            }
            self.color_atlas_version = Some(atlas.version);
        }
        let uploads: Vec<CanvasUpload<'_>> = canvases
            .iter()
            .map(|canvas| CanvasUpload {
                id: canvas.id,
                size: canvas.size,
                list: canvas.changed.then_some(&canvas.list),
            })
            .collect();
        let frame = Frame {
            target: self.frame,
            size: self.size,
        };
        let stats = self
            .renderer
            .render_frame_with_canvases(&mut self.device, &frame, scene, damage, &[], &uploads)
            .map_err(|error| format!("render: {error}"))?;
        self.device
            .present_copy(self.frame, self.buffer)
            .map_err(|error| format!("present copy: {error}"))?;
        // Before `Present`: D3D11 remaps buffer 0 to the next storage as it flips, so the
        // frame about to be shown is only readable right here.
        if self.capture {
            self.capture = false;
            self.captured = Some(
                self.device
                    .read_pixels(self.buffer, self.size.0, self.size.1),
            );
        }
        // The interval is the caller's: a chain waited on its latency event takes the frame
        // with no interval and does not block, which is what lets one thread present several
        // windows; a caller that drives its own window passes 1 and pays the blank here.
        unsafe { self.chain.Present(interval, DXGI_PRESENT(0)) }
            .ok()
            .map_err(|error| format!("Present: {error}"))?;
        self.composition
            .synchronize(compositions, self.composition_scale)
            .map_err(|error| format!("DirectComposition: {error}"))?;
        self.composition
            .commit()
            .map_err(|error| format!("DirectComposition commit: {error}"))?;
        self.production_ready = false;
        if self.presented == 0 {
            // The window is on screen; the programs it did not draw compile from here, so the
            // one that first draws glass does not wait for it.
            ui_gpu_d3d11::precompile_remaining();
        }
        self.presented += 1;
        Ok(PresentStats {
            draw_calls: stats.draw_calls,
            band: stats.band,
        })
    }

    /// The pages this renderer holds, for the loop to compare the text pass against.
    pub(crate) fn held_atlases(&self) -> HeldAtlases {
        HeldAtlases {
            text: self.atlas_version,
            color: self.color_atlas_version,
        }
    }
}

/// The persistent target's extent, as the renderer asks for it.
struct Frame {
    target: TargetId,
    size: (u32, u32),
}

impl RenderTarget for Frame {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn target_id(&self) -> TargetId {
        self.target
    }
}

/// Whether the desktop may show through a surface's frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    /// The frame fills the window; whatever alpha it leaves is ignored.
    Opaque,
    /// Premultiplied: the frame's own alpha shows the desktop through the window.
    Premultiplied,
}

/// A window's chain, and the visual the compositor shows it through.
struct Chain {
    chain: IDXGISwapChain1,
    format: DXGI_FORMAT,
    hdr: Option<(HdrOutput, OutputEncoding)>,
    composition: Composition,
    /// Whether the chain was opened with a frame-latency waitable object.
    waitable: bool,
}

/// The window-scoped attachment point for provider-owned composition visuals.
///
/// Providers retain an [`ExternalVisualTarget`], hand its DComp visual to their native
/// controller, and attach it once the controller accepts it.
#[derive(Clone, Default)]
pub(crate) struct ExternalVisualHost {
    inner: Arc<ExternalVisualHostInner>,
}

#[derive(Clone)]
pub(crate) struct WeakExternalVisualHost(ArcWeak<ExternalVisualHostInner>);

struct ExternalVisualHostInner {
    window: Mutex<Option<isize>>,
    device: Mutex<Option<CompositionDevice>>,
    visuals: Mutex<
        ui_core::foundation::collections::FastMap<ExternalVisualId, RegisteredExternalVisual>,
    >,
    next_visual: AtomicU64,
    next_generation: AtomicU64,
}

impl Default for ExternalVisualHostInner {
    fn default() -> Self {
        Self {
            window: Mutex::new(None),
            device: Mutex::new(None),
            visuals: Mutex::new(Default::default()),
            next_visual: AtomicU64::new(0),
            // Zero means a new placeholder has not attached anything yet.
            next_generation: AtomicU64::new(1),
        }
    }
}

struct RegisteredExternalVisual {
    generation: u64,
    visual: Option<CompositionVisual>,
}

struct CompositionDevice(IDCompositionDevice);

impl Clone for CompositionDevice {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// DirectComposition explicitly supports calls from multiple threads; these interfaces have
// no standard COM proxy, so an agile reference is the wrong transport.
unsafe impl Send for CompositionDevice {}

struct CompositionVisual(IDCompositionVisual);

impl Clone for CompositionVisual {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// The same threading contract applies to visuals created by a DirectComposition device.
unsafe impl Send for CompositionVisual {}

/// A provider-owned visual identity and the DComp object a native controller fills.
pub(crate) struct ExternalVisualTarget {
    id: ExternalVisualId,
    visual: IDCompositionVisual,
    host: ExternalVisualHost,
    attached: bool,
}

impl ExternalVisualHost {
    pub(crate) fn downgrade(&self) -> WeakExternalVisualHost {
        WeakExternalVisualHost(Arc::downgrade(&self.inner))
    }

    pub(crate) fn install(
        &self,
        window: HWND,
        device: &IDCompositionDevice,
    ) -> windows::core::Result<()> {
        *self
            .inner
            .window
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(window.0 as isize);
        *self
            .inner
            .device
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(CompositionDevice(device.clone()));
        // DirectComposition accepts visuals from a prior device in a new tree, so a device
        // rebuild does not invalidate them.
        Ok(())
    }

    pub(crate) fn window(&self) -> Option<HWND> {
        self.inner
            .window
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .map(|window| HWND(window as *mut core::ffi::c_void))
    }

    pub(crate) fn create_target(&self) -> Result<ExternalVisualTarget, String> {
        let device_guard = self
            .inner
            .device
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let device = device_guard
            .as_ref()
            .ok_or("the window has no DirectComposition device")?;
        let visual = unsafe { device.0.CreateVisual() }
            .map_err(|error| format!("create an external visual: {error}"))?;
        let id = ExternalVisualId(self.inner.next_visual.fetch_add(1, Ordering::Relaxed));
        Ok(ExternalVisualTarget {
            id,
            visual,
            host: self.clone(),
            attached: false,
        })
    }

    fn attach(
        &self,
        id: ExternalVisualId,
        visual: &IDCompositionVisual,
    ) -> windows::core::Result<()> {
        let generation = self.inner.next_generation.fetch_add(1, Ordering::Relaxed);
        self.inner
            .visuals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(
                id,
                RegisteredExternalVisual {
                    generation,
                    visual: Some(CompositionVisual(visual.clone())),
                },
            );
        Ok(())
    }

    fn detach(&self, id: ExternalVisualId) {
        let generation = self.inner.next_generation.fetch_add(1, Ordering::Relaxed);
        self.inner
            .visuals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(
                id,
                RegisteredExternalVisual {
                    generation,
                    visual: None,
                },
            );
    }

    fn registered(&self, id: ExternalVisualId) -> Option<(u64, Option<IDCompositionVisual>)> {
        let Some((generation, visual)) = self
            .inner
            .visuals
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(&id)
            .map(|entry| (entry.generation, entry.visual.clone()))
        else {
            return None;
        };
        let visual = visual.map(|visual| visual.0);
        Some((generation, visual))
    }
}

impl WeakExternalVisualHost {
    pub(crate) fn upgrade(&self) -> Option<ExternalVisualHost> {
        self.0.upgrade().map(|inner| ExternalVisualHost { inner })
    }
}

impl ExternalVisualTarget {
    pub(crate) fn id(&self) -> ExternalVisualId {
        self.id
    }

    pub(crate) fn visual(&self) -> &IDCompositionVisual {
        &self.visual
    }

    pub(crate) fn attach(&mut self) -> windows::core::Result<()> {
        if !self.attached {
            self.host.attach(self.id, &self.visual)?;
            self.attached = true;
        }
        Ok(())
    }
}

impl Drop for ExternalVisualTarget {
    fn drop(&mut self) {
        self.host.detach(self.id);
    }
}

/// The DirectComposition stack a surface presents through.
///
/// The chain is not attached to the window: `CreateSwapChainForComposition` names no HWND, and
/// the visual is what puts the frames on screen. That is what keeps DXGI off the window's own
/// thread — a windowed chain makes DXGI resize the front buffer and answer the window's size
/// messages from the thread that owns the window, so presenting from any other thread races
/// it. A plain window composes too, with its alpha ignored.
struct Composition {
    device: IDCompositionDevice,
    _target: IDCompositionTarget,
    _root: IDCompositionVisual,
    _ui: IDCompositionVisual,
    external_root: IDCompositionVisual,
    external_visuals: ExternalVisualHost,
    external: ui_core::foundation::collections::FastMap<ExternalVisualId, ExternalVisual>,
    order: Vec<ExternalVisualId>,
}

struct ExternalVisual {
    holder: IDCompositionVisual,
    content: IDCompositionVisual,
    effect: IDCompositionEffectGroup,
    attachment_generation: u64,
}

impl Composition {
    fn synchronize(
        &mut self,
        compositions: &CompositionList,
        scale: f32,
    ) -> windows::core::Result<()> {
        let live = compositions
            .entries()
            .iter()
            .map(|entry| entry.visual)
            .collect::<ui_core::foundation::collections::FastSet<_>>();
        self.external.retain(|visual, _| live.contains(visual));
        for entry in compositions.entries() {
            if !self.external.contains_key(&entry.visual) {
                let holder = unsafe { self.device.CreateVisual() }?;
                let content = unsafe { self.device.CreateVisual() }?;
                let effect = unsafe { self.device.CreateEffectGroup() }?;
                unsafe { holder.AddVisual(&content, true, None::<&IDCompositionVisual>) }?;
                unsafe { content.SetEffect(&effect) }?;
                self.external.insert(
                    entry.visual,
                    ExternalVisual {
                        holder,
                        content,
                        effect,
                        attachment_generation: 0,
                    },
                );
            }
        }
        let order = compositions
            .entries()
            .iter()
            .map(|entry| entry.visual)
            .collect::<Vec<_>>();
        if order != self.order {
            unsafe { self.external_root.RemoveAllVisuals() }?;
            for (index, visual) in order.iter().enumerate() {
                let Some(entry) = self.external.get(visual) else {
                    continue;
                };
                let reference = index
                    .checked_sub(1)
                    .and_then(|previous| order.get(previous))
                    .and_then(|previous| self.external.get(previous))
                    .map(|previous| &previous.holder);
                unsafe {
                    self.external_root
                        .AddVisual(&entry.holder, true, reference)?
                };
            }
            self.order = order;
        }
        for entry in compositions.entries() {
            let Some(visual) = self.external.get_mut(&entry.visual) else {
                continue;
            };
            if let Some((generation, attachment)) = self.external_visuals.registered(entry.visual)
                && visual.attachment_generation != generation
            {
                unsafe { visual.content.RemoveAllVisuals() }?;
                if let Some(attachment) = attachment {
                    unsafe { visual.content.AddVisual(&attachment, true, None) }?;
                }
                visual.attachment_generation = generation;
            }
            let matrix = Matrix3x2 {
                M11: entry.transform.m11 * scale,
                M12: entry.transform.m12 * scale,
                M21: entry.transform.m21 * scale,
                M22: entry.transform.m22 * scale,
                M31: entry.transform.tx * scale,
                M32: entry.transform.ty * scale,
            };
            unsafe { visual.content.SetTransform2(&matrix) }?;
            unsafe { visual.effect.SetOpacity2(entry.opacity) }?;
            match entry.clip {
                Some(clip) => {
                    let rectangle = unsafe { self.device.CreateRectangleClip() }?;
                    unsafe {
                        rectangle.SetLeft2(clip.rect.min_x() * scale)?;
                        rectangle.SetTop2(clip.rect.min_y() * scale)?;
                        rectangle.SetRight2(clip.rect.max_x() * scale)?;
                        rectangle.SetBottom2(clip.rect.max_y() * scale)?;
                        rectangle.SetTopLeftRadiusX2(clip.corners.tl * scale)?;
                        rectangle.SetTopLeftRadiusY2(clip.corners.tl * scale)?;
                        rectangle.SetTopRightRadiusX2(clip.corners.tr * scale)?;
                        rectangle.SetTopRightRadiusY2(clip.corners.tr * scale)?;
                        rectangle.SetBottomRightRadiusX2(clip.corners.br * scale)?;
                        rectangle.SetBottomRightRadiusY2(clip.corners.br * scale)?;
                        rectangle.SetBottomLeftRadiusX2(clip.corners.bl * scale)?;
                        rectangle.SetBottomLeftRadiusY2(clip.corners.bl * scale)?;
                        visual.holder.SetClip(&rectangle)?;
                    }
                }
                None => unsafe {
                    visual.holder.SetClip(
                        None::<&windows::Win32::Graphics::DirectComposition::IDCompositionClip>,
                    )?
                },
            }
        }
        Ok(())
    }

    fn commit(&self) -> windows::core::Result<()> {
        unsafe { self.device.Commit() }
    }
}

/// The chain the window presents through, plus the HDR it declares.
///
/// Only one chain exists at a time: the format is decided from the output before a chain is
/// made, and a chain the driver will declare neither PQ nor scRGB is dropped before the SDR
/// one replaces it. Only a surface that asked for [`ColourPolicy::Auto`] takes the HDR chain.
fn open_chain(
    device: &ID3D11Device,
    hwnd: HWND,
    size: (u32, u32),
    alpha: Alpha,
    colour: ColourPolicy,
    external_visuals: ExternalVisualHost,
) -> Result<Chain, WindowError> {
    let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
        .map_err(|error| WindowError::Gpu(format!("CreateDXGIFactory2: {error}")))?;
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if let Some(output) = (colour == ColourPolicy::Auto)
        .then(|| crate::outputs::hdr_output(&factory, monitor))
        .flatten()
    {
        let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let (chain, composition, waitable) = create_chain(
            &factory,
            device,
            hwnd,
            size,
            format,
            alpha,
            external_visuals.clone(),
        )?;
        if let Some(encoding) = declare_hdr(&chain) {
            return Ok(Chain {
                chain,
                format,
                hdr: Some((output, encoding)),
                composition,
                waitable,
            });
        }
        drop(chain);
    }
    let format = DXGI_FORMAT_B8G8R8A8_UNORM;
    let (chain, composition, waitable) = create_chain(
        &factory,
        device,
        hwnd,
        size,
        format,
        alpha,
        external_visuals,
    )?;
    Ok(Chain {
        chain,
        format,
        hdr: None,
        composition,
        waitable,
    })
}

/// Declare the chain in the first HDR space it will present, or `None` when it takes none.
///
/// PQ is what a colour-managed compositor asks for, and a float chain on an advanced-colour
/// display often refuses it while accepting scRGB — which is what the desktop itself
/// composites in, and what Chromium declares for HDR.
fn declare_hdr(chain: &IDXGISwapChain1) -> Option<OutputEncoding> {
    let chain = chain.cast::<IDXGISwapChain3>().ok()?;
    // `DXGI_COLOR_SPACE_SUPPORT_FLAG_PRESENT`, the flag the bindings do not name.
    const SUPPORTED_FOR_PRESENT: u32 = 0x1;
    for (space, encoding) in [
        (
            DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
            OutputEncoding::Pq,
        ),
        (
            DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709,
            OutputEncoding::ScRgb,
        ),
    ] {
        let presentable = unsafe { chain.CheckColorSpaceSupport(space) }
            .is_ok_and(|flags| flags & SUPPORTED_FOR_PRESENT != 0);
        if presentable && unsafe { chain.SetColorSpace1(space) }.is_ok() {
            return Some(encoding);
        }
    }
    None
}

/// Point the renderer at the display: light tone mapped into the panel's own range, in the
/// gamut and encoding the chain declared.
fn aim_at_hdr(renderer: &mut GpuRenderer, output: HdrOutput, encoding: OutputEncoding) {
    renderer.set_destination(Destination {
        domain: Domain::Extended {
            reference_nits: output.reference_nits,
            min_nits: output.min_nits,
            peak_nits: output.peak_nits,
            encoding,
        },
        tone: ToneMapping::Bt2390,
    });
    renderer.set_gamut(match encoding {
        // A PQ surface carries BT.2020.
        OutputEncoding::Pq => gamut_matrix_adapted(
            Chromaticities::SRGB,
            Chromaticities::BT2020,
            WhiteAdaptation::Bradford,
        ),
        // scRGB's primaries are the working space's own, so nothing is converted.
        OutputEncoding::ScRgb => gamut_matrix_adapted(
            Chromaticities::SRGB,
            Chromaticities::SRGB,
            WhiteAdaptation::Bradford,
        ),
    });
}

/// A flip-model chain at `format`, composed when the surface's alpha is meant to be seen.
///
/// The waitable object is preferred, not required: a driver or a composition surface that
/// refuses the flag still gets a chain, and the loop paces it the old way.
fn create_chain(
    factory: &IDXGIFactory2,
    device: &ID3D11Device,
    hwnd: HWND,
    size: (u32, u32),
    format: DXGI_FORMAT,
    alpha: Alpha,
    external_visuals: ExternalVisualHost,
) -> Result<(IDXGISwapChain1, Composition, bool), WindowError> {
    let waitable = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
    match create_chain_with(
        factory,
        device,
        hwnd,
        size,
        format,
        alpha,
        waitable,
        external_visuals.clone(),
    ) {
        Ok((chain, composition)) => Ok((chain, composition, true)),
        Err(_) => create_chain_with(
            factory,
            device,
            hwnd,
            size,
            format,
            alpha,
            0,
            external_visuals,
        )
        .map(|(chain, composition)| (chain, composition, false)),
    }
}

/// One attempt at a chain, with exactly the flags it was given.
///
/// A composition chain is the only kind this backend opens: it names no window, so the
/// thread that presents is the only thread DXGI's chain lives on.
fn create_chain_with(
    factory: &IDXGIFactory2,
    device: &ID3D11Device,
    hwnd: HWND,
    size: (u32, u32),
    format: DXGI_FORMAT,
    alpha: Alpha,
    flags: u32,
    external_visuals: ExternalVisualHost,
) -> Result<(IDXGISwapChain1, Composition), WindowError> {
    let descriptor = DXGI_SWAP_CHAIN_DESC1 {
        Width: size.0,
        Height: size.1,
        Format: format,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: BUFFERS,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: match alpha {
            Alpha::Opaque => DXGI_ALPHA_MODE_IGNORE,
            Alpha::Premultiplied => DXGI_ALPHA_MODE_PREMULTIPLIED,
        },
        Flags: flags,
    };
    let chain =
        unsafe { factory.CreateSwapChainForComposition(device, &descriptor, None::<&IDXGIOutput>) }
            .map_err(|error| WindowError::Gpu(format!("CreateSwapChainForComposition: {error}")))?;
    let composition = compose(device, hwnd, &chain, external_visuals)?;
    Ok((chain, composition))
}

/// Put `chain` on screen through a composition visual rooted in `hwnd`.
///
/// The window keeps its place in the stacking order and its messages; only the pixels come
/// from the visual, which is why the window is created without a redirection surface.
fn compose(
    device: &ID3D11Device,
    hwnd: HWND,
    chain: &IDXGISwapChain1,
    external_visuals: ExternalVisualHost,
) -> Result<Composition, WindowError> {
    let dxgi: IDXGIDevice = device
        .cast()
        .map_err(|error| WindowError::Gpu(format!("IDXGIDevice: {error}")))?;
    let composer: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }
        .map_err(|error| WindowError::Gpu(format!("DCompositionCreateDevice: {error}")))?;
    let root: IDCompositionVisual = unsafe { composer.CreateVisual() }
        .map_err(|error| WindowError::Gpu(format!("CreateVisual root: {error}")))?;
    let ui: IDCompositionVisual = unsafe { composer.CreateVisual() }
        .map_err(|error| WindowError::Gpu(format!("CreateVisual: {error}")))?;
    let external_root: IDCompositionVisual = unsafe { composer.CreateVisual() }
        .map_err(|error| WindowError::Gpu(format!("CreateVisual external root: {error}")))?;
    let target = unsafe { composer.CreateTargetForHwnd(hwnd, true) }
        .map_err(|error| WindowError::Gpu(format!("CreateTargetForHwnd: {error}")))?;
    external_visuals
        .install(hwnd, &composer)
        .map_err(|error| WindowError::Gpu(format!("install external visuals: {error}")))?;
    unsafe { ui.SetContent(chain) }
        .map_err(|error| WindowError::Gpu(format!("SetContent: {error}")))?;
    unsafe { root.AddVisual(&ui, false, None::<&IDCompositionVisual>) }
        .map_err(|error| WindowError::Gpu(format!("AddVisual UI: {error}")))?;
    unsafe { root.AddVisual(&external_root, true, Some(&ui)) }
        .map_err(|error| WindowError::Gpu(format!("AddVisual external root: {error}")))?;
    unsafe { target.SetRoot(&root) }
        .map_err(|error| WindowError::Gpu(format!("SetRoot: {error}")))?;
    unsafe { composer.Commit() }.map_err(|error| WindowError::Gpu(format!("Commit: {error}")))?;
    Ok(Composition {
        device: composer,
        _target: target,
        _root: root,
        _ui: ui,
        external_root,
        external_visuals,
        external: Default::default(),
        order: Vec::new(),
    })
}

/// Write a PPM: the one image format a probe can read back without a decoder.
fn write_ppm(path: &std::path::Path, size: (u32, u32), pixels: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let describe = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(describe)?;
    write!(file, "P6\n{} {}\n255\n", size.0, size.1).map_err(describe)?;
    for texel in pixels.as_chunks::<4>().0 {
        file.write_all(&texel[..3]).map_err(describe)?;
    }
    Ok(())
}
