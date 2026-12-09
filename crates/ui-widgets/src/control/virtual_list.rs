//! Immutable collection geometry and standard virtual list/grid declarations.

use std::collections::HashMap;
use std::rc::Rc;

use ui_core::layout::virtual_axis::{FixedAxis, IndexedAxis};
use ui_core::{
    CollectionFocusMode, CollectionGeneration, Id, Identity, InteractionAttributes, Interactive,
    Keyed, NodeAttributes, NodeElement, Rect, Size, StyleAttributes, Styled, View,
    ViewportBuildError, VirtualConstraints, VirtualGeometry, VirtualViewport,
};

/// Stable keys with a shared index, prepared once when the collection changes.
#[derive(Clone, Debug, PartialEq)]
pub struct VirtualItems {
    generation: CollectionGeneration,
    keys: Vec<Id>,
    indices: HashMap<Id, usize>,
}

impl VirtualItems {
    pub fn new(keys: impl IntoIterator<Item = Id>) -> Result<Self, ViewportBuildError> {
        Self::with_generation(keys, CollectionGeneration::new())
    }

    /// Replace ordering while retaining surviving keys in this collection.
    pub fn revised(&self, keys: impl IntoIterator<Item = Id>) -> Result<Self, ViewportBuildError> {
        Self::with_generation(keys, self.generation.revised())
    }

    fn with_generation(
        keys: impl IntoIterator<Item = Id>,
        generation: CollectionGeneration,
    ) -> Result<Self, ViewportBuildError> {
        let keys: Vec<_> = keys.into_iter().collect();
        let indices: HashMap<_, _> = keys
            .iter()
            .copied()
            .enumerate()
            .map(|(index, key)| (key, index))
            .collect();
        if keys.len() != indices.len() {
            return Err(ViewportBuildError::DuplicateSlot);
        }
        Ok(Self {
            generation,
            keys,
            indices,
        })
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn generation(&self) -> CollectionGeneration {
        self.generation.clone()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn key(&self, index: usize) -> Option<Id> {
        self.keys.get(index).copied()
    }
    pub fn index(&self, identity: Id) -> Option<usize> {
        self.indices.get(&identity).copied()
    }
}

#[derive(Clone)]
struct CollectionGeometry {
    items: Rc<VirtualItems>,
    height: f32,
    gap: f32,
    padding: f32,
    columns: usize,
    column_gap: f32,
    indexed: Option<IndexedAxis>,
    natural_height: bool,
}

impl CollectionGeometry {
    fn axis(&self) -> Result<FixedAxis, ViewportBuildError> {
        FixedAxis::new(
            self.items.len().div_ceil(self.columns),
            self.height,
            self.gap,
            self.padding,
            self.padding,
        )
        .map_err(|_| ViewportBuildError::InvalidExtent)
    }

    fn width(&self, viewport: Size) -> f32 {
        ((viewport.w
            - self.padding * 2.0
            - self.columns.saturating_sub(1) as f32 * self.column_gap)
            / self.columns as f32)
            .max(0.0)
    }
}

impl VirtualGeometry for CollectionGeometry {
    fn key(&self, index: usize) -> Option<Id> {
        self.items.key(index)
    }
    fn position(&self, identity: Id) -> Option<ui_core::CollectionPosition> {
        Some(ui_core::CollectionPosition {
            index: self.items.index(identity)?,
            count: self.items.len(),
        })
    }
    fn natural_height(&self) -> bool {
        self.natural_height
    }
    fn measured(
        &self,
        sizes: &[(Id, Size)],
        _viewport: Size,
    ) -> Result<Option<Rc<dyn VirtualGeometry>>, ViewportBuildError> {
        if !self.natural_height {
            return Ok(None);
        }
        let Some(mut axis) = self.indexed.clone() else {
            return Ok(None);
        };
        let mut changed = false;
        for (key, size) in sizes {
            let Some(index) = self.items.index(*key) else {
                continue;
            };
            if !size.h.is_finite() || size.h <= 0.0 {
                return Err(ViewportBuildError::InvalidSlotGeometry);
            }
            if !axis.is_measured(index)
                || axis
                    .interval(index)
                    .is_some_and(|(_, height)| (height - size.h).abs() > 0.01)
            {
                axis = axis
                    .measured(index, size.h)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                changed = true;
            }
        }
        if !changed {
            return Ok(None);
        }
        let mut geometry = self.clone();
        geometry.indexed = Some(axis);
        Ok(Some(Rc::new(geometry)))
    }

    fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
        Ok(Size::new(
            viewport.w,
            match &self.indexed {
                Some(axis) => axis.extent(),
                None => self.axis()?.extent(),
            },
        ))
    }

    fn window(&self, viewport: Rect, overscan: f32) -> Result<Vec<Id>, ViewportBuildError> {
        if self.width(viewport.size) <= 0.0 {
            return Ok(Vec::new());
        }
        let window = match &self.indexed {
            Some(axis) => axis.window(viewport.origin.y, viewport.size.h, overscan),
            None => self
                .axis()?
                .window(viewport.origin.y, viewport.size.h, overscan),
        };
        let rows = window
            .map_err(|_| ViewportBuildError::InvalidExtent)?
            .realized;
        let start = rows.start.saturating_mul(self.columns);
        let end = rows.end.saturating_mul(self.columns).min(self.items.len());
        if end.saturating_sub(start) > 1024 {
            return Err(ViewportBuildError::SlotBudgetExceeded);
        }
        Ok(self.items.keys.get(start..end).unwrap_or_default().to_vec())
    }

    fn rectangle(&self, identity: Id, viewport: Size) -> Option<Rect> {
        let index = self.items.index(identity)?;
        let width = self.width(viewport);
        let (top, height) = match &self.indexed {
            Some(axis) => axis.interval(index)?,
            None => (
                self.padding + (index / self.columns) as f32 * (self.height + self.gap),
                self.height,
            ),
        };
        (width > 0.0).then(|| {
            Rect::new(
                self.padding + (index % self.columns) as f32 * (width + self.column_gap),
                top,
                width,
                height,
            )
        })
    }
}

type ItemBuild = Box<dyn Fn(Id, VirtualConstraints) -> View>;
type CollectionViewport = VirtualViewport<CollectionGeometry, ItemBuild>;

/// A keyed list with fixed, indexed or naturally measured row heights.
/// The builder runs only for new or changed source slots.
#[derive(Clone)]
pub struct VirtualList {
    viewport: CollectionViewport,
}

impl VirtualList {
    pub fn new(
        items: Rc<VirtualItems>,
        item_height: f32,
        build: impl Fn(usize, Id, VirtualConstraints) -> View + 'static,
    ) -> Result<Self, ViewportBuildError> {
        Self::with_geometry(items, item_height, 1, 0.0, build)
    }

    /// Use an immutable exact or estimated height index, including its gap and insets.
    ///
    /// Measurement feedback replaces the index revision explicitly; it never mutates
    /// geometry from the item builder. The index must have one interval per key.
    pub fn indexed(
        items: Rc<VirtualItems>,
        axis: IndexedAxis,
        build: impl Fn(usize, Id, VirtualConstraints) -> View + 'static,
    ) -> Result<Self, ViewportBuildError> {
        if items.len() != axis.len() {
            return Err(ViewportBuildError::InvalidExtent);
        }
        let mut list = Self::new(items, 1.0, build)?;
        Rc::make_mut(list.viewport_geometry()).indexed = Some(axis);
        Ok(list)
    }

    /// Naturally measured row heights, initially predicted by the supplied index.
    ///
    /// Rows receive a tight width and an unbounded height offer. Height must not
    /// depend on the estimated slot height or the virtual content extent.
    pub fn measured(
        items: Rc<VirtualItems>,
        estimates: IndexedAxis,
        build: impl Fn(usize, Id, VirtualConstraints) -> View + 'static,
    ) -> Result<Self, ViewportBuildError> {
        let mut list = Self::indexed(items, estimates, build)?;
        Rc::make_mut(list.viewport_geometry()).natural_height = true;
        Ok(list)
    }

    fn with_geometry(
        items: Rc<VirtualItems>,
        item_height: f32,
        columns: usize,
        column_gap: f32,
        build: impl Fn(usize, Id, VirtualConstraints) -> View + 'static,
    ) -> Result<Self, ViewportBuildError> {
        if columns == 0 || !column_gap.is_finite() || column_gap < 0.0 {
            return Err(ViewportBuildError::InvalidExtent);
        }
        let geometry = CollectionGeometry {
            items: items.clone(),
            height: item_height,
            gap: 0.0,
            padding: 0.0,
            columns,
            column_gap,
            indexed: None,
            natural_height: false,
        };
        geometry.axis()?;
        let generation = items.generation();
        let build: ItemBuild = Box::new(move |identity, rectangle| {
            items
                .index(identity)
                .map_or_else(View::empty, |index| build(index, identity, rectangle))
        });
        Ok(Self {
            viewport: VirtualViewport::new(Rc::new(geometry), Rc::new(build))
                .generation(generation),
        })
    }

    /// Space between rows; the immutable geometry snapshot changes with it.
    pub fn gap(mut self, gap: f32) -> Result<Self, ViewportBuildError> {
        let geometry = Rc::make_mut(self.viewport_geometry());
        if geometry.indexed.is_some() {
            return Err(ViewportBuildError::InvalidExtent);
        }
        geometry.gap = gap;
        geometry.axis()?;
        Ok(self)
    }

    fn viewport_geometry(&mut self) -> &mut Rc<CollectionGeometry> {
        self.viewport.geometry_mut()
    }

    pub fn padding(mut self, padding: f32) -> Result<Self, ViewportBuildError> {
        let geometry = Rc::make_mut(self.viewport_geometry());
        if geometry.indexed.is_some() {
            return Err(ViewportBuildError::InvalidExtent);
        }
        geometry.padding = padding;
        geometry.axis()?;
        Ok(self)
    }

    pub fn overscan(mut self, distance: f32) -> Self {
        self.viewport = self.viewport.overscan(distance);
        self
    }

    pub fn pin(mut self, identity: Id) -> Self {
        self.viewport = self.viewport.pin(identity);
        self
    }

    /// Declare one composite tab stop instead of a sequence of item stops.
    pub fn focus_mode(mut self, mode: CollectionFocusMode) -> Self {
        self.viewport = self.viewport.focus_mode(mode);
        self
    }
}

/// A fixed-column grid using the same scroll owner, keys and slot layout protocol.
#[derive(Clone)]
pub struct VirtualGrid {
    list: VirtualList,
}

impl VirtualGrid {
    pub fn new(
        items: Rc<VirtualItems>,
        columns: usize,
        item_height: f32,
        column_gap: f32,
        build: impl Fn(usize, Id, VirtualConstraints) -> View + 'static,
    ) -> Result<Self, ViewportBuildError> {
        Ok(Self {
            list: VirtualList::with_geometry(items, item_height, columns, column_gap, build)?,
        })
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, ViewportBuildError> {
        self.list = self.list.gap(gap)?;
        Ok(self)
    }
    pub fn padding(mut self, padding: f32) -> Result<Self, ViewportBuildError> {
        self.list = self.list.padding(padding)?;
        Ok(self)
    }
    pub fn overscan(mut self, distance: f32) -> Self {
        self.list = self.list.overscan(distance);
        self
    }
    pub fn pin(mut self, identity: Id) -> Self {
        self.list = self.list.pin(identity);
        self
    }
    pub fn focus_mode(mut self, mode: CollectionFocusMode) -> Self {
        self.list = self.list.focus_mode(mode);
        self
    }
}

macro_rules! collection_attributes {
    ($control:ty, $field:ident) => {
        impl Keyed for $control {
            fn identity_mut(&mut self) -> &mut Identity {
                self.$field.identity_mut()
            }
        }
        impl Styled for $control {
            fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
                self.$field.style_attributes_mut()
            }
        }
        impl NodeElement for $control {
            fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
                self.$field.node_attributes_mut()
            }
        }
        impl Interactive for $control {
            fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
                self.$field.interaction_attributes_mut()
            }
        }
        impl From<$control> for View {
            fn from(value: $control) -> Self {
                value.$field.into()
            }
        }
    };
}

collection_attributes!(VirtualList, viewport);
collection_attributes!(VirtualGrid, list);
