//! The typed core of the CSS subset: properties, values, sheets, matching,
//! computed styles, parsing, and their lowering onto `Decl`.
//!
//! A sheet is data an app either builds or parses; both front ends produce the
//! same IR. Matching orders the rules against an element's ancestry,
//! [`ComputedStyle::cascade`] resolves the winners into values, and
//! [`ComputedStyle::lower_into`] writes the declared ones onto a `Decl`.

pub mod cascade;
pub mod computed;
pub mod diagnostics;
pub mod element;
pub mod matching;
pub mod media;
pub mod parser;
pub mod property;
pub mod sheet;
pub mod symbol;
pub mod transition;
pub mod value;
pub mod variable;

pub use cascade::cascade_path;
pub use computed::ComputedStyle;
pub use diagnostics::{Diagnostic, Diagnostics, Span};
pub use element::{ElementStyle, Sheet, StyleEnv, cascade_element, element_layer, sheet_layer};
pub use matching::{ElementMeta, Specificity};
pub use media::{ColorScheme, MediaCondition, MediaQuery, StyleContext};
pub use property::{
    BACKGROUND_COLOR, BORDER_RADIUS, CURSOR, Declaration, Invalidates, OPACITY, PADDING,
    POINTER_EVENTS, PointerEvents, PropertyId, PropertySpec,
};
pub use sheet::{
    Combinator, Compound, DeclarationBuilder, Origin, PseudoClass, Rule, ScopeId, Selector,
    StateSet, StyleSheet, StyleSheetBuilder,
};
pub use symbol::{CustomProperty, Symbol};
pub use transition::{Transition, TransitionEntry, TransitionList, TransitionTarget};
pub use value::{Value, var, var_or};
pub use variable::{Token, VariableSet, VariableValue, colour_variable, metric_variable};
