use std::sync::Arc;

use cssparser::{ParseError, Parser, ToCss, Token, TokenSerializationType};

use crate::custom::ComputedCustomProperties;
use crate::diagnostics::{Diagnostics, Span};
use crate::property::{Declaration, PropertyId};
use crate::symbol::CustomProperty;
use crate::variable::{Token as TypedToken, VariableSet};

/// The authored grammar of a declaration awaiting substitution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationId {
    Property(PropertyId),
    Shorthand(ShorthandId),
}

/// Shorthands whose values must be parsed as a whole after substitution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShorthandId {
    Border,
    Outline,
    Flex,
    Overflow,
    OverscrollBehavior,
    Inset,
    Gap,
    PlaceSelf,
    TextDecoration,
    FontVariant,
    Transition,
}

impl ShorthandId {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Border => "border",
            Self::Outline => "outline",
            Self::Flex => "flex",
            Self::Overflow => "overflow",
            Self::OverscrollBehavior => "overscroll-behavior",
            Self::Inset => "inset",
            Self::Gap => "gap",
            Self::PlaceSelf => "place-self",
            Self::TextDecoration => "text-decoration",
            Self::FontVariant => "font-variant",
            Self::Transition => "transition",
        }
    }

    pub(crate) fn properties(self) -> &'static [PropertyId] {
        use PropertyId::*;
        match self {
            Self::Border => &[BorderWidth, BorderStyle, BorderColor],
            Self::Outline => &[OutlineWidth, OutlineStyle, OutlineColor],
            Self::Flex => &[FlexGrow, FlexShrink, FlexBasis],
            Self::Overflow => &[OverflowX, OverflowY],
            Self::OverscrollBehavior => &[OverscrollBehaviorX, OverscrollBehaviorY],
            Self::Inset => &[Top, Right, Bottom, Left],
            Self::Gap => &[RowGap, ColumnGap],
            Self::PlaceSelf => &[AlignSelf, JustifySelf],
            Self::TextDecoration => &[TextDecorationLine, TextDecorationStyle],
            Self::FontVariant => &[
                FontVariantLigatures,
                FontVariantCaps,
                FontVariantNumeric,
                FontVariantEastAsian,
                FontVariantPosition,
            ],
            Self::Transition => &[
                TransitionProperty,
                TransitionDuration,
                TransitionTimingFunction,
                TransitionDelay,
            ],
        }
    }
}

impl DeclarationId {
    pub fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("word-wrap") {
            return Some(Self::Property(PropertyId::OverflowWrap));
        }
        let shorthand = match name.to_ascii_lowercase().as_str() {
            "border" => Some(ShorthandId::Border),
            "outline" => Some(ShorthandId::Outline),
            "flex" => Some(ShorthandId::Flex),
            "overflow" => Some(ShorthandId::Overflow),
            "overscroll-behavior" => Some(ShorthandId::OverscrollBehavior),
            "inset" => Some(ShorthandId::Inset),
            "gap" => Some(ShorthandId::Gap),
            "place-self" => Some(ShorthandId::PlaceSelf),
            "text-decoration" => Some(ShorthandId::TextDecoration),
            "font-variant" => Some(ShorthandId::FontVariant),
            "transition" => Some(ShorthandId::Transition),
            _ => None,
        };
        shorthand.map(Self::Shorthand).or_else(|| {
            PropertyId::ALL
                .iter()
                .copied()
                .find(|property| property.name().eq_ignore_ascii_case(name))
                .map(Self::Property)
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Property(property) => property.name(),
            Self::Shorthand(shorthand) => shorthand.name(),
        }
    }

    pub(crate) fn keyword(self, keyword: &str) -> Vec<Declaration> {
        let convert = match keyword {
            "inherit" => PropertyId::inherit,
            "initial" => PropertyId::initial,
            _ => PropertyId::unset,
        };
        match self {
            Self::Property(property) => vec![convert(property)],
            Self::Shorthand(shorthand) => shorthand
                .properties()
                .iter()
                .copied()
                .map(convert)
                .collect(),
        }
    }
}

/// Validated immutable token data; only variable references remain structural.
#[derive(Clone, Debug, PartialEq)]
pub struct TokenList(Arc<[Part]>);

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text {
        css: String,
        first: TokenSerializationType,
        last: TokenSerializationType,
    },
    Variable {
        name: CustomProperty,
        fallback: Option<TokenList>,
    },
}

impl TokenList {
    pub fn parse(source: &str) -> Result<Self, Diagnostics> {
        let mut input = Parser::new(source);
        Self::read(&mut input, true).map_err(|error| {
            let location = input.current_source_location();
            let mut diagnostics = Diagnostics::default();
            diagnostics.push(
                format!("invalid declaration token data: {error:?}"),
                Span::at(input.position().byte_index()),
                location.line + 1,
                location.column,
            );
            diagnostics
        })
    }

    #[doc(hidden)]
    pub fn from_parts(parts: Vec<Part>) -> Self {
        Self(parts.into())
    }

    #[doc(hidden)]
    pub fn parts(&self) -> &[Part] {
        &self.0
    }

    pub(crate) fn has_variables(&self) -> bool {
        self.0
            .iter()
            .any(|part| matches!(part, Part::Variable { .. }))
    }

    pub(crate) fn keyword(&self) -> Option<&'static str> {
        let [Part::Text { css, .. }] = self.parts() else {
            return None;
        };
        ["initial", "inherit", "unset", "revert", "revert-layer"]
            .into_iter()
            .find(|keyword| css.trim().eq_ignore_ascii_case(keyword))
    }

    pub(crate) fn references(&self, names: &mut Vec<CustomProperty>) {
        let mut stack = vec![self];
        while let Some(tokens) = stack.pop() {
            for part in tokens.parts() {
                if let Part::Variable { name, fallback } = part {
                    names.push(*name);
                    if let Some(fallback) = fallback {
                        stack.push(fallback);
                    }
                }
            }
        }
    }

    pub(crate) fn substituted(
        &self,
        custom: &ComputedCustomProperties,
        variables: &VariableSet,
    ) -> Result<Self, ()> {
        let mut output = Substitution::default();
        self.substitute(custom, variables, &mut output)?;
        let parts = if output.css.is_empty() {
            Vec::new()
        } else {
            vec![Part::Text {
                css: output.css,
                first: output.first,
                last: output.last,
            }]
        };
        Ok(Self::from_parts(parts))
    }

    pub(crate) fn read(
        input: &mut Parser<'_>,
        top: bool,
    ) -> Result<Self, ParseError<&'static str>> {
        let mut parts = Vec::new();
        while !input.is_exhausted() {
            let token = input.next_including_whitespace()?.clone();
            if token.is_parse_error()
                || (top && matches!(token, Token::Semicolon | Token::Delim('!')))
            {
                return Err(ParseError::custom("invalid declaration value token"));
            }
            if matches!(&token, Token::Function(name) if name.eq_ignore_ascii_case("var")) {
                let variable = input.parse_nested_block(|arguments| {
                    let name = arguments.expect_ident()?.to_string();
                    if !name.starts_with("--") || name == "--" {
                        return Err(ParseError::custom("expected a custom property name"));
                    }
                    let fallback = if arguments.try_parse(|input| input.expect_comma()).is_ok() {
                        Some(Self::read(arguments, true)?)
                    } else {
                        None
                    };
                    arguments.expect_exhausted()?;
                    Ok(Part::Variable {
                        name: CustomProperty::of(&name),
                        fallback,
                    })
                })?;
                parts.push(variable);
                continue;
            }
            let category = token.serialization_type();
            let mut css = String::new();
            token
                .to_css(&mut css)
                .map_err(|_| ParseError::custom("token serialization failed"))?;
            Self::push_text(&mut parts, &css, category, category);
            let closing = match token {
                Token::Function(_) | Token::ParenthesisBlock => Some(")"),
                Token::SquareBracketBlock => Some("]"),
                Token::CurlyBracketBlock => Some("}"),
                _ => None,
            };
            if let Some(closing) = closing {
                let nested = input.parse_nested_block(|input| Self::read(input, false))?;
                for part in nested.0.iter() {
                    match part {
                        Part::Text { css, first, last } => {
                            Self::push_text(&mut parts, css, *first, *last)
                        }
                        variable => parts.push(variable.clone()),
                    }
                }
                Self::push_text(
                    &mut parts,
                    closing,
                    TokenSerializationType::Other,
                    TokenSerializationType::Other,
                );
            }
        }
        Ok(Self(parts.into()))
    }

    fn push_text(
        parts: &mut Vec<Part>,
        css: &str,
        first: TokenSerializationType,
        last: TokenSerializationType,
    ) {
        if let Some(Part::Text {
            css: previous,
            last: previous_last,
            ..
        }) = parts.last_mut()
        {
            if previous_last.needs_separator_when_before(first) {
                previous.push_str("/**/");
            }
            previous.push_str(css);
            *previous_last = last;
        } else {
            parts.push(Part::Text {
                css: css.to_owned(),
                first,
                last,
            });
        }
    }

    fn substitute(
        &self,
        custom: &ComputedCustomProperties,
        variables: &VariableSet,
        output: &mut Substitution,
    ) -> Result<(), ()> {
        for part in self.0.iter() {
            match part {
                Part::Text { css, first, last } => output.push(css, *first, *last)?,
                Part::Variable { name, fallback } => {
                    if let Some(value) = custom.lookup(*name) {
                        if let Some(tokens) = value {
                            tokens.substitute(custom, variables, output)?;
                            continue;
                        }
                    } else if let Some(token) = variables.token(*name).filter(|token| match token {
                        TypedToken::Length(value) | TypedToken::Number(value) => value.is_finite(),
                        TypedToken::Colour(value) => [value.r, value.g, value.b, value.a]
                            .iter()
                            .all(|channel| channel.is_finite()),
                    }) {
                        let (css, category) = match token {
                            TypedToken::Length(value) => {
                                (format!("{value}px"), TokenSerializationType::Dimension)
                            }
                            TypedToken::Number(value) => {
                                (format!("{value}"), TokenSerializationType::Number)
                            }
                            TypedToken::Colour(value) => (
                                format!(
                                    "rgba({}, {}, {}, {})",
                                    value.r * 255.0,
                                    value.g * 255.0,
                                    value.b * 255.0,
                                    value.a
                                ),
                                TokenSerializationType::Function,
                            ),
                        };
                        let last = if category == TokenSerializationType::Function {
                            TokenSerializationType::Other
                        } else {
                            category
                        };
                        output.push(&css, category, last)?;
                        continue;
                    }
                    if let Some(fallback) = fallback {
                        fallback.substitute(custom, variables, output)?;
                    } else {
                        return Err(());
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Substitution {
    css: String,
    first: TokenSerializationType,
    last: TokenSerializationType,
}

impl Substitution {
    fn push(
        &mut self,
        css: &str,
        first: TokenSerializationType,
        last: TokenSerializationType,
    ) -> Result<(), ()> {
        if self.css.len().saturating_add(css.len()).saturating_add(4) > 2 * 1024 * 1024 {
            return Err(());
        }
        if css.is_empty() {
            return Ok(());
        }
        if self.css.is_empty() {
            self.first = first;
        }
        if self.last.needs_separator_when_before(first) {
            self.css.push_str("/**/");
        }
        self.css.push_str(css);
        self.last = last;
        Ok(())
    }
}

/// An entire authored value awaiting substitution and property-grammar parsing.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingDeclaration {
    id: DeclarationId,
    value: TokenList,
}

impl PendingDeclaration {
    pub fn new(id: DeclarationId, value: TokenList) -> Self {
        Self { id, value }
    }
    pub const fn id(&self) -> DeclarationId {
        self.id
    }
    pub fn value(&self) -> &TokenList {
        &self.value
    }

    pub(crate) fn resolve(
        &self,
        custom: &ComputedCustomProperties,
        variables: &VariableSet,
    ) -> Vec<Declaration> {
        let mut output = Substitution::default();
        if self
            .value
            .substitute(custom, variables, &mut output)
            .is_ok()
            && let Ok(declarations) = crate::parser::parse_substituted(self.id.name(), &output.css)
        {
            return declarations;
        }
        self.id.keyword("unset")
    }
}
