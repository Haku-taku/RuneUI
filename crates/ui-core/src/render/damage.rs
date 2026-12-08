//! Damage: which regions changed this frame.

use crate::foundation::collections::{FastHasher, FastMap};
use crate::foundation::geom::{Color, Insets, Rect};
use crate::foundation::id::NodeId;
use crate::render::draw::{BackdropEntry, DrawList, ImageSource, Op, PrimKind};

/// Most rects one frame may carry before they collapse into a single bounding rect.
///
/// Exact merging is quadratic, and a frame that scrolls a long document changes every row
/// it holds: thousands of rects arrive at once, most of them outside the viewport.
const DAMAGE_RECTS_MAX: usize = 64;

/// Regions that must be redrawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Damage {
    /// Nothing changed; the frame can be skipped entirely.
    #[default]
    None,
    /// Specific rects.
    Rects(Vec<Rect>),
    /// Everything.
    Full,
}

impl Damage {
    pub fn is_none(&self) -> bool {
        matches!(self, Damage::None)
    }

    pub fn is_full(&self) -> bool {
        matches!(self, Damage::Full)
    }

    /// Rects as a slice, flattening `Full` to the given bounds.
    ///
    /// Borrowed when the damage is already rects: the GPU band and the compositor's damage
    /// both read it every frame, and a copy of it allocates for nothing.
    pub fn rects(&self, full: Rect) -> std::borrow::Cow<'_, [Rect]> {
        match self {
            Damage::None => std::borrow::Cow::Borrowed(&[]),
            Damage::Rects(r) => std::borrow::Cow::Borrowed(r),
            Damage::Full => std::borrow::Cow::Owned(vec![full]),
        }
    }
}

/// Collects damage rects across a frame, clipping to the frame and merging at the end.
#[derive(Default, Debug)]
pub struct DamageAccum {
    rects: Vec<Rect>,
    full: bool,
    /// The area the frame can paint; `None` until the frame states its size.
    bounds: Option<Rect>,
}

impl DamageAccum {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clip damage to what the frame can show.
    ///
    /// A row scrolled past the viewport is not painted, so its damage is not either: the
    /// presenter would otherwise be handed thousands of rects that reach no pixel.
    pub fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = Some(bounds);
    }

    pub fn add(&mut self, r: Rect) {
        if r.is_empty() || self.full {
            return;
        }
        let r = match self.bounds {
            Some(bounds) => match bounds.intersection(r) {
                Some(clipped) => clipped,
                None => return,
            },
            None => r,
        };
        self.rects.push(r);
        if self.rects.len() > DAMAGE_RECTS_MAX {
            self.collapse();
        }
    }

    /// Snapshot of what has been collected so far, for rules that depend on it.
    pub fn snapshot(&self) -> Damage {
        if self.full {
            Damage::Full
        } else if self.rects.is_empty() {
            Damage::None
        } else {
            Damage::Rects(Self::merged(&self.rects))
        }
    }

    pub fn add_full(&mut self) {
        self.full = true;
        self.rects.clear();
    }

    /// Replace a scattered set with the box around it.
    ///
    /// Merging is deferred to the end of the frame, so this is what keeps the list bounded
    /// while a scroll damages a row per item; the box costs pixels, not time.
    fn collapse(&mut self) {
        let Some(first) = self.rects.first().copied() else {
            return;
        };
        let union = self.rects.iter().fold(first, |acc, rect| acc.union(*rect));
        self.rects.clear();
        self.rects.push(union);
    }

    /// Overlapping rects merged transitively, so the presenter paints each pixel once.
    fn merged(rects: &[Rect]) -> Vec<Rect> {
        let mut merged = rects.to_vec();
        let mut joined = true;
        while joined {
            joined = false;
            'outer: for i in 0..merged.len() {
                for j in (i + 1)..merged.len() {
                    if merged[i].intersects(merged[j]) {
                        merged[i] = merged[i].union(merged[j]);
                        merged.remove(j);
                        joined = true;
                        break 'outer;
                    }
                }
            }
        }
        merged
    }

    pub fn finish(self) -> Damage {
        if self.full {
            Damage::Full
        } else if self.rects.is_empty() {
            Damage::None
        } else {
            Damage::Rects(Self::merged(&self.rects))
        }
    }
}

/// Union ink rect and content hash per owning node, taken from a resolved draw list.
///
/// `key` maps a primitive's owner to the identity damage is diffed by; `canvas_version`
/// names the picture behind a canvas image. Both lanes share this so a primitive kind
/// cannot be hashed one way in one lane and another way in the other.
pub fn fingerprints<K: Copy + Eq + std::hash::Hash>(
    list: &DrawList,
    mut key: impl FnMut(NodeId) -> Option<K>,
    mut canvas_version: impl FnMut(u64) -> u64,
) -> FastMap<K, (Rect, u64)> {
    use std::hash::{Hash, Hasher};

    let mut acc: FastMap<K, (Rect, FastHasher)> = FastMap::default();
    let mut note = |nid: NodeId, ink: Rect, fill: &mut dyn FnMut(&mut FastHasher)| {
        let Some(owner) = key(nid) else {
            return;
        };
        let entry = acc.entry(owner).or_insert_with(|| {
            let mut hasher = FastHasher::default();
            // The owner seeds the hash so two nodes never collide by content alone.
            owner.hash(&mut hasher);
            (Rect::ZERO, hasher)
        });
        entry.0 = entry.0.union(ink);
        fill(&mut entry.1);
    };

    for op in &list.ops {
        let Op::Prim(prim) = op else {
            continue;
        };
        let place = list.places.get(prim.kind, prim.index as usize);
        let placed = |r: Rect| place.map_or(r, |t| t.apply_rect(r));
        match prim.kind {
            PrimKind::Shadow => {
                let i = prim.index as usize;
                let p = &list.prims.shadows[i];
                // The shader pads the quad past `rect`; damage has to claim all of it.
                note(list.owners.shadows[i], placed(p.painted()), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.rect, h);
                    hash_color(&p.colour, h);
                    p.blur.to_bits().hash(h);
                    p.dy.to_bits().hash(h);
                });
            }
            PrimKind::Image => {
                let i = prim.index as usize;
                let p = &list.prims.images[i];
                // The texture slot is minted afresh every frame; the picture behind it
                // is identified by its buffer, which an app replaces without moving the
                // node — or, for a canvas, by the version that painted it.
                let (picture, canvas) =
                    list.images.get(p.texture as usize).map_or((0, 0), |entry| {
                        match &entry.source {
                            ImageSource::Pixels(_) | ImageSource::External(_) => {
                                (entry.picture_id(), 0)
                            }
                            ImageSource::Canvas(id) => (id.0 as usize, canvas_version(id.0)),
                        }
                    });
                note(list.owners.images[i], placed(p.rect), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.rect, h);
                    h.write(&p.texture.to_le_bytes());
                    hash_rect(&p.src, h);
                    picture.hash(h);
                    canvas.hash(h);
                });
            }
            PrimKind::Rect => {
                let i = prim.index as usize;
                let p = &list.prims.rects[i];
                let owner = list.owners.rects[i];
                note(owner, placed(p.rect), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.rect, h);
                    for c in [p.radius.tl, p.radius.tr, p.radius.br, p.radius.bl] {
                        c.to_bits().hash(h);
                    }
                    hash_color(&p.fill, h);
                    match &p.border {
                        Some((c, w)) => {
                            true.hash(h);
                            hash_color(c, h);
                            w.to_bits().hash(h);
                        }
                        None => false.hash(h),
                    }
                });
            }
            PrimKind::Sector => {
                let i = prim.index as usize;
                let p = &list.prims.sectors[i];
                note(list.owners.sectors[i], placed(p.bounds), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.bounds, h);
                    hash_color(&p.colour, h);
                    let s = &p.sector;
                    for v in [
                        s.centre.x,
                        s.centre.y,
                        s.radius,
                        s.thickness,
                        s.trim.0,
                        s.trim.1,
                    ] {
                        v.to_bits().hash(h);
                    }
                    s.round_caps.hash(h);
                });
            }
            PrimKind::Ellipse => {
                let i = prim.index as usize;
                let p = &list.prims.ellipses[i];
                note(list.owners.ellipses[i], placed(p.bounds), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.bounds, h);
                    hash_color(&p.fill, h);
                    hash_color(&p.colour, h);
                    for v in [p.centre.x, p.centre.y, p.radii.0, p.radii.1, p.thickness] {
                        v.to_bits().hash(h);
                    }
                });
            }
            PrimKind::Line => {
                let i = prim.index as usize;
                let p = &list.prims.lines[i];
                note(list.owners.lines[i], placed(p.bounds()), &mut |h| {
                    hash_place(place, h);
                    for v in [p.from.x, p.from.y, p.to.x, p.to.y, p.thickness] {
                        v.to_bits().hash(h);
                    }
                    hash_color(&p.colour, h);
                });
            }
            PrimKind::Glyph => {
                let i = prim.index as usize;
                let p = &list.prims.glyphs[i];
                let owner = list.owners.glyphs[i];
                note(owner, placed(p.rect), &mut |h| {
                    hash_place(place, h);
                    hash_rect(&p.rect, h);
                    hash_rect(&p.atlas, h);
                    p.alpha.to_bits().hash(h);
                    hash_color(&p.color, h);
                });
            }
            PrimKind::Text => {
                let i = prim.index as usize;
                let p = &list.prims.texts[i];
                let owner = list.owners.texts[i];
                // The width is only an estimate, and the digest only has to be stable:
                // flattening the block for either would build its span table, and this
                // runs for every text on the page every frame.
                let chars: usize = p.block.runs.iter().map(|r| r.text.chars().count()).sum();
                let style = p
                    .block
                    .runs
                    .first()
                    .map_or_else(Default::default, |r| r.style.clone());
                let ink = Rect::new(
                    p.origin.x,
                    p.origin.y,
                    style.size * chars as f32 * 0.6,
                    style.size * 1.3,
                );
                // Unresolved text carries its affine on the primitive; the text pass
                // only turns it into placed glyphs once shaping succeeds.
                let transform = place.or(p.zoom);
                let ink = transform.map_or(ink, |t| t.apply_rect(ink));
                note(owner, ink, &mut |h| {
                    hash_place(transform, h);
                    for run in &p.block.runs {
                        run.text.hash(h);
                    }
                    style.size.to_bits().hash(h);
                    hash_color(&p.ink, h);
                });
            }
            PrimKind::Math => {
                let i = prim.index as usize;
                let p = &list.prims.maths[i];
                let owner = list.owners.maths[i];
                let ink = Rect::new(p.origin.x, p.origin.y, p.formula.width, p.formula.height());
                let transform = place.or(p.zoom);
                let ink = transform.map_or(ink, |t| t.apply_rect(ink));
                note(owner, ink, &mut |h| {
                    hash_place(transform, h);
                    // The display list is what pixels depend on; the family picks glyphs.
                    format!("{:?}", p.formula).hash(h);
                    p.family.hash(h);
                    hash_color(&p.ink, h);
                });
            }
        }
    }

    acc.into_iter()
        .map(|(id, (ink, hasher))| (id, (ink, hasher.finish())))
        .collect()
}

/// Layer bounds and effect chains from a resolved list, the part of a layer's pixels no
/// primitive fingerprint covers.
pub fn layer_prints(list: &DrawList) -> Vec<(Rect, Vec<crate::render::effect::Effect>)> {
    list.layers
        .iter()
        .map(|layer| (layer.bounds, layer.effects.clone()))
        .collect()
}

/// The frost each node painted, from a resolved list.
///
/// A backdrop writes no primitive of its own, so it never enters `fingerprints` and has to
/// be diffed on its own.
pub fn backdrop_prints<K: Copy + Eq + std::hash::Hash>(
    list: &DrawList,
    mut key: impl FnMut(NodeId) -> Option<K>,
) -> FastMap<K, BackdropEntry> {
    list.backdrops
        .iter()
        .filter_map(|entry| key(entry.owner).map(|k| (k, *entry)))
        .collect()
}

/// Damage every layer whose bounds or effects changed, and the area a removed one covered.
///
/// A change to opacity or a kernel leaves the primitives underneath identical, so the
/// fingerprints see nothing; the layer's own area has to be claimed here.
fn diff_layer_prints(
    current: &[(Rect, Vec<crate::render::effect::Effect>)],
    previous: &mut Vec<(Rect, Vec<crate::render::effect::Effect>)>,
    damage: &mut DamageAccum,
) {
    for (bounds, effects) in current {
        if !previous.iter().any(|(b, e)| b == bounds && e == effects) {
            damage.add(*bounds);
        }
    }
    // A layer that disappears still changes the pixels under it, so its old bounds need
    // damage; a settled fade drops its layer on exactly the last frame shown.
    for (bounds, _) in previous.iter() {
        if !current.iter().any(|(b, _)| b == bounds) {
            damage.add(*bounds);
        }
    }
    previous.clear();
    previous.extend_from_slice(current);
}

/// Everything a resolved list says about the pixels it will produce.
///
/// One value travels between frames per window: primitives hashed by owner, layer state and
/// backdrops. The element and template lanes build it with the same functions and diff it
/// with [`diff_frame`], so a change cannot be noticed by one lane and missed by the other.
pub struct FramePrints<K> {
    pub nodes: FastMap<K, (Rect, u64)>,
    pub layers: Vec<(Rect, Vec<crate::render::effect::Effect>)>,
    pub backdrops: FastMap<K, BackdropEntry>,
}

impl<K> Default for FramePrints<K> {
    fn default() -> Self {
        Self {
            nodes: FastMap::default(),
            layers: Vec::new(),
            backdrops: FastMap::default(),
        }
    }
}

/// Damage what this frame changed, diffed against `previous`, which becomes this frame.
///
/// A frost inherits damage rather than claiming it: its pixels depend on what lies under it,
/// and a convolution re-reads a neighbourhood, so a change within the kernel's reach alters
/// every output pixel and the whole frost is the damaged region.
pub fn diff_frame<K: Copy + Eq + std::hash::Hash>(
    current: &FramePrints<K>,
    previous: &mut FramePrints<K>,
    damage: &mut DamageAccum,
) {
    let mut frosts: Vec<(Rect, f32)> = Vec::new();
    for (id, (ink_now, fingerprint)) in &current.nodes {
        match previous.nodes.get(id) {
            Some((_, before)) if before == fingerprint => {
                if let Some(entry) = current.backdrops.get(id) {
                    frosts.push((*ink_now, entry.radius as f32));
                }
            }
            Some((ink_before, _)) => {
                damage.add(*ink_before);
                damage.add(*ink_now);
            }
            None => damage.add(*ink_now),
        }
    }
    for (id, (ink_before, _)) in &previous.nodes {
        if !current.nodes.contains_key(id) {
            damage.add(*ink_before);
        }
    }
    previous.nodes.clone_from(&current.nodes);
    diff_layer_prints(&current.layers, &mut previous.layers, damage);
    for (id, entry) in &current.backdrops {
        match previous.backdrops.get(id) {
            Some(before) if before == entry => {}
            Some(before) => {
                damage.add(before.rect);
                damage.add(entry.rect);
            }
            None => damage.add(entry.rect),
        }
    }
    for (id, before) in &previous.backdrops {
        if !current.backdrops.contains_key(id) {
            damage.add(before.rect);
        }
    }
    // A settled frost with no primitives of its own still has to inherit damage from what
    // it blurs; the loop above only covers nodes that appear in `nodes`.
    for (id, entry) in &current.backdrops {
        if !current.nodes.contains_key(id) && previous.backdrops.get(id) == Some(entry) {
            frosts.push((entry.rect, entry.radius as f32));
        }
    }
    previous.backdrops.clone_from(&current.backdrops);
    // Take the snapshot once: a frost must react to what changed under it, not to the
    // damage other frosts have already inherited.
    let inherited = damage.snapshot();
    for (ink, pad) in frosts {
        // The widened rect is a *probe* only: it decides whether a change can reach the
        // frost. What gets painted is always the change clipped back to the frost.
        let probe = Insets::all(pad).expand(ink);
        let reached = inherited
            .rects(ink)
            .iter()
            .any(|r| r.intersection(probe).is_some());
        if reached {
            damage.add(ink);
        }
    }
}

fn hash_rect(r: &Rect, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    for v in [r.origin.x, r.origin.y, r.size.w, r.size.h] {
        v.to_bits().hash(h);
    }
}

fn hash_place(place: Option<crate::render::draw::Transform>, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    match place {
        None => 0u8.hash(h),
        Some(t) => {
            1u8.hash(h);
            for v in [t.m11, t.m12, t.m21, t.m22, t.tx, t.ty] {
                v.to_bits().hash(h);
            }
        }
    }
}

fn hash_color(c: &Color, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    for v in [c.r, c.g, c.b, c.a] {
        v.to_bits().hash(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::id::Id;

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn a_changed_node_damages_both_ends_and_a_settled_one_none() {
        let id = Id::from_u64(7);
        let first = r(0.0, 0.0, 10.0, 10.0);
        let moved = r(20.0, 0.0, 10.0, 10.0);
        let mut previous = FramePrints::<Id>::default();
        let mut current = FramePrints::<Id>::default();
        current.nodes.insert(id, (first, 1u64));

        let mut damage = DamageAccum::new();
        diff_frame(&current, &mut previous, &mut damage);
        assert_eq!(damage.finish(), Damage::Rects(vec![first]));

        let mut damage = DamageAccum::new();
        diff_frame(&current, &mut previous, &mut damage);
        assert_eq!(
            damage.finish(),
            Damage::None,
            "an unchanged fingerprint claims nothing"
        );

        current.nodes.insert(id, (moved, 2u64));
        let mut damage = DamageAccum::new();
        diff_frame(&current, &mut previous, &mut damage);
        let Damage::Rects(rects) = damage.finish() else {
            panic!("a changed fingerprint damages the node");
        };
        assert!(rects.contains(&first), "the vacated area is repainted");
        assert!(rects.contains(&moved), "the new area is repainted");

        current.nodes.clear();
        let mut damage = DamageAccum::new();
        diff_frame(&current, &mut previous, &mut damage);
        assert_eq!(
            damage.finish(),
            Damage::Rects(vec![moved]),
            "a removed node damages where it was"
        );
    }

    #[test]
    fn overlapping_rects_merge_into_one() {
        let mut acc = DamageAccum::new();
        acc.add(r(0.0, 0.0, 10.0, 10.0));
        acc.add(r(5.0, 5.0, 10.0, 10.0));
        match acc.finish() {
            Damage::Rects(v) => {
                assert_eq!(v.len(), 1);
                assert_eq!(v[0], r(0.0, 0.0, 15.0, 15.0));
            }
            other => panic!("expected rects, got {other:?}"),
        }
    }

    #[test]
    fn full_swallows_everything() {
        let mut acc = DamageAccum::new();
        acc.add(r(0.0, 0.0, 10.0, 10.0));
        acc.add_full();
        acc.add(r(50.0, 50.0, 10.0, 10.0));
        assert_eq!(acc.finish(), Damage::Full);
    }

    #[test]
    fn damage_stays_inside_the_frame_and_covers_every_change() {
        // Scrolling a long list changes every row at once, and only the rows the viewport
        // shows can be painted: the rest must not reach the presenter.
        let frame = r(0.0, 0.0, 200.0, 100.0);
        let mut acc = DamageAccum::new();
        acc.set_bounds(frame);
        let mut changed = Vec::new();
        for row in 0..2_000 {
            let rect = r(-10.0, row as f32 * 20.0 - 40.0, 300.0, 18.0);
            acc.add(rect);
            if let Some(clipped) = frame.intersection(rect) {
                changed.push(clipped);
            }
        }
        let Damage::Rects(rects) = acc.finish() else {
            panic!("a bounded set stays a set of rects");
        };
        assert!(
            rects.len() <= DAMAGE_RECTS_MAX,
            "the region list is bounded, got {}",
            rects.len()
        );
        for rect in &rects {
            assert_eq!(
                frame.intersection(*rect),
                Some(*rect),
                "damage left the frame: {rect:?}"
            );
        }
        for clipped in changed {
            assert!(
                rects
                    .iter()
                    .any(|rect| rect.intersection(clipped) == Some(clipped)),
                "no region covers the change at {clipped:?}"
            );
        }
    }
}
