//! Read-only views of committed build scopes, elements and slot insertions.

use std::ops::Range;

use crate::foundation::collections::FastMap;
use crate::foundation::id::{Id, NodeId};
use crate::tree::slot::SlotName;
use crate::tree::template::{BuildScope, ElementArena, Node, ProjectionRecord, ROOT_SCOPE};
use crate::view::StyleFacts;

/// A build path, not a persistent instance handle or an event route.
///
/// Removal followed by a new build may use the same path for a new instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopePath(Id);

impl ScopePath {
    /// The engine path used for diagnostic correlation, not lifecycle identity.
    pub const fn as_id(self) -> Id {
        self.0
    }
}

/// The kind of a build boundary, independent of its output element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScopeKind {
    Element,
    Component,
    Reactive,
    Provider,
    Focus,
    Popup,
    LazyViewport,
    LazyContent,
    Empty,
    #[cfg(test)]
    Test,
}

/// An immutable borrow of one reconciler's committed relations.
///
/// Scope iteration is unordered; parent paths and declaration positions describe
/// hierarchy. Elements include output held for exit animations. Queries do not
/// execute application code or read signal values.
#[derive(Clone, Copy)]
pub struct Inspector<'a> {
    root: Option<NodeId>,
    arena: &'a ElementArena,
    scopes: &'a FastMap<Id, BuildScope>,
    projections: &'a [ProjectionRecord<NodeId>],
    regions: &'a crate::tree::output::OutputRegions,
}

impl<'a> Inspector<'a> {
    pub(crate) fn new(
        root: Option<NodeId>,
        arena: &'a ElementArena,
        scopes: &'a FastMap<Id, BuildScope>,
        projections: &'a [ProjectionRecord<NodeId>],
        regions: &'a crate::tree::output::OutputRegions,
    ) -> Self {
        Self {
            root,
            arena,
            scopes,
            projections,
            regions,
        }
    }

    /// The current element root, excluding detached exit output.
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// A current build scope. Retired scopes are absent even if output is held.
    pub fn scope(&self, path: ScopePath) -> Option<ScopeInfo<'a>> {
        self.scopes.get(&path.0).map(|record| ScopeInfo {
            record,
            regions: self.regions,
            arena: self.arena,
        })
    }

    /// Current build scopes, without cloning props or input declarations.
    pub fn scopes(&self) -> impl Iterator<Item = ScopeInfo<'a>> + '_ {
        self.scopes.values().map(|record| ScopeInfo {
            record,
            regions: self.regions,
            arena: self.arena,
        })
    }

    /// A current or exit-held element. A released generation reads as absent.
    pub fn element(&self, id: NodeId) -> Option<ElementInfo<'a>> {
        self.arena.get(id).map(|node| ElementInfo { node })
    }

    /// Retained elements in arena order, including exit-held output.
    pub fn elements(&self) -> impl Iterator<Item = ElementInfo<'a>> + '_ {
        self.arena.iter().map(|node| ElementInfo { node })
    }

    /// Actual slot insertions, including empty and inline-only projections.
    pub fn projections(&self) -> impl Iterator<Item = ProjectionInfo<'a>> + '_ {
        self.projections
            .iter()
            .map(|record| ProjectionInfo { record })
    }
}

/// A build boundary. Several boundaries may have the same output root.
#[derive(Clone, Copy)]
pub struct ScopeInfo<'a> {
    arena: &'a ElementArena,
    record: &'a BuildScope,
    regions: &'a crate::tree::output::OutputRegions,
}

impl ScopeInfo<'_> {
    /// Lazy boundary state; an unsolved shell has no snapshot yet.
    pub fn lazy_viewport(&self) -> Option<LazyViewportInfo> {
        let lazy = self.record.lazy.as_ref()?;
        Some(LazyViewportInfo {
            applied_offset: self
                .regions
                .root(self.record.output)
                .and_then(|root| self.arena.get(root))
                .map(|node| node.element.layout.scroll),
            snapshot: lazy.content.snapshot,
            slot_count: lazy
                .content
                .plan
                .as_ref()
                .map_or(0, |plan| plan.slots.len()),
            failure: lazy.content.failure,
            extent_state: self
                .regions
                .root(self.record.output)
                .map_or(crate::view::ViewportExtentState::Provisional, |root| {
                    lazy.extent_state(root, self.arena)
                }),
        })
    }
    pub fn path(&self) -> ScopePath {
        ScopePath(self.record.path)
    }

    /// The actual build parent, not the slot identity namespace.
    pub fn parent(&self) -> Option<ScopePath> {
        (self.record.parent != ROOT_SCOPE).then_some(ScopePath(self.record.parent))
    }

    pub fn position(&self) -> u32 {
        self.record.position
    }

    pub fn kind(&self) -> ScopeKind {
        self.record.kind
    }

    /// The author's Rust component type name; display metadata, never an identity.
    pub fn component_name(&self) -> Option<&'static str> {
        self.record
            .instance
            .as_ref()
            .and_then(|instance| instance.component_name())
    }

    /// Top-level element outputs, excluding inline content and descendants.
    pub fn outputs(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.regions.elements(self.record.output).into_iter()
    }

    /// Supplied component channels, not the enclosing rebuild context's inputs.
    ///
    /// Absence means not supplied. A supplied sequence may produce no output or
    /// remain unused; actual insertions are reported separately as projections.
    pub fn inputs(&self) -> impl Iterator<Item = InputInfo> + '_ {
        self.record
            .instance
            .iter()
            .filter(|_| self.record.kind == ScopeKind::Component)
            .flat_map(|instance| instance.input_channels())
            .map(|(name, declarations)| InputInfo { name, declarations })
    }
}

/// A supplied input channel and its number of direct child declarations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputInfo {
    name: Option<SlotName>,
    declarations: usize,
}

impl InputInfo {
    /// `None` denotes the default child channel.
    pub fn name(&self) -> Option<SlotName> {
        self.name
    }

    /// Counts input declarations, not expanded elements or paragraph runs.
    pub fn declarations(&self) -> usize {
        self.declarations
    }
}

/// One retained element, independent of the scopes sharing its output.
#[derive(Clone, Copy)]
pub struct ElementInfo<'a> {
    node: &'a Node,
}

impl ElementInfo<'_> {
    pub fn id(&self) -> NodeId {
        self.node.id
    }

    pub fn parent(&self) -> Option<NodeId> {
        self.node.parent
    }

    pub fn children(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.node.children.iter().copied()
    }

    /// The declaring build path; its scope may already be retired for held output.
    pub fn declaring_scope(&self) -> ScopePath {
        ScopePath(self.node.owner)
    }

    /// The element's placement path, not necessarily a build scope.
    pub fn placement(&self) -> Id {
        self.node.placement
    }

    pub fn style(&self) -> Option<&StyleFacts> {
        self.node.style.as_ref()
    }

    pub fn held(&self) -> bool {
        self.node.held
    }
}

/// One insertion of a shared input sequence, not an element or reactive scope.
#[derive(Clone, Copy)]
pub struct ProjectionInfo<'a> {
    record: &'a ProjectionRecord<NodeId>,
}

impl ProjectionInfo<'_> {
    pub fn origin(&self) -> Option<ScopePath> {
        self.record.source.origin.map(ScopePath)
    }

    pub fn receiver(&self) -> ScopePath {
        ScopePath(self.record.source.receiver)
    }

    /// `None` denotes the default child channel.
    pub fn channel(&self) -> Option<SlotName> {
        self.record.source.channel
    }

    pub fn insertion_scope(&self) -> ScopePath {
        ScopePath(self.record.owner)
    }

    pub fn placement(&self) -> Id {
        self.record.placement
    }

    pub fn parent(&self) -> NodeId {
        self.record.parent
    }

    /// Top-level element outputs, not all descendants.
    pub fn outputs(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.record.outputs.iter().copied()
    }

    /// Inline run positions in the parent paragraph, not byte or character offsets.
    pub fn spans(&self) -> Range<usize> {
        self.record.spans.clone()
    }
}

/// Read-only lazy realization state, separate from scope-path identity.
#[derive(Clone, Copy, Debug)]
pub struct LazyViewportInfo {
    /// Current applied position; retained realization snapshots can predate it.
    pub applied_offset: Option<crate::Point>,
    pub extent_state: crate::view::ViewportExtentState,
    pub snapshot: Option<crate::view::ViewportSnapshot>,
    pub slot_count: usize,
    pub failure: Option<crate::view::ViewportBuildError>,
}
