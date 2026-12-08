//! The text front end: `cssparser` tokens into the typed sheet IR.
//!
//! The parser is a lowering, not a second model. Every accepted construct lands
//! in the same [`StyleSheet`] the builder produces, so the three front ends —
//! builder, macro and runtime string — feed one cascade.
//!
//! The accepted subset is deliberately narrow: the properties in the typed
//! table, selectors over ids, classes, type names, pseudo-classes, descendant and
//! child combinators, `@media` with `and`-joined features, and pending `var()`
//! declarations. Unsupported constructs produce diagnostics except inside the
//! forgiving argument lists of `:is()` and `:where()`.

use core::fmt;

use crate::value::specified::{
    BoxShadow, Insets as LenInsets, LengthPercentage as Len, ShadowLayer, Size as SizeValue,
};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, DeclarationParser, Delimiter, ParseError,
    ParseErrorKind, Parser, ParserState, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser,
    StyleSheetParser, Token,
};
use cssparser_color::Color as CssColor;
use ui_core::text::{
    DecorationLines, Features, FontFeature, FontKerning, FontVariantCaps, FontVariantEastAsian,
    FontVariantLigatures, FontVariantNumeric, FontVariantPosition, TextDecorationStyle, Variations,
};
use ui_core::view::Role;
use ui_core::{Color, CursorShape, Easing, StepPosition};

use crate::diagnostics::{Diagnostic, Diagnostics, Span};
use crate::media::{ColorScheme, MediaCondition, MediaQuery};
use crate::property::{
    AspectRatio, BackgroundImage, BorderStyle, Declaration, FontVariantValue, PointerEvents,
    PropertyId, Visibility,
};
use crate::sheet::{
    Combinator, Compound, LayerName, Origin, PseudoClass, PseudoCompound, PseudoElement, Rule,
    Selector, SelectorFunction, SheetRule, StyleSheet,
};
use crate::symbol::Symbol;
use crate::transition::{
    EASE, Transition, TransitionEasings, TransitionEntry, TransitionList, TransitionProperties,
    TransitionTarget, TransitionTimes,
};
use crate::value::Value;

mod math;

/// Registered role names, read from `ui_core::view::Role`; an unknown role is a parse error.
const ROLES: &[&str] = &[
    Role::BUTTON.name(),
    Role::CHECKBOX.name(),
    Role::DIALOG.name(),
    Role::GROUP.name(),
    Role::HEADING.name(),
    Role::IMAGE.name(),
    Role::LABEL.name(),
    Role::LINK.name(),
    Role::LIST.name(),
    Role::LIST_ITEM.name(),
    Role::MENU.name(),
    Role::MENU_ITEM.name(),
    Role::NAVIGATION.name(),
    Role::PROGRESS.name(),
    Role::RADIO.name(),
    Role::SCROLL_REGION.name(),
    Role::SEPARATOR.name(),
    Role::SLIDER.name(),
    Role::STATUS.name(),
    Role::SWITCH.name(),
    Role::TAB.name(),
    Role::TAB_LIST.name(),
    Role::TEXTBOX.name(),
    Role::TOOLBAR.name(),
    Role::TOOLTIP.name(),
];

fn role_symbol(name: &str) -> Option<Symbol> {
    ROLES
        .iter()
        .any(|role| name.eq_ignore_ascii_case(role))
        .then(|| Symbol::of(name))
}

/// A parse result carrying a positioned failure.
type PResult<T> = Result<T, ParseError<Failure>>;

impl StyleSheet {
    /// Parse `source` strictly: the first unsupported construct is an error.
    pub fn parse(source: &str, origin: Origin) -> Result<Self, Diagnostics> {
        let (sheet, diagnostics) = parse_sheet(source, origin, ParseMode::Strict);
        if diagnostics.is_empty() {
            Ok(sheet)
        } else {
            Err(diagnostics)
        }
    }

    /// Parse `source`, keeping every rule and declaration that does parse.
    ///
    /// The returned diagnostics say what was dropped and where. This is the
    /// runtime and hot-reload mode; the macro uses the strict one.
    pub fn parse_lenient(source: &str, origin: Origin) -> (Self, Diagnostics) {
        parse_sheet(source, origin, ParseMode::Permissive)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParseMode {
    Strict,
    Permissive,
}

/// A parse failure: a message at a source position.
enum Failure {
    /// The tokens are valid somewhere else; rewind and let the caller decide.
    Rewind,
    At {
        message: String,
        span: Span,
        line: u32,
        column: u32,
    },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rewind => write!(f, "internal rewind"),
            Self::At { message, .. } => write!(f, "{message}"),
        }
    }
}

impl Failure {
    fn into_diagnostic(self) -> Diagnostic {
        match self {
            Self::At {
                message,
                span,
                line,
                column,
            } => Diagnostic {
                message,
                span,
                line,
                column,
            },
            Self::Rewind => Diagnostic {
                message: "internal rewind".to_owned(),
                span: Span::at(0),
                line: 1,
                column: 1,
            },
        }
    }

    /// A failure for an error that carries no position of its own.
    fn from_error(input: &Parser<'_>, error: ParseError<Self>) -> Self {
        match error.kind {
            ParseErrorKind::Custom(failure) => failure,
            ParseErrorKind::Basic(kind) => {
                let position = Position::of(input);
                position.into_failure(basic_message(&kind))
            }
        }
    }
}

fn basic_message(kind: &BasicParseErrorKind) -> &'static str {
    match kind {
        BasicParseErrorKind::UnexpectedToken => "unexpected token",
        BasicParseErrorKind::EndOfInput => "unexpected end of input",
        BasicParseErrorKind::AtRuleInvalid => "invalid at-rule",
        BasicParseErrorKind::AtRuleBodyInvalid => "invalid at-rule body",
        BasicParseErrorKind::QualifiedRuleInvalid => "invalid rule",
        BasicParseErrorKind::TooManyNestedBlocks => "too deeply nested",
    }
}

/// A point in the source a diagnostic points at.
#[derive(Clone, Copy)]
struct Position {
    byte: usize,
    line: u32,
    column: u32,
}

impl Position {
    fn of(input: &Parser<'_>) -> Self {
        let location = input.current_source_location();
        Self {
            byte: input.position().byte_index(),
            line: location.line + 1,
            column: location.column,
        }
    }

    fn into_failure(self, message: impl Into<String>) -> Failure {
        Failure::At {
            message: message.into(),
            span: Span::at(self.byte),
            line: self.line,
            column: self.column,
        }
    }

    fn failure(self, message: impl Into<String>) -> ParseError<Failure> {
        ParseError::custom(self.into_failure(message))
    }
}

fn rewind<T>() -> PResult<T> {
    Err(ParseError::custom(Failure::Rewind))
}

/// The position of the next token, past insignificant whitespace.
///
/// Value and declaration parsers point at the offending token, not at the space
/// before it; selector parsing skips whitespace itself because there it means a
/// combinator.
fn token_start(input: &mut Parser<'_>) -> Position {
    skip_whitespace(input);
    Position::of(input)
}

fn parse_sheet(source: &str, origin: Origin, mode: ParseMode) -> (StyleSheet, Diagnostics) {
    let mut parser = Parser::new(source);
    let mut sheet = StyleSheet::new(origin);
    let mut diagnostics = Diagnostics::default();
    if let Err(error) = parse_rules(&mut parser, &mut sheet.rules, &mut diagnostics, mode) {
        // Permissive mode reports and recovers inside `parse_rules`; only a strict
        // parse reaches here with an unreported failure.
        diagnostics
            .items
            .push(Failure::from_error(&parser, error).into_diagnostic());
    }
    (sheet, diagnostics)
}

/// Parse a list of rules into `sheet`.
///
/// In permissive mode a failed rule is reported and skipped from its start; in
/// strict mode the first failure aborts the whole sheet.
fn parse_rules(
    input: &mut Parser<'_>,
    rules: &mut Vec<SheetRule>,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
) -> PResult<()> {
    parse_rules_in(input, rules, diagnostics, mode, SelectorContext::TopLevel)
}

fn parse_rules_in(
    input: &mut Parser<'_>,
    rules: &mut Vec<SheetRule>,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
    context: SelectorContext,
) -> PResult<()> {
    if context != SelectorContext::TopLevel {
        return parse_style_body(input, rules, diagnostics, mode, context);
    }
    let mut parser = BlockParser {
        context,
        diagnostics,
        mode,
    };
    let mut body = StyleSheetParser::new(input, &mut parser);
    while let Some(item) = body.next() {
        match item {
            Ok(rule) => rules.push(rule),
            Err((error, _, _)) => {
                let failure = Failure::from_error(body.input, error);
                if mode == ParseMode::Strict {
                    return Err(ParseError::custom(failure));
                }
                body.parser
                    .diagnostics
                    .items
                    .push(failure.into_diagnostic());
            }
        }
    }
    Ok(())
}

fn parse_style_block(
    input: &mut Parser<'_>,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
    selectors: Vec<Selector>,
) -> PResult<SheetRule> {
    let mut nested = Vec::new();
    parse_style_body(
        input,
        &mut nested,
        diagnostics,
        mode,
        SelectorContext::Style,
    )?;
    let declarations = if matches!(nested.first(), Some(SheetRule::NestedDeclarations(_))) {
        match nested.remove(0) {
            SheetRule::NestedDeclarations(declarations) => declarations,
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    Ok(SheetRule::Style(Rule {
        selectors,
        declarations,
        rules: nested,
    }))
}

fn parse_style_body(
    input: &mut Parser<'_>,
    rules: &mut Vec<SheetRule>,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
    context: SelectorContext,
) -> PResult<()> {
    let mut declarations = Vec::new();
    let mut parser = BlockParser {
        context,
        diagnostics,
        mode,
    };
    let mut body = RuleBodyParser::new(input, &mut parser);
    while let Some(item) = body.next() {
        match item {
            Ok(SheetRule::NestedDeclarations(parsed)) => declarations.extend(parsed),
            Ok(rule) => {
                if !declarations.is_empty()
                    || (rules.is_empty() && context == SelectorContext::Style)
                {
                    rules.push(SheetRule::NestedDeclarations(std::mem::take(
                        &mut declarations,
                    )));
                }
                rules.push(rule);
            }
            Err((error, _, _)) => {
                let failure = Failure::from_error(body.input, error);
                if mode == ParseMode::Strict {
                    return Err(ParseError::custom(failure));
                }
                body.parser
                    .diagnostics
                    .items
                    .push(failure.into_diagnostic());
            }
        }
    }
    if !declarations.is_empty() {
        rules.push(SheetRule::NestedDeclarations(declarations));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectorContext {
    TopLevel,
    Style,
    Scope,
    Relative,
    Pseudo,
}

struct BlockParser<'a> {
    context: SelectorContext,
    diagnostics: &'a mut Diagnostics,
    mode: ParseMode,
}

enum AtPrelude {
    Layer(Vec<LayerName>),
    Media(MediaQuery),
    Scope(Vec<Selector>, Vec<Selector>),
    Role(Vec<Selector>),
}

impl<'i> DeclarationParser<'i> for BlockParser<'_> {
    type Declaration = SheetRule;
    type Error = Failure;

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _start: &ParserState,
    ) -> PResult<SheetRule> {
        parse_declaration_value(&name, input).map(SheetRule::NestedDeclarations)
    }
}

impl<'i> QualifiedRuleParser<'i> for BlockParser<'_> {
    type Prelude = Vec<Selector>;
    type QualifiedRule = SheetRule;
    type Error = Failure;

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> PResult<Self::Prelude> {
        parse_selector_list_in(input, None, self.context)
    }

    fn parse_block(
        &mut self,
        selectors: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> PResult<SheetRule> {
        parse_style_block(input, self.diagnostics, self.mode, selectors)
    }
}

impl<'i> AtRuleParser<'i> for BlockParser<'_> {
    type Prelude = AtPrelude;
    type AtRule = SheetRule;
    type Error = Failure;

    fn parse_prelude(&mut self, name: CowRcStr<'i>, input: &mut Parser<'i>) -> PResult<AtPrelude> {
        if let Some(role) = role_symbol(&name) {
            return parse_selector_list_in(input, Some(Compound::role(role)), self.context)
                .map(AtPrelude::Role);
        }
        match name.to_ascii_lowercase().as_str() {
            "layer" => {
                let names = if input.is_exhausted() {
                    Vec::new()
                } else {
                    input.parse_comma_separated(read_layer_name)?
                };
                Ok(AtPrelude::Layer(names))
            }
            "media" => parse_media_query(input).map(AtPrelude::Media),
            "scope" => {
                let (start, end) = parse_scope_prelude(input, self.context)?;
                Ok(AtPrelude::Scope(start, end))
            }
            _ => Err(Position::of(input).failure(format!("unsupported at-rule `@{name}`"))),
        }
    }

    fn rule_without_block(
        &mut self,
        prelude: AtPrelude,
        _start: &ParserState,
    ) -> Result<SheetRule, ()> {
        match prelude {
            AtPrelude::Layer(names) if !names.is_empty() => Ok(SheetRule::LayerStatement(names)),
            _ => Err(()),
        }
    }

    fn parse_block(
        &mut self,
        prelude: AtPrelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> PResult<SheetRule> {
        match prelude {
            AtPrelude::Role(selectors) => {
                parse_style_block(input, self.diagnostics, self.mode, selectors)
            }
            AtPrelude::Layer(names) if names.len() <= 1 => {
                let mut nested = Vec::new();
                parse_rules_in(
                    input,
                    &mut nested,
                    self.diagnostics,
                    self.mode,
                    self.context,
                )?;
                Ok(SheetRule::LayerBlock {
                    name: names.into_iter().next(),
                    rules: nested,
                })
            }
            AtPrelude::Layer(_) => {
                Err(Position::of(input).failure("expected one layer name for a block"))
            }
            AtPrelude::Media(condition) => {
                let mut rules = Vec::new();
                parse_rules_in(input, &mut rules, self.diagnostics, self.mode, self.context)?;
                Ok(SheetRule::Media { condition, rules })
            }
            AtPrelude::Scope(start, end) => {
                let mut rules = Vec::new();
                parse_rules_in(
                    input,
                    &mut rules,
                    self.diagnostics,
                    self.mode,
                    SelectorContext::Scope,
                )?;
                Ok(SheetRule::Scope { start, end, rules })
            }
        }
    }
}

impl<'i> RuleBodyItemParser<'i, SheetRule, Failure> for BlockParser<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        true
    }
}

/// Read `(<start>)? to (<end>)?` before an `@scope` block.
fn parse_scope_prelude(
    input: &mut Parser<'_>,
    context: SelectorContext,
) -> PResult<(Vec<crate::sheet::Selector>, Vec<crate::sheet::Selector>)> {
    skip_whitespace(input);
    if input.is_exhausted() {
        return Ok((Vec::new(), Vec::new()));
    }
    let start = if input
        .try_parse(|input| input.expect_parenthesis_block())
        .is_ok()
    {
        input.parse_nested_block(|inner| parse_scope_selectors(inner, context))?
    } else {
        Vec::new()
    };
    skip_whitespace(input);
    let end = if let Ok(keyword) = input.try_parse(expect_ident) {
        if !keyword.eq_ignore_ascii_case("to") {
            return Err(Position::of(input).failure("expected `to` before an `@scope` limit"));
        }
        skip_whitespace(input);
        input
            .expect_parenthesis_block()
            .map_err(|_| Position::of(input).failure("expected a scope limit selector list"))?;
        input.parse_nested_block(|inner| parse_scope_selectors(inner, SelectorContext::Scope))?
    } else {
        Vec::new()
    };
    Ok((start, end))
}

fn parse_scope_selectors(
    input: &mut Parser<'_>,
    context: SelectorContext,
) -> PResult<Vec<Selector>> {
    let selectors = parse_selector_list_in(input, None, context)?;
    if selectors
        .iter()
        .any(|selector| !selector.pseudo_path().is_empty())
    {
        return Err(Position::of(input).failure("scope bounds require element selectors"));
    }
    Ok(selectors)
}

pub(crate) fn parse_layer_name(source: &str) -> Result<LayerName, Diagnostics> {
    let mut input = Parser::new(source);
    input.parse_entirely(read_layer_name).map_err(|error| {
        let mut diagnostics = Diagnostics::default();
        diagnostics
            .items
            .push(Failure::from_error(&input, error).into_diagnostic());
        diagnostics
    })
}

fn read_layer_name(input: &mut Parser<'_>) -> PResult<LayerName> {
    let mut segments = Vec::new();
    skip_whitespace(input);
    loop {
        let start = Position::of(input);
        let name = match input.next_including_whitespace()? {
            Token::Ident(name) => name,
            _ => {
                return Err(
                    start.failure("expected a layer identifier without intervening whitespace")
                );
            }
        };
        if ["initial", "inherit", "unset", "revert", "revert-layer"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return Err(start.failure("CSS-wide keywords cannot name a layer"));
        }
        segments.push(Symbol::of(name));
        let state = input.state();
        match input.next_including_whitespace() {
            Ok(Token::Delim('.')) => {}
            _ => {
                input.reset(&state);
                break;
            }
        }
    }
    Ok(LayerName::from_segments(segments))
}

// ---------------------------------------------------------------- selectors

fn parse_selector_list_in(
    input: &mut Parser<'_>,
    mut first: Option<Compound>,
    context: SelectorContext,
) -> PResult<Vec<Selector>> {
    let mut selectors = Vec::new();
    loop {
        selectors.push(input.parse_until_before(Delimiter::Comma, |input| {
            parse_selector(input, first.take(), context, false)
        })?);
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(selectors);
        }
    }
}

/// One selector: compounds separated by whitespace (descendant) or `>` (child).
fn parse_selector(
    input: &mut Parser<'_>,
    first: Option<Compound>,
    context: SelectorContext,
    inside_has: bool,
) -> PResult<Selector> {
    let state = input.state();
    let (nesting, scope) = scan_nesting_syntax(input)?;
    input.reset(&state);
    let selector =
        parse_selector_body(input, first, context, inside_has)?.with_nesting_syntax(nesting);
    if context == SelectorContext::Pseudo && !selector.is_pseudo_condition() {
        return Err(Position::of(input)
            .failure("only user-action conditions may follow this pseudo-element"));
    }
    Ok(implicit_nesting(selector, context, scope))
}

fn scan_nesting_syntax(input: &mut Parser<'_>) -> PResult<(bool, bool)> {
    let mut nesting = false;
    let mut scope = false;
    let mut colon = false;
    while !input.is_exhausted() {
        match input.next()? {
            Token::Delim('&') => nesting = true,
            Token::Colon => {
                colon = true;
                continue;
            }
            Token::Ident(name) if colon && name.eq_ignore_ascii_case("scope") => scope = true,
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => {
                let (nested_nesting, nested_scope) =
                    input.parse_nested_block(scan_nesting_syntax)?;
                nesting |= nested_nesting;
                scope |= nested_scope;
            }
            _ => {}
        }
        colon = false;
    }
    Ok((nesting, scope))
}

fn parse_selector_body(
    input: &mut Parser<'_>,
    first: Option<Compound>,
    context: SelectorContext,
    inside_has: bool,
) -> PResult<Selector> {
    if first.is_none() {
        skip_whitespace(input);
    }
    let relative = if first.is_none() {
        input.try_parse(parse_combinator).ok()
    } else {
        None
    };
    if relative.is_some() && context == SelectorContext::TopLevel {
        return Err(Position::of(input).failure("relative selector requires a nesting parent"));
    }
    if first.is_none() {
        skip_whitespace(input);
    }
    let (compound, pseudos) = match first {
        Some(compound) => finish_compound(
            input,
            compound,
            inside_has,
            context == SelectorContext::Pseudo,
        )?,
        None => {
            skip_whitespace(input);
            parse_compound(input, inside_has, context == SelectorContext::Pseudo)?
        }
    };
    let mut selector = if context == SelectorContext::Relative {
        Selector::new(compound).relative_start(relative.unwrap_or(Combinator::Descendant))
    } else if let Some(combinator) = relative {
        if context != SelectorContext::TopLevel {
            Selector::new(Compound {
                nesting: 1,
                ..Compound::default()
            })
            .then(combinator, compound)
        } else {
            return Err(Position::of(input).failure("relative selector requires a nesting parent"));
        }
    } else {
        Selector::new(compound)
    };
    for pseudo in pseudos {
        selector = selector.with_pseudo(pseudo);
    }
    loop {
        let spaced = skip_whitespace(input);
        if input.is_exhausted() {
            return Ok(selector);
        }
        if !selector.pseudo_path().is_empty() {
            return Err(
                Position::of(input).failure("combinators cannot follow this pseudo-element")
            );
        }
        let start = Position::of(input);
        let token = match input.next_including_whitespace() {
            Ok(token) => token.clone(),
            // `is_exhausted` skipped whitespace, so this only happens at a delimiter.
            Err(_) => return Ok(selector),
        };
        match token {
            Token::Delim(delimiter @ ('>' | '+' | '~')) => {
                skip_whitespace(input);
                let combinator = match delimiter {
                    '>' => Combinator::Child,
                    '+' => Combinator::NextSibling,
                    _ => Combinator::LaterSibling,
                };
                let (compound, pseudos) =
                    parse_compound(input, inside_has, context == SelectorContext::Pseudo)?;
                selector = selector.then(combinator, compound);
                for pseudo in pseudos {
                    selector = selector.with_pseudo(pseudo);
                }
            }
            Token::Ident(_)
            | Token::AtKeyword(_)
            | Token::IDHash(_)
            | Token::Hash(_)
            | Token::Colon
            | Token::Delim('*')
            | Token::Delim('.')
            | Token::Delim('&')
                if spaced =>
            {
                let (compound, pseudos) = parse_compound_with_first(
                    input,
                    token,
                    inside_has,
                    context == SelectorContext::Pseudo,
                )?;
                selector = selector.then(Combinator::Descendant, compound);
                for pseudo in pseudos {
                    selector = selector.with_pseudo(pseudo);
                }
            }
            _ => return Err(start.failure("unexpected token in a selector")),
        }
    }
}

fn parse_combinator(input: &mut Parser<'_>) -> PResult<Combinator> {
    let position = Position::of(input);
    match input.next()? {
        Token::Delim('>') => Ok(Combinator::Child),
        Token::Delim('+') => Ok(Combinator::NextSibling),
        Token::Delim('~') => Ok(Combinator::LaterSibling),
        _ => Err(position.failure("expected a combinator")),
    }
}

fn implicit_nesting(selector: Selector, context: SelectorContext, scope: bool) -> Selector {
    if matches!(
        context,
        SelectorContext::TopLevel | SelectorContext::Relative | SelectorContext::Pseudo
    ) {
        return selector;
    }
    if selector.contains_nesting() || (context == SelectorContext::Scope && scope) {
        return selector;
    }
    let mut nested = Selector::new(Compound {
        nesting: 1,
        ..Compound::default()
    });
    for (combinator, compound) in selector.parts() {
        nested = nested.then(
            combinator.unwrap_or(Combinator::Descendant),
            compound.clone(),
        );
    }
    for pseudo in selector.pseudo_path() {
        nested = nested.with_pseudo(pseudo.clone());
    }
    nested.with_nesting_syntax(true)
}

fn skip_whitespace(input: &mut Parser<'_>) -> bool {
    let mut skipped = false;
    while input.try_parse(|input| input.expect_whitespace()).is_ok() {
        skipped = true;
    }
    skipped
}

fn parse_compound(
    input: &mut Parser<'_>,
    inside_has: bool,
    pseudo_context: bool,
) -> PResult<(Compound, Vec<PseudoCompound>)> {
    let start = Position::of(input);
    let token = match input.next_including_whitespace() {
        Ok(token) => token.clone(),
        Err(_) => return Err(start.failure("expected a selector")),
    };
    parse_compound_with_first(input, token, inside_has, pseudo_context)
}

fn parse_compound_with_first(
    input: &mut Parser<'_>,
    first: Token<'_>,
    inside_has: bool,
    pseudo_context: bool,
) -> PResult<(Compound, Vec<PseudoCompound>)> {
    let start = Position::of(input);
    let mut pseudos = Vec::new();
    let compound = match first {
        Token::Ident(name) => Compound::element(Symbol::of(&name)),
        Token::AtKeyword(name) => match role_symbol(&name) {
            Some(role) => Compound::role(role),
            None => return Err(start.failure(format!("unknown role `@{name}`"))),
        },
        Token::Delim('*') => Compound::universal(),
        Token::Delim('&') => Compound {
            nesting: 1,
            ..Compound::default()
        },
        Token::Delim('.') => {
            let name = expect_ident(input)?;
            Compound::class(Symbol::of(&name))
        }
        Token::IDHash(name) | Token::Hash(name) => Compound::id(Symbol::of(&name)),
        Token::Colon => match parse_pseudo(input, inside_has, pseudo_context)? {
            Step::Pseudo(pseudo) => Compound::new().pseudo(pseudo),
            Step::Function(function) => Compound {
                functions: vec![function],
                ..Compound::default()
            },
            Step::PseudoElement(kind) => {
                pseudos.push(PseudoCompound {
                    kind,
                    pseudos: Vec::new(),
                    functions: Vec::new(),
                });
                Compound::universal()
            }
            _ => return Err(start.failure("expected a pseudo-class")),
        },
        _ => return Err(start.failure("expected a selector")),
    };
    finish_compound_with_pseudos(input, compound, pseudos, inside_has, pseudo_context)
}

fn finish_compound(
    input: &mut Parser<'_>,
    compound: Compound,
    inside_has: bool,
    pseudo_context: bool,
) -> PResult<(Compound, Vec<PseudoCompound>)> {
    finish_compound_with_pseudos(input, compound, Vec::new(), inside_has, pseudo_context)
}

fn finish_compound_with_pseudos(
    input: &mut Parser<'_>,
    mut compound: Compound,
    mut pseudos: Vec<PseudoCompound>,
    inside_has: bool,
    pseudo_context: bool,
) -> PResult<(Compound, Vec<PseudoCompound>)> {
    loop {
        let step = input.try_parse(|input| {
            parse_simple_selector(input, inside_has, pseudo_context || !pseudos.is_empty())
        });
        match step {
            Ok(Step::PseudoElement(kind)) => {
                if pseudos.last().is_some_and(|previous| {
                    !matches!(
                        (previous.kind, kind),
                        (
                            PseudoElement::Before | PseudoElement::After,
                            PseudoElement::Marker
                        )
                    )
                }) {
                    return Err(
                        Position::of(input).failure("unsupported sub-pseudo-element combination")
                    );
                }
                pseudos.push(PseudoCompound {
                    kind,
                    pseudos: Vec::new(),
                    functions: Vec::new(),
                });
            }
            Ok(Step::Pseudo(pseudo)) if !pseudos.is_empty() => {
                if !pseudo.is_user_action() {
                    return Err(Position::of(input).failure(
                        "only user-action pseudo-classes may follow this pseudo-element",
                    ));
                }
                if let Some(target) = pseudos.last_mut() {
                    target.pseudos.push(pseudo);
                }
            }
            Ok(Step::Function(function)) if !pseudos.is_empty() => {
                if let Some(target) = pseudos.last_mut() {
                    target.functions.push(function);
                }
            }
            Ok(_) if !pseudos.is_empty() => {
                return Err(Position::of(input).failure("invalid condition after a pseudo-element"));
            }
            Ok(Step::Class(name)) => compound = compound.with_class(name),
            Ok(Step::Id(name)) => compound = compound.with_id(name),
            Ok(Step::Pseudo(pseudo)) => compound = compound.pseudo(pseudo),
            Ok(Step::Function(function)) => compound.functions.push(function),
            Ok(Step::Role(role)) => compound = compound.with_role(role),
            Ok(Step::Nesting) => {
                compound.nesting = compound
                    .nesting
                    .checked_add(1)
                    .ok_or_else(|| Position::of(input).failure("too many nesting selectors"))?;
            }
            Err(ParseError {
                kind: ParseErrorKind::Custom(Failure::Rewind),
            }) => return Ok((compound, pseudos)),
            Err(error) => return Err(error),
        }
    }
}

enum Step {
    Class(Symbol),
    Id(Symbol),
    Pseudo(PseudoClass),
    Function(SelectorFunction),
    Role(Symbol),
    Nesting,
    PseudoElement(PseudoElement),
}

/// One simple selector attached to the compound just parsed.
fn parse_simple_selector(
    input: &mut Parser<'_>,
    inside_has: bool,
    pseudo_context: bool,
) -> PResult<Step> {
    let token = match input.next_including_whitespace() {
        Ok(token) => token.clone(),
        Err(_) => return rewind(),
    };
    match token {
        Token::Delim('&') => Ok(Step::Nesting),
        Token::Delim('.') => {
            let name = expect_ident(input)?;
            Ok(Step::Class(Symbol::of(&name)))
        }
        Token::IDHash(name) | Token::Hash(name) => Ok(Step::Id(Symbol::of(&name))),
        Token::Colon => parse_pseudo(input, inside_has, pseudo_context),
        Token::AtKeyword(name) => match role_symbol(&name) {
            Some(role) => Ok(Step::Role(role)),
            None => Err(Position::of(input).failure(format!("unknown role `@{name}`"))),
        },
        _ => rewind(),
    }
}

/// The name after a single `:`; a second colon would name a pseudo-element.
fn parse_pseudo(input: &mut Parser<'_>, inside_has: bool, pseudo_context: bool) -> PResult<Step> {
    let start = Position::of(input);
    let name = match input.next_including_whitespace()? {
        Token::Ident(name) => name.to_ascii_lowercase(),
        Token::Function(name) => {
            let name = name.to_ascii_lowercase();
            if !matches!(name.as_str(), "is" | "where" | "not" | "has") {
                return Err(start.failure(format!("unsupported pseudo-class `:{name}()`")));
            }
            if name == "has" && inside_has {
                return Err(start.failure("`:has()` cannot be nested inside `:has()`"));
            }
            if name == "has" && pseudo_context {
                return Err(start.failure("`:has()` cannot follow this pseudo-element"));
            }
            let argument_context = if pseudo_context {
                SelectorContext::Pseudo
            } else {
                SelectorContext::TopLevel
            };
            let selectors = input.parse_nested_block(|inner| {
                if name == "has" {
                    inner.parse_comma_separated(|branch| {
                        parse_selector(branch, None, SelectorContext::Relative, true)
                    })
                } else if name == "not" {
                    inner.parse_comma_separated(|branch| {
                        parse_element_argument(branch, argument_context, inside_has)
                    })
                } else {
                    Ok(inner.parse_comma_separated_ignoring_errors(|branch| {
                        parse_element_argument(branch, argument_context, inside_has)
                    }))
                }
            })?;
            return Ok(Step::Function(match name.as_str() {
                "is" => SelectorFunction::Is(selectors),
                "where" => SelectorFunction::Where(selectors),
                "has" => SelectorFunction::Has(selectors),
                _ => SelectorFunction::Not(selectors),
            }));
        }
        Token::Colon => {
            if inside_has {
                return Err(start.failure("pseudo-elements are not allowed inside `:has()`"));
            }
            let name = expect_ident(input)?;
            let kind = match name.to_ascii_lowercase().as_str() {
                "before" => PseudoElement::Before,
                "after" => PseudoElement::After,
                "placeholder" => PseudoElement::Placeholder,
                "marker" => PseudoElement::Marker,
                _ => return Err(start.failure(format!("unsupported pseudo-element `::{name}`"))),
            };
            return Ok(Step::PseudoElement(kind));
        }
        _ => return Err(start.failure("expected a pseudo-class name")),
    };
    let pseudo = match name.as_str() {
        "hover" => PseudoClass::Hover,
        "active" => PseudoClass::Active,
        "focus" => PseudoClass::Focus,
        "focus-visible" => PseudoClass::FocusVisible,
        "disabled" => PseudoClass::Disabled,
        "read-only" => PseudoClass::ReadOnly,
        "read-write" => PseudoClass::ReadWrite,
        "invalid" => PseudoClass::Invalid,
        "checked" => PseudoClass::Checked,
        "selected" => PseudoClass::Selected,
        "indeterminate" => PseudoClass::Indeterminate,
        "placeholder-shown" => PseudoClass::PlaceholderShown,
        "first-child" => PseudoClass::FirstChild,
        "last-child" => PseudoClass::LastChild,
        "scope" => PseudoClass::Scope,
        _ => return Err(start.failure(format!("unsupported pseudo-class `:{name}`"))),
    };
    Ok(Step::Pseudo(pseudo))
}

fn parse_element_argument(
    input: &mut Parser<'_>,
    context: SelectorContext,
    inside_has: bool,
) -> PResult<Selector> {
    let selector = parse_selector(input, None, context, inside_has)?;
    if !selector.pseudo_path().is_empty() {
        return Err(Position::of(input)
            .failure("pseudo-elements are not allowed in this selector-list function"));
    }
    Ok(selector)
}

fn expect_ident(input: &mut Parser<'_>) -> PResult<String> {
    let start = token_start(input);
    input
        .expect_ident()
        .map(|name| name.as_ref().to_owned())
        .map_err(|_| start.failure("expected an identifier"))
}

// ------------------------------------------------------------- declarations

fn parse_declaration_value(name: &str, input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    let start = Position::of(input);
    let state = input.state();
    let tokens = crate::pending::TokenList::read(input, true)
        .map_err(|error| start.failure(format!("invalid declaration value: {error:?}")))?;
    let parsed = if name.starts_with("--") {
        if name == "--" {
            return Err(start.failure("expected a custom property name"));
        }
        if matches!(tokens.keyword(), Some("revert" | "revert-layer")) {
            return Err(start.failure("custom property revert keywords are not in the subset"));
        }
        vec![Declaration::Custom(
            crate::custom::CustomPropertyDeclaration::new(
                crate::symbol::CustomProperty::of(name),
                crate::custom::CustomPropertyValue::Tokens(tokens),
            ),
        )]
    } else if tokens.has_variables() {
        let id = crate::pending::DeclarationId::from_name(name)
            .ok_or_else(|| start.failure(format!("unsupported property `{name}`")))?;
        vec![Declaration::Pending(
            crate::pending::PendingDeclaration::new(id, tokens),
        )]
    } else {
        input.reset(&state);
        parse_authored_value(name, input)?
    };
    expect_exhausted(input, &format!("`{name}`"))?;
    Ok(parsed)
}

fn parse_authored_value(name: &str, value: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    match name.to_ascii_lowercase().as_str() {
        "border" => parse_border(value),
        "outline" => parse_outline(value),
        "flex" => parse_flex(value),
        "overflow" => parse_overflow_shorthand(value),
        "overscroll-behavior" => parse_overscroll_behavior_shorthand(value),
        "place-self" => parse_place_self(value),
        "text-decoration" => parse_text_decoration(value),
        _ => parse_property_value(name, value).map(|value| vec![value]),
    }
}

pub(crate) fn parse_substituted(name: &str, source: &str) -> Result<Vec<Declaration>, ()> {
    let mut input = Parser::new(source);
    if let Ok(keyword) = input.try_parse(|input| {
        let keyword = input.expect_ident()?.to_ascii_lowercase();
        input.expect_exhausted()?;
        Ok::<_, cssparser::BasicParseError>(keyword)
    }) && ["inherit", "initial", "unset"].contains(&keyword.as_str())
    {
        let id = crate::pending::DeclarationId::from_name(name).ok_or(())?;
        return Ok(id.keyword(&keyword));
    }
    input = Parser::new(source);
    let declarations = parse_authored_value(name, &mut input).map_err(|_| ())?;
    expect_exhausted(&mut input, name).map_err(|_| ())?;
    Ok(declarations)
}

fn parse_border(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    use crate::value::ColorValue;

    if let Ok(keyword) = input.try_parse(|input| {
        let keyword = expect_ident(input)?;
        if ["inherit", "initial", "unset"]
            .iter()
            .any(|known| keyword.eq_ignore_ascii_case(known))
        {
            Ok(keyword)
        } else {
            rewind()
        }
    }) {
        return Ok(match keyword.to_ascii_lowercase().as_str() {
            "inherit" => vec![
                Declaration::BorderWidth(Value::Inherit),
                Declaration::BorderStyle(Value::Inherit),
                Declaration::BorderColor(Value::Inherit),
            ],
            "initial" => vec![
                Declaration::BorderWidth(Value::Initial),
                Declaration::BorderStyle(Value::Initial),
                Declaration::BorderColor(Value::Initial),
            ],
            _ => vec![
                Declaration::BorderWidth(Value::Unset),
                Declaration::BorderStyle(Value::Unset),
                Declaration::BorderColor(Value::Unset),
            ],
        });
    }
    let mut width = None;
    let mut style = None;
    let mut colour = None;
    while !input.is_exhausted() {
        if width.is_none()
            && let Ok(value) = input.try_parse(parse_border_width)
        {
            width = Some(value);
        } else if style.is_none()
            && let Ok(value) = input.try_parse(parse_border_style)
        {
            style = Some(value);
        } else if colour.is_none()
            && let Ok(value) = input.try_parse(parse_color_value)
        {
            colour = Some(value);
        } else {
            return Err(token_start(input)
                .failure("expected one border width, `none` or `solid`, and a colour"));
        }
    }
    if width.is_none() && style.is_none() && colour.is_none() {
        return Err(token_start(input).failure("expected a border value"));
    }
    Ok(vec![
        Declaration::BorderWidth(
            width
                .unwrap_or_else(|| crate::property::BORDER_WIDTH.initial.into())
                .into(),
        ),
        Declaration::BorderStyle(style.unwrap_or_default().into()),
        Declaration::BorderColor(colour.unwrap_or(ColorValue::CurrentColor).into()),
    ])
}

fn parse_outline(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    use crate::value::ColorValue;

    if let Ok(keyword) = input.try_parse(|input| {
        let keyword = expect_ident(input)?;
        if ["inherit", "initial", "unset"]
            .iter()
            .any(|known| keyword.eq_ignore_ascii_case(known))
        {
            Ok(keyword)
        } else {
            rewind()
        }
    }) {
        return Ok(match keyword.to_ascii_lowercase().as_str() {
            "inherit" => vec![
                Declaration::OutlineWidth(Value::Inherit),
                Declaration::OutlineStyle(Value::Inherit),
                Declaration::OutlineColor(Value::Inherit),
            ],
            "initial" => vec![
                Declaration::OutlineWidth(Value::Initial),
                Declaration::OutlineStyle(Value::Initial),
                Declaration::OutlineColor(Value::Initial),
            ],
            _ => vec![
                Declaration::OutlineWidth(Value::Unset),
                Declaration::OutlineStyle(Value::Unset),
                Declaration::OutlineColor(Value::Unset),
            ],
        });
    }
    let mut width = None;
    let mut style = None;
    let mut colour = None;
    while !input.is_exhausted() {
        if width.is_none()
            && let Ok(value) = input.try_parse(parse_outline_width)
        {
            width = Some(value);
        } else if style.is_none()
            && let Ok(value) = input.try_parse(parse_outline_style)
        {
            style = Some(value);
        } else if colour.is_none()
            && let Ok(value) = input.try_parse(parse_color_value)
        {
            colour = Some(value);
        } else {
            return Err(token_start(input)
                .failure("expected one outline width, `none` or `solid`, and a colour"));
        }
    }
    if width.is_none() && style.is_none() && colour.is_none() {
        return Err(token_start(input).failure("expected an outline value"));
    }
    Ok(vec![
        Declaration::OutlineWidth(
            width
                .unwrap_or_else(|| crate::property::OUTLINE_WIDTH.initial.into())
                .into(),
        ),
        Declaration::OutlineStyle(style.unwrap_or_default().into()),
        Declaration::OutlineColor(colour.unwrap_or(ColorValue::CurrentColor).into()),
    ])
}

fn parse_overflow_shorthand(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    let first = parse_value(input, parse_overflow)?;
    if input.is_exhausted() {
        return Ok(vec![Declaration::Overflow(first)]);
    }
    let Value::Literal(first) = first else {
        return Err(token_start(input).failure("a CSS-wide keyword or variable must stand alone"));
    };
    let second = parse_overflow(input)?;
    Ok(vec![
        Declaration::OverflowX(first.into()),
        Declaration::OverflowY(second.into()),
    ])
}

fn parse_overscroll_behavior_shorthand(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    let first = parse_value(input, parse_overscroll_behavior)?;
    let second = if input.is_exhausted() {
        first.clone()
    } else if matches!(first, Value::Literal(_)) {
        parse_overscroll_behavior(input)?.into()
    } else {
        return Err(token_start(input).failure("a CSS-wide keyword must stand alone"));
    };
    Ok(vec![
        Declaration::OverscrollBehaviorX(first),
        Declaration::OverscrollBehaviorY(second),
    ])
}

fn parse_flex(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    use crate::value::GrowValue;

    if let Ok(keyword) = input.try_parse(|input| {
        let keyword = expect_ident(input)?;
        if ["inherit", "initial", "unset", "none", "auto"]
            .iter()
            .any(|known| keyword.eq_ignore_ascii_case(known))
        {
            Ok(keyword)
        } else {
            rewind()
        }
    }) {
        let declarations = match keyword.to_ascii_lowercase().as_str() {
            "inherit" => vec![
                Declaration::FlexGrow(Value::Inherit),
                Declaration::FlexShrink(Value::Inherit),
                Declaration::FlexBasis(Value::Inherit),
            ],
            "initial" => vec![
                Declaration::FlexGrow(Value::Initial),
                Declaration::FlexShrink(Value::Initial),
                Declaration::FlexBasis(Value::Initial),
            ],
            "unset" => vec![
                Declaration::FlexGrow(Value::Unset),
                Declaration::FlexShrink(Value::Unset),
                Declaration::FlexBasis(Value::Unset),
            ],
            "none" => vec![
                Declaration::FlexGrow(GrowValue::Never.into()),
                Declaration::FlexShrink(0.0.into()),
                Declaration::FlexBasis(SizeValue::Auto.into()),
            ],
            "auto" if input.is_exhausted() => vec![
                Declaration::FlexGrow(GrowValue::Weight(1.0).into()),
                Declaration::FlexShrink(1.0.into()),
                Declaration::FlexBasis(SizeValue::Auto.into()),
            ],
            "auto" => return parse_flex_components(input, Some(SizeValue::Auto)),
            _ => {
                return Err(token_start(input)
                    .failure("expected flex factors, a basis, `none` or a CSS-wide keyword"));
            }
        };
        return Ok(declarations);
    }
    parse_flex_components(input, None)
}

fn parse_flex_components(
    input: &mut Parser<'_>,
    mut basis: Option<SizeValue>,
) -> PResult<Vec<Declaration>> {
    use crate::value::GrowValue;

    let mut factors = Vec::new();
    while !input.is_exhausted() {
        if factors.is_empty()
            && let Ok(grow) = input.try_parse(parse_nonnegative_number)
        {
            factors.push(grow);
            if let Ok(shrink) = input.try_parse(parse_nonnegative_number) {
                factors.push(shrink);
            }
        } else if basis.is_none() {
            let start = token_start(input);
            let value = parse_size(input)?;
            if matches!(value, SizeValue::Length(Len::Px(value) | Len::Pct(value)) if value < 0.0) {
                return Err(start.failure("flex basis must be nonnegative"));
            }
            basis = Some(value);
        } else {
            return Err(
                token_start(input).failure("expected at most two flex factors and one basis")
            );
        }
    }
    if factors.is_empty() && basis.is_none() {
        return Err(token_start(input).failure("expected a flex value"));
    }
    Ok(vec![
        Declaration::FlexGrow(GrowValue::from(factors.first().copied().unwrap_or(1.0)).into()),
        Declaration::FlexShrink(factors.get(1).copied().unwrap_or(1.0).into()),
        Declaration::FlexBasis(basis.unwrap_or(SizeValue::Length(Len::Pct(0.0))).into()),
    ])
}

fn parse_nonnegative_number(input: &mut Parser<'_>) -> PResult<f32> {
    let start = token_start(input);
    let value = parse_number(input)?;
    if value < 0.0 {
        return Err(start.failure("expected a nonnegative number"));
    }
    Ok(value)
}

fn parse_property_value(name: &str, input: &mut Parser<'_>) -> PResult<Declaration> {
    match name.to_ascii_lowercase().as_str() {
        "background-color" => Ok(Declaration::BackgroundColor(parse_value(
            input,
            parse_color,
        )?)),
        "background-image" => Ok(Declaration::BackgroundImage(parse_value(
            input,
            parse_background_image,
        )?)),
        "color" => Ok(Declaration::Color(parse_value(input, parse_color)?)),
        "font-size" => Ok(Declaration::FontSize(parse_value(input, parse_font_size)?)),
        "font-weight" => Ok(Declaration::FontWeight(parse_value(
            input,
            parse_font_weight,
        )?)),
        "font-style" => Ok(Declaration::FontStyle(parse_value(
            input,
            parse_font_style,
        )?)),
        "font-family" => Ok(Declaration::FontFamily(parse_value(
            input,
            parse_font_family,
        )?)),
        "font-variation-settings" => Ok(Declaration::FontVariationSettings(parse_value(
            input,
            parse_font_variation_settings,
        )?)),
        "font-feature-settings" => Ok(Declaration::FontFeatureSettings(parse_value(
            input,
            parse_font_feature_settings,
        )?)),
        "font-kerning" => Ok(Declaration::FontKerning(parse_value(
            input,
            parse_font_kerning,
        )?)),
        "font-variant-ligatures" => Ok(Declaration::FontVariantLigatures(parse_value(
            input,
            parse_font_variant_ligatures,
        )?)),
        "font-variant-caps" => Ok(Declaration::FontVariantCaps(parse_value(
            input,
            parse_font_variant_caps,
        )?)),
        "font-variant-numeric" => Ok(Declaration::FontVariantNumeric(parse_value(
            input,
            parse_font_variant_numeric,
        )?)),
        "font-variant-east-asian" => Ok(Declaration::FontVariantEastAsian(parse_value(
            input,
            parse_font_variant_east_asian,
        )?)),
        "font-variant-position" => Ok(Declaration::FontVariantPosition(parse_value(
            input,
            parse_font_variant_position,
        )?)),
        "font-variant" => Ok(Declaration::FontVariant(parse_value(
            input,
            parse_font_variant,
        )?)),
        "letter-spacing" => Ok(Declaration::LetterSpacing(parse_value(
            input,
            parse_letter_spacing,
        )?)),
        "word-spacing" => Ok(Declaration::WordSpacing(parse_value(
            input,
            parse_word_spacing,
        )?)),
        "line-height" => Ok(Declaration::LineHeight(parse_value(
            input,
            parse_line_height,
        )?)),
        "text-align" => Ok(Declaration::TextAlign(parse_value(
            input,
            parse_text_align,
        )?)),
        "text-indent" => Ok(Declaration::TextIndent(parse_value(
            input,
            parse_text_indent,
        )?)),
        "line-clamp" => Ok(Declaration::LineClamp(parse_value(
            input,
            parse_line_clamp,
        )?)),
        "white-space" => Ok(Declaration::WhiteSpace(parse_value(
            input,
            parse_white_space,
        )?)),
        "overflow-wrap" | "word-wrap" => Ok(Declaration::OverflowWrap(parse_value(
            input,
            parse_overflow_wrap,
        )?)),
        "text-decoration-line" => Ok(Declaration::TextDecorationLine(parse_value(
            input,
            parse_decoration_lines,
        )?)),
        "text-decoration-style" => Ok(Declaration::TextDecorationStyle(parse_value(
            input,
            parse_decoration_style,
        )?)),
        "text-decoration" => Ok(Declaration::TextDecoration(parse_value(
            input,
            parse_decoration_lines,
        )?)),
        "border-radius" => Ok(Declaration::BorderRadius(parse_value(
            input,
            parse_corners,
        )?)),
        "border-width" => Ok(Declaration::BorderWidth(parse_value(
            input,
            parse_border_width,
        )?)),
        "border-style" => Ok(Declaration::BorderStyle(parse_value(
            input,
            parse_border_style,
        )?)),
        "border-color" => Ok(Declaration::BorderColor(parse_value(
            input,
            parse_color_value,
        )?)),
        "outline-width" => Ok(Declaration::OutlineWidth(parse_value(
            input,
            parse_outline_width,
        )?)),
        "outline-style" => Ok(Declaration::OutlineStyle(parse_value(
            input,
            parse_outline_style,
        )?)),
        "outline-color" => Ok(Declaration::OutlineColor(parse_value(
            input,
            parse_color_value,
        )?)),
        "outline-offset" => Ok(Declaration::OutlineOffset(parse_value(
            input,
            parse_specified_length,
        )?)),
        "interpolate-size" => Ok(Declaration::InterpolateSize(parse_value(input, |input| {
            let start = token_start(input);
            let name = expect_ident(input)?;
            match name.to_ascii_lowercase().as_str() {
                "numeric-only" => Ok(ui_core::layout::transition::InterpolateSize::NumericOnly),
                "allow-keywords" => Ok(ui_core::layout::transition::InterpolateSize::AllowKeywords),
                _ => Err(start.failure("expected numeric-only or allow-keywords")),
            }
        })?)),
        "aspect-ratio" => Ok(Declaration::AspectRatio(parse_value(
            input,
            parse_aspect_ratio,
        )?)),
        "box-shadow" => Ok(Declaration::BoxShadow(parse_value(
            input,
            parse_box_shadow,
        )?)),
        "opacity" => Ok(Declaration::Opacity(parse_value(input, parse_number)?)),
        "visibility" => Ok(Declaration::Visibility(parse_value(
            input,
            parse_visibility,
        )?)),
        "transform" => Ok(Declaration::Transform(parse_value(input, parse_transform)?)),
        "transform-origin" => Ok(Declaration::TransformOrigin(parse_value(
            input,
            parse_transform_origin,
        )?)),
        "padding" => Ok(Declaration::Padding(parse_value(input, parse_insets)?)),
        "margin" => Ok(Declaration::Margin(parse_value(
            input,
            parse_margin_insets,
        )?)),
        "inset" => Ok(Declaration::Inset(parse_value(input, parse_inset_insets)?)),
        "top" => Ok(Declaration::Top(parse_value(input, parse_margin_len)?)),
        "right" => Ok(Declaration::Right(parse_value(input, parse_margin_len)?)),
        "bottom" => Ok(Declaration::Bottom(parse_value(input, parse_margin_len)?)),
        "left" => Ok(Declaration::Left(parse_value(input, parse_margin_len)?)),
        "box-sizing" => Ok(Declaration::BoxSizing(parse_value(input, |input| {
            let start = token_start(input);
            match expect_ident(input)?.to_ascii_lowercase().as_str() {
                "content-box" => Ok(ui_core::layout::BoxSizing::ContentBox),
                "border-box" => Ok(ui_core::layout::BoxSizing::BorderBox),
                other => Err(start.failure(format!("unknown box-sizing `{other}`"))),
            }
        })?)),
        "position" => Ok(Declaration::Position(parse_value(input, parse_position)?)),
        "z-index" => Ok(Declaration::ZIndex(parse_value(input, parse_z_index)?)),
        "overflow" => Ok(Declaration::Overflow(parse_value(input, parse_overflow)?)),
        "overflow-x" => Ok(Declaration::OverflowX(parse_value(input, parse_overflow)?)),
        "overflow-y" => Ok(Declaration::OverflowY(parse_value(input, parse_overflow)?)),
        "scroll-behavior" => Ok(Declaration::ScrollBehavior(parse_value(input, |input| {
            let start = token_start(input);
            match expect_ident(input)?.to_ascii_lowercase().as_str() {
                "auto" => Ok(crate::property::ScrollBehaviorValue::Auto),
                "smooth" => Ok(crate::property::ScrollBehaviorValue::Smooth),
                other => Err(start.failure(format!("unknown scroll-behavior `{other}`"))),
            }
        })?)),
        "overscroll-behavior-x" => Ok(Declaration::OverscrollBehaviorX(parse_value(
            input,
            parse_overscroll_behavior,
        )?)),
        "overscroll-behavior-y" => Ok(Declaration::OverscrollBehaviorY(parse_value(
            input,
            parse_overscroll_behavior,
        )?)),
        "gap" => Ok(Declaration::Gap(parse_value(input, parse_gap)?)),
        "row-gap" => Ok(Declaration::RowGap(parse_value(
            input,
            parse_specified_length,
        )?)),
        "column-gap" => Ok(Declaration::ColumnGap(parse_value(
            input,
            parse_specified_length,
        )?)),
        "justify-content" => Ok(Declaration::JustifyContent(parse_value(
            input,
            parse_justify_content,
        )?)),
        "align-items" => Ok(Declaration::AlignItems(parse_value(
            input,
            parse_align_items,
        )?)),
        "align-self" => Ok(Declaration::AlignSelf(parse_value(
            input,
            parse_align_self,
        )?)),
        "justify-self" => Ok(Declaration::JustifySelf(parse_value(
            input,
            parse_align_self,
        )?)),
        "flex-grow" => Ok(Declaration::FlexGrow(parse_value(input, |input| {
            parse_number(input).map(crate::value::GrowValue::from)
        })?)),
        "flex-basis" => Ok(Declaration::FlexBasis(parse_value(input, parse_size)?)),
        "flex-shrink" => Ok(Declaration::FlexShrink(parse_value(input, |input| {
            parse_number(input).map(|value| value.max(0.0))
        })?)),
        "width" => Ok(Declaration::Width(parse_value(input, parse_size)?)),
        "height" => Ok(Declaration::Height(parse_value(input, parse_size)?)),
        "min-width" => Ok(Declaration::MinWidth(parse_value(input, parse_len)?)),
        "min-height" => Ok(Declaration::MinHeight(parse_value(input, parse_len)?)),
        "max-width" => Ok(Declaration::MaxWidth(parse_value(input, parse_max_len)?)),
        "max-height" => Ok(Declaration::MaxHeight(parse_value(input, parse_max_len)?)),
        "cursor" => Ok(Declaration::Cursor(parse_value(input, parse_cursor)?)),
        "pointer-events" => Ok(Declaration::PointerEvents(parse_value(
            input,
            parse_pointer,
        )?)),
        "transition-property" => Ok(Declaration::TransitionProperty(parse_value(
            input,
            parse_transition_properties,
        )?)),
        "transition-duration" => Ok(Declaration::TransitionDuration(parse_value(
            input,
            parse_transition_times,
        )?)),
        "transition-timing-function" => Ok(Declaration::TransitionTimingFunction(parse_value(
            input,
            parse_transition_easings,
        )?)),
        "transition-delay" => Ok(Declaration::TransitionDelay(parse_value(
            input,
            parse_transition_times,
        )?)),
        "transition" => Ok(Declaration::Transition(parse_transition_list(input)?)),
        other => Err(token_start(input).failure(format!("unsupported property `{other}`"))),
    }
}

fn expect_exhausted(input: &mut Parser<'_>, what: &str) -> PResult<()> {
    let start = token_start(input);
    match input.expect_exhausted() {
        Ok(()) => Ok(()),
        Err(_) => Err(start.failure(format!("unexpected trailing input in {what}"))),
    }
}

/// A substituted literal or one of the three cascade keywords.
fn parse_value<T>(
    input: &mut Parser<'_>,
    literal: fn(&mut Parser<'_>) -> PResult<T>,
) -> PResult<Value<T>> {
    match input.try_parse(parse_keyword) {
        Ok(value) => Ok(value),
        Err(ParseError {
            kind: ParseErrorKind::Custom(Failure::Rewind),
        }) => literal(input).map(Value::Literal),
        Err(error) => Err(error),
    }
}

fn parse_keyword<T>(input: &mut Parser<'_>) -> PResult<Value<T>> {
    let token = match input.next() {
        Ok(token) => token.clone(),
        Err(_) => return rewind(),
    };
    match token {
        Token::Ident(name) => match name.to_ascii_lowercase().as_str() {
            "inherit" => Ok(Value::Inherit),
            "initial" => Ok(Value::Initial),
            "unset" => Ok(Value::Unset),
            _ => rewind(),
        },
        _ => rewind(),
    }
}

fn parse_color(input: &mut Parser<'_>) -> PResult<Color> {
    let start = token_start(input);
    let color = CssColor::parse(input).map_err(|_| start.failure("expected a colour"))?;
    match color {
        CssColor::Rgba(rgba) => Ok(Color::rgba(
            f32::from(rgba.red) / 255.0,
            f32::from(rgba.green) / 255.0,
            f32::from(rgba.blue) / 255.0,
            rgba.alpha.clamp(0.0, 1.0),
        )),
        CssColor::Hsl(hsl) => {
            let (red, green, blue) = cssparser_color::hsl_to_rgb(
                hsl.hue.unwrap_or(0.0) / 360.0,
                hsl.saturation.unwrap_or(0.0),
                hsl.lightness.unwrap_or(0.0),
            );
            Ok(Color::rgba(red, green, blue, hsl.alpha.unwrap_or(0.0)))
        }
        CssColor::Hwb(hwb) => {
            let (red, green, blue) = cssparser_color::hwb_to_rgb(
                hwb.hue.unwrap_or(0.0) / 360.0,
                hwb.whiteness.unwrap_or(0.0),
                hwb.blackness.unwrap_or(0.0),
            );
            Ok(Color::rgba(red, green, blue, hwb.alpha.unwrap_or(0.0)))
        }
        CssColor::CurrentColor => Err(start.failure("`currentColor` is not in the subset")),
        _ => {
            Err(start.failure("only hex, rgb(), hsl(), hwb() and named colours are in the subset"))
        }
    }
}

fn parse_border_width(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    parse_stroke_width(input, "border")
}

fn parse_outline_width(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    parse_stroke_width(input, "outline")
}

/// `auto` or `width / height`; both factors must be positive.
fn parse_aspect_ratio(input: &mut Parser<'_>) -> PResult<AspectRatio> {
    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("auto"))
        .is_ok()
    {
        return Ok(AspectRatio::AUTO);
    }
    let width = parse_number(input)?;
    let ratio = if input.try_parse(|input| input.expect_delim('/')).is_ok() {
        let height = parse_number(input)?;
        if height <= 0.0 {
            return Err(start.failure("aspect-ratio height must be positive"));
        }
        width / height
    } else {
        width
    };
    if ratio <= 0.0 {
        return Err(start.failure("aspect-ratio must be positive"));
    }
    Ok(AspectRatio::new(ratio))
}

fn parse_stroke_width(
    input: &mut Parser<'_>,
    property: &str,
) -> PResult<crate::value::specified::Length> {
    if let Ok(width) = input.try_parse(|input| {
        let start = token_start(input);
        match expect_ident(input)?.to_ascii_lowercase().as_str() {
            "thin" => Ok(1.0),
            "medium" => Ok(3.0),
            "thick" => Ok(5.0),
            _ => Err(start.failure("expected `thin`, `medium` or `thick`")),
        }
    }) {
        return Ok(width.into());
    }
    let start = token_start(input);
    let width = parse_specified_length(input)?;
    if matches!(width.as_length_percentage(), Len::Px(value) | Len::Em(value) | Len::Rem(value) if *value < 0.0)
    {
        return Err(start.failure(format!("{property} width cannot be negative")));
    }
    Ok(width)
}

fn parse_color_value(input: &mut Parser<'_>) -> PResult<crate::value::ColorValue> {
    if input
        .try_parse(|input| input.expect_ident_matching("currentcolor"))
        .is_ok()
    {
        return Ok(crate::value::ColorValue::CurrentColor);
    }
    parse_color(input).map(crate::value::ColorValue::Absolute)
}

fn parse_background_image(input: &mut Parser<'_>) -> PResult<BackgroundImage> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(BackgroundImage::None);
    }
    let start = token_start(input);
    match input.next() {
        Ok(Token::Function(name)) if name.eq_ignore_ascii_case("linear-gradient") => {
            input.parse_nested_block(|input| parse_linear_gradient(input, start))
        }
        Ok(Token::Function(name)) => Err(start.failure(format!(
            "`{name}()` is not in the subset; only `linear-gradient()` is"
        ))),
        _ => Err(start.failure("expected `none` or `linear-gradient()`")),
    }
}

/// `[to <side>,] <colour>, <colour>`; omitted direction is `to bottom`.
fn parse_linear_gradient(input: &mut Parser<'_>, start: Position) -> PResult<BackgroundImage> {
    let direction = input
        .try_parse(|input| input.expect_ident_matching("to"))
        .is_ok();
    let (axis, reverse) = if direction {
        let direction = expect_ident(input)?.to_ascii_lowercase();
        let (axis, reverse) = match direction.as_str() {
            "bottom" => (ui_core::render::draw::GradientAxis::Vertical, false),
            "top" => (ui_core::render::draw::GradientAxis::Vertical, true),
            "right" => (ui_core::render::draw::GradientAxis::Horizontal, false),
            "left" => (ui_core::render::draw::GradientAxis::Horizontal, true),
            _ => {
                return Err(start.failure(format!(
                    "`to {direction}` is not in the subset; use `to top`, `to right`, \
                     `to bottom` or `to left`"
                )));
            }
        };
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Err(start.failure(
                "expected a comma after the gradient direction; diagonal directions are not \
                 in the subset; use `to top`, `to right`, `to bottom` or `to left`",
            ));
        }
        (axis, reverse)
    } else {
        (ui_core::render::draw::GradientAxis::Vertical, false)
    };
    let from = parse_color(input)?;
    if input.try_parse(|input| input.expect_comma()).is_err() {
        return Err(start.failure("a linear gradient needs two colours"));
    }
    let to = parse_color(input)?;
    expect_exhausted(input, "`linear-gradient()`")?;
    Ok(if reverse {
        BackgroundImage::linear(to, from, axis)
    } else {
        BackgroundImage::linear(from, to, axis)
    })
}

fn parse_border_style(input: &mut Parser<'_>) -> PResult<BorderStyle> {
    parse_stroke_style(input, "border-style", true)
}

fn parse_outline_style(input: &mut Parser<'_>) -> PResult<BorderStyle> {
    parse_stroke_style(input, "outline-style", true)
}

fn parse_stroke_style(
    input: &mut Parser<'_>,
    property: &str,
    patterns: bool,
) -> PResult<BorderStyle> {
    let start = token_start(input);
    match input.next() {
        Ok(Token::Ident(name)) if name.eq_ignore_ascii_case("none") => Ok(BorderStyle::None),
        Ok(Token::Ident(name)) if name.eq_ignore_ascii_case("solid") => Ok(BorderStyle::Solid),
        Ok(Token::Ident(name)) if patterns && name.eq_ignore_ascii_case("dashed") => {
            Ok(BorderStyle::Dashed)
        }
        Ok(Token::Ident(name)) if patterns && name.eq_ignore_ascii_case("dotted") => {
            Ok(BorderStyle::Dotted)
        }
        Ok(Token::Ident(name)) => Err(start.failure(format!(
            "`{property}: {name}` is not in the subset; only {} are",
            if patterns {
                "`none`, `solid`, `dashed` and `dotted`"
            } else {
                "`none` and `solid`"
            }
        ))),
        _ => Err(start.failure(if patterns {
            "expected `none`, `solid`, `dashed` or `dotted`"
        } else {
            "expected `none` or `solid`"
        })),
    }
}

fn parse_box_shadow(input: &mut Parser<'_>) -> PResult<BoxShadow> {
    let layers = input.parse_comma_separated(parse_shadow_layer)?;
    if layers.len() == 1 {
        return layers
            .into_iter()
            .next()
            .ok_or_else(|| token_start(input).failure("expected a shadow"));
    }
    let mut result = Vec::new();
    for layer in layers {
        match layer {
            BoxShadow::Shadow(layer) => result.push(layer),
            _ => return Err(token_start(input).failure("`none` cannot appear in a shadow list")),
        }
    }
    Ok(BoxShadow::Layers(result))
}

fn parse_shadow_layer(input: &mut Parser<'_>) -> PResult<BoxShadow> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        expect_exhausted(input, "`box-shadow: none`")?;
        return Ok(BoxShadow::None);
    }

    let start = token_start(input);
    let mut lengths = Vec::new();
    let mut colour = None;
    let mut colour_stated = false;
    let mut inset = false;
    while !input.is_exhausted() {
        if input
            .try_parse(|input| input.expect_ident_matching("inset"))
            .is_ok()
        {
            if inset {
                return Err(start.failure("`inset` may appear only once"));
            }
            inset = true;
            continue;
        }
        let parsed_colour = if input
            .try_parse(|input| input.expect_ident_matching("currentcolor"))
            .is_ok()
        {
            Some(None)
        } else {
            input.try_parse(parse_color).ok().map(Some)
        };
        if let Some(value) = parsed_colour {
            if colour_stated {
                return Err(start.failure("a shadow has one colour"));
            }
            colour = value;
            colour_stated = true;
            continue;
        }
        if let Ok(value) = input.try_parse(parse_specified_length) {
            if !lengths.is_empty() {
                return Err(start.failure("shadow lengths must form one group"));
            }
            lengths.push(value);
            while lengths.len() < 4 {
                match input.try_parse(parse_specified_length) {
                    Ok(value) => lengths.push(value),
                    Err(_) => break,
                }
            }
            continue;
        }
        return Err(start.failure("expected a length, a colour or `inset`"));
    }

    let [dx, dy, rest @ ..] = lengths.as_slice() else {
        return Err(start.failure("a shadow needs at least a horizontal and a vertical offset"));
    };
    let blur = rest
        .first()
        .cloned()
        .unwrap_or_else(|| crate::value::specified::Length::px(0.0));
    if specified_length_is_negative(&blur) {
        return Err(start.failure("`box-shadow` blur cannot be negative"));
    }
    Ok(BoxShadow::Shadow(ShadowLayer {
        dx: dx.clone(),
        dy: dy.clone(),
        blur,
        spread: rest
            .get(1)
            .cloned()
            .unwrap_or_else(|| crate::value::specified::Length::px(0.0)),
        colour,
        inset,
    }))
}

fn specified_length_is_negative(length: &crate::value::specified::Length) -> bool {
    matches!(
        length.as_length_percentage(),
        Len::Px(value) | Len::Em(value) | Len::Rem(value) if *value < 0.0
    )
}

fn parse_decoration_lines(input: &mut Parser<'_>) -> PResult<DecorationLines> {
    let mut lines = DecorationLines::NONE;
    let mut none = false;
    let mut saw = false;
    while !input.is_exhausted() {
        let start = token_start(input);
        let token = input
            .next()
            .map_err(|_| start.failure("expected a text-decoration-line keyword"))?;
        match token {
            Token::Ident(name) if name.eq_ignore_ascii_case("none") => {
                none = true;
                saw = true;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("underline") => {
                lines.underline = true;
                saw = true;
            }
            Token::Ident(name) if name.eq_ignore_ascii_case("line-through") => {
                lines.line_through = true;
                saw = true;
            }
            Token::Ident(name) => {
                return Err(start.failure(format!(
                    "`text-decoration-line: {name}` is not in the subset; use `none`, `underline` or `line-through`"
                )));
            }
            _ => return Err(start.failure("expected a text-decoration-line keyword")),
        }
    }
    if !saw {
        return Err(token_start(input).failure("expected a text-decoration-line keyword"));
    }
    if none && (lines.underline || lines.line_through) {
        return Err(token_start(input).failure("`none` cannot be combined with a decoration line"));
    }
    Ok(lines)
}

fn parse_decoration_style(input: &mut Parser<'_>) -> PResult<TextDecorationStyle> {
    let start = token_start(input);
    match expect_ident(input)?.to_ascii_lowercase().as_str() {
        "solid" => Ok(TextDecorationStyle::Solid),
        "double" => Ok(TextDecorationStyle::Double),
        "dotted" => Ok(TextDecorationStyle::Dotted),
        "dashed" => Ok(TextDecorationStyle::Dashed),
        "wavy" => Ok(TextDecorationStyle::Wavy),
        _ => Err(start.failure("expected solid, double, dotted, dashed or wavy")),
    }
}

fn parse_text_decoration(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    if let Ok(keyword) = input.try_parse(|input| {
        let name = expect_ident(input)?.to_ascii_lowercase();
        match name.as_str() {
            "inherit" => Ok("inherit"),
            "initial" => Ok("initial"),
            "unset" => Ok("unset"),
            _ => rewind(),
        }
    }) {
        return Ok(crate::pending::DeclarationId::Shorthand(
            crate::pending::ShorthandId::TextDecoration,
        )
        .keyword(keyword));
    }
    let mut lines = DecorationLines::NONE;
    let mut saw_lines = false;
    let mut none = false;
    let mut style = None;
    while !input.is_exhausted() {
        if style.is_none()
            && let Ok(value) = input.try_parse(parse_decoration_style)
        {
            style = Some(value);
            continue;
        }
        let start = token_start(input);
        let name = expect_ident(input)?;
        match name.to_ascii_lowercase().as_str() {
            "none" if !saw_lines => none = true,
            "underline" if !none && !lines.underline => lines.underline = true,
            "line-through" if !none && !lines.line_through => lines.line_through = true,
            _ => {
                return Err(start.failure(if none || name.eq_ignore_ascii_case("none") {
                    "`none` cannot be combined with a decoration line"
                } else {
                    "duplicate or incompatible text-decoration component"
                }));
            }
        }
        if none && saw_lines {
            return Err(start.failure("`none` cannot be combined with a decoration line"));
        }
        saw_lines = true;
    }
    if !saw_lines && style.is_none() {
        return Err(token_start(input).failure("expected a text-decoration value"));
    }
    Ok(vec![
        Declaration::TextDecorationLine(lines.into()),
        Declaration::TextDecorationStyle(style.unwrap_or_default().into()),
    ])
}

fn parse_number(input: &mut Parser<'_>) -> PResult<f32> {
    let start = token_start(input);
    if let Some(value) = math::parse(input)? {
        return match value {
            math::Numeric::Number(value) => Ok(value),
            _ => Err(start.failure("expected a number-valued math expression")),
        };
    }
    match input.next() {
        Ok(Token::Number { value, .. }) => Ok(*value),
        _ => Err(start.failure("expected a number")),
    }
}

fn parse_length(input: &mut Parser<'_>) -> PResult<f32> {
    let start = token_start(input);
    if let Some(value) = math::parse(input)? {
        return match value {
            math::Numeric::Px(value) => Ok(value),
            _ => Err(start.failure("expected a px-valued math expression")),
        };
    }
    match input.next() {
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("px") => Ok(*value),
        Ok(Token::Dimension { unit, .. }) => {
            Err(start.failure(format!("unit `{unit}` is not in the subset; use px")))
        }
        // Only a bare zero is a length without a unit.
        Ok(Token::Number { value, .. }) if *value == 0.0 => Ok(0.0),
        Ok(Token::Percentage { .. }) => Err(start.failure("percentages are not a px length")),
        _ => Err(start.failure("expected a length in px")),
    }
}

/// A padding edge: a pixel length or a percentage of the containing block's width.
fn parse_len(input: &mut Parser<'_>) -> PResult<Len> {
    let start = token_start(input);
    if let Some(value) = math::parse(input)? {
        return match value {
            math::Numeric::Px(value) => Ok(Len::Px(value)),
            math::Numeric::Percentage(value) => Ok(Len::Pct(value)),
            math::Numeric::LengthPercentage(value) => Ok(value),
            math::Numeric::Em(value) => Ok(Len::Em(value)),
            math::Numeric::Rem(value) => Ok(Len::Rem(value)),
            math::Numeric::Number(_) => {
                Err(start.failure("expected a length-valued math expression"))
            }
        };
    }
    match input.next() {
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("px") => {
            Ok(Len::Px(*value))
        }
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("em") => {
            Ok(Len::Em(*value))
        }
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("rem") => {
            Ok(Len::Rem(*value))
        }
        Ok(Token::Dimension { unit, .. }) => Err(start.failure(format!(
            "unit `{unit}` is not in the subset; use px, em, rem or %"
        ))),
        Ok(Token::Percentage { unit_value, .. }) => Ok(Len::Pct(unit_value * 100.0)),
        // Only a bare zero is a length without a unit.
        Ok(Token::Number { value, .. }) if *value == 0.0 => Ok(Len::Px(0.0)),
        _ => Err(start.failure("expected a length in px, em, rem or percent")),
    }
}

fn parse_transform(input: &mut Parser<'_>) -> PResult<crate::value::specified::TransformList> {
    use crate::value::specified::{TransformList, TransformOperation};
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(TransformList::default());
    }
    let mut operations = Vec::new();
    while !input.is_exhausted() {
        let start = token_start(input);
        let name = match input.next() {
            Ok(Token::Function(name)) => name.to_ascii_lowercase(),
            _ => return Err(start.failure("expected a transform function or none")),
        };
        let operation = input.parse_nested_block(|input| {
            let operation = match name.as_str() {
                "translate" => {
                    let x = parse_len(input)?;
                    let y = if input.try_parse(|input| input.expect_comma()).is_ok() {
                        parse_len(input)?
                    } else {
                        Len::Px(0.0)
                    };
                    TransformOperation::Translate { x, y }
                }
                "translatex" => TransformOperation::Translate {
                    x: parse_len(input)?,
                    y: Len::Px(0.0),
                },
                "translatey" => TransformOperation::Translate {
                    x: Len::Px(0.0),
                    y: parse_len(input)?,
                },
                "scale" => {
                    let x = parse_number(input)?;
                    let y = if input.try_parse(|input| input.expect_comma()).is_ok() {
                        parse_number(input)?
                    } else {
                        x
                    };
                    if !x.is_finite() || !y.is_finite() {
                        return Err(start.failure("scale must be finite"));
                    }
                    TransformOperation::Scale { x, y }
                }
                "scalex" => {
                    let x = parse_number(input)?;
                    if !x.is_finite() {
                        return Err(start.failure("scale must be finite"));
                    }
                    TransformOperation::Scale { x, y: 1.0 }
                }
                "scaley" => {
                    let y = parse_number(input)?;
                    if !y.is_finite() {
                        return Err(start.failure("scale must be finite"));
                    }
                    TransformOperation::Scale { x: 1.0, y }
                }
                "rotate" | "rotatez" => TransformOperation::Rotate(parse_angle(input)?),
                _ => {
                    return Err(
                        start.failure(format!("transform `{name}` is outside the affine subset"))
                    );
                }
            };
            input.expect_exhausted()?;
            Ok(operation)
        })?;
        operations.push(operation);
    }
    if operations.is_empty() {
        return Err(token_start(input).failure("expected a transform function or none"));
    }
    Ok(TransformList::new(operations))
}

fn parse_angle(input: &mut Parser<'_>) -> PResult<crate::value::specified::Angle> {
    use crate::value::specified::{Angle, AngleUnit};
    let start = token_start(input);
    match input.next() {
        Ok(Token::Dimension { value, unit, .. }) => {
            let unit = match unit.to_ascii_lowercase().as_str() {
                "deg" => AngleUnit::Degrees,
                "rad" => AngleUnit::Radians,
                "grad" => AngleUnit::Gradians,
                "turn" => AngleUnit::Turns,
                other => {
                    return Err(start.failure(format!("angle unit `{other}` is not in the subset")));
                }
            };
            if !value.is_finite() {
                return Err(start.failure("angle must be finite"));
            }
            Ok(Angle {
                value: *value,
                unit,
            })
        }
        Ok(Token::Number { value: 0.0, .. }) => Err(start.failure("rotate requires an angle unit")),
        _ => Err(start.failure("expected an angle")),
    }
}

fn parse_transform_origin(
    input: &mut Parser<'_>,
) -> PResult<crate::value::specified::TransformOrigin> {
    use crate::value::specified::TransformOrigin;
    let start = token_start(input);
    let mut components = Vec::new();
    while !input.is_exhausted() {
        if components.len() == 2 {
            return Err(start.failure("only two-dimensional transform-origin is supported"));
        }
        let component = if let Ok(keyword) = input.try_parse(expect_ident) {
            match keyword.to_ascii_lowercase().as_str() {
                "left" => (Some(false), Len::Pct(0.0)),
                "right" => (Some(false), Len::Pct(100.0)),
                "top" => (Some(true), Len::Pct(0.0)),
                "bottom" => (Some(true), Len::Pct(100.0)),
                "center" => (None, Len::Pct(50.0)),
                _ => return Err(start.failure("unknown transform-origin keyword")),
            }
        } else {
            (None, parse_len(input)?)
        };
        components.push(component);
    }
    match components.as_slice() {
        [(Some(true), vertical)] => Ok(TransformOrigin {
            x: Len::Pct(50.0),
            y: vertical.clone(),
        }),
        [(_, horizontal)] => Ok(TransformOrigin {
            x: horizontal.clone(),
            y: Len::Pct(50.0),
        }),
        [(Some(true), vertical), (axis, horizontal)] if *axis != Some(true) => {
            Ok(TransformOrigin {
                x: horizontal.clone(),
                y: vertical.clone(),
            })
        }
        [(axis, vertical), (Some(false), horizontal)] if *axis != Some(false) => {
            Ok(TransformOrigin {
                x: horizontal.clone(),
                y: vertical.clone(),
            })
        }
        [(left_axis, horizontal), (right_axis, vertical)]
            if *left_axis != Some(true) && *right_axis != Some(false) =>
        {
            Ok(TransformOrigin {
                x: horizontal.clone(),
                y: vertical.clone(),
            })
        }
        _ => Err(start.failure("expected horizontal and vertical transform-origin components")),
    }
}

fn parse_specified_length(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    let start = token_start(input);
    parse_len(input)?
        .try_into()
        .map_err(|_| start.failure("expected a length without percentages"))
}

fn parse_insets(input: &mut Parser<'_>) -> PResult<LenInsets> {
    parse_box_lengths(input, "padding", parse_len)
}

fn parse_margin_insets(input: &mut Parser<'_>) -> PResult<LenInsets> {
    parse_box_lengths(input, "margin", parse_margin_len)
}

fn parse_inset_insets(input: &mut Parser<'_>) -> PResult<LenInsets> {
    parse_box_lengths(input, "inset", parse_margin_len)
}

/// The four CSS positioning schemes; `sticky` is not in the subset.
fn parse_position(input: &mut Parser<'_>) -> PResult<ui_core::layout::Position> {
    let start = token_start(input);
    let ident = expect_ident(input)?;
    match ident.to_ascii_lowercase().as_str() {
        "static" => Ok(ui_core::layout::Position::Static),
        "relative" => Ok(ui_core::layout::Position::Relative),
        "absolute" => Ok(ui_core::layout::Position::Absolute),
        "fixed" => Ok(ui_core::layout::Position::Fixed),
        "sticky" => Err(start.failure("`sticky` is not in the subset")),
        other => Err(start.failure(format!("unknown position `{other}`"))),
    }
}

/// `auto | <integer>`; the engine's unpainted order is 0, the same as auto.
fn parse_z_index(input: &mut Parser<'_>) -> PResult<i32> {
    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("auto"))
        .is_ok()
    {
        return Ok(0);
    }
    let value = parse_number(input)?;
    if value.fract() != 0.0 || value < i32::MIN as f32 || value > i32::MAX as f32 {
        return Err(start.failure("`z-index` needs an integer"));
    }
    Ok(value as i32)
}

fn parse_overflow(input: &mut Parser<'_>) -> PResult<crate::property::OverflowValue> {
    use crate::property::OverflowValue;
    let start = token_start(input);
    let ident = expect_ident(input)?;
    match ident.to_ascii_lowercase().as_str() {
        "visible" => Ok(OverflowValue::Visible),
        "hidden" => Ok(OverflowValue::Hidden),
        "clip" => Ok(OverflowValue::Clip),
        "scroll" => Ok(OverflowValue::Scroll),
        "auto" => Ok(OverflowValue::Auto),
        other => Err(start.failure(format!("unknown overflow `{other}`"))),
    }
}

fn parse_overscroll_behavior(
    input: &mut Parser<'_>,
) -> PResult<ui_core::input::scroll::OverscrollBehavior> {
    use ui_core::input::scroll::OverscrollBehavior;
    let start = token_start(input);
    match expect_ident(input)?.to_ascii_lowercase().as_str() {
        "auto" => Ok(OverscrollBehavior::Auto),
        "contain" => Ok(OverscrollBehavior::Contain),
        "none" => Ok(OverscrollBehavior::None),
        other => Err(start.failure(format!("unknown overscroll-behavior `{other}`"))),
    }
}

/// `auto | fit-content | <length-percentage>`.
fn parse_size(input: &mut Parser<'_>) -> PResult<SizeValue> {
    if input
        .try_parse(|input| input.expect_ident_matching("auto"))
        .is_ok()
    {
        return Ok(SizeValue::Auto);
    }
    if input
        .try_parse(|input| input.expect_ident_matching("fit-content"))
        .is_ok()
    {
        return Ok(SizeValue::FitContent);
    }
    Ok(SizeValue::Length(parse_len(input)?))
}

/// `none | <length-percentage>`, where `none` is the engine's unbounded `Auto`.
fn parse_max_len(input: &mut Parser<'_>) -> PResult<Len> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        Ok(Len::Auto)
    } else {
        parse_len(input)
    }
}

/// `auto` is meaningful only on an out-of-flow margin; padding rejects it.
fn parse_margin_len(input: &mut Parser<'_>) -> PResult<Len> {
    if input
        .try_parse(|input| input.expect_ident_matching("auto"))
        .is_ok()
    {
        Ok(Len::Auto)
    } else {
        parse_len(input)
    }
}

fn parse_box_lengths(
    input: &mut Parser<'_>,
    property: &str,
    edge: fn(&mut Parser<'_>) -> PResult<Len>,
) -> PResult<LenInsets> {
    let lengths = parse_lengths_len(input, 4, property, edge)?;
    Ok(match lengths.as_slice() {
        [all] => LenInsets::new(all.clone(), all.clone(), all.clone(), all.clone()),
        [vertical, horizontal] => LenInsets::new(
            horizontal.clone(),
            vertical.clone(),
            horizontal.clone(),
            vertical.clone(),
        ),
        [top, horizontal, bottom] => LenInsets::new(
            horizontal.clone(),
            top.clone(),
            horizontal.clone(),
            bottom.clone(),
        ),
        [top, right, bottom, left] => {
            LenInsets::new(left.clone(), top.clone(), right.clone(), bottom.clone())
        }
        _ => unreachable!("parse_specified_lengths bounds the count"),
    })
}

fn parse_corners(input: &mut Parser<'_>) -> PResult<crate::value::specified::Corners> {
    use crate::value::specified::Corners;

    let lengths = parse_specified_lengths(input, 4, "border-radius")?;
    Ok(match lengths.as_slice() {
        [all] => Corners::all(all.clone()),
        [first, second] => Corners {
            tl: first.clone(),
            tr: second.clone(),
            br: first.clone(),
            bl: second.clone(),
        },
        [first, second, third] => Corners {
            tl: first.clone(),
            tr: second.clone(),
            br: third.clone(),
            bl: second.clone(),
        },
        [tl, tr, br, bl] => Corners {
            tl: tl.clone(),
            tr: tr.clone(),
            br: br.clone(),
            bl: bl.clone(),
        },
        _ => unreachable!("parse_lengths bounds the count"),
    })
}

fn parse_specified_lengths(
    input: &mut Parser<'_>,
    max: usize,
    property: &str,
) -> PResult<Vec<crate::value::specified::Length>> {
    let start = token_start(input);
    let mut lengths = Vec::new();
    while !input.is_exhausted() {
        let value = parse_specified_length(input)?;
        if matches!(
            value.as_length_percentage(),
            Len::Px(value) | Len::Em(value) | Len::Rem(value) if *value < 0.0
        ) {
            return Err(start.failure(format!("`{property}` cannot be negative")));
        }
        lengths.push(value);
        if lengths.len() == max {
            break;
        }
    }
    if lengths.is_empty() {
        return Err(start.failure(format!("`{property}` needs one to {max} lengths")));
    }
    Ok(lengths)
}

/// One to `max` box edges, stopping at the first token that is not one.
fn parse_lengths_len(
    input: &mut Parser<'_>,
    max: usize,
    property: &str,
    edge: fn(&mut Parser<'_>) -> PResult<Len>,
) -> PResult<Vec<Len>> {
    let start = token_start(input);
    let mut lengths = Vec::new();
    while !input.is_exhausted() {
        lengths.push(edge(input)?);
        if lengths.len() == max {
            break;
        }
    }
    match lengths.len() {
        0 => Err(start.failure(format!("`{property}` needs a length"))),
        _ => Ok(lengths),
    }
}

fn parse_font_size(input: &mut Parser<'_>) -> PResult<Len> {
    let start = token_start(input);
    let size = parse_len(input)?;
    if matches!(size, Len::Px(value) | Len::Pct(value) | Len::Em(value) | Len::Rem(value) if value < 0.0)
    {
        return Err(start.failure("`font-size` cannot be negative"));
    }
    Ok(size)
}

fn parse_font_weight(input: &mut Parser<'_>) -> PResult<ui_core::text::Weight> {
    use ui_core::text::Weight;

    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        return Ok(Weight::REGULAR);
    }
    if input
        .try_parse(|input| input.expect_ident_matching("bold"))
        .is_ok()
    {
        return Ok(Weight::BOLD);
    }
    let value = parse_number(input)?;
    if !(1.0..=1000.0).contains(&value) {
        return Err(start.failure("`font-weight` must be between 1 and 1000"));
    }
    Ok(Weight(value.round() as u16))
}

fn parse_font_style(input: &mut Parser<'_>) -> PResult<ui_core::text::FontStyle> {
    use ui_core::text::FontStyle;

    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "normal" => Ok(FontStyle::Normal),
        "italic" => Ok(FontStyle::Italic),
        "oblique" => Err(start.failure("`font-style: oblique` is not in the subset")),
        other => Err(start.failure(format!("unknown font-style `{other}`"))),
    }
}

fn parse_font_kerning(input: &mut Parser<'_>) -> PResult<FontKerning> {
    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "auto" => Ok(FontKerning::Auto),
        "normal" => Ok(FontKerning::Normal),
        "none" => Ok(FontKerning::None),
        other => Err(start.failure(format!("unknown font-kerning `{other}`"))),
    }
}

/// One keyword from any `font-variant-*` grammar, before the caller decides whether
/// its property accepts it.
enum VariantKeyword {
    Ligatures(FontVariantLigatures),
    Caps(FontVariantCaps),
    Numeric(FontVariantNumeric),
    EastAsian(FontVariantEastAsian),
    Position(FontVariantPosition),
}

fn variant_keyword(name: &str) -> Option<VariantKeyword> {
    Some(match name {
        "common-ligatures" => VariantKeyword::Ligatures(FontVariantLigatures::COMMON_LIGATURES),
        "no-common-ligatures" => {
            VariantKeyword::Ligatures(FontVariantLigatures::NO_COMMON_LIGATURES)
        }
        "discretionary-ligatures" => {
            VariantKeyword::Ligatures(FontVariantLigatures::DISCRETIONARY_LIGATURES)
        }
        "no-discretionary-ligatures" => {
            VariantKeyword::Ligatures(FontVariantLigatures::NO_DISCRETIONARY_LIGATURES)
        }
        "historical-ligatures" => {
            VariantKeyword::Ligatures(FontVariantLigatures::HISTORICAL_LIGATURES)
        }
        "no-historical-ligatures" => {
            VariantKeyword::Ligatures(FontVariantLigatures::NO_HISTORICAL_LIGATURES)
        }
        "contextual" => VariantKeyword::Ligatures(FontVariantLigatures::CONTEXTUAL),
        "no-contextual" => VariantKeyword::Ligatures(FontVariantLigatures::NO_CONTEXTUAL),
        "small-caps" => VariantKeyword::Caps(FontVariantCaps::SmallCaps),
        "all-small-caps" => VariantKeyword::Caps(FontVariantCaps::AllSmallCaps),
        "petite-caps" => VariantKeyword::Caps(FontVariantCaps::PetiteCaps),
        "all-petite-caps" => VariantKeyword::Caps(FontVariantCaps::AllPetiteCaps),
        "unicase" => VariantKeyword::Caps(FontVariantCaps::Unicase),
        "titling-caps" => VariantKeyword::Caps(FontVariantCaps::TitlingCaps),
        "lining-nums" => VariantKeyword::Numeric(FontVariantNumeric::LINING_NUMS),
        "oldstyle-nums" => VariantKeyword::Numeric(FontVariantNumeric::OLDSTYLE_NUMS),
        "proportional-nums" => VariantKeyword::Numeric(FontVariantNumeric::PROPORTIONAL_NUMS),
        "tabular-nums" => VariantKeyword::Numeric(FontVariantNumeric::TABULAR_NUMS),
        "diagonal-fractions" => VariantKeyword::Numeric(FontVariantNumeric::DIAGONAL_FRACTIONS),
        "stacked-fractions" => VariantKeyword::Numeric(FontVariantNumeric::STACKED_FRACTIONS),
        "ordinal" => VariantKeyword::Numeric(FontVariantNumeric::ORDINAL),
        "slashed-zero" => VariantKeyword::Numeric(FontVariantNumeric::SLASHED_ZERO),
        "jis78" => VariantKeyword::EastAsian(FontVariantEastAsian::JIS78),
        "jis83" => VariantKeyword::EastAsian(FontVariantEastAsian::JIS83),
        "jis90" => VariantKeyword::EastAsian(FontVariantEastAsian::JIS90),
        "jis04" => VariantKeyword::EastAsian(FontVariantEastAsian::JIS04),
        "simplified" => VariantKeyword::EastAsian(FontVariantEastAsian::SIMPLIFIED),
        "traditional" => VariantKeyword::EastAsian(FontVariantEastAsian::TRADITIONAL),
        "full-width" => VariantKeyword::EastAsian(FontVariantEastAsian::FULL_WIDTH),
        "proportional-width" => VariantKeyword::EastAsian(FontVariantEastAsian::PROPORTIONAL_WIDTH),
        "ruby" => VariantKeyword::EastAsian(FontVariantEastAsian::RUBY),
        "sub" => VariantKeyword::Position(FontVariantPosition::Sub),
        "super" => VariantKeyword::Position(FontVariantPosition::Super),
        _ => return None,
    })
}

fn parse_font_variant_ligatures(input: &mut Parser<'_>) -> PResult<FontVariantLigatures> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant-ligatures: normal`")?;
        return Ok(FontVariantLigatures::NORMAL);
    }
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant-ligatures: none`")?;
        return Ok(FontVariantLigatures::NONE);
    }
    let mut value = FontVariantLigatures::NORMAL;
    let mut any = false;
    while !input.is_exhausted() {
        let start = token_start(input);
        let name = expect_ident(input)?.to_ascii_lowercase();
        let Some(VariantKeyword::Ligatures(keyword)) = variant_keyword(&name) else {
            return Err(start.failure(format!("`font-variant-ligatures` does not accept `{name}`")));
        };
        if value.conflicts(keyword) {
            return Err(
                start.failure("`font-variant-ligatures` states both sides of one ligature group")
            );
        }
        value = value.with(keyword);
        any = true;
    }
    if !any {
        return Err(token_start(input).failure("expected a `font-variant-ligatures` value"));
    }
    Ok(value)
}

fn parse_font_variant_caps(input: &mut Parser<'_>) -> PResult<FontVariantCaps> {
    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    let caps = match name.as_str() {
        "normal" => FontVariantCaps::Normal,
        "small-caps" => FontVariantCaps::SmallCaps,
        "all-small-caps" => FontVariantCaps::AllSmallCaps,
        "petite-caps" => FontVariantCaps::PetiteCaps,
        "all-petite-caps" => FontVariantCaps::AllPetiteCaps,
        "unicase" => FontVariantCaps::Unicase,
        "titling-caps" => FontVariantCaps::TitlingCaps,
        other => {
            return Err(start.failure(format!("unknown font-variant-caps value `{other}`")));
        }
    };
    expect_exhausted(input, "`font-variant-caps`")?;
    Ok(caps)
}

fn parse_font_variant_numeric(input: &mut Parser<'_>) -> PResult<FontVariantNumeric> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant-numeric: normal`")?;
        return Ok(FontVariantNumeric::NORMAL);
    }
    let mut value = FontVariantNumeric::NORMAL;
    let mut any = false;
    while !input.is_exhausted() {
        let start = token_start(input);
        let name = expect_ident(input)?.to_ascii_lowercase();
        let Some(VariantKeyword::Numeric(keyword)) = variant_keyword(&name) else {
            return Err(start.failure(format!("`font-variant-numeric` does not accept `{name}`")));
        };
        if value.conflicts(keyword) {
            return Err(
                start.failure("`font-variant-numeric` states both sides of one numeric group")
            );
        }
        value = value.with(keyword);
        any = true;
    }
    if !any {
        return Err(token_start(input).failure("expected a `font-variant-numeric` value"));
    }
    Ok(value)
}

fn parse_font_variant_east_asian(input: &mut Parser<'_>) -> PResult<FontVariantEastAsian> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant-east-asian: normal`")?;
        return Ok(FontVariantEastAsian::NORMAL);
    }
    let mut value = FontVariantEastAsian::NORMAL;
    let mut any = false;
    while !input.is_exhausted() {
        let start = token_start(input);
        let name = expect_ident(input)?.to_ascii_lowercase();
        let Some(VariantKeyword::EastAsian(keyword)) = variant_keyword(&name) else {
            return Err(start.failure(format!(
                "`font-variant-east-asian` does not accept `{name}`"
            )));
        };
        if value.conflicts(keyword) {
            return Err(start
                .failure("`font-variant-east-asian` states both sides of one east-asian group"));
        }
        value = value.with(keyword);
        any = true;
    }
    if !any {
        return Err(token_start(input).failure("expected a `font-variant-east-asian` value"));
    }
    Ok(value)
}

fn parse_font_variant_position(input: &mut Parser<'_>) -> PResult<FontVariantPosition> {
    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    let position = match name.as_str() {
        "normal" => FontVariantPosition::Normal,
        "sub" => FontVariantPosition::Sub,
        "super" => FontVariantPosition::Super,
        other => {
            return Err(start.failure(format!("unknown font-variant-position value `{other}`")));
        }
    };
    expect_exhausted(input, "`font-variant-position`")?;
    Ok(position)
}

fn parse_font_variant(input: &mut Parser<'_>) -> PResult<FontVariantValue> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant: normal`")?;
        return Ok(FontVariantValue::NORMAL);
    }
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variant: none`")?;
        return Ok(FontVariantValue::NONE);
    }

    let mut value = FontVariantValue::NORMAL;
    let mut caps: Option<FontVariantCaps> = None;
    let mut position: Option<FontVariantPosition> = None;
    let mut any = false;
    while !input.is_exhausted() {
        let start = token_start(input);
        let name = expect_ident(input)?.to_ascii_lowercase();
        let Some(keyword) = variant_keyword(&name) else {
            return Err(start.failure(format!(
                "`font-variant` does not accept `{name}`; `normal` and `none` stand alone"
            )));
        };
        match keyword {
            VariantKeyword::Ligatures(keyword) => {
                if value.ligatures.conflicts(keyword) {
                    return Err(
                        start.failure("`font-variant` states both sides of one ligature group")
                    );
                }
                value.ligatures = value.ligatures.with(keyword);
            }
            VariantKeyword::Caps(keyword) => {
                if caps.is_some_and(|existing| existing != keyword) {
                    return Err(start.failure("`font-variant` states two capitalisation keywords"));
                }
                caps = Some(keyword);
            }
            VariantKeyword::Numeric(keyword) => {
                if value.numeric.conflicts(keyword) {
                    return Err(
                        start.failure("`font-variant` states both sides of one numeric group")
                    );
                }
                value.numeric = value.numeric.with(keyword);
            }
            VariantKeyword::EastAsian(keyword) => {
                if value.east_asian.conflicts(keyword) {
                    return Err(
                        start.failure("`font-variant` states both sides of one east-asian group")
                    );
                }
                value.east_asian = value.east_asian.with(keyword);
            }
            VariantKeyword::Position(keyword) => {
                if position.is_some_and(|existing| existing != keyword) {
                    return Err(start.failure("`font-variant` states two position keywords"));
                }
                position = Some(keyword);
            }
        }
        any = true;
    }
    if !any {
        return Err(token_start(input).failure("expected a `font-variant` value"));
    }
    if let Some(caps) = caps {
        value.caps = caps;
    }
    if let Some(position) = position {
        value.position = position;
    }
    Ok(value)
}

fn parse_font_family(input: &mut Parser<'_>) -> PResult<ui_core::text::GenericFamily> {
    use ui_core::text::GenericFamily;

    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "sans-serif" => Ok(GenericFamily::SansSerif),
        "serif" => Ok(GenericFamily::Serif),
        "monospace" => Ok(GenericFamily::Monospace),
        "system-ui" => Ok(GenericFamily::SystemUi),
        _ => Err(start.failure(
            "only generic font families are in v1: sans-serif, serif, monospace, system-ui",
        )),
    }
}

fn parse_font_variation_settings(input: &mut Parser<'_>) -> PResult<Variations> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-variation-settings: normal`")?;
        return Ok(Variations::NONE);
    }
    let mut variations = Variations::NONE;
    loop {
        let tag_start = token_start(input);
        let tag = parse_opentype_tag(input)?;
        let value = parse_number(input)?;
        variations = match &tag {
            b"opsz" => variations.optical_size(value),
            b"FILL" => variations.fill(value),
            b"GRAD" => variations.grade(value),
            b"wght" => {
                return Err(tag_start
                    .failure("`font-variation-settings` does not set `wght` in this subset; use `font-weight`"));
            }
            _ => {
                return Err(tag_start.failure(format!(
                    "font axis `{}` is not in the subset; use `opsz`, `FILL` or `GRAD`",
                    String::from_utf8_lossy(&tag)
                )));
            }
        };
        if input.try_parse(|input| input.expect_comma()).is_err() {
            break;
        }
    }
    expect_exhausted(input, "`font-variation-settings`")?;
    Ok(variations)
}

fn parse_font_feature_settings(input: &mut Parser<'_>) -> PResult<Features> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        expect_exhausted(input, "`font-feature-settings: normal`")?;
        return Ok(Features::NONE);
    }
    let mut features: Vec<FontFeature> = Vec::new();
    loop {
        let tag = parse_opentype_tag(input)?;
        let value = input.try_parse(parse_feature_value).unwrap_or(1);
        match features.iter_mut().find(|existing| existing.tag == tag) {
            Some(existing) => existing.value = value,
            None => features.push(FontFeature::new(tag, value)),
        }
        if input.try_parse(|input| input.expect_comma()).is_err() {
            break;
        }
    }
    expect_exhausted(input, "`font-feature-settings`")?;
    Ok(Features::from_vec(features))
}

fn parse_feature_value(input: &mut Parser<'_>) -> PResult<u32> {
    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("on"))
        .is_ok()
    {
        return Ok(1);
    }
    if input
        .try_parse(|input| input.expect_ident_matching("off"))
        .is_ok()
    {
        return Ok(0);
    }
    let value = input
        .expect_integer()
        .map_err(|_| start.failure("expected an integer, `on` or `off`"))?;
    u32::try_from(value)
        .map_err(|_| start.failure("`font-feature-settings` values cannot be negative"))
}

fn parse_opentype_tag(input: &mut Parser<'_>) -> PResult<[u8; 4]> {
    let start = token_start(input);
    match input.next() {
        Ok(Token::QuotedString(tag)) => {
            let tag = tag.as_bytes();
            if tag.len() != 4 || !tag.is_ascii() {
                return Err(start.failure(
                    "an OpenType tag is exactly four ASCII characters in a quoted string",
                ));
            }
            Ok([tag[0], tag[1], tag[2], tag[3]])
        }
        _ => Err(start.failure("expected a quoted four-character OpenType tag")),
    }
}

fn parse_letter_spacing(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        return Ok(0.0.into());
    }
    parse_specified_length(input)
}

fn parse_word_spacing(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    parse_letter_spacing(input)
}

fn parse_line_height(input: &mut Parser<'_>) -> PResult<crate::value::specified::LineHeight> {
    use crate::value::specified::LineHeight;

    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("normal"))
        .is_ok()
    {
        return Ok(LineHeight::Normal);
    }
    if let Ok(factor) = input.try_parse(parse_number) {
        if factor < 0.0 {
            return Err(start.failure("`line-height` cannot be negative"));
        }
        return Ok(LineHeight::Factor(factor));
    }
    let length = parse_len(input)?;
    if matches!(
        &length,
        Len::Px(value) | Len::Em(value) | Len::Rem(value) | Len::Pct(value) if *value < 0.0
    ) {
        return Err(start.failure("`line-height` cannot be negative"));
    }
    Ok(LineHeight::Length(length))
}

fn parse_text_align(input: &mut Parser<'_>) -> PResult<ui_core::text::TextAlign> {
    use ui_core::text::TextAlign;

    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "start" => Ok(TextAlign::Start),
        "center" => Ok(TextAlign::Center),
        "end" => Ok(TextAlign::End),
        "justify" => Ok(TextAlign::Justify),
        other => Err(start.failure(format!("unknown text-align `{other}`"))),
    }
}

fn parse_text_indent(input: &mut Parser<'_>) -> PResult<crate::value::specified::Length> {
    parse_specified_length(input)
}

fn parse_line_clamp(input: &mut Parser<'_>) -> PResult<ui_core::text::LineLimit> {
    use ui_core::text::LineLimit;

    let start = token_start(input);
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(LineLimit::None);
    }
    let value = parse_number(input)?;
    if value.fract() != 0.0 || value <= 0.0 || value > u32::MAX as f32 {
        return Err(start.failure("`line-clamp` needs `none` or a positive integer"));
    }
    Ok(LineLimit::Lines(value as u32))
}

fn parse_overflow_wrap(input: &mut Parser<'_>) -> PResult<ui_core::text::OverflowWrap> {
    use ui_core::text::OverflowWrap;
    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "normal" => Ok(OverflowWrap::Normal),
        "break-word" => Ok(OverflowWrap::BreakWord),
        "anywhere" => Ok(OverflowWrap::Anywhere),
        other => Err(start.failure(format!("overflow-wrap `{other}` is not in the subset"))),
    }
}

fn parse_white_space(input: &mut Parser<'_>) -> PResult<ui_core::text::WhiteSpace> {
    use ui_core::text::WhiteSpace;

    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "normal" => Ok(WhiteSpace::Normal),
        "nowrap" => Ok(WhiteSpace::Nowrap),
        other => Err(start.failure(format!("white-space `{other}` is not in the subset"))),
    }
}

fn parse_cursor(input: &mut Parser<'_>) -> PResult<CursorShape> {
    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected a cursor keyword")),
    };
    Ok(match name.as_str() {
        "auto" | "default" => CursorShape::Arrow,
        "text" => CursorShape::Text,
        "crosshair" => CursorShape::Crosshair,
        "pointer" => CursorShape::PointingHand,
        "grab" => CursorShape::Grab,
        "grabbing" => CursorShape::Grabbing,
        "move" => CursorShape::Move,
        "not-allowed" => CursorShape::NotAllowed,
        "copy" => CursorShape::Copy,
        "alias" => CursorShape::Alias,
        "no-drop" => CursorShape::NoDrop,
        "ew-resize" => CursorShape::ResizeHorizontal,
        "ns-resize" => CursorShape::ResizeVertical,
        "nwse-resize" => CursorShape::ResizeDiagonalDownRight,
        "nesw-resize" => CursorShape::ResizeDiagonalUpRight,
        "col-resize" => CursorShape::ResizeColumn,
        "row-resize" => CursorShape::ResizeRow,
        "all-scroll" => CursorShape::AllScroll,
        "zoom-in" => CursorShape::ZoomIn,
        "zoom-out" => CursorShape::ZoomOut,
        _ => return Err(start.failure(format!("cursor `{name}` has no engine shape"))),
    })
}

fn parse_pointer(input: &mut Parser<'_>) -> PResult<PointerEvents> {
    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected `auto` or `none`")),
    };
    match name.as_str() {
        "auto" => Ok(PointerEvents::Auto),
        "none" => Ok(PointerEvents::None),
        _ => Err(start.failure(format!("`pointer-events: {name}` is not in the subset"))),
    }
}

fn parse_visibility(input: &mut Parser<'_>) -> PResult<Visibility> {
    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected `visible` or `hidden`")),
    };
    match name.as_str() {
        "visible" => Ok(Visibility::Visible),
        "hidden" => Ok(Visibility::Hidden),
        "collapse" => Err(start.failure("`visibility: collapse` is not in the subset")),
        _ => Err(start.failure(format!("`visibility: {name}` is not in the subset"))),
    }
}

fn parse_align_items(input: &mut Parser<'_>) -> PResult<crate::property::AlignItems> {
    use crate::property::AlignItems;

    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected an align-items keyword")),
    };
    Ok(match name.as_str() {
        "stretch" | "normal" => AlignItems::Stretch,
        "flex-start" | "start" => AlignItems::Start,
        "center" => AlignItems::Center,
        "flex-end" | "end" => AlignItems::End,
        "baseline" => AlignItems::Baseline,
        _ => {
            return Err(start.failure(format!("`align-items: {name}` is not in the subset")));
        }
    })
}

fn parse_gap(input: &mut Parser<'_>) -> PResult<crate::value::specified::Gap> {
    let lengths = parse_specified_lengths(input, 2, "gap")?;
    let row = lengths[0].clone();
    Ok(crate::value::specified::Gap {
        row: row.clone(),
        column: lengths.get(1).cloned().unwrap_or(row),
    })
}

fn parse_justify_content(input: &mut Parser<'_>) -> PResult<ui_core::layout::JustifyContent> {
    use ui_core::layout::JustifyContent;

    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected a justify-content keyword")),
    };
    Ok(match name.as_str() {
        "normal" => JustifyContent::Normal,
        "start" => JustifyContent::Start,
        "end" => JustifyContent::End,
        "flex-start" => JustifyContent::FlexStart,
        "flex-end" => JustifyContent::FlexEnd,
        "center" => JustifyContent::Center,
        "stretch" => JustifyContent::Stretch,
        "space-between" => JustifyContent::SpaceBetween,
        "space-around" => JustifyContent::SpaceAround,
        "space-evenly" => JustifyContent::SpaceEvenly,
        _ => {
            return Err(start.failure(format!("`justify-content: {name}` is not in the subset")));
        }
    })
}

fn parse_align_self(input: &mut Parser<'_>) -> PResult<crate::property::AlignSelf> {
    use crate::property::AlignSelf;

    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
        _ => return Err(start.failure("expected an alignment keyword")),
    };
    Ok(match name.as_str() {
        "auto" => AlignSelf::Auto,
        "stretch" | "normal" => AlignSelf::Stretch,
        "flex-start" | "start" => AlignSelf::Start,
        "center" => AlignSelf::Center,
        "flex-end" | "end" => AlignSelf::End,
        "baseline" => AlignSelf::Baseline,
        _ => {
            return Err(start.failure(format!("`align-self: {name}` is not in the subset")));
        }
    })
}

fn parse_place_self(input: &mut Parser<'_>) -> PResult<Vec<Declaration>> {
    if let Ok(keyword) = input.try_parse(|input| {
        let keyword = expect_ident(input)?;
        if ["inherit", "initial", "unset"]
            .iter()
            .any(|known| keyword.eq_ignore_ascii_case(known))
        {
            Ok(keyword)
        } else {
            rewind()
        }
    }) {
        let keyword = keyword.to_ascii_lowercase();
        let value = match keyword.as_str() {
            "inherit" => Value::Inherit,
            "initial" => Value::Initial,
            _ => Value::Unset,
        };
        return Ok(vec![
            Declaration::AlignSelf(value.clone()),
            Declaration::JustifySelf(value),
        ]);
    }
    let align = parse_align_self(input)?;
    let justify = input.try_parse(parse_align_self).unwrap_or(align);
    Ok(vec![
        Declaration::AlignSelf(align.into()),
        Declaration::JustifySelf(justify.into()),
    ])
}

// -------------------------------------------------------------- transitions

fn parse_transition_list(input: &mut Parser<'_>) -> PResult<TransitionList> {
    let mut list = TransitionList::new();
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(list);
    }
    loop {
        let entry = input.parse_until_before(Delimiter::Comma, parse_transition)?;
        list.push(entry.target, entry.transition);
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(list);
        }
    }
}

/// `transition-property: none | [ all | <property-name> ]#`.
fn parse_transition_properties(input: &mut Parser<'_>) -> PResult<TransitionProperties> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(TransitionProperties::none());
    }
    let mut properties = TransitionProperties::none();
    loop {
        let at = token_start(input);
        let name = expect_ident(input)?.to_ascii_lowercase();
        if name == "all" {
            properties.push(TransitionTarget::All);
        } else if let Some(shorthand) = transition_shorthand(&name) {
            properties.push(TransitionTarget::Shorthand(shorthand));
        } else if let Some(property) = property_id(&name) {
            properties.push(TransitionTarget::Property(property));
        } else {
            return Err(at.failure(format!(
                "`{name}` is not a transitionable property in the subset"
            )));
        }
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(properties);
        }
    }
}

fn transition_shorthand(name: &str) -> Option<crate::transition::TransitionShorthand> {
    use crate::transition::TransitionShorthand;
    match name {
        "border" => Some(TransitionShorthand::Border),
        "outline" => Some(TransitionShorthand::Outline),
        "gap" => Some(TransitionShorthand::Gap),
        "inset" => Some(TransitionShorthand::Inset),
        "flex" => Some(TransitionShorthand::Flex),
        _ => None,
    }
}

/// A comma-separated time list, shared by duration and delay.
fn parse_transition_times(input: &mut Parser<'_>) -> PResult<TransitionTimes> {
    let mut times = TransitionTimes::default();
    loop {
        let at = token_start(input);
        let seconds = parse_transition_time(input)?;
        if seconds < 0.0 {
            return Err(at.failure("a transition time cannot be negative"));
        }
        times.push(seconds);
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(times);
        }
    }
}

fn parse_transition_time(input: &mut Parser<'_>) -> PResult<f32> {
    let at = token_start(input);
    let seconds = match input.next() {
        Ok(Token::Dimension { value, unit, .. }) => match unit.to_ascii_lowercase().as_str() {
            "s" => *value,
            "ms" => *value / 1000.0,
            other => {
                return Err(at.failure(format!("time unit `{other}` is not in the subset")));
            }
        },
        Ok(Token::Number { value: 0.0, .. }) => 0.0,
        _ => return Err(at.failure("expected a time")),
    };
    Ok(seconds)
}

fn parse_transition_easings(input: &mut Parser<'_>) -> PResult<TransitionEasings> {
    let mut easings = TransitionEasings::default();
    loop {
        easings.push(parse_transition_easing(input)?);
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(easings);
        }
    }
}

fn parse_transition_easing(input: &mut Parser<'_>) -> PResult<Easing> {
    let at = token_start(input);
    let token = match input.next() {
        Ok(token) => token.clone(),
        Err(_) => return Err(at.failure("expected a timing function")),
    };
    match token {
        Token::Ident(name) => match name.to_ascii_lowercase().as_str() {
            "linear" => Ok(Easing::Linear),
            "ease" => Ok(EASE),
            "ease-in" => Ok(Easing::EaseIn),
            "ease-out" => Ok(Easing::EaseOut),
            "ease-in-out" => Ok(Easing::EaseInOut),
            other => Err(at.failure(format!("timing function `{other}` is not in the subset"))),
        },
        Token::Function(name) if name.eq_ignore_ascii_case("cubic-bezier") => {
            let (a, b, c, d) = input.parse_nested_block(parse_cubic_bezier)?;
            Ok(Easing::Cubic(a, b, c, d))
        }
        Token::Function(name) if name.eq_ignore_ascii_case("steps") => {
            let (count, position) = input.parse_nested_block(parse_steps)?;
            Ok(Easing::Steps { count, position })
        }
        _ => Err(at.failure("expected a timing function")),
    }
}

fn parse_steps(input: &mut Parser<'_>) -> PResult<(u32, StepPosition)> {
    let at = token_start(input);
    let count = input
        .expect_integer()
        .map_err(|_| at.failure("steps() needs an integer step count"))?;
    if count < 1 {
        return Err(at.failure("steps() needs at least one step"));
    }
    let position = if input.try_parse(|input| input.expect_comma()).is_ok() {
        let at = token_start(input);
        match input.next() {
            Ok(Token::Ident(name)) => match name.to_ascii_lowercase().as_str() {
                "start" | "jump-start" => StepPosition::Start,
                "end" | "jump-end" => StepPosition::End,
                "jump-none" => StepPosition::JumpNone,
                "jump-both" => StepPosition::JumpBoth,
                other => {
                    return Err(at.failure(format!("`steps(..., {other})` is not a step position")));
                }
            },
            _ => return Err(at.failure("expected a step position")),
        }
    } else {
        StepPosition::End
    };
    if position == StepPosition::JumpNone && count < 2 {
        return Err(at.failure("`jump-none` needs at least two steps"));
    }
    Ok((count as u32, position))
}

fn parse_transition(input: &mut Parser<'_>) -> PResult<TransitionEntry> {
    let start = token_start(input);
    let mut target = None;
    let mut duration = None;
    let mut delay = None;
    let mut easing = None;

    while !input.is_exhausted() {
        let at = token_start(input);
        if let Ok(seconds) = input.try_parse(parse_transition_time) {
            set_time(&mut duration, &mut delay, seconds, at)?;
            continue;
        }
        if let Ok(curve) = input.try_parse(parse_transition_easing) {
            set_easing(&mut easing, curve, at)?;
            continue;
        }
        let token = match input.next() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        match token {
            Token::Ident(name) => {
                let name = name.to_ascii_lowercase();
                if name == "all" {
                    set_target(&mut target, TransitionTarget::All, at)?;
                } else if let Some(shorthand) = transition_shorthand(&name) {
                    set_target(&mut target, TransitionTarget::Shorthand(shorthand), at)?;
                } else if let Some(property) = property_id(&name) {
                    set_target(&mut target, TransitionTarget::Property(property), at)?;
                } else {
                    return Err(at.failure(format!(
                        "`{name}` is not a transitionable property in the subset"
                    )));
                }
            }
            _ => return Err(at.failure("unexpected token in `transition`")),
        }
    }

    if target.is_none() && duration.is_none() && easing.is_none() && delay.is_none() {
        return Err(start.failure("expected a transition"));
    }
    Ok(TransitionEntry {
        target: target.unwrap_or(TransitionTarget::All),
        transition: Transition::new(duration.unwrap_or(0.0), easing.unwrap_or(EASE))
            .delayed(delay.unwrap_or(0.0)),
    })
}

fn set_target(
    target: &mut Option<TransitionTarget>,
    value: TransitionTarget,
    at: Position,
) -> PResult<()> {
    if target.is_some() {
        return Err(at.failure("more than one transition property"));
    }
    *target = Some(value);
    Ok(())
}

fn set_easing(easing: &mut Option<Easing>, value: Easing, at: Position) -> PResult<()> {
    if easing.is_some() {
        return Err(at.failure("more than one timing function"));
    }
    *easing = Some(value);
    Ok(())
}

fn set_time(
    duration: &mut Option<f32>,
    delay: &mut Option<f32>,
    seconds: f32,
    at: Position,
) -> PResult<()> {
    if seconds < 0.0 {
        return Err(at.failure("a transition time cannot be negative"));
    }
    if duration.is_none() {
        *duration = Some(seconds);
        Ok(())
    } else if delay.is_none() {
        *delay = Some(seconds);
        Ok(())
    } else {
        Err(at.failure("more than two times in one transition"))
    }
}

fn parse_cubic_bezier(input: &mut Parser<'_>) -> PResult<(f32, f32, f32, f32)> {
    let mut values = [0.0; 4];
    for (index, slot) in values.iter_mut().enumerate() {
        if index > 0 {
            input.expect_comma()?;
        }
        let at = token_start(input);
        match input.next() {
            Ok(Token::Number { value, .. }) => *slot = *value,
            _ => {
                return Err(at.failure(format!(
                    "`cubic-bezier()` needs four numbers, found {index}"
                )));
            }
        }
    }
    let (x1, y1, x2, y2) = (values[0], values[1], values[2], values[3]);
    if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
        return Err(token_start(input).failure("cubic-bezier x values must be within 0..=1"));
    }
    expect_exhausted(input, "`cubic-bezier()`")?;
    Ok((x1, y1, x2, y2))
}

fn property_id(name: &str) -> Option<PropertyId> {
    if name.eq_ignore_ascii_case("word-wrap") {
        return Some(PropertyId::OverflowWrap);
    }
    PropertyId::ALL
        .iter()
        .copied()
        .find(|property| property.name().eq_ignore_ascii_case(name))
}

// -------------------------------------------------------------------- media

fn parse_media_query(input: &mut Parser<'_>) -> PResult<MediaQuery> {
    let start = token_start(input);
    let mut conditions = Vec::new();
    let mut expect_condition = true;
    while !input.is_exhausted() {
        let token = match input.next_including_whitespace() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        match token {
            Token::WhiteSpace(_) => {}
            Token::Ident(name) if !expect_condition && name.eq_ignore_ascii_case("and") => {
                expect_condition = true;
            }
            Token::ParenthesisBlock if expect_condition => {
                conditions.push(input.parse_nested_block(parse_media_feature)?);
                expect_condition = false;
            }
            _ => {
                return Err(start.failure("only `and`-joined media features are in the subset"));
            }
        }
    }
    if expect_condition {
        return Err(start.failure("expected a media condition"));
    }
    Ok(MediaQuery::new(conditions))
}

fn parse_media_feature(input: &mut Parser<'_>) -> PResult<MediaCondition> {
    let start = token_start(input);
    let name = expect_ident(input)?.to_ascii_lowercase();
    if input.try_parse(|input| input.expect_colon()).is_err() {
        return Err(start.failure("expected `:` in a media feature"));
    }
    let condition = match name.as_str() {
        "prefers-color-scheme" => {
            let scheme = expect_ident(input)?.to_ascii_lowercase();
            match scheme.as_str() {
                "light" => MediaCondition::ColorScheme(ColorScheme::Light),
                "dark" => MediaCondition::ColorScheme(ColorScheme::Dark),
                other => {
                    return Err(start.failure(format!("unsupported colour scheme `{other}`")));
                }
            }
        }
        "prefers-reduced-motion" => {
            let value = expect_ident(input)?.to_ascii_lowercase();
            match value.as_str() {
                "reduce" => MediaCondition::ReducedMotion(true),
                "no-preference" => MediaCondition::ReducedMotion(false),
                other => {
                    return Err(start.failure(format!("unsupported motion preference `{other}`")));
                }
            }
        }
        "min-width" => MediaCondition::MinWidth(parse_length(input)?),
        "max-width" => MediaCondition::MaxWidth(parse_length(input)?),
        "min-height" => MediaCondition::MinHeight(parse_length(input)?),
        "max-height" => MediaCondition::MaxHeight(parse_length(input)?),
        other => {
            return Err(start.failure(format!("unsupported media feature `{other}`")));
        }
    };
    expect_exhausted(input, "a media feature")?;
    Ok(condition)
}

#[cfg(test)]
mod tests {
    fn style_rule(rule: &crate::sheet::SheetRule) -> &crate::sheet::Rule {
        let crate::sheet::SheetRule::Style(rule) = rule else {
            panic!("style rule");
        };
        rule
    }
    use crate::value::specified::{Insets as LenInsets, LengthPercentage as Len};
    use ui_core::text::{
        DecorationLines, Features, FontFeature, FontKerning, FontStyle, FontVariantCaps,
        FontVariantEastAsian, FontVariantLigatures, FontVariantNumeric, FontVariantPosition,
        GenericFamily, LineLimit, TextAlign, Variations, Weight, WhiteSpace,
    };
    use ui_core::{Color, Corners, CursorShape, Easing, StepPosition};

    use crate::media::{ColorScheme, MediaQuery, StyleContext};
    use crate::property::{
        AspectRatio, BackgroundImage, BorderStyle, Declaration, FontVariantValue,
    };
    use crate::sheet::{
        Combinator, Compound, Origin, PseudoClass, Selector, SheetRule, StateSet, StyleSheet,
    };
    use crate::symbol::Symbol;
    use crate::transition::{TransitionEntry, TransitionTarget};
    use crate::value::Value;

    #[test]
    fn a_parsed_sheet_builds_the_same_ir_as_the_builder() {
        let source = r#"
            .card {
                background-color: #102030;
                border-radius: 6px;
                padding: 8px 12px;
                opacity: .5;
            }
            .card:hover { background-color: rgb(255, 0, 0); }
            .panel > .card {
                transition: background-color 100ms linear, border-radius 300ms ease-in-out 50ms;
            }
            #root { cursor: pointer; pointer-events: none; }
            @media (prefers-color-scheme: dark) and (min-width: 600px) {
                .card { background-color: transparent; }
            }
        "#;

        let sheet = StyleSheet::parse(source, Origin::App).expect("the source is in the subset");

        assert_eq!(sheet.rules.len(), 5);
        let card = style_rule(&sheet.rules[0]);
        assert_eq!(card.selectors, vec![Selector::class("card")]);
        assert_eq!(
            card.declarations,
            vec![
                Declaration::BackgroundColor(Value::Literal(Color::from_rgba8(
                    0x10, 0x20, 0x30, 255
                ))),
                Declaration::BorderRadius(Value::Literal(Corners::all(6.0).into())),
                Declaration::Padding(Value::Literal(LenInsets::new(
                    Len::Px(12.0),
                    Len::Px(8.0),
                    Len::Px(12.0),
                    Len::Px(8.0),
                ))),
                Declaration::Opacity(Value::Literal(0.5)),
            ]
        );

        let hover = style_rule(&sheet.rules[1]);
        assert_eq!(
            hover.selectors,
            vec![Selector::class("card").pseudo(PseudoClass::Hover)]
        );
        assert_eq!(
            hover.declarations,
            vec![Declaration::BackgroundColor(Value::Literal(
                Color::from_rgba8(255, 0, 0, 255)
            ))]
        );

        let child = style_rule(&sheet.rules[2]);
        let expected = Selector::new(Compound::class("panel"))
            .then(Combinator::Child, Compound::class("card"));
        assert_eq!(child.selectors, vec![expected]);
        let Declaration::Transition(list) = &child.declarations[0] else {
            panic!("expected a transition list");
        };
        assert_eq!(
            list.entries(),
            &[
                TransitionEntry {
                    target: TransitionTarget::Property(
                        crate::property::PropertyId::BackgroundColor
                    ),
                    transition: crate::transition::Transition::new(0.1, Easing::Linear),
                },
                TransitionEntry {
                    target: TransitionTarget::Property(crate::property::PropertyId::BorderRadius),
                    transition: crate::transition::Transition::new(0.3, Easing::EaseInOut)
                        .delayed(0.05),
                },
            ][..]
        );

        let root = style_rule(&sheet.rules[3]);
        assert_eq!(root.selectors, vec![Selector::id("root")]);
        assert_eq!(
            root.declarations,
            vec![
                Declaration::Cursor(Value::Literal(CursorShape::PointingHand)),
                Declaration::PointerEvents(Value::Literal(crate::property::PointerEvents::None)),
            ]
        );

        let SheetRule::Media { condition, .. } = &sheet.rules[4] else {
            panic!("a media group");
        };
        let dark = StyleContext {
            color_scheme: ColorScheme::Dark,
            reduced_motion: false,
            viewport: Some(ui_core::foundation::geom::Size::new(800.0, 600.0)),
        };
        assert!(condition.matches(&dark));
        let narrow = StyleContext {
            viewport: Some(ui_core::foundation::geom::Size::new(400.0, 600.0)),
            ..dark
        };
        assert!(!condition.matches(&narrow));
        assert_eq!(
            condition,
            &MediaQuery::color_scheme(ColorScheme::Dark).and(MediaQuery::min_width(600.0))
        );
    }

    #[test]
    fn text_properties_parse() {
        let sheet = StyleSheet::parse(
            r#".text {
                font-size: 20px;
                font-weight: 600;
                font-style: italic;
                font-family: monospace;
                font-variation-settings: "opsz" 20, "FILL" 1, "GRAD" -25;
                font-feature-settings: "tnum" 1, "liga" off, "salt" on;
                font-kerning: normal;
                font-variant-ligatures: no-common-ligatures historical-ligatures;
                font-variant-caps: all-small-caps;
                font-variant-numeric: tabular-nums slashed-zero;
                font-variant-east-asian: jis04 full-width ruby;
                font-variant-position: sub;
                font-variant: small-caps tabular-nums;
                letter-spacing: -1.5px;
                word-spacing: 4px;
                line-height: 1.5;
                text-align: center;
                text-indent: -8px;
                line-clamp: 2;
                white-space: nowrap;
            }"#,
            Origin::App,
        )
        .expect("the text properties are in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![
                Declaration::FontSize(20.0.into()),
                Declaration::FontWeight(Value::Literal(Weight(600))),
                Declaration::FontStyle(Value::Literal(FontStyle::Italic)),
                Declaration::FontFamily(Value::Literal(GenericFamily::Monospace)),
                Declaration::FontVariationSettings(Value::Literal(
                    Variations::NONE.optical_size(20.0).fill(1.0).grade(-25.0)
                )),
                Declaration::FontFeatureSettings(Value::Literal(Features::from_vec(vec![
                    FontFeature::new(*b"tnum", 1),
                    FontFeature::new(*b"liga", 0),
                    FontFeature::new(*b"salt", 1),
                ]))),
                Declaration::FontKerning(Value::Literal(FontKerning::Normal)),
                Declaration::FontVariantLigatures(Value::Literal(
                    FontVariantLigatures::NO_COMMON_LIGATURES
                        .with(FontVariantLigatures::HISTORICAL_LIGATURES),
                )),
                Declaration::FontVariantCaps(Value::Literal(FontVariantCaps::AllSmallCaps)),
                Declaration::FontVariantNumeric(Value::Literal(
                    FontVariantNumeric::TABULAR_NUMS.with(FontVariantNumeric::SLASHED_ZERO),
                )),
                Declaration::FontVariantEastAsian(Value::Literal(
                    FontVariantEastAsian::JIS04
                        .with(FontVariantEastAsian::FULL_WIDTH)
                        .with(FontVariantEastAsian::RUBY),
                )),
                Declaration::FontVariantPosition(Value::Literal(FontVariantPosition::Sub)),
                Declaration::FontVariant(Value::Literal(FontVariantValue {
                    ligatures: FontVariantLigatures::NORMAL,
                    caps: FontVariantCaps::SmallCaps,
                    numeric: FontVariantNumeric::TABULAR_NUMS,
                    east_asian: FontVariantEastAsian::NORMAL,
                    position: FontVariantPosition::Normal,
                })),
                Declaration::LetterSpacing((-1.5).into()),
                Declaration::WordSpacing(4.0.into()),
                Declaration::LineHeight(Value::Literal(
                    crate::value::specified::LineHeight::Factor(1.5)
                )),
                Declaration::TextAlign(Value::Literal(TextAlign::Center)),
                Declaration::TextIndent((-8.0).into()),
                Declaration::LineClamp(Value::Literal(LineLimit::Lines(2))),
                Declaration::WhiteSpace(Value::Literal(WhiteSpace::Nowrap)),
            ]
        );
    }

    #[test]
    fn the_font_variant_shorthand_none_only_turns_ligatures_off() {
        let sheet = StyleSheet::parse(r#".text { font-variant: none; }"#, Origin::App)
            .expect("`font-variant: none` is in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::FontVariant(Value::Literal(
                FontVariantValue::NONE
            ))]
        );
        assert_eq!(FontVariantValue::NONE.ligatures, FontVariantLigatures::NONE);
        assert_eq!(FontVariantValue::NONE.caps, FontVariantCaps::Normal);
        assert_eq!(FontVariantValue::NONE.numeric, FontVariantNumeric::NORMAL);
    }

    #[test]
    fn contradictory_font_variant_keywords_are_rejected() {
        for (source, expected) in [
            (
                r#".text { font-variant-numeric: lining-nums oldstyle-nums; }"#,
                "both sides of one numeric group",
            ),
            (
                r#".text { font-variant-east-asian: jis78 jis04; }"#,
                "both sides of one east-asian group",
            ),
            (
                r#".text { font-variant: small-caps petite-caps; }"#,
                "two capitalisation keywords",
            ),
        ] {
            let error = StyleSheet::parse(source, Origin::App)
                .expect_err("a keyword group states one value");
            let message = &error.first().expect("one diagnostic").message;
            assert!(
                message.contains(expected),
                "the diagnostic must name the conflicting group: {source}: {message}"
            );
        }
    }

    #[test]
    fn font_axis_lists_reject_values_the_engine_cannot_carry() {
        let weight = StyleSheet::parse(
            r#".text { font-variation-settings: "wght" 600; }"#,
            Origin::App,
        )
        .expect_err("`wght` is font-weight in this subset");
        assert!(
            weight
                .first()
                .expect("one problem")
                .message
                .contains("font-weight"),
            "the diagnostic must point at the supported property"
        );

        let many = StyleSheet::parse(
            r#".text { font-feature-settings: "tnum" 1, "liga" 1, "kern" 1, "calt" 1, "salt" 1; }"#,
            Origin::App,
        )
        .expect("feature lists have no fixed capacity");
        let Declaration::FontFeatureSettings(Value::Literal(features)) =
            &style_rule(&many.rules[0]).declarations[0]
        else {
            panic!("font-feature-settings must lower to a literal");
        };
        assert_eq!(
            features.as_slice().len(),
            5,
            "every parsed tag must reach the computed value"
        );
    }

    #[test]
    fn background_image_parses_none_and_two_stop_linear_gradients() {
        let sheet = StyleSheet::parse(
            ".card { background-image: linear-gradient(#111111, #222222); }
             .banner { background-image: linear-gradient(to right, #333333, #444444); }
             .upward { background-image: linear-gradient(to top, #555555, #666666); }
             .plain { background-image: none; }",
            Origin::App,
        )
        .expect("the gradient subset is in the table");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::BackgroundImage(Value::Literal(
                BackgroundImage::linear(
                    Color::from_rgba8(0x11, 0x11, 0x11, 255),
                    Color::from_rgba8(0x22, 0x22, 0x22, 255),
                    ui_core::render::draw::GradientAxis::Vertical,
                )
            ))]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::BackgroundImage(Value::Literal(
                BackgroundImage::linear(
                    Color::from_rgba8(0x33, 0x33, 0x33, 255),
                    Color::from_rgba8(0x44, 0x44, 0x44, 255),
                    ui_core::render::draw::GradientAxis::Horizontal,
                )
            ))]
        );
        assert_eq!(
            style_rule(&sheet.rules[2]).declarations,
            vec![Declaration::BackgroundImage(Value::Literal(
                BackgroundImage::linear(
                    Color::from_rgba8(0x66, 0x66, 0x66, 255),
                    Color::from_rgba8(0x55, 0x55, 0x55, 255),
                    ui_core::render::draw::GradientAxis::Vertical,
                )
            ))]
        );
        assert_eq!(
            style_rule(&sheet.rules[3]).declarations,
            vec![Declaration::BackgroundImage(Value::Literal(
                BackgroundImage::None
            ))]
        );
    }

    #[test]
    fn unsupported_gradient_directions_and_functions_are_diagnosed() {
        for (source, expected) in [
            (
                ".card { background-image: linear-gradient(to bottom right, #111111, #222222); }",
                "use `to top`, `to right`, `to bottom` or `to left`",
            ),
            (
                ".card { background-image: radial-gradient(#111111, #222222); }",
                "only `linear-gradient()` is",
            ),
        ] {
            let error = StyleSheet::parse(source, Origin::App)
                .expect_err("the value is outside the subset");
            let message = &error.first().expect("one diagnostic").message;
            assert!(
                message.contains(expected),
                "the diagnostic must name the supported form: {source}: {message}"
            );
        }
    }

    #[test]
    fn border_longhands_parse_and_patterns_are_accepted() {
        let sheet = StyleSheet::parse(
            ".solid { border-width: 2px; border-style: solid; border-color: #ff0000; }
             .dashed { border-style: dashed; }
             .dotted { border-style: dotted; }",
            Origin::App,
        )
        .expect("the solid border longhands are in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![
                Declaration::BorderWidth(Value::Literal(2.0.into())),
                Declaration::BorderStyle(Value::Literal(BorderStyle::Solid)),
                Declaration::BorderColor(Color::from_rgba8(0xff, 0, 0, 255).into()),
            ]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::BorderStyle(Value::Literal(
                BorderStyle::Dashed
            ))]
        );
        assert_eq!(
            style_rule(&sheet.rules[2]).declarations,
            vec![Declaration::BorderStyle(Value::Literal(
                BorderStyle::Dotted
            ))]
        );

        let diagnostics = StyleSheet::parse(".box { border-style: double; }", Origin::App)
            .expect_err("`double` is still outside the subset");
        assert!(
            diagnostics
                .first()
                .expect("one problem")
                .message
                .contains("`dashed` and `dotted`"),
            "the diagnostic must name the supported patterns"
        );
    }

    #[test]
    fn aspect_ratio_accepts_auto_and_positive_ratios() {
        let sheet = StyleSheet::parse(
            ".box { aspect-ratio: 16 / 9; } .auto { aspect-ratio: auto; }",
            Origin::App,
        )
        .expect("aspect-ratio is in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::AspectRatio(Value::Literal(AspectRatio::new(
                16.0 / 9.0
            )))]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::AspectRatio(Value::Literal(AspectRatio::AUTO))]
        );

        for source in [".box { aspect-ratio: 0; }", ".box { aspect-ratio: 1 / 0; }"] {
            assert!(
                StyleSheet::parse(source, Origin::App).is_err(),
                "a non-positive ratio is not a ratio: {source}"
            );
        }
    }

    #[test]
    fn visibility_accepts_the_paint_keywords_and_rejects_collapse() {
        let sheet = StyleSheet::parse(
            ".shown { visibility: visible; } .gone { visibility: hidden; }",
            Origin::App,
        )
        .expect("visibility is in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::Visibility(Value::Literal(
                crate::property::Visibility::Visible
            ))]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::Visibility(Value::Literal(
                crate::property::Visibility::Hidden
            ))]
        );

        let error = StyleSheet::parse(".table { visibility: collapse; }", Origin::App)
            .expect_err("`collapse` has no layout definition here");
        assert!(
            error.to_string().contains("collapse"),
            "the diagnostic should name the rejected keyword: {error}"
        );
    }

    #[test]
    fn box_shadow_preserves_layers_and_rejects_invalid_groups() {
        let sheet = StyleSheet::parse(
            ".box { box-shadow: inset 3px -4px 8px 2px #102030; }",
            Origin::App,
        )
        .expect("one box-shadow layer is in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::BoxShadow(Value::Literal(
                crate::value::specified::BoxShadow::Shadow(crate::value::specified::ShadowLayer {
                    dx: crate::value::specified::Length::px(3.0),
                    dy: crate::value::specified::Length::px(-4.0),
                    blur: crate::value::specified::Length::px(8.0),
                    spread: crate::value::specified::Length::px(2.0),
                    colour: Some(Color::from_rgba8(0x10, 0x20, 0x30, 255)),
                    inset: true,
                })
            ))]
        );

        let none = StyleSheet::parse(".box { box-shadow: none; }", Origin::App)
            .expect("none is a box-shadow value");
        assert_eq!(
            style_rule(&none.rules[0]).declarations,
            vec![Declaration::BoxShadow(Value::Literal(
                crate::value::specified::BoxShadow::None
            ))]
        );

        let list = StyleSheet::parse(
            ".box { box-shadow: 1px 1px #000, 2px 2px #000; }",
            Origin::App,
        )
        .expect("shadow lists are supported");
        let Declaration::BoxShadow(Value::Literal(shadows)) =
            &style_rule(&list.rules[0]).declarations[0]
        else {
            panic!("shadow list")
        };
        assert_eq!(
            shadows
                .layers()
                .iter()
                .map(|layer| layer.dx.as_length_percentage().clone())
                .collect::<Vec<_>>(),
            vec![Len::Px(1.0), Len::Px(2.0)]
        );
        for invalid in [
            "1px 2px -1px",
            "1px red 2px",
            "inset inset 1px 2px",
            "none 1px 2px",
            "1px 2px red blue",
            "1px 2px 3px 4px 5px",
            "none, 1px 2px",
            "1px 2px,",
        ] {
            assert!(
                StyleSheet::parse(&format!(".box {{ box-shadow: {invalid}; }}"), Origin::App)
                    .is_err(),
                "invalid shadow accepted: {invalid}"
            );
        }
        for valid in [
            "1px 2px",
            "red -1px 2px inset",
            "1px 2px 3px -4px currentColor",
        ] {
            assert!(
                StyleSheet::parse(&format!(".box {{ box-shadow: {valid}; }}"), Origin::App).is_ok(),
                "valid shadow rejected: {valid}"
            );
        }
    }

    #[test]
    fn text_decoration_accepts_lines_and_keeps_none_exclusive() {
        let sheet = StyleSheet::parse(
            ".a { text-decoration: underline line-through; }
             .b { text-decoration-line: none; }",
            Origin::App,
        )
        .expect("both decoration forms are in the subset");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![
                Declaration::TextDecorationLine(Value::Literal(DecorationLines {
                    underline: true,
                    line_through: true,
                })),
                Declaration::TextDecorationStyle(ui_core::text::TextDecorationStyle::Solid.into())
            ]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::TextDecorationLine(Value::Literal(
                DecorationLines::NONE
            ))]
        );

        let diagnostics = StyleSheet::parse(".a { text-decoration: none underline; }", Origin::App)
            .expect_err("`none` cannot be combined with a line");
        assert!(
            diagnostics
                .first()
                .expect("one problem")
                .message
                .contains("cannot be combined"),
            "the diagnostic must explain the combination"
        );
    }

    #[test]
    fn a_named_font_family_names_the_subset_limit() {
        let diagnostics = StyleSheet::parse(".text { font-family: Inter; }", Origin::App)
            .expect_err("a named family is not in v1");
        assert_eq!(
            diagnostics.first().expect("one problem").message,
            "only generic font families are in v1: sans-serif, serif, monospace, system-ui"
        );
    }

    #[test]
    fn line_height_accepts_normal_a_factor_and_lengths() {
        use crate::value::specified::LineHeight;

        let sheet = StyleSheet::parse(
            ".text { line-height: normal; } .factor { line-height: 1.4; } .px { line-height: 24px; } \
             .em { line-height: 1.2em; } .rem { line-height: 2rem; } .pct { line-height: 150%; }",
            Origin::App,
        )
        .expect("the line-height forms are in v1");
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Normal))]
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Factor(
                1.4
            )))]
        );
        assert_eq!(
            style_rule(&sheet.rules[2]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Length(
                Len::Px(24.0)
            )))]
        );
        assert_eq!(
            style_rule(&sheet.rules[3]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Length(
                Len::Em(1.2)
            )))]
        );
        assert_eq!(
            style_rule(&sheet.rules[4]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Length(
                Len::Rem(2.0)
            )))]
        );
        assert_eq!(
            style_rule(&sheet.rules[5]).declarations,
            vec![Declaration::LineHeight(Value::Literal(LineHeight::Length(
                Len::Pct(150.0)
            )))]
        );
        let diagnostics = StyleSheet::parse(".text { line-height: -1; }", Origin::App)
            .expect_err("a negative line height is invalid");
        assert_eq!(
            diagnostics.first().expect("one problem").message,
            "`line-height` cannot be negative"
        );
    }

    #[test]
    fn a_role_selector_is_distinct_from_a_class() {
        let source = r#"
            @button { padding: 4px; }
            .button { padding: 8px; }
            @list-item:hover > @label { padding: 2px; }
        "#;
        let sheet = StyleSheet::parse(source, Origin::App).expect("roles are in the subset");
        assert_eq!(sheet.rules.len(), 3);

        let role = Symbol::of(ui_core::view::Role::BUTTON.name());
        let by_role = [crate::matching::ElementMeta {
            role: Some(role),
            ..Default::default()
        }];
        let classes = [Symbol::of("button")];
        let by_class = [crate::matching::ElementMeta {
            classes: &classes,
            ..Default::default()
        }];
        let resolve = |path: &[crate::matching::ElementMeta<'_>]| {
            let tree = crate::SelectorTree::new(path, &[None]).unwrap();
            crate::ComputedStyle::cascade(
                &[&sheet],
                tree.element(0).unwrap(),
                &StyleContext::default(),
                &crate::VariableSet::new(),
                None,
            )
            .padding
        };
        assert_eq!(
            resolve(&by_role),
            Some(ui_core::layout::LenInsets::all(4.0))
        );
        assert_eq!(
            resolve(&by_class),
            Some(ui_core::layout::LenInsets::all(8.0))
        );

        let label_role = Symbol::of(ui_core::view::Role::LABEL.name());
        let list_role = Symbol::of(ui_core::view::Role::LIST_ITEM.name());
        let list_item = crate::matching::ElementMeta {
            role: Some(list_role),
            states: StateSet::HOVER,
            ..Default::default()
        };
        let label = crate::matching::ElementMeta {
            role: Some(label_role),
            ..Default::default()
        };
        let elements = [list_item, label];
        let tree = crate::SelectorTree::new(&elements, &[None, Some(0)]).unwrap();
        let hovered = crate::ComputedStyle::cascade(
            &[&sheet],
            tree.element(1).unwrap(),
            &StyleContext::default(),
            &crate::VariableSet::new(),
            None,
        );
        assert_eq!(hovered.padding, Some(ui_core::layout::LenInsets::all(2.0)));
    }

    #[test]
    fn a_strict_parse_names_the_line_and_column() {
        let source = ".card {\n  opacity: nope;\n}\n";
        let diagnostics =
            StyleSheet::parse(source, Origin::App).expect_err("`nope` is not a number");
        let diagnostic = diagnostics.first().expect("one problem");
        assert_eq!((diagnostic.line, diagnostic.column), (2, 12));
        assert_eq!(diagnostic.message, "expected a number");
    }

    #[test]
    fn a_lenient_parse_keeps_the_good_declarations() {
        let source = ".card { background-color: #123456; opacity: nope; padding: 4px; }";
        let (sheet, diagnostics) = StyleSheet::parse_lenient(source, Origin::App);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(sheet.rules.len(), 1);
        let declarations = &style_rule(&sheet.rules[0]).declarations;
        assert_eq!(declarations.len(), 2);
        assert!(matches!(
            declarations[0],
            Declaration::BackgroundColor(Value::Literal(_))
        ));
        assert!(matches!(declarations[1], Declaration::Padding(_)));

        let source = ".card { bad: value; --payload: { nested: tokens; }; button:hover { opacity: 0.2; } @button:active { opacity: 0.3; } broken; padding: 4px; @unknown { .discard { opacity: 0.9; } } opacity: 0.4; } .tail { opacity: 0.5; }";
        let (sheet, diagnostics) = StyleSheet::parse_lenient(source, Origin::App);
        assert_eq!(diagnostics.len(), 3);
        let root = style_rule(&sheet.rules[0]);
        assert_eq!(root.declarations.len(), 1);
        assert_eq!(
            root.rules.len(),
            3,
            "bad child is isolated, valid declaration run stays ordered"
        );
        assert!(matches!(root.rules[0], SheetRule::Style(_)));
        assert!(matches!(root.rules[1], SheetRule::Style(_)));
        assert!(
            matches!(&root.rules[2], SheetRule::NestedDeclarations(declarations) if declarations.len() == 2)
        );
        assert_eq!(
            style_rule(&sheet.rules[1]).selectors,
            vec![Selector::class("tail")]
        );
    }

    #[test]
    fn step_timing_functions_parse_every_position() {
        let sheet = StyleSheet::parse(
            ".card { transition: opacity 300ms steps(4, jump-both), color 100ms steps(2); }",
            Origin::App,
        )
        .expect("steps() is in the transition subset");
        let Declaration::Transition(list) = &style_rule(&sheet.rules[0]).declarations[0] else {
            panic!("expected a transition list");
        };
        let entries = list.entries();
        assert_eq!(
            entries[0].transition.easing,
            Easing::Steps {
                count: 4,
                position: StepPosition::JumpBoth,
            }
        );
        assert_eq!(
            entries[1].transition.easing,
            Easing::Steps {
                count: 2,
                position: StepPosition::End,
            }
        );
    }

    #[test]
    fn scope_preludes_keep_the_start_limit_and_nested_rules() {
        let sheet = StyleSheet::parse(
            r#"
                @scope (.card) to (:scope .body) {
                    .title { background-color: red; }
                }
                @scope {
                    .leaf { background-color: blue; }
                }
            "#,
            Origin::App,
        )
        .expect("`@scope` is in the subset");
        let SheetRule::Scope { start, end, rules } = &sheet.rules[0] else {
            panic!("expected a scope block");
        };
        assert_eq!(start, &vec![Selector::class("card")]);
        let limit = Selector::new(Compound::new().pseudo(PseudoClass::Scope))
            .descendant(Compound::class("body"));
        assert_eq!(end, &vec![limit]);
        assert_eq!(
            style_rule(&rules[0]).selectors,
            vec![
                Selector::new(Compound {
                    nesting: 1,
                    ..Default::default()
                })
                .descendant(Compound::class("title"))
            ]
        );

        let SheetRule::Scope { start, end, .. } = &sheet.rules[1] else {
            panic!("expected a scope block");
        };
        assert!(start.is_empty(), "no prelude roots at the containing tree");
        assert!(end.is_empty(), "no `to` leaves the scope unlimited");
    }
}
