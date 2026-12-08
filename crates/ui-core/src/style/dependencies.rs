use crate::layout::transition::LayoutProperty;
use crate::render::paint::PaintProperty;
use crate::text::TextProperty;

#[derive(Clone)]
pub(crate) struct DisplayStyle {
    pub decorations: std::sync::Arc<[super::DecorationBinding]>,
    pub paint: crate::render::paint::PaintStyle,
    pub text: crate::text::TextMetrics,
    pub layout: crate::layout::transition::LayoutValues,
    /// The displayed font size this node hands to its children.
    pub font: f32,
    /// The target font size this node hands to its children.
    pub target_font: f32,
    /// The displayed root font size in force at this node.
    pub root_font: f32,
    /// The target root font size in force at this node.
    pub root_target_font: f32,
}

impl DisplayStyle {
    pub fn of(
        state: &crate::tree::state::ComputedState,
        root_font: f32,
        root_target_font: f32,
    ) -> Self {
        let mut paint = state.paint.current.clone();
        paint.shadows = state.paint.displayed_shadow().clone();
        Self {
            decorations: state.decorations.bindings.clone(),
            paint,
            text: state.text.current,
            layout: state.layout_anim.current.clone(),
            font: state
                .text
                .current
                .size
                .unwrap_or(crate::text::TextStyle::default().size),
            target_font: state
                .text
                .target
                .size
                .unwrap_or(crate::text::TextStyle::default().size),
            root_font,
            root_target_font,
        }
    }

    pub fn freeze_origins(&mut self) {
        if self.decorations.is_empty() {
            return;
        }
        self.decorations = self
            .decorations
            .iter()
            .map(|binding| super::DecorationBinding {
                origin: super::DecorationOrigin::Frozen,
                value: binding.value.clone(),
            })
            .collect();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleProperty {
    Paint(PaintProperty),
    Text(TextProperty),
    Layout(LayoutProperty),
}

impl From<PaintProperty> for StyleProperty {
    fn from(property: PaintProperty) -> Self {
        Self::Paint(property)
    }
}

impl From<TextProperty> for StyleProperty {
    fn from(property: TextProperty) -> Self {
        Self::Text(property)
    }
}

impl From<LayoutProperty> for StyleProperty {
    fn from(property: LayoutProperty) -> Self {
        Self::Layout(property)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StyleDependencies {
    parent_paint: u16,
    parent_text: u8,
    parent_layout: u32,
    current_color: u16,
}

impl StyleDependencies {
    pub const NONE: Self = Self {
        parent_paint: 0,
        parent_text: 0,
        parent_layout: 0,
        current_color: 0,
    };

    pub fn inherits(self, property: impl Into<StyleProperty>) -> bool {
        match property.into() {
            StyleProperty::Paint(property) => self.parent_paint & (1 << property.index()) != 0,
            StyleProperty::Text(property) => self.parent_text & (1 << property.index()) != 0,
            StyleProperty::Layout(property) => self.parent_layout & (1 << property.index()) != 0,
        }
    }

    pub fn set_parent(&mut self, property: impl Into<StyleProperty>, inherited: bool) {
        match property.into() {
            StyleProperty::Paint(property) => {
                let bit = 1 << property.index();
                self.parent_paint = (self.parent_paint & !bit) | if inherited { bit } else { 0 };
            }
            StyleProperty::Text(property) => {
                let bit = 1 << property.index();
                self.parent_text = (self.parent_text & !bit) | if inherited { bit } else { 0 };
            }
            StyleProperty::Layout(property) => {
                let bit = 1 << property.index();
                self.parent_layout = (self.parent_layout & !bit) | if inherited { bit } else { 0 };
            }
        }
    }

    pub fn uses_current_color(self, property: PaintProperty) -> bool {
        self.current_color & (1 << property.index()) != 0
    }

    pub fn set_current_color(&mut self, property: PaintProperty, dependent: bool) {
        let bit = 1 << property.index();
        self.current_color = (self.current_color & !bit) | if dependent { bit } else { 0 };
    }
}
