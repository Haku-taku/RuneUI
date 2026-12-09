//! Layout-driven declarations with an explicit content receiving region.

use std::any::Any;
use std::rc::Rc;

use crate::foundation::collections::{FastMap, FastSet};
use crate::layout::{Len, LenInsets};
use crate::tree::attributes::{
    Identity, InteractionAttributes, Interactive, Keyed, NodeAttributes, NodeElement,
    ParentElement, RootAttributes, StyleAttributes, Styled,
};
use crate::{Id, Point, Rect, Size};

use super::{View, ViewKind};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum VirtualLayout {
    Extent(Size),
    Slot(Id, Rect),
    MeasuredSlot(Id, Rect),
}

impl VirtualLayout {
    pub(crate) fn same_constraints(self, other: Self) -> bool {
        match (self, other) {
            (Self::Extent(left), Self::Extent(right)) => left == right,
            (Self::Slot(_, left), Self::Slot(_, right)) => left.size == right.size,
            (Self::MeasuredSlot(_, left), Self::MeasuredSlot(_, right)) => {
                left.size.w == right.size.w
            }
            _ => false,
        }
    }
}

/// Identity of one immutable collection ordering, shared across geometry revisions.
#[derive(Clone, Debug)]
pub struct CollectionGeneration {
    collection: Rc<Id>,
    revision: Rc<()>,
}

impl CollectionGeneration {
    /// Revise ordering while preserving the collection's stable item namespace.
    pub fn revised(&self) -> Self {
        Self {
            collection: self.collection.clone(),
            revision: Rc::new(()),
        }
    }

    pub(crate) fn same_collection(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.collection, &other.collection)
    }

    /// Start a new collection namespace, retiring prior item mounts.
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            collection: Rc::new(Id::from_u64(
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            )),
            revision: Rc::new(()),
        }
    }
}

impl Default for CollectionGeneration {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for CollectionGeneration {
    fn eq(&self, other: &Self) -> bool {
        self.same_collection(other) && Rc::ptr_eq(&self.revision, &other.revision)
    }
}

impl Eq for CollectionGeneration {}

/// Current local content geometry supplied by the engine after layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportSnapshot {
    pub size: Size,
    pub logical_offset: Point,
    pub applied_offset: Point,
    pub scale: f32,
}

/// Whether a lazy scroller has a range suitable for accepting scroll requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportExtentState {
    Provisional,
    Valid,
    Suspended,
    Failed(ViewportBuildError),
}

/// One stable host in virtual content coordinates.
#[derive(Clone)]
pub struct ViewportSlot {
    pub identity: Id,
    pub rectangle: Rect,
    pub content: View,
}

/// A complete extent and the finite set of hosts to realize within it.
#[derive(Clone)]
pub struct ViewportContent {
    pub extent: Size,
    pub slots: Vec<ViewportSlot>,
}

/// Why a recipe could not produce valid content for the current snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportBuildError {
    InvalidExtent,
    InvalidSlotGeometry,
    DuplicateSlot,
    SlotBudgetExceeded,
    ContentUnavailable,
    SettlementBudgetExceeded,
}

impl std::fmt::Display for ViewportBuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidExtent => "invalid virtual content extent",
            Self::InvalidSlotGeometry => "invalid virtual slot rectangle",
            Self::DuplicateSlot => "duplicate virtual slot identity",
            Self::SlotBudgetExceeded => "virtual slot working set exceeds 1024 hosts",
            Self::ContentUnavailable => "virtual content unavailable",
            Self::SettlementBudgetExceeded => {
                "virtual content settlement exceeded its update budget"
            }
        })
    }
}

impl std::error::Error for ViewportBuildError {}

pub(crate) fn validate_rectangle(rectangle: Rect, extent: Size) -> Result<(), ViewportBuildError> {
    if [
        rectangle.origin.x,
        rectangle.origin.y,
        rectangle.size.w,
        rectangle.size.h,
        rectangle.max_x(),
        rectangle.max_y(),
    ]
    .iter()
    .any(|value| !value.is_finite())
        || rectangle.size.w <= 0.0
        || rectangle.size.h <= 0.0
        || rectangle.origin.x < 0.0
        || rectangle.origin.y < 0.0
        || rectangle.max_x() <= rectangle.origin.x
        || rectangle.max_y() <= rectangle.origin.y
        || rectangle.max_x() > extent.w
        || rectangle.max_y() > extent.h
    {
        return Err(ViewportBuildError::InvalidSlotGeometry);
    }
    Ok(())
}

impl ViewportContent {
    pub(crate) fn validate(&self) -> Result<(), ViewportBuildError> {
        if [self.extent.w, self.extent.h]
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(ViewportBuildError::InvalidExtent);
        }
        if self.extent.w > 16_777_216.0 || self.extent.h > 16_777_216.0 {
            return Err(ViewportBuildError::InvalidExtent);
        }
        if self.slots.len() > 1024 {
            return Err(ViewportBuildError::SlotBudgetExceeded);
        }
        let mut identities = FastSet::default();
        for slot in &self.slots {
            validate_rectangle(slot.rectangle, self.extent)?;
            if !identities.insert(slot.identity) {
                return Err(ViewportBuildError::DuplicateSlot);
            }
        }
        Ok(())
    }

    pub(crate) fn view(
        &self,
        generation: Option<&CollectionGeneration>,
        natural_height: bool,
    ) -> View {
        let independent = generation.is_some();
        let declaration = crate::div()
            .key(generation.map_or(Id::default(), |generation| *generation.collection))
            .relative()
            .width(self.extent.w)
            .height(self.extent.h)
            .children(self.slots.iter().map(|slot| {
                let mut declaration = crate::div()
                    .key(slot.identity)
                    .absolute()
                    .width(slot.rectangle.size.w)
                    .child(slot.content.clone());
                if !independent {
                    declaration = declaration.inset(LenInsets {
                        left: Len::Px(slot.rectangle.origin.x),
                        top: Len::Px(slot.rectangle.origin.y),
                        ..LenInsets::AUTO
                    });
                }
                if !natural_height {
                    declaration = declaration.height(slot.rectangle.size.h);
                }
                let declaration = declaration.into_declaration();
                View::element(if independent {
                    declaration.virtual_layout(if natural_height {
                        VirtualLayout::MeasuredSlot(slot.identity, slot.rectangle)
                    } else {
                        VirtualLayout::Slot(slot.identity, slot.rectangle)
                    })
                } else {
                    declaration
                })
            }))
            .into_declaration();
        View::element(if independent {
            declaration.virtual_layout(VirtualLayout::Extent(self.extent))
        } else {
            declaration
        })
    }
}

/// A finite viewport whose content is declared only from current layout facts.
///
/// The recipe is pure: project application state into `inputs` before building.
/// It has no Cx and must not write signals or initiate external work.
#[derive(Clone)]
pub struct LazyViewport<Inputs, Build> {
    root: RootAttributes,
    identity: Identity,
    inputs: Rc<Inputs>,
    build: Rc<Build>,
}

impl<Inputs, Build> LazyViewport<Inputs, Build> {
    pub fn new(inputs: Inputs, build: Build) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: Rc::new(inputs),
            build: Rc::new(build),
        }
    }
}

trait Recipe: Any {
    fn inherit_measurements(
        &self,
        _source: &dyn Recipe,
        _measured: &dyn Recipe,
    ) -> Option<LazyDeclaration> {
        None
    }
    fn generation(&self) -> Option<&CollectionGeneration> {
        None
    }
    fn key_rectangle(&self, _identity: Id, _viewport: Size) -> Option<Rect> {
        None
    }
    fn key(&self, _index: usize) -> Option<Id> {
        None
    }
    fn position(&self, _identity: Id) -> Option<CollectionPosition> {
        None
    }
    fn natural_height(&self) -> bool {
        false
    }
    fn focus_mode(&self) -> CollectionFocusMode {
        CollectionFocusMode::Sequence
    }
    fn measured(
        &self,
        _sizes: &[(Id, Size)],
        _viewport: Size,
    ) -> Result<Option<LazyDeclaration>, ViewportBuildError> {
        Ok(None)
    }
    fn as_any(&self) -> &dyn Any;
    fn same(&self, other: &dyn Recipe) -> bool;
    fn build(&self, snapshot: &ViewportSnapshot) -> Result<ViewportContent, ViewportBuildError>;
    fn retained_build(
        &self,
        snapshot: &ViewportSnapshot,
        _previous: &LazyContent,
        _pins: &[Id],
    ) -> Result<ViewportContent, ViewportBuildError> {
        self.build(snapshot)
    }
    fn covers(&self, content: &LazyContent, snapshot: &ViewportSnapshot, _pins: &[Id]) -> bool {
        content.snapshot == Some(*snapshot)
    }
    fn independent_extent(&self) -> bool {
        false
    }
}

struct TypedRecipe<Inputs, Build> {
    inputs: Rc<Inputs>,
    build: Rc<Build>,
}

impl<Inputs, Build> Recipe for TypedRecipe<Inputs, Build>
where
    Inputs: PartialEq + 'static,
    Build: Fn(&Inputs, &ViewportSnapshot) -> Result<ViewportContent, ViewportBuildError> + 'static,
{
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn same(&self, other: &dyn Recipe) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.inputs == other.inputs && Rc::ptr_eq(&self.build, &other.build)
        })
    }
    fn build(&self, snapshot: &ViewportSnapshot) -> Result<ViewportContent, ViewportBuildError> {
        (self.build)(&self.inputs, snapshot)
    }
}

#[derive(Clone)]
pub(crate) struct LazyDeclaration(Rc<dyn Recipe>);

impl LazyDeclaration {
    pub(crate) fn same_collection(&self, other: &Self) -> bool {
        self.generation()
            .zip(other.generation())
            .is_some_and(|(current, previous)| current.same_collection(previous))
    }

    pub(crate) fn anchor_shift(&self, previous: &LazyContent, snapshot: ViewportSnapshot) -> Point {
        let Some(plan) = &previous.plan else {
            return Point::ZERO;
        };
        let origin = snapshot.logical_offset.y;
        let anchor = plan
            .slots
            .iter()
            .filter(|slot| slot.rectangle.max_y() > origin)
            .min_by(|left, right| left.rectangle.origin.y.total_cmp(&right.rectangle.origin.y));
        let anchor_top = anchor.map_or(origin, |slot| slot.rectangle.origin.y);
        let successor = plan
            .slots
            .iter()
            .filter(|slot| slot.rectangle.origin.y >= anchor_top)
            .filter_map(|slot| {
                self.key_rectangle(slot.identity, snapshot.size)
                    .map(|rectangle| (slot, rectangle))
            })
            .min_by(|(left, _), (right, _)| {
                left.rectangle.origin.y.total_cmp(&right.rectangle.origin.y)
            });
        let retained = successor.or_else(|| {
            plan.slots
                .iter()
                .filter(|slot| slot.rectangle.origin.y < anchor_top)
                .filter_map(|slot| {
                    self.key_rectangle(slot.identity, snapshot.size)
                        .map(|rectangle| (slot, rectangle))
                })
                .max_by(|(left, _), (right, _)| {
                    left.rectangle.origin.y.total_cmp(&right.rectangle.origin.y)
                })
        });
        retained.map_or(Point::ZERO, |(slot, rectangle)| {
            rectangle.origin - slot.rectangle.origin
        })
    }

    pub(crate) fn inherit_measurements(&self, previous: &LazyBoundary) -> Option<Self> {
        if self.same(&previous.declaration) {
            return previous.measured.clone();
        }
        self.0
            .inherit_measurements(&*previous.declaration.0, &*previous.measured.as_ref()?.0)
    }
    pub(crate) fn natural_height(&self) -> bool {
        self.0.natural_height()
    }
    pub(crate) fn focus_mode(&self) -> CollectionFocusMode {
        self.0.focus_mode()
    }
    pub(crate) fn measured(
        &self,
        sizes: &[(Id, Size)],
        viewport: Size,
    ) -> Result<Option<Self>, ViewportBuildError> {
        self.0.measured(sizes, viewport)
    }
    pub(crate) fn generation(&self) -> Option<&CollectionGeneration> {
        self.0.generation()
    }
    pub(crate) fn key_rectangle(&self, identity: Id, viewport: Size) -> Option<Rect> {
        self.0.key_rectangle(identity, viewport)
    }
    pub(crate) fn key(&self, index: usize) -> Option<Id> {
        self.0.key(index)
    }
    pub(crate) fn position(&self, identity: Id) -> Option<CollectionPosition> {
        self.0.position(identity)
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.0.same(&*other.0)
    }
    pub(crate) fn build(
        &self,
        snapshot: &ViewportSnapshot,
        previous: &LazyContent,
        pins: &[Id],
    ) -> Result<ViewportContent, ViewportBuildError> {
        let content = self.0.retained_build(snapshot, previous, pins)?;
        content.validate()?;
        Ok(content)
    }

    pub(crate) fn covers(
        &self,
        content: &LazyContent,
        snapshot: &ViewportSnapshot,
        pins: &[Id],
    ) -> bool {
        let same_recipe = content
            .recipe
            .as_ref()
            .is_some_and(|recipe| recipe.same(self));
        if content.failure.is_some() {
            return same_recipe
                && content.snapshot.is_some_and(|previous| {
                    previous.size == snapshot.size
                        && previous.scale == snapshot.scale
                        && previous.logical_offset == snapshot.logical_offset
                });
        }
        same_recipe && self.0.covers(content, snapshot, pins)
    }

    pub(crate) fn independent_extent(&self) -> bool {
        self.0.independent_extent()
    }
}

#[derive(Clone)]
pub(crate) struct LazyBoundary {
    pub declaration: LazyDeclaration,
    pub content: LazyContent,
    pub measured: Option<LazyDeclaration>,
    pub pending_failure: Option<ViewportBuildError>,
    pub measurements_invalid: bool,
    pub pending_anchor: Option<LazyContent>,
}

impl LazyBoundary {
    pub(crate) fn effective(&self) -> &LazyDeclaration {
        self.measured.as_ref().unwrap_or(&self.declaration)
    }

    pub(crate) fn pending_pinned_snapshot(
        &self,
        root: crate::NodeId,
        arena: &crate::tree::template::ElementArena,
        scale: f32,
        logical_offset: Point,
        pins: &[Id],
    ) -> Option<ViewportSnapshot> {
        let snapshot = self.current_snapshot(root, arena, scale, logical_offset)?;
        (self.pending_failure.is_some() || !self.effective().covers(&self.content, &snapshot, pins))
            .then_some(snapshot)
    }

    pub(crate) fn current_snapshot(
        &self,
        root: crate::NodeId,
        arena: &crate::tree::template::ElementArena,
        scale: f32,
        logical_offset: Point,
    ) -> Option<ViewportSnapshot> {
        if matches!(
            self.extent_state(root, arena),
            ViewportExtentState::Suspended
        ) {
            return None;
        }
        let mut ancestor = Some(root);
        while let Some(identity) = ancestor {
            let node = arena.get(identity)?;
            if node.held {
                return None;
            }
            ancestor = node.parent;
        }
        let node = arena.get(root)?;
        let geometry = &node.element.state.layout;
        if geometry.dirty {
            return None;
        }
        let inset = geometry.used_inset;
        let size = Size::new(
            geometry.border_box.size.w - inset.left - inset.right,
            geometry.border_box.size.h - inset.top - inset.bottom,
        );
        if !size.w.is_finite() || !size.h.is_finite() || size.w <= 0.0 || size.h <= 0.0 {
            return None;
        }
        Some(ViewportSnapshot {
            size,
            logical_offset,
            applied_offset: node.element.layout.scroll,
            scale,
        })
    }

    pub(crate) fn extent_state(
        &self,
        root: crate::NodeId,
        arena: &crate::tree::template::ElementArena,
    ) -> ViewportExtentState {
        let Some(node) = arena.get(root) else {
            return ViewportExtentState::Failed(ViewportBuildError::ContentUnavailable);
        };
        let mut ancestor = Some(root);
        while let Some(identity) = ancestor {
            let Some(node) = arena.get(identity) else {
                return ViewportExtentState::Failed(ViewportBuildError::ContentUnavailable);
            };
            if node.held {
                return ViewportExtentState::Failed(ViewportBuildError::ContentUnavailable);
            }
            if node.element.paint.hidden {
                return ViewportExtentState::Suspended;
            }
            ancestor = node.parent;
        }
        let geometry = &node.element.state.layout;
        if geometry.dirty {
            return ViewportExtentState::Provisional;
        }
        let inset = geometry.used_inset;
        let size = Size::new(
            geometry.border_box.size.w - inset.left - inset.right,
            geometry.border_box.size.h - inset.top - inset.bottom,
        );
        if !size.w.is_finite() || !size.h.is_finite() {
            return ViewportExtentState::Failed(ViewportBuildError::InvalidExtent);
        }
        if size.w <= 0.0 || size.h <= 0.0 {
            return ViewportExtentState::Suspended;
        }
        if !self
            .content
            .recipe
            .as_ref()
            .is_some_and(|recipe| recipe.same(self.effective()))
            || self
                .content
                .snapshot
                .is_none_or(|snapshot| snapshot.size != size)
        {
            return ViewportExtentState::Provisional;
        }
        match self.content.failure {
            Some(error) => ViewportExtentState::Failed(error),
            None if self.content.plan.is_some() => ViewportExtentState::Valid,
            None => ViewportExtentState::Provisional,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct LazyContent {
    pub plan: Option<Rc<ViewportContent>>,
    pub snapshot: Option<ViewportSnapshot>,
    pub recipe: Option<LazyDeclaration>,
    pub failure: Option<ViewportBuildError>,
}

impl LazyContent {
    pub(crate) fn view(&self) -> View {
        View {
            kind: ViewKind::LazyContent(self.clone()),
            ..View::empty()
        }
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (&self.plan, &other.plan) {
            (Some(left), Some(right)) => Rc::ptr_eq(left, right),
            (None, None) => self.snapshot == other.snapshot && self.failure == other.failure,
            _ => false,
        }
    }
}

impl crate::tree::template::NodeHooks for LazyContent {
    fn on_mount(&self, _: &mut crate::Cx<'_>) {}
    fn on_unmount(&self, _: &mut crate::Cx<'_>) {}
}

impl crate::tree::template::NodeRebuild for LazyContent {
    fn rebuild(&self) -> View {
        self.view()
    }
}

impl<Inputs, Build> Keyed for LazyViewport<Inputs, Build> {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}
impl<Inputs, Build> Styled for LazyViewport<Inputs, Build> {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}
impl<Inputs, Build> NodeElement for LazyViewport<Inputs, Build> {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}
impl<Inputs, Build> Interactive for LazyViewport<Inputs, Build> {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}
impl<Inputs, Build> From<LazyViewport<Inputs, Build>> for View
where
    Inputs: PartialEq + 'static,
    Build: Fn(&Inputs, &ViewportSnapshot) -> Result<ViewportContent, ViewportBuildError> + 'static,
{
    fn from(value: LazyViewport<Inputs, Build>) -> Self {
        View {
            common: Rc::new(value.root),
            identity: value.identity,
            kind: ViewKind::Lazy(LazyDeclaration(Rc::new(TypedRecipe {
                inputs: value.inputs,
                build: value.build,
            }))),
            ..View::empty()
        }
    }
}

/// Immutable collection geometry in content coordinates, independent of mounted items.
pub trait VirtualGeometry: 'static {
    fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError>;
    fn window(&self, viewport: Rect, overscan: f32) -> Result<Vec<Id>, ViewportBuildError>;
    fn rectangle(&self, identity: Id, viewport: Size) -> Option<Rect>;
    /// The key at a logical index, independent of realization.
    fn key(&self, _index: usize) -> Option<Id> {
        None
    }
    /// Logical order for list semantics; index is zero-based and less than count.
    fn position(&self, _identity: Id) -> Option<CollectionPosition> {
        None
    }
    /// Measure item height naturally with a tight slot width.
    fn natural_height(&self) -> bool {
        false
    }
    /// Return a new immutable geometry revision when observed heights change.
    fn measured(
        &self,
        _sizes: &[(Id, Size)],
        _viewport: Size,
    ) -> Result<Option<Rc<dyn VirtualGeometry>>, ViewportBuildError> {
        Ok(None)
    }
}

/// An item's logical position, independent of realization and overscan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollectionPosition {
    pub index: usize,
    pub count: usize,
}

/// How a virtual collection presents its items to sequential focus navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollectionFocusMode {
    /// Every focusable item is its own tab stop; Tab bridges realized windows.
    #[default]
    Sequence,
    /// The collection is one tab stop entered at its last focused item; arrows
    /// move between items and Tab leaves the collection.
    Composite,
}

/// Content constraints exclude placement; natural-height items have no tight height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VirtualConstraints {
    pub width: f32,
    pub height: Option<f32>,
}

/// A collection viewport sharing ordinary engine scrolling and keyed element lifetimes.
///
/// Geometry and builder are immutable snapshots. Replace either Rc when its inputs
/// change; cloning this declaration retains its source revision and item descriptions.
pub struct VirtualViewport<Geometry, Build> {
    generation: CollectionGeneration,
    root: RootAttributes,
    identity: Identity,
    geometry: Rc<Geometry>,
    build: Rc<Build>,
    overscan: f32,
    pins: Vec<Id>,
    focus_mode: CollectionFocusMode,
}

impl<Geometry, Build> Clone for VirtualViewport<Geometry, Build> {
    fn clone(&self) -> Self {
        Self {
            generation: self.generation.clone(),
            root: self.root.clone(),
            identity: self.identity.clone(),
            geometry: self.geometry.clone(),
            build: self.build.clone(),
            overscan: self.overscan,
            pins: self.pins.clone(),
            focus_mode: self.focus_mode,
        }
    }
}

impl<Geometry, Build> VirtualViewport<Geometry, Build> {
    /// Replace immutable geometry through copy-on-write before mounting a declaration.
    pub fn geometry_mut(&mut self) -> &mut Rc<Geometry> {
        &mut self.geometry
    }
    pub fn new(geometry: Rc<Geometry>, build: Rc<Build>) -> Self {
        Self {
            generation: CollectionGeneration::new(),
            root: RootAttributes::default(),
            identity: Identity::default(),
            geometry,
            build,
            overscan: 0.0,
            pins: Vec::new(),
            focus_mode: CollectionFocusMode::Sequence,
        }
    }

    /// Keep key requests valid across geometry revisions of the same collection.
    pub fn generation(mut self, generation: CollectionGeneration) -> Self {
        self.generation = generation;
        self
    }

    pub fn overscan(mut self, distance: f32) -> Self {
        self.overscan = distance;
        self
    }

    /// Retain semantic active items without scrolling them into view.
    pub fn pin(mut self, identity: Id) -> Self {
        if !self.pins.contains(&identity) {
            self.pins.push(identity);
        }
        self
    }

    /// Choose whether the collection is one composite tab stop or a sequence of stops.
    pub fn focus_mode(mut self, mode: CollectionFocusMode) -> Self {
        self.focus_mode = mode;
        self
    }
}

impl<Geometry, Build> Keyed for VirtualViewport<Geometry, Build> {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}
impl<Geometry, Build> Styled for VirtualViewport<Geometry, Build> {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}
impl<Geometry, Build> NodeElement for VirtualViewport<Geometry, Build> {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}
impl<Geometry, Build> Interactive for VirtualViewport<Geometry, Build> {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}

struct CollectionRecipe<Build> {
    generation: CollectionGeneration,
    geometry: Rc<dyn VirtualGeometry>,
    build: Rc<Build>,
    overscan: f32,
    pins: Vec<Id>,
    focus_mode: CollectionFocusMode,
}

impl<Build> CollectionRecipe<Build> {
    fn required(
        &self,
        snapshot: &ViewportSnapshot,
        overscan: f32,
        pins: &[Id],
    ) -> Result<Vec<Id>, ViewportBuildError> {
        if !overscan.is_finite() || overscan < 0.0 {
            return Err(ViewportBuildError::InvalidExtent);
        }
        let mut identities = self.geometry.window(
            Rect::from_origin_size(snapshot.applied_offset, snapshot.size),
            overscan,
        )?;
        let mut unique: FastSet<_> = identities.iter().copied().collect();
        if unique.len() != identities.len() {
            return Err(ViewportBuildError::DuplicateSlot);
        }
        for identity in self.pins.iter().chain(pins) {
            if self.geometry.rectangle(*identity, snapshot.size).is_some()
                && unique.insert(*identity)
            {
                identities.push(*identity);
            }
        }
        if identities.len() > 1024 {
            return Err(ViewportBuildError::SlotBudgetExceeded);
        }
        Ok(identities)
    }
}

impl<Build> Recipe for CollectionRecipe<Build>
where
    Build: Fn(Id, VirtualConstraints) -> View + 'static,
{
    fn inherit_measurements(
        &self,
        source: &dyn Recipe,
        measured: &dyn Recipe,
    ) -> Option<LazyDeclaration> {
        let source = source.as_any().downcast_ref::<Self>()?;
        let measured = measured.as_any().downcast_ref::<Self>()?;
        (self.generation == source.generation
            && Rc::ptr_eq(&self.geometry, &source.geometry)
            && Rc::ptr_eq(&self.build, &source.build))
        .then(|| {
            LazyDeclaration(Rc::new(Self {
                generation: self.generation.clone(),
                geometry: measured.geometry.clone(),
                build: self.build.clone(),
                overscan: self.overscan,
                pins: self.pins.clone(),
                focus_mode: self.focus_mode,
            }))
        })
    }
    fn natural_height(&self) -> bool {
        self.geometry.natural_height()
    }
    fn focus_mode(&self) -> CollectionFocusMode {
        self.focus_mode
    }
    fn measured(
        &self,
        sizes: &[(Id, Size)],
        viewport: Size,
    ) -> Result<Option<LazyDeclaration>, ViewportBuildError> {
        let Some(geometry) = self.geometry.measured(sizes, viewport)? else {
            return Ok(None);
        };
        ViewportContent {
            extent: geometry.extent(viewport)?,
            slots: Vec::new(),
        }
        .validate()?;
        Ok(Some(LazyDeclaration(Rc::new(Self {
            generation: self.generation.clone(),
            geometry,
            build: self.build.clone(),
            overscan: self.overscan,
            pins: self.pins.clone(),
            focus_mode: self.focus_mode,
        }))))
    }
    fn generation(&self) -> Option<&CollectionGeneration> {
        Some(&self.generation)
    }
    fn key_rectangle(&self, identity: Id, viewport: Size) -> Option<Rect> {
        self.geometry.rectangle(identity, viewport)
    }
    fn key(&self, index: usize) -> Option<Id> {
        self.geometry.key(index)
    }
    fn position(&self, identity: Id) -> Option<CollectionPosition> {
        self.geometry.position(identity)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn same(&self, other: &dyn Recipe) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.generation == other.generation
                && Rc::ptr_eq(&self.geometry, &other.geometry)
                && Rc::ptr_eq(&self.build, &other.build)
                && self.overscan == other.overscan
                && self.pins == other.pins
                && self.focus_mode == other.focus_mode
        })
    }
    fn independent_extent(&self) -> bool {
        true
    }
    fn build(&self, snapshot: &ViewportSnapshot) -> Result<ViewportContent, ViewportBuildError> {
        self.retained_build(snapshot, &LazyContent::default(), &[])
    }
    fn retained_build(
        &self,
        snapshot: &ViewportSnapshot,
        previous: &LazyContent,
        pins: &[Id],
    ) -> Result<ViewportContent, ViewportBuildError> {
        let previous_recipe = previous
            .recipe
            .as_ref()
            .and_then(|recipe| recipe.0.as_any().downcast_ref::<Self>());
        let reusable = previous_recipe.is_some_and(|recipe| {
            self.generation == recipe.generation
                && Rc::ptr_eq(&self.build, &recipe.build)
                && self.geometry.natural_height() == recipe.geometry.natural_height()
        });
        let retained: FastMap<_, _> = previous
            .plan
            .iter()
            .flat_map(|plan| plan.slots.iter())
            .map(|slot| (slot.identity, slot))
            .collect();
        let extent = self.geometry.extent(snapshot.size)?;
        let slots = self
            .required(snapshot, self.overscan, pins)?
            .into_iter()
            .map(|identity| {
                let rectangle = self
                    .geometry
                    .rectangle(identity, snapshot.size)
                    .ok_or(ViewportBuildError::InvalidSlotGeometry)?;
                let constraints = VirtualConstraints {
                    width: rectangle.size.w,
                    height: (!self.geometry.natural_height()).then_some(rectangle.size.h),
                };
                let position = self.geometry.position(identity);
                if position.is_some_and(|position| position.index >= position.count) {
                    return Err(ViewportBuildError::InvalidSlotGeometry);
                }
                let content = retained
                    .get(&identity)
                    .filter(|slot| {
                        reusable
                            && previous_recipe.and_then(|recipe| recipe.geometry.position(identity))
                                == position
                            && slot.rectangle.size.w == constraints.width
                            && constraints
                                .height
                                .is_none_or(|height| slot.rectangle.size.h == height)
                    })
                    .map_or_else(
                        || {
                            let content = (self.build)(identity, constraints);
                            let mut content = View::from(View::reactive(move |_| content.clone()));
                            if let Some(position) = position {
                                Rc::make_mut(&mut content.common)
                                    .interaction
                                    .values
                                    .semantics = crate::Semantics {
                                    position_in_set: Some(position.index + 1),
                                    set_size: Some(position.count),
                                    ..Default::default()
                                };
                            }
                            content
                        },
                        |slot| slot.content.clone(),
                    );
                Ok(ViewportSlot {
                    identity,
                    rectangle,
                    content,
                })
            })
            .collect::<Result<Vec<_>, ViewportBuildError>>()?;
        Ok(ViewportContent { extent, slots })
    }
    fn covers(&self, content: &LazyContent, snapshot: &ViewportSnapshot, pins: &[Id]) -> bool {
        if content.failure.is_some() {
            return content.snapshot == Some(*snapshot);
        }
        let Some(previous) = content.snapshot else {
            return false;
        };
        let Some(plan) = &content.plan else {
            return false;
        };
        if previous.size != snapshot.size
            || previous.scale != snapshot.scale
            || self.geometry.extent(snapshot.size).ok() != Some(plan.extent)
        {
            return false;
        }
        if !snapshot.applied_offset.x.is_finite() || !snapshot.applied_offset.y.is_finite() {
            return false;
        }
        let slots: FastMap<_, _> = plan
            .slots
            .iter()
            .map(|slot| (slot.identity, slot.rectangle))
            .collect();
        self.required(snapshot, 0.0, pins).is_ok_and(|identities| {
            identities.into_iter().all(|identity| {
                slots.get(&identity).copied() == self.geometry.rectangle(identity, snapshot.size)
            })
        })
    }
}

impl<Geometry, Build> From<VirtualViewport<Geometry, Build>> for View
where
    Geometry: VirtualGeometry,
    Build: Fn(Id, VirtualConstraints) -> View + 'static,
{
    fn from(value: VirtualViewport<Geometry, Build>) -> Self {
        View {
            common: Rc::new(value.root),
            identity: value.identity,
            kind: ViewKind::Lazy(LazyDeclaration(Rc::new(CollectionRecipe {
                generation: value.generation,
                geometry: value.geometry,
                build: value.build,
                overscan: value.overscan,
                pins: value.pins,
                focus_mode: value.focus_mode,
            }))),
            ..View::empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Overflow;
    use crate::layout::engine::LayoutStore;
    use crate::{AnimStore, Constraints, Cx, EventKind, LayoutEngine, Reconciler};

    #[test]
    fn virtual_coverage_retains_builds_and_lays_out_only_new_slots() {
        struct Rows {
            shift: usize,
        }
        impl VirtualGeometry for Rows {
            fn position(&self, identity: Id) -> Option<CollectionPosition> {
                (0..100usize)
                    .find(|index| Id::of(index + self.shift) == identity)
                    .map(|index| CollectionPosition { index, count: 100 })
            }
            fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
                Ok(Size::new(viewport.w, 2000.0))
            }
            fn window(&self, viewport: Rect, overscan: f32) -> Result<Vec<Id>, ViewportBuildError> {
                let axis =
                    crate::layout::virtual_axis::FixedAxis::new(100, 20.0, 0.0, 0.0, 0.0).unwrap();
                Ok(axis
                    .window(viewport.origin.y, viewport.size.h, overscan)
                    .unwrap()
                    .realized
                    .map(|index| Id::of(index + self.shift))
                    .collect())
            }
            fn rectangle(&self, identity: Id, viewport: Size) -> Option<Rect> {
                (0..100usize)
                    .find(|index| Id::of(index + self.shift) == identity)
                    .map(|index| Rect::new(0.0, index as f32 * 20.0, viewport.w, 20.0))
            }
        }
        struct Leaf {
            calls: Rc<std::cell::Cell<usize>>,
        }
        impl crate::Content for Leaf {
            type State = ();
            fn create_state(&self) {}
            fn update_state(&self, _: &Self, _: &mut ()) -> crate::ContentChanges {
                crate::ContentChanges::empty()
            }
            fn measure(&self, _: &mut (), _: &mut crate::MeasureCtx<'_>) -> crate::Measured {
                self.calls.set(self.calls.get() + 1);
                crate::Measured {
                    content: Size::new(60.0, 12.0),
                    min: Size::new(60.0, 12.0),
                    max: Size::new(60.0, 12.0),
                    baseline: 8.0,
                }
            }
            fn paint(&self, _: &(), _: &mut crate::PaintCtx<'_>) {}
        }
        let builds = Rc::new(std::cell::Cell::new(0));
        let measured = Rc::new(std::cell::Cell::new(0));
        let observed_builds = builds.clone();
        let observed_measured = measured.clone();
        let viewport = VirtualViewport::new(
            Rc::new(Rows { shift: 0 }),
            Rc::new(move |identity, _: VirtualConstraints| {
                observed_builds.set(observed_builds.get() + 1);
                crate::div()
                    .node_id(identity)
                    .child(View::content(Leaf {
                        calls: observed_measured.clone(),
                    }))
                    .into()
            }),
        )
        .overscan(40.0)
        .width(100.0)
        .height(40.0);
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 100, 40, 0.0, 0.0, 1.0, None);
        reconciler.render(viewport.clone(), &mut cx);
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        let bounds = Rect::new(0.0, 0.0, 100.0, 40.0);
        engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
        assert!(!reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        assert_eq!(builds.get(), 4);
        let extent_host = LayoutStore::layout_children(&reconciler, root)
            .into_iter()
            .find(|identity| LayoutStore::virtual_extent(&reconciler, *identity).is_some())
            .unwrap();
        let exports = LayoutStore::view(&reconciler, extent_host).unwrap();
        assert_eq!(exports.min_content, Size::new(100.0, 2000.0));
        assert_eq!(exports.max_content, Size::new(100.0, 2000.0));
        assert_eq!(exports.baseline, 0.0);
        let before = measured.get();
        let overlap = LayoutStore::find_by_id(&reconciler, Id::of(3usize)).unwrap();
        let semantics = &reconciler
            .node(overlap)
            .unwrap()
            .element
            .interaction
            .semantics;
        assert_eq!(semantics.position_in_set, Some(4));
        assert_eq!(semantics.set_size, Some(100));
        LayoutStore::set_scroll(&mut reconciler, root, Point::new(0.0, 25.0));
        engine.refresh_geometry(&mut reconciler, root, bounds);
        assert!(
            !reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap(),
            "retained coverage must be sufficient"
        );
        assert!(reconciler.viewports_ready_for_paint(1.0, &[]));
        assert_eq!(
            measured.get(),
            before,
            "offset-only scrolling must not measure rows"
        );
        let pinned = LayoutStore::find_by_id(&reconciler, Id::of(0usize)).unwrap();
        reconciler.set_virtual_pins([pinned]);
        LayoutStore::set_scroll(&mut reconciler, root, Point::new(0.0, 80.0));
        engine.refresh_geometry(&mut reconciler, root, bounds);
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        assert!(
            !reconciler.has_pending_layout(),
            "slot membership cannot invalidate parent exports"
        );
        assert_eq!(
            builds.get(),
            8,
            "only four newly entering descriptions are built"
        );
        assert_eq!(
            LayoutStore::find_by_id(&reconciler, Id::of(3usize)),
            Some(overlap)
        );
        assert_eq!(
            LayoutStore::find_by_id(&reconciler, Id::of(0usize)),
            Some(pinned)
        );
        assert!(
            !reconciler.within_held(pinned),
            "the interaction owner must remain live, not merely retained for exit"
        );
        LayoutStore::set_scroll(&mut reconciler, root, Point::new(0.0, 80.0));
        engine.refresh_geometry(&mut reconciler, root, bounds);
        assert!(reconciler.viewports_ready_for_paint(1.0, &[]));
        let after = measured.get();
        assert!(after > before, "new slots must be laid out");
        engine.refresh_geometry(&mut reconciler, root, bounds);
        assert_eq!(
            measured.get(),
            after,
            "clean retained slots must keep their layouts"
        );
        assert_eq!(
            reconciler.node(overlap).unwrap().visual_rect().origin.y,
            -20.0
        );
        let survivor = LayoutStore::find_by_id(&reconciler, Id::of(5usize)).unwrap();
        let revision = viewport.generation.revised();
        let mut revised = viewport.clone().generation(revision.clone());
        *revised.geometry_mut() = Rc::new(Rows { shift: 1 });
        reconciler.render(revised, &mut cx);
        LayoutStore::set_scroll(&mut reconciler, root, Point::new(0.0, 80.0));
        engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        assert_eq!(
            LayoutStore::find_by_id(&reconciler, Id::of(5usize)),
            Some(survivor),
            "surviving stable keys must keep their mounts across an ordering revision"
        );
        assert!(
            !reconciler.within_held(survivor),
            "a surviving interaction mount remains live"
        );
        assert_ne!(
            revision, viewport.generation,
            "old requests cannot cross revisions"
        );
    }

    #[test]
    fn lazy_realization_uses_current_geometry_and_keeps_overlapping_hosts() {
        let calls = Rc::new(std::cell::Cell::new(0));
        let observed = Rc::clone(&calls);
        let viewport = LazyViewport::new(
            100usize,
            move |count: &usize, snapshot: &ViewportSnapshot| {
                observed.set(observed.get() + 1);
                let axis = crate::layout::virtual_axis::FixedAxis::new(*count, 20.0, 0.0, 0.0, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                let window = axis
                    .window(snapshot.applied_offset.y, snapshot.size.h, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                Ok(ViewportContent {
                    extent: Size::new(snapshot.size.w, axis.extent()),
                    slots: window
                        .realized
                        .map(|index| ViewportSlot {
                            identity: Id::of(index),
                            rectangle: Rect::new(0.0, index as f32 * 20.0, snapshot.size.w, 20.0),
                            content: crate::div().node_id(Id::of(("lazy-item", index))).into(),
                        })
                        .collect(),
                })
            },
        )
        .width(100.0)
        .height(40.0)
        .on(EventKind::Click, |_| {});
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 100, 40, 0.0, 0.0, 1.0, None);
        reconciler.render(viewport, &mut cx);
        assert_eq!(calls.get(), 0, "the recipe must not run before layout");
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(100.0, 40.0)),
        );
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(100.0, 40.0)),
        );
        let first = LayoutStore::find_by_id(&reconciler, Id::of(("lazy-item", 0usize))).unwrap();
        let overlap = LayoutStore::find_by_id(&reconciler, Id::of(("lazy-item", 1usize))).unwrap();
        assert!(!reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        LayoutStore::set_scroll(&mut reconciler, root, Point::new(0.0, 20.0));
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        assert_eq!(
            LayoutStore::find_by_id(&reconciler, Id::of(("lazy-item", 1usize))),
            Some(overlap)
        );
        assert!(
            reconciler.node(first).is_none() || reconciler.within_held(first),
            "removed content must no longer be live, including beneath a retired host"
        );
        assert!(LayoutStore::find_by_id(&reconciler, Id::of(("lazy-item", 2usize))).is_some());
        assert_eq!(
            reconciler.root(),
            Some(root),
            "realization must preserve the handler owner"
        );
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn nested_recipes_wait_for_stale_ancestors_before_using_geometry() {
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let outer_calls = Rc::clone(&calls);
        let viewport = LazyViewport::new((), move |_: &(), snapshot: &ViewportSnapshot| {
            outer_calls.borrow_mut().push("outer");
            let inner_calls = Rc::clone(&outer_calls);
            Ok(ViewportContent {
                extent: Size::new(100.0, 80.0),
                slots: if snapshot.scale == 1.0 {
                    vec![ViewportSlot {
                        identity: Id::str("nested-host"),
                        rectangle: Rect::new(0.0, 0.0, 100.0, 40.0),
                        content: LazyViewport::new((), move |_: &(), _: &ViewportSnapshot| {
                            inner_calls.borrow_mut().push("inner");
                            Ok(ViewportContent {
                                extent: Size::new(100.0, 40.0),
                                slots: Vec::new(),
                            })
                        })
                        .width(100.0)
                        .height(40.0)
                        .into(),
                    }]
                } else {
                    Vec::new()
                },
            })
        })
        .width(100.0)
        .height(80.0);
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 100, 80, 0.0, 0.0, 1.0, None);
        reconciler.render(viewport, &mut cx);
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        for _ in 0..3 {
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(100.0, 80.0)),
            );
            reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap();
        }
        assert_eq!(*calls.borrow(), ["outer", "inner"]);
        assert!(reconciler.realize_viewports(&mut cx, 2.0, &[]).unwrap());
        assert_eq!(
            *calls.borrow(),
            ["outer", "inner", "outer"],
            "an invalidated descendant must not run before its ancestor removes it"
        );
    }

    #[test]
    fn invalid_lazy_content_fails_locally_and_retries_only_after_inputs_change() {
        fn viewport(invalid: bool, calls: Rc<std::cell::Cell<usize>>) -> View {
            LazyViewport::new(
                invalid,
                move |invalid: &bool, snapshot: &ViewportSnapshot| {
                    calls.set(calls.get() + 1);
                    Ok(ViewportContent {
                        extent: snapshot.size,
                        slots: vec![ViewportSlot {
                            identity: Id::str("content-slot"),
                            rectangle: Rect::new(0.0, 0.0, 100.0, 40.0),
                            content: if *invalid {
                                crate::div().child(crate::span("invalid receiver")).into()
                            } else {
                                crate::div().node_id(Id::str("valid-content")).into()
                            },
                        }],
                    })
                },
            )
            .width(100.0)
            .height(40.0)
            .into()
        }

        let calls = Rc::new(std::cell::Cell::new(0));
        let good_calls = Rc::new(std::cell::Cell::new(0));
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 200, 40, 0.0, 0.0, 1.0, None);
        let sibling = viewport(false, good_calls);
        reconciler.render(
            crate::div()
                .row()
                .child(viewport(true, Rc::clone(&calls)))
                .child(sibling.clone()),
            &mut cx,
        );
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(200.0, 40.0)),
        );
        assert_eq!(reconciler.realize_viewports(&mut cx, 1.0, &[]), Ok(true));
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(200.0, 40.0)),
        );
        let failed = reconciler
            .inspect()
            .scopes()
            .filter_map(|scope| scope.lazy_viewport())
            .find(|state| state.failure.is_some())
            .unwrap();
        assert_eq!(
            failed.extent_state,
            ViewportExtentState::Failed(ViewportBuildError::ContentUnavailable)
        );
        assert_eq!(failed.slot_count, 0);
        assert!(LayoutStore::find_by_id(&reconciler, Id::str("valid-content")).is_some());
        assert_eq!(reconciler.realize_viewports(&mut cx, 1.0, &[]), Ok(false));
        assert_eq!(calls.get(), 1);
        reconciler.render(
            crate::div()
                .row()
                .child(viewport(false, Rc::clone(&calls)))
                .child(sibling),
            &mut cx,
        );
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(200.0, 40.0)),
        );
        assert_eq!(reconciler.realize_viewports(&mut cx, 1.0, &[]), Ok(true));
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(200.0, 40.0)),
        );
        assert!(
            reconciler
                .inspect()
                .scopes()
                .filter_map(|scope| scope.lazy_viewport())
                .all(|state| state.extent_state == ViewportExtentState::Valid)
        );
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn viewport_plans_reject_outside_and_unrepresentable_slots() {
        let rectangles = [
            Rect::new(-1.0, 0.0, 1.0, 1.0),
            Rect::new(0.0, -1.0, 1.0, 1.0),
            Rect::new(99.0, 0.0, 2.0, 1.0),
            Rect::new(0.0, 79.0, 1.0, 2.0),
            Rect::new(0.0, 0.0, f32::NAN, 1.0),
            Rect::new(0.0, 0.0, 1.0, 0.0),
            Rect::new(0.0, 16_777_216.0, 1.0, 0.25),
        ];
        let outcomes: Vec<_> = rectangles
            .into_iter()
            .map(|rectangle| {
                ViewportContent {
                    extent: Size::new(
                        100.0,
                        if rectangle.origin.y > 80.0 {
                            16_777_216.0
                        } else {
                            80.0
                        },
                    ),
                    slots: vec![ViewportSlot {
                        identity: Id::str("row"),
                        rectangle,
                        content: View::empty(),
                    }],
                }
                .validate()
            })
            .collect();
        assert_eq!(
            outcomes,
            vec![Err(ViewportBuildError::InvalidSlotGeometry); rectangles.len()],
            "negative origins, extent overflow and collapsed f32 ends must all be rejected"
        );
    }

    #[test]
    fn a_measured_slot_keeps_the_viewport_width_and_its_full_height() {
        use crate::layout::virtual_axis::IndexedAxis;
        #[derive(Clone)]
        struct Rows(IndexedAxis);
        impl VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
                Ok(Size::new(viewport.w, self.0.extent()))
            }
            fn window(
                &self,
                rectangle: Rect,
                overscan: f32,
            ) -> Result<Vec<Id>, ViewportBuildError> {
                Ok(self
                    .0
                    .window(rectangle.origin.y, rectangle.size.h, overscan)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, key: Id, viewport: Size) -> Option<Rect> {
                let index = (0..10usize).find(|index| Id::of(index) == key)?;
                let (top, height) = self.0.interval(index)?;
                Some(Rect::new(0.0, top, viewport.w, height))
            }
            fn natural_height(&self) -> bool {
                true
            }
            fn measured(
                &self,
                sizes: &[(Id, Size)],
                _: Size,
            ) -> Result<Option<Rc<dyn VirtualGeometry>>, ViewportBuildError> {
                let mut axis = self.0.clone();
                let mut changed = false;
                for (key, size) in sizes {
                    let Some(index) = (0..10usize).find(|index| Id::of(index) == *key) else {
                        continue;
                    };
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
                Ok(changed.then(|| Rc::new(Self(axis)) as Rc<dyn VirtualGeometry>))
            }
        }
        let viewport = VirtualViewport::new(
            Rc::new(Rows(
                IndexedAxis::estimated(10, 20.0, 0.0, 0.0, 0.0).unwrap(),
            )),
            Rc::new(|key, _: VirtualConstraints| {
                crate::div()
                    .node_id(key)
                    .padding(7.0)
                    .width(100.0)
                    .child(View::text(
                        "a row whose text wraps keeps every line it was given and the list \
                         remembers the height layout measured",
                    ))
                    .into()
            }),
        )
        .width(120.0)
        .height(100.0)
        .padding(6.0);
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 120, 100, 0.0, 0.0, 1.0, None);
        reconciler.render(viewport.clone(), &mut cx);
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        let bounds = Rect::new(0.0, 0.0, 120.0, 100.0);
        for _ in 0..4 {
            engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
            let _ = reconciler.realize_viewports(&mut cx, 1.0, &[]);
            let _ = reconciler.measure_virtual_viewports(1.0, &[]);
        }
        let host = LayoutStore::layout_children(&reconciler, root)
            .into_iter()
            .find(|node| LayoutStore::virtual_extent(&reconciler, *node).is_some())
            .unwrap();
        let host_geometry = LayoutStore::geometry(&reconciler, host).unwrap();
        let root_geometry = LayoutStore::geometry(&reconciler, root).unwrap();
        let viewport_width = root_geometry.rect.size.w
            - root_geometry.used_inset.left
            - root_geometry.used_inset.right;
        assert_eq!(host_geometry.rect.size.w, viewport_width);
        assert_eq!(
            LayoutStore::virtual_extent(&reconciler, host),
            Some(Size::new(viewport_width, 1079.9999))
        );
        for slot in LayoutStore::layout_children(&reconciler, host) {
            let geometry = LayoutStore::geometry(&reconciler, slot).unwrap();
            assert_eq!(geometry.clip.x, Overflow::Visible);
            assert_eq!(geometry.clip.y, Overflow::Visible);
            let child = LayoutStore::layout_children(&reconciler, slot)
                .into_iter()
                .find_map(|child| LayoutStore::geometry(&reconciler, child))
                .expect("the slot content is laid out");
            assert!(
                child.rect.size.h <= geometry.rect.size.h + f32::EPSILON,
                "a measured slot must be tall enough for its content"
            );
        }
    }

    #[test]
    fn a_virtual_slot_does_not_clip_its_focus_ring() {
        struct Rows;
        impl VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
                Ok(Size::new(viewport.w, 40.0))
            }
            fn window(&self, rectangle: Rect, _: f32) -> Result<Vec<Id>, ViewportBuildError> {
                let axis = crate::layout::virtual_axis::FixedAxis::new(2, 20.0, 0.0, 0.0, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                Ok(axis
                    .window(rectangle.origin.y, rectangle.size.h, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, key: Id, viewport: Size) -> Option<Rect> {
                let index = (0..2usize).find(|index| Id::of(*index) == key)?;
                Some(Rect::new(0.0, index as f32 * 20.0, viewport.w, 20.0))
            }
        }
        let viewport = VirtualViewport::new(
            Rc::new(Rows),
            Rc::new(|key, _: VirtualConstraints| {
                crate::div().node_id(key).width(100.0).height(20.0).into()
            }),
        )
        .width(100.0)
        .height(40.0);
        let mut reconciler = Reconciler::new();
        let mut animation = AnimStore::new();
        let mut cx = Cx::new(&mut animation, 0, 100, 40, 0.0, 0.0, 1.0, None);
        reconciler.render(viewport, &mut cx);
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        let bounds = Rect::new(0.0, 0.0, 100.0, 40.0);
        engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
        let _ = reconciler.realize_viewports(&mut cx, 1.0, &[]);
        engine.solve(&mut reconciler, root, Constraints::loose(bounds.size));
        let host = LayoutStore::layout_children(&reconciler, root)
            .into_iter()
            .find(|node| LayoutStore::virtual_extent(&reconciler, *node).is_some())
            .unwrap();
        for slot in LayoutStore::layout_children(&reconciler, host) {
            let geometry = LayoutStore::geometry(&reconciler, slot).unwrap();
            assert_eq!(
                geometry.clip.x,
                Overflow::Visible,
                "a horizontal slot clip cuts the focus ring"
            );
            assert_eq!(
                geometry.clip.y,
                Overflow::Visible,
                "a vertical slot clip cuts the focus ring"
            );
        }
    }
}
