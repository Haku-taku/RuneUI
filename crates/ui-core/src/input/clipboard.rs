//! Clipboard payloads and owned plain-text read observation.

use crate::input::dnd::DropEffect;
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipboardRequestId(u64);

impl Default for ClipboardRequestId {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardRequestId {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardReadError {
    Unavailable,
    Timeout,
    Transfer(String),
    RuntimeClosed,
}

impl std::fmt::Display for ClipboardReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("clipboard text read is unavailable"),
            Self::Timeout => formatter.write_str("clipboard text read timed out"),
            Self::Transfer(error) => write!(formatter, "clipboard text transfer failed: {error}"),
            Self::RuntimeClosed => {
                formatter.write_str("clipboard runtime closed before completion")
            }
        }
    }
}

impl std::error::Error for ClipboardReadError {}

#[derive(Default)]
struct ReadCompletion {
    result: Option<Result<Option<String>, ClipboardReadError>>,
    waker: Option<Waker>,
}

impl Drop for ReadCompletion {
    fn drop(&mut self) {
        if let Some(Err(error)) = &self.result {
            log::warn!("unobserved clipboard read failure: {error}");
        }
    }
}

pub struct ClipboardRead {
    completion: Rc<RefCell<ReadCompletion>>,
}

impl ClipboardRead {
    pub fn try_take_result(&mut self) -> Option<Result<Option<String>, ClipboardReadError>> {
        self.completion.borrow_mut().result.take()
    }

    pub(crate) fn unavailable() -> Self {
        Self {
            completion: Rc::new(RefCell::new(ReadCompletion {
                result: Some(Err(ClipboardReadError::Unavailable)),
                waker: None,
            })),
        }
    }
}

impl Future for ClipboardRead {
    type Output = Result<Option<String>, ClipboardReadError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(result) = self.try_take_result() {
            return Poll::Ready(result);
        }
        let mut completion = self.completion.borrow_mut();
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

#[doc(hidden)]
pub struct ClipboardReadOperation {
    pub request: ClipboardRequestId,
    completion: Rc<RefCell<ReadCompletion>>,
    completed: bool,
}

impl ClipboardReadOperation {
    pub(crate) fn new() -> (Self, ClipboardRead) {
        let completion = Rc::new(RefCell::new(ReadCompletion::default()));
        (
            Self {
                request: ClipboardRequestId::new(),
                completion: Rc::clone(&completion),
                completed: false,
            },
            ClipboardRead { completion },
        )
    }

    pub fn complete(mut self, result: Result<Option<String>, ClipboardReadError>) {
        self.finish(result);
    }

    fn finish(&mut self, result: Result<Option<String>, ClipboardReadError>) {
        self.completed = true;
        let waker = {
            let mut completion = self.completion.borrow_mut();
            completion.result = Some(result);
            completion.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for ClipboardReadOperation {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(Err(ClipboardReadError::RuntimeClosed));
        }
    }
}

/// One clipboard payload.
///
/// The clipboard itself is the platform's: a copy only says what to hand over, and a backend
/// offers the matching MIME types and serves these bytes when a peer asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardContent {
    /// Text, under the platform's text MIME types.
    Text(String),
    /// Opaque bytes under one MIME type, such as `image/png`. Shared, because every peer
    /// that pastes reads the same payload and none of them may copy it.
    Bytes {
        mime: String,
        data: std::sync::Arc<Vec<u8>>,
    },
    /// A list of paths, as `text/uri-list`; on Windows, `CF_HDROP`.
    ///
    /// The effect is what a paste does with them: `Copy` leaves the originals, `Move`
    /// consumes them. A platform that has a cut marker writes it from this field; one that
    /// does not still tells its own drag and paste handlers.
    Files {
        paths: Vec<std::path::PathBuf>,
        effect: DropEffect,
    },
}

impl ClipboardContent {
    /// The payload as text, when it is text.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Bytes { .. } | Self::Files { .. } => None,
        }
    }
}
