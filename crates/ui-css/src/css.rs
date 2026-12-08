//! The typed core of the CSS subset: properties, values, sheets, matching,
//! computed styles, parsing, and their lowering onto `Decl`.
//!
//! A sheet is data an app either builds or parses; both front ends produce the
//! same IR. Matching orders the rules against an immutable logical element tree,
//! [`ComputedStyle::cascade`] resolves the winners into values, and
//! [`ComputedStyle::lower_into`] writes the declared ones onto a `Decl`.

pub mod cascade;
pub mod computed;
pub mod custom;
pub mod diagnostics;
pub mod element;
pub mod matching;
pub mod media;
pub mod parser;
pub mod pending;
pub mod property;
pub mod sheet;
pub mod symbol;
pub mod transition;
pub mod value;
pub mod variable;

pub use cascade::{MatchedDeclarations, cascade_tree};
pub use computed::{ComputedContext, ComputedStyle};
pub use custom::{ComputedCustomProperties, CustomPropertyDeclaration, CustomPropertyValue};
pub use diagnostics::{Diagnostic, Diagnostics, Span};
pub use element::{ElementStyle, Sheet, StyleEnv, cascade_element, element_layer, sheet_layer};
pub use matching::{
    ElementMeta, MatchTarget, PseudoState, SelectorElement, SelectorNode, SelectorTree, Specificity,
};
pub use media::{ColorScheme, MediaCondition, MediaQuery, StyleContext};
pub use pending::{DeclarationId, PendingDeclaration, ShorthandId, TokenList};
pub use property::{
    ALIGN_ITEMS, ALIGN_SELF, ASPECT_RATIO, AlignItems, AlignSelf, AspectRatio, BACKGROUND_COLOR,
    BACKGROUND_IMAGE, BORDER_COLOR, BORDER_RADIUS, BORDER_STYLE, BORDER_WIDTH, BOTTOM, BOX_SHADOW,
    BOX_SIZING, BackgroundImage, BorderStyle, BoxShadow, CURSOR, Declaration, FLEX_BASIS,
    FLEX_GROW, FLEX_SHRINK, FONT_FAMILY, FONT_KERNING, FONT_SIZE, FONT_STYLE, FONT_VARIANT_CAPS,
    FONT_VARIANT_EAST_ASIAN, FONT_VARIANT_LIGATURES, FONT_VARIANT_NUMERIC, FONT_VARIANT_POSITION,
    FONT_WEIGHT, FontVariantValue, HEIGHT, INTERPOLATE_SIZE, Invalidates, JUSTIFY_SELF, LEFT,
    LETTER_SPACING, LINE_CLAMP, LINE_HEIGHT, MARGIN, MAX_HEIGHT, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH,
    OPACITY, OVERFLOW_X, OVERFLOW_Y, OVERSCROLL_BEHAVIOR_X, OVERSCROLL_BEHAVIOR_Y, OverflowValue,
    PADDING, POINTER_EVENTS, POSITION, PointerEvents, PropertyId, PropertySpec, RIGHT,
    SCROLL_BEHAVIOR, ScrollBehaviorValue, ShadowLayer, TEXT_ALIGN, TEXT_DECORATION_LINE,
    TEXT_DECORATION_STYLE, TEXT_INDENT, TOP, VISIBILITY, Visibility, WHITE_SPACE, WIDTH, Z_INDEX,
};
pub use sheet::{
    Combinator, CompiledSheet, Compound, DeclarationBuilder, InlineStyle, LayerName, Origin,
    PseudoClass, PseudoCompound, PseudoElement, Rule, ScopeId, Selector, SelectorFunction,
    SheetRule, StateSet, StyleSheet, StyleSheetBuilder,
};
pub use symbol::{CustomProperty, Symbol};
pub use transition::{
    EASE, Transition, TransitionComponents, TransitionEasings, TransitionEntry, TransitionList,
    TransitionProperties, TransitionShorthand, TransitionTarget, TransitionTimes,
};
pub use ui_core::input::scroll::OverscrollBehavior;
pub use ui_core::layout::BoxSizing;
pub use ui_core::layout::transition::InterpolateSize;
pub use ui_core::render::draw::{Gradient, GradientAxis};
pub use ui_core::render::transform::{TransformList, TransformOperation, TransformOrigin};
pub use ui_core::text::{
    DecorationLines, Features, FontKerning, FontStyle, FontVariantCaps, FontVariantEastAsian,
    FontVariantLigatures, FontVariantNumeric, FontVariantPosition, GenericFamily, LineHeight,
    LineLimit, OverflowWrap, TextAlign, TextDecorationStyle, Variations, Weight, WhiteSpace,
};
pub use value::{ColorValue, GrowValue, SizeValue, Value, var, var_or};
pub use variable::{Token, VariableSet, VariableValue, colour_variable, metric_variable};

/// Types a compiled sheet's generated constructor needs, but an app never names.
#[doc(hidden)]
pub mod __private {
    pub use crate::cascade::CascadePlan;
    pub use crate::pending::Part as TokenPart;
    pub use crate::property::{BackgroundImage, FontVariantValue, GapValue, OverflowValue};
    pub use crate::value::{GrowValue, SizeValue};
    pub use cssparser::TokenSerializationType;
    pub use ui_core::layout::{Calculation, calculation::CalculationOperation};
    pub use ui_core::layout::{JustifyContent, Len, LenInsets, Position};
    pub use ui_core::render::draw::{Gradient, GradientAxis};
    pub use ui_core::text::{
        Features, FontFeature, FontKerning, FontStyle, FontVariantCaps, FontVariantEastAsian,
        FontVariantLigatures, FontVariantNumeric, FontVariantPosition, GenericFamily, LineHeight,
        LineLimit, OverflowWrap, TextAlign, Variations, Weight, WhiteSpace,
    };
    pub use ui_core::{
        Color, CornerShape, Corners, CursorShape, Easing, Insets, PieceCubic, StepPosition,
    };
}
