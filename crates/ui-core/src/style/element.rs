use std::cell::RefCell;
use std::rc::Rc;

use crate::foundation::collections::FastMap;
use crate::foundation::id::{Id, NodeId};
use crate::view::{Class, Role, StateSet, StyleFacts};

#[doc(hidden)]
#[derive(Clone)]
pub struct StyleTreeNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub facts: StyleFacts,
    pub state: StateSet,
}

#[doc(hidden)]
#[derive(Clone)]
pub struct StyleTree {
    nodes: Rc<FastMap<NodeId, StyleTreeNode>>,
    siblings: Rc<FastMap<NodeId, (Option<NodeId>, Option<NodeId>)>>,
    facts: FastMap<NodeId, StyleFacts>,
}

impl StyleTree {
    pub fn new(nodes: impl IntoIterator<Item = StyleTreeNode>) -> Self {
        let nodes: FastMap<_, _> = nodes.into_iter().map(|node| (node.id, node)).collect();
        let mut siblings = FastMap::default();
        for node in nodes.values() {
            for (index, child) in node.children.iter().enumerate() {
                let previous = index
                    .checked_sub(1)
                    .and_then(|index| node.children.get(index));
                let next = node.children.get(index + 1);
                siblings.insert(*child, (previous.copied(), next.copied()));
            }
        }
        Self {
            nodes: Rc::new(nodes),
            siblings: Rc::new(siblings),
            facts: FastMap::default(),
        }
    }

    pub fn element<'a>(&'a self, id: NodeId, reads: &'a SelectorReads) -> Option<StyleElement<'a>> {
        self.nodes.get(&id).map(|node| StyleElement {
            tree: self,
            node,
            reads,
        })
    }

    pub(crate) fn update_facts(&mut self, id: NodeId, facts: StyleFacts) {
        if self.nodes.contains_key(&id) {
            self.facts.insert(id, facts);
        }
    }

    pub(crate) fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    fn facts(&self, id: NodeId) -> Option<&StyleFacts> {
        self.facts
            .get(&id)
            .or_else(|| self.nodes.get(&id).map(|node| &node.facts))
    }

    fn relation(&self, id: NodeId, relation: Relation) -> Option<NodeId> {
        let node = self.nodes.get(&id)?;
        let target = match relation {
            Relation::Parent => node.parent,
            Relation::PreviousSibling => self.siblings.get(&id).and_then(|siblings| siblings.0),
            Relation::NextSibling => self.siblings.get(&id).and_then(|siblings| siblings.1),
            Relation::FirstChild => node.children.first().copied(),
        };
        target.filter(|target| self.nodes.contains_key(target))
    }
}

/// Reads made by one style resolution, including failed fact and relation queries.
#[derive(Default)]
pub struct SelectorReads(RefCell<Vec<SelectorRead>>);

impl SelectorReads {
    pub fn finish(self) -> SelectorDependencies {
        let mut reads = self.0.into_inner();
        reads.sort_unstable_by_key(SelectorRead::query_key);
        reads.dedup();
        SelectorDependencies(reads.into())
    }
}

/// The selector inputs a previous style resolution actually observed.
#[derive(Clone, Default)]
pub struct SelectorDependencies(Rc<[SelectorRead]>);

impl SelectorDependencies {
    pub fn is_valid(&self, element: StyleElement<'_>) -> bool {
        self.0.iter().all(|read| read.is_valid(element.tree))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Relation {
    Parent,
    PreviousSibling,
    NextSibling,
    FirstChild,
}

#[derive(Clone, PartialEq)]
enum SelectorRead {
    Facts(NodeId, StyleFacts),
    States(NodeId, StateSet, StateSet),
    Class(NodeId, Class, bool),
    Role(NodeId, Option<Role>),
    Id(NodeId, Option<Id>),
    Relation(NodeId, Relation, Option<NodeId>),
}

impl SelectorRead {
    fn query_key(&self) -> (u32, u32, u8, u64) {
        let (id, kind, value) = match self {
            Self::Facts(id, _) => (*id, 0, 0),
            Self::States(id, mask, _) => (*id, 1, u64::from(mask.bits())),
            Self::Class(id, class, _) => (*id, 2, class.as_u64()),
            Self::Role(id, _) => (*id, 3, 0),
            Self::Id(id, _) => (*id, 4, 0),
            Self::Relation(id, relation, _) => (*id, 5, *relation as u64),
        };
        (id.index, id.generation, kind, value)
    }

    fn is_valid(&self, tree: &StyleTree) -> bool {
        match self {
            Self::Facts(id, facts) => tree.facts(*id).is_some_and(|current| current == facts),
            Self::States(id, mask, states) => tree
                .nodes
                .get(id)
                .is_some_and(|node| node.state.bits() & mask.bits() == states.bits()),
            Self::Class(id, class, present) => tree
                .facts(*id)
                .is_some_and(|facts| facts.classes.contains(class) == *present),
            Self::Role(id, role) => tree.facts(*id).is_some_and(|facts| facts.role == *role),
            Self::Id(id, value) => tree.facts(*id).is_some_and(|facts| facts.node_id == *value),
            Self::Relation(id, relation, target) => {
                tree.nodes.contains_key(id) && tree.relation(*id, *relation) == *target
            }
        }
    }
}

/// An immutable cursor over committed logical elements, independent of paint order.
#[derive(Clone, Copy)]
pub struct StyleElement<'a> {
    tree: &'a StyleTree,
    node: &'a StyleTreeNode,
    reads: &'a SelectorReads,
}

impl std::fmt::Debug for StyleElement<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StyleElement")
            .field("id", &self.id())
            .finish_non_exhaustive()
    }
}

impl<'a> StyleElement<'a> {
    pub fn with_reads<'b>(self, reads: &'b SelectorReads) -> StyleElement<'b>
    where
        'a: 'b,
    {
        StyleElement {
            tree: self.tree,
            node: self.node,
            reads,
        }
    }

    pub fn id(self) -> NodeId {
        self.node.id
    }

    pub fn facts(self) -> &'a StyleFacts {
        let facts = self.selector_facts();
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::Facts(self.id(), facts.clone()));
        facts
    }

    pub fn role(self) -> Option<Role> {
        let role = self.selector_facts().role;
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::Role(self.id(), role));
        role
    }

    pub fn node_id(self) -> Option<Id> {
        let value = self.selector_facts().node_id;
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::Id(self.id(), value));
        value
    }

    pub fn has_class(self, class: Class) -> bool {
        let present = self.selector_facts().classes.contains(&class);
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::Class(self.id(), class, present));
        present
    }

    pub fn state(self) -> StateSet {
        self.state_mask(StateSet::from_bits(u16::MAX))
    }

    pub fn state_mask(self, mask: StateSet) -> StateSet {
        let states = StateSet::from_bits(self.node.state.bits() & mask.bits());
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::States(self.id(), mask, states));
        states
    }

    pub fn has_state(self, state: StateSet) -> bool {
        self.state_mask(state).contains(state)
    }

    pub fn parent(self) -> Option<Self> {
        self.related(Relation::Parent)
    }

    pub fn previous_sibling(self) -> Option<Self> {
        self.related(Relation::PreviousSibling)
    }

    pub fn next_sibling(self) -> Option<Self> {
        self.related(Relation::NextSibling)
    }

    pub fn first_child(self) -> Option<Self> {
        self.related(Relation::FirstChild)
    }

    pub fn ancestors(self) -> impl Iterator<Item = Self> {
        std::iter::successors(self.parent(), |element| element.parent())
    }

    pub fn record_dependencies(self, dependencies: &SelectorDependencies) {
        self.reads.0.borrow_mut().extend_from_slice(&dependencies.0);
    }

    fn related(self, relation: Relation) -> Option<Self> {
        let target = self.tree.relation(self.id(), relation);
        self.reads
            .0
            .borrow_mut()
            .push(SelectorRead::Relation(self.id(), relation, target));
        target.and_then(|id| self.tree.element(id, self.reads))
    }

    fn selector_facts(self) -> &'a StyleFacts {
        self.tree.facts.get(&self.id()).unwrap_or(&self.node.facts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_selector_queries_keep_one_observation_and_preserve_invalidation() {
        let id = NodeId::from_raw(0, 0);
        let class = Class::str("active");
        let node = StyleTreeNode {
            id,
            parent: None,
            children: Vec::new(),
            facts: StyleFacts::default(),
            state: StateSet::NONE,
        };
        let tree = StyleTree::new([node.clone()]);
        let reads = SelectorReads::default();
        let element = tree.element(id, &reads).unwrap();
        for _ in 0..32 {
            assert!(!element.has_class(class));
            assert!(element.parent().is_none());
        }
        let dependencies = reads.finish();
        assert_eq!(
            dependencies.0.len(),
            2,
            "each immutable query is retained once"
        );
        let replay = SelectorReads::default();
        tree.element(id, &replay)
            .unwrap()
            .record_dependencies(&dependencies);
        tree.element(id, &replay)
            .unwrap()
            .record_dependencies(&dependencies);
        let replay = replay.finish();
        assert_eq!(replay.0.len(), 2, "replay preserves compact dependencies");
        assert!(replay.is_valid(tree.element(id, &SelectorReads::default()).unwrap()));
        let mut changed = node.clone();
        changed.facts.set_class(class, true);
        let changed = StyleTree::new([changed]);
        assert!(!replay.is_valid(changed.element(id, &SelectorReads::default()).unwrap()));
        let parent = NodeId::from_raw(1, 0);
        let mut child = node.clone();
        child.parent = Some(parent);
        let changed = StyleTree::new([
            child,
            StyleTreeNode {
                id: parent,
                children: vec![id],
                ..node
            },
        ]);
        assert!(!replay.is_valid(changed.element(id, &SelectorReads::default()).unwrap()));
    }
}
