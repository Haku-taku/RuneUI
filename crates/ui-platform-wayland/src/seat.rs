//! The connection's seat, and the one data device every surface of it uses.
//!
//! A compositor serves one `wl_data_device` per client. Hyprland records the first device a
//! client creates and sends every selection and every drag to that one, so a window whose
//! device came second saw neither: a dialog could not paste, and a file dropped on it landed
//! nowhere. Every surface therefore shares this state, and a finished event is queued for the
//! surface it names, which is the window whose engine takes it.

use std::cell::{RefCell, RefMut};
use std::collections::VecDeque;
use std::rc::Rc;

use wayland_client::QueueHandle;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_data_device, wl_data_device_manager, wl_seat, wl_surface};

use crate::clipboard::Clipboard;
use crate::dnd::Drag;
use crate::window::WindowState;

#[derive(Clone, Default)]
pub(crate) struct SharedSeat(Rc<RefCell<Seat>>);

#[derive(Default)]
struct Seat {
    seat: Option<wl_seat::WlSeat>,
    device: Option<wl_data_device::WlDataDevice>,
    clipboard: Clipboard,
    drag: Drag,
    /// Events finished here, waiting for the window that owns the surface they name.
    events: VecDeque<(wl_surface::WlSurface, ui_core::Event)>,
}

impl SharedSeat {
    /// The seat, bound on first use.
    pub(crate) fn seat(
        &self,
        globals: &GlobalList,
        qh: &QueueHandle<WindowState>,
    ) -> Option<wl_seat::WlSeat> {
        let mut state = self.0.borrow_mut();
        if state.seat.is_none() {
            state.seat = globals.bind(qh, 1..=9, ()).ok();
        }
        state.seat.clone()
    }

    /// The connection's one data device, created on first use.
    ///
    /// Its events are dispatched on the queue that asked first; that is why the clipboard
    /// and the drag live here rather than with a window, and why every event they finish
    /// is posted with the surface it belongs to.
    pub(crate) fn device(
        &self,
        manager: &wl_data_device_manager::WlDataDeviceManager,
        seat: &wl_seat::WlSeat,
        qh: &QueueHandle<WindowState>,
    ) -> wl_data_device::WlDataDevice {
        let mut state = self.0.borrow_mut();
        state
            .device
            .get_or_insert_with(|| manager.get_data_device(seat, qh, ()))
            .clone()
    }

    pub(crate) fn clipboard(&self) -> RefMut<'_, Clipboard> {
        RefMut::map(self.0.borrow_mut(), |state| &mut state.clipboard)
    }

    pub(crate) fn drag(&self) -> RefMut<'_, Drag> {
        RefMut::map(self.0.borrow_mut(), |state| &mut state.drag)
    }

    /// Both pipes' descriptors, borrowed for the whole call so a poll cannot outlive
    /// the fds it names and no window may change them mid-poll.
    pub(crate) fn with_pipe_fds<R>(
        &self,
        f: impl FnOnce(&[(std::os::fd::BorrowedFd<'_>, bool)]) -> R,
    ) -> R {
        let state = self.0.borrow();
        let mut fds = state.clipboard.fds();
        fds.extend(state.drag.fds());
        f(&fds)
    }

    /// Queue an event for the window that owns `surface`.
    pub(crate) fn post(&self, surface: &wl_surface::WlSurface, event: ui_core::Event) {
        self.0
            .borrow_mut()
            .events
            .push_back((surface.clone(), event));
    }

    /// The events queued for `surface`, in arrival order.
    pub(crate) fn take(&self, surface: &wl_surface::WlSurface) -> Vec<ui_core::Event> {
        let mut state = self.0.borrow_mut();
        let mut mine = Vec::new();
        let mut rest = VecDeque::with_capacity(state.events.len());
        for (owner, event) in state.events.drain(..) {
            if &owner == surface {
                mine.push(event);
            } else {
                rest.push_back((owner, event));
            }
        }
        state.events = rest;
        mine
    }
}
