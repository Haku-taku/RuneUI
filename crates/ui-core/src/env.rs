//! A layered environment inherited through the declaration tree.
//!
//! A layer carries one opaque parameter value plus typed context properties.
//! The engine only inherits and looks them up; the layer above interprets the
//! parameter it installed, and every property type is owned by its consumer.

use std::any::{Any, TypeId};
use std::sync::{Arc, OnceLock};

use crate::foundation::collections::FastMap;

/// A set of typed context properties one layer sets.
///
/// The map is allocated on first use, so a layer that sets nothing pays nothing.
/// Values are shared behind `Arc`, which lets a resolved snapshot reuse them.
#[derive(Clone, Default)]
pub struct Props {
    values: FastMap<TypeId, Arc<dyn Any>>,
}

impl Props {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the value for `T`; setting it twice keeps the last.
    pub fn set<T: 'static>(&mut self, value: T) -> &mut Self {
        self.values.insert(TypeId::of::<T>(), Arc::new(value));
        self
    }

    /// The value for `T` in this set, ignoring enclosing layers.
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.values
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn clone_shared(&self) -> Self {
        let mut out = Self::new();
        for (id, value) in &self.values {
            out.values.insert(*id, Arc::clone(value));
        }
        out
    }

    pub(crate) fn contains_type(&self, key: TypeId) -> bool {
        self.values.contains_key(&key)
    }

    pub(crate) fn absorb(&mut self, other: &Self) {
        for (id, value) in &other.values {
            self.values.insert(*id, Arc::clone(value));
        }
    }
}

/// One layer of the scope chain: its parameters, its context, and the enclosing scope.
pub struct Env {
    parent: Option<Arc<Env>>,
    params: Arc<dyn Any + Send + Sync>,
    /// Only the properties this layer sets; `None` for a layer that sets none.
    props: Option<Arc<Props>>,
    /// Nearest-wins union of this layer and its ancestors, built on first read.
    resolved: OnceLock<Arc<Props>>,
}

impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Env")
            .field("properties", &self.props.as_ref().map(|p| p.values.len()))
            .finish_non_exhaustive()
    }
}

impl Env {
    /// Push a layer; `None` starts a chain, which is what a top-level call passes.
    pub fn with<P: 'static + Send + Sync>(parent: Option<Arc<Env>>, params: P) -> Arc<Env> {
        Self::layered(parent, params, None)
    }

    /// A layer that sets typed properties beside its opaque parameter.
    pub fn with_props<P: 'static + Send + Sync>(
        parent: Option<Arc<Env>>,
        params: P,
        props: Props,
    ) -> Arc<Env> {
        Self::layered(parent, params, Some(Arc::new(props)))
    }

    fn layered<P: 'static + Send + Sync>(
        parent: Option<Arc<Env>>,
        params: P,
        props: Option<Arc<Props>>,
    ) -> Arc<Env> {
        Arc::new(Env {
            parent,
            params: Arc::new(params),
            props,
            resolved: OnceLock::new(),
        })
    }

    /// Re-layer an existing scope's parameters onto a new parent, keeping the chain intact.
    ///
    /// A `Scoped` container needs this: the scope it opens is defined by its own value, but
    /// it must still see whatever its ancestors said.
    pub fn relayer(&self, parent: Option<Arc<Env>>) -> Arc<Env> {
        Arc::new(Env {
            parent,
            params: self.params.clone(),
            props: self.props.clone(),
            resolved: OnceLock::new(),
        })
    }

    /// The root a top-level call may pass; it carries no parameters at all.
    pub fn root() -> Arc<Env> {
        Env::with(None, ())
    }

    /// The nearest layer whose parameters are a `P`; a type mismatch is skipped, not an error.
    pub fn find<P: 'static>(&self) -> Option<&P> {
        let mut cur = Some(self);
        while let Some(env) = cur {
            if let Some(p) = env.params.downcast_ref::<P>() {
                return Some(p);
            }
            cur = env.parent.as_deref();
        }
        None
    }

    /// The nearest layer that sets property `T`; other properties keep inheriting.
    pub fn property<T: 'static>(&self) -> Option<&T> {
        let mut cur = Some(self);
        while let Some(env) = cur {
            if let Some(value) = env.props.as_deref().and_then(Props::get::<T>) {
                return Some(value);
            }
            cur = env.parent.as_deref();
        }
        None
    }

    /// The property `T` this layer sets itself, ignoring every ancestor.
    ///
    /// A consumer that walks the chain to build an ordered path (style ancestry)
    /// needs each layer's own fact; [`property`](Self::property) would collapse
    /// the chain to the nearest value.
    pub fn own_property<T: 'static>(&self) -> Option<&T> {
        self.props.as_deref().and_then(Props::get::<T>)
    }

    /// This layer and its ancestors merged nearest-wins, built once per layer.
    ///
    /// A `Cx` snapshots this so a control's property reads do not walk the chain.
    pub fn resolved_props(&self) -> Arc<Props> {
        self.resolved
            .get_or_init(|| {
                let mut flat = match &self.parent {
                    Some(parent) => parent.resolved_props().clone_shared(),
                    None => Props::new(),
                };
                if let Some(own) = &self.props {
                    flat.absorb(own);
                }
                Arc::new(flat)
            })
            .clone()
    }

    pub fn parent(&self) -> Option<&Arc<Env>> {
        self.parent.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct A(u32);
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct B(u32);

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct C(u32);

    #[test]
    fn the_nearest_layer_of_the_matching_type_wins() {
        let root = Env::root();
        let outer = Env::with(Some(root.clone()), A(1));
        let middle = Env::with(Some(outer.clone()), B(2));
        let inner = Env::with(Some(middle.clone()), A(3));
        assert_eq!(inner.find::<A>(), Some(&A(3)));
        assert_eq!(middle.find::<A>(), Some(&A(1)));
        assert_eq!(middle.find::<B>(), Some(&B(2)));
        assert_eq!(root.find::<A>(), None);
        assert!(inner.parent().is_some());
    }

    #[test]
    fn the_nearest_layer_sets_one_property_and_the_rest_inherit() {
        let mut base = Props::new();
        base.set(A(1)).set(B(2));
        let mut over = Props::new();
        over.set(A(3));
        let root = Env::with_props(None, (), base);
        let inner = Env::with_props(Some(root.clone()), (), over);

        assert_eq!(inner.property::<A>(), Some(&A(3)));
        assert_eq!(inner.property::<B>(), Some(&B(2)));
        assert_eq!(root.property::<A>(), Some(&A(1)));
        assert_eq!(inner.property::<u8>(), None);
        assert_eq!(inner.own_property::<A>(), Some(&A(3)));
        assert_eq!(
            inner.own_property::<B>(),
            None,
            "own_property must not walk the chain"
        );
    }

    #[test]
    fn a_resolved_snapshot_is_built_once_and_keeps_nearest_wins() {
        let mut base = Props::new();
        base.set(A(1)).set(B(2));
        let mut over = Props::new();
        over.set(A(3));
        let root = Env::with_props(None, (), base);
        let inner = Env::with_props(Some(root), (), over);

        let first = inner.resolved_props();
        let second = inner.resolved_props();
        assert!(Arc::ptr_eq(&first, &second), "the snapshot must be cached");
        assert_eq!(first.get::<A>(), Some(&A(3)));
        assert_eq!(first.get::<B>(), Some(&B(2)));
    }

    #[test]
    fn relayer_keeps_properties_and_takes_the_new_parent() {
        let mut props = Props::new();
        props.set(A(7));
        let original = Env::with_props(Some(Env::root()), B(1), props);
        let other = Env::with(Some(Env::root()), C(9));
        let relaid = original.relayer(Some(other));

        assert_eq!(relaid.property::<A>(), Some(&A(7)));
        assert_eq!(relaid.find::<B>(), Some(&B(1)));
        assert_eq!(relaid.find::<C>(), Some(&C(9)));
    }
}
