use std::rc::Rc;

use ui_core::NodeId;
use ui_core::foundation::collections::FastMap;
use ui_core::render::draw::{Canvas, CanvasId, DrawList, ImageEntry, ImageSource};
use ui_core::render::images::ResourceSnapshot;

struct Outgoing {
    host_images: Rc<FastMap<u64, ImageEntry>>,
    declarations: Rc<ResourceSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Namespace {
    Live,
    Outgoing(NodeId),
}

struct Binding {
    handle: u64,
    used: bool,
}

struct Handles {
    bindings: FastMap<(Namespace, u64), Binding>,
    next: Option<u64>,
}

impl Default for Handles {
    fn default() -> Self {
        Self {
            bindings: FastMap::default(),
            next: Some(0),
        }
    }
}

impl Handles {
    fn get(&mut self, namespace: Namespace, author: u64) -> Result<u64, String> {
        if let Some(binding) = self.bindings.get_mut(&(namespace, author)) {
            binding.used = true;
            return Ok(binding.handle);
        }
        let handle = self
            .next
            .ok_or_else(|| String::from("surface resource handles exhausted"))?;
        self.next = handle.checked_add(1);
        self.bindings
            .insert((namespace, author), Binding { handle, used: true });
        Ok(handle)
    }

    fn begin(&mut self) {
        for binding in self.bindings.values_mut() {
            binding.used = false;
        }
    }

    fn finish(&mut self, outgoing: &FastMap<Namespace, Outgoing>) {
        self.bindings
            .retain(|(namespace, _), binding| match namespace {
                Namespace::Live => binding.used,
                Namespace::Outgoing(_) => outgoing.contains_key(namespace),
            });
    }
}

#[derive(Default)]
pub(super) struct Resources {
    images: Handles,
    canvases: Handles,
    host_images: Rc<FastMap<u64, ImageEntry>>,
    committed_host_images: Rc<FastMap<u64, ImageEntry>>,
    outgoing: FastMap<Namespace, Outgoing>,
}

impl Resources {
    pub(super) fn register_host_image(&mut self, entry: ImageEntry) {
        Rc::make_mut(&mut self.host_images).insert(entry.id, entry);
    }

    pub(super) fn retain_outgoing<'a>(
        &mut self,
        snapshots: impl IntoIterator<Item = (NodeId, &'a Rc<ResourceSnapshot>)>,
    ) {
        let mut remaining = std::mem::take(&mut self.outgoing);
        for (node, declarations) in snapshots {
            let namespace = Namespace::Outgoing(node);
            let snapshot = remaining.remove(&namespace).unwrap_or_else(|| Outgoing {
                host_images: Rc::clone(&self.committed_host_images),
                declarations: Rc::clone(declarations),
            });
            self.outgoing.insert(namespace, snapshot);
        }
    }

    pub(super) fn outgoing_image(&self, node: NodeId, id: u64) -> Option<&ImageEntry> {
        let outgoing = self.outgoing.get(&Namespace::Outgoing(node))?;
        outgoing
            .declarations
            .images()
            .filter(|entry| entry.id == id)
            .last()
            .or_else(|| outgoing.host_images.get(&id))
    }

    pub(super) fn is_outgoing(&self, node: NodeId) -> bool {
        self.outgoing.contains_key(&Namespace::Outgoing(node))
    }

    pub(super) fn outgoing_host_images(&self, node: NodeId) -> impl Iterator<Item = &ImageEntry> {
        self.outgoing
            .get(&Namespace::Outgoing(node))
            .into_iter()
            .flat_map(|outgoing| outgoing.host_images.values())
    }

    pub(super) fn outgoing_canvases(&self) -> impl Iterator<Item = (Namespace, &Canvas)> {
        self.outgoing.iter().flat_map(|(namespace, outgoing)| {
            outgoing
                .declarations
                .canvases()
                .map(move |canvas| (*namespace, canvas))
        })
    }

    pub(super) fn begin(&mut self) {
        self.images.begin();
        self.canvases.begin();
    }

    pub(super) fn lower_list(
        &mut self,
        namespace: Namespace,
        list: &mut DrawList,
    ) -> Result<(), String> {
        for entry in &mut list.images {
            self.lower_entry(namespace, entry)?;
        }
        Ok(())
    }

    fn lower_entry(&mut self, namespace: Namespace, entry: &mut ImageEntry) -> Result<(), String> {
        entry.id = self.images.get(namespace, entry.id)?;
        if let ImageSource::Canvas(canvas) = &mut entry.source {
            canvas.0 = self.canvases.get(namespace, canvas.0)?;
        }
        Ok(())
    }

    pub(super) fn lower_resolved(&mut self, list: &mut DrawList) -> Result<(), String> {
        let mut namespaces = vec![Namespace::Live; list.images.len()];
        let mut assigned = vec![false; list.images.len()];
        for (index, prim) in list.prims.images.iter().enumerate() {
            let Some(owner) = list.owners.images.get(index).copied() else {
                continue;
            };
            let namespace = if self.is_outgoing(owner) {
                Namespace::Outgoing(owner)
            } else {
                Namespace::Live
            };
            let texture = prim.texture as usize;
            let Some(slot) = namespaces.get_mut(texture) else {
                continue;
            };
            if assigned[texture] && *slot != namespace {
                return Err(String::from(
                    "one image texture is shared across live and outgoing generations",
                ));
            }
            *slot = namespace;
            assigned[texture] = true;
        }
        for (index, entry) in list.images.iter_mut().enumerate() {
            let namespace = namespaces[index];
            if let Namespace::Outgoing(node) = namespace {
                let sampling = entry.sampling;
                *entry = self
                    .outgoing_image(node, entry.id)
                    .ok_or_else(|| format!("missing outgoing image {} for {node:?}", entry.id))?
                    .sampled(sampling);
            }
            self.lower_entry(namespace, entry)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn lower_scene(
        &mut self,
        namespace: Namespace,
        list: &mut DrawList,
    ) -> Result<(), String> {
        if let Namespace::Outgoing(node) = namespace {
            for entry in &mut list.images {
                let sampling = entry.sampling;
                *entry = self
                    .outgoing_image(node, entry.id)
                    .ok_or_else(|| format!("missing outgoing image {} for {node:?}", entry.id))?
                    .sampled(sampling);
            }
        }
        self.lower_list(namespace, list)
    }

    pub(super) fn lower_canvas(
        &mut self,
        namespace: Namespace,
        canvas: &mut Canvas,
    ) -> Result<(), String> {
        canvas.id = CanvasId(self.canvases.get(namespace, canvas.id.0)?);
        self.lower_list(namespace, &mut canvas.list)
    }

    pub(super) fn finish(&mut self) {
        self.images.finish(&self.outgoing);
        self.canvases.finish(&self.outgoing);
        self.committed_host_images = Rc::clone(&self.host_images);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use ui_core::{Keyed, Styled};

    use super::*;
    use ui_core::foundation::colour::ContentColour;
    use ui_core::render::draw::{ImagePrim, Sampling};

    fn image(id: u64, value: u8) -> ImageEntry {
        ImageEntry {
            id,
            width: 1,
            height: 1,
            source: ImageSource::Pixels(Arc::new(vec![value; 4])),
            colour: ContentColour::SDR,
            sampling: Sampling::Smooth,
        }
    }

    #[test]
    fn namespaces_isolate_versions_and_rewrite_canvas_dependencies_without_recycling() {
        let mut resources = Resources::default();
        let first = NodeId::from_raw(1, 1);
        let second = NodeId::from_raw(1, 2);
        resources.register_host_image(image(u64::MAX, 1));
        resources.finish();
        resources.register_host_image(image(u64::MAX, 2));
        let declarations = Rc::new(ResourceSnapshot::default());
        resources.retain_outgoing([(first, &declarations)]);
        resources.finish();
        resources.retain_outgoing([(first, &declarations), (second, &declarations)]);
        resources.register_host_image(image(u64::MAX, 3));
        let first_snapshot =
            Rc::downgrade(&resources.outgoing[&Namespace::Outgoing(first)].host_images);
        let mut handles = Vec::new();
        resources.begin();
        for (namespace, version) in [
            (Namespace::Outgoing(first), 1),
            (Namespace::Outgoing(second), 2),
            (Namespace::Live, 3),
        ] {
            let entry = match namespace {
                Namespace::Live => resources.host_images[&u64::MAX].clone(),
                Namespace::Outgoing(node) => {
                    resources.outgoing_image(node, u64::MAX).unwrap().clone()
                }
            };
            assert_eq!(entry.pixels().unwrap().as_slice(), &[version; 4]);
            let mut list = DrawList::default();
            list.push_image(entry.clone());
            list.push_image(ImageEntry {
                id: 0,
                source: ImageSource::Canvas(CanvasId(u64::MAX)),
                ..entry.clone()
            });
            let mut canvas = Canvas {
                id: CanvasId(u64::MAX),
                size: (1, 1),
                version: 1,
                list: list.clone(),
            };
            resources.lower_list(namespace, &mut list).unwrap();
            resources.lower_canvas(namespace, &mut canvas).unwrap();
            assert_eq!(list.images[0].id, canvas.list.images[0].id);
            assert_eq!(list.images[1].id, canvas.list.images[1].id);
            assert_ne!(list.images[0].id, list.images[1].id);
            assert!(matches!(list.images[1].source, ImageSource::Canvas(id) if id == canvas.id));
            assert!(
                matches!(canvas.list.images[1].source, ImageSource::Canvas(id) if id == canvas.id)
            );
            assert!(Arc::ptr_eq(
                entry.pixels().unwrap(),
                list.images[0].pixels().unwrap()
            ));
            handles.push((list.images[0].id, canvas.id.0));
        }
        assert_ne!(handles[0].0, handles[1].0);
        assert_ne!(handles[1].0, handles[2].0);
        assert_ne!(handles[0].1, handles[1].1);
        assert_ne!(handles[1].1, handles[2].1);
        resources.finish();
        resources.begin();
        assert_eq!(
            resources
                .images
                .get(Namespace::Outgoing(first), u64::MAX)
                .unwrap(),
            handles[0].0
        );
        resources.finish();
        resources.retain_outgoing([(second, &declarations)]);
        assert!(first_snapshot.upgrade().is_none());
        resources.begin();
        resources.finish();
        let replacement = resources.images.get(Namespace::Live, u64::MAX).unwrap();
        assert!(handles.iter().all(|(image, _)| *image != replacement));
        assert!(
            resources
                .images
                .bindings
                .keys()
                .all(|(namespace, _)| *namespace != Namespace::Outgoing(first))
        );
    }

    #[test]
    fn resolved_scene_keeps_live_and_outgoing_images_in_separate_namespaces() {
        let live_owner = NodeId::from_raw(1, 1);
        let outgoing = NodeId::from_raw(2, 1);
        let mut resources = Resources::default();
        resources.register_host_image(image(7, 1));
        resources.finish();
        resources.register_host_image(image(7, 22));
        let declarations = Rc::new(ResourceSnapshot::default());
        resources.retain_outgoing([(outgoing, &declarations)]);
        resources.begin();

        let mut list = DrawList::default();
        let live_texture = list.push_image(image(7, 22));
        let outgoing_texture = list.push_image(image(7, 1));
        let prim = |texture| ImagePrim {
            rect: ui_core::Rect::new(0.0, 0.0, 1.0, 1.0),
            corners: ui_core::Corners::ZERO,
            texture,
            src: ui_core::Rect::new(0.0, 0.0, 1.0, 1.0),
        };
        list.push_image_prim(live_owner, prim(live_texture));
        list.push_image_prim(outgoing, prim(outgoing_texture));
        resources.lower_resolved(&mut list).unwrap();

        assert_ne!(list.images[0].id, list.images[1].id);
        assert_eq!(list.images[0].pixels().unwrap().as_slice(), &[22; 4]);
        assert_eq!(list.images[1].pixels().unwrap().as_slice(), &[1; 4]);
    }

    #[test]
    fn retained_paint_resolves_each_image_against_its_own_generation() {
        use crate::surface::SurfaceHost;
        use ui_core::tree::ImageFit;
        use ui_core::view::{Component, View};

        #[derive(PartialEq)]
        struct Picture(u8, &'static str);

        impl ui_core::view::ComponentDefinition for Picture {}
        impl Component for Picture {
            fn view(&self, cx: &mut ui_core::Cx<'_>) -> impl Into<View> {
                cx.register_image(image(7, self.0));
                View::column()
                    .key(ui_core::Id::str(self.1))
                    .background_image(7, ImageFit::Fill)
            }
        }

        let mut animations = ui_core::reactive::anim::AnimStore::new();
        let mut cx = ui_core::Cx::new(&mut animations, 0, 100, 100, 0.0, 0.0, 1.0, None);
        let mut reconciler = ui_core::tree::reconcile::Reconciler::new();
        let mut surface = SurfaceHost::new();
        reconciler.render(Picture(1, "old"), &mut cx);
        surface.declare(&cx);
        reconciler.render(View::empty(), &mut cx);
        surface.retain_outgoing_resources(reconciler.retired_resources());
        surface.declare(&cx);
        reconciler.render(Picture(2, "new"), &mut cx);
        surface.declare(&cx);
        surface.retain_outgoing_resources(reconciler.retired_resources());
        let viewport = ui_core::Rect::new(0.0, 0.0, 100.0, 100.0);
        surface.paint(|list, images| {
            ui_core::render::draw::paint_reconciler_with_images(
                list,
                &reconciler,
                viewport,
                images,
            );
        });
        surface.resolve(1.0);

        let images = &surface.resolved().images;
        assert_eq!(images.len(), 2);
        assert_ne!(images[0].id, images[1].id);
        assert_eq!(images[0].pixels().unwrap().as_slice(), &[2; 4]);
        assert_eq!(images[1].pixels().unwrap().as_slice(), &[1; 4]);
    }

    #[test]
    fn surface_lowers_live_canvases_and_reports_exhaustion_before_presenting() {
        use crate::present::{CanvasFrame, PresentStats, SceneTarget};
        use crate::surface::SurfaceHost;
        use crate::text_pass::TextPass;
        use ui_core::render::damage::Damage;

        struct Target;
        impl SceneTarget for Target {
            fn acquire_frame(&mut self) -> Option<crate::present::FramePermit> {
                Some(crate::present::FramePermit::offscreen())
            }
            fn size(&self) -> (u32, u32) {
                (1, 1)
            }

            fn present_scene(
                &mut self,
                _: &DrawList,
                _: &TextPass,
                _: &Damage,
                _: &[CanvasFrame],
            ) -> Result<PresentStats, String> {
                panic!("failed resource lowering must not reach the presenter")
            }
        }

        let mut surface = SurfaceHost::new();
        let mut animations = ui_core::reactive::anim::AnimStore::new();
        let cx = ui_core::Cx::new(&mut animations, 0, 1, 1, 0.0, 0.0, 1.0, None);
        let declare = |cx: &ui_core::Cx<'_>| {
            let mut list = DrawList::default();
            list.push_image(image(0, 7));
            cx.canvas(Canvas {
                id: CanvasId(u64::MAX),
                size: (1, 1),
                version: 4,
                list,
            });
        };
        declare(&cx);
        surface.declare(&cx);
        surface.paint(|list, _| {
            list.push_image(ImageEntry {
                source: ImageSource::Canvas(CanvasId(u64::MAX)),
                ..image(0, 7)
            });
        });
        let frames = surface.resolve(1.0);
        assert_eq!(frames.len(), 1);
        let handle = frames[0].id;
        assert_ne!(handle, CanvasId(u64::MAX));
        assert!(
            matches!(surface.resolved().images[0].source, ImageSource::Canvas(id) if id == handle)
        );
        assert_eq!(frames[0].list.images[0].id, surface.resolved().images[0].id);
        surface.canvases.painted(&frames);
        declare(&cx);
        surface.declare(&cx);
        let frames = surface.resolve(1.0);
        assert_eq!(frames[0].id, handle);
        assert!(!frames[0].changed);
        assert_eq!(surface.canvases.version(handle.0), 4);

        surface.resources.images.next = Some(u64::MAX);
        surface.paint(|list, _| {
            list.clear();
            list.push_image(image(10, 1));
            list.push_image(image(11, 2));
        });
        assert!(surface.resolve(1.0).is_empty());
        surface.diff(ui_core::Rect::new(0.0, 0.0, 1.0, 1.0), |_| None);
        assert!(matches!(surface.damage(), Damage::Full));
        assert!(surface.resolved().images.is_empty());
        assert_eq!(
            surface.present(&mut Target, &[]).unwrap_err(),
            "surface resource handles exhausted"
        );
        assert_eq!(surface.resources.images.next, None);
        surface.paint(|list, _| {
            list.clear();
            list.push_image(image(10, 1));
        });
        surface.resolve(1.0);
        assert!(surface.resource_error.is_none());
        assert_eq!(surface.resolved().images[0].id, u64::MAX);
    }

    #[test]
    fn published_generations_resolve_declarations_before_frozen_host_fallback() {
        use crate::surface::SurfaceHost;
        use ui_core::view::{Component, View};

        #[derive(PartialEq)]
        struct Body(u8);

        impl ui_core::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, cx: &mut ui_core::Cx<'_>) -> impl Into<View> {
                cx.register_image(image(7, self.0));
                cx.register_image(ImageEntry {
                    id: 8,
                    source: ImageSource::Canvas(CanvasId(9)),
                    ..image(7, self.0)
                });
                let mut list = DrawList::default();
                list.push_image(image(7, self.0));
                cx.canvas(Canvas {
                    id: CanvasId(9),
                    size: (1, 1),
                    version: self.0 as u64,
                    list,
                });
                View::column()
            }
        }

        let mut animations = ui_core::reactive::anim::AnimStore::new();
        let mut cx = ui_core::Cx::new(&mut animations, 0, 1, 1, 0.0, 0.0, 1.0, None);
        let mut reconciler = ui_core::tree::reconcile::Reconciler::new();
        let mut surface = SurfaceHost::new();
        surface.register_image(image(7, 90));
        surface.register_image(image(10, 11));
        surface.resolve(1.0);
        reconciler.render(Body(1), &mut cx);
        let first = reconciler.root().unwrap();
        reconciler.render(View::empty(), &mut cx);
        surface.retain_outgoing_resources(reconciler.retired_resources());
        surface.register_image(image(10, 22));
        surface.resolve(1.0);
        reconciler.render(Body(2), &mut cx);
        let second = reconciler.root().unwrap();
        reconciler.render(View::empty(), &mut cx);
        surface.retain_outgoing_resources(reconciler.retired_resources());
        surface.register_image(image(10, 33));
        reconciler.render(Body(3), &mut cx);
        surface.declare(&cx);
        let mut handles = Vec::new();
        for (node, declared, host) in [(first, 1, 11), (second, 2, 22)] {
            let mut list = DrawList::default();
            list.push_image(image(7, 99));
            list.push_image(image(10, 99));
            list.push_image(image(8, 99));
            surface
                .resources
                .lower_scene(Namespace::Outgoing(node), &mut list)
                .unwrap();
            assert_eq!(list.images[0].pixels().unwrap().as_slice(), &[declared; 4]);
            assert_eq!(list.images[1].pixels().unwrap().as_slice(), &[host; 4]);
            let ImageSource::Canvas(canvas) = list.images[2].source else {
                panic!("snapshot canvas source was lost")
            };
            handles.push((node, canvas, list.images[0].id));
            assert!(surface.resources.outgoing_image(node, 123).is_none());
        }
        let frames = surface.resolve(1.0);
        assert_eq!(frames.len(), 3);
        for (_, handle, image_handle) in &handles {
            let frame = frames.iter().find(|frame| frame.id == *handle).unwrap();
            assert_eq!(frame.list.images[0].id, *image_handle);
        }
        assert_eq!(frames.iter().map(|frame| frame.version).sum::<u64>(), 6);
        reconciler.advance_paint(&mut cx);
        surface.retain_outgoing_resources(reconciler.retired_resources());
        surface.declare(&cx);
        let frames = surface.resolve(1.0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].version, 3);
        assert!(
            handles
                .iter()
                .all(|(node, _, _)| surface.resources.outgoing_image(*node, 7).is_none())
        );
    }
}
