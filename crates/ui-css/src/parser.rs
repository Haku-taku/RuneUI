//! The text front end: `cssparser` tokens into the typed sheet IR.
//!
//! The parser is a lowering, not a second model. Every accepted construct lands
//! in the same [`StyleSheet`] the builder produces, so the three front ends —
//! builder, macro and runtime string — feed one cascade.
//!
//! The accepted subset is deliberately narrow: the six properties in the typed
//! table, selectors over ids, classes, type names, pseudo-classes, descendant and
//! child combinators, `@media` with `and`-joined features, and `var()` over the
//! typed custom properties. Anything else is a diagnostic rather than a silent
//! drop, because a style sheet that quietly ignores half its lines is worse than
//! one that refuses to load.

use core::fmt;

use cssparser::{BasicParseErrorKind, Delimiter, ParseError, ParseErrorKind, Parser, Token};
use cssparser_color::Color as CssColor;
use ui_core::view::Role;
use ui_core::{Color, Corners, CursorShape, Easing, Insets};

use crate::diagnostics::{Diagnostic, Diagnostics, Span};
use crate::media::{ColorScheme, MediaCondition, MediaQuery};
use crate::property::{Declaration, PointerEvents, PropertyId};
use crate::sheet::{Combinator, Compound, Origin, PseudoClass, Rule, Selector, StyleSheet};
use crate::symbol::{CustomProperty, Symbol};
use crate::transition::{Transition, TransitionEntry, TransitionList, TransitionTarget};
use crate::value::Value;

/// CSS's default timing function, which the engine does not name.
const EASE: Easing = Easing::Cubic(0.25, 0.1, 0.25, 1.0);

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
    Role::PROGRESS.name(),
    Role::RADIO.name(),
    Role::SCROLL_REGION.name(),
    Role::SEPARATOR.name(),
    Role::SLIDER.name(),
    Role::STATUS.name(),
    Role::SWITCH.name(),
    Role::TAB.name(),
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
    if let Err(error) = parse_rules(&mut parser, None, &mut sheet, &mut diagnostics, mode) {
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
    condition: Option<&MediaQuery>,
    sheet: &mut StyleSheet,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
) -> PResult<()> {
    loop {
        if input.is_exhausted() {
            return Ok(());
        }
        // A rewinding attempt leaves the input at the rule's first token, so a
        // failed rule can be skipped whole.
        let attempt =
            input.try_parse(|input| parse_rule(input, condition, sheet, diagnostics, mode));
        match attempt {
            Ok(()) => {}
            Err(error) => {
                let failure = Failure::from_error(input, error);
                if mode == ParseMode::Strict {
                    return Err(ParseError::custom(failure));
                }
                diagnostics.items.push(failure.into_diagnostic());
                skip_rule(input);
            }
        }
    }
}

fn parse_rule(
    input: &mut Parser<'_>,
    parent_condition: Option<&MediaQuery>,
    sheet: &mut StyleSheet,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
) -> PResult<()> {
    let start = token_start(input);
    if let Some(name) = try_at_keyword(input)? {
        if let Some(role) = role_symbol(&name) {
            let first = finish_compound(input, Compound::role(role))?;
            let selectors = input.parse_until_before(Delimiter::CurlyBracketBlock, |input| {
                parse_selector_list(input, Some(first))
            })?;
            expect_block(input, "a rule body")?;
            let mut declarations = Vec::new();
            input.parse_nested_block(|block| {
                parse_declarations(block, &mut declarations, diagnostics, mode)
            })?;
            sheet.rules.push(Rule {
                selectors,
                condition: parent_condition.cloned(),
                declarations,
            });
            return Ok(());
        }
        return parse_at_rule(
            input,
            start,
            &name,
            parent_condition,
            sheet,
            diagnostics,
            mode,
        );
    }

    let selectors = input.parse_until_before(Delimiter::CurlyBracketBlock, |input| {
        parse_selector_list(input, None)
    })?;
    expect_block(input, "a rule body")?;
    let mut declarations = Vec::new();
    input.parse_nested_block(|block| {
        parse_declarations(block, &mut declarations, diagnostics, mode)
    })?;
    sheet.rules.push(Rule {
        selectors,
        condition: parent_condition.cloned(),
        declarations,
    });
    Ok(())
}

fn parse_at_rule(
    input: &mut Parser<'_>,
    start: Position,
    name: &str,
    parent_condition: Option<&MediaQuery>,
    sheet: &mut StyleSheet,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
) -> PResult<()> {
    if !name.eq_ignore_ascii_case("media") {
        if mode == ParseMode::Strict {
            return Err(start.failure(format!("unsupported at-rule `@{name}`")));
        }
        diagnostics.items.push(
            start
                .into_failure(format!("unsupported at-rule `@{name}`"))
                .into_diagnostic(),
        );
        skip_at_rule(input);
        return Ok(());
    }

    let query = input.parse_until_before(Delimiter::CurlyBracketBlock, parse_media_query)?;
    expect_block(input, "an `@media` body")?;
    let condition = match parent_condition {
        Some(parent) => parent.clone().and(query),
        None => query,
    };
    // Inner rules are collected first so a structural failure leaves no partial
    // rules in the sheet.
    let mut inner = StyleSheet::new(sheet.origin);
    input.parse_nested_block(|block| {
        parse_rules(block, Some(&condition), &mut inner, diagnostics, mode)
    })?;
    sheet.rules.extend(inner.rules);
    Ok(())
}

/// Read an at-keyword if the next token is one, leaving the input untouched otherwise.
fn try_at_keyword(input: &mut Parser<'_>) -> PResult<Option<String>> {
    match input.try_parse(|input| -> PResult<String> {
        match input.next() {
            Ok(Token::AtKeyword(name)) => Ok(name.as_ref().to_owned()),
            _ => rewind(),
        }
    }) {
        Ok(name) => Ok(Some(name)),
        Err(ParseError {
            kind: ParseErrorKind::Custom(Failure::Rewind),
        }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn expect_block(input: &mut Parser<'_>, what: &str) -> PResult<()> {
    let start = Position::of(input);
    input
        .expect_curly_bracket_block()
        .map_err(|_| start.failure(format!("expected `{{` to open {what}")))
}

/// Skip a rule whose parse failed, starting at its first token.
fn skip_rule(input: &mut Parser<'_>) {
    loop {
        match input.next() {
            Ok(Token::CurlyBracketBlock) => {
                let _ = input.parse_nested_block(|_| Ok::<(), ParseError<Failure>>(()));
                return;
            }
            Ok(Token::Semicolon) | Err(_) => return,
            Ok(Token::ParenthesisBlock | Token::SquareBracketBlock | Token::Function(_)) => {
                let _ = input.parse_nested_block(|_| Ok::<(), ParseError<Failure>>(()));
            }
            Ok(_) => {}
        }
    }
}

/// Skip an at-rule whose name is not in the subset, including a block body.
fn skip_at_rule(input: &mut Parser<'_>) {
    loop {
        match input.next() {
            Ok(Token::CurlyBracketBlock) => {
                let _ = input.parse_nested_block(|_| Ok::<(), ParseError<Failure>>(()));
                return;
            }
            Ok(Token::Semicolon) | Err(_) => return,
            Ok(Token::ParenthesisBlock | Token::SquareBracketBlock | Token::Function(_)) => {
                let _ = input.parse_nested_block(|_| Ok::<(), ParseError<Failure>>(()));
            }
            Ok(_) => {}
        }
    }
}

// ---------------------------------------------------------------- selectors

fn parse_selector_list(input: &mut Parser<'_>, mut first: Option<Compound>) -> PResult<Vec<Selector>> {
    let mut selectors = Vec::new();
    loop {
        selectors.push(input.parse_until_before(Delimiter::Comma, |input| {
            parse_selector(input, first.take())
        })?);
        if input.try_parse(|input| input.expect_comma()).is_err() {
            return Ok(selectors);
        }
    }
}

/// One selector: compounds separated by whitespace (descendant) or `>` (child).
fn parse_selector(input: &mut Parser<'_>, first: Option<Compound>) -> PResult<Selector> {
    let compound = match first {
        Some(compound) => compound,
        None => {
            skip_whitespace(input);
            parse_compound(input)?
        }
    };
    let mut selector = Selector::new(compound);
    loop {
        let spaced = skip_whitespace(input);
        if input.is_exhausted() {
            return Ok(selector);
        }
        let start = Position::of(input);
        let token = match input.next_including_whitespace() {
            Ok(token) => token.clone(),
            // `is_exhausted` skipped whitespace, so this only happens at a delimiter.
            Err(_) => return Ok(selector),
        };
        match token {
            Token::Delim('>') => {
                skip_whitespace(input);
                selector = selector.then(Combinator::Child, parse_compound(input)?);
            }
            Token::Ident(_)
            | Token::AtKeyword(_)
            | Token::IDHash(_)
            | Token::Hash(_)
            | Token::Colon
            | Token::Delim('*')
            | Token::Delim('.')
                if spaced =>
            {
                let compound = parse_compound_with_first(input, token)?;
                selector = selector.then(Combinator::Descendant, compound);
            }
            Token::Delim('+') | Token::Delim('~') => {
                return Err(start.failure("`+` and `~` combinators are not in the subset"));
            }
            _ => return Err(start.failure("unexpected token in a selector")),
        }
    }
}

fn skip_whitespace(input: &mut Parser<'_>) -> bool {
    let mut skipped = false;
    while input.try_parse(|input| input.expect_whitespace()).is_ok() {
        skipped = true;
    }
    skipped
}

fn parse_compound(input: &mut Parser<'_>) -> PResult<Compound> {
    let start = Position::of(input);
    let token = match input.next_including_whitespace() {
        Ok(token) => token.clone(),
        Err(_) => return Err(start.failure("expected a selector")),
    };
    parse_compound_with_first(input, token)
}

fn parse_compound_with_first(input: &mut Parser<'_>, first: Token<'_>) -> PResult<Compound> {
    let start = Position::of(input);
    let compound = match first {
        Token::Ident(name) => Compound::element(Symbol::of(&name)),
        Token::AtKeyword(name) => match role_symbol(&name) {
            Some(role) => Compound::role(role),
            None => return Err(start.failure(format!("unknown role `@{name}`"))),
        },
        Token::Delim('*') => Compound::universal(),
        Token::Delim('.') => {
            let name = expect_ident(input)?;
            Compound::class(Symbol::of(&name))
        }
        Token::IDHash(name) | Token::Hash(name) => Compound::id(Symbol::of(&name)),
        Token::Colon => Compound::new().pseudo(parse_pseudo(input)?),
        _ => return Err(start.failure("expected a selector")),
    };
    finish_compound(input, compound)
}

fn finish_compound(input: &mut Parser<'_>, mut compound: Compound) -> PResult<Compound> {
    loop {
        match input.try_parse(parse_simple_selector) {
            Ok(Step::Class(name)) => compound = compound.with_class(name),
            Ok(Step::Id(name)) => compound = compound.with_id(name),
            Ok(Step::Pseudo(pseudo)) => compound = compound.pseudo(pseudo),
            Ok(Step::Role(role)) => compound = compound.with_role(role),
            Err(ParseError {
                kind: ParseErrorKind::Custom(Failure::Rewind),
            }) => return Ok(compound),
            Err(error) => return Err(error),
        }
    }
}

enum Step {
    Class(Symbol),
    Id(Symbol),
    Pseudo(PseudoClass),
    Role(Symbol),
}

/// One simple selector attached to the compound just parsed.
fn parse_simple_selector(input: &mut Parser<'_>) -> PResult<Step> {
    let token = match input.next_including_whitespace() {
        Ok(token) => token.clone(),
        Err(_) => return rewind(),
    };
    match token {
        Token::Delim('.') => {
            let name = expect_ident(input)?;
            Ok(Step::Class(Symbol::of(&name)))
        }
        Token::IDHash(name) | Token::Hash(name) => Ok(Step::Id(Symbol::of(&name))),
        Token::Colon => Ok(Step::Pseudo(parse_pseudo(input)?)),
        Token::AtKeyword(name) => match role_symbol(&name) {
            Some(role) => Ok(Step::Role(role)),
            None => Err(Position::of(input).failure(format!("unknown role `@{name}`"))),
        },
        _ => rewind(),
    }
}

/// The name after a single `:`; a second colon would name a pseudo-element.
fn parse_pseudo(input: &mut Parser<'_>) -> PResult<PseudoClass> {
    let start = Position::of(input);
    if input.try_parse(|input| input.expect_delim(':')).is_ok() {
        return Err(start.failure("pseudo-elements are not in the subset"));
    }
    let name = expect_ident(input)?.to_ascii_lowercase();
    match name.as_str() {
        "hover" => Ok(PseudoClass::Hover),
        "active" => Ok(PseudoClass::Active),
        "focus" => Ok(PseudoClass::Focus),
        "focus-visible" => Ok(PseudoClass::FocusVisible),
        "disabled" => Ok(PseudoClass::Disabled),
        "checked" => Ok(PseudoClass::Checked),
        "selected" => Ok(PseudoClass::Selected),
        "indeterminate" => Ok(PseudoClass::Indeterminate),
        "placeholder-shown" => Ok(PseudoClass::PlaceholderShown),
        "first-child" => Ok(PseudoClass::FirstChild),
        "last-child" => Ok(PseudoClass::LastChild),
        _ => Err(start.failure(format!("unsupported pseudo-class `:{name}`"))),
    }
}

fn expect_ident(input: &mut Parser<'_>) -> PResult<String> {
    let start = token_start(input);
    input
        .expect_ident()
        .map(|name| name.as_ref().to_owned())
        .map_err(|_| start.failure("expected an identifier"))
}

// ------------------------------------------------------------- declarations

fn parse_declarations(
    input: &mut Parser<'_>,
    declarations: &mut Vec<Declaration>,
    diagnostics: &mut Diagnostics,
    mode: ParseMode,
) -> PResult<()> {
    loop {
        if input.is_exhausted() {
            return Ok(());
        }
        match parse_declaration(input) {
            Ok(declaration) => {
                declarations.push(declaration);
                let _ = input.try_parse(|input| input.expect_semicolon());
            }
            Err(error) => {
                let failure = Failure::from_error(input, error);
                if mode == ParseMode::Strict {
                    return Err(ParseError::custom(failure));
                }
                diagnostics.items.push(failure.into_diagnostic());
                skip_declaration(input);
            }
        }
    }
}

/// Skip to the end of a declaration whose parse failed.
///
/// A failure inside `parse_until_before` already consumed up to the semicolon;
/// this also handles failures before the colon.
fn skip_declaration(input: &mut Parser<'_>) {
    loop {
        match input.next() {
            Ok(Token::Semicolon) | Err(_) => return,
            Ok(Token::CurlyBracketBlock | Token::ParenthesisBlock | Token::SquareBracketBlock)
            | Ok(Token::Function(_)) => {
                let _ = input.parse_nested_block(|_| Ok::<(), ParseError<Failure>>(()));
            }
            Ok(_) => {}
        }
    }
}

fn parse_declaration(input: &mut Parser<'_>) -> PResult<Declaration> {
    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) => name.as_ref().to_owned(),
        Ok(Token::AtKeyword(_)) => {
            return Err(start.failure("nested at-rules are not in the subset"));
        }
        _ => return Err(start.failure("expected a property name")),
    };
    if input.try_parse(|input| input.expect_colon()).is_err() {
        return Err(start.failure(format!("expected `:` after `{name}`")));
    }

    let mut declaration = None;
    input.parse_until_before(Delimiter::Semicolon, |value| {
        let parsed = parse_property_value(&name, value)?;
        expect_exhausted(value, &format!("`{name}`"))?;
        declaration = Some(parsed);
        Ok(())
    })?;
    Ok(declaration.expect("parse_until_before ran the closure"))
}

fn parse_property_value(name: &str, input: &mut Parser<'_>) -> PResult<Declaration> {
    match name.to_ascii_lowercase().as_str() {
        "background-color" => Ok(Declaration::BackgroundColor(parse_value(
            input,
            parse_color,
        )?)),
        "color" => Ok(Declaration::Color(parse_value(input, parse_color)?)),
        "border-radius" => Ok(Declaration::BorderRadius(parse_value(
            input,
            parse_corners,
        )?)),
        "opacity" => Ok(Declaration::Opacity(parse_value(input, parse_number)?)),
        "padding" => Ok(Declaration::Padding(parse_value(input, parse_insets)?)),
        "cursor" => Ok(Declaration::Cursor(parse_value(input, parse_cursor)?)),
        "pointer-events" => Ok(Declaration::PointerEvents(parse_value(
            input,
            parse_pointer,
        )?)),
        "transition" => Ok(Declaration::Transition(parse_transition_list(input)?)),
        other if other.starts_with("--") => Err(token_start(input)
            .failure("custom property declarations are not in v1; supply a `VariableSet`")),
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

/// A literal, a `var()` reference, or one of the three cascade keywords.
fn parse_value<T>(
    input: &mut Parser<'_>,
    literal: fn(&mut Parser<'_>) -> PResult<T>,
) -> PResult<Value<T>> {
    match input.try_parse(|input| parse_keyword_or_var(input, literal)) {
        Ok(value) => Ok(value),
        Err(ParseError {
            kind: ParseErrorKind::Custom(Failure::Rewind),
        }) => literal(input).map(Value::Literal),
        Err(error) => Err(error),
    }
}

fn parse_keyword_or_var<T>(
    input: &mut Parser<'_>,
    literal: fn(&mut Parser<'_>) -> PResult<T>,
) -> PResult<Value<T>> {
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
        Token::Function(name) if name.eq_ignore_ascii_case("var") => {
            input.parse_nested_block(|arguments| parse_var(arguments, literal))
        }
        _ => rewind(),
    }
}

fn parse_var<T>(
    input: &mut Parser<'_>,
    literal: fn(&mut Parser<'_>) -> PResult<T>,
) -> PResult<Value<T>> {
    let start = token_start(input);
    let name = match input.next() {
        Ok(Token::Ident(name)) if name.starts_with("--") => name.as_ref().to_owned(),
        _ => return Err(start.failure("expected a custom property name")),
    };
    let fallback = if input.try_parse(|input| input.expect_comma()).is_ok() {
        Some(Box::new(parse_value(input, literal)?))
    } else {
        None
    };
    expect_exhausted(input, "`var()`")?;
    Ok(Value::Var(CustomProperty::of(&name), fallback))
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
        CssColor::CurrentColor => Err(start.failure("`currentColor` is not in the subset")),
        _ => Err(start.failure("only hex, rgb() and named colours are in the subset")),
    }
}

fn parse_number(input: &mut Parser<'_>) -> PResult<f32> {
    let start = token_start(input);
    match input.next() {
        Ok(Token::Number { value, .. }) => Ok(*value),
        _ => Err(start.failure("expected a number")),
    }
}

fn parse_length(input: &mut Parser<'_>) -> PResult<f32> {
    let start = token_start(input);
    match input.next() {
        Ok(Token::Dimension { value, unit, .. }) if unit.eq_ignore_ascii_case("px") => Ok(*value),
        Ok(Token::Dimension { unit, .. }) => {
            Err(start.failure(format!("unit `{unit}` is not in the subset; use px")))
        }
        // Only a bare zero is a length without a unit.
        Ok(Token::Number { value, .. }) if *value == 0.0 => Ok(0.0),
        Ok(Token::Percentage { .. }) => {
            Err(start.failure("percentages are not in the v1 length subset"))
        }
        _ => Err(start.failure("expected a length in px")),
    }
}

fn parse_insets(input: &mut Parser<'_>) -> PResult<Insets> {
    let lengths = parse_lengths(input, 4, "padding")?;
    Ok(match lengths.as_slice() {
        [all] => Insets::all(*all),
        [vertical, horizontal] => Insets::new(*horizontal, *vertical, *horizontal, *vertical),
        [top, horizontal, bottom] => Insets::new(*horizontal, *top, *horizontal, *bottom),
        [top, right, bottom, left] => Insets::new(*left, *top, *right, *bottom),
        _ => unreachable!("parse_lengths bounds the count"),
    })
}

fn parse_corners(input: &mut Parser<'_>) -> PResult<Corners> {
    let lengths = parse_lengths(input, 4, "border-radius")?;
    Ok(match lengths.as_slice() {
        [all] => Corners::all(*all),
        [first, second] => Corners {
            tl: *first,
            tr: *second,
            br: *first,
            bl: *second,
            ..Corners::ZERO
        },
        [first, second, third] => Corners {
            tl: *first,
            tr: *second,
            br: *third,
            bl: *second,
            ..Corners::ZERO
        },
        [tl, tr, br, bl] => Corners {
            tl: *tl,
            tr: *tr,
            br: *br,
            bl: *bl,
            ..Corners::ZERO
        },
        _ => unreachable!("parse_lengths bounds the count"),
    })
}

/// One to `max` lengths, stopping at the first token that is not one.
fn parse_lengths(input: &mut Parser<'_>, max: usize, property: &str) -> PResult<Vec<f32>> {
    let start = token_start(input);
    let mut lengths = Vec::new();
    while !input.is_exhausted() {
        lengths.push(parse_length(input)?);
        if lengths.len() == max {
            // Let `expect_exhausted` name the extra value.
            break;
        }
    }
    match lengths.len() {
        0 => Err(start.failure(format!("`{property}` needs a length"))),
        _ => Ok(lengths),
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

fn parse_transition(input: &mut Parser<'_>) -> PResult<TransitionEntry> {
    let start = token_start(input);
    let mut target = None;
    let mut duration = None;
    let mut delay = None;
    let mut easing = None;

    while !input.is_exhausted() {
        let at = token_start(input);
        let token = match input.next() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        match token {
            Token::Ident(name) => {
                let name = name.to_ascii_lowercase();
                match name.as_str() {
                    "all" => set_target(&mut target, TransitionTarget::All, at)?,
                    "linear" => set_easing(&mut easing, Easing::Linear, at)?,
                    "ease" => set_easing(&mut easing, EASE, at)?,
                    "ease-in" => set_easing(&mut easing, Easing::EaseIn, at)?,
                    "ease-out" => set_easing(&mut easing, Easing::EaseOut, at)?,
                    "ease-in-out" => set_easing(&mut easing, Easing::EaseInOut, at)?,
                    _ => match property_id(&name) {
                        Some(property) => {
                            set_target(&mut target, TransitionTarget::Property(property), at)?;
                        }
                        None => {
                            return Err(at.failure(format!(
                                "`{name}` is not a transitionable property in the subset"
                            )));
                        }
                    },
                }
            }
            Token::Dimension { value, unit, .. } => {
                let seconds = match unit.to_ascii_lowercase().as_str() {
                    "s" => value,
                    "ms" => value / 1000.0,
                    other => {
                        return Err(at.failure(format!("time unit `{other}` is not in the subset")));
                    }
                };
                set_time(&mut duration, &mut delay, seconds, at)?;
            }
            Token::Number { value: 0.0, .. } => set_time(&mut duration, &mut delay, 0.0, at)?,
            Token::Function(name) if name.eq_ignore_ascii_case("cubic-bezier") => {
                let (a, b, c, d) = input.parse_nested_block(parse_cubic_bezier)?;
                set_easing(&mut easing, Easing::Cubic(a, b, c, d), at)?;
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
    use ui_core::{Color, Corners, CursorShape, Easing, Insets};

    use crate::media::{ColorScheme, MediaQuery, StyleContext};
    use crate::property::Declaration;
    use crate::sheet::{Combinator, Compound, Origin, PseudoClass, Selector, StateSet, StyleSheet};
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
        let card = &sheet.rules[0];
        assert_eq!(card.selectors, vec![Selector::class("card")]);
        assert_eq!(
            card.declarations,
            vec![
                Declaration::BackgroundColor(Value::Literal(Color::from_rgba8(
                    0x10, 0x20, 0x30, 255
                ))),
                Declaration::BorderRadius(Value::Literal(Corners::all(6.0))),
                Declaration::Padding(Value::Literal(Insets::new(12.0, 8.0, 12.0, 8.0))),
                Declaration::Opacity(Value::Literal(0.5)),
            ]
        );

        let hover = &sheet.rules[1];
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

        let child = &sheet.rules[2];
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

        let root = &sheet.rules[3];
        assert_eq!(root.selectors, vec![Selector::id("root")]);
        assert_eq!(
            root.declarations,
            vec![
                Declaration::Cursor(Value::Literal(CursorShape::PointingHand)),
                Declaration::PointerEvents(Value::Literal(crate::property::PointerEvents::None)),
            ]
        );

        let media = &sheet.rules[4];
        let condition = media.condition.as_ref().expect("an @media condition");
        let dark = StyleContext {
            color_scheme: ColorScheme::Dark,
            reduced_motion: false,
            viewport: Some(ui_core::geom::Size::new(800.0, 600.0)),
        };
        assert!(condition.matches(&dark));
        let narrow = StyleContext {
            viewport: Some(ui_core::geom::Size::new(400.0, 600.0)),
            ..dark
        };
        assert!(!condition.matches(&narrow));
        assert_eq!(
            condition,
            &MediaQuery::color_scheme(ColorScheme::Dark).and(MediaQuery::min_width(600.0))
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
            crate::ComputedStyle::cascade(
                &[&sheet],
                path,
                &StyleContext::default(),
                &crate::VariableSet::new(),
                None,
            )
            .padding
        };
        assert_eq!(resolve(&by_role), Some(ui_core::Insets::all(4.0)));
        assert_eq!(resolve(&by_class), Some(ui_core::Insets::all(8.0)));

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
        let hovered = crate::ComputedStyle::cascade(
            &[&sheet],
            &[list_item, label],
            &StyleContext::default(),
            &crate::VariableSet::new(),
            None,
        );
        assert_eq!(hovered.padding, Some(ui_core::Insets::all(2.0)));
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
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(declarations.len(), 2);
        assert!(matches!(
            declarations[0],
            Declaration::BackgroundColor(Value::Literal(_))
        ));
        assert!(matches!(declarations[1], Declaration::Padding(_)));
    }
}
