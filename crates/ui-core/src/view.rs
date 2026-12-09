//! The public view model.
//!
//! Concrete declarations describe elements; `View` composes elements, components and
//! reactive boundaries. The runtime consumes views directly. A component keeps
//! props and lifecycle hooks; its view runs when its scope is dirty.

use std::any::{Any, TypeId};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

pub(crate) mod build;
mod event;
mod focus;
pub use event::{EventBindings, EventError, EventHandler, EventProps};
pub(crate) use event::{EventBuildGuard, EventRuntime};
pub(crate) mod lazy;
pub use lazy::{
    CollectionFocusMode, CollectionGeneration, CollectionPosition, LazyViewport,
    ViewportBuildError, ViewportContent, ViewportExtentState, ViewportSlot, ViewportSnapshot,
    VirtualConstraints, VirtualGeometry, VirtualViewport,
};
pub(crate) use lazy::{LazyBoundary, LazyContent, LazyDeclaration};
mod popup;
mod transition;
pub use crate::input::Focusability;
pub(crate) use focus::FocusScopePolicy;
pub use focus::{FocusScope, InitialFocus, RestoreFocus};
pub(crate) use popup::PopupDeclaration;
pub use popup::{MenuNavigation, Popup, PopupAnchor, PopupDismissReason};
pub use transition::{StageClasses, TransitionClasses};

use crate::cx::Cx;
use crate::foundation::id::Id;
use crate::layout::{Clip, Overflow};
use crate::reactive::signal::Signal;
use crate::text::Weight;
use crate::tree::attributes::{
    Identity, Keyed, NodeElement, ParentElement, RootAttributes, Slotted, Styled,
};
use crate::tree::element::{Div, ElementData, ElementDeclaration, Text, TextInput};
use crate::tree::template::{ElementId, ElementTree, NodeInstance, ScopeKind, TemplateId};

/// An element type in the styling tree, analogous to an HTML element name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Role(&'static str);

impl Role {
    pub const BUTTON: Self = Self("button");
    pub const CHECKBOX: Self = Self("checkbox");
    pub const DIALOG: Self = Self("dialog");
    pub const GROUP: Self = Self("group");
    pub const HEADING: Self = Self("heading");
    pub const IMAGE: Self = Self("image");
    pub const LABEL: Self = Self("label");
    pub const LINK: Self = Self("link");
    pub const LIST: Self = Self("list");
    pub const LIST_BOX: Self = Self("list-box");
    pub const OPTION: Self = Self("option");
    pub const COMBOBOX: Self = Self("combobox");
    pub const GRID: Self = Self("grid");
    pub const GRID_CELL: Self = Self("grid-cell");
    pub const LIST_ITEM: Self = Self("list-item");
    pub const MENU: Self = Self("menu");
    pub const MENU_ITEM: Self = Self("menu-item");
    pub const MENU_ITEM_CHECKBOX: Self = Self("menu-item-checkbox");
    pub const MENU_ITEM_RADIO: Self = Self("menu-item-radio");
    pub const NAVIGATION: Self = Self("navigation");
    pub const PROGRESS: Self = Self("progress");
    pub const RADIO: Self = Self("radio");
    pub const RADIO_GROUP: Self = Self("radio-group");
    pub const ROW: Self = Self("row");
    pub const SCROLL_REGION: Self = Self("scroll-region");
    pub const SEPARATOR: Self = Self("separator");
    pub const SLIDER: Self = Self("slider");
    pub const STATUS: Self = Self("status");
    pub const SWITCH: Self = Self("switch");
    pub const TAB: Self = Self("tab");
    pub const TAB_LIST: Self = Self("tab-list");
    pub const TEXTBOX: Self = Self("textbox");
    pub const TOOLBAR: Self = Self("toolbar");
    pub const TOOLTIP: Self = Self("tooltip");
    pub const TREE: Self = Self("tree");
    pub const TREE_ITEM: Self = Self("tree-item");

    pub const fn name(self) -> &'static str {
        self.0
    }
}

/// One class name, hashed once at the view boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Class(u64);

impl Class {
    pub const fn from_u64(value: u64) -> Self {
        Self(value)
    }

    pub const fn str(name: &'static str) -> Self {
        Self(Id::str(name).as_u64())
    }

    pub fn of(name: &str) -> Self {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in name.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x1000_0000_01b3);
        }
        Self(hash)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl From<&'static str> for Class {
    fn from(name: &'static str) -> Self {
        Self::str(name)
    }
}

/// What one node exposes to selector matching.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleFacts {
    pub role: Option<Role>,
    pub node_id: Option<Id>,
    pub classes: Vec<Class>,
    /// States the control owns; routing and sibling position add theirs separately.
    pub states: ControlState,
}

impl StyleFacts {
    pub(crate) fn is_empty(&self) -> bool {
        self.role.is_none()
            && self.node_id.is_none()
            && self.classes.is_empty()
            && self.states.is_empty()
    }

    pub(crate) fn set_class(&mut self, class: Class, enabled: bool) {
        if enabled {
            if !self.classes.contains(&class) {
                self.classes.push(class);
            }
        } else {
            self.classes.retain(|current| *current != class);
        }
    }

    pub(crate) fn set_state(&mut self, state: ControlState, enabled: bool) {
        self.states = if enabled {
            self.states.union(state)
        } else {
            self.states.without(state)
        };
    }
}

/// States a control may declare, excluding routing and sibling-position states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ControlState(StateSet);

impl ControlState {
    pub const NONE: Self = Self(StateSet::NONE);
    pub const CHECKED: Self = Self(StateSet::CHECKED);
    pub const SELECTED: Self = Self(StateSet::SELECTED);
    pub const INDETERMINATE: Self = Self(StateSet::INDETERMINATE);
    pub const PLACEHOLDER_SHOWN: Self = Self(StateSet::PLACEHOLDER_SHOWN);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0.union(other.0))
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0.without(other.0))
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0.contains(other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }
}

impl From<ControlState> for StateSet {
    fn from(state: ControlState) -> Self {
        state.0
    }
}

fn hash<T: Hash>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// One reusable child declaration: a view, an inline span or projected children.
#[derive(Clone)]
pub struct Child(Rc<ChildValue>);

enum ChildValue {
    View(View),
    Span(crate::tree::element::Span),
    Sequence(Children),
}

impl<T: Into<View>> From<T> for Child {
    fn from(value: T) -> Self {
        Self(Rc::new(ChildValue::View(value.into())))
    }
}

impl From<crate::tree::element::Span> for Child {
    fn from(value: crate::tree::element::Span) -> Self {
        Self(Rc::new(ChildValue::Span(value)))
    }
}

impl From<Children> for Child {
    fn from(value: Children) -> Self {
        Self(Rc::new(ChildValue::Sequence(value)))
    }
}

impl Child {
    pub(crate) fn prepare(
        &self,
        items: &mut Vec<PreparedChild>,
        projections: &mut Vec<PreparedProjection>,
        scope: Id,
        namespace: Option<Id>,
        position: u32,
    ) {
        match self.0.as_ref() {
            ChildValue::View(view) => {
                items.push(PreparedChild::View(view.clone(), namespace, position));
            }
            ChildValue::Span(span) => items.push(PreparedChild::Inline(Rc::new(span.clone()))),
            ChildValue::Sequence(children) => {
                let start = items.len();
                let placement = namespace.unwrap_or(scope).with(("sequence", position));
                for (position, child) in children.items.iter().enumerate() {
                    child.prepare(items, projections, scope, Some(placement), position as u32);
                }
                if let Some(projection) = &children.projection {
                    projections.push(PreparedProjection {
                        source: projection.clone(),
                        placement,
                        owner: scope,
                        outputs: start..items.len(),
                    });
                }
            }
        }
    }
}

impl PartialEq for Child {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Shared immutable child declarations, independent of their mounted instances.
#[derive(Clone, Default, PartialEq)]
pub struct Children {
    items: Rc<Vec<Child>>,
    projection: Option<ProjectionSource>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct ProjectionSource {
    pub origin: Option<Id>,
    pub receiver: Id,
    pub channel: Option<crate::tree::slot::SlotName>,
}

#[derive(Clone)]
pub(crate) struct PreparedProjection {
    pub source: ProjectionSource,
    pub placement: Id,
    pub owner: Id,
    pub outputs: std::ops::Range<usize>,
}

pub(crate) enum PreparedChild {
    View(View, Option<Id>, u32),
    Inline(Rc<crate::tree::element::Span>),
}

impl Children {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn push(&mut self, child: impl Into<Child>) {
        Rc::make_mut(&mut self.items).push(child.into());
    }

    pub(crate) fn prepare(&self, scope: Id) -> (Vec<PreparedChild>, Vec<PreparedProjection>) {
        let mut items = Vec::new();
        let mut projections = Vec::new();
        for (position, child) in self.items.iter().enumerate() {
            child.prepare(&mut items, &mut projections, scope, None, position as u32);
        }
        (items, projections)
    }
}

/// Reusable default and named component inputs, with placement assigned when mounted.
#[derive(Clone, Default)]
pub struct ComponentInputs {
    pub(crate) children: Children,
    slots: Vec<(crate::tree::slot::SlotName, Children)>,
}

impl PartialEq for ComponentInputs {
    fn eq(&self, other: &Self) -> bool {
        self.children == other.children
            && self.slots.len() == other.slots.len()
            && self.slots.iter().all(|(name, children)| {
                other.slots.iter().any(|(other_name, other_children)| {
                    name == other_name && children == other_children
                })
            })
    }
}

impl ComponentInputs {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn slot(&self, name: crate::tree::slot::SlotName) -> Option<Children> {
        self.slots
            .iter()
            .find(|(current, _)| *current == name)
            .map(|(_, children)| children.clone())
    }

    fn push(&mut self, name: crate::tree::slot::SlotName, child: impl Into<Child>) {
        if let Some((_, children)) = self.slots.iter_mut().find(|(current, _)| *current == name) {
            children.push(child);
        } else {
            let mut children = Children::default();
            children.push(child);
            self.slots.push((name, children));
        }
    }

    fn is_empty(&self) -> bool {
        self.children.is_empty() && self.slots.is_empty()
    }

    fn supplied(mut self, origin: Id, receiver: Id) -> Self {
        self.children.projection = Some(ProjectionSource {
            origin: Some(origin),
            receiver,
            channel: None,
        });
        for (name, children) in &mut self.slots {
            children.projection = Some(ProjectionSource {
                origin: Some(origin),
                receiver,
                channel: Some(*name),
            });
        }
        self
    }
}

/// The engine facts a style pass reads from an interaction state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub focus_visible: bool,
    pub disabled: bool,
}

impl WidgetState {
    /// The state bits routing contributes; a control adds the states it owns.
    pub const fn states(self) -> StateSet {
        let mut states = StateSet::NONE;
        if self.hovered {
            states = states.union(StateSet::HOVER);
        }
        if self.pressed {
            states = states.union(StateSet::ACTIVE);
        }
        if self.focused {
            states = states.union(StateSet::FOCUS);
        }
        if self.focus_visible {
            states = states.union(StateSet::FOCUS_VISIBLE);
        }
        if self.disabled {
            states = states.union(StateSet::DISABLED);
        }
        states
    }
}

/// The pseudo-state bits one element satisfies, as the style layer reads them.
///
/// Routing supplies hover, press, focus and disabled; the engine adds sibling
/// position and editability; a control states the rest through [`StyleFacts::states`].
/// The style consumer matches these facts without changing interaction policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StateSet(u16);

impl StateSet {
    pub const NONE: Self = Self(0);
    pub const HOVER: Self = Self(1 << 0);
    pub const ACTIVE: Self = Self(1 << 1);
    pub const FOCUS: Self = Self(1 << 2);
    pub const FOCUS_VISIBLE: Self = Self(1 << 3);
    pub const DISABLED: Self = Self(1 << 4);
    pub const CHECKED: Self = Self(1 << 5);
    pub const SELECTED: Self = Self(1 << 6);
    pub const INDETERMINATE: Self = Self(1 << 7);
    pub const PLACEHOLDER_SHOWN: Self = Self(1 << 8);
    pub const FIRST_CHILD: Self = Self(1 << 9);
    pub const LAST_CHILD: Self = Self(1 << 10);
    pub const READ_ONLY: Self = Self(1 << 11);
    pub const READ_WRITE: Self = Self(1 << 12);
    pub const INVALID: Self = Self(1 << 13);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// One declaration lowered into the retained element payload.
pub(crate) use crate::tree::attributes::AttributeValues as Decl;

/// One inherited context layer, built by whichever layer owns its properties.
///
/// The view runtime only attaches the layer and publishes its invalidation ids;
/// it never interprets the properties.
#[derive(Clone)]
pub struct Provider {
    env: Arc<crate::env::Env>,
    invalidates: Vec<Id>,
    source: Option<(TypeId, crate::reactive::signal::SignalStamp)>,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Provider")
            .field("env", &self.env)
            .field("invalidates", &self.invalidates)
            .finish_non_exhaustive()
    }
}

impl Provider {
    pub fn new(env: Arc<crate::env::Env>) -> Self {
        Self {
            env,
            invalidates: Vec::new(),
            source: None,
        }
    }

    pub fn with_invalidates(mut self, invalidates: impl IntoIterator<Item = Id>) -> Self {
        self.invalidates.extend(invalidates);
        self
    }

    pub fn theme(signal: Signal<ThemePreference>) -> Self {
        Self::signal_layer(signal, true)
    }

    pub fn motion(signal: Signal<MotionPreference>) -> Self {
        Self::signal_layer(signal, true)
    }

    pub fn language(signal: Signal<LanguagePreference>) -> Self {
        Self::signal_layer(signal, false)
    }

    fn signal_layer<T: 'static>(signal: Signal<T>, invalidates: bool) -> Self {
        use crate::env::{Env, Props};
        let id = signal.id();
        let source = (TypeId::of::<T>(), signal.stamp());
        let mut props = Props::new();
        props.set(signal);
        let mut provider = Self::new(Env::with_props(None, (), props));
        provider.source = Some(source);
        if invalidates {
            provider.with_invalidates([id])
        } else {
            provider
        }
    }

    pub(crate) fn env(&self, parent: Option<Arc<crate::env::Env>>) -> Arc<crate::env::Env> {
        self.env.relayer(parent)
    }

    fn same_layer(&self, other: &Self) -> bool {
        self.invalidates == other.invalidates
            && match (&self.source, &other.source) {
                (Some((left_type, left)), Some((right_type, right))) => {
                    left_type == right_type && left.same_source(right)
                }
                (None, None) => Arc::ptr_eq(&self.env, &other.env),
                _ => false,
            }
    }
}

#[derive(Clone)]
pub(crate) struct ProvidedEnvironment {
    provider: Provider,
    pub env: Arc<crate::env::Env>,
}

impl ProvidedEnvironment {
    pub(crate) fn new(
        provider: &Provider,
        parent: Option<Arc<crate::env::Env>>,
        previous: Option<&Rc<Self>>,
    ) -> Rc<Self> {
        // Allocating an equivalent layer would invalidate every descendant's Env.
        // Signal versions stay in recorded reads, not in the layer's identity.
        if let Some(previous) = previous
            && provider.same_layer(&previous.provider)
            && match (previous.env.parent(), parent.as_ref()) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
        {
            return previous.clone();
        }
        Rc::new(Self {
            provider: provider.clone(),
            env: provider.env(parent),
        })
    }
}

/// The colour scheme a provider inherits into its subtree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

impl ThemePreference {
    /// Whether this preference asks for a dark appearance; `System` is the caller's fallback.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => system_dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionPreference {
    System,
    Reduced,
    Full,
}

impl MotionPreference {
    /// Whether this preference asks to reduce motion; `System` is the caller's fallback.
    pub fn reduces(self, system_reduced: bool) -> bool {
        match self {
            Self::Reduced => true,
            Self::Full => false,
            Self::System => system_reduced,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguagePreference {
    System,
    Fixed(Vec<String>),
}

/// Identity for an empty composition.
struct EmptyView;

/// Identity for a provider composition.
struct ProviderView;

/// What a composition boundary holds.
///
/// `Element` declares itself; other kinds defer their output to the traversal.
#[derive(Clone)]
enum ViewKind {
    Empty,
    Focus(FocusScopePolicy),
    Popup(PopupDeclaration),
    Lazy(LazyDeclaration),
    LazyContent(LazyContent),
    Element(Rc<ElementDeclaration>),
    Component(Rc<dyn DynComponent>),
    Reactive(ReactiveClosure),
    Provider(Provider, Box<View>),
    #[cfg(test)]
    Group,
    #[cfg(test)]
    Test(Rc<TestDeclaration>),
}

#[cfg(test)]
struct TestDeclaration {
    identity: TemplateId,
    key: Option<Id>,
    props: Option<u64>,
    declare:
        std::cell::RefCell<Option<Box<dyn FnOnce(&mut Cx<'_>, &mut ElementTree) -> ElementId>>>,
}

#[cfg(test)]
pub(crate) fn test_view<T: 'static>(
    key: Option<Id>,
    props: Option<u64>,
    declare: impl FnOnce(&mut Cx<'_>, &mut ElementTree) -> ElementId + 'static,
) -> View {
    View {
        kind: ViewKind::Test(Rc::new(TestDeclaration {
            identity: TemplateId::of::<T>(),
            key,
            props,
            declare: std::cell::RefCell::new(Some(Box::new(declare))),
        })),
        ..View::empty()
    }
}

#[cfg(test)]
pub(crate) fn test_group(children: impl IntoIterator<Item = View>) -> View {
    test_child_group(children.into_iter().map(Child::from))
}

#[cfg(test)]
pub(crate) fn test_child_group(children: impl IntoIterator<Item = Child>) -> View {
    let mut view = View {
        kind: ViewKind::Group,
        ..View::empty()
    };
    for child in children {
        view.children.push(child);
    }
    view
}

#[cfg(test)]
macro_rules! test_declaration {
    ($kind:ty) => {
        impl From<$kind> for crate::view::View {
            fn from(value: $kind) -> Self {
                crate::view::test_view::<$kind>(None, None, move |cx, tree| value.declare(cx, tree))
            }
        }
    };
    ($kind:ty, $key:expr, $props:expr) => {
        impl From<$kind> for crate::view::View {
            fn from(value: $kind) -> Self {
                crate::view::test_view::<$kind>($key(&value), $props(&value), move |cx, tree| {
                    value.declare(cx, tree)
                })
            }
        }
    };
}

#[cfg(test)]
pub(crate) use test_declaration;

#[cfg(test)]
pub(crate) trait TestBuild: Into<View> + Sized {
    fn build(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let region = build::BuildSession::new(cx, tree).build_at(self.into(), 0);
        tree.regions
            .root(region)
            .expect("test declaration has an element root")
    }
}

#[cfg(test)]
impl<T: Into<View>> TestBuild for T {}

#[derive(Clone)]
pub struct View {
    common: Rc<RootAttributes>,
    identity: Identity,
    kind: ViewKind,
    /// Children of this node. A builder holds no element until it converts, so the
    /// description keeps them here rather than inside the kind it has not chosen yet.
    children: Children,
    slots: ComponentInputs,
}

impl Default for View {
    fn default() -> Self {
        Self::empty()
    }
}

/// Text attributes a builder can declare as one inline group.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextStyleDecl {
    pub size: Option<f32>,
    pub weight: Option<Weight>,
}

impl TextStyleDecl {
    pub const fn new() -> Self {
        Self {
            size: None,
            weight: None,
        }
    }
}

impl View {
    fn scope_kind(&self) -> ScopeKind {
        match &self.kind {
            ViewKind::Empty => ScopeKind::Empty,
            ViewKind::Focus(_) => ScopeKind::Focus,
            ViewKind::Popup(_) => ScopeKind::Popup,
            ViewKind::Lazy(_) => ScopeKind::LazyViewport,
            ViewKind::LazyContent(_) => ScopeKind::LazyContent,
            ViewKind::Element(_) => ScopeKind::Element,
            ViewKind::Component(_) => ScopeKind::Component,
            ViewKind::Reactive(_) => ScopeKind::Reactive,
            ViewKind::Provider(..) => ScopeKind::Provider,
            #[cfg(test)]
            ViewKind::Test(_) => ScopeKind::Test,
            #[cfg(test)]
            ViewKind::Group => ScopeKind::Test,
        }
    }

    fn overlay(&self) -> ViewOverlay {
        ViewOverlay {
            common: self.common.clone(),
            sources: match &self.kind {
                ViewKind::Provider(provider, _) => provider.invalidates.clone(),
                _ => Vec::new(),
            },
        }
    }

    pub fn empty() -> Self {
        Self {
            common: Rc::default(),
            identity: Identity::default(),
            kind: ViewKind::Empty,
            children: Children::default(),
            slots: ComponentInputs::default(),
        }
    }

    pub fn row() -> Div {
        crate::tree::element::div().row()
    }

    pub fn column() -> Div {
        crate::tree::element::div().column()
    }

    pub fn stack() -> Div {
        crate::tree::element::div().stack()
    }

    pub fn scroll() -> Div {
        crate::tree::element::div().row().clip(Clip {
            x: Overflow::Scroll,
            y: Overflow::Scroll,
        })
    }

    pub fn text(content: impl Into<String>) -> Text {
        crate::tree::element::text(content)
    }

    pub fn button(label: impl Into<String>) -> Div {
        crate::tree::element::div()
            .row()
            .role(Role::BUTTON)
            .child(crate::tree::element::text(label))
    }

    /// An independently usable text editor without field decoration.
    pub fn text_input() -> TextInput {
        TextInput::new()
    }

    #[deprecated(note = "use View::text_input(); the styled TextField is in ui-widgets")]
    pub fn text_field() -> TextInput {
        Self::text_input()
    }

    pub fn provide<Content: Into<View>>(provider: Provider, content: Content) -> Provided<Content> {
        Provided {
            provider,
            content,
            identity: Identity::default(),
        }
    }

    pub fn reactive<Build, Output>(build: Build) -> Reactive<Build>
    where
        Build: for<'context> Fn(&mut Cx<'context>) -> Output + 'static,
        Output: Into<View>,
    {
        Reactive {
            build: Rc::new(build),
            identity: Identity::default(),
        }
    }

    /// Whether this composition states a style of its own.
    fn has_composition_style(&self) -> bool {
        !self.common.is_empty()
            || self.identity.key.is_some()
            || !self.children.is_empty()
            || !self.slots.is_empty()
    }

    /// Compare the retained value of the kind, without this composition's style.
    fn inner_same_props(&self, retained: &NodeInstance) -> bool {
        match &self.kind {
            ViewKind::Component(component) => component.same_props(retained),
            ViewKind::Reactive(reactive) => reactive.same_props(retained),
            ViewKind::LazyContent(content) => retained
                .downcast_ref::<LazyContent>()
                .is_some_and(|previous| content.same(previous)),
            _ => false,
        }
    }

    /// The retained value of the kind, without this composition's style.
    fn inner_retained(&self) -> Option<NodeInstance> {
        match &self.kind {
            ViewKind::Component(component) => {
                component.retained_instance(self.identity.key.map(|key| key.as_u64()))
            }
            ViewKind::LazyContent(content) => Some(NodeInstance::with_hooks(content.clone())),
            ViewKind::Reactive(reactive) => {
                let mut retained = reactive.clone();
                retained.key = self.build_key();
                Some(NodeInstance::with_hooks(retained))
            }
            _ => None,
        }
    }
}

/// A deferred reactive declaration with no implicit output-root capabilities.
pub struct Reactive<Build> {
    build: Rc<Build>,
    identity: Identity,
}

impl<Build> Clone for Reactive<Build> {
    fn clone(&self) -> Self {
        Self {
            build: Rc::clone(&self.build),
            identity: self.identity.clone(),
        }
    }
}

impl<Build> Keyed for Reactive<Build> {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl<Build, Output> From<Reactive<Build>> for View
where
    Build: for<'context> Fn(&mut Cx<'context>) -> Output + 'static,
    Output: Into<View>,
{
    fn from(value: Reactive<Build>) -> Self {
        let recipe: Rc<dyn Any> = value.build.clone();
        Self {
            kind: ViewKind::Reactive(ReactiveClosure {
                build: Rc::new(move |cx| (value.build)(cx).into()),
                recipe,
                fingerprint: Id::of(TypeId::of::<Build>()),
                key: None,
            }),
            identity: value.identity,
            ..Self::empty()
        }
    }
}

/// One declaration evaluated under an inherited context layer.
#[derive(Clone)]
pub struct Provided<Content> {
    provider: Provider,
    content: Content,
    identity: Identity,
}

impl<Content> Keyed for Provided<Content> {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl<Content: Into<View>> From<Provided<Content>> for View {
    fn from(value: Provided<Content>) -> Self {
        Self {
            kind: ViewKind::Provider(value.provider, Box::new(value.content.into())),
            identity: value.identity,
            ..Self::empty()
        }
    }
}

type ReactiveBuild = Rc<dyn for<'a> Fn(&mut Cx<'a>) -> View>;

/// A reactive boundary: the closure is both the declaration and the retained
/// value, so a write can rebuild exactly this scope.
#[derive(Clone)]
struct ReactiveClosure {
    build: ReactiveBuild,
    recipe: Rc<dyn Any>,
    fingerprint: Id,
    key: Option<Id>,
}

impl ReactiveClosure {
    fn template_id(&self) -> crate::tree::template::TemplateId {
        crate::tree::template::TemplateId::of::<Self>()
    }

    fn props_fingerprint(&self) -> Option<u64> {
        Some(crate::tree::template::props_hash(&self.fingerprint))
    }

    fn same_props(&self, retained: &crate::tree::template::NodeInstance) -> bool {
        retained.downcast_ref::<Self>().is_some_and(|previous| {
            previous.fingerprint == self.fingerprint && Rc::ptr_eq(&previous.recipe, &self.recipe)
        })
    }
}

impl crate::tree::template::NodeHooks for ReactiveClosure {
    fn on_mount(&self, _cx: &mut Cx<'_>) {}

    fn on_unmount(&self, _cx: &mut Cx<'_>) {}
}

impl crate::tree::template::NodeRebuild for ReactiveClosure {
    fn rebuild(&self) -> View {
        View {
            kind: ViewKind::Reactive(ReactiveClosure {
                build: Rc::clone(&self.build),
                recipe: Rc::clone(&self.recipe),
                fingerprint: self.fingerprint,
                key: self.key,
            }),
            ..View::empty()
        }
    }
}

/// Apply one view inline declaration to its retained element.
///
/// Content ink and metrics are not written here: the style pass settles them from the
/// sheet and the inline declaration together, so a value that stops being declared is
/// restored rather than left behind.
pub(crate) fn apply_decl(element: &mut ElementData, decl: &Decl) {
    decl.apply(element);
}

/// Authored component groups, independent of rendering and retained instance state.
pub trait ComponentDefinition {
    /// Return a private bound candidate; default components retain ordinary equality.
    fn prepare_events(&self, _bindings: &mut EventBindings) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }

    /// Pure reuse comparison; implementations must include every non-event view input.
    fn same_view(&self, other: &Self) -> bool
    where
        Self: PartialEq,
    {
        self == other
    }

    fn root_attributes(&self) -> RootAttributes {
        RootAttributes::default()
    }

    fn identity(&self) -> Identity {
        Identity::default()
    }

    fn inputs(&self) -> ComponentInputs {
        ComponentInputs::default()
    }
}

/// Component identity is the Rust type plus a view key.
pub trait Component: ComponentDefinition + PartialEq + 'static {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View>;

    fn on_mount(&self, cx: &mut Cx<'_>) {
        let _ = cx;
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        let _ = cx;
    }
}

trait DynComponent {
    fn prepare_events(&self, bindings: &mut EventBindings) -> Option<Rc<dyn DynComponent>>;
    fn template_id(&self) -> crate::tree::template::TemplateId;
    /// The key the declaration path used, qualified with the component's type.
    fn key(&self, view_key: Option<u64>) -> Option<Id>;
    fn props_fingerprint(&self) -> Option<u64>;
    fn same_props(&self, retained: &NodeInstance) -> bool;
    fn retained_instance(&self, view_key: Option<u64>) -> Option<NodeInstance>;
    fn view(&self, cx: &mut Cx<'_>) -> View;
}

#[derive(Clone)]
struct ComponentNode<C> {
    value: Rc<C>,
    /// The key the declaration path used, qualified with `C`'s type.
    key: Option<Id>,
}

impl<C: Component> crate::tree::template::NodeRebuild for ComponentNode<C> {
    fn rebuild(&self) -> View {
        View {
            kind: ViewKind::Component(Rc::new(ComponentNode {
                value: Rc::clone(&self.value),
                key: self.key,
            })),
            ..View::empty()
        }
    }
}

impl<C: Component> crate::tree::template::NodeHooks for ComponentNode<C> {
    fn on_mount(&self, cx: &mut Cx<'_>) {
        self.value.on_mount(cx)
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        self.value.on_unmount(cx)
    }
}

impl<C: Component> ComponentNode<C> {
    fn props_fingerprint(&self) -> Option<u64> {
        Some(hash(&TypeId::of::<C>()))
    }

    fn same_props(&self, retained: &NodeInstance) -> bool {
        retained
            .downcast_ref::<Self>()
            .is_some_and(|previous| self.value.same_view(&previous.value))
    }
}

impl<C: Component> DynComponent for ComponentNode<C> {
    fn prepare_events(&self, bindings: &mut EventBindings) -> Option<Rc<dyn DynComponent>> {
        self.value.prepare_events(bindings).map(|value| {
            Rc::new(Self {
                value: Rc::new(value),
                key: self.key,
            }) as Rc<dyn DynComponent>
        })
    }

    fn template_id(&self) -> crate::tree::template::TemplateId {
        TemplateId::of::<Self>()
    }

    fn key(&self, view_key: Option<u64>) -> Option<Id> {
        view_key
            .map(|key| Id::of((TypeId::of::<C>(), key)))
            .or(self.key)
    }

    fn props_fingerprint(&self) -> Option<u64> {
        ComponentNode::props_fingerprint(self)
    }

    fn same_props(&self, retained: &NodeInstance) -> bool {
        ComponentNode::same_props(self, retained)
    }

    fn retained_instance(&self, view_key: Option<u64>) -> Option<NodeInstance> {
        Some(
            NodeInstance::with_hooks(ComponentNode {
                value: Rc::clone(&self.value),
                key: self
                    .key
                    .or_else(|| view_key.map(|key| Id::of((TypeId::of::<C>(), key)))),
            })
            .with_component_name(Some(std::any::type_name::<C>())),
        )
    }

    fn view(&self, cx: &mut Cx<'_>) -> View {
        self.value.view(cx).into()
    }
}

impl<C: Component> From<C> for View {
    fn from(value: C) -> Self {
        let common = value.root_attributes();
        let identity = value.identity();
        let mut slots = value.inputs();
        let children = std::mem::take(&mut slots.children);
        View {
            kind: ViewKind::Component(Rc::new(ComponentNode {
                value: Rc::new(value),
                key: None,
            })),
            common: Rc::new(common),
            identity,
            children,
            slots,
        }
    }
}

/// Callback prop with pointer equality; a freshly allocated closure changes props.
pub struct Callback<T>(Rc<dyn Fn(T)>);

impl<T> Callback<T> {
    pub fn new(f: impl Fn(T) + 'static) -> Self {
        Self(Rc::new(f))
    }

    pub fn emit(&self, value: T) {
        (self.0)(value)
    }
}

impl<T> Clone for Callback<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> PartialEq for Callback<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> std::fmt::Debug for Callback<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Callback")
    }
}

impl From<Div> for View {
    fn from(value: Div) -> Self {
        Self::element(value.into())
    }
}

impl From<Text> for View {
    fn from(value: Text) -> Self {
        Self::element(value.into())
    }
}

impl From<TextInput> for View {
    fn from(value: TextInput) -> Self {
        Self::element(value.into())
    }
}

impl View {
    fn element(value: ElementDeclaration) -> Self {
        let mut view = View::empty();
        view.kind = ViewKind::Element(Rc::new(value));
        view
    }

    /// Low-level attachment for authors implementing custom measured and painted leaves.
    pub fn content<Description: crate::content::Content + 'static>(content: Description) -> Self {
        Self::element(ElementDeclaration::content(content))
    }
}

/// The retained value of a composition whose kind has one.
///
/// The original declaration replays through the same traversal as a full build.
struct ViewNode {
    declaration: View,
    inner: NodeInstance,
}

impl NodeInstance {
    pub(crate) fn input_channels(
        &self,
    ) -> impl Iterator<Item = (Option<crate::tree::slot::SlotName>, usize)> + '_ {
        self.downcast_ref::<ViewNode>()
            .into_iter()
            .flat_map(|view| {
                (!view.declaration.children.is_empty())
                    .then_some((None, view.declaration.children.len()))
                    .into_iter()
                    .chain(
                        view.declaration
                            .slots
                            .slots
                            .iter()
                            .map(|(name, children)| (Some(*name), children.len())),
                    )
            })
    }
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct ViewOverlay {
    common: Rc<RootAttributes>,
    sources: Vec<Id>,
}

impl ViewOverlay {
    pub(crate) fn requires_root(&self) -> bool {
        !self.common.is_empty()
    }

    pub(crate) fn apply(&self, tree: &mut ElementTree, root: ElementId) {
        self.common.apply(tree, root);
        tree.add_style_sources(root, &self.sources);
    }
}

impl crate::tree::template::NodeHooks for ViewNode {
    fn on_mount(&self, cx: &mut Cx<'_>) {
        if let Some(hooks) = self.inner.hooks() {
            hooks.on_mount(cx);
        }
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        if let Some(hooks) = self.inner.hooks() {
            hooks.on_unmount(cx);
        }
    }
}

impl crate::tree::template::NodeRebuild for ViewNode {
    fn rebuild(&self) -> View {
        self.declaration.clone()
    }
}

impl View {
    fn build_key(&self) -> Option<Id> {
        match &self.kind {
            #[cfg(test)]
            ViewKind::Test(test) => test.key,
            #[cfg(test)]
            ViewKind::Group => self.identity.key,
            ViewKind::Element(element) => self.identity.key.or_else(|| element.build_key()),
            ViewKind::Component(component) => {
                component.key(self.identity.key.map(|key| key.as_u64()))
            }
            ViewKind::Reactive(reactive) => self.identity.key.or(reactive.key),
            ViewKind::Empty
            | ViewKind::Provider(..)
            | ViewKind::Focus(_)
            | ViewKind::Popup(_)
            | ViewKind::Lazy(_)
            | ViewKind::LazyContent(_) => self.identity.key,
        }
    }

    fn template_id(&self) -> TemplateId {
        match &self.kind {
            #[cfg(test)]
            ViewKind::Test(test) => test.identity,
            #[cfg(test)]
            ViewKind::Group => TemplateId::of::<Children>(),
            ViewKind::Empty => crate::tree::template::TemplateId::of::<EmptyView>(),
            ViewKind::Focus(_) => TemplateId::of::<FocusScope>(),
            ViewKind::Popup(_) => TemplateId::of::<Popup>(),
            ViewKind::Lazy(_) => TemplateId::of::<LazyDeclaration>(),
            ViewKind::LazyContent(_) => TemplateId::of::<LazyContent>(),
            ViewKind::Element(element) => element.template_id(),
            ViewKind::Component(component) => component.template_id(),
            ViewKind::Reactive(reactive) => reactive.template_id(),
            ViewKind::Provider(..) => crate::tree::template::TemplateId::of::<ProviderView>(),
        }
    }

    fn props_fingerprint(&self) -> Option<u64> {
        match &self.kind {
            #[cfg(test)]
            ViewKind::Test(test) => test.props,
            ViewKind::Component(component) => component.props_fingerprint(),
            ViewKind::Reactive(reactive) => reactive.props_fingerprint(),
            ViewKind::LazyContent(_) => Some(0),
            _ => None,
        }
    }

    fn same_props(&self, retained: &NodeInstance) -> bool {
        if !self.has_composition_style() {
            return self.inner_same_props(retained);
        }
        retained.downcast_ref::<ViewNode>().is_some_and(|previous| {
            previous.declaration.common == self.common
                && previous.declaration.identity == self.identity
                && previous.declaration.children == self.children
                && previous.declaration.slots == self.slots
                && self.inner_same_props(&previous.inner)
        })
    }

    fn retained_instance(&self) -> Option<NodeInstance> {
        let inner = self.inner_retained()?;
        let instance = if self.has_composition_style() {
            let component_name = inner.component_name();
            NodeInstance::with_hooks(ViewNode {
                declaration: self.clone(),
                inner,
            })
            .with_component_name(component_name)
        } else {
            inner
        };
        Some(if self.common.interaction.handlers.is_empty() {
            instance
        } else {
            instance.without_rebuild()
        })
    }
}

impl Keyed for View {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl ParentElement for Children {
    fn push_child(&mut self, child: Child) {
        self.push(child);
    }
}

impl ParentElement for ComponentInputs {
    fn push_child(&mut self, child: Child) {
        self.children.push(child);
    }
}

impl Slotted for ComponentInputs {
    fn push_slot(&mut self, name: crate::tree::slot::SlotName, child: Child) {
        self.push(name, child);
    }
}
