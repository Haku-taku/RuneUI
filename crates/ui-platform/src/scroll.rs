use ui_core::env::Env;
use ui_core::input::scroll::{
    EdgeEffect, ScrollBehavior, ScrollConfig, ScrollDefaults, WheelSmoothing,
};
use ui_core::input::scroll::{
    PanButtons, ScrollInput, ScrollOffset, ScrollPhase, ScrollPrecision, ScrollSource,
};
use ui_core::reactive::anim::{Easing, MotionPreference};
use ui_core::tree::template::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollAxis {
    Horizontal,
    Vertical,
}

impl ScrollAxis {
    pub(crate) fn coordinate(self, point: ui_core::Point) -> f32 {
        match self {
            Self::Horizontal => point.x,
            Self::Vertical => point.y,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollbarGeometry {
    pub(crate) axis: ScrollAxis,
    pub(crate) track: ui_core::Rect,
    pub(crate) thumb: ui_core::Rect,
    pub(crate) maximum: f32,
}

impl ScrollbarGeometry {
    pub(crate) fn new(
        axis: ScrollAxis,
        track: ui_core::Rect,
        viewport: f32,
        maximum: f32,
        offset: f32,
    ) -> Self {
        let length = axis.coordinate(ui_core::Point::new(track.size.w, track.size.h));
        let thumb_length = (length * viewport / (viewport + maximum))
            .max(18.0)
            .min(length);
        let position = (length - thumb_length) * (offset / maximum).clamp(0.0, 1.0);
        let thumb = match axis {
            ScrollAxis::Horizontal => ui_core::Rect::new(
                track.min_x() + position,
                track.min_y(),
                thumb_length,
                track.size.h,
            ),
            ScrollAxis::Vertical => ui_core::Rect::new(
                track.min_x(),
                track.min_y() + position,
                track.size.w,
                thumb_length,
            ),
        };
        Self {
            axis,
            track,
            thumb,
            maximum,
        }
    }

    pub(crate) fn offset_at(self, point: ui_core::Point, grab: f32) -> f32 {
        let travel = self.axis.coordinate(ui_core::Point::new(
            self.track.size.w - self.thumb.size.w,
            self.track.size.h - self.thumb.size.h,
        ));
        if travel <= 0.0 {
            return 0.0;
        }
        ((self.axis.coordinate(point - self.track.origin) - grab) / travel).clamp(0.0, 1.0)
            * self.maximum
    }
}

pub(crate) struct ScrollPan {
    pub(crate) target: ui_core::NodeId,
    pub(crate) button: ui_core::PointerButton,
    pub(crate) origin: ui_core::Point,
    pub(crate) last: ui_core::Point,
    pub(crate) active: bool,
    pub(crate) last_time: f64,
}

#[derive(Clone, Copy)]
pub(crate) enum ScrollGesture {
    Wheel(ScrollInput),
    Pan { button: ui_core::PointerButton },
}

impl ScrollGesture {
    pub(crate) fn maps_vertical(self) -> bool {
        matches!(self, Self::Wheel(_))
    }

    pub(crate) fn smooths(self) -> bool {
        matches!(self, Self::Wheel(input) if input.precision == ScrollPrecision::Discrete
            && input.phase_x != ScrollPhase::Momentum && input.phase_y != ScrollPhase::Momentum)
    }

    pub(crate) fn feedback_axes(self) -> (bool, bool) {
        match self {
            Self::Pan { .. } => (true, true),
            Self::Wheel(input)
                if input.source == ScrollSource::Finger
                    && input.precision == ScrollPrecision::Precise =>
            {
                (
                    matches!(input.phase_x, ScrollPhase::Started | ScrollPhase::Updated),
                    matches!(input.phase_y, ScrollPhase::Started | ScrollPhase::Updated),
                )
            }
            Self::Wheel(_) => (false, false),
        }
    }
}

pub(crate) fn wheel_smoothing(node: &Node, root: Option<&Env>) -> bool {
    let config = node.inputs.peek::<ScrollConfig>().unwrap_or_default();
    config
        .wheel_smoothing
        .unwrap_or_else(|| defaults(node, root).wheel_smoothing)
        != WheelSmoothing::Off
}

pub(crate) fn edge_effect(node: &Node, root: Option<&Env>) -> EdgeEffect {
    let config = node.inputs.peek::<ScrollConfig>().unwrap_or_default();
    config
        .edge_effect
        .unwrap_or_else(|| defaults(node, root).edge_effect)
}

pub(crate) fn pan_buttons(node: &Node, root: Option<&Env>) -> PanButtons {
    let config = node.inputs.peek::<ScrollConfig>().unwrap_or_default();
    config
        .pan_buttons
        .unwrap_or_else(|| defaults(node, root).pan_buttons)
}

pub(crate) fn kinetic_scrolling(node: &Node, root: Option<&Env>) -> bool {
    let config = node.inputs.peek::<ScrollConfig>().unwrap_or_default();
    config
        .kinetic_scrolling
        .unwrap_or_else(|| defaults(node, root).kinetic_scrolling)
}

fn defaults(node: &Node, root: Option<&Env>) -> ScrollDefaults {
    let mut env = node.env.as_deref().or(root);
    let mut defaults = ScrollDefaults::default();
    while let Some(layer) = env {
        if let Some(value) = layer.own_property::<ScrollDefaults>() {
            defaults = *value;
            break;
        }
        if let Some(signal) = layer.own_property::<ui_core::Signal<ScrollDefaults>>() {
            defaults = signal.peek();
            break;
        }
        env = layer.parent().map(|parent| parent.as_ref());
    }
    defaults
}

pub(crate) fn motion_preference(
    node: &Node,
    root: Option<&Env>,
    fallback: MotionPreference,
) -> MotionPreference {
    let mut env = node.env.as_deref().or(root);
    while let Some(layer) = env {
        let preference = layer
            .own_property::<ui_core::view::MotionPreference>()
            .copied()
            .or_else(|| {
                layer
                    .own_property::<ui_core::Signal<ui_core::view::MotionPreference>>()
                    .map(ui_core::Signal::peek)
            });
        if let Some(preference) = preference {
            return MotionPreference {
                reduce: preference.reduces(fallback.reduce),
                ..fallback
            };
        }
        env = layer.parent().map(|parent| parent.as_ref());
    }
    fallback
}

#[derive(Clone, Copy)]
struct ScrollMotion {
    from: ScrollOffset,
    target: ScrollOffset,
    started: f64,
    duration: f64,
}

/// How quickly the painted wheel position follows its target, in inverse seconds.
/// A critically damped follower has no overshoot and settles in roughly 6/ω.
const WHEEL_RESPONSE: f64 = 40.0;
/// Fixed integration step: wheel events can arrive sub-millisecond apart, while a
/// frame can be many milliseconds later, and the spring must be stable for both.
const WHEEL_STEP: f64 = 1.0 / 240.0;
/// Snapping thresholds: a tenth of a pixel of travel per frame is invisible, and
/// a critically damped tail keeps a tiny velocity long after the position lands.
const WHEEL_SETTLE_DISTANCE: f32 = 0.25;
const WHEEL_SETTLE_VELOCITY: f32 = 8.0;

fn ease_out_sample(from: f32, target: f32, progress: f32) -> f32 {
    from + (target - from) * Easing::EaseOut.apply(progress)
}

fn ease_out_velocity(from: f32, target: f32, duration: f64, progress: f32) -> f32 {
    let remaining = 1.0 - progress.clamp(0.0, 1.0);
    (target - from) / duration as f32 * 3.0 * remaining * remaining
}

impl ScrollMotion {
    fn progress_at(&self, now: f64) -> f32 {
        ((now - self.started) / self.duration).clamp(0.0, 1.0) as f32
    }

    fn position_at(&self, now: f64) -> ScrollOffset {
        let progress = self.progress_at(now);
        ScrollOffset {
            x: ease_out_sample(self.from.x, self.target.x, progress),
            y: ease_out_sample(self.from.y, self.target.y, progress),
        }
    }

    fn velocity_at(&self, now: f64) -> ScrollOffset {
        let progress = self.progress_at(now);
        ScrollOffset {
            x: ease_out_velocity(self.from.x, self.target.x, self.duration, progress),
            y: ease_out_velocity(self.from.y, self.target.y, self.duration, progress),
        }
    }
}

/// The wheel target and the velocity the paint is carrying toward it.
///
/// Detents only move `target`; the painted offset is integrated by a critically
/// damped spring. Restarting an ease per detent resets its progress and pins the
/// paint near the previous detent's initial speed, so a fast burst crawls and
/// spends the settle tail catching up. A follower keeps both position and
/// velocity across retargets, and its steady-state speed matches the wheel.
#[derive(Clone, Copy)]
struct WheelFollow {
    target: ScrollOffset,
    velocity: ScrollOffset,
    last: f64,
}

impl WheelFollow {
    fn new(target: ScrollOffset, velocity: ScrollOffset, now: f64) -> Self {
        Self {
            target,
            velocity,
            last: now,
        }
    }

    /// Integrate to `now`; returns whether both axes settled on the target.
    fn advance(&mut self, offset: &mut ScrollOffset, now: f64) -> bool {
        let elapsed = (now - self.last).max(0.0).min(0.25);
        self.last += elapsed;
        if elapsed > 0.0 {
            let steps = ((elapsed / WHEEL_STEP).ceil() as usize).clamp(1, 60);
            let step = (elapsed / steps as f64) as f32;
            let omega = WHEEL_RESPONSE as f32;
            for _ in 0..steps {
                Self::step(
                    &mut offset.x,
                    &mut self.velocity.x,
                    self.target.x,
                    omega,
                    step,
                );
                Self::step(
                    &mut offset.y,
                    &mut self.velocity.y,
                    self.target.y,
                    omega,
                    step,
                );
            }
        }
        let resting = (self.target.x - offset.x).abs() <= WHEEL_SETTLE_DISTANCE
            && (self.target.y - offset.y).abs() <= WHEEL_SETTLE_DISTANCE
            && self.velocity.x.abs() <= WHEEL_SETTLE_VELOCITY
            && self.velocity.y.abs() <= WHEEL_SETTLE_VELOCITY;
        if resting {
            *offset = self.target;
            self.velocity = ScrollOffset::default();
        }
        resting
    }

    /// One semi-implicit Euler step of `x'' = ω²(target - x) - 2ωx'`.
    fn step(position: &mut f32, velocity: &mut f32, target: f32, omega: f32, step: f32) {
        let acceleration = omega * omega * (target - *position) - 2.0 * omega * *velocity;
        *velocity += acceleration * step;
        *position += *velocity * step;
    }
}

#[derive(Clone, Copy, Default)]
struct PanVelocity {
    velocity: ScrollOffset,
    sampled: Option<f64>,
}

#[derive(Clone, Copy)]
struct KineticAxis {
    from: f32,
    speed: f32,
    started: f64,
}

impl KineticAxis {
    fn sample(self, now: f64) -> (f32, bool) {
        let duration = self.speed.abs() / 2400.0;
        let elapsed = ((now - self.started).max(0.0) as f32).min(duration);
        let distance = self.speed * elapsed - self.speed.signum() * 1200.0 * elapsed * elapsed;
        (self.from + distance, elapsed >= duration)
    }

    fn advance(
        self,
        now: f64,
        maximum: Option<f32>,
        limit: f32,
        feedback: &mut ElasticAxis,
    ) -> (f32, bool) {
        if let Some(maximum) = maximum {
            let bound = if self.speed > 0.0 { maximum } else { 0.0 };
            let distance = ((bound - self.from) * self.speed.signum()).max(0.0);
            let remaining = self.speed * self.speed - 4800.0 * distance;
            if remaining >= 0.0 {
                let velocity = remaining.sqrt();
                let elapsed = 2.0 * distance / (self.speed.abs() + velocity);
                let impact = self.started + f64::from(elapsed);
                if now >= impact {
                    if limit > 0.0 && velocity > 0.0 {
                        feedback.impact(impact, self.speed.signum() * velocity, limit, now);
                    }
                    return (bound, true);
                }
            }
        }
        self.sample(now)
    }
}

#[derive(Clone, Copy)]
struct ElasticRelease {
    started: f64,
    distance: f32,
    velocity: f32,
    frequency: f32,
}

impl ElasticRelease {
    fn resting(started: f64, distance: f32) -> Self {
        Self {
            started,
            distance,
            velocity: 0.0,
            frequency: 20.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ElasticAxis {
    distance: f32,
    release: Option<ElasticRelease>,
    source_y: bool,
}

impl ElasticAxis {
    fn unwind(&mut self, delta: f32, now: f64) -> f32 {
        if self.distance * delta >= 0.0 || self.distance == 0.0 {
            return delta;
        }
        let consumed = delta.signum() * delta.abs().min(self.distance.abs());
        self.distance += consumed;
        if self.distance == 0.0 {
            *self = Self::default();
        } else if self.release.is_some() {
            self.release = Some(ElasticRelease::resting(now, self.distance));
        }
        delta - consumed
    }

    fn stretch(&mut self, delta: f32, viewport: f32, source_y: bool) -> bool {
        let limit = (viewport * 0.25).min(96.0);
        if limit <= 0.0 || delta == 0.0 {
            return false;
        }
        let previous = self.distance;
        self.distance =
            (previous + delta * 0.35 * (1.0 - previous.abs() / limit)).clamp(-limit, limit);
        self.release = None;
        self.source_y = source_y;
        self.distance != previous
    }

    fn release(&mut self, horizontal: bool, vertical: bool, now: f64) {
        if self.distance != 0.0
            && self.release.is_none()
            && if self.source_y { vertical } else { horizontal }
        {
            self.release = Some(ElasticRelease::resting(now, self.distance));
        }
    }

    fn impact(&mut self, started: f64, velocity: f32, limit: f32, now: f64) {
        self.release = Some(ElasticRelease {
            started,
            distance: 0.0,
            velocity,
            frequency: 20.0_f32.max(velocity.abs() / (std::f32::consts::E * limit)),
        });
        self.advance(now);
    }

    fn advance(&mut self, now: f64) {
        if let Some(release) = self.release {
            let elapsed = (now - release.started).max(0.0) as f32;
            let coefficient = release.velocity + release.frequency * release.distance;
            let decay = (-release.frequency * elapsed).exp();
            self.distance = (release.distance + coefficient * elapsed) * decay;
            let velocity = (release.velocity - release.frequency * coefficient * elapsed) * decay;
            if self.distance.abs() < 0.01 && velocity.abs() < 0.1 {
                *self = Self::default();
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ScrollState {
    pub(crate) offset: ScrollOffset,
    motion: Option<ScrollMotion>,
    wheel: Option<WheelFollow>,
    elastic_x: ElasticAxis,
    elastic_y: ElasticAxis,
    pan_velocity: PanVelocity,
    kinetic_x: Option<KineticAxis>,
    kinetic_y: Option<KineticAxis>,
    maximum: Option<ScrollOffset>,
    feedback_limit: ScrollOffset,
}

impl ScrollState {
    /// Rebase content coordinates while preserving motion time and velocity.
    pub(crate) fn rebase(&mut self, delta: ScrollOffset) {
        let shift = |offset: &mut ScrollOffset| {
            offset.x += delta.x;
            offset.y += delta.y;
        };
        shift(&mut self.offset);
        if let Some(motion) = &mut self.motion {
            shift(&mut motion.from);
            shift(&mut motion.target);
        }
        if let Some(wheel) = &mut self.wheel {
            shift(&mut wheel.target);
        }
        if let Some(kinetic) = &mut self.kinetic_x {
            kinetic.from += delta.x;
        }
        if let Some(kinetic) = &mut self.kinetic_y {
            kinetic.from += delta.y;
        }
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.motion.is_some()
            || self.wheel.is_some()
            || self.kinetic_x.is_some()
            || self.kinetic_y.is_some()
            || self.elastic_x.release.is_some()
            || self.elastic_y.release.is_some()
    }

    pub(crate) fn visual_offset(&self) -> ScrollOffset {
        ScrollOffset {
            x: self.offset.x + self.elastic_x.distance,
            y: self.offset.y + self.elastic_y.distance,
        }
    }

    pub(crate) fn cancel_kinetic(&mut self) {
        self.kinetic_x = None;
        self.kinetic_y = None;
        self.pan_velocity = PanVelocity::default();
    }

    pub(crate) fn interrupt(&mut self, now: f64, preference: MotionPreference) -> bool {
        let changed = self.advance(now, preference);
        self.motion = None;
        self.wheel = None;
        self.cancel_kinetic();
        changed
    }

    pub(crate) fn sample_pan(&mut self, previous: ScrollOffset, duration: f64, now: f64) {
        if !duration.is_finite() || duration <= 0.0 {
            return;
        }
        let sample = ScrollOffset {
            x: ((self.offset.x - previous.x) / duration as f32).clamp(-6000.0, 6000.0),
            y: ((self.offset.y - previous.y) / duration as f32).clamp(-6000.0, 6000.0),
        };
        if sample.x == 0.0 && sample.y == 0.0 {
            return;
        }
        let recent = self
            .pan_velocity
            .sampled
            .is_some_and(|sampled| now - sampled <= 0.1);
        let blend = |current: f32, next: f32| {
            if recent && current * next > 0.0 {
                (current + next) * 0.5
            } else {
                next
            }
        };
        self.pan_velocity = PanVelocity {
            velocity: ScrollOffset {
                x: blend(self.pan_velocity.velocity.x, sample.x),
                y: blend(self.pan_velocity.velocity.y, sample.y),
            },
            sampled: Some(now),
        };
    }

    pub(crate) fn release_pan(&mut self, now: f64, enabled: bool, preference: MotionPreference) {
        self.release_feedback(true, true, now);
        let sample = std::mem::take(&mut self.pan_velocity);
        if !enabled || preference.reduce || sample.sampled.is_none_or(|sampled| now - sampled > 0.1)
        {
            return;
        }
        let axis = |from: f32, speed: f32, stretch: f32| {
            (speed.abs() >= 30.0 && stretch == 0.0).then_some(KineticAxis {
                from,
                speed,
                started: now,
            })
        };
        self.kinetic_x = axis(self.offset.x, sample.velocity.x, self.elastic_x.distance);
        self.kinetic_y = axis(self.offset.y, sample.velocity.y, self.elastic_y.distance);
    }

    pub(crate) fn clear_feedback(&mut self, horizontal: bool, vertical: bool) {
        if horizontal {
            self.elastic_x = ElasticAxis::default();
            self.feedback_limit.x = 0.0;
        }
        if vertical {
            self.elastic_y = ElasticAxis::default();
            self.feedback_limit.y = 0.0;
        }
    }

    pub(crate) fn configure_feedback(&mut self, viewport: ScrollOffset, allowed: (bool, bool)) {
        self.clear_feedback(!allowed.0, !allowed.1);
        self.feedback_limit = ScrollOffset {
            x: if allowed.0 {
                (viewport.x * 0.25).min(96.0)
            } else {
                0.0
            },
            y: if allowed.1 {
                (viewport.y * 0.25).min(96.0)
            } else {
                0.0
            },
        };
    }

    pub(crate) fn stretch(
        &mut self,
        delta: ScrollOffset,
        viewport: ScrollOffset,
        mapped: bool,
    ) -> bool {
        let horizontal = self.elastic_x.stretch(delta.x, viewport.x, mapped);
        let vertical = self.elastic_y.stretch(delta.y, viewport.y, true);
        horizontal || vertical
    }

    pub(crate) fn release_feedback(&mut self, horizontal: bool, vertical: bool, now: f64) {
        self.elastic_x.release(horizontal, vertical, now);
        self.elastic_y.release(horizontal, vertical, now);
    }

    pub(crate) fn unwind_feedback(
        &mut self,
        delta: ScrollOffset,
        mapped: bool,
        now: f64,
    ) -> ScrollOffset {
        if mapped {
            ScrollOffset {
                x: delta.x,
                y: self.elastic_x.unwind(delta.y, now),
            }
        } else {
            ScrollOffset {
                x: self.elastic_x.unwind(delta.x, now),
                y: self.elastic_y.unwind(delta.y, now),
            }
        }
    }

    pub(crate) fn wheel_target(&self) -> ScrollOffset {
        self.wheel.map_or(self.offset, |wheel| wheel.target)
    }

    pub(crate) fn programmatic_target(&self) -> ScrollOffset {
        self.motion.map_or(self.offset, |motion| motion.target)
    }

    pub(crate) fn request(
        &mut self,
        target: ScrollOffset,
        behavior: ScrollBehavior,
        now: f64,
        preference: MotionPreference,
    ) -> bool {
        let visual = self.visual_offset();
        let was_animating = self.is_animating();
        self.cancel_kinetic();
        self.wheel = None;
        self.clear_feedback(true, true);
        let previous = self.offset;
        if behavior != ScrollBehavior::Smooth {
            self.jump(target);
        } else if self.motion.is_none_or(|motion| motion.target != target) {
            self.animate(target, now, preference);
        }
        previous != self.offset || visual != self.offset || was_animating != self.is_animating()
    }

    /// Correct measured destinations without restarting the accepted motion clock.
    pub(crate) fn retarget(&mut self, target: ScrollOffset, now: f64) -> bool {
        if self.programmatic_target() == target {
            return false;
        }
        if let Some(motion) = &mut self.motion {
            let remaining = 1.0 - Easing::EaseOut.apply(motion.progress_at(now));
            if remaining > 0.0001 {
                motion.from.x += (motion.target.x - target.x) * (1.0 - remaining) / remaining;
                motion.from.y += (motion.target.y - target.y) * (1.0 - remaining) / remaining;
                motion.target = target;
                return true;
            }
        }
        self.jump(target);
        true
    }

    pub(crate) fn cancel_wheel(&mut self) {
        self.wheel = None;
    }

    pub(crate) fn jump(&mut self, target: ScrollOffset) {
        self.offset = target;
        self.motion = None;
        self.wheel = None;
        self.kinetic_x = None;
        self.kinetic_y = None;
    }

    /// Move a wheel target. Successive detents only extend the target; the painted
    /// offset keeps the velocity and progress it already has.
    pub(crate) fn wheel(&mut self, target: ScrollOffset, now: f64, preference: MotionPreference) {
        if preference.reduce || self.offset == target {
            self.jump(target);
            return;
        }
        self.advance(now, preference);
        self.cancel_kinetic();
        match &mut self.wheel {
            Some(wheel) => wheel.target = target,
            None => {
                let velocity = self
                    .motion
                    .take()
                    .map_or(ScrollOffset::default(), |motion| motion.velocity_at(now));
                self.wheel = Some(WheelFollow::new(target, velocity, now));
            }
        }
    }

    fn animate(&mut self, target: ScrollOffset, now: f64, preference: MotionPreference) {
        self.advance(now, preference);
        self.cancel_kinetic();
        let base_duration = 0.25 * f64::from(preference.duration_scale);
        if preference.reduce
            || base_duration <= 0.0
            || !base_duration.is_finite()
            || self.offset == target
        {
            self.jump(target);
        } else {
            if base_duration <= 0.001 {
                self.jump(target);
                return;
            }
            self.motion = Some(ScrollMotion {
                from: self.offset,
                target,
                started: now,
                duration: base_duration,
            });
        }
    }

    pub(crate) fn advance(&mut self, now: f64, preference: MotionPreference) -> bool {
        let previous_visual = self.visual_offset();
        if preference.reduce {
            self.clear_feedback(true, true);
            self.cancel_kinetic();
        } else {
            self.elastic_x.advance(now);
            self.elastic_y.advance(now);
        }
        if let Some(axis) = self.kinetic_x {
            let (position, complete) = axis.advance(
                now,
                self.maximum.map(|maximum| maximum.x),
                self.feedback_limit.x,
                &mut self.elastic_x,
            );
            self.offset.x = position;
            if complete {
                self.kinetic_x = None;
            }
        }
        if let Some(axis) = self.kinetic_y {
            let (position, complete) = axis.advance(
                now,
                self.maximum.map(|maximum| maximum.y),
                self.feedback_limit.y,
                &mut self.elastic_y,
            );
            self.offset.y = position;
            if complete {
                self.kinetic_y = None;
            }
        }
        let previous = self.offset;
        if self.wheel.is_some() {
            if preference.reduce {
                let target = self.wheel_target();
                self.jump(target);
            } else {
                let mut offset = self.offset;
                let settled = self
                    .wheel
                    .as_mut()
                    .is_some_and(|wheel| wheel.advance(&mut offset, now));
                self.offset = offset;
                if settled {
                    self.wheel = None;
                }
            }
        }
        if let Some(motion) = self.motion {
            let progress = motion.progress_at(now);
            if preference.reduce || progress >= 1.0 {
                self.jump(motion.target);
            } else {
                self.offset = motion.position_at(now);
            }
        }
        self.offset != previous || self.visual_offset() != previous_visual
    }

    pub(crate) fn constrain(&mut self, maximum: ScrollOffset, now: f64) {
        if let Some(previous) = self.maximum {
            if previous.x != maximum.x {
                self.elastic_x = ElasticAxis::default();
            }
            if previous.y != maximum.y {
                self.elastic_y = ElasticAxis::default();
            }
        }
        self.maximum = Some(maximum);
        if self.kinetic_x.is_some_and(|axis| {
            (self.offset.x <= 0.0 && axis.speed < 0.0)
                || (self.offset.x >= maximum.x && axis.speed > 0.0)
        }) {
            self.kinetic_x = None;
        }
        if self.kinetic_y.is_some_and(|axis| {
            (self.offset.y <= 0.0 && axis.speed < 0.0)
                || (self.offset.y >= maximum.y && axis.speed > 0.0)
        }) {
            self.kinetic_y = None;
        }
        self.offset.x = self.offset.x.clamp(0.0, maximum.x);
        self.offset.y = self.offset.y.clamp(0.0, maximum.y);
        let mut wheel_settled = false;
        if let Some(wheel) = self.wheel.as_mut() {
            wheel.target.x = wheel.target.x.clamp(0.0, maximum.x);
            wheel.target.y = wheel.target.y.clamp(0.0, maximum.y);
            if wheel.target.x == self.offset.x {
                wheel.velocity.x = 0.0;
            }
            if wheel.target.y == self.offset.y {
                wheel.velocity.y = 0.0;
            }
            if (self.offset.x <= 0.0 && wheel.velocity.x < 0.0)
                || (self.offset.x >= maximum.x && wheel.velocity.x > 0.0)
            {
                wheel.velocity.x = 0.0;
            }
            if (self.offset.y <= 0.0 && wheel.velocity.y < 0.0)
                || (self.offset.y >= maximum.y && wheel.velocity.y > 0.0)
            {
                wheel.velocity.y = 0.0;
            }
            wheel_settled = wheel.target == self.offset;
        }
        if wheel_settled {
            self.wheel = None;
        }
        if let Some(motion) = self.motion.as_mut() {
            let previous = motion.target;
            motion.target.x = motion.target.x.clamp(0.0, maximum.x);
            motion.target.y = motion.target.y.clamp(0.0, maximum.y);
            if motion.target == self.offset {
                self.motion = None;
            } else if motion.target != previous {
                motion.duration = (motion.duration - (now - motion.started).max(0.0)).max(0.001);
                motion.from = self.offset;
                motion.started = now;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(pixels: f32) -> ScrollOffset {
        ScrollOffset { x: 0.0, y: pixels }
    }

    #[test]
    fn a_continuous_wheel_burst_keeps_up_with_the_wheel() {
        let preference = MotionPreference::default();
        let mut state = ScrollState::default();
        let mut now = 1.0;
        state.wheel(down(40.0), now, preference);
        let mut painted = Vec::new();
        for event in 0..120 {
            now += 0.003;
            state.advance(now, preference);
            let target = state.wheel_target();
            state.wheel(
                ScrollOffset {
                    x: target.x,
                    y: target.y + 40.0,
                },
                now,
                preference,
            );
            if event % 5 == 4 {
                now += 0.001;
                state.advance(now, preference);
                painted.push(state.offset.y);
            }
        }

        // A 3ms detent cadence asks for 13,333 px/s; five detents per 16ms frame is
        // about 213px. A follower that restarts its ease every detent crawls at a few
        // pixels instead, then spends the settle time catching up after the burst.
        let per_frame: Vec<f32> = painted.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let steady = &per_frame[per_frame.len() / 2..];
        let average = steady.iter().sum::<f32>() / steady.len() as f32;
        assert!(
            average > 150.0,
            "the paint must travel with the wheel; steady frame was {average}px"
        );
        assert!(
            painted.windows(2).all(|pair| pair[1] > pair[0]),
            "every frame during the burst must move the paint"
        );

        let target = state.wheel_target();
        for _ in 0..20 {
            now += 0.016;
            state.advance(now, preference);
        }
        assert!(
            (state.offset.y - target.y).abs() < 1.0,
            "the follower must settle after the burst, not carry a long tail"
        );
        assert!(!state.is_animating(), "a settled wheel owns no frames");
    }

    #[test]
    fn a_wheel_retarget_carries_the_motion_already_painted() {
        let preference = MotionPreference::default();
        let mut state = ScrollState::default();
        state.wheel(down(40.0), 1.0, preference);
        state.advance(1.05, preference);
        let before = state.offset;
        let velocity = state.wheel.expect("the detent is still in flight").velocity;
        assert!(velocity.y > 100.0, "the retarget needs real speed");

        state.wheel(down(80.0), 1.05, preference);
        assert_eq!(
            state.offset, before,
            "retargeting must not move the painted position"
        );
        state.advance(1.051, preference);

        let moved = state.offset.y - before.y;
        let expected = velocity.y * 0.001;
        assert!(
            (moved - expected).abs() <= expected.abs() * 0.25,
            "the follower must keep its velocity across a retarget: expected {expected}, got {moved}"
        );
    }

    #[test]
    fn content_rebase_preserves_smooth_wheel_and_kinetic_motion() {
        let preference = MotionPreference::default();
        for kind in 0..3 {
            let mut original = ScrollState::default();
            let mut rebased = ScrollState::default();
            for state in [&mut original, &mut rebased] {
                state.offset = down(500.0);
                match kind {
                    0 => {
                        state.request(
                            down(900.0),
                            ui_core::input::scroll::ScrollBehavior::Smooth,
                            1.0,
                            preference,
                        );
                    }
                    1 => state.wheel(down(900.0), 1.0, preference),
                    _ => {
                        state.kinetic_y = Some(super::KineticAxis {
                            from: 500.0,
                            speed: 600.0,
                            started: 1.0,
                        });
                    }
                }
                state.advance(1.04, preference);
            }
            rebased.rebase(down(37.0));
            for time in [1.05, 1.08, 1.12] {
                original.advance(time, preference);
                rebased.advance(time, preference);
                assert!(
                    (rebased.offset.y - original.offset.y - 37.0).abs() < 0.001,
                    "content correction must preserve motion kind {kind} at {time}"
                );
            }
        }
    }

    #[test]
    fn reduced_motion_puts_the_wheel_on_its_target() {
        let mut state = ScrollState::default();
        state.wheel(down(40.0), 1.0, MotionPreference::new(true, 1.0));
        assert_eq!(state.offset, down(40.0));
        assert!(!state.is_animating());
    }
}
