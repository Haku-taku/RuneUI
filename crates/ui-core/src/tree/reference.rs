//! Explicit element bindings, independent of selector ids and declaration routes.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use crate::foundation::id::NodeId;

/// A persistent author handle attached to one live element at a time.
#[derive(Clone, Debug, Default)]
pub struct ElementRef {
    mounts: Rc<RefCell<Vec<Weak<Binding>>>>,
}

impl PartialEq for ElementRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.mounts, &other.mounts)
    }
}

/// Why an element binding cannot resolve in the requesting runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetError {
    Unbound,
    DuplicateBinding,
    WrongRuntime,
    Removed,
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unbound => "element reference is unbound",
            Self::DuplicateBinding => "element reference has multiple live bindings",
            Self::WrongRuntime => "element reference belongs to another runtime",
            Self::Removed => "element reference mount was removed or replaced",
        })
    }
}

impl std::error::Error for TargetError {}

#[derive(Debug)]
struct Binding {
    runtime: Weak<()>,
    node: NodeId,
}

pub(crate) struct MountedRef {
    reference: ElementRef,
    binding: Rc<Binding>,
}

pub(crate) struct TargetRequest {
    reference: ElementRef,
    mount: Result<Option<Weak<Binding>>, TargetError>,
}

pub(crate) struct MountedTarget {
    reference: ElementRef,
    mount: Weak<Binding>,
}

impl MountedTarget {
    pub(crate) fn resolve(&self, runtime: &Rc<()>) -> Result<NodeId, TargetError> {
        let binding = self.mount.upgrade().ok_or(TargetError::Removed)?;
        let current = self.reference.binding(runtime)?;
        if !Rc::ptr_eq(&binding, &current) {
            return Err(TargetError::Removed);
        }
        Ok(binding.node)
    }
}

impl TargetRequest {
    pub(crate) fn resolve(&self, runtime: &Rc<()>) -> Result<NodeId, TargetError> {
        match &self.mount {
            Err(error) => Err(*error),
            Ok(None) => self.reference.resolve(runtime),
            Ok(Some(mount)) => {
                let binding = mount.upgrade().ok_or(TargetError::Removed)?;
                let current = self.reference.binding(runtime)?;
                if !Rc::ptr_eq(&binding, &current) {
                    return Err(TargetError::Removed);
                }
                Ok(binding.node)
            }
        }
    }
}

impl ElementRef {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn mount(&self, runtime: &Rc<()>, node: NodeId) -> MountedRef {
        let binding = Rc::new(Binding {
            runtime: Rc::downgrade(runtime),
            node,
        });
        let mut mounts = self.mounts.borrow_mut();
        mounts.retain(|mount| mount.strong_count() != 0);
        mounts.push(Rc::downgrade(&binding));
        MountedRef {
            reference: self.clone(),
            binding,
        }
    }

    pub(crate) fn resolve(&self, runtime: &Rc<()>) -> Result<NodeId, TargetError> {
        self.binding(runtime).map(|binding| binding.node)
    }

    pub(crate) fn capture(&self, runtime: &Rc<()>) -> TargetRequest {
        let mount = match self.binding(runtime) {
            Ok(binding) => Ok(Some(Rc::downgrade(&binding))),
            Err(TargetError::Unbound) => Ok(None),
            Err(error) => Err(error),
        };
        TargetRequest {
            reference: self.clone(),
            mount,
        }
    }

    pub(crate) fn capture_mounted(&self, runtime: &Rc<()>) -> Result<MountedTarget, TargetError> {
        let binding = self.binding(runtime)?;
        Ok(MountedTarget {
            reference: self.clone(),
            mount: Rc::downgrade(&binding),
        })
    }

    fn binding(&self, runtime: &Rc<()>) -> Result<Rc<Binding>, TargetError> {
        let mounts = self.mounts.borrow();
        let mut live = mounts.iter().filter_map(Weak::upgrade);
        let binding = live.next().ok_or(TargetError::Unbound)?;
        if live.next().is_some() {
            return Err(TargetError::DuplicateBinding);
        }
        if !binding.runtime.ptr_eq(&Rc::downgrade(runtime)) {
            return Err(TargetError::WrongRuntime);
        }
        Ok(binding)
    }
}

impl MountedRef {
    pub(crate) fn matches(&self, reference: Option<&ElementRef>) -> bool {
        self.binding.runtime.strong_count() != 0
            && reference
                .is_some_and(|reference| Rc::ptr_eq(&self.reference.mounts, &reference.mounts))
    }
}
