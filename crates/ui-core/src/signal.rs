//! Reactive cells: the state a template reads and an event writes.
//!
//! A signal is a cheap handle to one cell in a store the app owns; a component
//! reads it while declaring, and the host or an event handler writes it. Cells
//! are keyed by `(declaration path, part)`, so a component's own state survives
//! re-declaration and is shared by every node that keeps the same path.

use std::any::Any;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::rc::Rc;

use crate::collections::{FastMap, FastSet};
use crate::id::Id;
use crate::memo::{Dep, Recorder};

struct Cell {
    value: Box<dyn Any>,
    version: u64,
    /// Signal versions this memo saw on its last computation.
    dependencies: Vec<(Id, u64)>,
    memo: Option<MemoCompute>,
}

impl Cell {
    fn new(value: Box<dyn Any>) -> Self {
        Self {
            value,
            version: 0,
            dependencies: Vec::new(),
            memo: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct MemoCompute {
    compute: Rc<dyn Fn() -> Box<dyn Any>>,
    equal: Rc<dyn Fn(&dyn Any, &dyn Any) -> bool>,
}

impl MemoCompute {
    fn new<T: Clone + PartialEq + 'static>(compute: impl Fn() -> T + 'static) -> Self {
        Self {
            compute: Rc::new(move || Box::new(compute())),
            equal: Rc::new(|left, right| {
                matches!(
                    (left.downcast_ref::<T>(), right.downcast_ref::<T>()),
                    (Some(left), Some(right)) if left == right
                )
            }),
        }
    }
}

/// Cells shared by every template in one tree.
///
/// The app (or the host adapter) owns one for the life of a window, the same
/// way it owns the [`crate::AnimStore`]. A write bumps the store's clock and
/// marks the scopes that read the cell; a write before the first build only
/// raises `changed`.
#[derive(Default)]
pub struct SignalStore {
    cells: FastMap<Id, Cell>,
    clock: u64,
    changed: bool,
    /// Where signal reads are recorded, installed by the build context.
    observer: Option<Rc<RefCell<Recorder>>>,
    /// Scopes that read each signal, so a write can queue only those scopes.
    subscribers: FastMap<Id, FastSet<Id>>,
    /// Reverse of `subscribers`, so a scope can replace what it read last build.
    scope_signals: FastMap<Id, FastSet<Id>>,
    /// Scopes a write has marked for the next build.
    dirty_scopes: FastSet<Id>,
    /// Cells whose writes change only what the style pass resolves, such as providers.
    style_sources: FastSet<Id>,
    /// A style source moved, so the next frame owes one style pass and no rebuild.
    style_changed: bool,
    /// A build has run, so a signal with no subscriber really has no reader.
    built: bool,
    /// Memo cells currently computing, innermost last, with the reads so far.
    computing: Vec<(Id, Vec<(Id, u64)>)>,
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
        self.changed || self.style_changed || !self.dirty_scopes.is_empty()
    }

    /// Whether any cell changed, clearing the flag and taking dirty scopes.
    pub fn take_changed(&mut self) -> bool {
        let dirty = self.take_dirty_scopes();
        self.take_full_build_request() | self.take_style_changed() | !dirty.is_empty()
    }

    /// Take a request not covered by a scope rebuild or a style pass.
    pub(crate) fn take_full_build_request(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Record that a cell whose writes only re-resolve styles requests a pass.
    ///
    /// A provider cell is read after the build, by the style pass, so no scope
    /// subscribes to it; the frame must still run once to read the new value.
    pub(crate) fn register_style_source(&mut self, id: Id) {
        self.style_sources.insert(id);
    }

    /// Whether a style source moved since the last build.
    pub fn style_changed(&self) -> bool {
        self.style_changed
    }

    /// The style pass consumes only its own request, not a pending full build.
    pub(crate) fn take_style_changed(&mut self) -> bool {
        std::mem::take(&mut self.style_changed)
    }

    /// Record that a scope which read `id` must run on the next frame.
    pub(crate) fn mark_scope_dirty(&mut self, id: Id) {
        let mut pending = vec![id];
        let mut visited = FastSet::default();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            pending.extend(self.cells.iter().filter_map(|(memo_id, cell)| {
                (cell.memo.is_some() && cell.dependencies.iter().any(|(read, _)| *read == id))
                    .then_some(*memo_id)
            }));
            if self.style_sources.contains(&id) {
                self.style_changed = true;
            }
            match self.subscribers.get(&id) {
                Some(scopes) if !scopes.is_empty() => {
                    self.dirty_scopes.extend(scopes.iter().copied());
                }
                None | Some(_) if !self.built => self.changed = true,
                _ => {}
            }
        }
    }

    /// The scopes signal writes have marked dirty, taking the queue.
    pub(crate) fn take_dirty_scopes(&mut self) -> FastSet<Id> {
        std::mem::take(&mut self.dirty_scopes)
    }

    /// Forget what every scope read; a build re-registers the live tree's reads.
    pub(crate) fn clear_subscriptions(&mut self) {
        self.subscribers.clear();
        self.scope_signals.clear();
    }

    /// Register the signal reads of one retained scope, replacing what it read before.
    pub(crate) fn subscribe_scope(&mut self, scope: Id, deps: &[Dep]) {
        if let Some(old) = self.scope_signals.remove(&scope) {
            for id in old {
                let Some(scopes) = self.subscribers.get_mut(&id) else {
                    continue;
                };
                scopes.remove(&scope);
                if scopes.is_empty() {
                    self.subscribers.remove(&id);
                }
            }
        }
        for dep in deps {
            if let Dep::Signal(id, _) = dep {
                self.subscribers.entry(*id).or_default().insert(scope);
                self.scope_signals.entry(scope).or_default().insert(*id);
            }
        }
    }

    /// Install the recorder that a template's reads are attributed to.
    pub(crate) fn set_observer(&mut self, recorder: Rc<RefCell<Recorder>>) {
        self.observer = Some(recorder);
    }

    /// Stop attributing reads to `recorder`. A build has now run, so a write to a
    /// signal with no subscriber no longer asks for a frame.
    pub(crate) fn end_observer(&mut self, recorder: &Rc<RefCell<Recorder>>) {
        if self
            .observer
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, recorder))
        {
            self.observer = None;
        }
        self.built = true;
    }

    /// The version of the cell at `id`; zero when no cell exists.
    pub(crate) fn version(&self, id: Id) -> u64 {
        self.cells.get(&id).map_or(0, |cell| cell.version)
    }

    /// Attribute a read to the innermost memo and to the declaration recorder.
    fn note_read(&mut self, id: Id, version: u64) {
        if let Some((_, dependencies)) = self.computing.last_mut()
            && !dependencies.iter().any(|(read, _)| *read == id)
        {
            dependencies.push((id, version));
        }
        if let Some(recorder) = &self.observer
            && let Ok(mut recorder) = recorder.try_borrow_mut()
        {
            // 根函数在组件作用域外的读取由 reconciler 单独订阅。
            if let Some(scope) = recorder.component_scope() {
                self.subscribers.entry(id).or_default().insert(scope);
                self.scope_signals.entry(scope).or_default().insert(id);
            }
            recorder.push_signal_dep(id, version);
        }
    }

    fn bump(&mut self, id: Id) {
        self.clock += 1;
        let version = self.clock;
        if let Some(cell) = self.cells.get_mut(&id) {
            cell.version = version;
        }
    }

    /// Prepare a memo for its first computation.
    pub(crate) fn init_memo(&mut self, id: Id, memo: MemoCompute) -> MemoCompute {
        let cell = self
            .cells
            .entry(id)
            .or_insert_with(|| Cell::new(Box::new(())));
        cell.memo = Some(memo.clone());
        memo
    }

    /// Whether `id` is a stale memo; if so, the caller opens a computation frame.
    pub(crate) fn begin_memo(&mut self, id: Id) -> Option<MemoCompute> {
        let cell = self.cells.get(&id)?;
        let memo = cell.memo.clone()?;
        if self.memo_stale(id, &mut std::collections::HashSet::new()) {
            Some(memo)
        } else {
            None
        }
    }

    /// A memo is stale when a recorded version moved or a memo it read is stale.
    fn memo_stale(&self, id: Id, visiting: &mut std::collections::HashSet<Id>) -> bool {
        if !visiting.insert(id) {
            return false;
        }
        let Some(cell) = self.cells.get(&id) else {
            return false;
        };
        cell.dependencies.iter().any(|(read, version)| {
            self.version(*read) != *version
                || self
                    .cells
                    .get(read)
                    .and_then(|cell| cell.memo.as_ref())
                    .is_some_and(|_| self.memo_stale(*read, visiting))
        })
    }

    /// Close the innermost memo computation and store its result.
    pub(crate) fn finish_memo(
        &mut self,
        id: Id,
        value: Box<dyn Any>,
        equal: &Rc<dyn Fn(&dyn Any, &dyn Any) -> bool>,
    ) -> bool {
        let (_, dependencies) = self.computing.pop().unwrap_or((id, Vec::new()));
        let Some(cell) = self.cells.get_mut(&id) else {
            return false;
        };
        let previous = std::mem::replace(&mut cell.value, Box::new(()));
        let changed = !equal(&*previous, &*value);
        cell.value = value;
        cell.dependencies = dependencies;
        if changed {
            self.bump(id);
        }
        changed
    }

    /// Drop every cell. The app calls this when its whole state is replaced.
    pub fn clear(&mut self) {
        self.cells.clear();
        self.changed = true;
        // The cells are gone, so no pending provider value is left to read; the build
        // that follows re-declares every provider instead of styling against nothing.
        self.style_changed = false;
        self.clock += 1;
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Mark this store as changed without writing a cell.
    pub(crate) fn invalidate(&mut self) {
        self.changed = true;
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

pub fn translation_signal_id() -> Id {
    Id::of("translation-source")
}

/// A component-local signal. The handle is typed, but the store keys it by a
/// scope-qualified hash and type tag, so the same explicit key in two scopes
/// cannot reach the same cell.
pub struct State<T> {
    inner: Signal<T>,
}

impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> PartialEq for State<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T: 'static> std::fmt::Debug for State<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("id", &self.inner.id())
            .finish()
    }
}

impl<T: 'static> State<T> {
    pub(crate) fn new(
        store: &SharedSignals,
        scope: Id,
        key: impl Hash,
        init: impl FnOnce() -> T,
    ) -> Self {
        let key = key_of::<T>(scope, key, "state");
        Self {
            inner: Signal::new(store, key, init),
        }
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.inner.get()
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.inner.with(f)
    }

    pub fn set(&self, value: T) {
        self.inner.set(value)
    }

    pub fn update(&self, f: impl FnOnce(&mut T)) {
        self.inner.update(f)
    }
}

/// A derived value. It is a signal cell whose writer recomputes from the cells
/// its closure read; readers see the same `get` / `with` contract as `Signal`.
pub struct Memo<T> {
    inner: Signal<T>,
}

impl<T> Clone for Memo<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> PartialEq for Memo<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T: 'static> std::fmt::Debug for Memo<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memo")
            .field("id", &self.inner.id())
            .finish()
    }
}

impl<T: Clone + PartialEq + 'static> Memo<T> {
    pub(crate) fn new(
        store: &SharedSignals,
        scope: Id,
        key: impl Hash,
        compute: impl Fn() -> T + 'static,
    ) -> Self {
        let id = key_of::<T>(scope, key, "memo");
        let memo = MemoCompute::new(compute);
        let compute = {
            let mut state = store.borrow_mut();
            state.init_memo(id, memo)
        };
        let equal = Rc::clone(&compute.equal);
        store.borrow_mut().computing.push((id, Vec::new()));
        let value = (compute.compute)();
        store.borrow_mut().finish_memo(id, value, &equal);
        Self {
            inner: Signal::from_cell(store, id),
        }
    }

    pub fn from_signal(inner: Signal<T>) -> Self {
        Self { inner }
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.refresh();
        self.inner.get()
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.refresh();
        self.inner.with(f)
    }

    /// The version of the last value change.
    pub fn version(&self) -> u64 {
        self.refresh();
        self.inner.version()
    }

    /// Recompute when a signal this memo read moved past the version it saw.
    fn refresh(&self) {
        loop {
            let pending = {
                let mut state = self.inner.store.borrow_mut();
                state
                    .cells
                    .get(&self.inner.id)
                    .and_then(|cell| cell.memo.clone())
                    .filter(|_| state.begin_memo(self.inner.id).is_some())
            };
            let Some(compute) = pending else {
                break;
            };
            let equal = Rc::clone(&compute.equal);
            self.inner
                .store
                .borrow_mut()
                .computing
                .push((self.inner.id, Vec::new()));
            let value = (compute.compute)();
            self.inner
                .store
                .borrow_mut()
                .finish_memo(self.inner.id, value, &equal);
        }
    }
}

fn key_of<T: 'static>(scope: Id, key: impl Hash, kind: &'static str) -> Id {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::any::TypeId::of::<T>().hash(&mut hasher);
    kind.hash(&mut hasher);
    key.hash(&mut hasher);
    scope.hash(&mut hasher);
    Id::of(HasherValue(hasher.finish()))
}

struct HasherValue(u64);

impl Hash for HasherValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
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

impl<T> PartialEq for Signal<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.store, &other.store) && self.id == other.id
    }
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

/// A cell version one post-build reader saw.
///
/// A scope that reads a signal subscribes and is rebuilt on a write. A pass that
/// reads values after the build — the style pass reading a provider — must instead
/// notice the write itself, so it keeps the version it saw and compares it later.
#[derive(Clone)]
pub struct SignalStamp {
    store: SharedSignals,
    id: Id,
    version: u64,
}

impl SignalStamp {
    /// Whether the cell was written since this stamp was taken.
    pub fn changed(&self) -> bool {
        self.version != self.store.borrow().version(self.id)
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
                state.cells.insert(id, Cell::new(Box::new(init())));
            }
        }
        Self {
            store: Rc::clone(store),
            id,
            _ty: PhantomData,
        }
    }

    pub fn from_cell(store: &SharedSignals, id: Id) -> Self {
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
        let mut state = self.store.borrow_mut();
        let version = state.version(self.id);
        state.note_read(self.id, version);
        let cell = state
            .cells
            .get(&self.id)
            .expect("a signal cell outlives its handles");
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

    /// Read the current value without recording a read.
    ///
    /// Post-build consumers — the style pass reading a provider, a host reading a
    /// preference — must see the latest value without subscribing a scope.
    pub fn peek(&self) -> T
    where
        T: Clone,
    {
        self.peek_with(T::clone)
    }

    /// Borrow the current value for a call without recording a read.
    pub fn peek_with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let state = self.store.borrow();
        let cell = state
            .cells
            .get(&self.id)
            .expect("a signal cell outlives its handles");
        f(cell
            .value
            .downcast_ref::<T>()
            .expect("a signal handle reads its own type"))
    }

    /// The version of the last write; zero until the cell is first written.
    pub fn version(&self) -> u64 {
        self.store.borrow().version(self.id)
    }

    /// The current version, to compare after a later write without subscribing.
    pub fn stamp(&self) -> SignalStamp {
        SignalStamp {
            store: Rc::clone(&self.store),
            id: self.id,
            version: self.version(),
        }
    }

    pub fn set(&self, value: T) {
        let mut state = self.store.borrow_mut();
        let cell = state
            .cells
            .get_mut(&self.id)
            .expect("a signal cell outlives its handles");
        cell.value = Box::new(value);
        state.bump(self.id);
        state.mark_scope_dirty(self.id);
    }

    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let mut state = self.store.borrow_mut();
        let cell = state
            .cells
            .get_mut(&self.id)
            .expect("a signal cell outlives its handles");
        f(cell
            .value
            .downcast_mut::<T>()
            .expect("a signal handle reads its own type"));
        state.bump(self.id);
        state.mark_scope_dirty(self.id);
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

    #[test]
    fn a_write_with_no_subscriber_does_not_request_a_frame() {
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 0i32);
        let recorder = Rc::new(RefCell::new(Recorder::default()));
        {
            let mut state = store.borrow_mut();
            state.set_observer(Rc::clone(&recorder));
            state.end_observer(&recorder);
        }

        count.set(1);
        assert!(
            !store.borrow().changed(),
            "nothing read the cell, so no frame is owed"
        );

        let scope = Id::str("reader");
        {
            recorder.borrow_mut().begin_component_at(scope);
            store.borrow_mut().set_observer(Rc::clone(&recorder));
            assert_eq!(count.get(), 1);
            recorder.borrow_mut().end_component(false);
        }

        count.set(2);
        assert!(store.borrow().changed());
        assert!(store.borrow_mut().take_dirty_scopes().contains(&scope));
    }

    #[test]
    fn a_memo_recomputes_only_after_a_dependency_moves() {
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 2i32);
        let reads = Rc::new(RefCell::new(0));
        let memo = Memo::new(&store, Id::str("scope"), "doubled", {
            let count = count.clone();
            let reads = Rc::clone(&reads);
            move || {
                *reads.borrow_mut() += 1;
                count.get() * 2
            }
        });
        assert_eq!(memo.get(), 4);
        assert_eq!(*reads.borrow(), 1);
        assert_eq!(memo.get(), 4);
        assert_eq!(*reads.borrow(), 1, "a clean memo must not recompute");

        let scope = Id::str("memo-reader");
        let version = memo.version();
        store
            .borrow_mut()
            .subscribe_scope(scope, &[Dep::Signal(memo.inner.id(), version)]);
        store.borrow_mut().built = true;
        store.borrow_mut().take_changed();
        count.set(3);
        assert!(
            store.borrow_mut().take_dirty_scopes().contains(&scope),
            "启动阶段建立的 memo 也必须唤醒它的读取作用域"
        );
        assert_eq!(memo.get(), 6);
        assert_eq!(*reads.borrow(), 2);
    }

    #[test]
    fn a_memo_whose_value_held_does_not_dirty_its_readers() {
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 2i32);
        let parity = Memo::new(&store, Id::str("scope"), "parity", {
            let count = count.clone();
            move || count.get() % 2
        });
        let version = parity.version();
        count.set(4);
        assert_eq!(parity.get(), 0);
        assert_eq!(parity.version(), version, "an equal memo keeps its version");
    }

    #[test]
    fn a_memo_of_a_memo_recomputes_in_order() {
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 2i32);
        let doubled = Memo::new(&store, Id::str("scope"), "doubled", {
            let count = count.clone();
            move || count.get() * 2
        });
        let quadrupled = Memo::new(&store, Id::str("scope"), "quadrupled", {
            let doubled = doubled.clone();
            move || doubled.get() * 2
        });
        assert_eq!(quadrupled.get(), 8);
        count.set(3);
        assert_eq!(quadrupled.get(), 12);
    }
}
