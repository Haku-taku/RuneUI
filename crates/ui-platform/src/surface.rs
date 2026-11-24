//! The per-window frame state every lane shares: text, the painted list, damage, canvases
//! and pictures.
//!
//! A lane decides what to paint and where its nodes are; this owns the buffers that survive
//! between frames, so the element view, the template session and (later) the process
//! runner's per-window surface all resolve, diff and present through one implementation.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ui_core::collections::FastMap;
use ui_core::damage::{Damage, DamageAccum, FramePrints};
use ui_core::draw::{DrawList, ImageEntry};
use ui_core::geom::Rect;
use ui_core::images::ImageTable;
use ui_core::{Cx, Id, NodeId};

use crate::canvases::CanvasTable;
use crate::present::{CanvasFrame, PresentStats, PresentTarget, SceneTarget};
use crate::text_pass::TextPass;

/// Everything a window keeps from one frame to the next besides its node model and routing.
pub struct SurfaceHost {
    text: Rc<RefCell<TextPass>>,
    /// This frame's paint output and the text-resolved copy the presenter reads.
    list: DrawList,
    resolved: DrawList,
    /// Diffed against this frame's fingerprints so a frame presents only what changed.
    damage: DamageAccum,
    /// The damage [`diff`](Self::diff) settled, waiting for this frame's present.
    frame_damage: Damage,
    prints: FramePrints<Id>,
    last_viewport: Rect,
    canvases: CanvasTable,
    images: ImageTable,
    /// Canvas pixels on the CPU path, where the presenter has no texture to keep.
    canvas_pixels: FastMap<u64, Arc<Vec<u8>>>,
    /// Atlas generations already copied into the CPU renderer, which needs them uploaded.
    atlas_version: u64,
    color_atlas_version: u64,
    frame: u64,
}

impl Default for SurfaceHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SurfaceHost {
    pub fn new() -> Self {
        Self::with_text(Rc::new(RefCell::new(TextPass::new())))
    }

    /// A surface that measures and resolves through `text`, as the lane's layout engine does.
    pub fn with_text(text: Rc<RefCell<TextPass>>) -> Self {
        Self {
            text,
            list: DrawList::default(),
            resolved: DrawList::default(),
            damage: DamageAccum::default(),
            frame_damage: Damage::None,
            prints: FramePrints::default(),
            last_viewport: Rect::ZERO,
            canvases: CanvasTable::default(),
            images: ImageTable::default(),
            canvas_pixels: FastMap::default(),
            atlas_version: u64::MAX,
            color_atlas_version: 0,
            frame: 0,
        }
    }

    /// The text pass the lane measures and resolves through.
    pub fn text(&self) -> &Rc<RefCell<TextPass>> {
        &self.text
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// This frame's resolved list, as the CPU presenter rasterizes it.
    pub fn resolved(&self) -> &DrawList {
        &self.resolved
    }

    /// This frame's settled damage; empty once [`present`](Self::present) claimed it.
    pub fn damage(&self) -> &Damage {
        &self.frame_damage
    }

    /// Register a texture for the run; a build's own pictures go through `declare` instead.
    pub fn register_image(&mut self, entry: ImageEntry) {
        self.images.register(entry);
    }

    /// Take this build's declarations, after `view` returned and before paint.
    ///
    /// Canvases are declared first because the image fingerprint hashes their revision;
    /// pictures come next because the shapes that refer to them draw this frame.
    pub fn declare(&mut self, cx: &Cx<'_>) {
        self.canvases.declare(cx.take_canvas_requests());
        for entry in cx.take_image_requests() {
            self.images.register_for_frame(entry, self.frame);
        }
    }

    /// Paint through both buffers this frame owns: the list to fill and the pictures it
    /// samples. They are handed together because a picture slot indexes into that list.
    pub fn paint(&mut self, paint: impl FnOnce(&mut DrawList, &mut ImageTable)) {
        paint(&mut self.list, &mut self.images);
    }

    /// Resolve this frame's text at the window's scale and its changed canvases at 1:1.
    pub fn resolve(&mut self, scale: f32) -> Vec<CanvasFrame> {
        let text = Rc::clone(&self.text);
        let mut pass = text.borrow_mut();
        pass.resolve_into(&self.list, scale, &mut self.resolved);
        self.canvases.resolve(&mut pass)
    }

    /// Diff this frame against the last one; [`present`](Self::present) claims the damage.
    ///
    /// `route` maps a node to its declaration path, which is the identity damage is kept
    /// under; a lane without paths (the element tree) passes its own ids.
    pub fn diff(&mut self, viewport: Rect, mut route: impl FnMut(NodeId) -> Option<Id>) {
        // A resize (and the first frame) changes what every rect means in the new buffer.
        if self.last_viewport != viewport {
            self.last_viewport = viewport;
            self.damage.add_full();
        }
        self.damage.set_bounds(viewport);
        let current = FramePrints {
            nodes: ui_core::damage::fingerprints(&self.resolved, &mut route, |id| {
                self.canvases.version(id)
            }),
            layers: ui_core::damage::layer_prints(&self.resolved),
            backdrops: ui_core::damage::backdrop_prints(&self.resolved, &mut route),
        };
        ui_core::damage::diff_frame(&current, &mut self.prints, &mut self.damage);
        self.frame_damage = std::mem::take(&mut self.damage).finish();
    }

    /// Present this frame through `target`, then record what the presenter now holds.
    ///
    /// A target only counts as painted when it presented, so a failed one is retried
    /// rather than assumed intact.
    pub fn present(
        &mut self,
        target: &mut dyn SceneTarget,
        canvases: &[CanvasFrame],
    ) -> Result<PresentStats, String> {
        let damage = std::mem::take(&mut self.frame_damage);
        let text = Rc::clone(&self.text);
        let pass = text.borrow();
        let stats = target.present_scene(&self.resolved, &pass, &damage, canvases)?;
        drop(pass);
        self.canvases.painted(canvases);
        self.close_frame();
        Ok(stats)
    }

    /// Rasterize this frame into `target`'s pixels, for a presenter with no renderer of its
    /// own; changed canvases are painted first and the list samples their bytes.
    pub fn present_cpu(
        &mut self,
        renderer: &mut ui_paint::CpuRenderer,
        target: &mut dyn PresentTarget,
        canvases: &[CanvasFrame],
        scale: f32,
    ) -> Result<(), String> {
        self.prepare_cpu_renderer(renderer, scale);
        for frame in canvases {
            if !frame.changed {
                continue;
            }
            let mut pixels = ui_paint::Pixels::new(frame.size.0.max(1), frame.size.1.max(1));
            renderer.set_scale(1.0);
            renderer.render(&frame.list, &mut pixels, &Damage::Full);
            let bytes = ui_paint::encode_rgba_straight(&pixels);
            self.canvas_pixels.insert(frame.id.0, Arc::new(bytes));
        }
        renderer.set_scale(scale);
        let live: ui_core::collections::FastSet<u64> =
            canvases.iter().map(|frame| frame.id.0).collect();
        self.canvas_pixels.retain(|id, _| live.contains(id));
        for entry in &mut self.resolved.images {
            if let ui_core::draw::ImageSource::Canvas(id) = entry.source
                && let Some(bytes) = self.canvas_pixels.get(&id.0)
            {
                entry.source = ui_core::draw::ImageSource::Pixels(Arc::clone(bytes));
                // The CPU canvas holds sRGB8 whatever the picture it sampled said.
                entry.colour = ui_core::colour::ContentColour::SDR;
            }
        }
        let damage = std::mem::take(&mut self.frame_damage);
        renderer.render(&self.resolved, target.pixels_mut(), &damage);
        self.canvases.painted(canvases);
        self.close_frame();
        target.present(&Damage::Full)
    }

    /// A frame that was built but shown nothing: the build's pictures still go with it.
    pub fn skip(&mut self) {
        self.frame_damage = Damage::None;
        self.close_frame();
    }

    /// Hand the CPU rasterizer this surface's scale and glyph atlases.
    ///
    /// The atlases cross only when they grew: copying a megabyte every frame would dominate
    /// the frame cost.
    fn prepare_cpu_renderer(&mut self, renderer: &mut ui_paint::CpuRenderer, scale: f32) {
        renderer.set_scale(scale);
        let pass = self.text.borrow();
        if pass.version() != self.atlas_version {
            self.atlas_version = pass.version();
            let (width, height) = pass.dimensions();
            renderer.set_atlas(ui_paint::CoverageAtlas {
                width,
                height,
                data: pass.atlas().to_vec(),
            });
        }
        if pass.color_version() != self.color_atlas_version {
            self.color_atlas_version = pass.color_version();
            if !pass.color_atlas().is_empty() {
                let (width, height) = pass.color_dimensions();
                renderer.set_color_atlas(ui_paint::ColorAtlas {
                    width,
                    height,
                    data: pass.color_atlas().to_vec(),
                });
            }
        }
    }

    /// What every built frame owes, presented or not.
    fn close_frame(&mut self) {
        // A build's picture is answered now, so it goes with the frame.
        self.images.end_frame(self.frame);
        self.frame += 1;
    }
}
