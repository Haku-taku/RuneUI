//! Custom declarations and per-element computed token inheritance.

use std::sync::Arc;

use ui_core::foundation::collections::FastMap;

use crate::pending::TokenList;
use crate::property::Declaration;
use crate::symbol::CustomProperty;
use crate::variable::VariableSet;

/// An unregistered custom property's specified tokens or supported CSS-wide keyword.
#[derive(Clone, Debug, PartialEq)]
pub enum CustomPropertyValue {
    Tokens(TokenList),
    Initial,
    Inherit,
    Unset,
}

/// One named custom-property declaration in the ordinary stylesheet cascade.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomPropertyDeclaration {
    name: CustomProperty,
    value: CustomPropertyValue,
}

impl CustomPropertyDeclaration {
    /// Normalize sole supported CSS-wide keywords in token values.
    pub fn new(name: CustomProperty, value: CustomPropertyValue) -> Self {
        let value = match value {
            CustomPropertyValue::Tokens(ref tokens) => match tokens.keyword() {
                Some("initial") => CustomPropertyValue::Initial,
                Some("inherit") => CustomPropertyValue::Inherit,
                Some("unset") => CustomPropertyValue::Unset,
                _ => value,
            },
            value => value,
        };
        Self { name, value }
    }

    pub const fn name(&self) -> CustomProperty {
        self.name
    }

    pub fn value(&self) -> &CustomPropertyValue {
        &self.value
    }
}

/// Shared computed tokens, including private guaranteed-invalid entries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputedCustomProperties(Arc<FastMap<CustomProperty, Option<TokenList>>>);

impl ComputedCustomProperties {
    /// Valid computed tokens; an empty list is valid, absent/invalid values are None.
    pub fn get(&self, name: CustomProperty) -> Option<&TokenList> {
        self.lookup(name).and_then(Option::as_ref)
    }

    pub(crate) fn lookup(&self, name: CustomProperty) -> Option<&Option<TokenList>> {
        self.0.get(&name)
    }

    pub(crate) fn resolve<'a>(
        declarations: impl IntoIterator<Item = &'a Declaration>,
        variables: &VariableSet,
        parent: Option<&Self>,
    ) -> Self {
        let mut winners = FastMap::default();
        for declaration in declarations {
            if let Declaration::Custom(declaration) = declaration {
                winners.insert(declaration.name(), declaration.value());
            }
        }
        let mut computed = parent.cloned().unwrap_or_default();
        if winners.is_empty() {
            return computed;
        }
        let mut local = Vec::new();
        let values = Arc::make_mut(&mut computed.0);
        for (name, value) in winners {
            let value = match value {
                CustomPropertyValue::Tokens(tokens) => {
                    local.push((name, tokens));
                    None
                }
                CustomPropertyValue::Initial => None,
                CustomPropertyValue::Inherit | CustomPropertyValue::Unset => {
                    parent.and_then(|parent| parent.get(name)).cloned()
                }
            };
            values.insert(name, value);
        }
        let indices: FastMap<_, _> = local
            .iter()
            .enumerate()
            .map(|(index, (name, _))| (*name, index))
            .collect();
        let dependencies: Vec<Vec<usize>> = local
            .iter()
            .map(|(_, tokens)| {
                let mut names = Vec::new();
                tokens.references(&mut names);
                names
                    .into_iter()
                    .filter_map(|name| indices.get(&name).copied())
                    .collect()
            })
            .collect();
        let (order, cyclic) = dependency_order(&dependencies);
        for index in order {
            if cyclic[index] {
                continue;
            }
            let (name, tokens) = local[index];
            let value = tokens.substituted(&computed, variables).ok();
            Arc::make_mut(&mut computed.0).insert(name, value);
        }
        computed
    }
}

fn dependency_order(dependencies: &[Vec<usize>]) -> (Vec<usize>, Vec<bool>) {
    let mut visited = vec![false; dependencies.len()];
    let mut order = Vec::with_capacity(dependencies.len());
    let mut reverse = vec![Vec::new(); dependencies.len()];
    for (source, targets) in dependencies.iter().enumerate() {
        for &target in targets {
            reverse[target].push(source);
        }
        if visited[source] {
            continue;
        }
        visited[source] = true;
        let mut stack = vec![(source, 0)];
        while let Some((node, next)) = stack.last_mut() {
            if let Some(&target) = dependencies[*node].get(*next) {
                *next += 1;
                if !visited[target] {
                    visited[target] = true;
                    stack.push((target, 0));
                }
            } else {
                order.push(*node);
                stack.pop();
            }
        }
    }
    visited.fill(false);
    let mut cyclic = vec![false; dependencies.len()];
    for &source in order.iter().rev() {
        if visited[source] {
            continue;
        }
        visited[source] = true;
        let mut stack = vec![source];
        let mut component = Vec::new();
        while let Some(node) = stack.pop() {
            component.push(node);
            for &target in &reverse[node] {
                if !visited[target] {
                    visited[target] = true;
                    stack.push(target);
                }
            }
        }
        if component.len() > 1 || dependencies[source].contains(&source) {
            for node in component {
                cyclic[node] = true;
            }
        }
    }
    (order, cyclic)
}
