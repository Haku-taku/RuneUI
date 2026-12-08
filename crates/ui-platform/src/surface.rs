//! The per-window frame state every lane shares: text, the painted list, damage, canvases
//! and pictures.
//!
//! A lane decides what to paint and where its nodes are; this owns the buffers that survive
//! between frames, so the element view, the template session and (later) the process
//! runner's per-window surface all resolve, diff and present through one implementation.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ui_core::foundation::collections::FastMap;
use ui_core::foundation::geom::Rect;
use ui_core::render::damage::{Damage, DamageAccum, FramePrints};
use ui_core::render::draw::{Canvas, CompositionList, DrawList, ImageEntry};
use ui_core::render::images::ImageTable;
use ui_core::render::images::ResourceSnapshot;
use ui_core::{Cx, Id, NodeId};

use crate::canvases::CanvasTable;
use crate::present::{CanvasFrame, PresentStats, PresentTarget, SceneTarget};
use crate::text_pass::TextPass;

mod resources;

use resources::{Namespace, Resources};

/// Everything a window keeps from one frame to the next besides its node model and routing.
pub struct SurfaceHost {
    text: Rc<RefCell<TextPass>>,
    /// This frame's paint output and the text-resolved copy the presenter reads.
    list: DrawList,
    resolved: DrawList,
    /// Native visual placeholders painted beside this frame's pixel list.
    compositions: CompositionList,
    /// The composition tree the presenter successfully committed.
    last_compositions: CompositionList,
    /// Diffed against this frame's fingerprints so a frame presents only what changed.
    damage: DamageAccum,
    /// The damage [`diff`](Self::diff) settled, waiting for this frame's present.
    frame_damage: Damage,
    prints: FramePrints<Id>,
    last_viewport: Rect,
    canvases: CanvasTable,
    images: ImageTable,
    resources: Resources,
    declared_canvases: Vec<Canvas>,
    resource_error: Option<String>,
    /// Canvas pixels on the CPU path, where the presenter has no texture to keep.
    canvas_pixels: FastMap<u64, Arc<Vec<u8>>>,
    /// Atlas generations already copied into the CPU renderer, which needs them uploaded.
    atlas_version: u64,
    color_atlas_version: u64,
    frame: u64,
    composition_changed: bool,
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
            compositions: CompositionList::default(),
            last_compositions: CompositionList::default(),
            damage: DamageAccum::default(),
            frame_damage: Damage::None,
            prints: FramePrints::default(),
            last_viewport: Rect::ZERO,
            canvases: CanvasTable::default(),
            images: ImageTable::default(),
            resources: Resources::default(),
            declared_canvases: Vec::new(),
            resource_error: None,
            canvas_pixels: FastMap::default(),
            atlas_version: u64::MAX,
            color_atlas_version: 0,
            frame: 0,
            composition_changed: false,
        }
    }

    /// The text pass the lane measures and resolves through.
    pub fn text(&self) -> &Rc<RefCell<TextPass>> {
        &self.text
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// This frame's resolved list with surface-private image and canvas handles.
    pub fn resolved(&self) -> &DrawList {
        &self.resolved
    }

    /// This frame's native visual placeholders in paint order.
    pub fn compositions(&self) -> &CompositionList {
        &self.compositions
    }

    /// Whether the current composition tree differs from the one the presenter committed.
    pub fn composition_changed(&self) -> bool {
        self.composition_changed
    }

    pub(crate) fn drag_image(
        &self,
        list: &DrawList,
        painted: Rect,
        origin: ui_core::Point,
        scale: f32,
    ) -> Option<crate::session::DragImage> {
        let painted = painted.intersection(list.canvas)?;
        let width = (list.canvas.size.w * scale).ceil().max(1.0) as u32;
        let height = (list.canvas.size.h * scale).ceil().max(1.0) as u32;
        let x0 = (painted.min_x() * scale).floor().max(0.0) as u32;
        let y0 = (painted.min_y() * scale).floor().max(0.0) as u32;
        let x1 = (painted.max_x() * scale).ceil().clamp(0.0, width as f32) as u32;
        let y1 = (painted.max_y() * scale).ceil().clamp(0.0, height as f32) as u32;
        let size = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        let mut renderer = ui_paint::CpuRenderer::new();
        renderer.set_scale(scale);
        let pass = self.text.borrow();
        let (atlas_width, atlas_height) = pass.dimensions();
        renderer.set_atlas(ui_paint::CoverageAtlas {
            width: atlas_width,
            height: atlas_height,
            data: pass.atlas().to_vec(),
        });
        if !pass.color_atlas().is_empty() {
            let (width, height) = pass.color_dimensions();
            renderer.set_color_atlas(ui_paint::ColorAtlas {
                width,
                height,
                data: pass.color_atlas().to_vec(),
            });
        }
        drop(pass);
        let mut pixels = ui_paint::Pixels::new(width, height);
        renderer.render(list, &mut pixels, &Damage::Full);
        let mut bgra = Vec::with_capacity(size.0 as usize * size.1 as usize * 4);
        for row in y0..y1 {
            let start = (row as usize * width as usize + x0 as usize) * 4;
            bgra.extend_from_slice(pixels.data.get(start..start + size.0 as usize * 4)?);
        }
        Some(crate::session::DragImage::from_pixels(
            size,
            bgra,
            (
                (origin.x * scale).round() as i32 - x0 as i32,
                (origin.y * scale).round() as i32 - y0 as i32,
            ),
            scale,
        ))
    }

    pub(crate) fn text_primitive(&self, owner: NodeId) -> Option<&ui_core::render::draw::TextPrim> {
        self.list
            .editing_texts
            .get(&owner)
            .and_then(|index| self.list.prims.texts.get(*index as usize))
    }

    pub(crate) fn text_primitive_mut(
        &mut self,
        owner: NodeId,
    ) -> Option<&mut ui_core::render::draw::TextPrim> {
        let index = *self.list.editing_texts.get(&owner)? as usize;
        self.list.prims.texts.get_mut(index)
    }

    pub(crate) fn shift_editor_text(&mut self, owner: NodeId, offset: ui_core::Point) {
        for (node, text) in self
            .list
            .owners
            .texts
            .iter()
            .zip(&mut self.list.prims.texts)
        {
            if *node == owner {
                text.origin = text.origin - offset;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn text_clip(&self, owner: NodeId) -> Option<Rect> {
        use ui_core::render::draw::{Op, PrimKind};

        let mut clips = vec![self.list.canvas];
        for operation in &self.list.ops {
            match operation {
                Op::PushClip(index) => {
                    let clip = self.list.clips.get(*index as usize)?.rect;
                    clips.push(clips.last()?.intersection(clip).unwrap_or(Rect::ZERO));
                }
                Op::PopClip => {
                    clips.pop();
                }
                Op::Prim(primitive)
                    if primitive.kind == PrimKind::Text
                        && self.list.editing_texts.get(&owner) == Some(&primitive.index) =>
                {
                    return clips.last().copied();
                }
                _ => {}
            }
        }
        None
    }

    pub(crate) fn decorate_text(
        &mut self,
        owner: NodeId,
        decorations: &[ui_core::render::draw::RectPrim],
    ) {
        use ui_core::render::draw::{Op, PrimKind};

        if decorations.is_empty() {
            return;
        }
        let Some(position) = self.list.ops.iter().position(|operation| {
            matches!(operation, Op::Prim(primitive) if primitive.kind == PrimKind::Text
                && self.list.editing_texts.get(&owner) == Some(&primitive.index))
        }) else {
            return;
        };
        let transform = self.list.transform;
        self.list.transform = self.text_primitive(owner).and_then(|text| text.zoom);
        let start = self.list.ops.len();
        for decoration in decorations {
            self.list.push_rect(owner, *decoration);
        }
        self.list.transform = transform;
        let operations = self.list.ops.split_off(start);
        self.list.ops.splice(position + 1..position + 1, operations);
    }

    /// This frame's settled damage; empty once [`present`](Self::present) claimed it.
    pub fn damage(&self) -> &Damage {
        &self.frame_damage
    }

    pub(crate) fn retain_damage(&mut self) {
        match std::mem::take(&mut self.frame_damage) {
            Damage::None => {}
            Damage::Full => self.damage.add_full(),
            Damage::Rects(rects) => {
                for rect in rects {
                    self.damage.add(rect);
                }
            }
        }
    }

    /// Register a texture for the run; a build's own pictures go through `declare` instead.
    pub fn register_image(&mut self, entry: ImageEntry) {
        self.resources.register_host_image(entry.clone());
        self.images.register(entry);
    }

    /// 安装完整资源快照；template lane 的复用资源由 reconciler 补齐。
    pub fn declare(&mut self, cx: &Cx<'_>) {
        self.declared_canvases = cx.take_canvas_requests();
        for entry in cx.take_image_requests() {
            self.images.register_for_frame(entry, self.frame);
        }
    }

    /// Paint through both buffers this frame owns: the list to fill and the pictures it
    /// samples. They are handed together because a picture slot indexes into that list.
    pub fn paint(&mut self, paint: impl FnOnce(&mut DrawList, &mut ImageTable)) {
        self.compositions.clear();
        paint(&mut self.list, &mut self.images);
    }

    /// Paint pixels and native visual placeholders through the same retained traversal.
    pub fn paint_with_compositions(
        &mut self,
        paint: impl FnOnce(&mut DrawList, &mut CompositionList, &mut ImageTable),
    ) {
        paint(&mut self.list, &mut self.compositions, &mut self.images);
    }

    pub(crate) fn retain_outgoing_resources<'a>(
        &mut self,
        snapshots: impl IntoIterator<Item = (NodeId, &'a Rc<ResourceSnapshot>)>,
    ) {
        let snapshots: Vec<_> = snapshots
            .into_iter()
            .map(|(node, snapshot)| (node, Rc::clone(snapshot)))
            .collect();
        self.resources
            .retain_outgoing(snapshots.iter().map(|(node, snapshot)| (*node, snapshot)));
        for (node, snapshot) in &snapshots {
            let host = self
                .resources
                .outgoing_host_images(*node)
                .cloned()
                .collect::<Vec<_>>();
            for entry in host {
                self.images
                    .register_outgoing_for_frame(*node, entry, self.frame);
            }
            for entry in snapshot.images() {
                self.images
                    .register_outgoing_for_frame(*node, entry.clone(), self.frame);
            }
        }
    }

    /// Resolve text and resource handles; lowering errors are returned by presentation.
    pub fn resolve(&mut self, scale: f32) -> Vec<CanvasFrame> {
        match self.try_resolve(scale) {
            Ok(canvases) => {
                self.resource_error = None;
                canvases
            }
            Err(error) => {
                self.resource_error = Some(error);
                self.resolved.clear();
                self.canvases.declare(Vec::new());
                Vec::new()
            }
        }
    }

    fn try_resolve(&mut self, scale: f32) -> Result<Vec<CanvasFrame>, String> {
        self.resources.begin();
        let mut canvases = std::mem::take(&mut self.declared_canvases);
        let mut outgoing = self
            .resources
            .outgoing_canvases()
            .map(|(namespace, canvas)| (namespace, canvas.clone()))
            .collect::<Vec<_>>();
        for (namespace, canvas) in &mut outgoing {
            self.resources.lower_canvas(*namespace, canvas)?;
        }
        for canvas in &mut canvases {
            self.resources.lower_canvas(Namespace::Live, canvas)?;
        }
        canvases.extend(outgoing.into_iter().map(|(_, canvas)| canvas));
        let text = Rc::clone(&self.text);
        let mut pass = text.borrow_mut();
        pass.resolve_into(&self.list, scale, &mut self.resolved);
        self.resources.lower_resolved(&mut self.resolved)?;
        self.canvases.declare(canvases);
        let frames = self.canvases.resolve(&mut pass);
        self.resources.finish();
        Ok(frames)
    }

    /// Diff this frame against the last one; [`present`](Self::present) claims the damage.
    ///
    /// `route` maps a node to its declaration path, which is the identity damage is kept
    /// under; a lane without paths (the element tree) passes its own ids.
    pub fn diff(&mut self, viewport: Rect, mut route: impl FnMut(NodeId) -> Option<Id>) {
        if self.resource_error.is_some() {
            self.frame_damage = Damage::Full;
            self.composition_changed = false;
            return;
        }
        // A resize (and the first frame) changes what every rect means in the new buffer.
        if self.last_viewport != viewport {
            self.last_viewport = viewport;
            self.damage.add_full();
        }
        self.damage.set_bounds(viewport);
        let current = FramePrints {
            nodes: ui_core::render::damage::fingerprints(&self.resolved, &mut route, |id| {
                self.canvases.version(id)
            }),
            layers: ui_core::render::damage::layer_prints(&self.resolved),
            backdrops: ui_core::render::damage::backdrop_prints(&self.resolved, &mut route),
        };
        ui_core::render::damage::diff_frame(&current, &mut self.prints, &mut self.damage);
        self.composition_changed = self.diff_compositions();
        self.frame_damage = std::mem::take(&mut self.damage).finish();
    }

    fn diff_compositions(&mut self) -> bool {
        if self.compositions == self.last_compositions {
            return false;
        }
        for entry in self.compositions.entries() {
            if !self
                .last_compositions
                .entries()
                .iter()
                .any(|old| old == entry)
            {
                let rect = entry.painted_rect();
                if !rect.is_empty() {
                    self.damage.add(rect);
                }
            }
        }
        for entry in self.last_compositions.entries() {
            if !self.compositions.entries().iter().any(|new| new == entry) {
                let rect = entry.painted_rect();
                if !rect.is_empty() {
                    self.damage.add(rect);
                }
            }
        }
        true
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
        if let Some(error) = &self.resource_error {
            return Err(error.clone());
        }
        let text = Rc::clone(&self.text);
        let pass = text.borrow();
        let stats = target.present_scene_with_compositions(
            &self.resolved,
            &pass,
            &self.frame_damage,
            canvases,
            &self.compositions,
        )?;
        drop(pass);
        self.frame_damage = Damage::None;
        self.last_compositions = self.compositions.clone();
        self.composition_changed = false;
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
        if let Some(error) = &self.resource_error {
            return Err(error.clone());
        }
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
        let live: ui_core::foundation::collections::FastSet<u64> =
            canvases.iter().map(|frame| frame.id.0).collect();
        self.canvas_pixels.retain(|id, _| live.contains(id));
        for entry in &mut self.resolved.images {
            if let ui_core::render::draw::ImageSource::Canvas(id) = entry.source
                && let Some(bytes) = self.canvas_pixels.get(&id.0)
            {
                entry.source = ui_core::render::draw::ImageSource::Pixels(Arc::clone(bytes));
                // The CPU canvas holds sRGB8 whatever the picture it sampled said.
                entry.colour = ui_core::foundation::colour::ContentColour::SDR;
            }
        }
        renderer.render(&self.resolved, target.pixels_mut(), &self.frame_damage);
        target.present(&Damage::Full)?;
        self.frame_damage = Damage::None;
        self.canvases.painted(canvases);
        self.close_frame();
        Ok(())
    }

    /// A frame that was built but shown nothing: the build's pictures still go with it.
    pub fn skip(&mut self) {
        self.frame_damage = Damage::None;
        self.composition_changed = false;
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
