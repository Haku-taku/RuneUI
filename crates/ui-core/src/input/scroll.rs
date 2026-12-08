//! Native scroll semantics, independent of the logical-pixel movement in an event.

pub mod request;
pub use request::{ScrollError, ScrollOutcome, ScrollRequest};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollSource {
    #[default]
    Unknown,
    Wheel,
    WheelTilt,
    Finger,
    Continuous,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollPrecision {
    #[default]
    Unknown,
    Discrete,
    Precise,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollPhase {
    #[default]
    Unspecified,
    Started,
    Updated,
    Ended,
    Momentum,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollInput {
    pub source: ScrollSource,
    pub precision: ScrollPrecision,
    pub phase_x: ScrollPhase,
    pub phase_y: ScrollPhase,
    /// Native wrapping milliseconds; its epoch is not the engine animation clock.
    pub time: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverscrollBehavior {
    #[default]
    Auto,
    Contain,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollBehavior {
    #[default]
    Auto,
    Instant,
    Smooth,
}

/// One engine-owned scroller's position in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollOffset {
    pub x: f32,
    pub y: f32,
}

/// Absolute physical-axis coordinates; omitted axes keep their current position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollToOptions {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub behavior: ScrollBehavior,
}

/// Alignment for a collection key, resolved against its current geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollAlignment {
    #[default]
    Nearest,
    Start,
    Center,
    End,
}

impl ScrollToOptions {
    /// Resolve omitted axes at execution time and normalize non-finite inputs to zero.
    pub fn position(self, current: ScrollOffset) -> ScrollOffset {
        fn coordinate(value: Option<f32>, current: f32) -> f32 {
            value.map_or(current, |value| if value.is_finite() { value } else { 0.0 })
        }
        ScrollOffset {
            x: coordinate(self.x, current.x),
            y: coordinate(self.y, current.y),
        }
    }
}

/// Smoothing for discrete wheel input, separate from programmatic scroll behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WheelSmoothing {
    #[default]
    Auto,
    Off,
    On,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EdgeEffect {
    #[default]
    Platform,
    None,
    Elastic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanButtons(u8);

impl PanButtons {
    pub const NONE: Self = Self(0);
    pub const PRIMARY: Self = Self(1);
    pub const SECONDARY: Self = Self(2);
    pub const MIDDLE: Self = Self(4);

    pub const fn contains(self, button: super::event::PointerButton) -> bool {
        let flag = match button {
            super::event::PointerButton::Primary => Self::PRIMARY,
            super::event::PointerButton::Secondary => Self::SECONDARY,
            super::event::PointerButton::Middle => Self::MIDDLE,
        };
        self.0 & flag.0 != 0
    }
}

impl std::ops::BitOr for PanButtons {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Framework scroll policy inherited through an environment property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollDefaults {
    pub wheel_smoothing: WheelSmoothing,
    pub edge_effect: EdgeEffect,
    pub pan_buttons: PanButtons,
    pub kinetic_scrolling: bool,
}

impl Default for ScrollDefaults {
    fn default() -> Self {
        Self {
            wheel_smoothing: WheelSmoothing::Auto,
            edge_effect: EdgeEffect::Platform,
            pan_buttons: PanButtons::NONE,
            kinetic_scrolling: true,
        }
    }
}

/// Per-container overrides; unspecified fields keep their inherited defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollConfig {
    pub wheel_smoothing: Option<WheelSmoothing>,
    pub edge_effect: Option<EdgeEffect>,
    pub pan_buttons: Option<PanButtons>,
    pub kinetic_scrolling: Option<bool>,
}
