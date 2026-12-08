//! Selector matching and specificity over a read-only element tree.

use crate::sheet::{
    Combinator, Compound, PseudoClass, PseudoElement, ScopeId, Selector, SelectorFunction, StateSet,
};
use crate::symbol::Symbol;

/// Selector metadata for one element, independent of its tree relationships.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ElementMeta<'a> {
    pub type_name: Option<Symbol>,
    pub role: Option<Symbol>,
    pub id: Option<Symbol>,
    pub classes: &'a [Symbol],
    pub states: StateSet,
    /// The component scope the element is inside; a scoped sheet matches only this.
    pub scope: Option<ScopeId>,
}

/// Immutable logical-element traversal, implemented with static dispatch.
pub trait SelectorElement: Copy {
    type Identity: Copy + Eq;

    fn identity(self) -> Self::Identity;
    fn parent(self) -> Option<Self>;
    fn previous_sibling(self) -> Option<Self>;
    fn next_sibling(self) -> Option<Self>;
    fn first_child(self) -> Option<Self>;
    fn has_type(self, name: Symbol) -> bool;
    fn has_role(self, role: Symbol) -> bool;
    fn has_id(self, id: Symbol) -> bool;
    fn has_class(self, class: Symbol) -> bool;
    fn has_state(self, state: StateSet) -> bool;
    fn scope(self) -> Option<ScopeId>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PseudoState {
    pub kind: PseudoElement,
    pub states: StateSet,
}

#[derive(Clone, Copy, Debug)]
pub struct MatchTarget<'a, Element> {
    origin: Element,
    pseudo_path: &'a [PseudoState],
}

impl<'a, Element: Copy> MatchTarget<'a, Element> {
    pub fn element(origin: Element) -> Self {
        Self::new(origin, &[])
    }

    pub fn new(origin: Element, pseudo_path: &'a [PseudoState]) -> Self {
        Self {
            origin,
            pseudo_path,
        }
    }

    pub fn origin(self) -> Element {
        self.origin
    }

    pub fn pseudo_path(self) -> &'a [PseudoState] {
        self.pseudo_path
    }
}

/// Borrowed selector tree for frontends that own their element metadata.
pub struct SelectorTree<'a> {
    elements: &'a [ElementMeta<'a>],
    parents: &'a [Option<usize>],
}

impl<'a> SelectorTree<'a> {
    pub fn new(elements: &'a [ElementMeta<'a>], parents: &'a [Option<usize>]) -> Option<Self> {
        if elements.len() != parents.len()
            || parents
                .iter()
                .enumerate()
                .any(|(index, parent)| parent.is_some_and(|parent| parent >= index))
        {
            return None;
        }
        Some(Self { elements, parents })
    }

    pub fn element(&'a self, index: usize) -> Option<SelectorNode<'a>> {
        self.elements.get(index).map(|meta| SelectorNode {
            tree: self,
            index,
            meta,
        })
    }
}

#[derive(Clone, Copy)]
pub struct SelectorNode<'a> {
    tree: &'a SelectorTree<'a>,
    index: usize,
    meta: &'a ElementMeta<'a>,
}

impl std::fmt::Debug for SelectorNode<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SelectorNode")
            .field("index", &self.index)
            .field("meta", self.meta)
            .finish()
    }
}

impl SelectorElement for SelectorNode<'_> {
    type Identity = usize;

    fn identity(self) -> usize {
        self.index
    }
    fn parent(self) -> Option<Self> {
        self.tree
            .parents
            .get(self.index)
            .copied()
            .flatten()
            .and_then(|index| self.tree.element(index))
    }
    fn previous_sibling(self) -> Option<Self> {
        let parent = self.parent()?.identity();
        (0..self.index)
            .rev()
            .find(|index| self.tree.parents.get(*index) == Some(&Some(parent)))
            .and_then(|index| self.tree.element(index))
    }
    fn next_sibling(self) -> Option<Self> {
        let parent = self.parent()?.identity();
        ((self.index + 1)..self.tree.elements.len())
            .find(|index| self.tree.parents.get(*index) == Some(&Some(parent)))
            .and_then(|index| self.tree.element(index))
    }
    fn first_child(self) -> Option<Self> {
        self.tree
            .parents
            .iter()
            .position(|parent| *parent == Some(self.index))
            .and_then(|index| self.tree.element(index))
    }
    fn has_type(self, name: Symbol) -> bool {
        self.meta.type_name == Some(name)
    }
    fn has_role(self, role: Symbol) -> bool {
        self.meta.role == Some(role)
    }
    fn has_id(self, id: Symbol) -> bool {
        self.meta.id == Some(id)
    }
    fn has_class(self, class: Symbol) -> bool {
        self.meta.classes.contains(&class)
    }
    fn has_state(self, state: StateSet) -> bool {
        self.meta.states.contains(state)
    }
    fn scope(self) -> Option<ScopeId> {
        self.meta.scope
    }
}

/// The three counters CSS orders declarations by, most significant first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity {
    pub ids: u16,
    pub classes: u16,
    pub types: u16,
}

impl Selector {
    pub(crate) fn is_pseudo_condition(&self) -> bool {
        self.pseudo_path().is_empty()
            && self.parts().len() == 1
            && self.parts().first().is_some_and(|(relation, compound)| {
                relation.is_none()
                    && !compound.universal
                    && compound.type_name.is_none()
                    && compound.role.is_none()
                    && compound.id.is_none()
                    && compound.classes.is_empty()
                    && compound.nesting == 0
                    && compound
                        .pseudos
                        .iter()
                        .all(|pseudo| pseudo.is_user_action())
                    && compound.functions.iter().all(|function| {
                        !matches!(function, SelectorFunction::Has(_))
                            && function.selectors().iter().all(Self::is_pseudo_condition)
                    })
            })
    }

    /// The specificity of this selector: ids, then classes, pseudo-classes and other
    /// attributes, then type names. A universal selector contributes nothing.
    pub fn specificity(&self) -> Specificity {
        let mut specificity = Specificity::default();
        for (_, compound) in self.parts() {
            if compound.id.is_some() {
                specificity.ids += 1;
            }
            specificity.classes += compound.classes.len() as u16 + compound.pseudos.len() as u16;
            specificity.types +=
                u16::from(compound.type_name.is_some()) + u16::from(compound.role.is_some());
            for function in &compound.functions {
                if matches!(function, SelectorFunction::Where(_)) {
                    continue;
                }
                let argument = function
                    .selectors()
                    .iter()
                    .map(Selector::specificity)
                    .max()
                    .unwrap_or_default();
                specificity.ids = specificity.ids.saturating_add(argument.ids);
                specificity.classes = specificity.classes.saturating_add(argument.classes);
                specificity.types = specificity.types.saturating_add(argument.types);
            }
            for _ in 0..compound.nesting {
                let parent = self
                    .nesting_parent()
                    .unwrap_or_default()
                    .iter()
                    .map(Selector::specificity)
                    .max()
                    .unwrap_or_default();
                specificity.ids = specificity.ids.saturating_add(parent.ids);
                specificity.classes = specificity.classes.saturating_add(parent.classes);
                specificity.types = specificity.types.saturating_add(parent.types);
            }
        }
        for pseudo in self.pseudo_path() {
            specificity.types = specificity.types.saturating_add(1);
            specificity.classes = specificity
                .classes
                .saturating_add(pseudo.pseudos.len() as u16);
            for function in &pseudo.functions {
                if !matches!(function, SelectorFunction::Where(_)) {
                    let argument = function
                        .selectors()
                        .iter()
                        .map(Selector::specificity)
                        .max()
                        .unwrap_or_default();
                    specificity.ids = specificity.ids.saturating_add(argument.ids);
                    specificity.classes = specificity.classes.saturating_add(argument.classes);
                    specificity.types = specificity.types.saturating_add(argument.types);
                }
            }
        }
        specificity
    }

    pub fn matches<Element: SelectorElement>(&self, element: Element) -> bool {
        self.matches_scoped(element, None)
    }

    pub fn matches_scoped<Element: SelectorElement>(
        &self,
        element: Element,
        scope: Option<Element>,
    ) -> bool {
        self.matches_target_scoped(MatchTarget::element(element), scope)
    }

    pub fn matches_target<Element: SelectorElement>(
        &self,
        target: MatchTarget<'_, Element>,
    ) -> bool {
        self.matches_target_scoped(target, None)
    }

    pub fn matches_target_scoped<Element: SelectorElement>(
        &self,
        target: MatchTarget<'_, Element>,
        scope: Option<Element>,
    ) -> bool {
        if self.pseudo_path().len() != target.pseudo_path.len()
            || !self
                .pseudo_path()
                .iter()
                .zip(target.pseudo_path)
                .all(|(pseudo, state)| {
                    pseudo.kind == state.kind
                        && pseudo
                            .pseudos
                            .iter()
                            .all(|pseudo| state.states.contains(pseudo.state()))
                        && pseudo
                            .functions
                            .iter()
                            .all(|function| matches_pseudo_function(function, state.states))
                })
        {
            return false;
        }
        let element = target.origin;
        let parts = self.parts();
        let Some((_, rightmost)) = parts.last() else {
            return false;
        };
        if !rightmost.matches_element(element, scope, self.nesting_parent()) {
            return false;
        }
        self.matches_relations(parts.len() - 1, element, scope)
    }

    fn matches_relations<Element: SelectorElement>(
        &self,
        position: usize,
        element: Element,
        scope: Option<Element>,
    ) -> bool {
        if position == 0 {
            return true;
        }
        let parts = self.parts();
        let Some((Some(combinator), _)) = parts.get(position) else {
            return false;
        };
        let Some((_, previous)) = parts.get(position - 1) else {
            return false;
        };
        let matches = |candidate| {
            previous.matches_element(candidate, scope, self.nesting_parent())
                && self.matches_relations(position - 1, candidate, scope)
        };
        match combinator {
            Combinator::Child => element.parent().is_some_and(matches),
            Combinator::Descendant => {
                let mut current = element.parent();
                while let Some(candidate) = current {
                    if matches(candidate) {
                        return true;
                    }
                    current = candidate.parent();
                }
                false
            }
            Combinator::NextSibling => element.previous_sibling().is_some_and(matches),
            Combinator::LaterSibling => {
                let mut current = element.previous_sibling();
                while let Some(candidate) = current {
                    if matches(candidate) {
                        return true;
                    }
                    current = candidate.previous_sibling();
                }
                false
            }
        }
    }

    fn matches_relative<Element: SelectorElement>(
        &self,
        anchor: Element,
        scope: Option<Element>,
    ) -> bool {
        self.pseudo_path().is_empty() && self.matches_forward(0, anchor, scope)
    }

    fn matches_forward<Element: SelectorElement>(
        &self,
        position: usize,
        anchor: Element,
        scope: Option<Element>,
    ) -> bool {
        let Some((relation, compound)) = self.parts().get(position) else {
            return true;
        };
        let matches = |element| {
            compound.matches_element(element, scope, self.nesting_parent())
                && self.matches_forward(position + 1, element, scope)
        };
        match relation.unwrap_or(Combinator::Descendant) {
            Combinator::Child => {
                let mut current = anchor.first_child();
                while let Some(element) = current {
                    if matches(element) {
                        return true;
                    }
                    current = element.next_sibling();
                }
                false
            }
            Combinator::Descendant => {
                let mut current = anchor.first_child();
                while let Some(element) = current {
                    if matches(element) {
                        return true;
                    }
                    current = element.first_child().or_else(|| {
                        let mut ancestor = element;
                        loop {
                            if let Some(sibling) = ancestor.next_sibling() {
                                return Some(sibling);
                            }
                            ancestor = ancestor.parent()?;
                            if ancestor.identity() == anchor.identity() {
                                return None;
                            }
                        }
                    });
                }
                false
            }
            Combinator::NextSibling => anchor.next_sibling().is_some_and(matches),
            Combinator::LaterSibling => {
                let mut current = anchor.next_sibling();
                while let Some(element) = current {
                    if matches(element) {
                        return true;
                    }
                    current = element.next_sibling();
                }
                false
            }
        }
    }
}

fn matches_pseudo_function(function: &SelectorFunction, states: StateSet) -> bool {
    let matches = |selector: &Selector| {
        selector.is_pseudo_condition()
            && selector.parts().first().is_some_and(|(_, compound)| {
                compound
                    .pseudos
                    .iter()
                    .all(|pseudo| states.contains(pseudo.state()))
                    && compound
                        .functions
                        .iter()
                        .all(|function| matches_pseudo_function(function, states))
            })
    };
    match function {
        SelectorFunction::Is(selectors) | SelectorFunction::Where(selectors) => {
            selectors.iter().any(matches)
        }
        SelectorFunction::Not(selectors) => !selectors.iter().any(matches),
        SelectorFunction::Has(_) => false,
    }
}

impl Compound {
    /// Whether one element satisfies every simple condition at once.
    pub fn matches<Element: SelectorElement>(&self, element: Element) -> bool {
        self.matches_element(element, None, None)
    }

    fn matches_element<Element: SelectorElement>(
        &self,
        element: Element,
        scope: Option<Element>,
        parent: Option<&[Selector]>,
    ) -> bool {
        let needs_scope =
            self.pseudos.contains(&PseudoClass::Scope) || (self.nesting > 0 && parent.is_none());
        let is_scope = needs_scope
            && scope.map_or_else(
                || element.parent().is_none(),
                |scope| scope.identity() == element.identity(),
            );
        self.matches_at(element, is_scope)
            && (self.nesting == 0
                || parent.map_or_else(
                    || is_scope,
                    |parents| {
                        parents
                            .iter()
                            .any(|parent| parent.matches_scoped(element, scope))
                    },
                ))
            && self.functions.iter().all(|function| match function {
                SelectorFunction::Has(selectors) => selectors
                    .iter()
                    .any(|selector| selector.matches_relative(element, scope)),
                SelectorFunction::Is(selectors) | SelectorFunction::Where(selectors) => selectors
                    .iter()
                    .any(|selector| selector.matches_scoped(element, scope)),
                SelectorFunction::Not(selectors) => !selectors
                    .iter()
                    .any(|selector| selector.matches_scoped(element, scope)),
            })
    }

    fn matches_at<Element: SelectorElement>(&self, element: Element, is_scope: bool) -> bool {
        if let Some(type_name) = self.type_name
            && !element.has_type(type_name)
        {
            return false;
        }
        if let Some(role) = self.role
            && !element.has_role(role)
        {
            return false;
        }
        if let Some(id) = self.id
            && !element.has_id(id)
        {
            return false;
        }
        if !self.classes.iter().all(|class| element.has_class(*class)) {
            return false;
        }
        for pseudo in &self.pseudos {
            if *pseudo == PseudoClass::Scope {
                if !is_scope {
                    return false;
                }
            } else if !element.has_state(pseudo.state()) {
                return false;
            }
        }
        true
    }
}
