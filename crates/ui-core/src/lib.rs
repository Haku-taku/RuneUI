//! Core of the UI engine: shared vocabulary, text, layout, rendering, the retained
//! tree, input routing and reactive state.
//!
//! No platform, GPU, or windowing dependency lives here; that is what keeps the
//! engine testable without a compositor.
//!
//! New authors use concrete declarations, capabilities and [`View`]. The public
//! [`Decl`], [`Tree`] and related old-lane types remain for existing consumers,
//! not as an alternative construction protocol for new components.

mod legacy_content;
mod profile;

pub mod content;
pub mod cx;
pub mod env;
pub mod foundation;
pub mod input;
pub mod layout;
pub mod menu;
pub mod reactive;
pub mod render;
pub mod style;
pub mod tasks;
pub mod text;
pub mod tree;
pub mod view;

/// Wakes a host event loop from another thread.
///
/// Platform hosts implement this for their native wake primitive. Portable services
/// call it after publishing work that the loop must observe promptly.
pub trait Waker: Send + Sync {
    fn wake(&self);
}

/// The boundary a host supplies so a build can translate a message id.
pub trait TranslationSource: Send + Sync {
    fn text(&self, id: &str) -> String;

    fn text_with(&self, id: &str, args: &[(&str, TranslationArg<'_>)]) -> String;

    /// Changes when the catalog behind this source is replaced.
    ///
    /// A source whose catalog is immutable may keep the default. The host compares
    /// this value against the revision it last published so a language switch can
    /// wake exactly the scopes that translated.
    fn revision(&self) -> u64 {
        0
    }

    /// Ask the source to show `fixed` languages, or the platform's choice for
    /// `None`. A source without a runtime catalog keeps the default and reports
    /// no change.
    fn set_languages(&self, _fixed: Option<&[String]>) -> Result<(), String> {
        Ok(())
    }
}

/// A Fluent-compatible argument, without naming Fluent at the UI boundary.
pub enum TranslationArg<'a> {
    Str(&'a str),
    Number(f64),
}

impl<'a> From<&'a str> for TranslationArg<'a> {
    fn from(value: &'a str) -> Self {
        Self::Str(value)
    }
}

macro_rules! translation_number {
    ($($ty:ty),* $(,)?) => {
        $(
            impl From<$ty> for TranslationArg<'_> {
                fn from(value: $ty) -> Self {
                    Self::Number(value as f64)
                }
            }
        )*
    };
}

translation_number!(f32, f64, i32, u32, i64, u64, isize, usize);

/// Named translation arguments: `args![size, modified]`.
///
/// Each argument's name is its variable name, so the message's Fluent placeables
/// read `{ $size }` and the call site reads like the sentence it fills.
#[macro_export]
macro_rules! args {
    ($($name:ident),* $(,)?) => {
        &[$( (stringify!($name), $crate::TranslationArg::from($name)) ),*]
    };
}

pub use content::{
    Content, ContentChanges, MeasureCtx, MeasureHost, Measured, PaintCtx, Paragraph, PlaceCtx,
    WrapWidth,
};
pub use cx::{Cx, MathLayout};
pub use env::{Env, Props};
pub use foundation::cursor::{CursorIcon, CursorImage, CursorShape};
pub use foundation::geom::{Color, CornerShape, Corners, Insets, Point, Rect, Size};
pub use foundation::id::{Id, NodeId};
pub use input::Focusability;
pub use input::PointerFocus;
pub use input::change::Change;
pub use input::dnd::{
    DndEvent, DragData, DragItem, DropEffect, DropEffects, DropOutcome, DropReport, Performer,
    mime_matches, negotiate_effect, offered_matches,
};
pub use input::drag::{DRAG_THRESHOLD, DragEvent, DragState, DragTracker, past_threshold};
pub use input::event::{
    Activation, ActivationKeys, ActivationOrigin, Event, Key, Modifiers, PointerButton,
    SemanticRange, Semantics,
};
pub use input::handlers::{Action, DropPhase, EventCtx, EventKind, EventKinds, Handlers};
pub use input::hit::{HitBehavior, HitIndex, HitTarget};
pub use input::ime::Preedit;
pub use input::indication::{
    Indication, IndicationFrame, IndicationPaintCtx, InteractionEvent, PressId,
};
pub use input::router::Router;
pub use input::sense::Sense;
pub use input::shortcut::{CommandResult, KeyChord, ShortcutBinding, ShortcutId, ShortcutScope};
pub use layout::engine::{BuiltinLayout, MonospaceMeasure, TextMeasure, hug_extent};
pub use layout::taffy::TaffyLayout;
pub use layout::transition::{LayoutAnimState, LayoutProperty, LayoutTransitions, LayoutValues};
pub use layout::{
    AUTO, Align, AutoFlow, AxisSize, AxisSizes, BoxModel, Clip, Constraints, Flow, GridArea, Grow,
    JustifyContent, LastMeasure, LayoutEngine, LayoutStats, Len, MeasureResult, Overflow,
    Placement, Position, SizeClass, Sizing, Track, TrackBound, TrackList, ViewportAnchor,
};
pub use menu::{MenuIcon, MenuItem, MenuRow};
pub use reactive::anim::{
    AnimSpec, AnimStore, Easing, MotionPreference, PieceCubic, SpringState, Status, StepPosition,
    Travel,
};
pub use reactive::memo::{CachedKey, DeclCache, Dep, DependencySource, DependencyStamp};
pub use reactive::signal::{
    Memo, SharedSignals, Signal, SignalStamp, SignalStore, State as SignalState,
};
pub use render::damage::{Damage, DamageAccum};
pub use render::draw::{
    Batch, Caret, CompositionClip, CompositionEntry, CompositionList, DrawList, ExternalVisualId,
    GlyphKind, GlyphPrim, InkRadius, InkTarget, LinePrim, MathPrim, PressInk, PrimKind, Primitives,
    RectPrim, StrokeStyle, TextPrim,
};
pub use render::effect::{ColorMatrix, Effect, EffectReach, Kernel};
pub use render::paint::{PaintDecl, PaintProperty, PaintState, PaintStyle, PaintTransitions};
pub use render::selection::{
    SelectionFragment, SelectionGeometry, SelectionPaint, SelectionPainter, SelectionPainterRef,
    SelectionPrim, TextAffinity, TextPosition, TextSelection, flat_selection,
};
pub use tasks::{SpawnError, TaskHandle, TaskScope};
pub use text::formula::{
    EditKey, Formula, InlineObject, MathAttach, MathCaret, MathEdit, MathEditRect, MathItem,
};
pub use text::{
    AtomBox, Decoration, DecorationLines, Family, Features, FontStyle, GenericFamily, GlyphOutline,
    InlineAtom, InlineLayout, InlineLine, InlineRun, LineEdges, LineHeight, LineLimit, OBJECT,
    OverflowWrap, Room, Span, StatedTextStyle, TextAlign, TextBlock, TextDecoration,
    TextDecorationStyle, TextRun, TextStyle, Variations, VerticalAlign, Visibility, Weight,
    WhiteSpace,
};
extern crate self as ui_core;

pub use ui_macros::{Component, Interactive, Keyed, NodeElement, ParentElement, Slotted, Styled};
pub use view::{
    Child, Children, CollectionFocusMode, CollectionGeneration, CollectionPosition, Component,
    ComponentDefinition, ComponentInputs, EventBindings, EventError, EventHandler, EventProps,
    FocusScope, InitialFocus, LazyViewport, MenuNavigation, Popup, PopupAnchor, PopupDismissReason,
    Provided, Reactive, RestoreFocus, View, ViewportBuildError, ViewportContent,
    ViewportExtentState, ViewportSlot, ViewportSnapshot, VirtualConstraints, VirtualGeometry,
    VirtualViewport,
};

pub use tree::attributes::{
    Identity, InteractionAttributes, Interactive, Keyed, NodeAttributes, NodeElement,
    ParentElement, RootAttributes, Slotted, StyleAttributes, Styled,
};
pub use tree::element::{
    Div, ElementData, Interaction, Layout, Paint, Text, TextInput, div, span, text,
};
pub use tree::reconcile::{BuildOutcome, Reconciler};
pub use tree::reference::ElementRef;
pub use tree::slot::{SlotFills, SlotName, slot_id};
pub use tree::state::ComputedState as ElementState;
pub use tree::template::TemplateId;
pub use tree::{
    ApplyStats, BackdropBlur, ContainerParams, Decl, ExitSpace, GridItem, ModalTarget, Node,
    NodeData, NodeKind, ScrollAxis, Scrollbar, ScrollbarBar, Tree,
};
