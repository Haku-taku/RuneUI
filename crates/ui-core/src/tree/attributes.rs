use std::hash::Hash;
use std::rc::Rc;

use crate::foundation::cursor::CursorShape;
use crate::foundation::geom::{Color, Corners, Insets, Point};
use crate::foundation::id::Id;
use crate::input::dnd::DragData;
use crate::input::handlers::{Action, EventCtx, EventKind, EventKinds};
use crate::input::sense::Sense;
use crate::input::shortcut::{KeyChord, ShortcutBinding, ShortcutId};
use crate::layout::{
    Clip, GridArea, Grow, JustifyContent, Len, LenInsets, OverlayAlign, OverlayPlacement, Position,
    SizeClass,
};
use crate::reactive::anim::AnimSpec;
use crate::render::draw::Shape;
use crate::render::paint::PaintProperty;
use crate::style::{StyleInputs, StyleSink};
use crate::text::{Family, FontStyle, LineHeight, TextProperty, Variations, Weight};
use crate::tree::element::ElementData;
use crate::tree::reference::ElementRef;
use crate::tree::template::{ElementId, ElementTree};
use crate::view::{Class, ControlState, Role, StyleFacts, TransitionClasses};

/// Optional composition of attributes applied to an actual element root.
#[derive(Clone, Default, PartialEq)]
pub struct RootAttributes {
    pub(crate) style: StyleAttributes,
    pub(crate) node: NodeAttributes,
    pub(crate) interaction: InteractionAttributes,
}

/// Element-owned authored style values and consumer-typed inputs, never an Env snapshot.
#[derive(Clone, Default, PartialEq)]
pub struct StyleAttributes {
    pub(crate) values: StyleValues,
    pub(crate) inputs: StyleInputs,
    pub(crate) transition_classes: Option<Option<TransitionClasses>>,
}

/// Selector and semantic declarations, independent of event handling.
#[derive(Clone, Default, PartialEq)]
pub struct NodeAttributes {
    pub(crate) reference: Option<ElementRef>,
    pub(crate) facts: StyleFacts,
    pub(crate) states: crate::style::StateInputs,
}

/// Event and behavior declarations, independent of visual style storage.
#[derive(Clone, Default)]
pub struct InteractionAttributes {
    pub(crate) values: InteractionValues,
    pub(crate) handlers: Vec<(EventKinds, Action)>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InteractionValues {
    pub(crate) embedded: Option<crate::input::embedded::EmbeddedTarget>,
    pub(crate) indication: Option<crate::input::indication::IndicationValue>,
    pub(crate) sense: Sense,
    pub(crate) focusability: Option<crate::input::Focusability>,
    pub(crate) pointer_focus: Option<crate::input::PointerFocus>,
    pub(crate) disabled: Option<bool>,
    pub(crate) unavailable: bool,
    pub(crate) activation_keys: Option<crate::input::event::ActivationKeys>,
    pub(crate) semantics: crate::input::event::Semantics,
    pub(crate) drag: Option<Rc<DragData>>,
    pub(crate) drag_out: Option<bool>,
    pub(crate) drop_types: Option<Rc<Vec<String>>>,
    pub(crate) shortcuts: Vec<ShortcutBinding>,
}

impl PartialEq for InteractionValues {
    fn eq(&self, other: &Self) -> bool {
        self.embedded == other.embedded
            && self.indication == other.indication
            && self.sense == other.sense
            && self.focusability == other.focusability
            && self.pointer_focus == other.pointer_focus
            && self.unavailable == other.unavailable
            && self.activation_keys == other.activation_keys
            && self.semantics == other.semantics
            && self.disabled == other.disabled
            && crate::input::dnd::drag_data_eq(&self.drag, &other.drag)
            && self.drag_out == other.drag_out
            && self.drop_types == other.drop_types
            && self.shortcuts == other.shortcuts
    }
}

impl PartialEq for InteractionAttributes {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
            && self.handlers.len() == other.handlers.len()
            && self.handlers.iter().zip(&other.handlers).all(
                |((left_kinds, left_action), (right_kinds, right_action))| {
                    left_kinds == right_kinds && Rc::ptr_eq(left_action, right_action)
                },
            )
    }
}

/// A declaration's logical identity, not an attribute of its output element.
#[derive(Clone, Default, PartialEq)]
pub struct Identity {
    pub(crate) key: Option<Id>,
}

impl RootAttributes {
    pub fn new() -> Self {
        Self::default()
    }

    /// The caller's root binding, for components that also anchor to that root.
    pub fn reference(&self) -> Option<&ElementRef> {
        self.node.reference.as_ref()
    }

    /// Whether these authored attributes block input, excluding ancestor state.
    ///
    /// Components projecting attributes onto an inner control use this to gate
    /// sibling popup content through the same availability constraint.
    pub fn is_disabled(&self) -> bool {
        self.interaction.values.unavailable || self.interaction.values.disabled == Some(true)
    }

    pub fn with_style(mut self, style: StyleAttributes) -> Self {
        self.style.overlay(style);
        self
    }

    pub fn with_node(mut self, node: NodeAttributes) -> Self {
        self.node.overlay(node);
        self
    }

    pub fn with_interaction(mut self, interaction: InteractionAttributes) -> Self {
        self.interaction.overlay(interaction);
        self
    }

    pub(crate) fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn values(&self) -> AttributeValues {
        AttributeValues {
            style: self.style.values.clone(),
            interaction: self.interaction.values.clone(),
        }
    }

    pub(crate) fn inputs(&self) -> StyleInputs {
        let mut inputs = self.style.inputs.clone();
        inputs.states = self.node.states.clone();
        inputs
    }

    pub(crate) fn apply(&self, tree: &mut ElementTree, root: ElementId) {
        tree.overlay_attributes(root, self);
    }
}

impl StyleAttributes {
    pub fn new() -> Self {
        Self::default()
    }

    fn overlay(&mut self, upper: Self) {
        self.values.overlay(&upper.values);
        self.inputs.overlay(upper.inputs);
        if upper.transition_classes.is_some() {
            self.transition_classes = upper.transition_classes;
        }
    }
}

impl NodeAttributes {
    pub fn new() -> Self {
        Self::default()
    }

    fn overlay(&mut self, upper: Self) {
        if upper.reference.is_some() {
            self.reference = upper.reference;
        }
        if upper.facts.role.is_some() {
            self.facts.role = upper.facts.role;
        }
        if upper.facts.node_id.is_some() {
            self.facts.node_id = upper.facts.node_id;
        }
        for class in upper.facts.classes {
            self.facts.set_class(class, true);
        }
        self.facts.states = upper
            .states
            .overlay_states(self.facts.states, upper.facts.states);
        self.states.overlay(upper.states);
    }
}

impl InteractionAttributes {
    pub fn new() -> Self {
        Self::default()
    }

    fn overlay(&mut self, upper: Self) {
        self.values.overlay(&upper.values);
        self.handlers.extend(upper.handlers);
    }
}

impl InteractionValues {
    fn overlay(&mut self, upper: &Self) {
        if upper.embedded.is_some() {
            self.embedded = upper.embedded.clone();
        }
        if upper.indication.is_some() {
            self.indication = upper.indication.clone();
        }
        self.sense |= upper.sense;
        self.unavailable |= upper.unavailable;
        if upper.activation_keys.is_some() {
            self.activation_keys = upper.activation_keys;
        }
        self.semantics.overlay(&upper.semantics);
        if upper.focusability.is_some() {
            self.focusability = upper.focusability;
        }
        if upper.pointer_focus.is_some() {
            self.pointer_focus = upper.pointer_focus;
        }
        if upper.disabled.is_some() {
            self.disabled = upper.disabled;
        }
        if upper.drag.is_some() {
            self.drag = upper.drag.clone();
        }
        if upper.drag_out.is_some() {
            self.drag_out = upper.drag_out;
        }
        if upper.drop_types.is_some() {
            self.drop_types = upper.drop_types.clone();
        }
        self.shortcuts.extend(upper.shortcuts.clone());
    }
}

impl Identity {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Styled for StyleAttributes {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self
    }
}

impl NodeElement for NodeAttributes {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self
    }
}

impl Interactive for InteractionAttributes {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self
    }
}

impl Keyed for Identity {
    fn identity_mut(&mut self) -> &mut Identity {
        self
    }
}

impl Styled for RootAttributes {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        &mut self.style
    }
}

impl NodeElement for RootAttributes {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        &mut self.node
    }
}

impl Interactive for RootAttributes {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        &mut self.interaction
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AttributeValues {
    pub(crate) style: StyleValues,
    pub(crate) interaction: InteractionValues,
}

impl AttributeValues {
    pub(crate) fn overlay(&mut self, upper: &Self) {
        self.style.overlay(&upper.style);
        self.interaction.overlay(&upper.interaction);
    }

    pub(crate) fn apply(&self, element: &mut ElementData) {
        self.style.apply(element);
        self.interaction.apply(element);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StyleValues {
    pub(crate) style: StyleSink,
    pub(crate) offset: Option<Point>,
    pub(crate) position: Option<Position>,
    pub(crate) inset: Option<LenInsets>,
    pub(crate) z: Option<i32>,
    pub(crate) overlay: Option<OverlayPlacement>,
    pub(crate) lift: Option<bool>,
    pub(crate) border_space: Option<Insets>,
    pub(crate) grid_area: Option<GridArea>,
    pub(crate) stack_align: Option<(OverlayAlign, OverlayAlign)>,
    pub(crate) scale: Option<f32>,
    pub(crate) border_color: Option<Color>,
    pub(crate) border_width: Option<f32>,
    pub(crate) outline_color: Option<Color>,
    pub(crate) outline_width: Option<f32>,
    pub(crate) gradient: Option<crate::render::draw::Gradient>,
    pub(crate) image: Option<crate::tree::ImageSpec>,
    pub(crate) backdrop: Option<crate::tree::BackdropBlur>,
    pub(crate) effects: Option<Vec<crate::render::effect::Effect>>,
    pub(crate) offscreen: Option<bool>,
    pub(crate) external_visual: Option<crate::render::draw::ExternalVisualId>,
    pub(crate) shapes: Vec<Shape>,
}

impl StyleValues {
    pub(crate) fn overlay(&mut self, upper: &Self) {
        self.style.overlay(&upper.style);
        macro_rules! overlay {
            ($($field:ident),* $(,)?) => {$(
                if upper.$field.is_some() {
                    self.$field = upper.$field.clone();
                }
            )*};
        }
        overlay!(
            offset,
            position,
            inset,
            z,
            overlay,
            lift,
            border_space,
            grid_area,
            stack_align,
            scale,
            border_color,
            border_width,
            outline_color,
            outline_width,
            gradient,
            image,
            backdrop,
            effects,
            offscreen,
            external_visual
        );
        self.shapes.extend(upper.shapes.clone());
    }

    pub(crate) fn apply(&self, element: &mut ElementData) {
        crate::style::lower_properties(element, &self.style);
        element.text.overlay(&self.style.text);
        if let Some(offset) = self.offset {
            element.layout.offset = offset;
        }
        if let Some(position) = self.position {
            element.layout.placement.position = position;
        }
        if let Some(inset) = self.inset.clone() {
            element.layout.placement.inset = inset;
        }
        if let Some(z) = self.z {
            element.layout.placement.z = z;
        }
        if let Some(overlay) = self.overlay {
            element.layout.placement.overlay = Some(overlay);
        }
        if let Some(lift) = self.lift {
            element.layout.placement.lift = lift;
        }
        if let Some(border) = self.border_space {
            element.layout.box_model.border = border;
        }
        if let Some(area) = self.grid_area {
            element.layout.grid.area = Some(area);
        }
        if let Some(align) = self.stack_align {
            element.layout.stack_align = align;
        }
        if let Some(scale) = self.scale {
            element.paint.values.scale = Some(scale);
        }
        if let Some(backdrop) = self.backdrop {
            element.paint.backdrop_blur = Some(backdrop);
        }
        if let Some(effects) = &self.effects {
            element.paint.effects = effects.clone();
        }
        if let Some(offscreen) = self.offscreen {
            element.paint.offscreen = offscreen;
        }
        if let Some(visual) = self.external_visual {
            element.paint.external_visual = Some(visual);
        }
        if self.outline_color.is_some() || self.outline_width.is_some() {
            let (color, width) = element.paint.outline.unwrap_or((Color::TRANSPARENT, 0.0));
            element.paint.outline = Some((
                self.outline_color.unwrap_or(color),
                self.outline_width.unwrap_or(width),
            ));
        }
        if self.border_color.is_some() || self.border_width.is_some() {
            if let Shape::Box { border, .. } =
                crate::tree::element::box_shape(&mut element.paint.shapes)
            {
                let (color, width) = border.unwrap_or((Color::TRANSPARENT, 1.0));
                *border = Some((
                    self.border_color.unwrap_or(color),
                    self.border_width.unwrap_or(width),
                ));
            }
        }
        if let Some(value) = self.gradient {
            if let Shape::Box { gradient, .. } =
                crate::tree::element::box_shape(&mut element.paint.shapes)
            {
                *gradient = Some(value);
            }
        }
        if let Some(value) = &self.image {
            if let Shape::Box { image, .. } =
                crate::tree::element::box_shape(&mut element.paint.shapes)
            {
                *image = Some(value.clone());
            }
        }
        for (property, stated) in [
            (TextProperty::Size, self.style.text.size.is_some()),
            (TextProperty::Weight, self.style.text.weight.is_some()),
            (
                TextProperty::LetterSpacing,
                self.style.text.letter_spacing.is_some(),
            ),
            (
                TextProperty::WordSpacing,
                self.style.text.word_spacing.is_some(),
            ),
            (
                TextProperty::LineHeight,
                self.style.text.line_height.is_some(),
            ),
            (TextProperty::Indent, self.style.text.indent.is_some()),
        ] {
            if stated {
                element.dependencies.set_parent(property, false);
                if let Some(relative) = element.relative.as_mut() {
                    relative.clear_text(property);
                }
            }
        }
        if self.style.ink.is_some() {
            element.dependencies.set_parent(PaintProperty::Color, false);
        }
        for (property, stated) in [
            (PaintProperty::Fill, self.style.fill.is_some()),
            (PaintProperty::Radius, self.style.radius.is_some()),
            (PaintProperty::Shadow, self.style.shadow.is_some()),
            (PaintProperty::Opacity, self.style.opacity.is_some()),
            (PaintProperty::Transform, self.style.transform.is_some()),
            (
                PaintProperty::TransformOrigin,
                self.style.transform_origin.is_some(),
            ),
            (
                PaintProperty::OutlineWidth,
                self.style.outline.is_some() || self.outline_width.is_some(),
            ),
            (
                PaintProperty::OutlineColor,
                self.style.outline.is_some() || self.outline_color.is_some(),
            ),
            (
                PaintProperty::OutlineOffset,
                self.style.outline_offset.is_some(),
            ),
            (PaintProperty::BorderWidth, self.border_width.is_some()),
            (PaintProperty::BorderColor, self.border_color.is_some()),
        ] {
            if stated {
                element.dependencies.set_parent(property, false);
                element.dependencies.set_current_color(property, false);
            }
        }
        for (property, stated) in [
            (
                crate::layout::transition::LayoutProperty::Width,
                self.style.width.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::Height,
                self.style.height.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::RowGap,
                self.style.row_gap.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::ColumnGap,
                self.style.column_gap.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::Padding,
                self.style.padding.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::Margin,
                self.style.margin.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::FlexGrow,
                self.style.grow_x.is_some() || self.style.grow_y.is_some(),
            ),
            (
                crate::layout::transition::LayoutProperty::BorderWidth,
                self.border_space.is_some(),
            ),
        ] {
            if stated {
                element.dependencies.set_parent(property, false);
            }
        }
        if let Some(relative) = element.relative.as_mut() {
            for (property, stated) in [
                (
                    crate::layout::transition::LayoutProperty::Width,
                    self.style.width.is_some(),
                ),
                (
                    crate::layout::transition::LayoutProperty::Height,
                    self.style.height.is_some(),
                ),
                (
                    crate::layout::transition::LayoutProperty::RowGap,
                    self.style.row_gap.is_some(),
                ),
                (
                    crate::layout::transition::LayoutProperty::ColumnGap,
                    self.style.column_gap.is_some(),
                ),
            ] {
                if stated {
                    relative.clear_layout(property);
                }
            }
            if self.style.padding.is_some() {
                relative.clear_padding();
            }
            if self.style.margin.is_some() {
                relative.clear_margin();
            }
            if self.border_space.is_some() {
                relative.clear_layout(crate::layout::transition::LayoutProperty::BorderWidth);
            }
            if self.style.radius.is_some() {
                relative.clear_radius();
            }
            if self.style.shadow.is_some() {
                relative.clear_shadows();
            }
            if self.style.transform.is_some() {
                relative.clear_transform();
            }
            if self.style.transform_origin.is_some() {
                relative.clear_transform_origin();
            }
            if self.style.outline.is_some() || self.outline_width.is_some() {
                relative.clear_paint(PaintProperty::OutlineWidth);
            }
            if self.style.outline_offset.is_some() {
                relative.clear_paint(PaintProperty::OutlineOffset);
            }
        }
    }
}

impl InteractionValues {
    fn apply(&self, element: &mut ElementData) {
        if self.embedded.is_some() {
            element.interaction.embedded = self.embedded.clone();
        }
        if let Some(indication) = &self.indication {
            element.interaction.indication = Some(indication.clone());
        }
        if let Some(focusability) = self.focusability {
            element.interaction.focusability = focusability;
        }
        if let Some(pointer_focus) = self.pointer_focus {
            element.interaction.pointer_focus = pointer_focus;
        }
        if let Some(disabled) = self.disabled {
            element.interaction.disabled = disabled;
        }
        element.interaction.unavailable |= self.unavailable;
        if self.activation_keys.is_some() {
            element.interaction.activation_keys = self.activation_keys;
        }
        element.interaction.semantics.overlay(&self.semantics);
        if let Some(editor) = element
            .content
            .as_ref()
            .and_then(|content| content.editor())
        {
            element.interaction.semantics.read_only = Some(editor.read_only());
        }
        element.interaction.sense |= self.sense;
        if let Some(drag) = &self.drag {
            element.interaction.drag = Some(drag.clone());
        }
        if let Some(drag_out) = self.drag_out {
            element.interaction.drag_out = drag_out;
        }
        if let Some(types) = &self.drop_types {
            element.interaction.drop_types = Some(types.clone());
        }
        for shortcut in &self.shortcuts {
            if !element.interaction.shortcuts.contains(shortcut) {
                element.interaction.shortcuts.push(*shortcut);
            }
        }
    }
}

/// Opt-in logical identity; keys belong to declarations, not root overlays.
pub trait Keyed: Sized {
    fn identity_mut(&mut self) -> &mut Identity;

    fn key(mut self, key: impl Hash + 'static) -> Self {
        self.identity_mut().key = Some(Id::of(key));
        self
    }
}

/// Opt-in selector and semantic declarations; no behavior is installed by a role.
pub trait NodeElement: Sized {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes;

    fn bind(mut self, reference: &ElementRef) -> Self {
        self.node_attributes_mut().reference = Some(reference.clone());
        self
    }
    fn class(mut self, class: impl Into<Class>) -> Self {
        self.node_attributes_mut()
            .facts
            .set_class(class.into(), true);
        self
    }
    fn node_id(mut self, id: impl Into<Id>) -> Self {
        self.node_attributes_mut().facts.node_id = Some(id.into());
        self
    }
    fn role(mut self, role: Role) -> Self {
        self.node_attributes_mut().facts.role = Some(role);
        self
    }
    fn state(mut self, state: ControlState, enabled: bool) -> Self {
        self.node_attributes_mut().states.clear_state_signals(state);
        self.node_attributes_mut().facts.set_state(state, enabled);
        self
    }
    fn states(mut self, states: ControlState) -> Self {
        self.node_attributes_mut().states.clear_all_state_signals();
        self.node_attributes_mut().facts.states = states;
        self
    }
    fn state_signal(mut self, state: ControlState, signal: crate::Signal<bool>) -> Self {
        self.node_attributes_mut()
            .states
            .set_state_signal(state, signal);
        self
    }
    fn checked(self, checked: bool) -> Self {
        self.state(ControlState::CHECKED, checked)
    }
    fn selected(self, selected: bool) -> Self {
        self.state(ControlState::SELECTED, selected)
    }
    fn indeterminate(self, value: bool) -> Self {
        self.state(ControlState::INDETERMINATE, value)
    }
    fn placeholder_shown(self, value: bool) -> Self {
        self.state(ControlState::PLACEHOLDER_SHOWN, value)
    }
    fn checked_signal(self, signal: crate::Signal<bool>) -> Self {
        self.state_signal(ControlState::CHECKED, signal)
    }
}

/// Opt-in styling; fluent methods preserve the concrete declaration type.
pub trait Styled: Sized {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes;

    fn style(mut self, style: StyleAttributes) -> Self {
        self.style_attributes_mut().overlay(style);
        self
    }
    fn transition_classes(mut self, classes: impl Into<Option<TransitionClasses>>) -> Self {
        self.style_attributes_mut().transition_classes = Some(classes.into());
        self
    }
    fn style_input<Value: 'static>(mut self, value: Value) -> Self {
        self.style_attributes_mut().inputs.set(value);
        self
    }
    fn style_signal<Value: 'static>(mut self, signal: crate::Signal<Value>) -> Self {
        self.style_attributes_mut().inputs.set_signal(signal);
        self
    }
    fn padding(mut self, padding: impl Into<crate::layout::LenInsets>) -> Self {
        self.style_attributes_mut().values.style.padding = Some(padding.into());
        self
    }
    fn margin(mut self, margin: impl Into<crate::layout::LenInsets>) -> Self {
        self.style_attributes_mut().values.style.margin = Some(margin.into());
        self
    }
    fn border_space(mut self, border: impl Into<Insets>) -> Self {
        self.style_attributes_mut().values.border_space = Some(border.into());
        self
    }
    fn width(mut self, width: f32) -> Self {
        self.style_attributes_mut().values.style.width =
            Some(crate::layout::AxisSize::fixed(width));
        self
    }
    /// Raise the axis' floor without choosing how it otherwise sizes.
    fn min_width(mut self, width: f32) -> Self {
        let axis = self
            .style_attributes_mut()
            .values
            .style
            .width
            .get_or_insert_with(|| crate::layout::AxisSize::hug(0.0, 0.0));
        axis.min = crate::layout::Len::Px(width.max(0.0));
        axis.min_stated = true;
        self
    }
    /// Cap the width without choosing how the axis otherwise sizes.
    ///
    /// CSS `max-width` is not `width`: a hug axis keeps hugging below the cap, and a
    /// fill axis keeps filling below it. A later `width` call replaces the whole axis,
    /// so call this after the sizing choice.
    fn max_width(mut self, width: f32) -> Self {
        let axis = self
            .style_attributes_mut()
            .values
            .style
            .width
            .get_or_insert_with(|| crate::layout::AxisSize::hug(0.0, 0.0));
        axis.max = Len::Px(width.max(0.0));
        self
    }
    fn height(mut self, height: f32) -> Self {
        self.style_attributes_mut().values.style.height =
            Some(crate::layout::AxisSize::fixed(height));
        self
    }
    /// Cap the height without choosing how the axis otherwise sizes.
    fn max_height(mut self, height: f32) -> Self {
        let axis = self
            .style_attributes_mut()
            .values
            .style
            .height
            .get_or_insert_with(|| crate::layout::AxisSize::hug(0.0, 0.0));
        axis.max = Len::Px(height.max(0.0));
        self
    }
    fn size(mut self, size: SizeClass) -> Self {
        let style = &mut self.style_attributes_mut().values.style;
        style.width = Some(size.width);
        style.height = Some(size.height);
        if size.grow_x != crate::layout::Grow::No {
            style.grow_x = Some(size.grow_x);
        }
        if size.grow_y != crate::layout::Grow::No {
            style.grow_y = Some(size.grow_y);
        }
        self
    }
    fn fill(mut self) -> Self {
        self.style_attributes_mut().values.style.width =
            Some(crate::layout::AxisSize::fill(0.0, 0.0));
        self.style_attributes_mut().values.style.height =
            Some(crate::layout::AxisSize::fill(0.0, 0.0));
        self
    }
    fn grow(mut self) -> Self {
        self.style_attributes_mut().values.style.grow_x = Some(Grow::Flex(1.0));
        self.style_attributes_mut().values.style.grow_y = Some(Grow::Flex(1.0));
        self
    }
    fn aspect_ratio(mut self, ratio: f32) -> Self {
        self.style_attributes_mut().values.style.aspect_ratio =
            Some((ratio.is_finite() && ratio > 0.0).then_some(ratio));
        self
    }
    fn offset(mut self, x: f32, y: f32) -> Self {
        self.style_attributes_mut().values.offset = Some(Point::new(x, y));
        self
    }
    /// CSS `position`; `Static` keeps the node in the flow.
    fn position(mut self, position: Position) -> Self {
        self.style_attributes_mut().values.position = Some(position);
        self
    }
    fn relative(self) -> Self {
        self.position(Position::Relative)
    }
    fn absolute(self) -> Self {
        self.position(Position::Absolute)
    }
    fn fixed(self) -> Self {
        self.position(Position::Fixed)
    }
    /// Placement insets in author lengths; `LenInsets::AUTO` leaves a side to the solver.
    fn inset(mut self, inset: impl Into<LenInsets>) -> Self {
        self.style_attributes_mut().values.inset = Some(inset.into());
        self
    }
    /// Stacking order among positioned siblings; higher paints later and hits first.
    fn z(mut self, z: i32) -> Self {
        self.style_attributes_mut().values.z = Some(z);
        self
    }
    /// Anchor this node as an overlay; the engine places it from the anchor and lets it
    /// escape every clipping ancestor.
    fn overlay_placement(mut self, placement: OverlayPlacement) -> Self {
        let values = &mut self.style_attributes_mut().values;
        values.position = Some(Position::Absolute);
        values.overlay = Some(placement);
        self
    }
    /// Keep the layout slot but paint at the top layer, free of ancestor clips.
    fn lifted(mut self) -> Self {
        self.style_attributes_mut().values.lift = Some(true);
        self
    }
    fn grid_area(mut self, row: u32, column: u32, row_span: u32, column_span: u32) -> Self {
        self.style_attributes_mut().values.grid_area = Some(GridArea {
            row,
            col: column,
            row_span: row_span.max(1),
            col_span: column_span.max(1),
        });
        self
    }
    fn gap(self, gap: f32) -> Self {
        self.row_gap(gap).column_gap(gap)
    }
    fn row_gap(mut self, gap: f32) -> Self {
        self.style_attributes_mut().values.style.row_gap = Some(gap);
        self
    }
    fn column_gap(mut self, gap: f32) -> Self {
        self.style_attributes_mut().values.style.column_gap = Some(gap);
        self
    }
    fn justify_content(mut self, justify: JustifyContent) -> Self {
        self.style_attributes_mut().values.style.justify_content = Some(justify);
        self
    }
    fn cross_align(mut self, align: f32) -> Self {
        self.style_attributes_mut().values.style.cross_align = Some(align);
        self
    }
    fn cross_pos(mut self, position: f32) -> Self {
        self.style_attributes_mut().values.style.cross_pos = Some(position);
        self
    }
    fn align(mut self, align: crate::layout::Align) -> Self {
        self.style_attributes_mut().values.style.self_align = Some(align);
        self
    }
    fn justify_self(mut self, justify: crate::layout::Align) -> Self {
        self.style_attributes_mut().values.style.self_justify = Some(justify);
        self
    }
    fn stack_align(self, align: OverlayAlign) -> Self {
        self.stack_align_axes(align, align)
    }
    fn stack_align_axes(mut self, x: OverlayAlign, y: OverlayAlign) -> Self {
        self.style_attributes_mut().values.stack_align = Some((x, y));
        self
    }
    fn clip(mut self, clip: Clip) -> Self {
        self.style_attributes_mut().values.style.overflow_x = Some(clip.x);
        self.style_attributes_mut().values.style.overflow_y = Some(clip.y);
        self
    }
    fn background_color(mut self, color: impl Into<Color>) -> Self {
        self.style_attributes_mut().values.style.fill = Some(color.into());
        self
    }
    fn background(self, color: impl Into<Color>) -> Self {
        self.background_color(color)
    }
    fn border_radius(mut self, corners: impl Into<Corners>) -> Self {
        self.style_attributes_mut().values.style.radius = Some(corners.into());
        self
    }
    fn radius(self, corners: impl Into<Corners>) -> Self {
        self.border_radius(corners)
    }
    fn color(mut self, color: impl Into<Color>) -> Self {
        self.style_attributes_mut().values.style.ink = Some(color.into());
        self
    }
    fn border_color(mut self, color: impl Into<Color>) -> Self {
        self.style_attributes_mut().values.border_color = Some(color.into());
        self
    }
    fn border_width(mut self, width: f32) -> Self {
        self.style_attributes_mut().values.border_width = Some(width);
        self
    }
    fn outline(self, color: impl Into<Color>, width: f32) -> Self {
        self.outline_color(color).outline_width(width)
    }
    fn outline_width(mut self, width: f32) -> Self {
        self.style_attributes_mut().values.outline_width = Some(width);
        self
    }
    fn outline_color(mut self, color: impl Into<Color>) -> Self {
        self.style_attributes_mut().values.outline_color = Some(color.into());
        self
    }
    fn outline_offset(mut self, offset: f32) -> Self {
        self.style_attributes_mut().values.style.outline_offset = Some(offset);
        self
    }
    fn visible(mut self, visible: bool) -> Self {
        self.style_attributes_mut().values.style.visible = Some(visible);
        self
    }
    fn box_shadow(mut self, shadows: impl Into<crate::render::paint::ShadowList>) -> Self {
        self.style_attributes_mut().values.style.shadow = Some(Some(shadows.into()));
        self
    }
    fn background_gradient(
        mut self,
        from: Color,
        to: Color,
        axis: crate::render::draw::GradientAxis,
    ) -> Self {
        self.style_attributes_mut().values.gradient =
            Some(crate::render::draw::Gradient::new(from, to, axis));
        self
    }
    fn background_image(mut self, id: u64, fit: crate::tree::ImageFit) -> Self {
        self.style_attributes_mut().values.image = Some(crate::tree::ImageSpec {
            id,
            fit,
            sampling: crate::render::draw::Sampling::Smooth,
        });
        self
    }
    /// Place a producer-owned compositor visual without adding a content or event route.
    fn external_visual(mut self, visual: crate::render::draw::ExternalVisualId) -> Self {
        self.style_attributes_mut().values.external_visual = Some(visual);
        self
    }
    fn shapes(mut self, shapes: Vec<Shape>) -> Self {
        self.style_attributes_mut().values.shapes.extend(shapes);
        self
    }
    fn opacity(mut self, opacity: f32) -> Self {
        self.style_attributes_mut().values.style.opacity = Some(if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        });
        self
    }
    fn scale(mut self, scale: f32) -> Self {
        self.style_attributes_mut().values.scale = Some(if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        });
        self
    }
    fn transform(mut self, transform: crate::render::transform::TransformList) -> Self {
        self.style_attributes_mut().values.style.transform = Some(transform);
        self
    }
    fn transform_origin(mut self, origin: crate::render::transform::TransformOrigin) -> Self {
        self.style_attributes_mut().values.style.transform_origin = Some(origin);
        self
    }
    fn backdrop_blur(mut self, blur: crate::tree::BackdropBlur) -> Self {
        self.style_attributes_mut().values.backdrop = Some(blur);
        self
    }
    fn effects(mut self, effects: Vec<crate::render::effect::Effect>) -> Self {
        self.style_attributes_mut().values.effects = Some(effects);
        self
    }
    fn offscreen(mut self) -> Self {
        self.style_attributes_mut().values.offscreen = Some(true);
        self
    }
    fn transition(mut self, property: PaintProperty, spec: AnimSpec) -> Self {
        let transitions = self
            .style_attributes_mut()
            .values
            .style
            .transitions
            .get_or_insert_with(|| Rc::new(crate::PaintTransitions::NONE));
        Rc::make_mut(transitions).set(property, spec);
        self
    }
    fn transition_text(mut self, property: TextProperty, spec: AnimSpec) -> Self {
        let transitions = self
            .style_attributes_mut()
            .values
            .style
            .text_transitions
            .get_or_insert_with(|| Rc::new(crate::text::TextTransitions::NONE));
        Rc::make_mut(transitions).set(property, spec);
        self
    }
    fn animate_opacity(self, target: f32, spec: AnimSpec) -> Self {
        self.opacity(target)
            .transition(PaintProperty::Opacity, spec)
    }
    fn animate_offset(self, target: Point, spec: AnimSpec) -> Self {
        self.offset(target.x, target.y)
            .transition(PaintProperty::Translate, spec)
    }
    fn cursor(mut self, cursor: CursorShape) -> Self {
        self.style_attributes_mut().values.style.cursor = Some(cursor);
        self
    }
    fn text_style(mut self, style: impl Into<crate::view::TextStyleDecl>) -> Self {
        let style = style.into();
        if let Some(size) = style.size {
            self = self.font_size(size);
        }
        if let Some(weight) = style.weight {
            self = self.font_weight(weight);
        }
        self
    }
    fn font_size(mut self, size: f32) -> Self {
        self.style_attributes_mut().values.style.text.size = Some(size);
        self
    }
    fn font_weight(mut self, weight: Weight) -> Self {
        self.style_attributes_mut().values.style.text.weight = Some(weight);
        self
    }
    fn bold(self) -> Self {
        self.font_weight(Weight::BOLD)
    }
    fn font_style(mut self, style: FontStyle) -> Self {
        self.style_attributes_mut().values.style.text.italic = Some(style == FontStyle::Italic);
        self
    }
    fn italic(self) -> Self {
        self.font_style(FontStyle::Italic)
    }
    fn font_family(mut self, family: Family) -> Self {
        self.style_attributes_mut().values.style.text.family = Some(family);
        self
    }
    fn font_variations(mut self, variations: Variations) -> Self {
        self.style_attributes_mut().values.style.text.variations = Some(variations);
        self
    }
    fn named(self, family: &'static str) -> Self {
        self.font_family(Family::Named(family))
    }
    fn letter_spacing(mut self, spacing: f32) -> Self {
        self.style_attributes_mut().values.style.text.letter_spacing = Some(spacing);
        self
    }
    fn word_spacing(mut self, spacing: f32) -> Self {
        self.style_attributes_mut().values.style.text.word_spacing = Some(spacing);
        self
    }
    fn line_height(mut self, height: impl Into<LineHeight>) -> Self {
        self.style_attributes_mut().values.style.text.line_height = Some(height.into());
        self
    }
    fn text_indent(mut self, indent: f32) -> Self {
        self.style_attributes_mut().values.style.text.indent = Some(indent);
        self
    }
}

/// Opt-in event and behavior configuration, without requiring style storage.
pub trait Interactive: Sized {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes;

    /// Attach a foreign input consumer without bypassing node hit testing or focus.
    fn embedded_input(mut self, input: crate::input::embedded::EmbeddedTarget) -> Self {
        self.interaction_attributes_mut().values.embedded = Some(input);
        self
    }

    /// Attach one visual feedback policy without adding a container or event handler.
    fn indication(mut self, indication: impl crate::input::indication::Indication) -> Self {
        self.interaction_attributes_mut().values.indication =
            Some(crate::input::indication::IndicationValue::new(indication));
        self
    }

    fn focusability(mut self, focusability: crate::input::Focusability) -> Self {
        self.interaction_attributes_mut().values.focusability = Some(focusability);
        self
    }

    fn pointer_focus(mut self, pointer_focus: crate::input::PointerFocus) -> Self {
        self.interaction_attributes_mut().values.pointer_focus = Some(pointer_focus);
        self
    }

    fn sense(mut self, sense: Sense) -> Self {
        self.interaction_attributes_mut().values.sense |= sense;
        self
    }
    fn disabled(mut self, disabled: bool) -> Self {
        self.interaction_attributes_mut().values.disabled = Some(disabled);
        self
    }
    /// A control mechanism constraint that root overlays cannot clear.
    fn unavailable(mut self, unavailable: bool) -> Self {
        self.interaction_attributes_mut().values.unavailable |= unavailable;
        self
    }
    fn activation_keys(mut self, keys: crate::input::event::ActivationKeys) -> Self {
        self.interaction_attributes_mut().values.activation_keys = Some(keys);
        self
    }
    fn semantics(mut self, semantics: crate::input::event::Semantics) -> Self {
        self.interaction_attributes_mut()
            .values
            .semantics
            .overlay(&semantics);
        self
    }
    fn accessible_name(self, name: impl Into<String>) -> Self {
        self.semantics(crate::input::event::Semantics {
            name: Some(name.into()),
            ..Default::default()
        })
    }
    fn expanded(self, expanded: bool) -> Self {
        self.semantics(crate::input::event::Semantics {
            expanded: Some(expanded),
            ..Default::default()
        })
    }
    /// Replace the ordered label relations; an empty list clears them.
    fn labelled_by(self, labels: impl IntoIterator<Item = ElementRef>) -> Self {
        self.semantics(crate::input::event::Semantics {
            labelled_by: Some(labels.into_iter().collect()),
            ..Default::default()
        })
    }
    /// Replace the ordered description relations; an empty list clears them.
    fn described_by(self, descriptions: impl IntoIterator<Item = ElementRef>) -> Self {
        self.semantics(crate::input::event::Semantics {
            described_by: Some(descriptions.into_iter().collect()),
            ..Default::default()
        })
    }
    /// Declare a requirement without running validation or changing input filters.
    fn required(self, required: bool) -> Self {
        self.semantics(crate::input::event::Semantics {
            required: Some(required),
            ..Default::default()
        })
    }
    /// Report the owner's validation result without changing the editing model.
    fn invalid(self, invalid: bool) -> Self {
        self.semantics(crate::input::event::Semantics {
            invalid: Some(invalid),
            ..Default::default()
        })
    }
    fn controls(self, controls: &ElementRef) -> Self {
        self.semantics(crate::input::event::Semantics {
            controls: Some(controls.clone()),
            ..Default::default()
        })
    }
    fn active_descendant(self, target: &ElementRef) -> Self {
        self.semantics(crate::input::event::Semantics {
            active_descendant: Some(target.clone()),
            ..Default::default()
        })
    }
    /// Declare the role of the popup this control can open.
    fn has_popup(self, role: crate::view::Role) -> Self {
        self.semantics(crate::input::event::Semantics {
            has_popup: Some(role),
            ..Default::default()
        })
    }

    fn scroll_config(self, config: crate::input::scroll::ScrollConfig) -> Self
    where
        Self: Styled,
    {
        self.style_input(config)
    }
    fn scroll_config_signal(self, signal: crate::Signal<crate::input::scroll::ScrollConfig>) -> Self
    where
        Self: Styled,
    {
        self.style_signal(signal)
    }
    fn drag_data(mut self, data: impl Into<Rc<DragData>>) -> Self {
        self.interaction_attributes_mut().values.drag = Some(data.into());
        self.sense(Sense::DRAG)
    }
    fn drag_out(mut self) -> Self {
        self.interaction_attributes_mut().values.drag_out = Some(true);
        self
    }
    fn accept_drop(mut self, types: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.interaction_attributes_mut().values.drop_types =
            Some(Rc::new(types.into_iter().map(Into::into).collect()));
        self.sense(Sense::DROP)
    }
    fn shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.interaction_attributes_mut()
            .values
            .shortcuts
            .push(ShortcutBinding::node(chord, id));
        self
    }
    fn window_shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.interaction_attributes_mut()
            .values
            .shortcuts
            .push(ShortcutBinding::window(chord, id));
        self
    }
    fn application_shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.interaction_attributes_mut()
            .values
            .shortcuts
            .push(ShortcutBinding::application(chord, id));
        self
    }
    fn on_click(self, action: impl Fn() + 'static) -> Self {
        self.on(EventKind::Click, move |_| action())
    }
    /// Share one action between pointer clicks and semantic menu activation.
    fn on_activate(self, action: impl Fn() + 'static) -> Self {
        self.on(EventKind::Click | EventKind::Activate, move |_| action())
    }
    fn on(
        mut self,
        kinds: impl Into<EventKinds>,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) -> Self {
        let kinds = kinds.into();
        self.interaction_attributes_mut().values.sense |= kinds.sense();
        self.interaction_attributes_mut()
            .handlers
            .push((kinds, Rc::new(action)));
        self
    }
}

/// Opt-in named input insertion with the same child vocabulary as default inputs.
pub trait Slotted: Sized {
    fn push_slot(&mut self, name: crate::tree::slot::SlotName, child: crate::view::Child);

    fn slot(
        mut self,
        name: impl Into<crate::tree::slot::SlotName>,
        child: impl Into<crate::view::Child>,
    ) -> Self {
        self.push_slot(name.into(), child.into());
        self
    }
}

/// Opt-in child insertion; implementations own storage and routing policy.
pub trait ParentElement: Sized {
    fn push_child(&mut self, child: crate::view::Child);

    fn child(mut self, child: impl Into<crate::view::Child>) -> Self {
        self.push_child(child.into());
        self
    }

    fn children(
        mut self,
        children: impl IntoIterator<Item = impl Into<crate::view::Child>>,
    ) -> Self {
        for child in children {
            self.push_child(child.into());
        }
        self
    }

    fn child_if<ChildValue: Into<crate::view::Child>>(
        self,
        condition: bool,
        child: impl FnOnce() -> ChildValue,
    ) -> Self {
        if condition { self.child(child()) } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{AxisSize, Grow, SizeClass};

    #[test]
    fn a_size_class_hands_its_grow_axes_to_the_style() {
        let attrs = StyleAttributes::default().size(SizeClass {
            width: AxisSize::fill(0.0, 0.0),
            height: AxisSize::fixed(40.0),
            grow_x: Grow::Split(1.0),
            grow_y: Grow::No,
        });
        assert_eq!(attrs.values.style.grow_x, Some(Grow::Split(1.0)));
        assert_eq!(attrs.values.style.grow_y, None);
    }
}
