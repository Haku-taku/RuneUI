//! Owner-mounted passive descriptions over the engine's popup policy.

use ui_core::EventHandler;
use ui_core::layout::{OverlayAlign, Side};
use ui_core::view::{Popup, PopupDismissReason, Role};
use ui_core::{
    Component, ComponentInputs, Cx, ElementRef, Identity, NodeElement, ParentElement,
    RootAttributes, View,
};

/// A passive description whose owner controls its trigger and open session.
///
/// Delay, hover/focus eligibility and description relations belong to the owner.
/// Interactive content belongs in a normal popup rather than a tooltip.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Tooltip {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    anchor: ElementRef,
    side: Side,
    align: OverlayAlign,
    gap: f32,
    #[ui(events)]
    on_close: Option<EventHandler<PopupDismissReason>>,
}

impl Tooltip {
    /// Anchor a description to a live element in the same runtime.
    pub fn new(anchor: &ElementRef) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            anchor: anchor.clone(),
            side: Side::Above,
            align: OverlayAlign::Start,
            gap: 4.0,
            on_close: None,
        }
    }

    /// Choose the preferred side; the engine still flips and clamps as needed.
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Align the description along the anchor's cross axis.
    pub fn align(mut self, align: OverlayAlign) -> Self {
        self.align = align;
        self
    }

    /// Set the logical spacing from the anchor.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Request removal after Escape or loss of the anchor.
    pub fn on_close(mut self, action: impl Fn(PopupDismissReason) + 'static) -> Self {
        self.on_close = Some(EventHandler::new(action));
        self
    }
}

impl Component for Tooltip {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut popup = Popup::tooltip(&self.anchor)
            .class("ui-tooltip")
            .role(Role::TOOLTIP)
            .side(self.side)
            .align(self.align)
            .gap(self.gap)
            .child(cx.children());
        if let Some(action) = &self.on_close {
            popup = popup.on_dismiss_event(action.clone());
        }
        popup
    }
}
