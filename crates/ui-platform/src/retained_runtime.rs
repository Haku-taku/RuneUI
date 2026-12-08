use ui_core::view::View;
use ui_core::{Cx, Point};
use ui_paint::CpuRenderer;

use crate::driver::FrameRuntime;
use crate::frame_clock::FrameClock;
use crate::host_output::HostOutput;
use crate::present::{FrameOutcome, PresentTarget, SceneFrameOutcome, SceneTarget};
use crate::template_frame::TemplateFrame;

pub(crate) struct RetainedRuntime {
    tasks: Option<ui_core::tasks::TaskPoll>,
    frame: TemplateFrame,
    clock: FrameClock,
    now: f64,
    builds: u64,
    renderer: Option<CpuRenderer>,
    scale: f32,
    dispatched: bool,
    logical_size: Option<(u32, u32)>,
    pointer: Option<Point>,
}

impl RetainedRuntime {
    pub(crate) fn logical_size(&self) -> Option<(u32, u32)> {
        self.logical_size
    }
    pub(crate) fn new(frame: TemplateFrame, clock: FrameClock, now: f64, builds: u64) -> Self {
        Self {
            tasks: None,
            frame,
            clock,
            now,
            builds,
            renderer: None,
            scale: 1.0,
            dispatched: false,
            logical_size: None,
            pointer: None,
        }
    }

    pub(crate) fn invalidate_build(&mut self) {
        self.frame.invalidate_build();
        self.dispatched = true;
    }

    pub(crate) fn invalidate_external_dependencies(&mut self) -> bool {
        let changed = self.frame.invalidate_external_dependencies();
        self.dispatched |= changed;
        changed
    }

    pub(crate) fn frame(&self) -> &TemplateFrame {
        &self.frame
    }

    pub(crate) fn attach_task_poll(&mut self, tasks: ui_core::tasks::TaskPoll) {
        self.tasks = Some(tasks);
    }

    pub(crate) fn frame_mut(&mut self) -> &mut TemplateFrame {
        &mut self.frame
    }

    pub(crate) fn take_native_drag(&mut self) -> Option<crate::session::NativeDrag> {
        self.frame.take_native_drag()
    }

    pub(crate) fn next_wake(&self) -> Option<std::time::Duration> {
        self.frame.next_wake_at(self.clock.live())
    }

    pub(crate) fn frame_number(&self) -> u64 {
        self.frame.frame_number()
    }

    #[cfg(test)]
    pub(crate) fn transaction_number(&self) -> u64 {
        self.builds
    }

    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, clock: FrameClock) {
        self.now = clock.now();
        self.clock = clock;
    }

    pub(crate) fn frame_due(&self) -> bool {
        self.dispatched
            || (self.frame.scene_ready()
                && (self.frame.scene_pending()
                    || !self.frame.surface().damage().is_none()
                    || self.frame.surface().composition_changed()))
            || self.frame.has_pending_update()
            || self.frame.is_animating()
    }

    pub(crate) fn build(
        &mut self,
        logical_size: (u32, u32),
        scale: f32,
        pointer: Option<Point>,
        step: Option<f32>,
        view: impl FnOnce(&mut Cx<'_>) -> View,
    ) -> FrameOutcome {
        match step {
            Some(step) => self.clock.advance_by(step as f64),
            None => {
                self.clock.tick();
            }
        }
        self.commit(logical_size, scale, pointer, self.clock.now(), step, view);
        self.frame.surface_mut().retain_damage();
        let _lease = self
            .frame
            .produce_scene(crate::present::FramePermit::offscreen(), self.clock.now());
        self.outcome()
    }

    fn commit(
        &mut self,
        logical_size: (u32, u32),
        scale: f32,
        pointer: Option<Point>,
        now: f64,
        step: Option<f32>,
        view: impl FnOnce(&mut Cx<'_>) -> View,
    ) {
        self.set_scale(scale);
        self.logical_size = Some(logical_size);
        self.pointer = pointer;
        let previous = std::mem::replace(&mut self.now, now);
        let elapsed = (now - previous).clamp(0.0, 0.05) as f32;
        self.frame.update(
            logical_size,
            scale,
            self.now,
            step.unwrap_or(elapsed),
            pointer,
            view,
        );
        self.builds += 1;
        self.dispatched = false;
    }

    fn outcome(&self) -> FrameOutcome {
        FrameOutcome {
            damage: self.frame.surface().damage().clone(),
            nodes: self.frame.node_count(),
            hit: self.frame.hit_route(),
            animating: self.frame.is_animating(),
            cursor: self.frame.cursor_icon(),
        }
    }

    fn prepare_scene(
        &mut self,
        permit: crate::present::FramePermit,
        logical_size: (u32, u32),
        scale: f32,
        pointer: Option<Point>,
        step: Option<f32>,
        view: impl FnOnce(&mut Cx<'_>) -> View,
    ) -> (FrameOutcome, Option<crate::present::FrameLease>) {
        match step {
            Some(step) => self.clock.advance_by(step as f64),
            None => {
                self.clock.tick();
            }
        }
        if step.is_some()
            || !self.frame.scene_pending()
            || self.frame.has_pending_update()
            || self.frame.is_animating()
            || self.logical_size != Some(logical_size)
            || self.scale != scale
            || self.pointer != pointer
        {
            self.commit(logical_size, scale, pointer, self.clock.now(), step, view);
        }
        self.frame.surface_mut().retain_damage();
        let lease = self.frame.produce_scene(permit, self.clock.now());
        self.dispatched = false;
        (self.outcome(), lease)
    }

    pub(crate) fn dispatch_with(
        &mut self,
        event: ui_core::Event,
        view: impl FnMut(&mut Cx<'_>) -> View,
    ) -> bool {
        self.dispatch_samples_with(event, &[], view)
    }

    pub(crate) fn dispatch_pointer_moves_with(
        &mut self,
        positions: &[Point],
        view: impl FnMut(&mut Cx<'_>) -> View,
    ) -> bool {
        positions.last().is_some_and(|position| {
            self.dispatch_samples_with(
                ui_core::Event::PointerMoved { pos: *position },
                positions,
                view,
            )
        })
    }

    fn dispatch_samples_with(
        &mut self,
        event: ui_core::Event,
        samples: &[Point],
        mut view: impl FnMut(&mut Cx<'_>) -> View,
    ) -> bool {
        let started = std::env::var_os("UI_FRAME_TRACE")
            .is_some()
            .then(std::time::Instant::now);
        let builds = self.builds;
        if let Some(tasks) = &self.tasks {
            tasks.poll(64);
        }
        // A wheel only moves an engine-owned offset. Building between two detents spends
        // the frame budget on input that the next frame will coalesce anyway, so the
        // offset accumulates here and the burst is answered by one build.
        let deferred = matches!(&event, ui_core::Event::Scroll { .. });
        if !deferred
            && self.frame.has_pending_update()
            && let Some(logical_size) = self.logical_size
        {
            self.commit(
                logical_size,
                self.scale,
                self.pointer,
                self.clock.live(),
                None,
                &mut view,
            );
            self.dispatched = true;
        }
        if self.frame.has_pending_build()
            && let Some(logical_size) = self.logical_size
        {
            self.commit(
                logical_size,
                self.scale,
                self.pointer,
                self.clock.live(),
                None,
                &mut view,
            );
            self.dispatched = true;
        }
        if let Some(position) = event.pos() {
            self.pointer = Some(position);
        } else if matches!(event, ui_core::Event::PointerLeft) {
            self.pointer = None;
        }
        let routed = self
            .frame
            .handle_with_samples(&event, self.clock.live(), samples);
        self.dispatched |= self.frame.has_pending_update();
        if !deferred
            && self.frame.has_pending_update()
            && let Some(logical_size) = self.logical_size
        {
            self.commit(
                logical_size,
                self.scale,
                self.pointer,
                self.clock.live(),
                None,
                &mut view,
            );
            self.dispatched = true;
        }
        let task_work = self.tasks.as_ref().is_some_and(|tasks| tasks.poll(64) != 0);
        if task_work
            && self.frame.has_pending_update()
            && let Some(logical_size) = self.logical_size
        {
            self.commit(
                logical_size,
                self.scale,
                self.pointer,
                self.clock.live(),
                None,
                view,
            );
            self.dispatched = true;
        }
        if let Some(started) = started {
            eprintln!(
                "[input] dispatch={:.3}ms builds={} samples={}",
                started.elapsed().as_secs_f64() * 1000.0,
                self.builds - builds,
                samples.len(),
            );
        }
        routed
    }

    pub(crate) fn frame_scene(
        &mut self,
        target: &mut dyn SceneTarget,
        scale: f32,
        pointer: Option<Point>,
        view: impl FnOnce(&mut Cx<'_>) -> View,
    ) -> Result<SceneFrameOutcome, String> {
        let Some(permit) = target.acquire_frame() else {
            self.dispatched = true;
            return Ok(SceneFrameOutcome {
                outcome: self.outcome(),
                presented: None,
            });
        };
        let trace = std::env::var_os("UI_FRAME_TRACE").is_some();
        let started = trace.then(std::time::Instant::now);
        let (outcome, _lease) = self.prepare_scene(
            permit,
            Self::viewport_size(target.size(), scale),
            scale,
            pointer,
            None,
            view,
        );
        let built = started.map(|started| started.elapsed());
        target.set_pointer_inside(self.frame.pointer_inside());
        target.set_input_region(&self.frame.consumer_areas());
        target.set_cursor_icon(outcome.cursor.clone());
        target.set_ime(self.frame.ime_state());
        if _lease.is_none() {
            return Ok(SceneFrameOutcome {
                outcome,
                presented: None,
            });
        }
        if outcome.damage.is_none()
            && !outcome.animating
            && !target.commit_pending()
            && !self.frame.surface().composition_changed()
        {
            self.frame.skip();
            if let Some(built) = built {
                eprintln!(
                    "[frame] build={:.3}ms present=0.000ms nodes={} animating=false skipped=true",
                    built.as_secs_f64() * 1000.0,
                    outcome.nodes,
                );
            }
            return Ok(SceneFrameOutcome {
                outcome,
                presented: None,
            });
        }
        let presented = Some(self.frame.present(target)?);
        if let (Some(started), Some(built)) = (started, built) {
            eprintln!(
                "[frame] build={:.3}ms present={:.3}ms nodes={} animating={}",
                built.as_secs_f64() * 1000.0,
                (started.elapsed() - built).as_secs_f64() * 1000.0,
                outcome.nodes,
                outcome.animating
            );
        }
        Ok(SceneFrameOutcome { outcome, presented })
    }

    pub(crate) fn present_cpu(
        &mut self,
        target: &mut dyn PresentTarget,
        scale: f32,
        pointer: Option<Point>,
        step: Option<f32>,
        view: impl FnOnce(&mut Cx<'_>) -> View,
    ) -> (FrameOutcome, Result<(), String>) {
        let Some(permit) = target.acquire_frame() else {
            self.dispatched = true;
            return (self.outcome(), Ok(()));
        };
        let (outcome, _lease) = self.prepare_scene(
            permit,
            Self::viewport_size(target.size(), scale),
            scale,
            pointer,
            step,
            view,
        );
        target.set_pointer_inside(self.frame.pointer_inside());
        target.set_input_region(&self.frame.consumer_areas());
        target.set_cursor_icon(outcome.cursor.clone());
        target.set_ime(self.frame.ime_state());
        if _lease.is_none() {
            return (outcome, Ok(()));
        }
        if outcome.damage.is_none() && !outcome.animating && !target.commit_pending() {
            self.frame.skip();
            return (outcome, Ok(()));
        }
        let renderer = self.renderer.get_or_insert_with(CpuRenderer::new);
        let result = self.frame.present_cpu(renderer, target, scale);
        (outcome, result)
    }

    fn viewport_size((width, height): (u32, u32), scale: f32) -> (u32, u32) {
        (
            (width as f32 / scale).round() as u32,
            (height as f32 / scale).round() as u32,
        )
    }
}

impl FrameRuntime for RetainedRuntime {
    fn input_method_state(&self) -> Option<crate::present::ImeState> {
        Some(self.frame.ime_state())
    }
    fn dispatch(&mut self, event: ui_core::Event) -> bool {
        let routed = self.frame.handle_at(&event, self.clock.live());
        self.dispatched |= self.frame.has_pending_update();
        routed
    }

    fn pointer_move_boundary(&self, position: Point) -> bool {
        self.frame.pointer_move_boundary(position)
    }

    fn dispatch_pointer_moves(&mut self, positions: &[Point]) -> bool {
        positions.last().is_some_and(|position| {
            let routed = self.frame.handle_with_samples(
                &ui_core::Event::PointerMoved { pos: *position },
                self.clock.live(),
                positions,
            );
            self.dispatched |= self.frame.has_pending_update();
            routed
        })
    }

    fn take_host_output(&mut self) -> HostOutput {
        self.frame.take_host_output()
    }

    fn request_frame(&mut self) {
        self.dispatched = true;
    }

    fn take_dispatched(&mut self) -> bool {
        std::mem::take(&mut self.dispatched)
            || (self.frame.scene_ready()
                && (self.frame.scene_pending() || !self.frame.surface().damage().is_none()))
            || self.frame.has_pending_update()
    }

    fn is_animating(&self) -> bool {
        self.frame.is_animating()
    }

    fn next_wake(&self) -> Option<std::time::Duration> {
        RetainedRuntime::next_wake(self)
    }

    fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 && scale != self.scale {
            self.scale = scale;
            self.frame.invalidate_layout();
        }
    }
}

#[cfg(test)]
mod tests;
