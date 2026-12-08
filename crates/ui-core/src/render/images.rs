//! The pictures a host holds between frames, and the texture slots a frame gave them.

use crate::foundation::collections::FastMap;
use crate::foundation::geom::{Corners, Rect};
use crate::render::draw::{DrawList, ImageEntry, ImagePrim, Sampling};
use crate::tree::ImageSpec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ImageScope {
    Live,
    Outgoing(crate::NodeId),
}

#[doc(hidden)]
#[derive(Clone, Default)]
pub struct ResourceSnapshot {
    pub(crate) images: FastMap<crate::Id, std::rc::Rc<Vec<ImageEntry>>>,
    pub(crate) canvases: FastMap<crate::Id, std::rc::Rc<Vec<crate::render::draw::Canvas>>>,
}

impl ResourceSnapshot {
    pub fn images(&self) -> impl Iterator<Item = &ImageEntry> {
        self.images.values().flat_map(|entries| entries.iter())
    }

    pub fn canvases(&self) -> impl Iterator<Item = &crate::render::draw::Canvas> {
        self.canvases.values().flat_map(|entries| entries.iter())
    }
}

/// A picture the app handed the engine, and the build that last asked for it.
struct Registered {
    entry: ImageEntry,
    /// The build that registered it, or `None` for a picture the host keeps for the run.
    seen: Option<u64>,
}

/// The host's pictures and the slots this frame gave them in the list being painted.
///
/// A build's pictures live for its frame: the next build that wants one registers it
/// again. A picture registered for the run stays until the host drops it. Slots are per
/// frame and per `(picture, sampling)`: one file drawn smooth and pixelated is two
/// textures, and the same picture drawn twice in a frame is uploaded once.
#[derive(Default)]
pub struct ImageTable {
    entries: FastMap<(ImageScope, u64), Registered>,
    slots: FastMap<(ImageScope, u64, Sampling), u32>,
}

impl ImageTable {
    /// Keep a picture for the run; the app refers to it by `ImageSpec::id`.
    pub fn register(&mut self, entry: ImageEntry) {
        self.register_in(ImageScope::Live, entry, None);
    }

    /// Keep a picture for `frame` only; the next build must register it again.
    pub fn register_for_frame(&mut self, entry: ImageEntry, frame: u64) {
        self.register_in(ImageScope::Live, entry, Some(frame));
    }

    /// Keep a retired generation's picture until the generation is released.
    #[doc(hidden)]
    pub fn register_outgoing_for_frame(
        &mut self,
        node: crate::NodeId,
        entry: ImageEntry,
        frame: u64,
    ) {
        self.register_in(ImageScope::Outgoing(node), entry, Some(frame));
    }

    fn register_in(&mut self, scope: ImageScope, entry: ImageEntry, seen: Option<u64>) {
        self.entries
            .insert((scope, entry.id), Registered { entry, seen });
    }

    /// The picture by id, when this build (or the run) holds one.
    pub fn entry(&self, id: u64) -> Option<&ImageEntry> {
        self.entry_in(ImageScope::Live, id)
    }

    fn entry_in(&self, scope: ImageScope, id: u64) -> Option<&ImageEntry> {
        self.entries.get(&(scope, id)).map(|image| &image.entry)
    }

    /// Forget the pictures no build asked for: a frame's pictures go with it.
    pub fn end_frame(&mut self, frame: u64) {
        self.entries
            .retain(|_, image| image.seen.is_none_or(|seen| seen == frame));
    }

    /// Drop the previous frame's slots; they index into a list that is painted anew.
    pub fn begin_frame(&mut self) {
        self.slots.clear();
    }

    /// Start a separate list in the same frame; picture slots index into one list each.
    pub(crate) fn begin_surface(&mut self) {
        self.slots.clear();
    }

    /// Give the picture a texture slot in `list`, once per `(picture, sampling)`.
    ///
    /// Called before the shape pass: a shape may only read the slot table, so the texture
    /// is pushed here rather than from the paint closure that borrows the list mutably.
    pub fn prepare(&mut self, list: &mut DrawList, spec: &ImageSpec) {
        self.prepare_in(ImageScope::Live, list, spec);
    }

    pub(crate) fn prepare_in(&mut self, scope: ImageScope, list: &mut DrawList, spec: &ImageSpec) {
        let key = (scope, spec.id, spec.sampling);
        if self.slots.contains_key(&key) {
            return;
        }
        if let Some(image) = self.entries.get(&(scope, spec.id)) {
            let slot = list.push_image(ImageEntry {
                sampling: spec.sampling,
                ..image.entry.clone()
            });
            self.slots.insert(key, slot);
        }
    }

    /// The prim that draws `spec` into `dest`, once its slot and picture exist. Its source
    /// rect is the picture's own, placed by the declared fit.
    pub fn prim(&self, spec: &ImageSpec, dest: Rect, corners: Corners) -> Option<ImagePrim> {
        self.prim_in(ImageScope::Live, spec, dest, corners)
    }

    pub(crate) fn prim_in(
        &self,
        scope: ImageScope,
        spec: &ImageSpec,
        dest: Rect,
        corners: Corners,
    ) -> Option<ImagePrim> {
        let entry = self.entry_in(scope, spec.id)?;
        let (dest, src) = spec.fit.place(dest, (entry.width, entry.height));
        Some(ImagePrim {
            rect: dest,
            corners,
            texture: *self.slots.get(&(scope, spec.id, spec.sampling))?,
            src,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::colour::ContentColour;
    use crate::render::draw::ImageSource;
    use std::sync::Arc;

    fn entry(value: u8) -> ImageEntry {
        ImageEntry {
            id: 7,
            width: 1,
            height: 1,
            source: ImageSource::Pixels(Arc::new(vec![value; 4])),
            colour: ContentColour::SDR,
            sampling: Sampling::Smooth,
        }
    }

    #[test]
    fn live_and_outgoing_scopes_keep_the_same_author_id_in_distinct_slots() {
        let node = crate::NodeId::from_raw(3, 2);
        let spec = ImageSpec {
            id: 7,
            fit: crate::tree::ImageFit::Fill,
            sampling: Sampling::Smooth,
        };
        let mut table = ImageTable::default();
        table.register(entry(1));
        table.register_outgoing_for_frame(node, entry(2), 0);
        let mut list = DrawList::default();
        table.prepare(&mut list, &spec);
        table.prepare_in(ImageScope::Outgoing(node), &mut list, &spec);

        assert_eq!(list.images.len(), 2);
        assert_eq!(list.images[0].pixels().unwrap().as_slice(), &[1; 4]);
        assert_eq!(list.images[1].pixels().unwrap().as_slice(), &[2; 4]);
        let live = table.prim(&spec, Rect::new(0.0, 0.0, 1.0, 1.0), Corners::ZERO);
        let outgoing = table.prim_in(
            ImageScope::Outgoing(node),
            &spec,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Corners::ZERO,
        );
        assert_ne!(live.unwrap().texture, outgoing.unwrap().texture);
    }
}
