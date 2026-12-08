//! Immutable dma-buf images shared between independent EGL contexts.

use std::os::fd::{AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;

use glow::HasContext;
use ui_core::render::draw::ExternalImage;
use ui_gpu_scene::TextureId;
use ui_paint_gpu::GlImageImporter;

use crate::{DmaBufDesc, DmaBufTarget, EglContext, GpuError};

/// A completed GPU copy. Only the descriptor travels across threads, never GL objects.
#[derive(Debug)]
pub struct DmaBufImage {
    descriptor: OwnedFd,
    pub width: u32,
    pub height: u32,
    stride: u32,
    offset: u32,
    format: u32,
    modifier: u64,
}

impl ExternalImage for DmaBufImage {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl DmaBufImage {
    fn description(&self) -> DmaBufDesc {
        DmaBufDesc {
            fd: self.descriptor.as_raw_fd(),
            width: self.width,
            height: self.height,
            stride: self.stride,
            offset: self.offset,
            format: self.format,
            modifier: self.modifier,
        }
    }
}

/// Copies a callback-scoped native buffer before its producer may recycle it.
pub struct DmaBufCopier {
    context: Rc<EglContext>,
    render_node: String,
}

impl DmaBufCopier {
    /// Explicit diagnostic readback; rendering and frame delivery never call this.
    pub fn read_pixels(&self, image: &DmaBufImage) -> Result<Vec<u8>, GpuError> {
        let length = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|area| area.checked_mul(4))
            .ok_or_else(|| GpuError::Gl("readback dimensions overflow".into()))?;
        EglContext::preserve_current(|| {
            self.context.make_current()?;
            let (texture, framebuffer, egl_image) =
                self.context.create_dmabuf_texture(&image.description())?;
            let mut pixels = vec![0; length];
            let gl = self.context.gl();
            // SAFETY: the complete framebuffer and checked output slice match the image extent.
            let error = unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.read_pixels(
                    0,
                    0,
                    image.width as i32,
                    image.height as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels)),
                );
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
                gl.get_error()
            };
            self.context.destroy_image(egl_image);
            if error != glow::NO_ERROR {
                return Err(GpuError::Gl(format!("external image readback: {error:#x}")));
            }
            Ok(pixels)
        })
    }

    pub fn open() -> Result<Self, GpuError> {
        EglContext::preserve_current(|| {
            let mut errors = Vec::new();
            for node in crate::candidate_nodes() {
                let name = std::ffi::CString::new(node.clone())
                    .map_err(|error| GpuError::Egl(error.to_string()))?;
                match EglContext::new(&name) {
                    Ok(context) => {
                        return Ok(Self {
                            context: Rc::new(context),
                            render_node: node,
                        });
                    }
                    Err(error) => errors.push(format!("{node}: {error}")),
                }
            }
            Err(GpuError::Egl(format!(
                "no GPU for external images: {}",
                errors.join(", ")
            )))
        })
    }

    pub fn render_node(&self) -> &str {
        &self.render_node
    }

    /// The source must remain valid until this call returns. No descriptor is retained.
    pub fn copy(&self, source: &DmaBufDesc) -> Result<Arc<DmaBufImage>, GpuError> {
        self.copy_region(source, [0, 0, source.width, source.height])
    }

    pub fn copy_region(
        &self,
        source: &DmaBufDesc,
        region: [u32; 4],
    ) -> Result<Arc<DmaBufImage>, GpuError> {
        validate(source)?;
        let [x, y, width, height] = region;
        if width == 0
            || height == 0
            || x.checked_add(width).is_none_or(|end| end > source.width)
            || y.checked_add(height).is_none_or(|end| end > source.height)
        {
            return Err(GpuError::Egl("external image crop exceeds buffer".into()));
        }
        EglContext::preserve_current(|| {
            self.context.make_current()?;
            let (texture, framebuffer, image) = self.context.create_dmabuf_texture(source)?;
            let result = self.copy_current(region, framebuffer);
            let gl = self.context.gl();
            // SAFETY: our context is current; copy_current finishes every read before return.
            unsafe {
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
            }
            self.context.destroy_image(image);
            result
        })
    }

    fn copy_current(
        &self,
        region: [u32; 4],
        framebuffer: glow::Framebuffer,
    ) -> Result<Arc<DmaBufImage>, GpuError> {
        let [x, y, width, height] = region;
        let target = DmaBufTarget::new(&self.context, width, height)?;
        let gl = self.context.gl();
        let result = (|| {
            use ui_gpu_scene::RenderTarget;
            let destination = u32::try_from(target.target_id().0)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or_else(|| GpuError::Gl("invalid copy framebuffer".into()))?;
            // SAFETY: both framebuffer names belong to the current context and fit the checked extent.
            unsafe {
                gl.disable(glow::SCISSOR_TEST);
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
                gl.bind_framebuffer(
                    glow::DRAW_FRAMEBUFFER,
                    Some(glow::NativeFramebuffer(destination)),
                );
                gl.blit_framebuffer(
                    x as i32,
                    y as i32,
                    (x + width) as i32,
                    (y + height) as i32,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
                gl.finish();
                let error = gl.get_error();
                if error != glow::NO_ERROR {
                    return Err(GpuError::Gl(format!("external image copy: {error:#x}")));
                }
            }
            let description = target.desc();
            Ok(Arc::new(DmaBufImage {
                descriptor: target.dup_fd()?,
                width: description.width,
                height: description.height,
                stride: description.stride,
                offset: description.offset,
                format: description.format,
                modifier: description.modifier,
            }))
        })();
        target.release(&self.context);
        result
    }
}

/// Installed on an EGL-backed GL device; other backends may install their own importer.
pub struct DmaBufImporter {
    context: Rc<EglContext>,
}

impl DmaBufImporter {
    pub fn new(context: Rc<EglContext>) -> Self {
        Self { context }
    }
}

impl GlImageImporter for DmaBufImporter {
    fn import(
        &self,
        image: &dyn ExternalImage,
        width: u32,
        height: u32,
    ) -> Result<(TextureId, Box<dyn std::any::Any>), ui_gpu_scene::GpuError> {
        let image = image
            .as_any()
            .downcast_ref::<DmaBufImage>()
            .ok_or_else(|| {
                ui_gpu_scene::GpuError::Device("unsupported EGL external image".into())
            })?;
        if (width, height) != (image.width, image.height) {
            return Err(ui_gpu_scene::GpuError::Device(
                "external image dimensions disagree".into(),
            ));
        }
        let (texture, framebuffer, egl_image) = self
            .context
            .create_dmabuf_texture(&image.description())
            .map_err(|error| ui_gpu_scene::GpuError::Device(error.to_string()))?;
        // SAFETY: import is called with this context current; the texture retains EGLImage storage.
        unsafe {
            self.context.gl().delete_framebuffer(framebuffer);
        }
        self.context.destroy_image(egl_image);
        let backing = image
            .descriptor
            .try_clone()
            .map_err(|error| ui_gpu_scene::GpuError::Device(error.to_string()));
        match backing {
            Ok(backing) => Ok((TextureId(u64::from(texture.0.get())), Box::new(backing))),
            Err(error) => {
                // SAFETY: the texture has not been submitted and belongs to the current context.
                unsafe {
                    self.context.gl().delete_texture(texture);
                }
                Err(error)
            }
        }
    }
}

fn validate(source: &DmaBufDesc) -> Result<(), GpuError> {
    if source.fd < 0
        || source.width == 0
        || source.height == 0
        || source.width > i32::MAX as u32
        || source.height > i32::MAX as u32
        || source.offset > i32::MAX as u32
        || source.stride > i32::MAX as u32
        || source
            .width
            .checked_mul(4)
            .is_none_or(|row| source.stride < row)
    {
        return Err(GpuError::Egl("invalid external image geometry".into()));
    }
    Ok(())
}
