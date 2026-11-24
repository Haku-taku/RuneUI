//! The pictures a host holds between frames, and the texture slots a frame gave them.

use crate::collections::FastMap;
use crate::draw::{DrawList, ImageEntry, ImagePrim, Sampling};
use crate::geom::{Corners, Rect};
use crate::tree::ImageSpec;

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
    entries: FastMap<u64, Registered>,
    slots: FastMap<(u64, Sampling), u32>,
}

impl ImageTable {
    /// Keep a picture for the run; the app refers to it by `ImageSpec::id`.
    pub fn register(&mut self, entry: ImageEntry) {
        self.entries
            .insert(entry.id, Registered { entry, seen: None });
    }

    /// Keep a picture for `frame` only; the next build must register it again.
    pub fn register_for_frame(&mut self, entry: ImageEntry, frame: u64) {
        self.entries.insert(
            entry.id,
            Registered {
                entry,
                seen: Some(frame),
            },
        );
    }

    /// The picture by id, when this build (or the run) holds one.
    pub fn entry(&self, id: u64) -> Option<&ImageEntry> {
        self.entries.get(&id).map(|image| &image.entry)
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

    /// Give the picture a texture slot in `list`, once per `(picture, sampling)`.
    ///
    /// Called before the shape pass: a shape may only read the slot table, so the texture
    /// is pushed here rather than from the paint closure that borrows the list mutably.
    pub fn prepare(&mut self, list: &mut DrawList, spec: &ImageSpec) {
        let key = (spec.id, spec.sampling);
        if self.slots.contains_key(&key) {
            return;
        }
        if let Some(image) = self.entries.get(&spec.id) {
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
        let entry = self.entry(spec.id)?;
        let (dest, src) = spec.fit.place(dest, (entry.width, entry.height));
        Some(ImagePrim {
            rect: dest,
            corners,
            texture: *self.slots.get(&(spec.id, spec.sampling))?,
            src,
        })
    }
}
