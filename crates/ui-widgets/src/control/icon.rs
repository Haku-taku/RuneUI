//! A glyph in an em box, expressed as a retained view.

use ui_core::text::Variations;
use ui_core::{Color, Family, NodeElement, Styled, Text, TextAlign, View, Weight, text};

/// The three Material Symbols families, i.e. the shape of the icon set.
///
/// A control may carry any `Family`; this enum is the convenience entrance for the
/// bundled Material Symbols faces, not a closed set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconSet {
    #[default]
    Outlined,
    Rounded,
    Sharp,
}

impl IconSet {
    /// The family name the platform font provider resolves.
    pub const fn family(self) -> &'static str {
        match self {
            Self::Outlined => "Material Symbols Outlined",
            Self::Rounded => "Material Symbols Rounded",
            Self::Sharp => "Material Symbols Sharp",
        }
    }
}

/// One icon: a glyph, the face that draws it, and the variable axes that shape it.
///
/// The glyph is addressed by codepoint rather than by ligature name, so drawing it
/// needs no shaping feature and its advance is exactly one em — the same choice the
/// legacy `IconSource` made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Icon {
    family: Family,
    glyph: char,
    size: f32,
    ink: Option<Color>,
    fill: f32,
    weight: Weight,
    grade: f32,
}

impl Icon {
    /// A Material Symbols glyph by name, resolved through the generated table.
    pub fn glyph(name: &str, set: IconSet) -> Self {
        Self {
            family: Family::Named(set.family()),
            glyph: crate::icon::lookup_public(name),
            size: 24.0,
            ink: None,
            fill: 0.0,
            weight: Weight::REGULAR,
            grade: 0.0,
        }
    }

    /// An SF Symbols glyph by Apple's name.
    pub fn sf(name: &str) -> Self {
        Self {
            family: Family::Named(crate::icon::SF_SYMBOLS_FAMILY),
            glyph: crate::icon::sf_lookup_public(name),
            size: 24.0,
            ink: None,
            fill: 0.0,
            weight: Weight::REGULAR,
            grade: 0.0,
        }
    }

    /// Any glyph at a raw codepoint in `family`.
    pub fn from_parts(family: Family, glyph: char) -> Self {
        Self {
            family,
            glyph,
            size: 24.0,
            ink: None,
            fill: 0.0,
            weight: Weight::REGULAR,
            grade: 0.0,
        }
    }

    /// The em box the glyph is drawn in.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.max(0.0);
        self
    }

    /// The glyph's ink; `None` inherits the surrounding text colour.
    pub fn ink(mut self, ink: impl Into<Color>) -> Self {
        self.ink = Some(ink.into());
        self
    }

    /// The `FILL` axis: 0 outlined, 1 filled.
    pub fn fill(mut self, fill: f32) -> Self {
        self.fill = fill;
        self
    }

    /// The `wght` axis: stroke width, not a face choice.
    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    /// The `GRAD` axis: emphasis.
    pub fn grade(mut self, grade: f32) -> Self {
        self.grade = grade;
        self
    }

    /// Build the glyph into a fixed em box.
    ///
    /// A face may advance less than one em per glyph; centring the advance keeps the
    /// mark on the slot's centre instead of at the pen origin. The box, not the line
    /// height, is the control's extent.
    pub fn view(self) -> Text {
        let variations = Variations::NONE
            .fill(self.fill)
            .optical_size(self.size)
            .grade(self.grade);
        let mut text = text(self.glyph.to_string())
            .class("ui-icon")
            .font_family(self.family)
            .font_size(self.size)
            .font_weight(self.weight)
            .font_variations(variations)
            .text_align(TextAlign::Center)
            .width(self.size)
            .height(self.size);
        if let Some(ink) = self.ink {
            text = text.color(ink);
        }
        text
    }

    /// Insert this icon as a view.
    pub fn into_view(self) -> View {
        self.view().into()
    }
}
