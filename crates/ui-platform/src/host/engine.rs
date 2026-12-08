use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::foundation::collections::FastSet;
use ui_core::{CursorIcon, CursorShape, Event, NodeId, Point};

use crate::driver::{Driver, FrameHost, FrameRuntime, Turn};
use crate::frame_clock::FrameClock;
use crate::host_output::HostOutput;
use crate::present::{FrameOutcome, PresentTarget, SceneFrameOutcome, SceneTarget};
use crate::retained_root::RetainedRoot;
use crate::retained_runtime::RetainedRuntime;
use crate::template_frame::TemplateFrame;
use crate::text_pass::TextPass;
use crate::view::{App, AppLoop, retained_root};

pub(crate) enum WindowContent {
    Legacy(Box<dyn App>),
    Retained(RetainedRoot),
}

impl WindowContent {
    pub(super) fn retained_compatibility(mut app: Box<dyn App>) -> Self {
        Self::Retained(RetainedRoot::compatibility(Box::new(move |cx| {
            retained_root(&mut app, cx)
        })))
    }
}

/// A host-owned runtime, with legacy storage allocated only for a legacy window.
pub struct Engine {
    runtime: Runtime,
    tasks: ui_core::TaskScope,
    parent_input_blocked: bool,
    focused_surfaces: FastSet<Option<NodeId>>,
}

enum Runtime {
    Legacy(Box<AppLoop<Box<dyn App>>>),
    Retained {
        build: RetainedRoot,
        runtime: Box<RetainedRuntime>,
        scale: f32,
    },
}

impl Engine {
    pub(super) fn legacy(app: Box<dyn App>, stack: &[&str]) -> Self {
        Self {
            runtime: Runtime::Legacy(Box::new(AppLoop::with_stack(app, stack))),
            tasks: ui_core::TaskScope::default(),
            parent_input_blocked: false,
            focused_surfaces: [None].into_iter().collect(),
        }
    }

    pub(super) fn retained(
        build: RetainedRoot,
        stack: &[&str],
        signals: ui_core::SharedSignals,
    ) -> Self {
        let text = Rc::new(RefCell::new(TextPass::with_stack(stack)));
        let frame = TemplateFrame::with_text(text, signals);
        Self {
            tasks: ui_core::TaskScope::default(),
            parent_input_blocked: false,
            focused_surfaces: [None].into_iter().collect(),
            runtime: Runtime::Retained {
                build,
                runtime: Box::new(RetainedRuntime::new(frame, FrameClock::default(), 0.0, 0)),
                scale: 1.0,
            },
        }
    }

    /// Compatibility access for native services that have not migrated yet.
    pub fn legacy_mut(&mut self) -> Option<&mut AppLoop<Box<dyn App>>> {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => Some(runtime),
            Runtime::Retained { .. } => None,
        }
    }

    pub(super) fn template_mut(&mut self) -> Option<&mut TemplateFrame> {
        match &mut self.runtime {
            Runtime::Retained { runtime, .. } => Some(runtime.frame_mut()),
            Runtime::Legacy(_) => None,
        }
    }

    pub(super) fn attach_task_poll(&mut self, poll: ui_core::tasks::TaskPoll) {
        if let Runtime::Retained { runtime, .. } = &mut self.runtime {
            runtime.attach_task_poll(poll);
        }
    }

    pub(super) fn attach_tasks(&mut self, tasks: ui_core::TaskScope) {
        self.tasks = tasks.clone();
        if let Some(frame) = self.template_mut() {
            frame.attach_tasks(tasks);
        }
    }

    /// Deliver no-paint output using the common driver kernel.
    pub fn flush_output(&mut self, host: &mut dyn FrameHost) {
        Driver::flush_runtime(self, host);
    }

    /// Take an operating-system drag without consuming the other pending host output.
    /// Decide a nonblocking host turn without entering the legacy runtime.
    pub fn decide(&mut self, driver: &mut Driver, host: &mut dyn FrameHost) -> Turn {
        driver.decide_runtime(self, host)
    }

    pub fn frame_scene(
        &mut self,
        target: &mut dyn SceneTarget,
        pointer: Option<Point>,
    ) -> Result<SceneFrameOutcome, String> {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.frame_scene(target, pointer),
            Runtime::Retained {
                build,
                runtime,
                scale,
            } => {
                let result = runtime.frame_scene(target, *scale, pointer, |cx| build.declare(cx));
                if let Some(size) = runtime.logical_size() {
                    build.committed(size, *scale);
                }
                result
            }
        }
    }

    pub fn frame(
        &mut self,
        target: &mut dyn PresentTarget,
        pointer: Option<Point>,
    ) -> Result<FrameOutcome, String> {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => Ok(runtime.frame(target, pointer)),
            Runtime::Retained {
                build,
                runtime,
                scale,
            } => {
                let (outcome, result) =
                    runtime.present_cpu(target, *scale, pointer, None, |cx| build.declare(cx));
                if let Some(size) = runtime.logical_size() {
                    build.committed(size, *scale);
                }
                result?;
                Ok(outcome)
            }
        }
    }

    pub fn dispatch(&mut self, event: Event) -> bool {
        FrameRuntime::dispatch(self, event)
    }

    pub(super) fn set_parent_input_blocked(&mut self, blocked: bool) {
        if self.parent_input_blocked != blocked {
            self.parent_input_blocked = blocked;
            self.request_frame();
        }
    }

    /// Route a panel's input through its owner's tree, including a modal panel's input.
    pub fn dispatch_panel(&mut self, node: NodeId, event: Event) -> bool {
        if !self
            .platform_panels()
            .iter()
            .any(|panel| panel.node == node)
        {
            return false;
        }
        self.dispatch_surface(Some(node), event)
    }

    fn dispatch_surface(&mut self, source: Option<NodeId>, mut event: Event) -> bool {
        if let Event::Focused(focused) = event {
            let before = !self.focused_surfaces.is_empty();
            let panels = self.platform_panels();
            let live: FastSet<NodeId> = panels.iter().map(|panel| panel.node).collect();
            self.focused_surfaces
                .retain(|surface| surface.is_none_or(|node| live.contains(&node)));
            if focused {
                self.focused_surfaces.insert(source);
            } else {
                self.focused_surfaces.remove(&source);
            }
            let focused = !self.focused_surfaces.is_empty();
            if focused == before {
                return false;
            }
            event = Event::Focused(focused);
        } else if source.is_none() && self.parent_input_blocked {
            return false;
        }
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.dispatch(event),
            Runtime::Retained {
                runtime,
                build,
                scale,
            } => {
                let result = runtime.dispatch_with(event, |cx| build.declare(cx));
                if let Some(size) = runtime.logical_size() {
                    build.committed(size, *scale);
                }
                result
            }
        }
    }

    /// Take an operating-system drag started inside this window.
    pub fn take_native_drag(&mut self) -> Option<crate::session::NativeDrag> {
        let drag = match &mut self.runtime {
            Runtime::Retained { runtime, .. } => runtime.take_native_drag(),
            Runtime::Legacy(runtime) => runtime.take_native_drag(),
        };
        drag
    }

    /// Mark component output stale and arrange a frame to consume it.
    pub fn invalidate_build(&mut self) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.invalidate_build(),
            Runtime::Retained { runtime, .. } => runtime.invalidate_build(),
        }
    }

    pub(crate) fn invalidate_external_dependencies(&mut self) -> bool {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => {
                runtime.invalidate_build();
                true
            }
            Runtime::Retained { runtime, .. } => runtime.invalidate_external_dependencies(),
        }
    }

    pub fn request_frame(&mut self) {
        FrameRuntime::request_frame(self);
    }
    pub fn is_animating(&self) -> bool {
        FrameRuntime::is_animating(self)
    }
    pub fn next_wake(&self) -> Option<Duration> {
        FrameRuntime::next_wake(self)
    }

    pub fn frame_due(&self) -> bool {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.frame_due(),
            Runtime::Retained { runtime, .. } => runtime.frame_due(),
        }
    }

    pub fn frame_number(&self) -> u64 {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.frame_number(),
            Runtime::Retained { runtime, .. } => runtime.frame_number(),
        }
    }

    /// Let the retained author accept or cancel a normal close request.
    pub(crate) fn negotiate_close(
        &mut self,
        request: &crate::application::CloseRequest,
    ) -> crate::application::CloseDecision {
        match &mut self.runtime {
            Runtime::Legacy(_) => crate::application::CloseDecision::Accept,
            Runtime::Retained { build, .. } => build.negotiate_close(request),
        }
    }

    pub fn cursor_shape_at(&self, point: Point) -> CursorShape {
        self.cursor_icon_at(point).shape_or_default()
    }

    pub fn cursor_icon_at(&self, point: Point) -> CursorIcon {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.cursor_icon_at(point),
            Runtime::Retained { runtime, .. } => runtime.frame().cursor_icon_at(point),
        }
    }

    pub fn drop_effect(&self) -> Option<ui_core::DropEffect> {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.drop_effect(),
            Runtime::Retained { .. } => None,
        }
    }

    pub fn set_input_blocked(&mut self, blocked: bool) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_input_blocked(blocked),
            Runtime::Retained { runtime, .. } => runtime.frame_mut().set_blocked(blocked),
        }
    }

    pub fn set_pointer_hint(&mut self, point: Option<Point>) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_pointer_hint(point),
            Runtime::Retained { runtime, .. } => runtime.frame_mut().set_pointer(point),
        }
    }

    pub fn clear_pointer_hint(&mut self) {
        self.set_pointer_hint(None);
    }

    pub fn set_output_bounds(&mut self, bounds: Option<ui_core::Rect>) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_output_bounds(bounds),
            Runtime::Retained { runtime, .. } => runtime.frame_mut().set_output_bounds(bounds),
        }
    }

    pub fn register_image(&mut self, image: ui_core::render::draw::ImageEntry) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.register_image(image),
            Runtime::Retained { runtime, .. } => {
                runtime.frame_mut().surface_mut().register_image(image)
            }
        }
    }

    pub fn register_font(&mut self, name: &str, data: Arc<[u8]>) -> bool {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.register_font(name, data),
            Runtime::Retained { runtime, .. } => {
                let registered = runtime
                    .frame()
                    .surface()
                    .text()
                    .borrow_mut()
                    .register(name, data);
                if registered {
                    runtime.frame_mut().invalidate_layout();
                }
                registered
            }
        }
    }

    pub fn set_font_stack(&mut self, families: &[&str]) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_font_stack(families),
            Runtime::Retained { runtime, .. } => {
                runtime
                    .frame()
                    .surface()
                    .text()
                    .borrow_mut()
                    .set_families(families);
                runtime.frame_mut().invalidate_layout();
            }
        }
    }

    pub fn platform_panels(&self) -> &[ui_core::layout::PlatformPanel] {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.platform_panels(),
            Runtime::Retained { runtime, .. } => runtime.frame().platform_panels(),
        }
    }

    pub(super) fn panel_parent(&self, node: NodeId) -> Option<NodeId> {
        match &self.runtime {
            Runtime::Legacy(runtime) => super::panel_parent(runtime.tree(), node),
            Runtime::Retained { runtime, .. } => runtime.frame().panel_parent(node),
        }
    }

    pub fn text_scale(&self) -> f32 {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.text_scale(),
            Runtime::Retained { scale, .. } => *scale,
        }
    }

    pub fn panel_painted(&self, node: NodeId) -> bool {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.panel_painted(node),
            Runtime::Retained { runtime, .. } => runtime.frame().panel_painted(node),
        }
    }

    pub fn present_panel(
        &self,
        node: NodeId,
        target: &mut dyn SceneTarget,
    ) -> Result<crate::present::PresentStats, String> {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.present_panel(node, target),
            Runtime::Retained { runtime, .. } => runtime.frame().present_panel(node, target),
        }
    }

    /// Whether retained layout or routing must settle before panel paint.
    pub fn popup_update_pending(&self) -> bool {
        match &self.runtime {
            Runtime::Legacy(_) => false,
            Runtime::Retained { runtime, .. } => runtime.frame().has_pending_update(),
        }
    }

    /// Reflow a retained popup into geometry returned by the compositor.
    pub fn configure_popup(&mut self, node: NodeId, rectangle: ui_core::Rect) -> bool {
        match &mut self.runtime {
            Runtime::Legacy(_) => false,
            Runtime::Retained { runtime, .. } => {
                runtime.frame_mut().configure_popup(node, rectangle)
            }
        }
    }

    pub(super) fn set_panel_presentation(&mut self, node: NodeId, platform: bool) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_panel_presentation(node, platform),
            Runtime::Retained { runtime, .. } => {
                runtime.frame_mut().set_panel_presentation(node, platform)
            }
        };
        // The build that declared this panel held it back until the host answered. A
        // surface binding therefore owes the frame that paints into it.
        self.request_frame();
    }

    pub(super) fn dismiss_panel(&mut self, node: NodeId) -> bool {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.dismiss_panel(node),
            Runtime::Retained { runtime, .. } => runtime.frame_mut().dismiss_panel(node),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        ui_core::tasks::TaskOwner::revoke_scope(&self.tasks);
    }
}

impl FrameRuntime for Engine {
    fn input_method_state(&self) -> Option<crate::present::ImeState> {
        match &self.runtime {
            Runtime::Legacy(runtime) => FrameRuntime::input_method_state(runtime.as_ref()),
            Runtime::Retained { runtime, .. } => runtime.input_method_state(),
        }
    }
    fn pointer_move_boundary(&self, position: Point) -> bool {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.pointer_move_boundary(position),
            Runtime::Retained { runtime, .. } => runtime.pointer_move_boundary(position),
        }
    }

    fn dispatch_pointer_moves(&mut self, positions: &[Point]) -> bool {
        if self.parent_input_blocked {
            return false;
        }
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.dispatch_pointer_moves(positions),
            Runtime::Retained {
                runtime,
                build,
                scale,
            } => {
                let result = runtime.dispatch_pointer_moves_with(positions, |cx| build.declare(cx));
                if let Some(size) = runtime.logical_size() {
                    build.committed(size, *scale);
                }
                result
            }
        }
    }

    fn dispatch(&mut self, event: Event) -> bool {
        self.dispatch_surface(None, event)
    }
    fn take_host_output(&mut self) -> HostOutput {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.take_host_output(),
            Runtime::Retained { runtime, .. } => runtime.take_host_output(),
        }
    }
    fn request_frame(&mut self) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.request_frame(),
            Runtime::Retained { runtime, .. } => runtime.request_frame(),
        }
    }
    fn take_dispatched(&mut self) -> bool {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.take_dispatched(),
            Runtime::Retained { runtime, .. } => runtime.take_dispatched(),
        }
    }
    fn is_animating(&self) -> bool {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.is_animating(),
            Runtime::Retained { runtime, .. } => runtime.is_animating(),
        }
    }
    fn next_wake(&self) -> Option<Duration> {
        match &self.runtime {
            Runtime::Legacy(runtime) => runtime.next_wake(),
            Runtime::Retained { runtime, .. } => runtime.next_wake(),
        }
    }
    fn set_scale(&mut self, value: f32) {
        match &mut self.runtime {
            Runtime::Legacy(runtime) => runtime.set_scale(value),
            Runtime::Retained { runtime, scale, .. } => {
                runtime.set_scale(value);
                if value.is_finite() && value > 0.0 {
                    *scale = value;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
