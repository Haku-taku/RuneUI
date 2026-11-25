//! Core of the UI engine: ids, tree, layout, drawing, damage, hit testing.
//!
//! No platform, GPU, or windowing dependency lives here; that is what keeps the
//! engine testable without a compositor.

mod legacy_content;
mod profile;

pub mod anim;
pub mod boxblur;
pub mod change;
pub mod clipboard;
pub mod collections;
pub mod colour;
pub mod content;
pub mod cursor;
pub mod cx;
pub mod damage;
pub mod dnd;
pub mod drag;
pub mod draw;
pub mod effect;
pub mod element;
pub mod env;
pub mod event;
pub mod flex;
pub mod geom;
pub mod grapheme;
pub mod grid;
pub mod handlers;
pub mod hit;
pub mod id;
pub mod images;
pub mod ime;
pub mod layout;
pub mod layout_engine;
pub mod math;
pub mod memo;
pub mod menu;
pub mod paint;
pub mod router;
pub mod selection;
pub mod sense;
pub mod signal;
pub mod slot;
pub mod state;
pub mod style;
pub mod text;
pub mod text_input;
pub mod view;

/// The boundary a host supplies so a build can translate a message id.
pub trait TranslationSource: Send + Sync {
    fn text(&self, id: &str) -> String;

    fn text_with(&self, id: &str, args: &[(&str, TranslationArg<'_>)]) -> String;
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

pub use change::Change;
pub use sense::Sense;
pub mod reconcile;
pub mod shortcut;
pub mod template;
pub mod tree;

pub use anim::{AnimSpec, AnimStore, Easing, MotionPreference, PieceCubic, Status, Travel};
pub use content::{
    Content, MeasureCtx, MeasureHost, Measured, PaintCtx, Paragraph, PlaceCtx, WrapWidth,
};

pub use cursor::CursorShape;
pub use cx::{Cx, MathLayout};
pub use damage::{Damage, DamageAccum};
pub use dnd::{
    DndEvent, DragData, DragItem, DropEffect, DropEffects, DropOutcome, DropReport, Performer,
    mime_matches, negotiate_effect, offered_matches,
};
pub use drag::{DRAG_THRESHOLD, DragEvent, DragState, DragTracker, past_threshold};
pub use draw::{
    Batch, Caret, DrawList, GlyphKind, GlyphPrim, InkRadius, InkTarget, LinePrim, MathPrim,
    PressInk, PrimKind, Primitives, RectPrim, TextPrim,
};
pub use effect::{ColorMatrix, Effect, EffectReach, Kernel};
pub use element::{Div, Element, Interaction, Layout, Paint, Text, div, span, text};
pub use env::{Env, Props};
pub use event::{Event, Key, Modifiers, PointerButton};
pub use geom::{Color, CornerShape, Corners, Insets, Point, Rect, Size};
pub use handlers::{Action, EventCtx, EventKind, Handlers};
pub use hit::{HitBehavior, HitIndex, HitTarget};
pub use id::{Id, NodeId};
pub use ime::Preedit;
pub use layout::{
    AUTO, Align, AutoFlow, AxisSize, AxisSizes, BoxModel, Clip, Constraints, Flow, GridArea, Grow,
    LastMeasure, LayoutEngine, LayoutStats, Len, MeasureResult, Overflow, Placement, Position,
    SizeClass, Sizing, Track, TrackBound, TrackList,
};
pub use layout_engine::{BuiltinLayout, MonospaceMeasure, TextMeasure, hug_extent};
pub use math::{
    EditKey, Formula, InlineObject, MathAttach, MathCaret, MathEdit, MathEditRect, MathItem,
};
pub use memo::{CachedKey, DeclCache, Dep};
pub use menu::{MenuIcon, MenuItem, MenuRow};
pub use paint::{PaintDecl, PaintProperty, PaintState, PaintStyle, PaintTransitions};
pub use reconcile::{DirtyOutcome, Reconciler};
pub use router::Router;
pub use selection::{
    SelectionFragment, SelectionGeometry, SelectionPaint, SelectionPainter, SelectionPainterRef,
    SelectionPrim, TextSelection, flat_selection,
};
pub use shortcut::{KeyChord, ShortcutBinding, ShortcutId, ShortcutScope};
pub use signal::{Memo, SharedSignals, Signal, SignalStamp, SignalStore, State as SignalState};
pub use slot::{SlotFills, SlotName, slot_id};
pub use state::ComputedState as ElementState;
pub use template::{DynTemplate, ElementId, ElementTree, Template, TemplateId, props_hash};
pub use text::{
    AtomBox, Decoration, Family, Features, FontStyle, GenericFamily, GlyphOutline, InlineAtom,
    InlineLayout, InlineLine, InlineRun, LineEdges, OBJECT, Room, Span, TextAlign, TextBlock,
    TextRun, TextStyle, Variations, VerticalAlign, Visibility, Weight,
};
pub use tree::{
    ApplyStats, BackdropBlur, ContainerParams, Decl, ExitSpace, GridItem, ModalTarget, Node,
    NodeData, NodeKind, ScrollAxis, Scrollbar, ScrollbarBar, Tree,
};
