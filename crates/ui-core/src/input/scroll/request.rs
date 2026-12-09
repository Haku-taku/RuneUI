//! Eager engine-local scroll submission and owned acceptance observation.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::foundation::id::NodeId;
use crate::tree::reconcile::Reconciler;
use crate::tree::reference::{TargetError, TargetRequest};

use super::ScrollToOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollOutcome {
    Applied,
    Unchanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollError {
    Target(TargetError),
    NotScrollable,
    InvalidGeometry,
    RuntimeClosed,
    Unavailable,
    CollectionChanged,
    KeyUnavailable,
}

impl std::fmt::Display for ScrollError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Target(error) => error.fmt(formatter),
            Self::NotScrollable => {
                formatter.write_str("target is not an engine-owned scroll container")
            }
            Self::InvalidGeometry => {
                formatter.write_str("scroll target has no valid content geometry")
            }
            Self::RuntimeClosed => formatter.write_str("scroll runtime closed before acceptance"),
            Self::Unavailable => {
                formatter.write_str("event context has no retained operation sink")
            }
            Self::CollectionChanged => {
                formatter.write_str("collection generation changed before scroll acceptance")
            }
            Self::KeyUnavailable => formatter.write_str("collection key has no current geometry"),
        }
    }
}

impl std::error::Error for ScrollError {}

#[derive(Default)]
struct Completion {
    result: Option<Result<ScrollOutcome, ScrollError>>,
    observed: bool,
    waker: Option<Waker>,
}

impl Drop for Completion {
    fn drop(&mut self) {
        if !self.observed
            && let Some(Err(error)) = self.result
        {
            log::warn!("unobserved scroll request failure: {error}");
        }
    }
}

/// Observes request acceptance, not the end of smooth motion. Dropping it does not cancel.
pub struct ScrollRequest {
    completion: Rc<RefCell<Completion>>,
}

impl ScrollRequest {
    pub fn try_result(&self) -> Option<Result<ScrollOutcome, ScrollError>> {
        let mut completion = self.completion.borrow_mut();
        let result = completion.result?;
        completion.observed = true;
        Some(result)
    }

    pub(crate) fn failed(error: ScrollError) -> Self {
        Self {
            completion: Rc::new(RefCell::new(Completion {
                result: Some(Err(error)),
                observed: false,
                waker: None,
            })),
        }
    }
}

impl Future for ScrollRequest {
    type Output = Result<ScrollOutcome, ScrollError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut completion = self.completion.borrow_mut();
        if let Some(result) = completion.result {
            completion.observed = true;
            Poll::Ready(result)
        } else {
            if completion
                .waker
                .as_ref()
                .is_none_or(|waker| !waker.will_wake(context.waker()))
            {
                completion.waker = Some(context.waker().clone());
            }
            Poll::Pending
        }
    }
}

#[doc(hidden)]
pub struct ScrollOperation {
    target: ScrollTarget,
    pub options: ScrollToOptions,
    key: Option<(
        crate::CollectionGeneration,
        crate::Id,
        super::ScrollAlignment,
    )>,
    completion: Rc<RefCell<Completion>>,
}

enum ScrollTarget {
    Request(TargetRequest),
    Node(NodeId),
}

impl ScrollOperation {
    pub(crate) fn new(target: TargetRequest, options: ScrollToOptions) -> (Self, ScrollRequest) {
        Self::with_target(ScrollTarget::Request(target), options)
    }

    pub(crate) fn new_node(node: NodeId, options: ScrollToOptions) -> (Self, ScrollRequest) {
        Self::with_target(ScrollTarget::Node(node), options)
    }

    fn with_target(target: ScrollTarget, options: ScrollToOptions) -> (Self, ScrollRequest) {
        let completion = Rc::new(RefCell::new(Completion::default()));
        let request = ScrollRequest {
            completion: Rc::clone(&completion),
        };
        (
            Self {
                target,
                options,
                key: None,
                completion,
            },
            request,
        )
    }

    pub(crate) fn collection(
        mut self,
        generation: crate::CollectionGeneration,
        key: crate::Id,
        alignment: super::ScrollAlignment,
    ) -> Self {
        self.key = Some((generation, key, alignment));
        self
    }

    pub fn options(
        &self,
        reconciler: &Reconciler,
        node: NodeId,
        current: super::ScrollOffset,
    ) -> Result<ScrollToOptions, ScrollError> {
        let Some((generation, key, alignment)) = &self.key else {
            return Ok(self.options);
        };
        let (rectangle, viewport) = reconciler.collection_key_geometry(node, generation, *key)?;
        let coordinate = |start: f32, extent: f32, viewport: f32, current: f32| match alignment {
            super::ScrollAlignment::Nearest
                if start <= current && start + extent >= current + viewport =>
            {
                current
            }
            super::ScrollAlignment::Nearest if start < current => start,
            super::ScrollAlignment::Nearest if start + extent > current + viewport => {
                start + extent - viewport
            }
            super::ScrollAlignment::Nearest => current,
            super::ScrollAlignment::Start => start,
            super::ScrollAlignment::Center => start + (extent - viewport) * 0.5,
            super::ScrollAlignment::End => start + extent - viewport,
        };
        Ok(ScrollToOptions {
            x: Some(coordinate(
                rectangle.origin.x,
                rectangle.size.w,
                viewport.w,
                current.x,
            )),
            y: Some(coordinate(
                rectangle.origin.y,
                rectangle.size.h,
                viewport.h,
                current.y,
            )),
            behavior: self.options.behavior,
        })
    }

    pub fn resolve(&self, reconciler: &Reconciler) -> Result<NodeId, ScrollError> {
        let node = match &self.target {
            ScrollTarget::Request(target) => reconciler
                .resolve_request(target)
                .map_err(ScrollError::Target)?,
            ScrollTarget::Node(node) => reconciler
                .node(*node)
                .filter(|node| !node.held)
                .map(|node| node.id)
                .ok_or(ScrollError::Target(TargetError::Removed))?,
        };
        if let Some((generation, ..)) = &self.key
            && reconciler.collection_generation(node) != Some(generation)
        {
            return Err(ScrollError::CollectionChanged);
        }
        Ok(node)
    }

    pub fn is_collection(&self) -> bool {
        self.key.is_some()
    }

    pub fn complete(&self, result: Result<ScrollOutcome, ScrollError>) {
        let waker = {
            let mut completion = self.completion.borrow_mut();
            if completion.result.is_some() {
                return;
            }
            completion.result = Some(result);
            completion.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for ScrollOperation {
    fn drop(&mut self) {
        let waker = {
            let mut completion = self.completion.borrow_mut();
            if completion.result.is_none() {
                completion.result = Some(Err(ScrollError::RuntimeClosed));
            }
            completion.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}
