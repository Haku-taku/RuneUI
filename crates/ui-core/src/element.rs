//! The retained element payload and the primitive templates.
//!
//! A declaration states the three groups its passes read and an optional content; the
//! computed state stays with the retained element and survives a rebuild. The engine
//! never matches a content type.

use std::rc::Rc;

use crate::anim::AnimSpec;
use crate::content::{Content, Paragraph};
use crate::cursor::CursorShape;
use crate::cx::Cx;
use crate::dnd::DragData;
use crate::draw::Shape;
use crate::geom::{Color, Corners, Insets, Point};
use crate::handlers::{EventCtx, EventKind};
use crate::id::Id;
use crate::layout::{
    AxisSwitch, BoxModel, Clip, Flow, GridArea, OverlayAlign, Placement, SizeClass, TrackList,
};
use crate::paint::{PaintDecl, PaintProperty, PaintStyle, PaintTransitions};
use crate::sense::Sense;
use crate::shortcut::{KeyChord, ShortcutBinding, ShortcutId};
use crate::state::ComputedState;
use crate::template::{Children, ElementId, ElementTree, Template};
use crate::text::{
    AtomBox, Decoration, Family, FontStyle, GlyphOutline, LineNumbers, Room, TextAlign, TextBlock,
    TextRun, TextStyle, Visibility, Weight,
};
use crate::tree::{GridItem, ImageFit, ImageSpec, ShadowSpec};

/// One element: what its template declares, plus the state the passes compute.
///
/// The frame tree holds a declaration with default state; the arena keeps the state. A
/// container has no content.
pub struct Element {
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
    pub(crate) content: Option<Box<dyn Content>>,
    pub(crate) state: ComputedState,
}

impl Element {
    pub(crate) fn container(flow: Flow) -> Self {
        let layout = Layout::container(flow);
        let paint = Paint::default();
        Self {
            inline_layout: layout.clone(),
            layout,
            inline_paint: paint.clone(),
            paint,
            interaction: Interaction::default(),
            inline_interaction: Interaction::default(),
            content: None,
            state: ComputedState::default(),
        }
    }

    pub(crate) fn leaf(content: Box<dyn Content>) -> Self {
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

    /// Settle the content's ink and metrics from the folded sources over the declaration.
    ///
    /// A source that states nothing restores the builder's values, so a declaration that
    /// stopped applying leaves no ink or metrics behind. Returns whether the measured
    /// block moved.
    pub(crate) fn settle_content(
        &mut self,
        sheet_ink: Option<Color>,
        inline: Option<&crate::view::Decl>,
    ) -> bool {
        let Some(content) = self.content.as_mut() else {
            return false;
        };
        let Some(paragraph) = content.as_any_mut().downcast_mut::<Paragraph>() else {
            return false;
        };
        paragraph.set_ink(inline.and_then(|decl| decl.ink).or(sheet_ink));
        paragraph.set_decl(
            inline.and_then(|decl| decl.font_size),
            inline.and_then(|decl| decl.font_weight),
        )
    }

    /// The paint values the node settles at.
    ///
    /// The box shape is the single source of the fill and the curve, and the declared
    /// values override them.
    pub(crate) fn declared_paint(&self) -> PaintStyle {
        let mut fill = Color::TRANSPARENT;
        let mut corners = Corners::ZERO;
        for shape in &self.paint.shapes {
            if let Shape::Box {
                fill: painted,
                corners: painted_corners,
                ..
            } = shape
            {
                fill = *painted;
                corners = *painted_corners;
                break;
            }
        }
        PaintStyle {
            opacity: self.paint.values.opacity.unwrap_or(1.0),
            // Layout folds the declared displacement; a transition travels only the rest.
            translate: self.layout.offset,
            scale: self.paint.values.scale.unwrap_or(1.0),
            fill,
            radius: corners,
        }
    }

    /// The clocks the declared paint values travel on; an absent one applies at once.
    pub(crate) fn declared_transitions(&self) -> PaintTransitions {
        self.paint.transitions
    }
}

/// Declared layout: flow, box edges, size demand, placement and the container's rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub(crate) flow: Flow,
    pub(crate) box_model: BoxModel,
    pub(crate) size_class: SizeClass,
    /// Displacement applied at paint and hit time; layout ignores it.
    pub(crate) offset: Point,
    pub(crate) grid: GridItem,
    pub(crate) placement: Placement,
    pub(crate) gap: f32,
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
    /// How far the content is scrolled; a view value the app passes in each frame.
    pub(crate) scroll: Point,
    pub(crate) scroll_elastic: bool,
}

impl Layout {
    fn container(flow: Flow) -> Self {
        Self {
            flow,
            box_model: BoxModel::default(),
            size_class: SizeClass::hug(0.0, 0.0),
            offset: Point::ZERO,
            grid: GridItem::default(),
            placement: Placement::default(),
            gap: 0.0,
            switch_axis: None,
            cross_align: 1.0,
            cross_pos: 0.0,
            cross_baseline: false,
            stack_align: (OverlayAlign::Start, OverlayAlign::Start),
            tracks: None,
            clip: Clip::VISIBLE,
            scroll: Point::ZERO,
            scroll_elastic: false,
        }
    }
}

/// Declared appearance: shapes, paint values, the clocks they travel on and the
/// compositing rules for the subtree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paint {
    pub(crate) shapes: Vec<Shape>,
    pub(crate) values: PaintDecl,
    pub(crate) transitions: PaintTransitions,
    /// Effect chain applied to the whole subtree, in order.
    pub(crate) effects: Vec<crate::effect::Effect>,
    /// Paint this subtree into its own target that survives frames.
    pub(crate) offscreen: bool,
    /// Blurs what is painted behind this node.
    pub(crate) backdrop_blur: Option<crate::tree::BackdropBlur>,
}

impl Paint {
    /// The node's own box shape, created on first use and painted first.
    fn box_shape(&mut self) -> &mut Shape {
        box_shape(&mut self.shapes)
    }
}

/// Declared interaction: what the router subscribes to and what a drag carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Interaction {
    pub(crate) cursor: Option<CursorShape>,
    pub(crate) sense: Sense,
    pub(crate) drag: Option<Rc<DragData>>,
    pub(crate) drag_out: bool,
    pub(crate) drop_types: Option<Rc<Vec<String>>>,
    pub(crate) disabled: bool,
    /// Key bindings this node declares; the router resolves them before ordinary keys.
    pub(crate) shortcuts: Vec<ShortcutBinding>,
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
            Some(accepted) => crate::dnd::offered_matches(accepted, types),
        }
    }
}

impl ElementTree {
    /// Subscribe a click handler on `id` and make the node clickable.
    ///
    /// Several handlers on one node all run, in declaration order: a control's
    /// own behaviour first, then the action its caller passed in.
    pub fn on_click(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        if let Some(element) = self.element_mut(id) {
            element.interaction.sense |= Sense::CLICK;
        }
        self.handlers_mut(id).on_click(action);
    }

    /// Subscribe a drag transition on `id`; declaring one makes the node a drag source.
    ///
    /// Drag transitions go to the captured node alone: they do not bubble.
    pub fn on_drag(
        &mut self,
        id: ElementId,
        kind: EventKind,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        if let Some(element) = self.element_mut(id) {
            element.interaction.sense |= Sense::DRAG;
        }
        self.handlers_mut(id).on(kind, action);
    }

    /// The node that started the drag hears it begin.
    pub fn on_drag_started(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on_drag(id, EventKind::DragStarted, action);
    }

    /// The node that started the drag hears every move, wherever the pointer is.
    pub fn on_drag_moved(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on_drag(id, EventKind::DragMoved, action);
    }

    /// The drag ended; `EventCtx::drag` names the node it landed on.
    pub fn on_drag_dropped(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on_drag(id, EventKind::DragDropped, action);
    }

    /// `Escape` ended the drag; the source restores its starting state.
    pub fn on_drag_cancelled(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on_drag(id, EventKind::DragCancelled, action);
    }

    /// Declare a key binding on `id`; subscribe with [`ElementTree::on_shortcut`].
    pub fn shortcut(&mut self, id: ElementId, binding: ShortcutBinding) {
        if let Some(element) = self.element_mut(id) {
            element.interaction.shortcuts.push(binding);
        }
    }

    /// Subscribe to the bindings this node declared firing; `EventCtx::shortcut` names one.
    pub fn on_shortcut(&mut self, id: ElementId, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.handlers_mut(id).on(EventKind::Shortcut, action);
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

/// A block container. Children stack vertically unless told otherwise.
pub struct Div {
    key: Option<Id>,
    element: Element,
    children: Children,
}

pub fn div() -> Div {
    Div::new()
}

impl Div {
    pub fn new() -> Self {
        Self {
            key: None,
            element: Element::container(Flow::Column),
            children: Children::new(),
        }
    }

    /// The engine representation behind this declaration.
    pub fn into_element(self) -> Element {
        self.element
    }

    /// Use a key instead of the position for identity among siblings.
    pub fn key(mut self, key: Id) -> Self {
        self.key = Some(key);
        self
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
        self.element.layout.flow = flow;
        self
    }

    pub fn padding(mut self, padding: impl Into<Insets>) -> Self {
        self.element.layout.box_model.padding = padding.into();
        self
    }

    pub fn margin(mut self, margin: impl Into<Insets>) -> Self {
        self.element.layout.box_model.margin = margin.into();
        self
    }

    pub fn size(mut self, size: SizeClass) -> Self {
        self.element.layout.size_class = size;
        self
    }

    pub fn offset(mut self, x: f32, y: f32) -> Self {
        self.element.layout.offset = Point::new(x, y);
        self
    }

    pub fn grid_area(mut self, row: u32, col: u32, row_span: u32, col_span: u32) -> Self {
        self.element.layout.grid.area = Some(GridArea {
            row,
            col,
            row_span: row_span.max(1),
            col_span: col_span.max(1),
        });
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.element.layout.gap = gap;
        self
    }

    pub fn cross_align(mut self, align: f32) -> Self {
        self.element.layout.cross_align = align;
        self
    }

    pub fn cross_pos(mut self, pos: f32) -> Self {
        self.element.layout.cross_pos = pos;
        self
    }

    pub fn clip(mut self, clip: Clip) -> Self {
        self.element.layout.clip = clip;
        self
    }

    /// `background-color`: the fill of the node's own box.
    pub fn background_color(mut self, colour: impl Into<Color>) -> Self {
        if let Shape::Box { fill: current, .. } = self.element.paint.box_shape() {
            *current = colour.into();
        }
        self
    }

    /// `border-radius`: the curve of the node's own box, painted and hit alike.
    pub fn border_radius(mut self, corners: impl Into<Corners>) -> Self {
        if let Shape::Box {
            corners: painted, ..
        } = self.element.paint.box_shape()
        {
            *painted = corners.into();
        }
        self
    }

    pub fn border_color(mut self, colour: impl Into<Color>) -> Self {
        if let Shape::Box { border, .. } = self.element.paint.box_shape() {
            let width = border.map_or(1.0, |(_, width)| width);
            *border = Some((colour.into(), width));
        }
        self
    }

    /// `border-width`; a border with no colour stays transparent, as CSS with no border-style.
    pub fn border_width(mut self, width: f32) -> Self {
        if let Shape::Box { border, .. } = self.element.paint.box_shape() {
            let colour = border.map_or(Color::TRANSPARENT, |(colour, _)| colour);
            *border = Some((colour, width));
        }
        self
    }

    pub fn box_shadow(mut self, spec: ShadowSpec) -> Self {
        if let Shape::Box { shadow, .. } = self.element.paint.box_shape() {
            *shadow = Some(spec);
        }
        self
    }

    pub fn background_gradient(
        mut self,
        from: Color,
        to: Color,
        axis: crate::draw::GradientAxis,
    ) -> Self {
        if let Shape::Box { gradient, .. } = self.element.paint.box_shape() {
            *gradient = Some(crate::draw::Gradient::new(from, to, axis));
        }
        self
    }

    pub fn background_image(mut self, id: u64, fit: ImageFit) -> Self {
        if let Shape::Box { image, .. } = self.element.paint.box_shape() {
            *image = Some(ImageSpec {
                id,
                fit,
                sampling: crate::draw::Sampling::Smooth,
            });
        }
        self
    }

    /// Append paint-only shapes after the box shape.
    pub fn shapes(mut self, shapes: Vec<Shape>) -> Self {
        self.element.paint.shapes.extend(shapes);
        self
    }

    /// Group opacity for the subtree, clamped to 0..=1.
    pub fn opacity(mut self, opacity: f32) -> Self {
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.element.paint.values.opacity = Some(opacity);
        self
    }

    /// Paint this subtree at `scale` about its own top-left; layout keeps its size.
    pub fn scale(mut self, scale: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.element.paint.values.scale = Some(scale);
        self
    }

    /// Filter the backdrop through `blur`, using this node's own box as the frosted area.
    pub fn backdrop_blur(mut self, blur: crate::tree::BackdropBlur) -> Self {
        self.element.paint.backdrop_blur = Some(blur);
        self
    }

    /// Filter this node and its subtree through `chain`, which composites as one layer.
    pub fn effects(mut self, chain: Vec<crate::effect::Effect>) -> Self {
        self.element.paint.effects = chain;
        self
    }

    /// Paint this subtree into a target of its own even without an effect.
    pub fn offscreen(mut self) -> Self {
        self.element.paint.offscreen = true;
        self
    }

    /// Let `property` travel on `spec` whenever its declared value changes.
    pub fn transition(mut self, property: PaintProperty, spec: AnimSpec) -> Self {
        self.element.paint.transitions.set(property, spec);
        self
    }

    /// Travel to `target` opacity on `spec` instead of jumping; layout is unaffected.
    pub fn animate_opacity(self, target: f32, spec: AnimSpec) -> Self {
        self.opacity(target)
            .transition(PaintProperty::Opacity, spec)
    }

    /// Travel to a visual displacement on `spec`; layout folds the declared end point.
    pub fn animate_offset(mut self, target: Point, spec: AnimSpec) -> Self {
        self.element.layout.offset = target;
        self.element
            .paint
            .transitions
            .set(PaintProperty::Translate, spec);
        self
    }

    pub fn cursor(mut self, shape: CursorShape) -> Self {
        self.element.interaction.cursor = Some(shape);
        self
    }

    pub fn sense(mut self, sense: Sense) -> Self {
        self.element.interaction.sense = sense;
        self
    }

    /// Declare the payload a drag starting here carries; the node becomes a drag source.
    pub fn drag_data(mut self, data: impl Into<Rc<DragData>>) -> Self {
        self.element.interaction.drag = Some(data.into());
        self.element.interaction.sense |= Sense::DRAG;
        self
    }

    /// Hand the drag to the operating system at the threshold, so another window can take it.
    ///
    /// The template lane has no host to hand it to yet; the flag is declared and ignored.
    pub fn drag_out(mut self) -> Self {
        self.element.interaction.drag_out = true;
        self
    }

    /// Take drops whose offered type matches one of `types`, which makes this a target.
    pub fn accept_drop(mut self, types: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.element.interaction.drop_types =
            Some(Rc::new(types.into_iter().map(Into::into).collect()));
        self.element.interaction.sense |= Sense::DROP;
        self
    }

    /// Bind `chord` to `id` while this node holds focus or is hovered, or a descendant is.
    pub fn shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.element
            .interaction
            .shortcuts
            .push(ShortcutBinding::node(chord, id));
        self
    }

    /// Bind `chord` to `id` anywhere in the window.
    pub fn window_shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.element
            .interaction
            .shortcuts
            .push(ShortcutBinding::window(chord, id));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.element.interaction.disabled = disabled;
        self
    }

    pub fn child<T: Template>(mut self, child: T) -> Self {
        self.children.push(child);
        self
    }
}

impl Default for Div {
    fn default() -> Self {
        Self::new()
    }
}

impl Template for Div {
    fn key(&self) -> Option<Id> {
        self.key
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let root = tree.declare_root(self.element);
        let children = self.children.build(cx, tree);
        tree.children(root, children);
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
    outline: Option<GlyphOutline>,
}

impl FontOverrides {
    fn apply(self, base: TextStyle) -> TextStyle {
        TextStyle {
            size: self.size.unwrap_or(base.size),
            weight: self.weight.unwrap_or(base.weight),
            italic: self.italic.unwrap_or(base.italic),
            family: self.family.unwrap_or(base.family),
            letter_spacing: self.letter_spacing.unwrap_or(base.letter_spacing),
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
        self
    }

    /// Sugar for a single underline, the way a link is drawn.
    pub fn underlined(self) -> Self {
        self.underline(Decoration::Single)
    }

    /// `text-decoration-line: line-through`, in `style`.
    pub fn line_through(mut self, style: Decoration) -> Self {
        self.strikethrough = style;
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

/// A text leaf: one paragraph of styled spans.
///
/// `text("a").color(c).child(span("b").bold())` builds one paragraph; font values set on the
/// paragraph are the defaults a span inherits.
pub struct Text {
    key: Option<Id>,
    element: Element,
    block: TextBlock,
    font: FontOverrides,
    spans: Vec<Span>,
    ink: Color,
    nowrap: bool,
}

pub fn text(content: impl Into<String>) -> Text {
    Text::new(content)
}

impl Text {
    /// One paragraph whose first span is `content`.
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            key: None,
            element: Element::leaf(Box::new(Paragraph::new(TextBlock::default(), Color::BLACK))),
            block: TextBlock::default(),
            font: FontOverrides::default(),
            spans: vec![Span::new(content)],
            ink: Color::BLACK,
            nowrap: false,
        }
    }

    pub fn key(mut self, key: Id) -> Self {
        self.key = Some(key);
        self
    }

    pub fn color(mut self, colour: impl Into<Color>) -> Self {
        self.ink = colour.into();
        self
    }

    /// Lay this text out on one line, overflowing instead of wrapping.
    pub fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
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

    pub fn text_stroke(mut self, width: f32, colour: impl Into<Color>) -> Self {
        self.font.outline = Some(GlyphOutline {
            width,
            color: colour.into(),
        });
        self
    }

    pub fn text_align(mut self, align: TextAlign) -> Self {
        self.block.align = align;
        self
    }

    /// `line-clamp`: cap the paragraph at `lines` lines, ellipsizing the rest.
    pub fn line_clamp(mut self, lines: u32) -> Self {
        self.block.max_lines = Some(lines);
        self
    }

    pub fn line_gap(mut self, gap: f32) -> Self {
        self.block.line_gap = gap;
        self
    }

    /// `text-indent`: the first line's left offset.
    pub fn text_indent(mut self, indent: f32) -> Self {
        self.block.indent = indent;
        self
    }

    /// Every line after the first starts here; no CSS property names this alone.
    pub fn hanging_indent(mut self, hanging: f32) -> Self {
        self.block.hanging = hanging;
        self
    }

    pub fn line_numbers(mut self, numbers: LineNumbers) -> Self {
        self.block.line_numbers = Some(numbers);
        self
    }

    /// Embed an object in the flow at the byte its U+FFFC stands for.
    pub fn atom(mut self, atom: AtomBox) -> Self {
        self.block.atoms.push(atom);
        self
    }

    /// Append one more inline span.
    pub fn child(mut self, span: Span) -> Self {
        self.spans.push(span);
        self
    }

    pub fn offset(mut self, x: f32, y: f32) -> Self {
        self.element.layout.offset = Point::new(x, y);
        self
    }

    pub fn size(mut self, size: SizeClass) -> Self {
        self.element.layout.size_class = size;
        self
    }
}

impl Template for Text {
    fn key(&self) -> Option<Id> {
        self.key
    }

    fn declare(mut self, _cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        // Inherited values resolve once, against the paragraph, so a span that names no
        // size or family keeps the ones the paragraph set.
        let base = self.font.apply(TextStyle::default());
        let mut block = self.block;
        block.runs = self.spans.into_iter().map(|span| span.run(base)).collect();
        let mut paragraph = Paragraph::new(block, self.ink);
        if self.nowrap {
            paragraph = paragraph.nowrap();
        }
        self.element.content = Some(Box::new(paragraph));
        tree.declare_root(self.element)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::AnimStore;
    use crate::geom::{Rect, Size};
    use crate::reconcile::Reconciler;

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

    /// The paragraph an element draws, for the tests that inspect text.
    fn paragraph(element: &crate::element::Element) -> &Paragraph {
        let content: &dyn std::any::Any = element
            .content
            .as_deref()
            .expect("a text element declares a paragraph");
        content
            .downcast_ref::<Paragraph>()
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
                assert_eq!(node.element.layout.box_model.padding, Insets::all(8.0));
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
                reconciler.node(children[1]).expect("row").element.layout.flow,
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
            assert_eq!(paragraph.ink(), Color::BLACK, "the paragraph keeps its own ink");
        });
    }

    /// A content the engine knows nothing about: it draws a disc and answers hits by
    /// its own shape, reached only through the trait.
    struct Disc;

    impl Content for Disc {
        fn diff(&mut self, _new: Box<dyn Content>) -> bool {
            false
        }

        fn measure(&mut self, _ctx: &mut crate::content::MeasureCtx<'_>) -> crate::content::Measured {
            crate::content::Measured::default()
        }

        fn paint(&self, ctx: &mut crate::content::PaintCtx<'_>) {
            let rect = ctx.rect;
            ctx.list.push_ellipse(
                ctx.owner,
                crate::draw::EllipsePrim {
                    bounds: rect,
                    centre: rect.center(),
                    radii: (rect.size.w * 0.5, rect.size.h * 0.5),
                    thickness: 0.0,
                    fill: Color::WHITE,
                    colour: Color::TRANSPARENT,
                },
            );
        }

        fn hit_test(&self, rect: Rect, point: Point) -> bool {
            let x = (point.x - rect.center().x) / (rect.size.w * 0.5);
            let y = (point.y - rect.center().y) / (rect.size.h * 0.5);
            x * x + y * y <= 1.0
        }

        fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    struct DiscTemplate;

    impl Template for DiscTemplate {
        fn declare(self, _cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let mut element = Element::leaf(Box::new(Disc));
            element.layout.size_class = SizeClass::fixed(80.0, 60.0);
            tree.declare_root(element)
        }
    }

    #[test]
    fn a_custom_content_paints_and_hits_through_the_trait_alone() {
        use crate::draw::{DrawList, paint_reconciler_into};
        use crate::hit::hit_test_template;
        use crate::layout::{Constraints, LayoutEngine};
        use crate::layout_engine::{BuiltinLayout, MonospaceMeasure};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(DiscTemplate, cx);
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

    /// A second content type, so a switch crosses a tag boundary rather than a diff.
    struct Badge;

    impl Content for Badge {
        fn diff(&mut self, _new: Box<dyn Content>) -> bool {
            false
        }

        fn measure(
            &mut self,
            _ctx: &mut crate::content::MeasureCtx<'_>,
        ) -> crate::content::Measured {
            crate::content::Measured::default()
        }

        fn paint(&self, _ctx: &mut crate::content::PaintCtx<'_>) {}

        fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    struct ContentSwitch {
        badge: bool,
    }

    impl Template for ContentSwitch {
        fn declare(self, _cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let content: Box<dyn Content> = if self.badge {
                Box::new(Badge)
            } else {
                Box::new(Disc)
            };
            let mut element = Element::leaf(content);
            element.layout.size_class = SizeClass::fixed(80.0, 60.0);
            tree.declare_root(element)
        }
    }

    #[test]
    fn a_content_type_change_replaces_and_dirties() {
        use crate::layout::{Constraints, LayoutEngine};
        use crate::layout_engine::{BuiltinLayout, MonospaceMeasure};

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
