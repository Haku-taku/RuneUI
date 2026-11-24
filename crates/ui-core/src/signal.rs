//! Reactive cells: the state a template reads and an event writes.
//!
//! A signal is a cheap handle to one cell in a store the app owns; a component
//! reads it while declaring, and the host or an event handler writes it. Cells
//! are keyed by `(declaration path, part)`, so a component's own state survives
//! re-declaration and is shared by every node that keeps the same path.

use std::any::Any;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::collections::FastMap;
use crate::id::Id;
use crate::memo::Recorder;

struct Cell {
    value: Box<dyn Any>,
    version: u64,
}

/// Cells shared by every template in one tree.
///
/// The app (or the host adapter) owns one for the life of a window, the same
/// way it owns the [`crate::AnimStore`]. A write bumps the store's clock and
/// raises `changed`; the host re-renders when it sees that flag.
#[derive(Default)]
pub struct SignalStore {
    cells: FastMap<Id, Cell>,
    clock: u64,
    changed: bool,
    /// Where signal reads are recorded, installed by the build context.
    observer: Option<Rc<RefCell<Recorder>>>,
}

/// A store handles can share.
pub type SharedSignals = Rc<RefCell<SignalStore>>;

impl SignalStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A store to hand to [`crate::Cx::attach_signals`] and to `Signal::new`.
    pub fn shared() -> SharedSignals {
        Rc::new(RefCell::new(Self::new()))
    }

    /// Whether any cell changed since the last [`Self::take_changed`].
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Whether any cell changed, clearing the flag.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Install the recorder that a template's reads are attributed to.
    pub(crate) fn set_observer(&mut self, recorder: Rc<RefCell<Recorder>>) {
        self.observer = Some(recorder);
    }

    /// The version of the cell at `id`; zero when no cell exists.
    pub(crate) fn version(&self, id: Id) -> u64 {
        self.cells.get(&id).map_or(0, |cell| cell.version)
    }

    /// Drop every cell. The app calls this when its whole state is replaced.
    pub fn clear(&mut self) {
        self.cells.clear();
        self.changed = true;
        self.clock += 1;
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// A cheap handle to one cell; cloning shares the cell.
///
/// The value is erased inside the store; a handle that finds another type in
/// its cell panics, which is a component bug rather than a runtime condition.
pub struct Signal<T> {
    store: SharedSignals,
    id: Id,
    _ty: PhantomData<fn() -> T>,
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        Self {
            store: Rc::clone(&self.store),
            id: self.id,
            _ty: PhantomData,
        }
    }
}

impl<T> std::fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signal").field("id", &self.id).finish()
    }
}

impl<T: 'static> Signal<T> {
    /// The cell at `id`, created by `init` on first use.
    pub fn new(store: &SharedSignals, id: Id, init: impl FnOnce() -> T) -> Self {
        {
            let mut state = store.borrow_mut();
            if let Some(cell) = state.cells.get(&id) {
                assert!(
                    cell.value.is::<T>(),
                    "signal {id:?} already holds another type"
                );
            } else {
                state.cells.insert(
                    id,
                    Cell {
                        value: Box::new(init()),
                        version: 0,
                    },
                );
            }
        }
        Self {
            store: Rc::clone(store),
            id,
            _ty: PhantomData,
        }
    }

    /// The cell's id, which is the declaration path plus the part.
    pub fn id(&self) -> Id {
        self.id
    }

    /// Read through a closure; clone out with [`Self::get`] when that is cheaper.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let state = self.store.borrow();
        let cell = state
            .cells
            .get(&self.id)
            .expect("a signal cell outlives its handles");
        // The read is a dependency of the component being declared, not of the host.
        if let Some(recorder) = &state.observer
            && let Ok(mut recorder) = recorder.try_borrow_mut()
        {
            recorder.push_signal(self.id, cell.version);
        }
        f(cell
            .value
            .downcast_ref::<T>()
            .expect("a signal handle reads its own type"))
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// The version of the last write; zero until the cell is first written.
    pub fn version(&self) -> u64 {
        self.store.borrow().version(self.id)
    }

    pub fn set(&self, value: T) {
        let mut state = self.store.borrow_mut();
        state.clock += 1;
        let version = state.clock;
        let cell = state
            .cells
            .get_mut(&self.id)
            .expect("a signal cell outlives its handles");
        cell.value = Box::new(value);
        cell.version = version;
        state.changed = true;
    }

    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let mut state = self.store.borrow_mut();
        state.clock += 1;
        let version = state.clock;
        let cell = state
            .cells
            .get_mut(&self.id)
            .expect("a signal cell outlives its handles");
        f(cell
            .value
            .downcast_mut::<T>()
            .expect("a signal handle reads its own type"));
        cell.version = version;
        state.changed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_keeps_its_value_and_reports_writes() {
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 0i32);
        assert_eq!(count.get(), 0);
        assert_eq!(count.version(), 0);
        assert!(!store.borrow().changed());

        count.set(3);
        assert_eq!(count.get(), 3);
        assert!(count.version() > 0);
        assert!(store.borrow_mut().take_changed());
        assert!(!store.borrow().changed());

        count.update(|n| *n += 1);
        assert_eq!(count.get(), 4);

        // The same key hands out the same cell.
        let again = Signal::new(&store, Id::str("count"), || 99i32);
        assert_eq!(again.get(), 4);
        assert!(store.borrow_mut().take_changed());
    }
}
