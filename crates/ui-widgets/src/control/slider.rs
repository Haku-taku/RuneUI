//! A one-dimensional slider under the retained view protocol.

use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Identity, Interactive, Key, Modifiers, NodeElement,
    ParentElement, RootAttributes, Sense, Signal, View,
};
use ui_css::InlineStyle;
use ui_platform::CssViewExt;

use super::custom_property;

/// One slider: a caller-owned value between `min` and `max`.
///
/// The control owns the pointer and keyboard gestures and emits the part classes
/// `rail`, `progress`, `halo` and `thumb`, plus `--progress` as a percentage, so a
/// stylesheet paints the appearance. Caller children are appended after the parts
/// (a value label, for example) and are normally positioned by CSS.
///
/// The value is snapped to `step` on every write; `step` must be positive.
#[derive(PartialEq, ui_core::Component)]
pub struct Slider {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    value: Signal<f32>,
    min: f32,
    max: f32,
    step: f32,
    disabled: bool,
}

impl Slider {
    /// A slider over `value` in `0..=100`, stepped by one.
    pub fn new(value: Signal<f32>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            value,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            disabled: false,
        }
    }

    /// Set the closed range the value lives in.
    pub fn range(mut self, min: f32, max: f32) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        self.min = min;
        self.max = max;
        self
    }

    /// Set the increment keyboard steps and pointer writes snap to.
    pub fn step(mut self, step: f32) -> Self {
        self.step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0
        };
        self
    }

    /// An inert slider: the engine removes it from focus and drops its input,
    /// while the rail still paints its value.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for Slider {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let value = self.value.get();
        let drag_origin = cx.use_signal(ui_core::Id::str("drag-origin"), || value);
        let progress = if self.max > self.min {
            100.0 * (value - self.min) / (self.max - self.min)
        } else {
            0.0
        }
        .clamp(0.0, 100.0);
        let style = InlineStyle::new(vec![custom_property("--progress", &format!("{progress}%"))]);
        let mut root = ui_core::div()
            .class("ui-slider")
            .role(Role::SLIDER)
            .sense(Sense::CLICK | Sense::DRAG | Sense::FOCUSABLE)
            .disabled(self.disabled)
            .css(style);
        for (key, name) in [
            (Key::Left, "decrease"),
            (Key::Down, "decrease"),
            (Key::Right, "increase"),
            (Key::Up, "increase"),
            (Key::Home, "minimum"),
            (Key::End, "maximum"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(name));
        }
        root = root
            .child(ui_core::div().class("rail"))
            .child(ui_core::div().class("progress"))
            .child(ui_core::div().class("halo"))
            .child(ui_core::div().class("thumb"))
            .child(cx.children());
        let state = Snap {
            value: self.value.clone(),
            min: self.min,
            max: self.max,
            step: self.step,
        };
        let clicked = state.clone();
        root = root.on(EventKind::Click, move |event| {
            clicked.set_from_pointer(event)
        });
        let origin = drag_origin.clone();
        let started = state.clone();
        root = root.on(EventKind::DragStarted, move |event| {
            origin.set(started.value.peek());
            started.set_from_pointer(event);
        });
        let moved = state.clone();
        root = root.on(
            EventKind::DragMoved | EventKind::DragDropped,
            move |event| moved.set_from_pointer(event),
        );
        let cancelled = state.clone();
        root = root.on(EventKind::DragCancelled, move |_| {
            cancelled.value.set(drag_origin.get())
        });
        let keyed = state;
        root = root.on(EventKind::Shortcut, move |event| {
            match event.shortcut.map(|id| id.0) {
                Some("decrease") => keyed.set(keyed.value.peek() - keyed.step),
                Some("increase") => keyed.set(keyed.value.peek() + keyed.step),
                Some("minimum") => keyed.set(keyed.min),
                Some("maximum") => keyed.set(keyed.max),
                _ => {}
            }
        });
        root
    }
}

/// The value and range captured by a gesture handler.
#[derive(Clone)]
struct Snap {
    value: Signal<f32>,
    min: f32,
    max: f32,
    step: f32,
}

impl Snap {
    fn set(&self, value: f32) {
        let value = snap(value, self.min, self.max, self.step);
        if self.value.peek() != value {
            self.value.set(value);
        }
    }

    fn set_from_pointer(&self, event: &ui_core::EventCtx<'_>) {
        if let (Some(local), Some(size)) = (event.local, event.size)
            && size.w > 0.0
        {
            let fraction = (local.x / size.w).clamp(0.0, 1.0);
            self.set(self.min + fraction * (self.max - self.min));
        }
    }
}

/// Snap `value` to the nearest `step` inside `min..=max`.
///
/// A pointer position is continuous, so every write goes through this rule; the
/// slider never reports a value the caller did not declare a step for.
pub fn snap(value: f32, min: f32, max: f32, step: f32) -> f32 {
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    let clamped = if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    };
    let steps = ((clamped - min) / step).round();
    (min + steps * step).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::snap;

    #[test]
    fn a_pointer_value_snaps_to_the_declared_step_and_range() {
        assert_eq!(snap(12.4, 0.0, 100.0, 1.0), 12.0);
        assert_eq!(snap(12.6, 0.0, 100.0, 1.0), 13.0);
        assert_eq!(snap(0.26, 0.0, 1.0, 0.1), 0.3);
        assert_eq!(snap(-5.0, 0.0, 100.0, 1.0), 0.0);
        assert_eq!(snap(120.0, 0.0, 100.0, 1.0), 100.0);
        assert_eq!(snap(f32::NAN, 10.0, 20.0, 1.0), 10.0);
    }
}
