//! The public view model.
//!
//! A `View` is one erased description. Concrete builders keep their modifiers
//! type-checked and lower into `Element` templates that the retained reconciler
//! consumes. A component is a retained props value; its `view` runs only when its
//! scope is dirty.

use std::any::TypeId;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use crate::cx::Cx;
use crate::element::{Div, box_shape};
use crate::geom::{Color, Corners, Insets};
use crate::id::Id;
use crate::layout::{Align, AxisSize, Clip, Grow, Overflow, SizeClass};
use crate::signal::Signal;
use crate::template::{DynTemplate, ElementId, ElementTree, Template};
use crate::text::Weight;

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
    pub const LIST_ITEM: Self = Self("list-item");
    pub const MENU: Self = Self("menu");
    pub const MENU_ITEM: Self = Self("menu-item");
    pub const PROGRESS: Self = Self("progress");
    pub const RADIO: Self = Self("radio");
    pub const SCROLL_REGION: Self = Self("scroll-region");
    pub const SEPARATOR: Self = Self("separator");
    pub const SLIDER: Self = Self("slider");
    pub const STATUS: Self = Self("status");
    pub const SWITCH: Self = Self("switch");
    pub const TAB: Self = Self("tab");
    pub const TEXTBOX: Self = Self("textbox");
    pub const TOOLBAR: Self = Self("toolbar");
    pub const TOOLTIP: Self = Self("tooltip");

    pub const fn name(self) -> &'static str {
        self.0
    }
}

/// One class name, hashed once at the view boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Class(u64);

impl Class {
    pub const fn str(name: &'static str) -> Self {
        Self(Id::str(name).as_u64())
    }

    pub fn of(name: &str) -> Self {
        Self(Id::of(name).as_u64())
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
}

fn hash<T: Hash>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The engine facts a style pass reads from an interaction state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub focus_visible: bool,
    pub disabled: bool,
    pub selected: bool,
}

/// One declaration lowered into the retained element payload.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decl {
    pub size: Option<SizeClass>,
    pub gap: Option<f32>,
    pub padding: Option<Insets>,
    pub align: Option<Align>,
    pub background: Option<Color>,
    pub radius: Option<Corners>,
    pub ink: Option<Color>,
    pub font_size: Option<f32>,
    pub font_weight: Option<Weight>,
    pub disabled: Option<bool>,
    pub selected: Option<bool>,
    pub transitions: Option<crate::paint::PaintTransitions>,
}

impl Decl {
    fn new() -> Self {
        Self {
            size: None,
            gap: None,
            padding: None,
            align: None,
            background: None,
            radius: None,
            ink: None,
            font_size: None,
            font_weight: None,
            disabled: None,
            selected: None,
            transitions: None,
        }
    }
}

/// An inline sheet set for one subtree, applied after the app sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleEnv {
    sheets: Vec<Arc<str>>,
}

impl StyleEnv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sheet(mut self, css: impl Into<Arc<str>>) -> Self {
        self.sheets.push(css.into());
        self
    }

    pub fn sheets(&self) -> &[Arc<str>] {
        &self.sheets
    }
}

impl From<&'static str> for StyleEnv {
    fn from(css: &'static str) -> Self {
        Self::new().sheet(css)
    }
}

/// One inherited context layer. Its value travels as the signal the author owns, so a
/// write reaches the style pass without re-running a scope that only resolved roles.
#[derive(Clone, Debug)]
pub enum Provider {
    Theme(Signal<ThemePreference>),
    Language(Signal<LanguagePreference>),
    Motion(Signal<MotionPreference>),
    Styles(Signal<StyleEnv>),
}

impl Provider {
    pub(crate) fn env(&self, parent: Option<Arc<crate::env::Env>>) -> Arc<crate::env::Env> {
        use crate::env::{Env, Props};
        let mut props = Props::new();
        match self {
            Self::Theme(signal) => {
                props.set(signal.clone());
            }
            Self::Language(signal) => {
                props.set(signal.clone());
            }
            Self::Motion(signal) => {
                props.set(signal.clone());
            }
            Self::Styles(signal) => {
                props.set(signal.clone());
            }
        }
        Env::with_props(parent, (), props)
    }

    /// Register this provider's cell, so a write asks for a frame that only re-resolves
    /// styles. A language write is different: it reruns the scopes that translated, so
    /// those subscribe by reading it like any other signal.
    fn register(&self, cx: &Cx<'_>) {
        match self {
            Self::Theme(signal) => cx.register_style_source(signal),
            Self::Motion(signal) => cx.register_style_source(signal),
            Self::Styles(signal) => cx.register_style_source(signal),
            Self::Language(_) => {}
        }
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

enum ViewKind {
    Empty,
    Element(Box<dyn DynView>),
    Component(Box<dyn DynComponent>),
    Reactive(Box<dyn ReactiveView>),
    Provider(Provider, Box<View>),
}

pub struct View {
    kind: ViewKind,
    style: StyleFacts,
    /// Children of this node. A builder holds no element until it converts, so the
    /// description keeps them here rather than inside the kind it has not chosen yet.
    children: Vec<View>,
    /// The key among siblings, before the kind qualifies it with its own type.
    key: Option<u64>,
    handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
    decl: Decl,
    stylesheet: Option<StyleEnv>,
}

impl Default for View {
    fn default() -> Self {
        Self::empty()
    }
}

/// Concrete builders share structure and style metadata.
pub trait ViewBuilder: Sized + Into<View> {
    fn view_mut(&mut self) -> &mut View;

    fn class(mut self, name: impl Into<Class>) -> Self {
        self.view_mut().style.classes.push(name.into());
        self
    }

    fn node_id(mut self, id: impl Into<Id>) -> Self {
        self.view_mut().style.node_id = Some(id.into());
        self
    }

    fn role(mut self, role: Role) -> Self {
        self.view_mut().style.role = Some(role);
        self
    }

    fn style(mut self, styles: impl Into<StyleEnv>) -> Self {
        self.view_mut().stylesheet = Some(styles.into());
        self
    }

    fn child(self, child: impl Into<View>) -> Self;

    fn children<I, V>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: Into<View>,
    {
        for child in children {
            self = self.child(child);
        }
        self
    }

    fn child_if<V: Into<View>>(self, condition: bool, child: impl FnOnce() -> V) -> Self {
        if condition { self.child(child()) } else { self }
    }

    fn key(mut self, key: impl Hash + 'static) -> Self {
        let key = hash(&key);
        self.view_mut().set_key(key);
        self
    }

    fn fill(mut self) -> Self {
        self.view_mut().decl.size = Some(SizeClass {
            width: AxisSize::fill(0.0, 0.0),
            height: AxisSize::fill(0.0, 0.0),
            grow_x: Grow::No,
            grow_y: Grow::No,
        });
        self
    }

    fn grow(mut self) -> Self {
        self.view_mut().decl.size = Some(SizeClass {
            width: AxisSize::hug(0.0, 0.0),
            height: AxisSize::hug(0.0, 0.0),
            grow_x: Grow::Flex(1),
            grow_y: Grow::Flex(1),
        });
        self
    }

    fn width(mut self, width: f32) -> Self {
        self.view_mut().decl.size = Some(SizeClass {
            width: AxisSize::fixed(width),
            ..SizeClass::hug(0.0, 0.0)
        });
        self
    }

    fn height(mut self, height: f32) -> Self {
        self.view_mut().decl.size = Some(SizeClass {
            height: AxisSize::fixed(height),
            ..SizeClass::hug(0.0, 0.0)
        });
        self
    }

    fn gap(mut self, gap: f32) -> Self {
        self.view_mut().decl.gap = Some(gap);
        self
    }

    fn padding(mut self, padding: impl Into<Insets>) -> Self {
        self.view_mut().decl.padding = Some(padding.into());
        self
    }

    fn align(mut self, align: Align) -> Self {
        self.view_mut().decl.align = Some(align);
        self
    }

    fn background(mut self, color: impl Into<Color>) -> Self {
        self.view_mut().decl.background = Some(color.into());
        self
    }

    fn radius(mut self, radius: impl Into<Corners>) -> Self {
        self.view_mut().decl.radius = Some(radius.into());
        self
    }

    fn color(mut self, color: impl Into<Color>) -> Self {
        self.view_mut().decl.ink = Some(color.into());
        self
    }

    fn selected(mut self, selected: bool) -> Self {
        self.view_mut().decl.selected = Some(selected);
        self
    }

    fn text_style(mut self, style: impl Into<TextStyleDecl>) -> Self {
        let style = style.into();
        self.view_mut().decl.font_size = style.size;
        self.view_mut().decl.font_weight = style.weight;
        self
    }

    fn font_size(mut self, size: f32) -> Self {
        self.view_mut().decl.font_size = Some(size);
        self
    }

    fn font_weight(mut self, weight: Weight) -> Self {
        self.view_mut().decl.font_weight = Some(weight);
        self
    }

    fn disabled(mut self, disabled: bool) -> Self {
        self.view_mut().decl.disabled = Some(disabled);
        self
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

impl ViewBuilder for View {
    fn view_mut(&mut self) -> &mut View {
        self
    }

    fn child(self, child: impl Into<View>) -> Self {
        View::child(self, child)
    }
}

impl View {
    pub fn empty() -> Self {
        Self {
            kind: ViewKind::Empty,
            style: StyleFacts::default(),
            children: Vec::new(),
            key: None,
            handlers: Vec::new(),
            decl: Decl::new(),
            stylesheet: None,
        }
    }

    pub fn row() -> DivView {
        DivView::new(FlowKind::Row)
    }

    pub fn column() -> DivView {
        DivView::new(FlowKind::Column)
    }

    pub fn stack() -> DivView {
        DivView::new(FlowKind::Stack)
    }

    pub fn scroll() -> DivView {
        DivView::new(FlowKind::Scroll)
    }

    pub fn text(content: impl Into<String>) -> TextView {
        TextView::new(content)
    }

    pub fn button(label: impl Into<String>) -> ButtonView {
        ButtonView::new(label)
    }

    pub fn icon_button(name: impl Into<String>) -> ButtonView {
        ButtonView::new(name).role(Role::BUTTON)
    }

    pub fn text_field() -> TextFieldView {
        TextFieldView::new()
    }

    pub fn list_item() -> DivView {
        DivView::new(FlowKind::Row).role(Role::LIST_ITEM)
    }

    pub fn section_header(label: impl Into<String>) -> TextView {
        TextView::new(label).role(Role::HEADING)
    }

    pub fn icon(name: impl Into<String>) -> TextView {
        TextView::new(name).role(Role::IMAGE)
    }

    pub fn spinner() -> TextView {
        TextView::new("…").role(Role::STATUS)
    }

    pub fn progress(_value: f32) -> DivView {
        DivView::new(FlowKind::Row).role(Role::PROGRESS)
    }

    pub fn provide(provider: Provider) -> ProviderView {
        ProviderView {
            view: View::empty(),
            provider,
            child: None,
        }
    }

    pub fn reactive<F, V>(f: F) -> View
    where
        F: for<'a> Fn(&mut Cx<'a>) -> V + 'static,
        V: Into<View>,
    {
        View {
            kind: ViewKind::Reactive(Box::new(ReactiveClosure {
                build: Rc::new(move |cx| f(cx).into()),
                fingerprint: Id::of(std::any::TypeId::of::<F>()),
            })),
            style: StyleFacts::default(),
            children: Vec::new(),
            key: None,
            handlers: Vec::new(),
            decl: Decl::new(),
            stylesheet: None,
        }
    }

    pub fn child(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    fn set_key(&mut self, key: u64) {
        self.key = Some(key);
    }

    fn on_click(&mut self, handler: Rc<dyn Fn()>) {
        self.handlers.push((
            crate::handlers::EventKind::Click,
            Rc::new(move |_| handler()),
        ));
    }

    fn into_template(self) -> Box<dyn DynTemplate> {
        let View {
            kind,
            style,
            children,
            key,
            handlers,
            decl,
            stylesheet,
        } = self;
        let template: Box<dyn DynTemplate> = match kind {
            ViewKind::Empty => Box::new(GroupTemplate {
                node: None,
                key: key.map(Id::of),
                handlers,
                children,
            }),
            ViewKind::Element(element) => element.into_template(key, children, handlers),
            // A component's children and handlers are props, not a child list; a key or
            // an extra child is an author mistake the wrapper still honours.
            ViewKind::Component(component) => {
                group(component.into_template(key), key, handlers, children)
            }
            ViewKind::Reactive(reactive) => {
                group(reactive.into_template(), key, handlers, children)
            }
            ViewKind::Provider(provider, child) => group(
                Box::new(ProviderTemplate {
                    provider,
                    child: child.into_template(),
                }),
                key,
                handlers,
                children,
            ),
        };
        Box::new(StyledViewNode {
            inner: template,
            style,
            decl,
            stylesheet,
        })
    }
}

/// Attach what a kind cannot hold itself. A plain view returns unwrapped.
fn group(
    inner: Box<dyn DynTemplate>,
    key: Option<u64>,
    handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
    children: Vec<View>,
) -> Box<dyn DynTemplate> {
    if key.is_none() && handlers.is_empty() && children.is_empty() {
        return inner;
    }
    Box::new(GroupTemplate {
        node: Some(inner),
        key: key.map(Id::of),
        handlers,
        children,
    })
}

struct StyledViewNode {
    inner: Box<dyn DynTemplate>,
    style: StyleFacts,
    decl: Decl,
    stylesheet: Option<StyleEnv>,
}

impl Template for StyledViewNode {
    fn key(&self) -> Option<Id> {
        Template::key(&self.inner)
    }

    fn template_id(&self) -> crate::template::TemplateId {
        Template::template_id(&self.inner)
    }

    fn props_fingerprint(&self) -> Option<u64> {
        Template::props_fingerprint(&self.inner)
    }

    fn same_props(&self, retained: &crate::template::NodeInstance) -> bool {
        retained
            .downcast_ref::<StyledRetained>()
            .is_some_and(|previous| {
                previous.style == self.style
                    && previous.decl == self.decl
                    && previous.stylesheet == self.stylesheet
                    && Template::same_props(&self.inner, &previous.inner)
            })
    }

    fn retained_instance(&self) -> Option<crate::template::NodeInstance> {
        let inner = Template::retained_instance(&self.inner)?;
        Some(crate::template::NodeInstance::with_hooks(StyledRetained {
            rebuild: inner.rebuilder()?,
            inner,
            style: self.style.clone(),
            decl: self.decl.clone(),
            stylesheet: self.stylesheet.clone(),
        }))
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let styles = self.stylesheet.clone();
        // A builder sheet is fixed at declare time: it is not a provider signal, so it
        // joins the environment as a plain layer and nothing has to subscribe to it.
        let env = styles.as_ref().map(|styles| {
            let mut props = crate::env::Props::new();
            props.set(styles.clone());
            crate::env::Env::with_props(cx.env.clone(), (), props)
        });
        let root = match env {
            Some(env) => {
                let root = cx.with_env(env.clone(), |cx| self.inner.declare(cx, tree));
                tree.set_env_if_absent(root, Some(env));
                root
            }
            None => self.inner.declare(cx, tree),
        };
        finish_declare(tree, root, &self.style, &self.decl, &self.stylesheet, &[]);
        root
    }
}

struct StyledRetained {
    inner: crate::template::NodeInstance,
    rebuild: Arc<dyn crate::template::NodeRebuild>,
    style: StyleFacts,
    decl: Decl,
    stylesheet: Option<StyleEnv>,
}

impl crate::template::NodeHooks for StyledRetained {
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

impl crate::template::NodeRebuild for StyledRetained {
    fn rebuild(&self) -> Box<dyn DynTemplate> {
        Box::new(StyledViewNode {
            inner: self.rebuild.rebuild(),
            style: self.style.clone(),
            decl: self.decl.clone(),
            stylesheet: self.stylesheet.clone(),
        })
    }
}

/// Lower an view root into the template the reconciler consumes.
pub fn view_template(view: View) -> Box<dyn DynTemplate> {
    view.into_template()
}

type ReactiveBuild = Rc<dyn for<'a> Fn(&mut Cx<'a>) -> View>;

struct ReactiveClosure {
    build: ReactiveBuild,
    fingerprint: Id,
}

trait ReactiveView {
    fn into_template(self: Box<Self>) -> Box<dyn DynTemplate>;
}

impl ReactiveView for ReactiveClosure {
    fn into_template(self: Box<Self>) -> Box<dyn DynTemplate> {
        Box::new(ReactiveTemplate {
            build: self.build,
            fingerprint: self.fingerprint,
        })
    }
}

struct ReactiveTemplate {
    build: ReactiveBuild,
    fingerprint: Id,
}

impl Template for ReactiveTemplate {
    fn template_id(&self) -> crate::template::TemplateId {
        crate::template::TemplateId::of::<Self>()
    }

    fn props_fingerprint(&self) -> Option<u64> {
        Some(crate::template::props_hash(&self.fingerprint))
    }

    fn same_props(&self, retained: &crate::template::NodeInstance) -> bool {
        retained
            .downcast_ref::<ReactiveRetained>()
            .is_some_and(|previous| previous.fingerprint == self.fingerprint)
    }

    fn retained_instance(&self) -> Option<crate::template::NodeInstance> {
        Some(crate::template::NodeInstance::with_hooks(
            ReactiveRetained {
                build: Rc::clone(&self.build),
                fingerprint: self.fingerprint,
            },
        ))
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let view = (self.build)(cx);
        view.into_template().declare(cx, tree)
    }
}

impl crate::template::NodeHooks for ReactiveRetained {
    fn on_mount(&self, _cx: &mut Cx<'_>) {}

    fn on_unmount(&self, _cx: &mut Cx<'_>) {}
}

impl crate::template::NodeRebuild for ReactiveRetained {
    fn rebuild(&self) -> Box<dyn crate::template::DynTemplate> {
        Box::new(ReactiveTemplate {
            build: Rc::clone(&self.build),
            fingerprint: self.fingerprint,
        })
    }
}

#[derive(Clone)]
struct ReactiveRetained {
    build: ReactiveBuild,
    fingerprint: Id,
}

struct ProviderTemplate {
    provider: Provider,
    child: Box<dyn DynTemplate>,
}

impl Template for ProviderTemplate {
    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let env = self.provider.env(cx.env.clone());
        self.provider.register(cx);
        // The provider is transparent: it shares the node with its child, so the layer
        // must land on that node — later frames and the style pass read it from there.
        let root = cx.with_env(env.clone(), |cx| self.child.declare(cx, tree));
        tree.set_env_if_absent(root, Some(env));
        root
    }
}

/// Apply one view inline declaration to its retained element.
///
/// Content ink and metrics are not written here: the style pass settles them from the
/// sheet and the inline declaration together, so a value that stops being declared is
/// restored rather than left behind.
pub(crate) fn apply_decl(element: &mut crate::element::Element, decl: &Decl) {
    if let Some(size) = decl.size {
        element.layout.size_class = size;
    }
    if let Some(gap) = decl.gap {
        element.layout.gap = gap;
    }
    if let Some(padding) = decl.padding {
        element.layout.box_model.padding = padding;
    }
    if let Some(background) = decl.background {
        if let crate::draw::Shape::Box { fill, .. } = box_shape(&mut element.paint.shapes) {
            *fill = background;
        }
    }
    if let Some(radius) = decl.radius {
        if let crate::draw::Shape::Box { corners, .. } = box_shape(&mut element.paint.shapes) {
            *corners = radius;
        }
    }
    if let Some(disabled) = decl.disabled {
        element.interaction.disabled = disabled;
    }
    if let Some(transitions) = decl.transitions {
        element.paint.transitions = transitions;
    }
    if let Some(align) = decl.align {
        element.layout.grid.align = Some(align);
    }
}

fn finish_declare(
    tree: &mut ElementTree,
    id: ElementId,
    style: &StyleFacts,
    decl: &Decl,
    stylesheet: &Option<StyleEnv>,
    handlers: &[(crate::handlers::EventKind, crate::handlers::Action)],
) {
    let has_style = !style.role.is_none() || !style.node_id.is_none() || !style.classes.is_empty();
    let has_decl = decl != &Decl::new();
    if !has_style && !has_decl && stylesheet.is_none() && handlers.is_empty() {
        return;
    }
    if has_style || has_decl || stylesheet.is_some() {
        tree.set_style(
            id,
            has_style.then(|| style.clone()),
            has_decl.then(|| decl.clone()),
            stylesheet.clone(),
        );
    }
    for (kind, action) in handlers {
        tree.on(id, *kind, Rc::clone(action));
    }
}

/// Component identity is the Rust type plus an view key.
pub trait Component: PartialEq + 'static {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View>;

    fn on_mount(&self, cx: &mut Cx<'_>) {
        let _ = cx;
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        let _ = cx;
    }
}

trait DynComponent {
    /// Convert, taking the sibling key the view kept outside its kind.
    fn into_template(self: Box<Self>, key: Option<u64>) -> Box<dyn DynTemplate>;
}

struct ComponentNode<C> {
    value: Rc<C>,
    /// The key the declaration path used, qualified with `C`'s type.
    key: Option<Id>,
}

impl<C: Component + 'static> ComponentNode<C> {
    fn key_id(&self) -> Option<Id> {
        self.key
    }
}

impl<C: Component> crate::template::NodeRebuild for ComponentNode<C> {
    fn rebuild(&self) -> Box<dyn crate::template::DynTemplate> {
        Box::new(ComponentTemplate {
            value: Rc::clone(&self.value),
            key: self.key_id(),
        })
    }
}

impl<C: Component> crate::template::NodeHooks for ComponentNode<C> {
    fn on_mount(&self, cx: &mut Cx<'_>) {
        self.value.on_mount(cx)
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        self.value.on_unmount(cx)
    }
}

impl<C: Component> DynComponent for ComponentNode<C> {
    fn into_template(self: Box<Self>, key: Option<u64>) -> Box<dyn DynTemplate> {
        Box::new(ComponentTemplate {
            value: self.value,
            key: key.map(|key| Id::of((TypeId::of::<C>(), key))),
        })
    }
}

struct ComponentTemplate<C> {
    value: Rc<C>,
    key: Option<Id>,
}

impl<C: Component> ComponentTemplate<C> {
    fn fingerprint(&self) -> u64 {
        hash(&TypeId::of::<C>())
    }
}

impl<C: Component> Template for ComponentTemplate<C> {
    fn key(&self) -> Option<Id> {
        self.key
    }

    fn template_id(&self) -> crate::template::TemplateId {
        crate::template::TemplateId::of::<Self>()
    }

    fn props_fingerprint(&self) -> Option<u64> {
        Some(self.fingerprint())
    }

    fn same_props(&self, retained: &crate::template::NodeInstance) -> bool {
        retained
            .downcast_ref::<ComponentNode<C>>()
            .is_some_and(|previous| *previous.value == *self.value)
    }

    fn retained_instance(&self) -> Option<crate::template::NodeInstance> {
        let hooks = ComponentNode {
            value: Rc::clone(&self.value),
            key: self.key,
        };
        Some(crate::template::NodeInstance::with_hooks(hooks))
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        self.value.view(cx).into().into_template().declare(cx, tree)
    }
}

impl<C: Component> From<C> for View {
    fn from(value: C) -> Self {
        View {
            kind: ViewKind::Component(Box::new(ComponentNode {
                value: Rc::new(value),
                key: None,
            })),
            style: StyleFacts::default(),
            children: Vec::new(),
            key: None,
            handlers: Vec::new(),
            decl: Decl::new(),
            stylesheet: None,
        }
    }
}

/// Callback prop with pointer equality, so a rebuilt closure does not change props.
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

/// Internal erased element builder.
trait DynView {
    /// Convert, taking the parts the view kept outside its kind.
    fn into_template(
        self: Box<Self>,
        key: Option<u64>,
        children: Vec<View>,
        handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
    ) -> Box<dyn DynTemplate>;
}

#[derive(Clone, Copy)]
enum FlowKind {
    Row,
    Column,
    Stack,
    Scroll,
}

/// A container declared around children that outlived their kind.
struct GroupTemplate {
    node: Option<Box<dyn DynTemplate>>,
    key: Option<Id>,
    handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
    children: Vec<View>,
}

impl Template for GroupTemplate {
    fn key(&self) -> Option<Id> {
        self.key
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let root = match self.node {
            Some(node) => node.build(cx, tree),
            None => tree.declare_root(Div::new().column().into_element()),
        };
        let children = self
            .children
            .into_iter()
            .enumerate()
            .map(|(position, view)| view.into_template().build_at(cx, tree, position as u32))
            .collect::<Vec<_>>();
        if !children.is_empty() {
            tree.children(root, children);
        }
        for (kind, action) in self.handlers {
            tree.on(root, kind, action);
        }
        root
    }
}

struct ElementNode<T> {
    node: T,
}

impl<T> ElementNode<T> {
    fn new(node: T) -> Self {
        Self { node }
    }
}

impl<T> DynView for ElementNode<T>
where
    T: Template + 'static,
{
    fn into_template(
        self: Box<Self>,
        key: Option<u64>,
        children: Vec<View>,
        handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
    ) -> Box<dyn DynTemplate> {
        Box::new(ViewTemplate {
            node: self.node,
            key: key.map(|key| Id::of((TypeId::of::<T>(), key))),
            handlers,
            children,
        })
    }
}

struct ViewTemplate<T> {
    node: T,
    children: Vec<View>,
    key: Option<Id>,
    handlers: Vec<(crate::handlers::EventKind, crate::handlers::Action)>,
}

impl<T: Template + 'static> Template for ViewTemplate<T> {
    fn key(&self) -> Option<Id> {
        self.key
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let root = self.node.declare(cx, tree);
        let children = self
            .children
            .into_iter()
            .enumerate()
            .map(|(position, child)| child.into_template().build_at(cx, tree, position as u32))
            .collect::<Vec<_>>();
        if !children.is_empty() {
            tree.children(root, children);
        }
        for (kind, action) in self.handlers {
            tree.on(root, kind, action);
        }
        root
    }
}

macro_rules! view_builder {
    ($name:ident) => {
        impl ViewBuilder for $name {
            fn view_mut(&mut self) -> &mut View {
                &mut self.view
            }

            fn child(mut self, child: impl Into<View>) -> Self {
                self.view = self.view.child(child);
                self
            }
        }

        impl From<$name> for View {
            fn from(mut value: $name) -> Self {
                let mut view = std::mem::take(&mut value.view);
                let root = <$name as PrimitiveBuilder>::primitive(value);
                view.kind = ViewKind::Element(Box::new(ElementNode::new(root)));
                view
            }
        }
    };
}

trait PrimitiveBuilder: Sized {
    fn primitive(self) -> Box<dyn DynTemplate>;
}

pub struct DivView {
    view: View,
    flow: FlowKind,
}

impl DivView {
    fn new(flow: FlowKind) -> Self {
        Self {
            view: View::empty(),
            flow,
        }
    }
}

impl PrimitiveBuilder for DivView {
    fn primitive(self) -> Box<dyn DynTemplate> {
        let mut node = Div::new();
        node = match self.flow {
            FlowKind::Row => node.row(),
            FlowKind::Column => node.column(),
            FlowKind::Stack => node.stack(),
            FlowKind::Scroll => node.row().clip(Clip {
                x: Overflow::Scroll,
                y: Overflow::Scroll,
            }),
        };
        Box::new(node)
    }
}

view_builder!(DivView);

pub struct TextView {
    view: View,
    content: String,
}

impl TextView {
    fn new(content: impl Into<String>) -> Self {
        Self {
            view: View::empty(),
            content: content.into(),
        }
    }
}

impl PrimitiveBuilder for TextView {
    fn primitive(self) -> Box<dyn DynTemplate> {
        Box::new(crate::element::text(self.content))
    }
}

view_builder!(TextView);

pub struct ButtonView {
    view: View,
    label: String,
}

impl ButtonView {
    fn new(label: impl Into<String>) -> Self {
        Self {
            view: View::empty(),
            label: label.into(),
        }
    }

    pub fn primary(self) -> Self {
        self.role(Role::BUTTON).class("primary")
    }

    pub fn ghost(self) -> Self {
        self.role(Role::BUTTON).class("ghost")
    }

    pub fn on_click(mut self, handler: impl Fn() + 'static) -> Self {
        self.view.on_click(Rc::new(handler));
        self
    }
}

impl PrimitiveBuilder for ButtonView {
    fn primitive(self) -> Box<dyn DynTemplate> {
        Box::new(Div::new().row().child(crate::element::text(self.label)))
    }
}

view_builder!(ButtonView);

pub struct TextFieldView {
    view: View,
}

impl TextFieldView {
    fn new() -> Self {
        Self {
            view: View::empty(),
        }
    }

    pub fn text(self, _value: impl Into<String>) -> Self {
        self.role(Role::TEXTBOX)
    }

    pub fn placeholder(self, _text: impl Into<String>) -> Self {
        self.role(Role::TEXTBOX)
    }

    pub fn on_input(self, _handler: impl Fn(String) + 'static) -> Self {
        self.role(Role::TEXTBOX)
    }
}

impl PrimitiveBuilder for TextFieldView {
    fn primitive(self) -> Box<dyn DynTemplate> {
        Box::new(Div::new().row())
    }
}

view_builder!(TextFieldView);

pub struct ProviderView {
    view: View,
    provider: Provider,
    child: Option<View>,
}

impl ViewBuilder for ProviderView {
    fn view_mut(&mut self) -> &mut View {
        &mut self.view
    }

    fn child(mut self, child: impl Into<View>) -> Self {
        self.child = Some(child.into());
        self
    }
}

impl From<ProviderView> for View {
    fn from(mut value: ProviderView) -> Self {
        let mut view = std::mem::take(&mut value.view);
        view.kind = ViewKind::Provider(value.provider, Box::new(value.child.unwrap_or_default()));
        view
    }
}

/// One view root, consumed by the runtime's reconciler.
pub trait Application: Sized + 'static {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View>;

    fn on_close(&self) -> bool {
        true
    }
}
