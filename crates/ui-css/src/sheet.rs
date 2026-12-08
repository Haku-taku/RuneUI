//! Sheets, rules and selectors: the data a style source is made of.
//!
//! Matching lives beside this data, so the parser can target one AST without a
//! second contract.

use std::sync::LazyLock;

use crate::value::specified::{Insets as LenInsets, LengthPercentage as Len};
use ui_core::text::{
    DecorationLines, Features, FontKerning, FontStyle, FontVariantCaps, FontVariantEastAsian,
    FontVariantLigatures, FontVariantNumeric, FontVariantPosition, GenericFamily, LineLimit,
    TextAlign, TextDecorationStyle, Variations, Weight, WhiteSpace,
};
use ui_core::{Color, CursorShape};

pub use ui_core::view::StateSet;

use crate::media::MediaQuery;
use crate::property::{BorderStyle, Declaration, FontVariantValue, PointerEvents};
use crate::symbol::Symbol;
use crate::transition::{
    Transition, TransitionEasings, TransitionList, TransitionProperties, TransitionTarget,
    TransitionTimes,
};
use crate::value::Value;

/// A shared declaration block owned by one element, without selector rules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InlineStyle(std::sync::Arc<[Declaration]>);

impl InlineStyle {
    pub fn new(declarations: Vec<Declaration>) -> Self {
        Self(declarations.into())
    }

    pub fn declarations(&self) -> &[Declaration] {
        &self.0
    }
}

/// Where a sheet sits in the cascade, lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
    Engine,
    Component,
    App,
    Inline,
}

/// A component instance's scope; a sheet that carries one matches only inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopeId(Symbol);

impl ScopeId {
    pub const fn str(name: &'static str) -> Self {
        Self(Symbol::str(name))
    }

    pub const fn of(name: &str) -> Self {
        Self(Symbol::of(name))
    }

    pub const fn from_u64(value: u64) -> Self {
        Self(Symbol::from_u64(value))
    }

    pub const fn as_u64(self) -> u64 {
        self.0.as_u64()
    }
}

impl From<&str> for ScopeId {
    fn from(name: &str) -> Self {
        Self::of(name)
    }
}

/// How two compounds relate in a selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Combinator {
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

/// A pseudo-class; the state source supplies its truth value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoClass {
    Hover,
    Active,
    Focus,
    FocusVisible,
    Disabled,
    ReadOnly,
    ReadWrite,
    Invalid,
    Checked,
    Selected,
    Indeterminate,
    PlaceholderShown,
    FirstChild,
    LastChild,
    /// The root of the nearest enclosing `@scope`.
    Scope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    Before,
    After,
    Placeholder,
    Marker,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PseudoCompound {
    pub kind: PseudoElement,
    pub pseudos: Vec<PseudoClass>,
    pub functions: Vec<SelectorFunction>,
}

impl PseudoClass {
    pub(crate) fn is_user_action(self) -> bool {
        matches!(
            self,
            Self::Hover | Self::Active | Self::Focus | Self::FocusVisible
        )
    }

    /// The bit an element sets to make this pseudo-class true.
    pub const fn state(self) -> StateSet {
        match self {
            Self::Hover => StateSet::HOVER,
            Self::Active => StateSet::ACTIVE,
            Self::Focus => StateSet::FOCUS,
            Self::FocusVisible => StateSet::FOCUS_VISIBLE,
            Self::Disabled => StateSet::DISABLED,
            Self::ReadOnly => StateSet::READ_ONLY,
            Self::ReadWrite => StateSet::READ_WRITE,
            Self::Invalid => StateSet::INVALID,
            Self::Checked => StateSet::CHECKED,
            Self::Selected => StateSet::SELECTED,
            Self::Indeterminate => StateSet::INDETERMINATE,
            Self::PlaceholderShown => StateSet::PLACEHOLDER_SHOWN,
            Self::FirstChild => StateSet::FIRST_CHILD,
            Self::LastChild => StateSet::LAST_CHILD,
            Self::Scope => StateSet::NONE,
        }
    }
}

/// The simple conditions one element satisfies at once: `button.primary:hover`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Compound {
    pub universal: bool,
    pub type_name: Option<Symbol>,
    pub role: Option<Symbol>,
    pub id: Option<Symbol>,
    pub classes: Vec<Symbol>,
    pub pseudos: Vec<PseudoClass>,
    pub functions: Vec<SelectorFunction>,
    pub nesting: u16,
}

/// Selector-list functions with their own argument and specificity rules.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SelectorFunction {
    Is(Vec<Selector>),
    Where(Vec<Selector>),
    Not(Vec<Selector>),
    Has(Vec<Selector>),
}

impl SelectorFunction {
    pub fn selectors(&self) -> &[Selector] {
        match self {
            Self::Is(selectors)
            | Self::Where(selectors)
            | Self::Not(selectors)
            | Self::Has(selectors) => selectors,
        }
    }

    fn bind_nesting(&self, parent: Option<&std::sync::Arc<[Selector]>>) -> Self {
        let selectors = self
            .selectors()
            .iter()
            .map(|selector| selector.bind_nesting(parent))
            .collect();
        match self {
            Self::Is(_) => Self::Is(selectors),
            Self::Where(_) => Self::Where(selectors),
            Self::Not(_) => Self::Not(selectors),
            Self::Has(_) => Self::Has(selectors),
        }
    }
}

impl Compound {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn universal() -> Self {
        Self {
            universal: true,
            ..Self::default()
        }
    }

    pub fn element(name: impl Into<Symbol>) -> Self {
        Self {
            type_name: Some(name.into()),
            ..Self::default()
        }
    }

    /// A role selector (`@button`), named after `ui_core::view::Role::name()`.
    pub fn role(name: impl Into<Symbol>) -> Self {
        Self {
            role: Some(name.into()),
            ..Self::default()
        }
    }

    pub fn with_role(mut self, name: impl Into<Symbol>) -> Self {
        self.role = Some(name.into());
        self
    }

    pub fn class(name: impl Into<Symbol>) -> Self {
        Self {
            classes: vec![name.into()],
            ..Self::default()
        }
    }

    pub fn id(name: impl Into<Symbol>) -> Self {
        Self {
            id: Some(name.into()),
            ..Self::default()
        }
    }

    pub fn with_class(mut self, name: impl Into<Symbol>) -> Self {
        self.classes.push(name.into());
        self
    }

    pub fn with_id(mut self, name: impl Into<Symbol>) -> Self {
        self.id = Some(name.into());
        self
    }

    pub fn pseudo(self, pseudo: PseudoClass) -> Self {
        let mut pseudos = self.pseudos;
        pseudos.push(pseudo);
        Self { pseudos, ..self }
    }
}

/// One selector: compounds joined left to right, each after the first carrying the
/// combinator that relates it to the one on its left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Selector {
    parts: Vec<(Option<Combinator>, Compound)>,
    pseudo_path: Vec<PseudoCompound>,
    parent: Option<std::sync::Arc<[Selector]>>,
    nesting_syntax: bool,
}

impl Selector {
    pub fn new(compound: Compound) -> Self {
        Self {
            parts: vec![(None, compound)],
            pseudo_path: Vec::new(),
            parent: None,
            nesting_syntax: false,
        }
    }

    pub fn class(name: impl Into<Symbol>) -> Self {
        Self::new(Compound::class(name))
    }

    pub fn id(name: impl Into<Symbol>) -> Self {
        Self::new(Compound::id(name))
    }

    pub fn element(name: impl Into<Symbol>) -> Self {
        Self::new(Compound::element(name))
    }

    pub fn role(name: impl Into<Symbol>) -> Self {
        Self::new(Compound::role(name))
    }

    pub fn universal() -> Self {
        Self::new(Compound::universal())
    }

    pub fn child(self, compound: Compound) -> Self {
        self.then(Combinator::Child, compound)
    }

    pub fn descendant(self, compound: Compound) -> Self {
        self.then(Combinator::Descendant, compound)
    }

    pub fn next_sibling(self, compound: Compound) -> Self {
        self.then(Combinator::NextSibling, compound)
    }

    pub fn later_sibling(self, compound: Compound) -> Self {
        self.then(Combinator::LaterSibling, compound)
    }

    /// Add a compound that must match an ancestor.
    pub fn then(mut self, combinator: Combinator, compound: Compound) -> Self {
        self.parts.push((Some(combinator), compound));
        self
    }

    /// Set the pseudo-class of the rightmost compound.
    pub fn pseudo(mut self, pseudo: PseudoClass) -> Self {
        if let Some((_, compound)) = self.parts.last_mut() {
            compound.pseudos.push(pseudo);
        }
        self
    }

    pub fn parts(&self) -> &[(Option<Combinator>, Compound)] {
        &self.parts
    }

    pub fn pseudo_path(&self) -> &[PseudoCompound] {
        &self.pseudo_path
    }

    pub fn with_pseudo(mut self, pseudo: PseudoCompound) -> Self {
        self.pseudo_path.push(pseudo);
        self
    }

    #[doc(hidden)]
    pub fn relative_start(mut self, combinator: Combinator) -> Self {
        if let Some((relation, _)) = self.parts.first_mut() {
            *relation = Some(combinator);
        }
        self
    }

    #[doc(hidden)]
    pub fn with_nesting_syntax(mut self, present: bool) -> Self {
        self.nesting_syntax = false;
        self.nesting_syntax = present && !self.contains_nesting();
        self
    }

    #[doc(hidden)]
    pub fn contains_nesting(&self) -> bool {
        self.nesting_syntax
            || self.pseudo_path.iter().any(|pseudo| {
                pseudo
                    .functions
                    .iter()
                    .any(|function| function.selectors().iter().any(Self::contains_nesting))
            })
            || self.parts.iter().any(|(_, compound)| {
                compound.nesting > 0
                    || compound
                        .functions
                        .iter()
                        .any(|function| function.selectors().iter().any(Self::contains_nesting))
            })
    }

    #[doc(hidden)]
    pub fn bind_nesting(&self, parent: Option<&std::sync::Arc<[Selector]>>) -> Self {
        Self {
            parts: self
                .parts
                .iter()
                .map(|(combinator, compound)| {
                    (
                        *combinator,
                        Compound {
                            universal: compound.universal,
                            type_name: compound.type_name,
                            role: compound.role,
                            id: compound.id,
                            classes: compound.classes.clone(),
                            pseudos: compound.pseudos.clone(),
                            functions: compound
                                .functions
                                .iter()
                                .map(|function| function.bind_nesting(parent))
                                .collect(),
                            nesting: compound.nesting,
                        },
                    )
                })
                .collect(),
            pseudo_path: self
                .pseudo_path
                .iter()
                .map(|pseudo| PseudoCompound {
                    kind: pseudo.kind,
                    pseudos: pseudo.pseudos.clone(),
                    functions: pseudo
                        .functions
                        .iter()
                        .map(|function| function.bind_nesting(parent))
                        .collect(),
                })
                .collect(),
            parent: parent.cloned(),
            nesting_syntax: self.nesting_syntax,
        }
    }

    #[doc(hidden)]
    pub fn nesting_parent(&self) -> Option<&[Selector]> {
        self.parent.as_deref()
    }
}

/// One declaration block and the selectors it applies to.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    pub rules: Vec<SheetRule>,
}

/// A validated, case-sensitive path of CSS layer identifiers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LayerName(std::sync::Arc<[Symbol]>);

impl LayerName {
    /// Parse one CSS layer path, preserving escaped identifier boundaries.
    pub fn parse(source: &str) -> Result<Self, crate::Diagnostics> {
        crate::parser::parse_layer_name(source)
    }

    /// The case-sensitive identifier segments, outermost first.
    pub fn segments(&self) -> &[Symbol] {
        &self.0
    }

    #[doc(hidden)]
    pub fn from_segments(segments: Vec<Symbol>) -> Self {
        Self(segments.into())
    }
}

/// Ordered stylesheet structure, shared by all authoring front ends.
#[derive(Clone, Debug, PartialEq)]
pub enum SheetRule {
    Style(Rule),
    NestedDeclarations(Vec<Declaration>),
    Media {
        condition: MediaQuery,
        rules: Vec<SheetRule>,
    },
    LayerBlock {
        name: Option<LayerName>,
        rules: Vec<SheetRule>,
    },
    LayerStatement(Vec<LayerName>),
    /// A CSS `@scope` region: `start` is inclusive, `end` exclusive.
    ///
    /// Empty selector lists mean the containing tree's root for `start`, and no
    /// limit for `end`.
    Scope {
        start: Vec<Selector>,
        end: Vec<Selector>,
        rules: Vec<SheetRule>,
    },
}

/// An immutable style source: one origin, an optional component scope and its rules.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleSheet {
    pub origin: Origin,
    pub scope: Option<ScopeId>,
    pub rules: Vec<SheetRule>,
}

impl StyleSheet {
    pub fn new(origin: Origin) -> Self {
        Self {
            origin,
            scope: None,
            rules: Vec::new(),
        }
    }

    pub fn builder(origin: Origin) -> StyleSheetBuilder {
        StyleSheetBuilder {
            sheet: Self::new(origin),
        }
    }

    /// The inline form: one universal rule at `Origin::Inline`.
    ///
    /// Inline style is the highest origin, not a second style model, so it follows
    /// the same declarations and lowering as a sheet.
    pub fn inline(declarations: Vec<Declaration>) -> Self {
        Self {
            origin: Origin::Inline,
            scope: None,
            rules: vec![SheetRule::Style(Rule {
                selectors: vec![Selector::universal()],
                declarations,
                rules: Vec::new(),
            })],
        }
    }

    pub fn rules(&self) -> &[SheetRule] {
        &self.rules
    }
}

/// A sheet the compile-time front end already parsed.
///
/// The descriptor stays const-constructible, so an application can declare it
/// beside the source text it owns without retaining that text here.
#[derive(Clone, Copy, Debug)]
pub struct CompiledSheet {
    sheet: &'static LazyLock<StyleSheet>,
}

impl CompiledSheet {
    pub const fn new(sheet: &'static LazyLock<StyleSheet>) -> Self {
        Self { sheet }
    }

    pub fn sheet(self) -> &'static StyleSheet {
        self.sheet
    }
}

/// Builds a sheet once; the result is shared by `Arc`.
#[derive(Clone, Debug)]
pub struct StyleSheetBuilder {
    sheet: StyleSheet,
}

impl StyleSheetBuilder {
    /// Establish first-occurrence order, including layers without style rules.
    pub fn layer_order(mut self, names: impl IntoIterator<Item = LayerName>) -> Self {
        self.sheet
            .rules
            .push(SheetRule::LayerStatement(names.into_iter().collect()));
        self
    }

    /// Open a named layer relative to this group; repeated names reopen it.
    pub fn layer(mut self, name: LayerName, rules: impl FnOnce(Self) -> Self) -> Self {
        let rules = rules(StyleSheet::builder(self.sheet.origin)).sheet.rules;
        self.sheet.rules.push(SheetRule::LayerBlock {
            name: Some(name),
            rules,
        });
        self
    }

    /// Open a layer unique to this block's occurrence in the installed sheet set.
    pub fn anonymous_layer(mut self, rules: impl FnOnce(Self) -> Self) -> Self {
        let rules = rules(StyleSheet::builder(self.sheet.origin)).sheet.rules;
        self.sheet
            .rules
            .push(SheetRule::LayerBlock { name: None, rules });
        self
    }

    /// Gate both layer registration and style matching by a media condition.
    pub fn media(mut self, condition: MediaQuery, rules: impl FnOnce(Self) -> Self) -> Self {
        let rules = rules(StyleSheet::builder(self.sheet.origin)).sheet.rules;
        self.sheet.rules.push(SheetRule::Media { condition, rules });
        self
    }

    /// Open a `@scope` region; `start` is inclusive and `end` exclusive.
    pub fn at_scope(
        mut self,
        start: impl IntoIterator<Item = Selector>,
        end: impl IntoIterator<Item = Selector>,
        rules: impl FnOnce(Self) -> Self,
    ) -> Self {
        let rules = rules(StyleSheet::builder(self.sheet.origin)).sheet.rules;
        self.sheet.rules.push(SheetRule::Scope {
            start: start.into_iter().collect(),
            end: end.into_iter().collect(),
            rules,
        });
        self
    }

    pub fn scope(mut self, scope: impl Into<ScopeId>) -> Self {
        self.sheet.scope = Some(scope.into());
        self
    }

    pub fn rule(
        mut self,
        selector: Selector,
        declarations: impl FnOnce(DeclarationBuilder) -> DeclarationBuilder,
    ) -> Self {
        self.sheet.rules.push(SheetRule::Style(Rule {
            selectors: vec![selector],
            declarations: declarations(DeclarationBuilder::new()).build(),
            rules: Vec::new(),
        }));
        self
    }

    /// A rule that only applies while `condition` holds.
    pub fn rule_in(
        self,
        condition: MediaQuery,
        selector: Selector,
        declarations: impl FnOnce(DeclarationBuilder) -> DeclarationBuilder,
    ) -> Self {
        self.media(condition, |group| group.rule(selector, declarations))
    }

    pub fn build(self) -> StyleSheet {
        self.sheet
    }
}

/// Accumulates one rule's declarations; the `Declaration` enum is equally public.
#[derive(Clone, Debug, Default)]
pub struct DeclarationBuilder {
    declarations: Vec<Declaration>,
}

impl DeclarationBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn background_color(mut self, value: impl Into<Value<Color>>) -> Self {
        self.declarations
            .push(Declaration::BackgroundColor(value.into()));
        self
    }

    pub fn background_image(
        mut self,
        value: impl Into<Value<crate::property::BackgroundImage>>,
    ) -> Self {
        self.declarations
            .push(Declaration::BackgroundImage(value.into()));
        self
    }

    pub fn color(mut self, value: impl Into<Value<Color>>) -> Self {
        self.declarations.push(Declaration::Color(value.into()));
        self
    }

    pub fn font_size(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::FontSize(value.into()));
        self
    }

    pub fn font_weight(mut self, value: impl Into<Value<Weight>>) -> Self {
        self.declarations
            .push(Declaration::FontWeight(value.into()));
        self
    }

    pub fn font_style(mut self, value: impl Into<Value<FontStyle>>) -> Self {
        self.declarations.push(Declaration::FontStyle(value.into()));
        self
    }

    pub fn font_family(mut self, value: impl Into<Value<GenericFamily>>) -> Self {
        self.declarations
            .push(Declaration::FontFamily(value.into()));
        self
    }

    pub fn font_variation_settings(mut self, value: impl Into<Value<Variations>>) -> Self {
        self.declarations
            .push(Declaration::FontVariationSettings(value.into()));
        self
    }

    pub fn font_feature_settings(mut self, value: impl Into<Value<Features>>) -> Self {
        self.declarations
            .push(Declaration::FontFeatureSettings(value.into()));
        self
    }

    pub fn font_kerning(mut self, value: impl Into<Value<FontKerning>>) -> Self {
        self.declarations
            .push(Declaration::FontKerning(value.into()));
        self
    }

    pub fn font_variant_ligatures(mut self, value: impl Into<Value<FontVariantLigatures>>) -> Self {
        self.declarations
            .push(Declaration::FontVariantLigatures(value.into()));
        self
    }

    pub fn font_variant_caps(mut self, value: impl Into<Value<FontVariantCaps>>) -> Self {
        self.declarations
            .push(Declaration::FontVariantCaps(value.into()));
        self
    }

    pub fn font_variant_numeric(mut self, value: impl Into<Value<FontVariantNumeric>>) -> Self {
        self.declarations
            .push(Declaration::FontVariantNumeric(value.into()));
        self
    }

    pub fn font_variant_east_asian(
        mut self,
        value: impl Into<Value<FontVariantEastAsian>>,
    ) -> Self {
        self.declarations
            .push(Declaration::FontVariantEastAsian(value.into()));
        self
    }

    pub fn font_variant_position(mut self, value: impl Into<Value<FontVariantPosition>>) -> Self {
        self.declarations
            .push(Declaration::FontVariantPosition(value.into()));
        self
    }

    pub fn font_variant(mut self, value: impl Into<Value<FontVariantValue>>) -> Self {
        self.declarations
            .push(Declaration::FontVariant(value.into()));
        self
    }

    pub fn letter_spacing(
        mut self,
        value: impl Into<Value<crate::value::specified::Length>>,
    ) -> Self {
        self.declarations
            .push(Declaration::LetterSpacing(value.into()));
        self
    }

    pub fn word_spacing(
        mut self,
        value: impl Into<Value<crate::value::specified::Length>>,
    ) -> Self {
        self.declarations
            .push(Declaration::WordSpacing(value.into()));
        self
    }

    pub fn line_height(
        mut self,
        value: impl Into<Value<crate::value::specified::LineHeight>>,
    ) -> Self {
        self.declarations
            .push(Declaration::LineHeight(value.into()));
        self
    }

    pub fn text_align(mut self, value: impl Into<Value<TextAlign>>) -> Self {
        self.declarations.push(Declaration::TextAlign(value.into()));
        self
    }

    pub fn text_indent(mut self, value: impl Into<Value<crate::value::specified::Length>>) -> Self {
        self.declarations
            .push(Declaration::TextIndent(value.into()));
        self
    }

    pub fn line_clamp(mut self, value: impl Into<Value<LineLimit>>) -> Self {
        self.declarations.push(Declaration::LineClamp(value.into()));
        self
    }

    pub fn white_space(mut self, value: impl Into<Value<WhiteSpace>>) -> Self {
        self.declarations
            .push(Declaration::WhiteSpace(value.into()));
        self
    }

    pub fn overflow_wrap(mut self, value: impl Into<Value<ui_core::text::OverflowWrap>>) -> Self {
        self.declarations
            .push(Declaration::OverflowWrap(value.into()));
        self
    }

    pub fn text_decoration(mut self, value: impl Into<Value<DecorationLines>>) -> Self {
        match value.into() {
            Value::Literal(lines) => {
                self.declarations
                    .push(Declaration::TextDecorationLine(lines.into()));
                self.declarations.push(Declaration::TextDecorationStyle(
                    TextDecorationStyle::Solid.into(),
                ));
            }
            value => self.declarations.push(Declaration::TextDecoration(value)),
        }
        self
    }

    pub fn text_decoration_line(mut self, value: impl Into<Value<DecorationLines>>) -> Self {
        self.declarations
            .push(Declaration::TextDecorationLine(value.into()));
        self
    }

    pub fn text_decoration_style(mut self, value: impl Into<Value<TextDecorationStyle>>) -> Self {
        self.declarations
            .push(Declaration::TextDecorationStyle(value.into()));
        self
    }

    pub fn border_radius(
        mut self,
        value: impl Into<Value<crate::value::specified::Corners>>,
    ) -> Self {
        self.declarations
            .push(Declaration::BorderRadius(value.into()));
        self
    }

    pub fn border_width(
        mut self,
        value: impl Into<Value<crate::value::specified::Length>>,
    ) -> Self {
        self.declarations
            .push(Declaration::BorderWidth(value.into()));
        self
    }

    pub fn border_style(mut self, value: impl Into<Value<BorderStyle>>) -> Self {
        self.declarations
            .push(Declaration::BorderStyle(value.into()));
        self
    }

    pub fn border_color(mut self, value: impl Into<Value<crate::value::ColorValue>>) -> Self {
        self.declarations
            .push(Declaration::BorderColor(value.into()));
        self
    }

    pub fn outline_width(
        mut self,
        value: impl Into<Value<crate::value::specified::Length>>,
    ) -> Self {
        self.declarations
            .push(Declaration::OutlineWidth(value.into()));
        self
    }

    pub fn outline_style(mut self, value: impl Into<Value<BorderStyle>>) -> Self {
        self.declarations
            .push(Declaration::OutlineStyle(value.into()));
        self
    }

    pub fn outline_color(mut self, value: impl Into<Value<crate::value::ColorValue>>) -> Self {
        self.declarations
            .push(Declaration::OutlineColor(value.into()));
        self
    }

    pub fn outline_offset(
        mut self,
        value: impl Into<Value<crate::value::specified::Length>>,
    ) -> Self {
        self.declarations
            .push(Declaration::OutlineOffset(value.into()));
        self
    }

    pub fn aspect_ratio(mut self, value: impl Into<Value<crate::property::AspectRatio>>) -> Self {
        self.declarations
            .push(Declaration::AspectRatio(value.into()));
        self
    }

    pub fn interpolate_size(
        mut self,
        value: impl Into<Value<ui_core::layout::transition::InterpolateSize>>,
    ) -> Self {
        self.declarations
            .push(Declaration::InterpolateSize(value.into()));
        self
    }

    pub fn box_shadow(
        mut self,
        value: impl Into<Value<crate::value::specified::BoxShadow>>,
    ) -> Self {
        self.declarations.push(Declaration::BoxShadow(value.into()));
        self
    }

    pub fn opacity(mut self, value: impl Into<Value<f32>>) -> Self {
        self.declarations.push(Declaration::Opacity(value.into()));
        self
    }

    pub fn visibility(mut self, value: impl Into<Value<crate::property::Visibility>>) -> Self {
        self.declarations
            .push(Declaration::Visibility(value.into()));
        self
    }

    pub fn padding(mut self, value: impl Into<Value<LenInsets>>) -> Self {
        self.declarations.push(Declaration::Padding(value.into()));
        self
    }

    pub fn box_sizing(mut self, value: impl Into<Value<ui_core::layout::BoxSizing>>) -> Self {
        self.declarations.push(Declaration::BoxSizing(value.into()));
        self
    }

    pub fn transform(
        mut self,
        value: impl Into<Value<crate::value::specified::TransformList>>,
    ) -> Self {
        self.declarations.push(Declaration::Transform(value.into()));
        self
    }

    pub fn transform_origin(
        mut self,
        value: impl Into<Value<crate::value::specified::TransformOrigin>>,
    ) -> Self {
        self.declarations
            .push(Declaration::TransformOrigin(value.into()));
        self
    }

    pub fn margin(mut self, value: impl Into<Value<LenInsets>>) -> Self {
        self.declarations.push(Declaration::Margin(value.into()));
        self
    }

    pub fn inset(mut self, value: impl Into<Value<LenInsets>>) -> Self {
        self.declarations.push(Declaration::Inset(value.into()));
        self
    }

    pub fn position(mut self, value: impl Into<Value<ui_core::layout::Position>>) -> Self {
        self.declarations.push(Declaration::Position(value.into()));
        self
    }

    pub fn top(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::Top(value.into()));
        self
    }

    pub fn right(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::Right(value.into()));
        self
    }

    pub fn bottom(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::Bottom(value.into()));
        self
    }

    pub fn left(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::Left(value.into()));
        self
    }

    pub fn z_index(mut self, value: impl Into<Value<i32>>) -> Self {
        self.declarations.push(Declaration::ZIndex(value.into()));
        self
    }

    pub fn overflow(mut self, value: impl Into<Value<crate::property::OverflowValue>>) -> Self {
        self.declarations.push(Declaration::Overflow(value.into()));
        self
    }

    pub fn overflow_x(mut self, value: impl Into<Value<crate::property::OverflowValue>>) -> Self {
        self.declarations.push(Declaration::OverflowX(value.into()));
        self
    }

    pub fn overflow_y(mut self, value: impl Into<Value<crate::property::OverflowValue>>) -> Self {
        self.declarations.push(Declaration::OverflowY(value.into()));
        self
    }

    pub fn scroll_behavior(
        mut self,
        value: impl Into<Value<crate::property::ScrollBehaviorValue>>,
    ) -> Self {
        self.declarations
            .push(Declaration::ScrollBehavior(value.into()));
        self
    }

    pub fn overscroll_behavior_x(
        mut self,
        value: impl Into<Value<ui_core::input::scroll::OverscrollBehavior>>,
    ) -> Self {
        self.declarations
            .push(Declaration::OverscrollBehaviorX(value.into()));
        self
    }

    pub fn overscroll_behavior_y(
        mut self,
        value: impl Into<Value<ui_core::input::scroll::OverscrollBehavior>>,
    ) -> Self {
        self.declarations
            .push(Declaration::OverscrollBehaviorY(value.into()));
        self
    }

    pub fn gap(mut self, value: impl Into<Value<crate::value::specified::Gap>>) -> Self {
        self.declarations.push(Declaration::Gap(value.into()));
        self
    }

    pub fn row_gap(mut self, value: impl Into<Value<crate::value::specified::Length>>) -> Self {
        self.declarations.push(Declaration::RowGap(value.into()));
        self
    }

    pub fn column_gap(mut self, value: impl Into<Value<crate::value::specified::Length>>) -> Self {
        self.declarations.push(Declaration::ColumnGap(value.into()));
        self
    }

    pub fn justify_content(
        mut self,
        value: impl Into<Value<ui_core::layout::JustifyContent>>,
    ) -> Self {
        self.declarations
            .push(Declaration::JustifyContent(value.into()));
        self
    }

    /// `place-self`: the first value aligns on the block axis, the second on the inline
    /// axis; one value states both.
    pub fn place_self(mut self, align: crate::property::AlignSelf) -> Self {
        self.declarations.push(Declaration::AlignSelf(align.into()));
        self.declarations
            .push(Declaration::JustifySelf(align.into()));
        self
    }

    pub fn place_self_axes(
        mut self,
        align: crate::property::AlignSelf,
        justify: crate::property::AlignSelf,
    ) -> Self {
        self.declarations.push(Declaration::AlignSelf(align.into()));
        self.declarations
            .push(Declaration::JustifySelf(justify.into()));
        self
    }

    pub fn align_items(mut self, value: impl Into<Value<crate::property::AlignItems>>) -> Self {
        self.declarations
            .push(Declaration::AlignItems(value.into()));
        self
    }

    pub fn align_self(mut self, value: impl Into<Value<crate::property::AlignSelf>>) -> Self {
        self.declarations.push(Declaration::AlignSelf(value.into()));
        self
    }

    pub fn justify_self(mut self, value: impl Into<Value<crate::property::AlignSelf>>) -> Self {
        self.declarations
            .push(Declaration::JustifySelf(value.into()));
        self
    }

    pub fn width(mut self, value: impl Into<Value<crate::value::specified::Size>>) -> Self {
        self.declarations.push(Declaration::Width(value.into()));
        self
    }

    pub fn flex_grow(mut self, value: impl Into<Value<crate::value::GrowValue>>) -> Self {
        self.declarations.push(Declaration::FlexGrow(value.into()));
        self
    }

    pub fn flex_basis(mut self, value: impl Into<Value<crate::value::specified::Size>>) -> Self {
        self.declarations.push(Declaration::FlexBasis(value.into()));
        self
    }

    pub fn flex_shrink(mut self, value: impl Into<Value<f32>>) -> Self {
        self.declarations
            .push(Declaration::FlexShrink(value.into()));
        self
    }

    pub fn height(mut self, value: impl Into<Value<crate::value::specified::Size>>) -> Self {
        self.declarations.push(Declaration::Height(value.into()));
        self
    }

    pub fn min_width(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::MinWidth(value.into()));
        self
    }

    pub fn min_height(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::MinHeight(value.into()));
        self
    }

    pub fn max_width(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::MaxWidth(value.into()));
        self
    }

    pub fn max_height(mut self, value: impl Into<Value<Len>>) -> Self {
        self.declarations.push(Declaration::MaxHeight(value.into()));
        self
    }

    pub fn cursor(mut self, value: impl Into<Value<CursorShape>>) -> Self {
        self.declarations.push(Declaration::Cursor(value.into()));
        self
    }

    pub fn pointer_events(mut self, value: impl Into<Value<PointerEvents>>) -> Self {
        self.declarations
            .push(Declaration::PointerEvents(value.into()));
        self
    }

    pub fn transition_property(mut self, value: impl Into<Value<TransitionProperties>>) -> Self {
        self.declarations
            .push(Declaration::TransitionProperty(value.into()));
        self
    }

    pub fn transition_duration(mut self, value: impl Into<Value<TransitionTimes>>) -> Self {
        self.declarations
            .push(Declaration::TransitionDuration(value.into()));
        self
    }

    pub fn transition_timing_function(
        mut self,
        value: impl Into<Value<TransitionEasings>>,
    ) -> Self {
        self.declarations
            .push(Declaration::TransitionTimingFunction(value.into()));
        self
    }

    pub fn transition_delay(mut self, value: impl Into<Value<TransitionTimes>>) -> Self {
        self.declarations
            .push(Declaration::TransitionDelay(value.into()));
        self
    }

    /// Add one transition entry, merging into the block's `transition` value.
    pub fn transition(
        mut self,
        target: impl Into<TransitionTarget>,
        transition: Transition,
    ) -> Self {
        let target = target.into();
        let at = self
            .declarations
            .iter()
            .position(|declaration| matches!(declaration, Declaration::Transition(_)));
        match at {
            Some(index) => {
                if let Declaration::Transition(list) = &mut self.declarations[index] {
                    list.push(target, transition);
                }
            }
            None => {
                let mut list = TransitionList::new();
                list.push(target, transition);
                self.declarations.push(Declaration::Transition(list));
            }
        }
        self
    }

    pub fn declare(mut self, declaration: Declaration) -> Self {
        self.declarations.push(declaration);
        self
    }

    pub fn build(self) -> Vec<Declaration> {
        self.declarations
    }
}
