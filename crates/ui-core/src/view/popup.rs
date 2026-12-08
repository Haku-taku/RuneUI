use crate::foundation::geom::Point;
use crate::input::shortcut::ShortcutId;
use crate::layout::{Fit, OverlayAlign, Presentation, Side, ViewportAnchor};
use crate::tree::attributes::{
    Identity, InteractionAttributes, Interactive, Keyed, NodeAttributes, NodeElement,
    ParentElement, RootAttributes, StyleAttributes, Styled,
};
use crate::tree::reference::ElementRef;

use super::{Callback, Child, Children, EventHandler, InitialFocus, RestoreFocus, View, ViewKind};

/// An anchored surface declaration with one styled element root.
///
/// Layout and drawing use viewport geometry while ownership stays logical.
/// Modal input shares the focus-scope engine; Escape and outside-press requests
/// reach the author through `on_dismiss`.
#[derive(Clone)]
pub struct Popup {
    root: RootAttributes,
    identity: Identity,
    children: Children,
    declaration: PopupDeclaration,
}

/// Geometry supplied by an element mount or a window-logical point.
#[derive(Clone, Debug, PartialEq)]
pub enum PopupAnchor {
    Element(ElementRef),
    Point(Point),
    /// The window's logical viewport, for a surface with no element to unfold from.
    Viewport(ViewportAnchor),
}

impl PopupAnchor {
    pub(crate) fn same_descriptor(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Element(left), Self::Element(right)) => left == right,
            (Self::Point(left), Self::Point(right)) => {
                left.x.to_bits() == right.x.to_bits() && left.y.to_bits() == right.y.to_bits()
            }
            (Self::Viewport(left), Self::Viewport(right)) => left == right,
            _ => false,
        }
    }
}

/// A close request, or notification that the anchor is no longer usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupDismissReason {
    Escape,
    Tab,
    OutsidePress,
    AnchorUnavailable,
}

/// How a menu session navigates its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuNavigation {
    /// Arrow keys move item focus and Enter/Space activate the focused item.
    Focus,
    /// The menu's node commands maintain an active item while focus stays in the menu.
    ActiveItem,
}

#[derive(Clone)]
pub(crate) struct PopupDeclaration {
    pub anchor: PopupAnchor,
    pub policy: PopupPolicy,
    pub on_dismiss: Option<Callback<PopupDismissReason>>,
    pub event_dismiss: Option<EventHandler<PopupDismissReason>>,
}

#[derive(Clone)]
pub(crate) struct PopupPolicy {
    pub side: Side,
    pub align: OverlayAlign,
    pub gap: f32,
    pub fit: Fit,
    pub presentation: Presentation,
    pub constrain_to_bounds: bool,
    pub window_title: Option<String>,
    pub modal: bool,
    pub interactive: bool,
    pub retain_pointer_focus: bool,
    pub menu_navigation: Option<MenuNavigation>,
    pub allowed_application_commands: Vec<ShortcutId>,
    pub dismiss_on_escape: bool,
    pub dismiss_on_outside_press: bool,
    pub dismiss_on_anchor_press: bool,
    pub initial_focus: Option<InitialFocus>,
    pub restore_focus: RestoreFocus,
}

impl Popup {
    pub fn new(anchor: impl Into<PopupAnchor>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            children: Children::default(),
            declaration: PopupDeclaration {
                anchor: anchor.into(),
                policy: PopupPolicy {
                    side: Side::Below,
                    align: OverlayAlign::Start,
                    gap: 0.0,
                    fit: Fit::FLIP_AND_SLIDE,
                    presentation: Presentation::Parent,
                    constrain_to_bounds: false,
                    window_title: None,
                    modal: false,
                    interactive: true,
                    retain_pointer_focus: false,
                    menu_navigation: None,
                    allowed_application_commands: Vec::new(),
                    dismiss_on_escape: true,
                    dismiss_on_outside_press: true,
                    dismiss_on_anchor_press: true,
                    initial_focus: None,
                    restore_focus: RestoreFocus::Previous,
                },
                on_dismiss: None,
                event_dismiss: None,
            },
        }
    }

    /// A panel centered in the window's logical viewport: the modal-dialog shape.
    pub fn centered() -> Self {
        Self::new(ViewportAnchor::CENTER)
    }

    /// A passive description that inherits presentation and retains trigger input.
    pub fn tooltip(anchor: impl Into<PopupAnchor>) -> Self {
        let mut popup = Self::new(anchor);
        popup.declaration.policy.interactive = false;
        popup.declaration.policy.dismiss_on_outside_press = false;
        popup.declaration.policy.restore_focus = RestoreFocus::None;
        popup
    }

    /// A menu session with focus entry, vertical navigation and focus restoration.
    pub fn menu(anchor: impl Into<PopupAnchor>) -> Self {
        let mut popup = Self::new(anchor);
        popup.declaration.policy.menu_navigation = Some(MenuNavigation::Focus);
        popup
    }

    /// Let a menu's node commands manage its active item instead of moving row focus.
    pub fn menu_navigation(mut self, navigation: MenuNavigation) -> Self {
        self.declaration.policy.menu_navigation = Some(navigation);
        self
    }

    /// A panel aligned inside the viewport on both axes, with no element anchor.
    pub fn viewport(anchor: ViewportAnchor) -> Self {
        Self::new(anchor)
    }

    pub fn anchor(mut self, anchor: impl Into<PopupAnchor>) -> Self {
        self.declaration.anchor = anchor.into();
        self
    }

    pub fn side(mut self, side: Side) -> Self {
        self.declaration.policy.side = side;
        self
    }

    pub fn align(mut self, align: OverlayAlign) -> Self {
        self.declaration.policy.align = align;
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.declaration.policy.gap = gap;
        self
    }

    pub fn fit(mut self, fit: Fit) -> Self {
        self.declaration.policy.fit = fit;
        self
    }

    /// Resize to the available anchor-side space and reflow scrollable content.
    ///
    /// Parent surfaces use their viewport; native surfaces use host bounds or
    /// compositor configuration. Content must provide its own scroll container.
    pub fn constrain_to_bounds(mut self, enabled: bool) -> Self {
        self.declaration.policy.constrain_to_bounds = enabled;
        self
    }

    /// Prefer a presentation, subject to host capability and the enclosing surface.
    pub fn prefer_presentation(mut self, presentation: Presentation) -> Self {
        self.declaration.policy.presentation = presentation;
        self
    }

    /// Compatibility spelling for [`Self::prefer_presentation`].
    pub fn presentation(self, presentation: Presentation) -> Self {
        self.prefer_presentation(presentation)
    }

    /// Set the title a [`Presentation::Window`](crate::layout::Presentation::Window)
    /// carries. A popup ignores it.
    pub fn window_title(mut self, title: impl Into<String>) -> Self {
        self.declaration.policy.window_title = Some(title.into());
        self
    }

    pub fn modal(mut self, modal: bool) -> Self {
        self.declaration.policy.modal = modal;
        self
    }

    /// Keep the current logical focus when a primary press lands inside this popup.
    ///
    /// Editable completion uses this with passive focus entry and nonfocusable
    /// options so pointer acceptance does not end the editor's native session.
    pub fn retain_pointer_focus(mut self, retain: bool) -> Self {
        self.declaration.policy.retain_pointer_focus = retain;
        self
    }

    /// Permit these application commands from outside this modal boundary.
    pub fn allow_application_commands(
        mut self,
        commands: impl IntoIterator<Item = ShortcutId>,
    ) -> Self {
        self.declaration.policy.allowed_application_commands = commands.into_iter().collect();
        self
    }

    pub fn dismiss_on_escape(mut self, enabled: bool) -> Self {
        self.declaration.policy.dismiss_on_escape = enabled;
        self
    }

    pub fn dismiss_on_outside_press(mut self, enabled: bool) -> Self {
        self.declaration.policy.dismiss_on_outside_press = enabled;
        self
    }

    /// Include the element anchor's subtree in the popup's pointer boundary.
    ///
    /// Editable suggestions set this to false so caret placement and selection
    /// on their input are delivered without an outside-dismissal press.
    pub fn dismiss_on_anchor_press(mut self, enabled: bool) -> Self {
        self.declaration.policy.dismiss_on_anchor_press = enabled;
        self
    }

    pub fn initial_focus(mut self, target: impl Into<InitialFocus>) -> Self {
        self.declaration.policy.initial_focus = Some(target.into());
        self
    }

    pub fn restore_focus(mut self, target: impl Into<RestoreFocus>) -> Self {
        self.declaration.policy.restore_focus = target.into();
        self
    }

    /// Use a mounted event endpoint for close requests, with transactional refresh.
    pub fn on_dismiss_event(mut self, callback: EventHandler<PopupDismissReason>) -> Self {
        self.declaration.on_dismiss = None;
        self.declaration.event_dismiss = Some(callback);
        self
    }

    pub fn on_dismiss(mut self, callback: Callback<PopupDismissReason>) -> Self {
        self.declaration.event_dismiss = None;
        self.declaration.on_dismiss = Some(callback);
        self
    }
}

impl From<ViewportAnchor> for PopupAnchor {
    fn from(value: ViewportAnchor) -> Self {
        Self::Viewport(value)
    }
}

impl Keyed for Popup {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl Styled for Popup {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}

impl NodeElement for Popup {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}

impl Interactive for Popup {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}

impl ParentElement for Popup {
    fn push_child(&mut self, child: Child) {
        self.children.push(child);
    }
}

impl From<Popup> for View {
    fn from(value: Popup) -> Self {
        Self {
            common: std::rc::Rc::new(value.root),
            identity: value.identity,
            children: value.children,
            kind: ViewKind::Popup(value.declaration),
            ..Self::empty()
        }
    }
}

impl From<ElementRef> for PopupAnchor {
    fn from(value: ElementRef) -> Self {
        Self::Element(value)
    }
}

impl From<&ElementRef> for PopupAnchor {
    fn from(value: &ElementRef) -> Self {
        Self::Element(value.clone())
    }
}

impl From<Point> for PopupAnchor {
    fn from(value: Point) -> Self {
        Self::Point(value)
    }
}

impl From<&Point> for PopupAnchor {
    fn from(value: &Point) -> Self {
        Self::Point(*value)
    }
}
