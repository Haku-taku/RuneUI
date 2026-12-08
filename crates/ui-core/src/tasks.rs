//! Owner-scoped local tasks. Spawning queues work; only the host polls it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Condvar, Mutex};
use std::task::Waker;

/// Why a local task could not be submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnError {
    /// This context has no local task runtime.
    Unavailable,
    /// The owner or its runtime has ended.
    OwnerClosed,
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "local tasks are unavailable in this context",
            Self::OwnerClosed => "the task owner has closed",
        })
    }
}

impl std::error::Error for SpawnError {}

/// A cloneable submission capability, not ownership of the owner's lifetime.
#[derive(Clone, Default)]
pub struct TaskScope {
    owner: Option<Rc<Owner>>,
}

impl TaskScope {
    pub(crate) fn closed() -> Self {
        Self {
            owner: Some(Rc::new(Owner {
                runtime: Weak::new(),
                closed: Cell::new(true),
                tasks: RefCell::default(),
                children: RefCell::default(),
            })),
        }
    }

    /// Queue a non-Send UI-thread future. Dropping the returned handle does not
    /// cancel it. The host polls only after the submitting transaction returns.
    pub fn spawn(
        &self,
        future: impl Future<Output = ()> + 'static,
    ) -> Result<TaskHandle, SpawnError> {
        let owner = self.owner.as_ref().ok_or(SpawnError::Unavailable)?;
        if owner.closed.get() {
            return Err(SpawnError::OwnerClosed);
        }
        let state = owner.runtime.upgrade().ok_or(SpawnError::OwnerClosed)?;
        if state.closed.get() {
            return Err(SpawnError::OwnerClosed);
        }
        let identity = state.next.get();
        state.next.set(identity + 1);
        let finished = Rc::new(Cell::new(false));
        let completion = Completion(Rc::clone(&finished));
        let ready = Arc::clone(&state.ready);
        let (runnable, task) = async_task::Builder::new().metadata(identity).spawn_local(
            move |_| async move {
                let completion = completion;
                future.await;
                drop(completion);
            },
            move |runnable| ready.schedule(runnable),
        );
        let control = Rc::new(Cancellation {
            identity,
            cancelled: Cell::new(false),
            waker: runnable.waker(),
        });
        {
            let mut tasks = owner.tasks.borrow_mut();
            tasks.retain(|task| task.strong_count() != 0);
            tasks.push(Rc::downgrade(&control));
        }
        state.tasks.borrow_mut().insert(
            identity,
            Registration {
                task,
                owner: Rc::clone(owner),
                control: Rc::clone(&control),
                finished,
            },
        );
        runnable.schedule();
        Ok(TaskHandle { control })
    }
}

/// Explicit cancellation. Ignoring or dropping a handle leaves ownership with
/// the runtime until completion, cancellation or owner teardown.
#[derive(Clone)]
pub struct TaskHandle {
    control: Rc<Cancellation>,
}

impl TaskHandle {
    /// Cancel before the next poll. A currently running poll is not preempted.
    /// External side effects already submitted by the future are not undone.
    pub fn cancel(&self) {
        self.control.cancel();
    }
}

struct Cancellation {
    identity: u64,
    cancelled: Cell<bool>,
    waker: Waker,
}

impl Cancellation {
    fn cancel(&self) {
        if !self.cancelled.replace(true) {
            self.waker.wake_by_ref();
        }
    }
}

struct Owner {
    runtime: Weak<LocalState>,
    closed: Cell<bool>,
    tasks: RefCell<Vec<Weak<Cancellation>>>,
    children: RefCell<Vec<Weak<Owner>>>,
}

impl Owner {
    fn revoke(&self) {
        if self.closed.replace(true) {
            return;
        }
        let tasks = self.tasks.take();
        let children = self.children.take();
        for task in tasks.into_iter().filter_map(|task| task.upgrade()) {
            task.cancel();
        }
        for child in children.into_iter().filter_map(|child| child.upgrade()) {
            child.revoke();
        }
    }
}

/// Engine lifetime guard. Author capabilities never keep this guard alive.
#[doc(hidden)]
pub struct TaskOwner {
    scope: TaskScope,
}

impl TaskOwner {
    pub fn revoke_scope(scope: &TaskScope) {
        if let Some(owner) = &scope.owner {
            owner.revoke();
        }
    }

    pub fn new(parent: &TaskScope) -> Self {
        let Some(parent) = &parent.owner else {
            return Self {
                scope: TaskScope::default(),
            };
        };
        let owner = Rc::new(Owner {
            runtime: parent.runtime.clone(),
            closed: Cell::new(parent.closed.get()),
            tasks: RefCell::default(),
            children: RefCell::default(),
        });
        let mut children = parent.children.borrow_mut();
        children.retain(|child| child.strong_count() != 0);
        children.push(Rc::downgrade(&owner));
        Self {
            scope: TaskScope { owner: Some(owner) },
        }
    }

    pub fn scope(&self) -> TaskScope {
        self.scope.clone()
    }

    pub fn revoke(&self) {
        if let Some(owner) = &self.scope.owner {
            owner.revoke();
        }
    }
}

impl Drop for TaskOwner {
    fn drop(&mut self) {
        self.revoke();
    }
}

#[derive(Default)]
pub(crate) struct MountedTasks {
    parent: RefCell<TaskScope>,
    owners: RefCell<crate::foundation::collections::FastMap<crate::Id, TaskOwner>>,
    replacements: RefCell<crate::foundation::collections::FastMap<crate::Id, TaskOwner>>,
    suppressed: RefCell<crate::foundation::collections::FastSet<crate::Id>>,
}

pub(crate) struct TaskCheckpoint {
    starts: crate::foundation::collections::FastMap<crate::Id, TaskCheckpointOwner>,
    replacements: crate::foundation::collections::FastMap<crate::Id, TaskCheckpointOwner>,
}

struct TaskCheckpointOwner {
    owner: Option<Weak<Owner>>,
    next_task: u64,
}

impl TaskCheckpointOwner {
    fn new(owner: &TaskOwner) -> Self {
        Self {
            owner: owner.scope.owner.as_ref().map(Rc::downgrade),
            next_task: owner
                .scope
                .owner
                .as_ref()
                .and_then(|owner| owner.runtime.upgrade())
                .map_or(u64::MAX, |runtime| runtime.next.get()),
        }
    }

    fn restore(&self, owner: &TaskOwner) -> bool {
        match (&self.owner, &owner.scope.owner) {
            (None, None) => true,
            (Some(previous), Some(owner)) if previous.ptr_eq(&Rc::downgrade(owner)) => {
                for task in owner.tasks.borrow().iter().filter_map(Weak::upgrade) {
                    if task.identity >= self.next_task {
                        task.cancel();
                    }
                }
                true
            }
            _ => false,
        }
    }
}

impl MountedTasks {
    pub(crate) fn checkpoint(&self) -> TaskCheckpoint {
        TaskCheckpoint {
            starts: self
                .owners
                .borrow()
                .iter()
                .map(|(path, owner)| (*path, TaskCheckpointOwner::new(owner)))
                .collect(),
            replacements: self
                .replacements
                .borrow()
                .iter()
                .map(|(path, owner)| (*path, TaskCheckpointOwner::new(owner)))
                .collect(),
        }
    }

    pub(crate) fn rollback(&self, checkpoint: TaskCheckpoint) {
        self.replacements.borrow_mut().retain(|path, owner| {
            checkpoint
                .replacements
                .get(path)
                .is_some_and(|previous| previous.restore(owner))
        });
        self.owners.borrow_mut().retain(|path, owner| {
            checkpoint
                .starts
                .get(path)
                .is_some_and(|previous| previous.restore(owner))
        });
    }

    pub(crate) fn renew(&self, path: crate::Id) {
        self.replacements
            .borrow_mut()
            .entry(path)
            .or_insert_with(|| TaskOwner::new(&self.parent.borrow()));
    }

    pub(crate) fn commit(&self) {
        let replacements = self.replacements.take();
        for (path, owner) in replacements {
            let previous = self.owners.borrow_mut().insert(path, owner);
            drop(previous);
        }
    }

    pub(crate) fn attach(&self, parent: TaskScope) {
        *self.parent.borrow_mut() = parent;
    }

    pub(crate) fn scope(&self, path: crate::Id) -> TaskScope {
        if let Some(owner) = self.replacements.borrow().get(&path) {
            return owner.scope();
        }
        if self.suppressed.borrow().contains(&path) {
            return TaskScope::closed();
        }
        let parent = self.parent.borrow();
        if parent.owner.is_none() {
            return TaskScope::default();
        }
        self.owners
            .borrow_mut()
            .entry(path)
            .or_insert_with(|| TaskOwner::new(&parent))
            .scope()
    }

    pub(crate) fn remove(&self, path: crate::Id) {
        self.suppressed.borrow_mut().remove(&path);
        let replacement = self.replacements.borrow_mut().remove(&path);
        drop(replacement);
        let owner = self.owners.borrow_mut().remove(&path);
        drop(owner);
    }

    pub(crate) fn suppress(&self, path: crate::Id, suppressed: bool) {
        if suppressed {
            self.suppressed.borrow_mut().insert(path);
            let owner = self.owners.borrow_mut().remove(&path);
            drop(owner);
        } else {
            self.suppressed.borrow_mut().remove(&path);
        }
    }

    pub(crate) fn close(&self) {
        self.suppressed.borrow_mut().clear();
        let replacements = self.replacements.take();
        drop(replacements);
        let owners = self.owners.take();
        drop(owners);
        *self.parent.borrow_mut() = TaskScope::closed();
    }
}

struct Completion(Rc<Cell<bool>>);

impl Drop for Completion {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

struct Registration {
    task: async_task::Task<(), u64>,
    owner: Rc<Owner>,
    control: Rc<Cancellation>,
    finished: Rc<Cell<bool>>,
}

struct Ready {
    queue: Mutex<VecDeque<async_task::Runnable<u64>>>,
    available: Condvar,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Ready {
    fn schedule(&self, runnable: async_task::Runnable<u64>) {
        self.queue
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push_back(runnable);
        self.available.notify_one();
        (self.wake)();
    }

    fn pop(&self) -> Option<async_task::Runnable<u64>> {
        self.queue
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pop_front()
    }
}

struct LocalState {
    next: Cell<u64>,
    closed: Cell<bool>,
    polling: Cell<bool>,
    ready: Arc<Ready>,
    tasks: RefCell<HashMap<u64, Registration>>,
}

/// Host polling port. Its local registry and futures never leave this thread.
#[doc(hidden)]
pub struct TaskDriver {
    state: Rc<LocalState>,
    owner: TaskOwner,
}

#[doc(hidden)]
#[derive(Clone)]
pub struct TaskPoll {
    state: Weak<LocalState>,
}

impl TaskPoll {
    pub fn poll(&self, budget: usize) -> usize {
        self.state
            .upgrade()
            .map_or(0, |state| poll_ready(&state, budget))
    }
}

impl TaskDriver {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let state = Rc::new(LocalState {
            next: Cell::new(0),
            closed: Cell::new(false),
            polling: Cell::new(false),
            ready: Arc::new(Ready {
                queue: Mutex::default(),
                available: Condvar::new(),
                wake: Arc::new(wake),
            }),
            tasks: RefCell::default(),
        });
        let owner = TaskOwner {
            scope: TaskScope {
                owner: Some(Rc::new(Owner {
                    runtime: Rc::downgrade(&state),
                    closed: Cell::new(false),
                    tasks: RefCell::default(),
                    children: RefCell::default(),
                })),
            },
        };
        Self { state, owner }
    }

    pub fn scope(&self) -> TaskScope {
        self.owner.scope()
    }

    pub fn poller(&self) -> TaskPoll {
        TaskPoll {
            state: Rc::downgrade(&self.state),
        }
    }

    pub fn has_ready(&self) -> bool {
        !self
            .state
            .ready
            .queue
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty()
    }

    pub fn poll(&mut self, budget: usize) -> usize {
        poll_ready(&self.state, budget)
    }

    pub fn close(&mut self) {
        if self.state.closed.replace(true) {
            return;
        }
        self.owner.revoke();
        let registrations = self.state.tasks.take();
        let finished: Vec<_> = registrations
            .values()
            .map(|entry| Rc::clone(&entry.finished))
            .collect();
        drop(registrations);
        while finished.iter().any(|finished| !finished.get()) {
            let runnable = {
                let mut queue = self
                    .state
                    .ready
                    .queue
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                while queue.is_empty() {
                    queue = self
                        .state
                        .ready
                        .available
                        .wait(queue)
                        .unwrap_or_else(|error| error.into_inner());
                }
                queue.pop_front()
            };
            drop(runnable);
        }
        while let Some(runnable) = self.state.ready.pop() {
            drop(runnable);
        }
    }
}

impl Drop for TaskDriver {
    fn drop(&mut self) {
        self.close();
    }
}

fn poll_ready(state: &LocalState, budget: usize) -> usize {
    if state.closed.get() || state.polling.replace(true) {
        return 0;
    }
    let polling = Polling(&state.polling);
    let mut polled = 0;
    while polled < budget {
        let Some(runnable) = state.ready.pop() else {
            break;
        };
        let identity = *runnable.metadata();
        let cancelled = state
            .tasks
            .borrow()
            .get(&identity)
            .is_none_or(|entry| entry.control.cancelled.get() || entry.owner.closed.get());
        if cancelled {
            let entry = state.tasks.borrow_mut().remove(&identity);
            drop(entry);
        }
        runnable.run();
        let finished = state
            .tasks
            .borrow()
            .get(&identity)
            .is_some_and(|entry| entry.task.is_finished());
        if finished {
            let entry = state.tasks.borrow_mut().remove(&identity);
            drop(entry);
        }
        polled += 1;
    }
    drop(polling);
    polled
}

struct Polling<'a>(&'a Cell<bool>);

impl Drop for Polling<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, poll_fn};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Poll;

    struct DropThread(Rc<RefCell<Vec<std::thread::ThreadId>>>);

    impl Drop for DropThread {
        fn drop(&mut self) {
            self.0.borrow_mut().push(std::thread::current().id());
        }
    }

    #[test]
    fn local_tasks_queue_wakes_and_bound_self_waking_work() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = Arc::clone(&wakes);
        let mut driver = TaskDriver::new(move || {
            wake_count.fetch_add(1, Ordering::Relaxed);
        });
        let scope = driver.scope();
        let value = Rc::new(Cell::new(0));
        let output = Rc::clone(&value);
        let ready = Arc::new(AtomicUsize::new(0));
        let input = Arc::clone(&ready);
        let saved = Rc::new(RefCell::new(None));
        let waker = Rc::clone(&saved);
        drop(
            scope
                .spawn(async move {
                    poll_fn(move |context| {
                        *waker.borrow_mut() = Some(context.waker().clone());
                        if input.load(Ordering::Acquire) == 0 {
                            Poll::Pending
                        } else {
                            Poll::Ready(())
                        }
                    })
                    .await;
                    output.set(1);
                })
                .unwrap(),
        );
        assert_eq!(value.get(), 0);
        assert_eq!(driver.poll(8), 1);
        assert_eq!(value.get(), 0);
        assert!(!driver.has_ready());

        let wake = saved.borrow_mut().take().unwrap();
        std::thread::spawn(move || {
            ready.store(1, Ordering::Release);
            wake.wake();
        })
        .join()
        .unwrap();
        assert_eq!(value.get(), 0);
        assert_eq!(driver.poll(8), 1);
        assert_eq!(value.get(), 1);
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        assert!(driver.state.tasks.borrow().is_empty());

        let turns = Rc::new(Cell::new(0));
        let polls = Rc::clone(&turns);
        let handle = scope
            .spawn(poll_fn(move |context| {
                polls.set(polls.get() + 1);
                context.waker().wake_by_ref();
                Poll::Pending
            }))
            .unwrap();
        let output = Rc::clone(&value);
        drop(
            scope
                .spawn(async move {
                    output.set(2);
                })
                .unwrap(),
        );
        assert_eq!(driver.poll(4), 4);
        assert_eq!(turns.get(), 3);
        assert_eq!(value.get(), 2);
        assert!(driver.has_ready());
        handle.cancel();
        handle.cancel();
        driver.poll(4);
        assert_eq!(turns.get(), 3);
        assert!(!driver.has_ready());

        let cancel = Rc::new(RefCell::new(None::<TaskHandle>));
        let during_poll = Rc::clone(&cancel);
        let poller = driver.poller();
        let polls = Rc::new(Cell::new(0));
        let count = Rc::clone(&polls);
        let handle = scope
            .spawn(poll_fn(move |_| {
                count.set(count.get() + 1);
                assert_eq!(poller.poll(8), 0);
                during_poll.borrow().as_ref().unwrap().cancel();
                Poll::Pending
            }))
            .unwrap();
        *cancel.borrow_mut() = Some(handle);
        let output = Rc::clone(&value);
        drop(scope.spawn(async move { output.set(3) }).unwrap());
        driver.poll(8);
        assert_eq!(polls.get(), 1);
        assert_eq!(value.get(), 3);
        assert!(!driver.has_ready());
    }

    #[test]
    fn nested_build_rollback_preserves_previously_staged_task_replacements() {
        let mut driver = TaskDriver::new(|| {});
        let mounts = MountedTasks::default();
        mounts.attach(driver.scope());
        let path = crate::Id::str("staged-task-owner");
        let outer = mounts.checkpoint();
        mounts.renew(path);
        let scope = mounts.scope(path);
        let completed = Rc::new(Cell::new(0));
        let first = Rc::clone(&completed);
        drop(
            scope
                .spawn(async move { first.set(first.get() + 1) })
                .unwrap(),
        );
        let inner = mounts.checkpoint();
        let rejected = Rc::clone(&completed);
        drop(scope.spawn(async move { rejected.set(100) }).unwrap());
        mounts.rollback(inner);
        mounts.commit();
        driver.poll(8);
        assert_eq!(
            completed.get(),
            1,
            "only work preceding the inner checkpoint survives"
        );
        assert!(
            scope.spawn(async {}).is_ok(),
            "the earlier replacement remains live"
        );
        mounts.rollback(outer);
        assert!(matches!(
            scope.spawn(async {}),
            Err(SpawnError::OwnerClosed)
        ));
    }

    #[test]
    fn owner_revocation_and_teardown_destroy_pending_futures_on_the_ui_thread() {
        let mut driver = TaskDriver::new(|| {});
        let process = driver.scope();
        let owner = TaskOwner::new(&process);
        let old = owner.scope();
        let child = TaskOwner::new(&old);
        let drops = Rc::new(RefCell::new(Vec::new()));
        let guard = DropThread(Rc::clone(&drops));
        let saved = Rc::new(RefCell::new(None));
        let waker = Rc::clone(&saved);
        drop(
            child
                .scope()
                .spawn(async move {
                    let guard = guard;
                    poll_fn(move |context| {
                        *waker.borrow_mut() = Some(context.waker().clone());
                        Poll::<()>::Pending
                    })
                    .await;
                    drop(guard);
                })
                .unwrap(),
        );
        driver.poll(1);
        let late = saved.borrow_mut().take().unwrap();
        drop(owner);
        assert!(matches!(old.spawn(async {}), Err(SpawnError::OwnerClosed)));
        assert!(matches!(
            child.scope().spawn(async {}),
            Err(SpawnError::OwnerClosed)
        ));
        driver.poll(8);
        assert_eq!(&*drops.borrow(), &[std::thread::current().id()]);
        let replacement = TaskOwner::new(&process);
        let guard = DropThread(Rc::clone(&drops));
        drop(
            replacement
                .scope()
                .spawn(async move {
                    let guard = guard;
                    pending::<()>().await;
                    drop(guard);
                })
                .unwrap(),
        );
        driver.poll(1);
        drop(driver);
        std::thread::spawn(move || late.wake()).join().unwrap();
        assert_eq!(&*drops.borrow(), &[std::thread::current().id(); 2]);
        assert!(matches!(
            process.spawn(async {}),
            Err(SpawnError::OwnerClosed)
        ));
        assert!(matches!(
            TaskScope::default().spawn(async {}),
            Err(SpawnError::Unavailable)
        ));

        let mut driver = TaskDriver::new(|| {});
        let saved = Rc::new(RefCell::new(None));
        let registration = Rc::clone(&saved);
        let guard = DropThread(Rc::clone(&drops));
        drop(
            driver
                .scope()
                .spawn(async move {
                    let guard = guard;
                    poll_fn(move |context| {
                        *registration.borrow_mut() = Some(context.waker().clone());
                        Poll::<()>::Pending
                    })
                    .await;
                    drop(guard);
                })
                .unwrap(),
        );
        driver.poll(1);
        let wake = saved.borrow_mut().take().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let wake_barrier = Arc::clone(&barrier);
        let thread = std::thread::spawn(move || {
            wake_barrier.wait();
            wake.wake();
        });
        barrier.wait();
        driver.close();
        thread.join().unwrap();
        assert_eq!(&*drops.borrow(), &[std::thread::current().id(); 3]);
        assert!(!driver.has_ready());
    }
}
