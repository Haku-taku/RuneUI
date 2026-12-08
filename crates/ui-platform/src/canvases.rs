//! The canvas targets a build declares, and the ones the presenter already holds.
//!
//! A canvas is a render target painted from primitives in its own pixels: no layout, no
//! hit index, no events. The hosts that present a `DrawList` — the element view and the
//! template session today, the process runner once it hosts a template root — go through
//! the same three steps: declare what this build asked for, resolve the changed ones,
//! record what presented. They live here once rather than once per lane.

use ui_core::foundation::collections::FastMap;
use ui_core::foundation::geom::Rect;
use ui_core::render::draw::{Canvas, DrawList};

use crate::present::CanvasFrame;
use crate::text_pass::TextPass;

/// This build's canvases, and the revision each target last painted.
#[derive(Default)]
pub struct CanvasTable {
    declared: Vec<Canvas>,
    /// This build's canvas versions, for the image fingerprint that decides damage.
    versions: FastMap<u64, u64>,
    /// Canvas revisions already painted by the target, keyed by id: `(version, size)`.
    painted: FastMap<u64, (u64, (u32, u32))>,
}

impl CanvasTable {
    /// Take this build's declarations; they replace the previous build's.
    ///
    /// Called before paint, because the image fingerprint hashes a canvas's version: that
    /// is what makes a new canvas picture damage the node that draws it.
    pub fn declare(&mut self, canvases: Vec<Canvas>) {
        self.versions.clear();
        for canvas in &canvases {
            self.versions.insert(canvas.id.0, canvas.version);
        }
        self.declared = canvases;
    }

    /// The revision this build declared for a canvas by `id`, or 0 when none carries it.
    pub fn version(&self, id: u64) -> u64 {
        self.versions.get(&id).copied().unwrap_or(0)
    }

    /// Resolve this build's canvases at 1:1, saying which targets must be repainted.
    ///
    /// A canvas is in its content's pixels, so text is shaped at scale 1: a pin's zoom only
    /// ever scales the finished texture. An unchanged canvas hands over no primitives,
    /// which is what keeps a still frame free of canvas work.
    pub fn resolve(&mut self, pass: &mut TextPass) -> Vec<CanvasFrame> {
        let canvases = std::mem::take(&mut self.declared);
        // A target only survives while the build names it, so the recorded state goes with
        // it: a canvas that comes back is repainted rather than assumed intact.
        self.painted
            .retain(|id, _| canvases.iter().any(|canvas| canvas.id.0 == *id));
        let mut frames = Vec::with_capacity(canvases.len());
        for canvas in canvases {
            let size = canvas.size;
            let changed = self.painted.get(&canvas.id.0) != Some(&(canvas.version, canvas.size));
            let mut list = DrawList::new(Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32));
            if changed {
                pass.resolve_into(&canvas.list, 1.0, &mut list);
            }
            frames.push(CanvasFrame {
                id: canvas.id,
                size,
                version: canvas.version,
                changed,
                list,
            });
        }
        frames
    }

    /// Record the targets a frame actually painted, so an unchanged one costs nothing next
    /// time. A target that failed to present never gets here and is retried.
    pub fn painted(&mut self, frames: &[CanvasFrame]) {
        for canvas in frames {
            if canvas.changed {
                self.painted
                    .insert(canvas.id.0, (canvas.version, canvas.size));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_core::render::draw::CanvasId;

    fn canvas(version: u64) -> Canvas {
        let size = (64, 32);
        Canvas {
            id: CanvasId(7),
            size,
            version,
            list: DrawList::new(Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32)),
        }
    }

    /// A target repaints when its revision changes, not when it merely survives a frame —
    /// and a canvas that left the build and came back is painted rather than assumed intact.
    #[test]
    fn only_a_changed_canvas_is_repainted() {
        let mut table = CanvasTable::default();
        let mut pass = TextPass::new();
        assert_eq!(table.version(7), 0, "an unknown canvas has no revision");

        table.declare(vec![canvas(1)]);
        assert_eq!(table.version(7), 1);
        let frames = table.resolve(&mut pass);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].changed);
        table.painted(&frames);

        table.declare(vec![canvas(1)]);
        let frames = table.resolve(&mut pass);
        assert!(!frames[0].changed);
        assert!(
            frames[0].list.ops.is_empty(),
            "a still canvas hands over no primitives"
        );

        table.declare(vec![canvas(2)]);
        let frames = table.resolve(&mut pass);
        assert!(frames[0].changed, "a new revision repaints");
        table.painted(&frames);

        table.declare(Vec::new());
        assert!(table.resolve(&mut pass).is_empty());
        table.declare(vec![canvas(2)]);
        assert!(
            table.resolve(&mut pass)[0].changed,
            "a returning canvas is repainted"
        );
    }
}
