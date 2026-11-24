//! MD3 exposed dropdown menu: the box that shows the chosen value above its menu.
//!
//! The box only reports an activation; the menu is the engine's own, so it dismisses, takes
//! keys and scrolls like every other, and the app opens it at this node.

use ui_core::geom::{Color, Corners, Insets};
use ui_core::layout::{AxisSize, Grow, SizeClass};
use ui_core::{Change, CursorShape, Decl, Id, NodeKind, Sense};
use ui_style::Style;
use ui_widgets::{Cx, IconSet, IconSource, Text, Widget, WidgetState};

use crate::paint::role;

/// The box's height, matching the text field it sits beside.
pub const SELECT_HEIGHT: f32 = 56.0;
/// `rounded_corners` on the MD3 shape scale.
const RADIUS: f32 = 4.0;
const PAD: f32 = 16.0;
/// The arrow's touch target, the text field's trailing icon slot.
const ARROW_BOX: f32 = 48.0;
const ARROW_SIZE: f32 = 24.0;
const VALUE_SIZE: f32 = 16.0;
/// An outlined control's border, and its focus weight.
const EDGE: f32 = 1.0;
const EDGE_FOCUSED: f32 = 2.0;

/// Everything a select is built with; the app owns the chosen value and the menu.
pub struct SelectParams<'a> {
    pub id: Id,
    /// The chosen value, in the app's words.
    pub value: &'a str,
    pub width: f32,
    pub disabled: bool,
}

pub struct Md3Select {
    id: Id,
    value: String,
    width: f32,
    disabled: bool,
    outline: Color,
    accent: Color,
    ink: Color,
    arrow_ink: Color,
}

impl Md3Select {
    pub fn new(params: SelectParams<'_>, pack: &Style) -> Self {
        Self {
            id: params.id,
            value: params.value.to_string(),
            width: params.width,
            disabled: params.disabled,
            outline: role(pack, "outline"),
            accent: role(pack, "primary"),
            ink: role(pack, "on_surface"),
            arrow_ink: role(pack, "on_surface_variant"),
        }
    }

    /// Where the value's text may run: the box less both paddings and the arrow's slot.
    fn value_width(&self) -> f32 {
        (self.width - 2.0 * PAD - ARROW_BOX).max(0.0)
    }
}

impl Widget for Md3Select {
    fn handles_disabled(&self) -> bool {
        true
    }

    /// A click or Enter/Space asks for the menu; the app names the rows and their order, so
    /// the box has nothing of its own to report.
    fn change(&self, state: &WidgetState, _bounds: ui_core::geom::Rect) -> Option<Change> {
        (state.activation() && !self.disabled).then_some(Change::Activated)
    }

    fn decl(&self, cx: &Cx<'_, '_>) -> Decl {
        let focused = cx.state(self.id).focused;
        let width = if focused { EDGE_FOCUSED } else { EDGE };
        let edge = if focused { self.accent } else { self.outline };
        let value = Text::new(
            self.id.with("value"),
            self.value.clone(),
            VALUE_SIZE,
            self.ink,
        )
        .max_width(self.value_width())
        .max_lines(1);
        let value_box = Decl::container(self.id.with("value-box"), NodeKind::Column).size(
            SizeClass {
                width: AxisSize::fill(0.0, 0.0),
                height: AxisSize::hug(0.0, 0.0),
                grow_x: Grow::Yes,
                grow_y: Grow::No,
            },
        );
        let arrow = IconSource::glyph("arrow_drop_down", IconSet::Outlined).resolve_with_size(
            self.id.with("arrow"),
            self.arrow_ink,
            ARROW_SIZE,
        );
        Decl::container(self.id, NodeKind::Row)
            .size(SizeClass {
                width: AxisSize::fixed(self.width),
                height: AxisSize::fixed(SELECT_HEIGHT),
                grow_x: Grow::No,
                grow_y: Grow::No,
            })
            .padding(Insets {
                left: PAD,
                top: 0.0,
                right: PAD,
                bottom: 0.0,
            })
            .gap(8.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .background(Color::TRANSPARENT, Corners::all(RADIUS))
            .border(edge, width)
            .sense(Sense::HOVER | Sense::CLICK | Sense::FOCUSABLE)
            .cursor(CursorShape::PointingHand)
            .disabled(self.disabled)
            .child(value_box.child(value.resolve()))
            .child(arrow)
    }
}
