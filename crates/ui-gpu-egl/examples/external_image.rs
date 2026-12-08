//! GPU ownership and compositing acceptance; run only inside a nested session.

use glow::HasContext;
use std::rc::Rc;
use std::sync::Arc;
use ui_core::render::draw::{DrawList, ImageEntry, ImagePrim, ImageSource, Sampling};
use ui_core::{Corners, NodeId, Rect};
use ui_gpu_egl::{
    DmaBufTarget, EglContext,
    external::{DmaBufCopier, DmaBufImporter},
};
use ui_gpu_scene::{Device, GpuRenderer, RenderTarget};
use ui_paint_gpu::{GlDevice, OffscreenFbo};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let node = ui_gpu_egl::output_render_node().ok_or("no render node")?;
    let context = Rc::new(EglContext::new(&std::ffi::CString::new(node)?)?);
    let source = DmaBufTarget::new(&context, 16, 16)?;
    let copier = DmaBufCopier::open()?;
    context.make_current()?;
    let framebuffer = std::num::NonZeroU32::new(u32::try_from(source.target_id().0)?)
        .ok_or("invalid framebuffer")?;
    let gl = context.gl();
    // SAFETY: the target belongs to the current context; all clears remain inside its extent.
    unsafe {
        gl.bind_framebuffer(
            glow::FRAMEBUFFER,
            Some(glow::NativeFramebuffer(framebuffer)),
        );
        gl.disable(glow::SCISSOR_TEST);
        gl.clear_color(0.25, 0.125, 0.0, 0.5);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(0, 8, 16, 8);
        gl.clear_color(0.0, 0.25, 0.5, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
        gl.finish();
    }
    let copied = copier.copy(&source.desc())?;
    context.make_current()?;
    // SAFETY: modifying the producer after copy must not change the delivered immutable image.
    unsafe {
        gl.bind_framebuffer(
            glow::FRAMEBUFFER,
            Some(glow::NativeFramebuffer(framebuffer)),
        );
        gl.clear_color(1.0, 0.0, 1.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.finish();
    }
    source.release(&context);
    let mut device = GlDevice::new(context.gl_handle(), context.is_gles());
    device.set_image_importer(Rc::new(DmaBufImporter::new(context.clone())));
    let target = OffscreenFbo::new(gl, 32, 32)?;
    let mut renderer = GpuRenderer::new(&mut device)?;
    let mut list = DrawList::new(Rect::new(0.0, 0.0, 32.0, 32.0));
    let image = list.push_image(ImageEntry {
        id: 1,
        width: 16,
        height: 16,
        source: ImageSource::External(copied),
        colour: ui_core::foundation::colour::ContentColour::SDR,
        sampling: Sampling::Pixelated,
    });
    list.push_image_prim(
        NodeId::from_raw(1, 0),
        ImagePrim {
            rect: Rect::new(0.0, 0.0, 32.0, 32.0),
            src: Rect::new(0.0, 0.0, 16.0, 16.0),
            corners: Corners::ZERO,
            texture: image,
        },
    );
    renderer.clear(&mut device, &target, [0.0; 4]);
    let stats = renderer.render(&mut device, &target, &list)?;
    let pixels = device.read_pixels(target.target_id(), 32, 32);
    let at = |x: usize, y: usize| {
        pixels
            .get((y * 32 + x) * 4..(y * 32 + x) * 4 + 4)
            .ok_or("missing pixel")
    };
    let near = |got: &[u8], want: &[u8]| got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 1);
    if !near(at(8, 4)?, &[64, 32, 0, 128]) || !near(at(8, 28)?, &[0, 64, 128, 255]) {
        return Err(format!(
            "GPU copy or alpha/orientation failed: {:?}, {:?}",
            at(8, 4)?,
            at(8, 28)?
        )
        .into());
    }
    if stats.image_uploads != 0 || stats.image_imports != 1 {
        return Err("external image used CPU upload".into());
    }
    let again = renderer.render(&mut device, &target, &list)?;
    if again.image_imports != 0 {
        return Err("unchanged image imported again".into());
    }
    println!("PASS GPU copy survives producer overwrite and release");
    println!("PASS imported image orientation and premultiplied alpha without CPU upload");
    println!("PASS immutable image cache reuses imported texture");
    list.images[0].source = ImageSource::Pixels(Arc::new(vec![255; 16 * 16 * 4]));
    renderer.render(&mut device, &target, &list)?;
    device.finish();
    target.release(gl);
    device.release();
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("external image: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
