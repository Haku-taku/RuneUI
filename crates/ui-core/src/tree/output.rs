use smallvec::SmallVec;
use std::rc::Rc;

use crate::foundation::id::{Id, NodeId};
use crate::tree::element::{Span, TextContent};
use crate::tree::template::ElementId;
use crate::view::PreparedProjection;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RegionId {
    index: usize,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FrameRegionId(usize);

#[derive(Clone)]
pub(crate) enum OutputItem<Element, Region> {
    Element(Element),
    Inline(Rc<Span>),
    Region(Region),
}

#[derive(Clone)]
pub(crate) struct Receiver<Element, Region> {
    pub items: Vec<OutputItem<Element, Region>>,
    pub paragraph: Option<TextContent>,
    pub projections: Vec<PreparedProjection>,
}

struct RegionSlot {
    generation: u64,
    has_root: bool,
    items: Option<SmallVec<[OutputItem<NodeId, RegionId>; 1]>>,
    projections: Vec<PreparedProjection>,
}

#[derive(Default)]
pub(crate) struct OutputRegions {
    slots: Vec<RegionSlot>,
    free: Vec<usize>,
}

impl OutputRegions {
    pub(crate) fn insert(&mut self) -> RegionId {
        let index = match self.free.pop() {
            Some(index) => index,
            None => {
                self.slots.push(RegionSlot {
                    generation: 0,
                    has_root: false,
                    items: None,
                    projections: Vec::new(),
                });
                self.slots.len() - 1
            }
        };
        let slot = &mut self.slots[index];
        slot.items = Some(SmallVec::new());
        slot.has_root = false;
        slot.projections.clear();
        RegionId {
            index,
            generation: slot.generation,
        }
    }

    pub(crate) fn replace(
        &mut self,
        id: RegionId,
        items: impl IntoIterator<Item = OutputItem<NodeId, RegionId>>,
    ) {
        if let Some(slot) = self.slots.get_mut(id.index)
            && slot.generation == id.generation
            && let Some(current) = &mut slot.items
        {
            *current = items.into_iter().collect();
        }
    }

    pub(crate) fn elements(&self, id: RegionId) -> SmallVec<[NodeId; 1]> {
        let mut elements = SmallVec::new();
        self.collect(id, &mut elements);
        elements
    }

    fn collect(&self, id: RegionId, elements: &mut SmallVec<[NodeId; 1]>) {
        let Some(slot) = self.slots.get(id.index) else {
            return;
        };
        if slot.generation != id.generation {
            return;
        }
        if let Some(items) = &slot.items {
            for item in items {
                match item {
                    OutputItem::Element(element) => elements.push(*element),
                    OutputItem::Inline(_) => {}
                    OutputItem::Region(region) => self.collect(*region, elements),
                }
            }
        }
    }

    pub(crate) fn single(&self, id: RegionId) -> Option<NodeId> {
        let elements = self.elements(id);
        match elements.as_slice() {
            [element] => Some(*element),
            _ => None,
        }
    }

    pub(crate) fn root(&self, id: RegionId) -> Option<NodeId> {
        let slot = self.slots.get(id.index)?;
        if slot.generation != id.generation || !slot.has_root {
            return None;
        }
        match slot.items.as_ref()?.as_slice() {
            [OutputItem::Element(element)] => Some(*element),
            [OutputItem::Region(region)] => self.root(*region),
            _ => None,
        }
    }

    pub(crate) fn items(&self, id: RegionId) -> Option<&[OutputItem<NodeId, RegionId>]> {
        self.slots
            .get(id.index)
            .filter(|slot| slot.generation == id.generation)
            .and_then(|slot| slot.items.as_deref())
    }

    pub(crate) fn bind_root(&mut self, id: RegionId, root: Option<NodeId>) {
        if let Some(slot) = self.slots.get_mut(id.index)
            && slot.generation == id.generation
            && slot.items.is_some()
        {
            slot.has_root = root.is_some();
        }
    }

    pub(crate) fn offset(&self, outer: RegionId, inner: RegionId) -> Option<usize> {
        if outer == inner {
            return Some(0);
        }
        let items = self
            .slots
            .get(outer.index)
            .filter(|slot| slot.generation == outer.generation)
            .and_then(|slot| slot.items.as_ref())?;
        let mut position = 0;
        for item in items {
            match item {
                OutputItem::Element(_) => position += 1,
                OutputItem::Inline(_) => {}
                OutputItem::Region(region) => {
                    if let Some(offset) = self.offset(*region, inner) {
                        return Some(position + offset);
                    }
                    position += self.elements(*region).len();
                }
            }
        }
        None
    }

    pub(crate) fn freeze(&mut self, id: RegionId) {
        let elements = self.elements(id);
        self.replace(id, elements.into_iter().map(OutputItem::Element));
    }

    pub(crate) fn spans(&self, id: RegionId) -> Vec<Rc<Span>> {
        if let Some(slot) = self.slots.get(id.index)
            && slot.generation == id.generation
            && let Some(items) = &slot.items
        {
            return self.spans_in(items);
        }
        Vec::new()
    }

    pub(crate) fn spans_in(&self, items: &[OutputItem<NodeId, RegionId>]) -> Vec<Rc<Span>> {
        let mut spans = Vec::new();
        for item in items {
            match item {
                OutputItem::Inline(span) => spans.push(span.clone()),
                OutputItem::Region(region) => spans.extend(self.spans(*region)),
                OutputItem::Element(_) => {}
            }
        }
        spans
    }

    pub(crate) fn set_projections(&mut self, id: RegionId, projections: Vec<PreparedProjection>) {
        if let Some(slot) = self.slots.get_mut(id.index)
            && slot.generation == id.generation
            && slot.items.is_some()
        {
            slot.projections = projections;
        }
    }

    pub(crate) fn collect_projections(
        &self,
        items: &[OutputItem<NodeId, RegionId>],
        projections: &[PreparedProjection],
        parent: NodeId,
        span_offset: usize,
        records: &mut Vec<crate::tree::template::ProjectionRecord<NodeId>>,
    ) {
        for projection in projections {
            let Some(before) = items.get(..projection.outputs.start) else {
                continue;
            };
            let Some(projected) = items.get(projection.outputs.clone()) else {
                continue;
            };
            let start = span_offset + self.span_count_in(before);
            records.push(crate::tree::template::ProjectionRecord {
                source: projection.source.clone(),
                placement: projection.placement,
                owner: projection.owner,
                parent,
                outputs: projected
                    .iter()
                    .flat_map(|item| match item {
                        OutputItem::Element(element) => smallvec::smallvec![*element],
                        OutputItem::Region(region) => self.elements(*region),
                        OutputItem::Inline(_) => SmallVec::new(),
                    })
                    .collect(),
                spans: start..start + self.span_count_in(projected),
            });
        }
        let mut offset = span_offset;
        for item in items {
            match item {
                OutputItem::Inline(_) => offset += 1,
                OutputItem::Element(_) => {}
                OutputItem::Region(region) => {
                    if let Some(slot) = self.slots.get(region.index)
                        && slot.generation == region.generation
                        && let Some(items) = &slot.items
                    {
                        self.collect_projections(items, &slot.projections, parent, offset, records);
                        offset += self.span_count_in(items);
                    }
                }
            }
        }
    }

    fn span_count_in(&self, items: &[OutputItem<NodeId, RegionId>]) -> usize {
        items
            .iter()
            .map(|item| match item {
                OutputItem::Inline(_) => 1,
                OutputItem::Element(_) => 0,
                OutputItem::Region(region) => self
                    .slots
                    .get(region.index)
                    .filter(|slot| slot.generation == region.generation)
                    .and_then(|slot| slot.items.as_ref())
                    .map_or(0, |items| self.span_count_in(items)),
            })
            .sum()
    }

    pub(crate) fn remove(&mut self, id: RegionId) {
        if let Some(slot) = self.slots.get_mut(id.index)
            && slot.generation == id.generation
            && slot.items.take().is_some()
        {
            slot.projections.clear();
            if let Some(generation) = slot.generation.checked_add(1) {
                slot.generation = generation;
                self.free.push(id.index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OutputItem, OutputRegions};
    use crate::foundation::id::NodeId;

    #[test]
    fn nested_output_keeps_empty_placements_order_and_retired_generations() {
        let mut regions = OutputRegions::default();
        let before = NodeId::from_raw(1, 0);
        let first = NodeId::from_raw(2, 0);
        let second = NodeId::from_raw(3, 0);
        let after = NodeId::from_raw(4, 0);
        let insertion = regions.insert();
        let group = regions.insert();
        regions.replace(
            group,
            [
                OutputItem::Element(before),
                OutputItem::Region(insertion),
                OutputItem::Element(after),
            ],
        );
        assert_eq!(regions.elements(group).as_slice(), [before, after]);
        regions.replace(
            insertion,
            [OutputItem::Element(first), OutputItem::Element(second)],
        );
        assert_eq!(
            regions.elements(group).as_slice(),
            [before, first, second, after]
        );
        let retired = regions.insert();
        regions.replace(retired, [OutputItem::Region(group)]);
        regions.freeze(retired);
        regions.replace(insertion, []);
        assert_eq!(regions.elements(group).as_slice(), [before, after]);
        assert_eq!(
            regions.elements(retired).as_slice(),
            [before, first, second, after]
        );
        regions.remove(insertion);
        let replacement = regions.insert();
        assert_eq!(replacement.index, insertion.index);
        assert_ne!(replacement, insertion);
        regions.replace(replacement, [OutputItem::Element(after)]);
        regions.replace(insertion, [OutputItem::Element(before)]);
        regions.remove(insertion);
        assert!(regions.elements(insertion).is_empty());
        assert_eq!(regions.single(replacement), Some(after));
        assert_eq!(regions.elements(group).as_slice(), [before, after]);
        regions.remove(group);
        assert!(regions.elements(group).is_empty());
        assert_eq!(
            regions.elements(retired).as_slice(),
            [before, first, second, after]
        );
    }
}

pub(crate) struct FrameRegion {
    pub path: Id,
    pub items: SmallVec<[OutputItem<ElementId, FrameRegionId>; 1]>,
    pub retained: Option<RegionId>,
    pub root: Option<ElementId>,
    pub projections: Vec<PreparedProjection>,
}

#[derive(Default)]
pub(crate) struct FrameRegions {
    pub entries: Vec<FrameRegion>,
}

impl FrameRegions {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn declare(
        &mut self,
        path: Id,
        items: impl IntoIterator<Item = OutputItem<ElementId, FrameRegionId>>,
        root: Option<ElementId>,
    ) -> FrameRegionId {
        let id = FrameRegionId(self.entries.len());
        self.entries.push(FrameRegion {
            path,
            items: items.into_iter().collect(),
            retained: None,
            root,
            projections: Vec::new(),
        });
        id
    }

    pub(crate) fn reused(
        &mut self,
        path: Id,
        elements: impl IntoIterator<Item = ElementId>,
        root: Option<ElementId>,
        region: RegionId,
    ) -> FrameRegionId {
        let id = self.declare(path, elements.into_iter().map(OutputItem::Element), root);
        if let Some(entry) = self.entries.get_mut(id.0) {
            entry.retained = Some(region);
        }
        id
    }

    pub(crate) fn root(&self, id: FrameRegionId) -> Option<ElementId> {
        self.entries.get(id.0)?.root
    }

    pub(crate) fn elements(&self, id: FrameRegionId) -> SmallVec<[ElementId; 1]> {
        let mut elements = SmallVec::new();
        self.collect(id, &mut elements);
        elements
    }

    fn collect(&self, id: FrameRegionId, elements: &mut SmallVec<[ElementId; 1]>) {
        if let Some(region) = self.entries.get(id.0) {
            for item in &region.items {
                match item {
                    OutputItem::Element(element) => elements.push(*element),
                    OutputItem::Inline(_) => {}
                    OutputItem::Region(region) => self.collect(*region, elements),
                }
            }
        }
    }

    pub(crate) fn index(id: FrameRegionId) -> usize {
        id.0
    }

    pub(crate) fn set_projections(
        &mut self,
        id: FrameRegionId,
        projections: Vec<PreparedProjection>,
    ) {
        if let Some(region) = self.entries.get_mut(id.0) {
            region.projections = projections;
        }
    }

    pub(crate) fn spans(&self, id: FrameRegionId) -> Vec<Rc<Span>> {
        if let Some(region) = self.entries.get(id.0) {
            return self.spans_in(&region.items);
        }
        Vec::new()
    }

    pub(crate) fn spans_in(&self, items: &[OutputItem<ElementId, FrameRegionId>]) -> Vec<Rc<Span>> {
        let mut spans = Vec::new();
        for item in items {
            match item {
                OutputItem::Inline(span) => spans.push(span.clone()),
                OutputItem::Region(region) => spans.extend(self.spans(*region)),
                OutputItem::Element(_) => {}
            }
        }
        spans
    }
}
