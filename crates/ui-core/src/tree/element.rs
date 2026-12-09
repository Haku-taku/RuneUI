//! The retained element payload and the primitive templates.
//!
//! A declaration states the three groups its passes read and an optional content; the
//! computed state stays with the retained element and survives a rebuild. The engine
//! never matches a content type.

use std::rc::Rc;

use crate::content::{Content, ContentValue, Paragraph, RuntimeContent};
use crate::cx::Cx;
use crate::foundation::cursor::CursorShape;
use crate::foundation::geom::{Color, Corners, Point};
use crate::foundation::id::Id;
use crate::input::dnd::DragData;
#[cfg(test)]
use crate::input::handlers::{EventCtx, EventKind};
use crate::input::sense::Sense;
use crate::input::shortcut::ShortcutBinding;
use crate::layout::transition::{LayoutTransitions, LayoutValues};
use crate::layout::{
    AxisSwitch, BoxModel, Clip, Flow, Grow, JustifyContent, OverlayAlign, Placement, SizeClass,
    TrackList,
};
use crate::render::draw::Shape;
use crate::render::paint::{PaintDecl, PaintStyle, PaintTransitions};
use crate::style::TextStyleValues;
use crate::style::{StyleDependencies, StyleNeeds};
use crate::text::{
    AtomBox, Decoration, Family, FontStyle, GlyphOutline, LineHeight, LineNumbers, Room,
    StatedTextStyle, TextAlign, TextBlock, TextMetrics, TextProperty, TextRun, TextStyle,
    TextTransitions, Visibility, Weight,
};
use crate::tree::GridItem;
use crate::tree::attributes::{
    Identity, InteractionAttributes, Interactive, Keyed, NodeAttributes, NodeElement,
    ParentElement, RootAttributes, StyleAttributes, Styled,
};
use crate::tree::output::{OutputItem, Receiver};
use crate::tree::state::ComputedState;
use crate::tree::template::{ElementId, ElementTree};
use crate::view::Children;
#[cfg(test)]
use crate::view::PreparedChild;
#[cfg(test)]
use crate::view::build::BuildSession;

/// One element: what its template declares, plus the state the passes compute.
///
/// The frame tree holds a declaration with default state; the arena keeps the state. A
/// container has no content.
pub struct ElementData {
    pub(crate) virtual_layout: Option<crate::view::lazy::VirtualLayout>,
    pub(crate) content_parts: Vec<crate::content::PartStyle>,
    pub(crate) decoration_propagation: Option<crate::style::DecorationPropagation>,
    pub(crate) transition_classes: Option<crate::view::TransitionClasses>,
    /// What this element lays out with, after the sheet folded over [`Self::inline_layout`].
    pub(crate) layout: Layout,
    /// The builder's own layout. The style pass rebuilds from this, so a rule that stops
    /// matching stops applying instead of leaving its values behind.
    pub(crate) inline_layout: Layout,
    /// What this element paints with, after the sheet folded over [`Self::inline_paint`].
    pub(crate) paint: Paint,
    pub(crate) inline_paint: Paint,
    /// What this element takes the pointer with, after the sheet, and the builder's own.
    /// The style pass restores the latter, so a rule that stops applying stops applying.
    pub(crate) interaction: Interaction,
    pub(crate) inline_interaction: Interaction,
    pub(crate) content: Option<Box<dyn RuntimeContent>>,
    pub(crate) state: ComputedState,
    /// The text metrics the cascade and the inline declaration state.
    pub(crate) text: TextStyleValues,
    /// Local lengths that still depend on the displayed font size.
    pub(crate) relative: Option<Box<crate::style::RelativeLengths>>,
    /// The builder's own text metrics, restored after each sheet lowering.
    pub(crate) inline_text: TextStyleValues,
    pub(crate) dependencies: StyleDependencies,
}

impl ElementData {
    pub(crate) fn authored_style(&self) -> crate::style::AuthoredStyle {
        crate::style::AuthoredStyle {
            text: self.inline_text.clone(),
            color: self.inline_paint.color,
            position: (self.inline_layout.placement.position != crate::layout::Position::Static)
                .then_some(self.inline_layout.placement.position),
        }
    }

    #[cfg(test)]
    pub(crate) fn container(flow: Flow) -> Self {
        let layout = Layout::container(flow);
        let paint = Paint::default();
        Self {
            virtual_layout: None,
            decoration_propagation: None,
            content_parts: Vec::new(),
            inline_layout: layout.clone(),
            transition_classes: None,
            layout,
            inline_paint: paint.clone(),
            paint,
            interaction: Interaction::default(),
            inline_interaction: Interaction::default(),
            content: None,
            state: ComputedState::default(),
            text: TextStyleValues::default(),
            relative: None,
            inline_text: TextStyleValues::default(),
            dependencies: StyleDependencies::NONE,
        }
    }

    #[cfg(test)]
    pub(crate) fn leaf(content: Box<dyn RuntimeContent>) -> Self {
        Self {
            content: Some(content),
            ..Self::container(Flow::Box)
        }
    }

    /// This node's own displacement; layout folds it into the subtree.
    pub(crate) fn declared_offset(&self) -> Point {
        self.layout.offset
    }

    /// Rebuild the resolved groups from the builder's own, dropping the last pass's sheet.
    pub(crate) fn reset_to_inline(&mut self) {
        self.layout = self.inline_layout.clone();
        self.paint = self.inline_paint.clone();
        self.interaction = self.inline_interaction.clone();
    }

    pub(crate) fn overlay_inline_text(&mut self) {
        macro_rules! overlay {
            ($field:ident) => {
                if self.inline_text.$field.is_some() {
                    self.text.$field = self.inline_text.$field.clone();
                }
            };
        }
        overlay!(size);
        overlay!(weight);
        overlay!(italic);
        overlay!(family);
        overlay!(variations);
        overlay!(features);
        overlay!(kerning);
        overlay!(font_variant_ligatures);
        overlay!(font_variant_caps);
        overlay!(font_variant_numeric);
        overlay!(font_variant_east_asian);
        overlay!(font_variant_position);
        overlay!(letter_spacing);
        overlay!(word_spacing);
        overlay!(line_height);
        overlay!(align);
        overlay!(indent);
        overlay!(line_limit);
        overlay!(white_space);
        overlay!(overflow_wrap);
        overlay!(decoration);
        for (property, stated) in [
            (TextProperty::Size, self.inline_text.size.is_some()),
            (TextProperty::Weight, self.inline_text.weight.is_some()),
            (
                TextProperty::LetterSpacing,
                self.inline_text.letter_spacing.is_some(),
            ),
            (
                TextProperty::WordSpacing,
                self.inline_text.word_spacing.is_some(),
            ),
            (
                TextProperty::LineHeight,
                self.inline_text.line_height.is_some(),
            ),
            (TextProperty::Indent, self.inline_text.indent.is_some()),
        ] {
            if stated {
                self.dependencies.set_parent(property, false);
                if let Some(relative) = self.relative.as_mut() {
                    relative.clear_text(property);
                }
            }
        }
    }

    /// The style properties this element's groups can read.
    pub(crate) fn style_needs(&self) -> StyleNeeds {
        let mut needs = StyleNeeds::ALL;
        if self.content.is_none() {
            needs = needs.without(StyleNeeds::TEXT);
        }
        // A content node (text leaf, editor, custom content) may still take a
        // background, radius, border or shadow from a class. The box shape stays
        // absent until a lowered value states one, so reading these properties here
        // costs nothing when the cascade leaves them unset.
        needs
    }

    /// Settle the content's ink and metrics from the folded sources over the declaration.
    ///
    /// A source that states nothing restores the builder's values, so a declaration that
    /// stopped applying leaves no ink or metrics behind. Returns whether the measured
    /// block moved.
    ///
    /// The metrics written here are the ones the node currently displays, not its
    /// declaration: a leg in flight must not make the first frame of a style pass jump
    /// to the target it is still travelling towards.
    pub(crate) fn settle_content(
        &mut self,
        sink: &crate::style::StyleSink,
        inline: Option<&crate::view::Decl>,
    ) -> crate::ContentChanges {
        let ink = inline.and_then(|decl| decl.style.style.ink).or(sink.ink);
        self.content_parts.clone_from(&sink.parts);
        let text = self.text.clone().with_metrics(self.state.text.current);
        let Some(content) = self.content.as_mut() else {
            return crate::ContentChanges::empty();
        };
        content.apply_style(&crate::content::ContentStyles {
            own: crate::content::ContentStyle {
                text,
                ink,
                ..Default::default()
            },
            parts: &self.content_parts,
        })
    }

    /// Apply the metrics the text legs currently display, re-measuring when they moved.
    ///
    /// A metric an element does not state keeps the builder's value, so `None` in the
    /// displayed set is "not overridden", never "zero".
    pub(crate) fn apply_text_metrics(&mut self, root_font: f32) -> crate::ContentChanges {
        let text = self.text.clone().with_metrics(self.state.text.current);
        let Some(content) = self.content.as_mut() else {
            return crate::ContentChanges::empty();
        };
        let parts: Vec<_> = self
            .content_parts
            .iter()
            .map(|part| {
                let mut part = part.clone();
                let mut metrics = TextMetrics::of(&part.style.text);
                for property in TextProperty::ALL {
                    if part.style.dependencies.inherits(property) {
                        metrics.inherit(property, &self.state.text.current);
                    }
                }
                let initial_font = TextStyle::default().size;
                let font = self.state.text.current.size.unwrap_or(initial_font);
                if let Some(math) = part
                    .style
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.text(TextProperty::Size))
                {
                    metrics.size = Some(math.resolve_nonnegative(font, root_font));
                }
                let part_font = metrics.size.unwrap_or(font);
                for property in [TextProperty::LetterSpacing, TextProperty::WordSpacing] {
                    if let Some(math) = part
                        .style
                        .relative
                        .as_deref()
                        .and_then(|relative| relative.text(property))
                    {
                        let value = math.resolve_value(part_font, root_font);
                        match property {
                            TextProperty::LetterSpacing => metrics.letter_spacing = Some(value),
                            TextProperty::WordSpacing => metrics.word_spacing = Some(value),
                            _ => {}
                        }
                    }
                }
                part.style.text = part.style.text.with_metrics(metrics);
                if part
                    .style
                    .dependencies
                    .inherits(crate::render::paint::PaintProperty::Color)
                {
                    part.style.ink = Some(self.state.paint.current.color);
                }
                part
            })
            .collect();
        content.apply_style(&crate::content::ContentStyles {
            own: crate::content::ContentStyle {
                text,
                ink: self.paint.color,
                ..Default::default()
            },
            parts: &parts,
        })
    }

    /// The paint values the node settles at.
    ///
    /// The box shape is the single source of the fill and the curve, and the declared
    /// values override them.
    pub(crate) fn declared_paint(&self) -> PaintStyle {
        let mut fill = Color::TRANSPARENT;
        let mut corners = Corners::ZERO;
        let mut shadows = crate::render::paint::ShadowList::NONE;
        let mut border_width = None;
        let mut border_color = None;
        for shape in &self.paint.shapes {
            if let Shape::Box {
                fill: painted,
                corners: painted_corners,
                shadow,
                border,
                ..
            } = shape
            {
                fill = *painted;
                corners = *painted_corners;
                shadows = shadow.clone().unwrap_or_default();
                border_width = border.map(|(_, width)| width);
                border_color = border.map(|(colour, _)| colour);
                break;
            }
        }
        let (outline_width, outline_color, outline_offset) = self
            .paint
            .outline
            .map_or((None, None, None), |(colour, width)| {
                (Some(width), Some(colour), Some(self.paint.outline_offset))
            });
        PaintStyle {
            opacity: self.paint.values.opacity.unwrap_or(1.0),
            // Layout folds the declared displacement; a transition travels only the rest.
            translate: self.layout.offset,
            scale: self.paint.values.scale.unwrap_or(1.0),
            transform: self.paint.transform.clone(),
            transform_origin: self.paint.transform_origin.clone(),
            fill,
            color: self.paint.color.unwrap_or(Color::BLACK),
            radius: corners,
            shadows,
            border_width,
            border_color,
            outline_width,
            outline_color,
            outline_offset,
        }
    }

    /// The clocks the declared paint values travel on; an absent one applies at once.
    pub(crate) fn declared_transitions(&self) -> PaintTransitions {
        self.paint.transitions
    }

    /// The text metrics the cascade and the inline declaration state.
    pub(crate) fn declared_text(&self) -> TextMetrics {
        TextMetrics::of(&self.text)
    }

    /// The clocks the declared text metrics travel on; an absent one applies at once.
    pub(crate) fn declared_text_transitions(&self) -> TextTransitions {
        self.paint.text_transitions
    }

    /// The clocks the declared layout values travel on; an absent one applies at once.
    pub(crate) fn declared_layout_transitions(&self) -> LayoutTransitions {
        self.layout.transitions
    }

    /// The animatable subset of the resolved layout declaration.
    pub(crate) fn animated_layout(&self) -> LayoutValues {
        LayoutValues::from_parts(crate::layout::transition::LayoutParts {
            size: &self.layout.size_class,
            box_model: &self.layout.box_model,
            placement: &self.layout.placement,
            flex_basis: self.layout.flex_basis.as_ref(),
            flex_grow: self.layout.style_grow_x,
            flex_shrink: self.layout.flex_shrink,
            row_gap: self.layout.row_gap,
            column_gap: self.layout.column_gap,
        })
    }
}

/// Declared layout: flow, box edges, size demand, placement and the container's rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub(crate) flow: Flow,
    pub(crate) box_model: BoxModel,
    pub(crate) size_class: SizeClass,
    pub(crate) style_grow_x: Grow,
    pub(crate) style_grow_y: Grow,
    /// The flex base size a sheet stated, before the item's own size; `None` is
    /// CSS `flex-basis: auto`.
    pub(crate) flex_basis: Option<crate::layout::Len>,
    /// The item's shrink weight; `None` keeps the engine's default of 1.
    pub(crate) flex_shrink: Option<f32>,
    /// A preferred width/height ratio; `None` is `auto`.
    pub(crate) aspect_ratio: Option<f32>,
    pub(crate) interpolate_size: crate::layout::transition::InterpolateSize,
    /// Displacement applied at paint and hit time; layout ignores it.
    pub(crate) offset: Point,
    pub(crate) grid: GridItem,
    pub(crate) placement: Placement,
    pub(crate) row_gap: f32,
    pub(crate) column_gap: f32,
    /// How spare main-axis space is distributed between flow or grid items.
    pub(crate) justify_content: JustifyContent,
    /// For a `Row`: stack along the column axis when the children no longer fit side by side.
    pub(crate) switch_axis: Option<AxisSwitch>,
    /// Share of the spare cross-axis space a child takes: 0 hugs, 1 stretches.
    pub(crate) cross_align: f32,
    /// Where a child sits in the cross-axis space it did not take: 0 start, 0.5 centre.
    pub(crate) cross_pos: f32,
    pub(crate) cross_baseline: bool,
    /// Where a `Stack`'s children sit in its content box, per axis.
    pub(crate) stack_align: (OverlayAlign, OverlayAlign),
    /// Track template when this element is a grid.
    pub(crate) tracks: Option<Box<TrackList>>,
    pub(crate) clip: Clip,
    /// The clocks stated layout values travel on; an absent one applies at once.
    pub(crate) transitions: LayoutTransitions,
    /// How far the content is scrolled; a view value the app passes in each frame.
    pub(crate) scroll: Point,
    pub(crate) scroll_elastic: bool,
}

impl Layout {
    pub(crate) fn same_sizing(&self, other: &Self) -> bool {
        let mut normalized = self.clone();
        normalized.offset = other.offset;
        normalized.scroll = other.scroll;
        normalized.scroll_elastic = other.scroll_elastic;
        normalized == *other
    }

    fn container(flow: Flow) -> Self {
        Self {
            flow,
            box_model: BoxModel::default(),
            size_class: SizeClass::hug(0.0, 0.0),
            style_grow_x: Grow::No,
            style_grow_y: Grow::No,
            flex_basis: None,
            flex_shrink: None,
            aspect_ratio: None,
            interpolate_size: crate::layout::transition::InterpolateSize::NumericOnly,
            offset: Point::ZERO,
            grid: GridItem::default(),
            placement: Placement::default(),
            row_gap: 0.0,
            column_gap: 0.0,
            justify_content: JustifyContent::Normal,
            switch_axis: None,
            cross_align: 1.0,
            cross_pos: 0.0,
            cross_baseline: false,
            stack_align: (OverlayAlign::Start, OverlayAlign::Start),
            tracks: None,
            clip: Clip::VISIBLE,
            transitions: LayoutTransitions::NONE,
            scroll: Point::ZERO,
            scroll_elastic: false,
        }
    }
}

/// Declared appearance: shapes, paint values, the clocks they travel on and the
/// compositing rules for the subtree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paint {
    pub(crate) transform: crate::render::transform::TransformList,
    pub(crate) transform_origin: crate::render::transform::TransformOrigin,
    pub(crate) color: Option<Color>,
    /// CSS `visibility: hidden`: skip this element's own paint but keep its layout,
    /// clipping and descendants; a descendant may override it back to visible.
    pub(crate) hidden: bool,
    pub(crate) border_style: crate::render::draw::StrokeStyle,
    pub(crate) outline: Option<(Color, f32)>,
    pub(crate) outline_style: crate::render::draw::StrokeStyle,
    pub(crate) outline_offset: f32,
    pub(crate) shapes: Vec<Shape>,
    pub(crate) values: PaintDecl,
    pub(crate) transitions: PaintTransitions,
    pub(crate) text_transitions: TextTransitions,
    /// Effect chain applied to the whole subtree, in order.
    pub(crate) effects: Vec<crate::render::effect::Effect>,
    /// Paint this subtree into its own target that survives frames.
    pub(crate) offscreen: bool,
    /// Blurs what is painted behind this node.
    pub(crate) backdrop_blur: Option<crate::tree::BackdropBlur>,
    /// A producer-owned compositor visual placed by this node's painted geometry.
    pub(crate) external_visual: Option<crate::render::draw::ExternalVisualId>,
}

impl Paint {
    /// The node's own box shape, created on first use and painted first.
    fn box_shape(&mut self) -> &mut Shape {
        box_shape(&mut self.shapes)
    }
}

/// Declared interaction: what the router subscribes to and what a drag carries.
#[derive(Clone, Debug, Default)]
pub struct Interaction {
    pub(crate) embedded: Option<crate::input::embedded::EmbeddedTarget>,
    pub(crate) indication: Option<crate::input::indication::IndicationValue>,
    pub(crate) scroll_behavior: crate::input::scroll::ScrollBehavior,
    pub(crate) overscroll_x: crate::input::scroll::OverscrollBehavior,
    pub(crate) overscroll_y: crate::input::scroll::OverscrollBehavior,
    pub(crate) cursor: Option<CursorShape>,
    pub(crate) sense: Sense,
    pub(crate) focusability: crate::input::Focusability,
    pub(crate) pointer_focus: crate::input::PointerFocus,
    pub(crate) drag: Option<Rc<DragData>>,
    pub(crate) drag_out: bool,
    pub(crate) drop_types: Option<Rc<Vec<String>>>,
    pub(crate) disabled: bool,
    pub(crate) unavailable: bool,
    pub(crate) activation_keys: Option<crate::input::event::ActivationKeys>,
    pub(crate) semantics: crate::input::event::Semantics,
    /// Key bindings this node declares; the router resolves them before ordinary keys.
    pub(crate) shortcuts: Vec<ShortcutBinding>,
}

impl PartialEq for Interaction {
    fn eq(&self, other: &Self) -> bool {
        self.embedded == other.embedded
            && self.indication == other.indication
            && self.scroll_behavior == other.scroll_behavior
            && self.overscroll_x == other.overscroll_x
            && self.overscroll_y == other.overscroll_y
            && self.cursor == other.cursor
            && self.sense == other.sense
            && self.focusability == other.focusability
            && self.pointer_focus == other.pointer_focus
            && crate::input::dnd::drag_data_eq(&self.drag, &other.drag)
            && self.drag_out == other.drag_out
            && self.drop_types == other.drop_types
            && self.unavailable == other.unavailable
            && self.activation_keys == other.activation_keys
            && self.semantics == other.semantics
            && self.disabled == other.disabled
            && self.shortcuts == other.shortcuts
    }
}

impl Interaction {
    /// Whether this node takes a drag offering `types`.
    ///
    /// A target that named no patterns takes anything, which is what a plain
    /// `Sense::DROP` container means.
    pub(crate) fn accepts_drop<'a>(&self, types: impl Iterator<Item = &'a str>) -> bool {
        if !self.sense.contains(Sense::DROP) {
            return false;
        }
        match &self.drop_types {
            None => true,
            Some(accepted) => crate::input::dnd::offered_matches(accepted, types),
        }
    }
}

#[cfg(test)]
impl ElementTree {
    /// Subscribe a click handler on `id` and make the node clickable.
    ///
    /// Several handlers on one node all run, in declaration order: a control's
    /// own behaviour first, then the action its caller passed in.
    pub(crate) fn on_click(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on(id, EventKind::Click, action);
    }

    /// The node that started the drag hears it begin.
    pub(crate) fn on_drag_started(
        &mut self,
        id: ElementId,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.on(id, EventKind::DragStarted, action);
    }

    /// The node that started the drag hears every move, wherever the pointer is.
    pub(crate) fn on_drag_moved(
        &mut self,
        id: ElementId,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.on(id, EventKind::DragMoved, action);
    }

    /// The drag ended; `EventCtx::drag` names the node it landed on.
    pub(crate) fn on_drag_dropped(
        &mut self,
        id: ElementId,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.on(id, EventKind::DragDropped, action);
    }

    /// `Escape` ended the drag; the source restores its starting state.
    pub(crate) fn on_drag_cancelled(
        &mut self,
        id: ElementId,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.on(id, EventKind::DragCancelled, action);
    }

    /// Subscribe to the bindings this node declared firing; `EventCtx::shortcut` names one.
    pub(crate) fn on_shortcut(
        &mut self,
        id: ElementId,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.on(id, EventKind::Shortcut, action);
    }
}

/// The node's own box shape, created on first use and painted first.
pub(crate) fn box_shape(shapes: &mut Vec<Shape>) -> &mut Shape {
    let at = shapes
        .iter()
        .position(|shape| matches!(shape, Shape::Box { .. }));
    let at = at.unwrap_or_else(|| {
        shapes.insert(
            0,
            Shape::Box {
                corners: Corners::ZERO,
                fill: Color::TRANSPARENT,
                gradient: None,
                border: None,
                shadow: None,
                image: None,
            },
        );
        0
    });
    &mut shapes[at]
}

/// A container declaration, without text or editor modes.
#[derive(Clone)]
pub struct Div {
    root: RootAttributes,
    identity: Identity,
    flow: Flow,
    children: Children,
}

/// A paragraph declaration with explicit inline content.
#[derive(Clone)]
pub struct Text {
    root: RootAttributes,
    identity: Identity,
    paragraph: TextContent,
    children: Children,
}

/// An independently usable input with editing, selection and native input integration.
///
/// Field borders, backgrounds and padding are supplied by the caller or a wrapper.
#[derive(Clone, PartialEq)]
pub struct TextInput {
    root: RootAttributes,
    identity: Identity,
    options: EditingAttributes,
}

#[derive(Clone)]
pub(crate) struct ElementDeclaration {
    virtual_layout: Option<crate::view::lazy::VirtualLayout>,
    root: RootAttributes,
    identity: Identity,
    template: crate::tree::template::TemplateId,
    payload: ElementPayload,
    children: Children,
    projections: Vec<crate::view::PreparedProjection>,
}

#[derive(Clone)]
enum ElementPayload {
    Container(Flow),
    Paragraph(TextContent),
    Editable(EditingAttributes),
    Custom(ContentValue),
}

struct ContentIdentity<Description>(std::marker::PhantomData<Description>);

#[derive(Clone, Default)]
struct EditingAttributes {
    initial: String,
    multiline: bool,
    read_only: bool,
    keymap: crate::input::edit::EditorKeymap,
    purpose: crate::input::ime::ContentPurpose,
    obscured: Option<bool>,
    model: Option<crate::reactive::signal::Signal<crate::input::edit::TextEditor>>,
    placeholder: String,
    on_input: Option<Rc<dyn Fn(String)>>,
    filter: Option<crate::input::edit::InputFilter>,
}

impl PartialEq for EditingAttributes {
    fn eq(&self, other: &Self) -> bool {
        fn same_callback<T: ?Sized>(left: &Option<Rc<T>>, right: &Option<Rc<T>>) -> bool {
            match (left, right) {
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
        }

        self.initial == other.initial
            && self.multiline == other.multiline
            && self.read_only == other.read_only
            && self.keymap == other.keymap
            && self.purpose == other.purpose
            && self.obscured == other.obscured
            && self.model == other.model
            && self.placeholder == other.placeholder
            && same_callback(&self.on_input, &other.on_input)
            && same_callback(&self.filter, &other.filter)
    }
}

#[derive(Clone)]
struct ElementAttributes {
    transition_classes: Option<crate::view::TransitionClasses>,
    layout: Layout,
    paint: Paint,
    interaction: Interaction,
    content: Option<ContentValue>,
    text: TextStyleValues,
}

impl ElementAttributes {
    fn new(flow: Flow) -> Self {
        Self {
            layout: Layout::container(flow),
            transition_classes: None,
            paint: Paint::default(),
            interaction: Interaction::default(),
            content: None,
            text: TextStyleValues::default(),
        }
    }

    fn into_data(self) -> ElementData {
        ElementData {
            virtual_layout: None,
            decoration_propagation: None,
            content_parts: Vec::new(),
            transition_classes: self.transition_classes,
            inline_layout: self.layout.clone(),
            layout: self.layout,
            inline_paint: self.paint.clone(),
            paint: self.paint,
            inline_interaction: self.interaction.clone(),
            interaction: self.interaction,
            content: self.content.map(|content| content.mount()),
            text: self.text.clone(),
            relative: None,
            inline_text: self.text,
            dependencies: StyleDependencies::NONE,
            state: ComputedState::default(),
        }
    }
}

pub fn div() -> Div {
    Div::new()
}

impl Div {
    pub(crate) fn into_declaration(self) -> ElementDeclaration {
        self.into()
    }

    pub fn new() -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            flow: Flow::Column,
            children: Children::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn into_data(self) -> ElementData {
        let mut element = ElementAttributes::new(self.flow).into_data();
        self.root.values().apply(&mut element);
        element.paint.shapes.extend(self.root.style.values.shapes);
        element.inline_layout = element.layout.clone();
        element.inline_paint = element.paint.clone();
        element.inline_interaction = element.interaction.clone();
        element.inline_text = element.text.clone();
        element
    }

    pub fn row(self) -> Self {
        self.flow(Flow::Row)
    }

    pub fn column(self) -> Self {
        self.flow(Flow::Column)
    }

    pub fn stack(self) -> Self {
        self.flow(Flow::Stack)
    }

    pub fn overlay(self) -> Self {
        self.flow(Flow::Overlay)
    }

    pub fn grid(self) -> Self {
        self.flow(Flow::Grid)
    }

    /// A leaf box with no flow of its own; it still paints its surface.
    pub fn leaf(self) -> Self {
        self.flow(Flow::Box)
    }

    fn flow(mut self, flow: Flow) -> Self {
        self.flow = flow;
        self
    }

    pub fn primary(self) -> Self {
        self.role(crate::view::Role::BUTTON).class("primary")
    }

    pub fn ghost(self) -> Self {
        self.role(crate::view::Role::BUTTON).class("ghost")
    }

    #[cfg(test)]
    pub(crate) fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        ElementDeclaration::from(self).declare(cx, tree)
    }
}

impl Text {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            paragraph: TextContent::new(content),
            children: Children::default(),
        }
    }

    pub fn text_stroke(mut self, width: f32, colour: impl Into<Color>) -> Self {
        self.paragraph.font.outline = Some(GlyphOutline {
            width,
            color: colour.into(),
        });
        self
    }

    /// Lay this text out on one line, overflowing instead of wrapping.
    pub fn nowrap(mut self) -> Self {
        self.paragraph.nowrap = true;
        self
    }

    pub fn text_align(mut self, align: TextAlign) -> Self {
        self.paragraph.block.align = align;
        self
    }

    pub fn line_clamp(mut self, lines: u32) -> Self {
        self.paragraph.block.max_lines = Some(lines);
        self
    }

    pub fn line_gap(mut self, gap: f32) -> Self {
        self.paragraph.block.line_gap = gap;
        self
    }

    pub fn hanging_indent(mut self, hanging: f32) -> Self {
        self.paragraph.block.hanging = hanging;
        self
    }

    pub fn line_numbers(mut self, numbers: LineNumbers) -> Self {
        self.paragraph.block.line_numbers = Some(numbers);
        self
    }

    pub fn atom(mut self, atom: AtomBox) -> Self {
        self.paragraph.block.atoms.push(atom);
        self
    }

    #[cfg(test)]
    pub(crate) fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        ElementDeclaration::from(self).declare(cx, tree)
    }
}

impl TextInput {
    pub fn new() -> Self {
        Self {
            root: RootAttributes::new().role(crate::view::Role::TEXTBOX),
            identity: Identity::default(),
            options: EditingAttributes::default(),
        }
    }

    pub fn on_input(mut self, handler: impl Fn(String) + 'static) -> Self {
        self.options.on_input = Some(Rc::new(handler));
        self
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.options.placeholder = text.into();
        self
    }

    /// Initialize node-local editing state; rebuilding does not reset its buffer.
    pub fn text_value(mut self, value: impl Into<String>) -> Self {
        self.options.initial = value.into();
        self
    }

    /// Allow newline insertion and wrap editable text within the content box.
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.options.multiline = multiline;
        self
    }

    /// Keep selection and copying available while rejecting user edits.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.options.read_only = read_only;
        self
    }

    pub fn editor_keymap(mut self, keymap: crate::input::edit::EditorKeymap) -> Self {
        self.options.keymap = keymap;
        self
    }

    pub fn input_purpose(mut self, purpose: crate::input::ime::ContentPurpose) -> Self {
        self.options.purpose = purpose;
        self
    }

    pub fn password(self, password: bool) -> Self {
        self.input_purpose(if password {
            crate::input::ime::ContentPurpose::Password
        } else {
            crate::input::ime::ContentPurpose::Normal
        })
    }

    pub fn obscured(mut self, obscured: bool) -> Self {
        self.options.obscured = Some(obscured);
        self
    }

    /// Use an application-owned model through the same editing path as local state.
    pub fn editor(
        mut self,
        model: crate::reactive::signal::Signal<crate::input::edit::TextEditor>,
    ) -> Self {
        self.options.model = Some(model);
        self
    }

    pub fn input_filter(
        mut self,
        filter: impl Fn(&crate::input::edit::EditProposal<'_>) -> crate::input::edit::EditDecision
        + 'static,
    ) -> Self {
        self.options.filter = Some(Rc::new(filter));
        self
    }
}

impl Default for Div {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for TextInput {
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for Div {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}

impl NodeElement for Div {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}

impl Interactive for Div {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}

impl Keyed for Div {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl ParentElement for Div {
    fn push_child(&mut self, child: crate::view::Child) {
        self.children.push(child);
    }
}

impl Styled for Text {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}

impl NodeElement for Text {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}

impl Interactive for Text {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}

impl Keyed for Text {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl ParentElement for Text {
    fn push_child(&mut self, child: crate::view::Child) {
        self.children.push(child);
    }
}

impl Styled for TextInput {
    fn style_attributes_mut(&mut self) -> &mut StyleAttributes {
        self.root.style_attributes_mut()
    }
}

impl NodeElement for TextInput {
    fn node_attributes_mut(&mut self) -> &mut NodeAttributes {
        self.root.node_attributes_mut()
    }
}

impl Interactive for TextInput {
    fn interaction_attributes_mut(&mut self) -> &mut InteractionAttributes {
        self.root.interaction_attributes_mut()
    }
}

impl Keyed for TextInput {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl From<Div> for ElementDeclaration {
    fn from(value: Div) -> Self {
        Self {
            virtual_layout: None,
            root: value.root,
            identity: value.identity,
            template: crate::tree::template::TemplateId::of::<Div>(),
            payload: ElementPayload::Container(value.flow),
            children: value.children,
            projections: Vec::new(),
        }
    }
}

impl From<Text> for ElementDeclaration {
    fn from(value: Text) -> Self {
        Self {
            virtual_layout: None,
            root: value.root,
            identity: value.identity,
            template: crate::tree::template::TemplateId::of::<Text>(),
            payload: ElementPayload::Paragraph(value.paragraph),
            children: value.children,
            projections: Vec::new(),
        }
    }
}

impl From<TextInput> for ElementDeclaration {
    fn from(value: TextInput) -> Self {
        Self {
            virtual_layout: None,
            root: value.root,
            identity: value.identity,
            template: crate::tree::template::TemplateId::of::<TextInput>(),
            payload: ElementPayload::Editable(value.options),
            children: Children::default(),
            projections: Vec::new(),
        }
    }
}

impl ElementDeclaration {
    pub(crate) fn virtual_layout(mut self, layout: crate::view::lazy::VirtualLayout) -> Self {
        self.virtual_layout = Some(layout);
        self
    }
    pub(crate) fn content<Description: Content + 'static>(content: Description) -> Self {
        Self {
            virtual_layout: None,
            root: RootAttributes::default(),
            identity: Identity::default(),
            template: crate::tree::template::TemplateId::of::<ContentIdentity<Description>>(),
            payload: ElementPayload::Custom(ContentValue::new(content)),
            children: Children::default(),
            projections: Vec::new(),
        }
    }

    fn materialize(payload: ElementPayload, spans: &[Rc<Span>]) -> ElementAttributes {
        match payload {
            ElementPayload::Container(flow) => ElementAttributes::new(flow),
            ElementPayload::Paragraph(mut text) => {
                text.spans.extend(spans.iter().map(|span| (**span).clone()));
                let mut element = ElementAttributes::new(Flow::Box);
                text.install(&mut element);
                element
            }
            ElementPayload::Editable(editing) => {
                let mut element = ElementAttributes::new(Flow::Box);
                element.paint.box_shape();
                element.interaction.sense |= Sense::FOCUSABLE;
                element.interaction.cursor = Some(CursorShape::Text);
                element.content = Some(ContentValue::new(crate::content::Editable {
                    initial: editing.initial,
                    multiline: editing.multiline,
                    read_only: editing.read_only,
                    keymap: editing.keymap,
                    purpose: editing.purpose,
                    obscured: editing.obscured,
                    model: editing.model,
                    placeholder: editing.placeholder,
                    on_input: editing.on_input,
                    filter: editing.filter,
                }));
                element
            }
            ElementPayload::Custom(content) => {
                let mut element = ElementAttributes::new(Flow::Box);
                element.content = Some(content);
                element
            }
        }
    }

    pub(crate) fn template_id(&self) -> crate::tree::template::TemplateId {
        self.template
    }

    pub(crate) fn build_key(&self) -> Option<Id> {
        self.identity.key
    }

    /// Take this element's children for the build stack; their regions exist later.
    pub(crate) fn take_child_list(&mut self) -> Children {
        std::mem::take(&mut self.children)
    }

    pub(crate) fn with_children(mut self, children: Children) -> Self {
        if !children.is_empty() {
            self.children.push(children);
        }
        self
    }

    #[cfg(test)]
    fn build_children(
        this: &mut Self,
        cx: &mut Cx<'_>,
        tree: &mut ElementTree,
    ) -> Vec<OutputItem<ElementId, crate::tree::output::FrameRegionId>> {
        let supplied = std::mem::take(&mut this.children);
        let (prepared, projections) = supplied.prepare(cx.scope());
        this.projections = projections;
        prepared
            .into_iter()
            .map(|child| match child {
                PreparedChild::View(view, namespace, position) => OutputItem::Region(
                    BuildSession::new(cx, tree).build_child(view, namespace, position),
                ),
                PreparedChild::Inline(span) => OutputItem::Inline(span),
            })
            .collect()
    }

    /// Declare the element and build its own children; the traversal uses
    /// [`ElementDeclaration::declare_with`] so deep trees never recurse.
    #[cfg(test)]
    pub(crate) fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let mut this = Box::new(self);
        let children = ElementDeclaration::build_children(&mut this, cx, tree);
        let projections = this.projections.clone();
        ElementDeclaration::declare_with(*this, children, projections, cx, tree)
    }

    /// Declare the element over child regions the build stack already finished.
    pub(crate) fn declare_with(
        mut self,
        children: Vec<OutputItem<ElementId, crate::tree::output::FrameRegionId>>,
        projections: Vec<crate::view::PreparedProjection>,
        cx: &mut Cx<'_>,
        tree: &mut ElementTree,
    ) -> ElementId {
        self.projections = projections;
        let spans = tree.regions.spans_in(&children);
        let paragraph = match &self.payload {
            ElementPayload::Paragraph(text) => Some(text.clone()),
            _ => None,
        };
        match &self.payload {
            ElementPayload::Container(_) | ElementPayload::Custom(_) => {
                tree.invalid_output |= !spans.is_empty();
            }
            ElementPayload::Editable(_) => tree.invalid_output |= !children.is_empty(),
            ElementPayload::Paragraph(_) => {}
        }
        let attributes = ElementDeclaration::materialize(self.payload, &spans);
        let mut element = attributes.into_data();
        let preserved = (
            self.virtual_layout,
            self.template,
            self.identity.key,
            std::mem::take(&mut self.root),
        );
        element.virtual_layout = preserved.0;
        let root = tree.declare_root(element);
        tree.set_owner(root, cx.scope());
        tree.stamp_root(root, preserved.1, preserved.2);
        preserved.3.apply(tree, root);
        for item in &children {
            if let OutputItem::Region(region) = item {
                tree.children(root, tree.regions.elements(*region));
            }
        }
        tree.receivers.insert(
            root,
            Receiver {
                items: children,
                paragraph,
                projections: self.projections,
            },
        );
        root
    }
}

/// Font attributes a paragraph or a span may state; an unstated one inherits its
/// paragraph's value, so a bold span keeps the paragraph's size and family.
#[derive(Clone, Copy, Default)]
struct FontOverrides {
    size: Option<f32>,
    weight: Option<Weight>,
    italic: Option<bool>,
    family: Option<Family>,
    letter_spacing: Option<f32>,
    word_spacing: Option<f32>,
    line_height: Option<LineHeight>,
    outline: Option<GlyphOutline>,
}

impl FontOverrides {
    fn stated(&self) -> StatedTextStyle {
        StatedTextStyle {
            size: self.size.is_some(),
            weight: self.weight.is_some(),
            italic: self.italic.is_some(),
            family: self.family.is_some(),
            variations: false,
            features: false,
            letter_spacing: self.letter_spacing.is_some(),
            word_spacing: self.word_spacing.is_some(),
            line_height: self.line_height.is_some(),
            underline: false,
            line_through: false,
        }
    }

    fn apply(self, base: TextStyle) -> TextStyle {
        TextStyle {
            size: self.size.unwrap_or(base.size),
            weight: self.weight.unwrap_or(base.weight),
            italic: self.italic.unwrap_or(base.italic),
            family: self.family.unwrap_or(base.family),
            letter_spacing: self.letter_spacing.unwrap_or(base.letter_spacing),
            word_spacing: self.word_spacing.unwrap_or(base.word_spacing),
            line_height: self.line_height.unwrap_or(base.line_height),
            outline: self.outline.unwrap_or(base.outline),
            ..base
        }
    }
}

/// One styled piece of inline text.
///
/// A span is not a node: it becomes a run in the paragraph's `TextBlock`, so inline
/// variation needs no extra node kind.
#[derive(Clone)]
pub struct Span {
    text: String,
    font: FontOverrides,
    ink: Option<Color>,
    background: Option<Color>,
    underline: Decoration,
    strikethrough: Decoration,
    stated_underline: bool,
    stated_strikethrough: bool,
    visibility: Visibility,
    room: Option<Room>,
}

pub fn span(text: impl Into<String>) -> Span {
    Span::new(text)
}

impl Span {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            font: FontOverrides::default(),
            ink: None,
            background: None,
            underline: Decoration::None,
            strikethrough: Decoration::None,
            stated_underline: false,
            stated_strikethrough: false,
            visibility: Visibility::Drawn,
            room: None,
        }
    }

    pub fn font_size(mut self, size: f32) -> Self {
        self.font.size = Some(size);
        self
    }

    pub fn font_weight(mut self, weight: Weight) -> Self {
        self.font.weight = Some(weight);
        self
    }

    /// Sugar for `font-weight: bold`.
    pub fn bold(self) -> Self {
        self.font_weight(Weight::BOLD)
    }

    pub fn font_style(mut self, style: FontStyle) -> Self {
        self.font.italic = Some(style == FontStyle::Italic);
        self
    }

    /// Sugar for `font-style: italic`.
    pub fn italic(self) -> Self {
        self.font_style(FontStyle::Italic)
    }

    pub fn font_family(mut self, family: Family) -> Self {
        self.font.family = Some(family);
        self
    }

    /// Sugar for a `font-family` given by name.
    pub fn named(self, family: &'static str) -> Self {
        self.font_family(Family::Named(family))
    }

    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.font.letter_spacing = Some(spacing);
        self
    }

    /// Extra advance after every U+0020/U+00A0 word separator.
    pub fn word_spacing(mut self, spacing: f32) -> Self {
        self.font.word_spacing = Some(spacing);
        self
    }

    pub fn line_height(mut self, height: impl Into<LineHeight>) -> Self {
        self.font.line_height = Some(height.into());
        self
    }

    pub fn text_stroke(mut self, width: f32, colour: impl Into<Color>) -> Self {
        self.font.outline = Some(GlyphOutline {
            width,
            color: colour.into(),
        });
        self
    }

    /// Draw this span in its own colour instead of the paragraph's.
    pub fn color(mut self, colour: impl Into<Color>) -> Self {
        self.ink = Some(colour.into());
        self
    }

    /// Paint `background-color` behind this span, the way an inline code span is tinted.
    pub fn background_color(mut self, colour: impl Into<Color>) -> Self {
        self.background = Some(colour.into());
        self
    }

    /// `text-decoration-line: underline`, in `style`.
    pub fn underline(mut self, style: Decoration) -> Self {
        self.underline = style;
        self.stated_underline = true;
        self
    }

    /// Sugar for a single underline, the way a link is drawn.
    pub fn underlined(self) -> Self {
        self.underline(Decoration::Single)
    }

    /// `text-decoration-line: line-through`, in `style`.
    pub fn line_through(mut self, style: Decoration) -> Self {
        self.strikethrough = style;
        self.stated_strikethrough = true;
        self
    }

    /// Sugar for a single strike-through, the way deleted text is drawn.
    pub fn struck_through(self) -> Self {
        self.line_through(Decoration::Single)
    }

    /// Hide this span's glyphs without removing its bytes, closing the text up.
    pub fn hidden(mut self) -> Self {
        self.visibility = Visibility::Hidden;
        self
    }

    /// Give this span a fixed room, with its glyphs placed by `align` inside it.
    pub fn roomed(mut self, width: f32, align: TextAlign) -> Self {
        self.room = Some(Room::new(width, align));
        self
    }

    fn run(self, base: TextStyle) -> TextRun {
        TextRun {
            text: self.text,
            style: self.font.apply(base),
            ink: self.ink,
            background: self.background,
            underline: self.underline,
            strikethrough: self.strikethrough,
            visibility: self.visibility,
            room: self.room,
        }
    }
}

#[derive(Clone)]
pub(crate) struct TextContent {
    block: TextBlock,
    font: FontOverrides,
    spans: Vec<Span>,
    ink: Color,
    nowrap: bool,
}

impl TextContent {
    pub(crate) fn span_count(&self) -> usize {
        self.spans.len()
    }
    pub(crate) fn content(&self, spans: impl IntoIterator<Item = Rc<Span>>) -> ContentValue {
        let mut text = self.clone();
        text.spans
            .extend(spans.into_iter().map(|span| (*span).clone()));
        text.into_content()
    }
    fn new(content: impl Into<String>) -> Self {
        let content = content.into();
        Self {
            spans: if content.is_empty() {
                Vec::new()
            } else {
                vec![Span::new(content)]
            },
            ..Self::default()
        }
    }

    fn install(self, element: &mut ElementAttributes) {
        element.content = Some(self.into_content());
    }

    fn into_content(self) -> ContentValue {
        let base = self.font.apply(TextStyle::default());
        let mut block = self.block;
        block.base_style = Some(base.clone());
        let mut stated = Vec::with_capacity(self.spans.len());
        block.runs = self
            .spans
            .into_iter()
            .map(|span| {
                let mut flags = span.font.stated();
                flags.underline = span.stated_underline;
                flags.line_through = span.stated_strikethrough;
                stated.push(flags);
                span.run(base.clone())
            })
            .collect();
        let mut paragraph = Paragraph::with_stated(block, self.ink, stated);
        if self.nowrap {
            paragraph = paragraph.nowrap();
        }
        ContentValue::new(paragraph)
    }
}

impl Default for TextContent {
    fn default() -> Self {
        Self {
            block: TextBlock::default(),
            font: FontOverrides::default(),
            spans: Vec::new(),
            ink: Color::BLACK,
            nowrap: false,
        }
    }
}

pub fn text(content: impl Into<String>) -> Text {
    Text::new(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::geom::{Insets, Rect, Size};
    use crate::reactive::anim::AnimStore;
    use crate::tree::reconcile::Reconciler;

    #[test]
    fn shadow_layers_paint_back_to_front_around_one_background() {
        use crate::render::draw::{DrawList, PrimKind};
        use crate::render::paint::{PaintState, PaintStyle, ShadowList};
        let outer = crate::tree::ShadowSpec::black(4.0, 1.0, 0.0);
        let inset = crate::tree::ShadowSpec {
            inset: true,
            ..outer
        };
        let shadows = ShadowList::new([
            crate::tree::ShadowSpec { dx: 1.0, ..outer },
            crate::tree::ShadowSpec { dx: 2.0, ..inset },
            crate::tree::ShadowSpec { dx: 3.0, ..outer },
            crate::tree::ShadowSpec { dx: 4.0, ..inset },
            crate::tree::ShadowSpec {
                colour: Color::TRANSPARENT,
                dx: 1000.0,
                ..outer
            },
            crate::tree::ShadowSpec {
                colour: Color::TRANSPARENT,
                spread: 1000.0,
                ..inset
            },
        ]);
        let rect = Rect::new(20.0, 20.0, 100.0, 80.0);
        let shape = Shape::Box {
            corners: Corners::all(12.0),
            fill: Color::WHITE,
            gradient: None,
            border: None,
            shadow: Some(shadows.clone()),
            image: None,
        };
        let paint = PaintState::at(PaintStyle {
            fill: Color::WHITE,
            radius: Corners::all(12.0),
            shadows,
            ..PaintStyle::BASE
        });
        assert_eq!(shape.bounds(rect), rect.inflate(10.0));
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 200.0, 200.0));
        crate::render::draw::push_shapes_of(
            &mut list,
            crate::NodeId::from_raw(0, 0),
            &[shape],
            &paint,
            rect,
            |_, _| None,
        );
        assert_eq!(
            list.prims
                .shadows
                .iter()
                .map(|shadow| shadow.dx)
                .collect::<Vec<_>>(),
            vec![3.0, 1.0, 4.0, 2.0]
        );
        let kinds: Vec<_> = list
            .ops
            .iter()
            .filter_map(|operation| match operation {
                crate::render::draw::Op::Prim(primitive) => Some(primitive.kind),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                PrimKind::Shadow,
                PrimKind::Shadow,
                PrimKind::Rect,
                PrimKind::Shadow,
                PrimKind::Shadow
            ]
        );
    }

    fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
        let mut store = AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        f(&mut cx)
    }

    fn label(body: &str) -> Text {
        text(body).color(Color::BLACK)
    }

    fn sample() -> Div {
        div()
            .background_color(Color::WHITE)
            .padding(Insets::all(8.0))
            .gap(4.0)
            .child(label("a"))
            .child(div().row())
    }

    #[test]
    fn a_text_leaf_reads_box_paint_but_declares_no_box_of_its_own() {
        let mut tree = ElementTree::new();
        let leaf = with_cx(|cx| text("hi").declare(cx, &mut tree));
        let element = tree
            .element_mut(leaf)
            .expect("the declared text is in the tree");
        let needs = element.style_needs();
        assert!(needs.contains(StyleNeeds::INK));
        // A class may state a background on a text leaf, so the pass must read the
        // box paint. Reading it does not create the box: nothing here paints one.
        assert!(needs.contains(StyleNeeds::FILL));
        assert!(needs.contains(StyleNeeds::RADIUS));
        assert!(
            element.paint.shapes.is_empty(),
            "a text leaf with no stated surface still declares no box shape"
        );

        let container = ElementData::container(Flow::Row);
        let needs = container.style_needs();
        assert!(needs.contains(StyleNeeds::INK));
        assert!(needs.contains(StyleNeeds::FILL));
        assert!(needs.contains(StyleNeeds::RADIUS));
    }

    /// The paragraph an element draws, for the tests that inspect text.
    fn paragraph(element: &ElementData) -> &crate::content::ParagraphState {
        let content = element
            .content
            .as_deref()
            .expect("a text element declares a paragraph")
            .state();
        content
            .downcast_ref::<crate::content::ParagraphState>()
            .expect("a text element declares a paragraph")
    }

    #[test]
    fn a_div_declares_its_surface_and_children_in_order() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let stats = reconciler.render_with_stats(sample(), cx);
            assert_eq!(stats.mounted, 3);

            let root = reconciler.root().expect("root");
            let children = {
                let node = reconciler.node(root).expect("node");
                assert_eq!(node.element.layout.flow, Flow::Column);
                assert_eq!(
                    node.element.layout.box_model.padding,
                    crate::layout::LenInsets::all(8.0)
                );
                assert_eq!(node.children.len(), 2);
                let Shape::Box { fill, .. } = &node.element.paint.shapes[0] else {
                    panic!("a fill should build the box shape");
                };
                assert_eq!(*fill, Color::WHITE);
                node.children.clone()
            };

            let label_node = reconciler.node(children[0]).expect("label");
            assert_eq!(label_node.element.layout.flow, Flow::Box);
            assert_eq!(paragraph(&label_node.element).block().flatten().0, "a");
            assert_eq!(
                reconciler
                    .node(children[1])
                    .expect("row")
                    .element
                    .layout
                    .flow,
                Flow::Row
            );

            let again = reconciler.render_with_stats(sample(), cx);
            assert_eq!(again.mounted, 0);
            assert_eq!(
                again.updated, 0,
                "an identical rebuild must not mark nodes changed"
            );
        });
    }

    #[test]
    fn a_span_inherits_the_paragraph_font_and_overrides_what_it_names() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let page = text("count: ")
                .font_size(20.0)
                .child(span("7").bold().color(Color::WHITE))
                .child(span(" left").italic());
            reconciler.render_with_stats(page, cx);

            let root = reconciler.root().expect("root");
            let node = reconciler.node(root).expect("node");
            let paragraph = paragraph(&node.element);
            assert_eq!(paragraph.block().base_style.as_ref().unwrap().size, 20.0);
            let runs = &paragraph.block().runs;
            assert_eq!(runs.len(), 3, "the paragraph and both spans are runs");
            assert_eq!(
                runs[1].style.size, 20.0,
                "a bold span keeps the paragraph's size"
            );
            assert_eq!(runs[1].style.weight, Weight::BOLD);
            assert_eq!(runs[1].ink, Some(Color::WHITE), "the span's own ink");
            assert!(
                runs[2].style.italic,
                "a span inherits the paragraph, not its sibling"
            );
            assert_eq!(
                paragraph.ink(),
                Color::BLACK,
                "the paragraph keeps its own ink"
            );
        });
    }

    /// A content the engine knows nothing about: it draws a disc and answers hits by
    /// its own shape, reached only through the trait.
    struct Disc;

    impl Content for Disc {
        type State = ();

        fn create_state(&self) -> Self::State {}

        fn update_state(
            &self,
            _previous: &Self,
            _state: &mut Self::State,
        ) -> crate::ContentChanges {
            crate::ContentChanges::empty()
        }

        fn measure(
            &self,
            _state: &mut Self::State,
            _ctx: &mut crate::content::MeasureCtx<'_>,
        ) -> crate::content::Measured {
            crate::content::Measured::default()
        }

        fn paint(&self, _state: &Self::State, ctx: &mut crate::content::PaintCtx<'_>) {
            let rect = ctx.rect;
            ctx.list.push_ellipse(
                ctx.owner,
                crate::render::draw::EllipsePrim {
                    bounds: rect,
                    centre: rect.center(),
                    radii: (rect.size.w * 0.5, rect.size.h * 0.5),
                    thickness: 0.0,
                    fill: Color::WHITE,
                    colour: Color::TRANSPARENT,
                },
            );
        }

        fn hit_test(&self, _state: &Self::State, rect: Rect, point: Point) -> bool {
            let x = (point.x - rect.center().x) / (rect.size.w * 0.5);
            let y = (point.y - rect.center().y) / (rect.size.h * 0.5);
            x * x + y * y <= 1.0
        }
    }

    #[derive(PartialEq, crate::Styled)]
    struct DiscTemplate {
        #[ui(style)]
        appearance: StyleAttributes,
    }

    impl DiscTemplate {
        fn diameter(self, diameter: f32) -> Self {
            self.width(diameter).height(diameter)
        }
    }

    impl crate::view::ComponentDefinition for DiscTemplate {
        fn root_attributes(&self) -> RootAttributes {
            RootAttributes::new()
                .size(SizeClass::fixed(80.0, 60.0))
                .style(self.appearance.clone())
        }
    }

    impl crate::view::Component for DiscTemplate {
        fn view(&self, _: &mut Cx<'_>) -> impl Into<crate::view::View> {
            crate::view::View::content(Disc)
        }
    }

    #[test]
    fn a_custom_content_paints_and_hits_through_the_trait_alone() {
        use crate::input::hit::hit_test_template;
        use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
        use crate::layout::{Constraints, LayoutEngine};
        use crate::render::draw::{DrawList, paint_reconciler_into};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                DiscTemplate {
                    appearance: StyleAttributes::new(),
                }
                .style(StyleAttributes::new().width(100.0))
                .diameter(72.0)
                .height(60.0),
                cx,
            );
            let root = reconciler.root().expect("root");
            let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(400.0, 200.0)),
            );
            let rect = reconciler
                .node(root)
                .expect("node")
                .element
                .state
                .visual_rect();

            let viewport = Rect::new(0.0, 0.0, 400.0, 200.0);
            assert_eq!(rect.size, Size::new(72.0, 60.0));
            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert_eq!(
                list.prims.ellipses.len(),
                1,
                "the paint pass asked the content, not a kind table"
            );
            assert_eq!(
                list.owners.ellipses[0], root,
                "the content's primitive belongs to its element"
            );

            assert_eq!(
                hit_test_template(&reconciler, rect.center()),
                Some(root),
                "the disc's centre is inside"
            );
            assert_eq!(
                hit_test_template(&reconciler, rect.origin),
                None,
                "the box's corner is outside the content's own shape"
            );
        });
    }

    #[test]
    fn retained_transforms_share_paint_hits_clips_and_group_bounds() {
        use crate::input::hit::{cursor_hit_test_template, hit_test_template};
        use crate::layout::Len;
        use crate::render::draw::{DrawList, paint_reconciler_into};
        use crate::render::transform::{TransformList, TransformOperation, TransformOrigin};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render(
                div().opacity(0.5).child(
                    div()
                        .clip(Clip {
                            x: crate::layout::Overflow::Hidden,
                            y: crate::layout::Overflow::Visible,
                        })
                        .transform_origin(TransformOrigin {
                            x: Len::Px(0.0),
                            y: Len::Px(0.0),
                        })
                        .transform(TransformList::new([
                            TransformOperation::Translate {
                                x: Len::Px(50.0),
                                y: Len::Px(0.0),
                            },
                            TransformOperation::Scale { x: 2.0, y: 2.0 },
                        ]))
                        .child(
                            div()
                                .background_color(Color::WHITE)
                                .transform(TransformList::new([TransformOperation::Translate {
                                    x: Len::Px(30.0),
                                    y: Len::Px(0.0),
                                }])),
                        ),
                ),
                cx,
            );
            let root = reconciler.root().unwrap();
            let parent = reconciler.node(root).unwrap().children[0];
            let child = reconciler.node(parent).unwrap().children[0];
            let viewport = Rect::new(0.0, 0.0, 300.0, 200.0);
            for (id, rect) in [
                (root, viewport),
                (parent, Rect::new(10.0, 10.0, 100.0, 100.0)),
                (child, Rect::new(70.0, 20.0, 40.0, 20.0)),
            ] {
                let node = reconciler.node_mut(id).unwrap();
                node.element.state.layout.border_box = rect;
                node.element.state.clip.viewport = viewport;
                node.element.state.clip.mask = viewport;
            }
            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &reconciler, viewport);
            let painted = Rect::new(240.0, 30.0, 80.0, 40.0);
            assert_eq!(list.prims.rects.last().unwrap().rect, painted);
            assert_eq!(list.clips.last().unwrap().rect.max_x(), 260.0);
            assert_eq!(list.layers[0].bounds.max_x(), 320.0);
            let fingerprints = crate::render::damage::fingerprints(&list, Some, |_| 0);
            assert_eq!(fingerprints[&child].0, painted);
            assert_eq!(
                crate::render::transform::template_bounds(&reconciler, child),
                Some(Rect::new(240.0, 30.0, 20.0, 40.0))
            );
            assert_eq!(
                crate::render::transform::template_point(
                    &reconciler,
                    child,
                    Point::new(250.0, 40.0)
                ),
                Some(Point::new(5.0, 5.0))
            );
            for hit in [hit_test_template, cursor_hit_test_template] {
                assert_eq!(hit(&reconciler, Point::new(250.0, 40.0)), Some(child));
                assert_eq!(hit(&reconciler, Point::new(270.0, 40.0)), Some(root));
            }
            reconciler
                .node_mut(parent)
                .unwrap()
                .element
                .state
                .paint
                .current
                .transform_origin = TransformOrigin {
                x: Len::Px(20.0),
                y: Len::Px(10.0),
            };
            paint_reconciler_into(&mut list, &reconciler, viewport);
            let painted = Rect::new(220.0, 20.0, 80.0, 40.0);
            assert_eq!(list.prims.rects.last().unwrap().rect, painted);
            assert_eq!(list.clips.last().unwrap().rect.max_x(), 240.0);
            assert_eq!(list.layers[0].bounds.max_x(), 300.0);
            let fingerprints = crate::render::damage::fingerprints(&list, Some, |_| 0);
            assert_eq!(fingerprints[&child].0, painted);
            assert_eq!(
                crate::render::transform::template_bounds(&reconciler, child),
                Some(Rect::new(220.0, 20.0, 20.0, 40.0))
            );
            assert_eq!(
                crate::render::transform::template_point(
                    &reconciler,
                    child,
                    Point::new(230.0, 30.0)
                ),
                Some(Point::new(5.0, 5.0))
            );
            for hit in [hit_test_template, cursor_hit_test_template] {
                assert_eq!(hit(&reconciler, Point::new(230.0, 30.0)), Some(child));
                assert_eq!(hit(&reconciler, Point::new(250.0, 30.0)), Some(root));
            }
            reconciler
                .node_mut(parent)
                .unwrap()
                .element
                .state
                .paint
                .current
                .transform = TransformList::new([TransformOperation::Scale { x: 0.0, y: 0.0 }]);
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert!(list.prims.rects.is_empty());
            assert_eq!(
                hit_test_template(&reconciler, Point::new(250.0, 40.0)),
                Some(root)
            );
            assert_eq!(
                cursor_hit_test_template(&reconciler, Point::new(250.0, 40.0)),
                Some(root)
            );
        });
    }

    struct CursorLabel;

    crate::view::test_declaration!(CursorLabel);
    impl CursorLabel {
        fn declare(self, _cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let mut element = ElementData::leaf(
                ContentValue::new(Paragraph::new(TextBlock::default(), Color::BLACK)).mount(),
            );
            element.interaction.cursor = Some(CursorShape::Text);
            element.layout.size_class = SizeClass::fixed(80.0, 24.0);
            tree.declare_root(element)
        }
    }

    /// A label is inert for clicks, but CSS `cursor` still applies over it.
    #[test]
    fn an_inert_label_still_decides_the_cursor_shape() {
        use crate::input::hit::{cursor_hit_test_template, hit_test_template};
        use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
        use crate::layout::{Constraints, LayoutEngine};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(CursorLabel, cx);
            let root = reconciler.root().expect("root");
            let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(400.0, 200.0)),
            );
            let centre = reconciler
                .node(root)
                .expect("node")
                .element
                .state
                .visual_rect()
                .center();

            assert_eq!(
                hit_test_template(&reconciler, centre),
                None,
                "the label must not swallow the click"
            );
            assert_eq!(
                cursor_hit_test_template(&reconciler, centre),
                Some(root),
                "the label's cursor still shapes the pointer"
            );
        });
    }

    /// A second content type, so a switch crosses a tag boundary rather than a diff.
    struct Badge;

    impl Content for Badge {
        type State = ();

        fn create_state(&self) -> Self::State {}

        fn update_state(
            &self,
            _previous: &Self,
            _state: &mut Self::State,
        ) -> crate::ContentChanges {
            crate::ContentChanges::empty()
        }

        fn measure(
            &self,
            _state: &mut Self::State,
            _ctx: &mut crate::content::MeasureCtx<'_>,
        ) -> crate::content::Measured {
            crate::content::Measured::default()
        }

        fn paint(&self, _state: &Self::State, _ctx: &mut crate::content::PaintCtx<'_>) {}
    }

    struct ContentSwitch {
        badge: bool,
    }

    crate::view::test_declaration!(ContentSwitch);
    impl ContentSwitch {
        fn declare(self, _cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let content = if self.badge {
                ContentValue::new(Badge).mount()
            } else {
                ContentValue::new(Disc).mount()
            };
            let mut element = ElementData::leaf(content);
            element.layout.size_class = SizeClass::fixed(80.0, 60.0);
            tree.declare_root(element)
        }
    }

    #[test]
    fn a_content_type_change_replaces_and_dirties() {
        use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
        use crate::layout::{Constraints, LayoutEngine};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(ContentSwitch { badge: false }, cx);
            let root = reconciler.root().expect("root");
            let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(400.0, 200.0)),
            );

            reconciler.render_with_stats(ContentSwitch { badge: true }, cx);
            let node = reconciler.node(root).expect("node");
            assert!(
                node.element
                    .content
                    .as_deref()
                    .is_some_and(|content| content.tag() == std::any::TypeId::of::<Badge>()),
                "a different tag replaces the content instead of diffing across types"
            );
            assert!(
                node.element.state.layout.dirty,
                "a replacement remeasures: the new content has no lines yet"
            );
        });
    }
}
