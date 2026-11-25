//! Selector matching and specificity over an element's ancestry.

use crate::sheet::{Combinator, Compound, ScopeId, Selector, StateSet};
use crate::symbol::Symbol;

/// What the matcher knows about one element in an ancestry chain.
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

/// The three counters CSS orders declarations by, most significant first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity {
    pub ids: u16,
    pub classes: u16,
    pub types: u16,
}

impl Selector {
    /// The specificity of this selector: ids, then classes, pseudo-classes and other
    /// attributes, then type names. A universal selector contributes nothing.
    pub fn specificity(&self) -> Specificity {
        let mut specificity = Specificity::default();
        for (_, compound) in self.parts() {
            if compound.id.is_some() {
                specificity.ids += 1;
            }
            specificity.classes += compound.classes.len() as u16 + compound.pseudos.len() as u16;
            specificity.types += u16::from(compound.type_name.is_some())
                + u16::from(compound.role.is_some());
        }
        specificity
    }

    /// Whether the last element of `path` matches, with `path` ordered root first.
    pub fn matches(&self, path: &[ElementMeta<'_>]) -> bool {
        let parts = self.parts();
        let (Some((_, rightmost)), Some(element)) = (parts.last(), path.last()) else {
            return false;
        };
        if !rightmost.matches(element) {
            return false;
        }
        self.matches_ancestors(parts.len() - 1, path)
    }

    /// Match the part left of the one at `index` against the ancestry left of the
    /// last element. The part at `index` is already matched.
    fn matches_ancestors(&self, index: usize, path: &[ElementMeta<'_>]) -> bool {
        if index == 0 {
            return true;
        }
        let parts = self.parts();
        let Some(combinator) = &parts[index].0 else {
            return false;
        };
        let previous = &parts[index - 1].1;
        match combinator {
            Combinator::Child => {
                if path.len() < 2 {
                    return false;
                }
                let parent = &path[path.len() - 2];
                previous.matches(parent)
                    && self.matches_ancestors(index - 1, &path[..path.len() - 1])
            }
            Combinator::Descendant => {
                for at in (0..path.len().saturating_sub(1)).rev() {
                    if previous.matches(&path[at])
                        && self.matches_ancestors(index - 1, &path[..=at])
                    {
                        return true;
                    }
                }
                false
            }
        }
    }
}

impl Compound {
    /// Whether one element satisfies every simple condition at once.
    pub fn matches(&self, element: &ElementMeta<'_>) -> bool {
        if let Some(type_name) = self.type_name
            && element.type_name != Some(type_name)
        {
            return false;
        }
        if let Some(role) = self.role
            && element.role != Some(role)
        {
            return false;
        }
        if let Some(id) = self.id
            && element.id != Some(id)
        {
            return false;
        }
        if !self
            .classes
            .iter()
            .all(|class| element.classes.contains(class))
        {
            return false;
        }
        if !self
            .pseudos
            .iter()
            .all(|pseudo| element.states.contains(pseudo.state()))
        {
            return false;
        }
        true
    }
}
