//! Mount-local event bindings, published with a successful retained build.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::Id;
use crate::foundation::collections::FastMap;

/// Why an event could not reach a live, committed handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventError {
    Unbound,
    Closed,
    Cycle,
    DuringBuild,
}

impl std::fmt::Display for EventError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unbound => "event declaration has not been mounted",
            Self::Closed => "event binding has closed",
            Self::Cycle => "event forwarding contains a cycle",
            Self::DuringBuild => "events cannot be invoked during view construction",
        })
    }
}

impl std::error::Error for EventError {}

/// An event declaration, or a weak capability to one mounted event endpoint.
///
/// Event fields opt into binding through `#[ui(events)]`. A declaration cannot
/// be invoked until the engine binds a private copy to a mount.
pub struct EventHandler<T: 'static>(EventValue<T>);

enum EventValue<T: 'static> {
    Declaration(Rc<dyn Fn(T)>),
    Bound(Weak<EventSlot<T>>),
}

struct EventSlot<T: 'static> {
    current: RefCell<Option<EventHandler<T>>>,
}

impl<T: 'static> EventHandler<T> {
    pub fn new(action: impl Fn(T) + 'static) -> Self {
        Self(EventValue::Declaration(Rc::new(action)))
    }

    /// Invoke the latest committed implementation, without keeping a slot borrowed.
    pub fn try_emit(&self, value: T) -> Result<(), EventError> {
        if EVENT_BUILD_DEPTH.with(|depth| depth.get() > 0) {
            return Err(EventError::DuringBuild);
        }
        let mut action = self.clone();
        let mut visited = smallvec::SmallVec::<[*const EventSlot<T>; 4]>::new();
        loop {
            match action.0 {
                EventValue::Declaration(implementation) => {
                    if visited.is_empty() {
                        return Err(EventError::Unbound);
                    }
                    implementation(value);
                    return Ok(());
                }
                EventValue::Bound(slot) => {
                    if visited.contains(&slot.as_ptr()) {
                        return Err(EventError::Cycle);
                    }
                    visited.push(slot.as_ptr());
                    let slot = slot.upgrade().ok_or(EventError::Closed)?;
                    action = slot.current.borrow().clone().ok_or(EventError::Closed)?;
                }
            }
        }
    }

    /// Report an invalid event capability; use `try_emit` for an expected close race.
    pub fn emit(&self, value: T) {
        if let Err(error) = self.try_emit(value) {
            log::warn!("event was not delivered: {error}");
        }
    }
}

impl<T: 'static> Clone for EventHandler<T> {
    fn clone(&self) -> Self {
        Self(match &self.0 {
            EventValue::Declaration(action) => EventValue::Declaration(action.clone()),
            EventValue::Bound(slot) => EventValue::Bound(slot.clone()),
        })
    }
}

impl<T: 'static> PartialEq for EventHandler<T> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (EventValue::Declaration(left), EventValue::Declaration(right)) => {
                Rc::ptr_eq(left, right)
            }
            (EventValue::Bound(left), EventValue::Bound(right)) => Weak::ptr_eq(left, right),
            _ => false,
        }
    }
}

impl<T: 'static> std::fmt::Debug for EventHandler<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EventHandler")
    }
}

/// Prepare event-bearing values without mutating the caller's declaration.
pub trait EventProps: Sized {
    fn bind_events(&self, bindings: &mut EventBindings, field: Id) -> Self;

    /// Compare data and interaction capabilities, excluding event implementation values.
    fn same_view(&self, other: &Self) -> bool;
}

impl<T: 'static> EventProps for EventHandler<T> {
    fn bind_events(&self, bindings: &mut EventBindings, field: Id) -> Self {
        let key = (bindings.namespace.with(field), TypeId::of::<T>());
        let previous = bindings
            .previous
            .as_ref()
            .and_then(|mount| mount.slots.get(&key));
        let (slot, endpoint) = match previous.and_then(|endpoint| {
            endpoint
                .value
                .clone()
                .downcast::<EventSlot<T>>()
                .ok()
                .map(|slot| (slot, endpoint.clone()))
        }) {
            Some(previous) => previous,
            None => {
                let slot = Rc::new(EventSlot {
                    current: RefCell::new(None),
                });
                let closing = slot.clone();
                let endpoint = Rc::new(EventEndpoint {
                    value: slot.clone(),
                    close: Box::new(move || Box::new(closing.current.take())),
                });
                (slot, endpoint)
            }
        };
        let bound = Self(EventValue::Bound(Rc::downgrade(&slot)));
        if bindings.slots.insert(key, endpoint).is_some() {
            log::error!("event adapter reused a field path in one mount");
        }
        // Replaying committed props must not install a forwarding call to itself.
        if self != &bound {
            let action = self.clone();
            bindings.updates.push(Box::new(move || {
                Box::new(slot.current.replace(Some(action)))
            }));
        }
        bound
    }

    fn same_view(&self, _other: &Self) -> bool {
        true
    }
}

impl<T: EventProps> EventProps for Option<T> {
    fn bind_events(&self, bindings: &mut EventBindings, field: Id) -> Self {
        self.as_ref()
            .map(|value| value.bind_events(bindings, field))
    }

    fn same_view(&self, other: &Self) -> bool {
        match (self, other) {
            (Some(left), Some(right)) => left.same_view(right),
            (None, None) => true,
            _ => false,
        }
    }
}

struct EventEndpoint {
    value: Rc<dyn Any>,
    close: Box<dyn Fn() -> Box<dyn Any>>,
}

type Slots = FastMap<(Id, TypeId), Rc<EventEndpoint>>;
type EventUpdate = Box<dyn FnOnce() -> Box<dyn Any>>;

struct EventMount {
    slots: Slots,
}

/// A private candidate mount exposed to generated and custom property adapters.
pub struct EventBindings {
    path: Id,
    namespace: Id,
    previous: Option<Rc<EventMount>>,
    slots: Slots,
    updates: Vec<EventUpdate>,
}

impl EventBindings {
    pub fn nested<R>(&mut self, field: Id, build: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.namespace;
        self.namespace = previous.with(field);
        let result = build(self);
        self.namespace = previous;
        result
    }
}

#[derive(Default)]
pub(crate) struct EventRuntime {
    mounts: RefCell<FastMap<Id, Rc<EventMount>>>,
    pending: RefCell<Vec<EventChange>>,
}

enum EventChange {
    Bind(EventBindings),
    Remove(Id),
}

thread_local! {
    static EVENT_BUILD_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub(crate) struct EventBuildGuard;

impl EventBuildGuard {
    pub(crate) fn enter() -> Self {
        EVENT_BUILD_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for EventBuildGuard {
    fn drop(&mut self) {
        EVENT_BUILD_DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}

impl EventRuntime {
    pub(crate) fn prepare(&self, path: Id) -> EventBindings {
        let previous = self.mounts.borrow().get(&path).cloned();
        EventBindings {
            path,
            namespace: Id::str("events"),
            previous,
            slots: Slots::default(),
            updates: Vec::new(),
        }
    }

    pub(crate) fn stage(&self, bindings: EventBindings) {
        self.pending.borrow_mut().push(EventChange::Bind(bindings));
    }
    pub(crate) fn checkpoint(&self) -> usize {
        self.pending.borrow().len()
    }

    pub(crate) fn rollback(&self, checkpoint: usize) {
        let discarded = self.pending.borrow_mut().split_off(checkpoint);
        drop(discarded);
    }

    pub(crate) fn commit(&self) {
        let pending = self.pending.take();
        let mut retired: Vec<Box<dyn Any>> = Vec::new();
        for change in pending {
            match change {
                EventChange::Bind(bindings) => {
                    for update in bindings.updates {
                        retired.push(update());
                    }
                    let previous = self.mounts.borrow_mut().insert(
                        bindings.path,
                        Rc::new(EventMount {
                            slots: bindings.slots,
                        }),
                    );
                    if let Some(previous) = &previous {
                        let mounts = self.mounts.borrow();
                        let current = mounts.get(&bindings.path);
                        for (key, slot) in &previous.slots {
                            if current.and_then(|mount| mount.slots.get(key)).is_none() {
                                retired.push((slot.close)());
                            }
                        }
                    }
                    retired.push(Box::new(previous));
                    retired.push(Box::new(bindings.previous));
                }
                EventChange::Remove(path) => {
                    let removed = self.mounts.borrow_mut().remove(&path);
                    if let Some(mount) = &removed {
                        for slot in mount.slots.values() {
                            retired.push((slot.close)());
                        }
                    }
                    retired.push(Box::new(removed));
                }
            }
        }
        // Destructors can invoke user code; publish the complete batch before dropping it.
        drop(retired);
    }

    pub(crate) fn remove(&self, path: Id) {
        self.pending.borrow_mut().push(EventChange::Remove(path));
    }

    pub(crate) fn close(&self) {
        let mounts = self.mounts.take();
        let pending = self.pending.take();
        let retired: Vec<_> = mounts
            .values()
            .flat_map(|mount| mount.slots.values())
            .map(|slot| (slot.close)())
            .collect();
        drop((retired, mounts, pending));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind<T: 'static>(
        runtime: &EventRuntime,
        path: &'static str,
        source: &EventHandler<T>,
    ) -> EventHandler<T> {
        let mut candidate = runtime.prepare(Id::str(path));
        let bound = source.bind_events(&mut candidate, Id::str("action"));
        runtime.stage(candidate);
        bound
    }

    #[test]
    fn event_mounts_isolate_forwarding_and_close_without_retaining_captures() {
        let runtime = EventRuntime::default();
        let other = EventRuntime::default();
        let calls = Rc::new(Cell::new(0));
        let captured = calls.clone();
        let declaration = EventHandler::new(move |value| captured.set(value));
        assert_eq!(declaration.try_emit(1), Err(EventError::Unbound));
        let left = bind(&runtime, "left", &declaration);
        let right = bind(&runtime, "right", &declaration);
        let separate = bind(&other, "left", &declaration);
        let forwarded = bind(&runtime, "forward", &left);
        runtime.commit();
        other.commit();
        let updated = EventHandler::new({
            let calls = calls.clone();
            move |value| calls.set(value + 10)
        });
        bind(&runtime, "left", &updated);
        runtime.commit();
        forwarded.try_emit(2).unwrap();
        assert_eq!(calls.get(), 12);
        right.try_emit(3).unwrap();
        assert_eq!(calls.get(), 3);
        separate.try_emit(4).unwrap();
        assert_eq!(calls.get(), 4);
        bind(&runtime, "left", &left);
        runtime.commit();
        left.try_emit(5).unwrap();
        assert_eq!(calls.get(), 15, "replay must not forward to itself");
        runtime.remove(Id::str("forward"));
        runtime.commit();
        assert_eq!(forwarded.try_emit(6), Err(EventError::Closed));
        left.try_emit(6).unwrap();
        assert_eq!(
            calls.get(),
            16,
            "closing a receiver cannot close its upstream"
        );
        let forwarded = bind(&runtime, "forward", &left);
        runtime.commit();
        bind(&runtime, "left", &forwarded);
        runtime.commit();
        assert_eq!(left.try_emit(6), Err(EventError::Cycle));
        runtime.remove(Id::str("left"));
        runtime.commit();
        assert_eq!(forwarded.try_emit(7), Err(EventError::Closed));
        let replacement = bind(&runtime, "left", &updated);
        runtime.commit();
        assert_eq!(left.try_emit(8), Err(EventError::Closed));
        replacement.try_emit(9).unwrap();
        assert_eq!(calls.get(), 19);
        {
            let _building = EventBuildGuard::enter();
            assert_eq!(right.try_emit(10), Err(EventError::DuringBuild));
        }
        let reentrant = Rc::new(RefCell::new(None::<EventHandler<usize>>));
        let reentered = reentrant.clone();
        let recursive = bind(
            &runtime,
            "recursive",
            &EventHandler::new(move |remaining| {
                if remaining > 0 {
                    let next = reentered.borrow().as_ref().unwrap().clone();
                    next.try_emit(remaining - 1).unwrap();
                }
            }),
        );
        *reentrant.borrow_mut() = Some(recursive.clone());
        runtime.commit();
        recursive.try_emit(3).unwrap();
        runtime.close();
        other.close();
        assert_eq!(right.try_emit(11), Err(EventError::Closed));
        drop((declaration, updated));
        assert_eq!(
            Rc::strong_count(&calls),
            1,
            "external handles must not retain user closures"
        );
    }

    #[test]
    fn event_checkpoints_restore_candidates_and_publish_before_capture_drop() {
        struct InspectOnDrop {
            handle: EventHandler<()>,
            calls: Rc<Cell<usize>>,
        }
        impl Drop for InspectOnDrop {
            fn drop(&mut self) {
                self.handle.try_emit(()).unwrap();
                assert_eq!(
                    self.calls.get(),
                    2,
                    "capture drop observes the complete commit"
                );
            }
        }
        let runtime = EventRuntime::default();
        let calls = Rc::new(Cell::new(0));
        let sibling = bind(
            &runtime,
            "sibling",
            &EventHandler::new({
                let calls = calls.clone();
                move |_| calls.set(1)
            }),
        );
        runtime.commit();
        let inspection = InspectOnDrop {
            handle: sibling,
            calls: calls.clone(),
        };
        let left = bind(
            &runtime,
            "left",
            &EventHandler::new(move |_| {
                let _inspection = &inspection;
            }),
        );
        runtime.commit();
        let outer = runtime.checkpoint();
        bind(&runtime, "left", &EventHandler::new(|()| {}));
        let inner = runtime.checkpoint();
        let rejected = bind(&runtime, "rejected", &EventHandler::new(|()| {}));
        runtime.rollback(inner);
        assert_eq!(rejected.try_emit(()), Err(EventError::Closed));
        bind(
            &runtime,
            "sibling",
            &EventHandler::new({
                let calls = calls.clone();
                move |()| calls.set(2)
            }),
        );
        runtime.commit();
        left.try_emit(()).unwrap();
        assert_eq!(calls.get(), 2);
        let replacement = bind(&runtime, "rejected", &EventHandler::new(|()| {}));
        runtime.rollback(outer);
        assert_eq!(replacement.try_emit(()), Err(EventError::Closed));
    }
}
