//! Sheets, rules and selectors: the data a style source is made of.
//!
//! Matching lives beside this data, so the parser can target one AST without a
//! second contract.

use ui_core::{Color, Corners, CursorShape, Insets};

use crate::media::MediaQuery;
use crate::property::{Declaration, PointerEvents};
use crate::symbol::Symbol;
use crate::transition::{Transition, TransitionList, TransitionTarget};
use crate::value::Value;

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
}

/// A pseudo-class; the state source supplies its truth value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoClass {
    Hover,
    Active,
    Focus,
    FocusVisible,
    Disabled,
    Checked,
    Selected,
    Indeterminate,
    PlaceholderShown,
    FirstChild,
    LastChild,
}

impl PseudoClass {
    /// The bit an element sets to make this pseudo-class true.
    pub const fn state(self) -> StateSet {
        match self {
            Self::Hover => StateSet::HOVER,
            Self::Active => StateSet::ACTIVE,
            Self::Focus => StateSet::FOCUS,
            Self::FocusVisible => StateSet::FOCUS_VISIBLE,
            Self::Disabled => StateSet::DISABLED,
            Self::Checked => StateSet::CHECKED,
            Self::Selected => StateSet::SELECTED,
            Self::Indeterminate => StateSet::INDETERMINATE,
            Self::PlaceholderShown => StateSet::PLACEHOLDER_SHOWN,
            Self::FirstChild => StateSet::FIRST_CHILD,
            Self::LastChild => StateSet::LAST_CHILD,
        }
    }
}

/// The pseudo-classes one element currently satisfies.
///
/// Hover, press, focus and disabled come from the platform's widget state; checked,
/// selected and the rest come from the control. The engine supplies `:first-child`
/// and `:last-child`, since only it knows the sibling order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StateSet(u16);

impl StateSet {
    pub const NONE: Self = Self(0);
    pub const HOVER: Self = Self(1 << 0);
    pub const ACTIVE: Self = Self(1 << 1);
    pub const FOCUS: Self = Self(1 << 2);
    pub const FOCUS_VISIBLE: Self = Self(1 << 3);
    pub const DISABLED: Self = Self(1 << 4);
    pub const CHECKED: Self = Self(1 << 5);
    pub const SELECTED: Self = Self(1 << 6);
    pub const INDETERMINATE: Self = Self(1 << 7);
    pub const PLACEHOLDER_SHOWN: Self = Self(1 << 8);
    pub const FIRST_CHILD: Self = Self(1 << 9);
    pub const LAST_CHILD: Self = Self(1 << 10);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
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
}

impl Selector {
    pub fn new(compound: Compound) -> Self {
        Self {
            parts: vec![(None, compound)],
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
}

/// One declaration block and the selectors it applies to.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    /// An `@media`-style gate; `None` applies wherever the selectors match.
    pub condition: Option<MediaQuery>,
    pub declarations: Vec<Declaration>,
}

/// An immutable style source: one origin, an optional component scope and its rules.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleSheet {
    pub origin: Origin,
    pub scope: Option<ScopeId>,
    pub rules: Vec<Rule>,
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
            rules: vec![Rule {
                selectors: vec![Selector::universal()],
                condition: None,
                declarations,
            }],
        }
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }
}

/// Builds a sheet once; the result is shared by `Arc`.
#[derive(Clone, Debug)]
pub struct StyleSheetBuilder {
    sheet: StyleSheet,
}

impl StyleSheetBuilder {
    pub fn scope(mut self, scope: impl Into<ScopeId>) -> Self {
        self.sheet.scope = Some(scope.into());
        self
    }

    pub fn rule(
        mut self,
        selector: Selector,
        declarations: impl FnOnce(DeclarationBuilder) -> DeclarationBuilder,
    ) -> Self {
        self.push_rule(None, selector, declarations);
        self
    }

    /// A rule that only applies while `condition` holds.
    pub fn rule_in(
        mut self,
        condition: MediaQuery,
        selector: Selector,
        declarations: impl FnOnce(DeclarationBuilder) -> DeclarationBuilder,
    ) -> Self {
        self.push_rule(Some(condition), selector, declarations);
        self
    }

    fn push_rule(
        &mut self,
        condition: Option<MediaQuery>,
        selector: Selector,
        declarations: impl FnOnce(DeclarationBuilder) -> DeclarationBuilder,
    ) {
        self.sheet.rules.push(Rule {
            selectors: vec![selector],
            condition,
            declarations: declarations(DeclarationBuilder::new()).build(),
        });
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

    pub fn border_radius(mut self, value: impl Into<Value<Corners>>) -> Self {
        self.declarations
            .push(Declaration::BorderRadius(value.into()));
        self
    }

    pub fn opacity(mut self, value: impl Into<Value<f32>>) -> Self {
        self.declarations.push(Declaration::Opacity(value.into()));
        self
    }

    pub fn padding(mut self, value: impl Into<Value<Insets>>) -> Self {
        self.declarations.push(Declaration::Padding(value.into()));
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
