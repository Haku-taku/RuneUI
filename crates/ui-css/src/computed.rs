//! The resolved values a declaration list hands to a `Decl` or a style sink.

use ui_core::{Color, Corners, CursorShape, Decl, Insets, Sense};

use crate::property::{Declaration, PointerEvents};
use crate::transition::TransitionList;
use crate::variable::VariableSet;

/// The properties one style source declares, already resolved.
///
/// A field is `None` when no declaration set it, and lowering leaves whatever the
/// control's own `Decl` says. A total computed style needs the engine's defaults as
/// the lowest cascade origin; that origin is not part of this milestone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputedStyle {
    pub background_color: Option<Color>,
    /// The ink text is drawn in; it inherits, so a body colour reaches descendant text.
    pub color: Option<Color>,
    pub border_radius: Option<Corners>,
    pub opacity: Option<f32>,
    pub padding: Option<Insets>,
    pub cursor: Option<CursorShape>,
    pub pointer_events: Option<PointerEvents>,
    pub transitions: Option<TransitionList>,
}

impl ComputedStyle {
    /// Resolve declarations in source order, later ones winning.
    ///
    /// `parent` supplies the value for `inherit` and, on an inherited property, for
    /// `unset`; an inherited property with no declaration at all also takes the
    /// parent's value. Without a parent those resolve to the initial value.
    pub fn resolve(
        declarations: &[Declaration],
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> Self {
        let mut style = Self::default();
        for declaration in declarations {
            declaration.resolve_into(&mut style, variables, parent);
        }
        style.inherit_missing_from(parent);
        style
    }

    /// Write the properties this style declares into a template style sink.
    ///
    /// Values the style does not declare stay unsettled, so a sheet that only sets a
    /// fill leaves the builder's padding and curve alone.
    pub fn lower_into_sink(&self, sink: &mut ui_core::style::StyleSink) {
        if let Some(color) = self.color {
            sink.ink(color);
        }
        if let Some(fill) = self.background_color {
            sink.fill(fill);
        }
        if let Some(radius) = self.border_radius {
            sink.radius(radius);
        }
        if let Some(opacity) = self.opacity {
            sink.opacity(opacity);
        }
        if let Some(padding) = self.padding {
            sink.padding(padding);
        }
        if let Some(cursor) = self.cursor {
            sink.cursor(cursor);
        }
        if let Some(events) = self.pointer_events {
            sink.pointer_events(events == PointerEvents::None);
        }
        if let Some(transitions) = &self.transitions {
            sink.transitions(transitions.lower());
        }
    }

    /// Write the properties this style declares into `decl`.
    ///
    /// Values the style does not declare stay as the caller built them, so a sheet
    /// that only sets a fill leaves a control's padding and curve alone.
    pub fn lower_into(&self, decl: &mut Decl) {
        if let Some(fill) = self.background_color {
            decl.set_fill(fill);
        }
        if let Some(radius) = self.border_radius {
            decl.set_corners(radius);
        }
        if let Some(opacity) = self.opacity {
            // CSS clamps opacity; the engine composites a 0..=1 factor.
            decl.paint.opacity = Some(opacity.clamp(0.0, 1.0));
        }
        if let Some(padding) = self.padding {
            decl.box_model.padding = padding;
        }
        if let Some(cursor) = self.cursor {
            decl.cursor = Some(cursor);
        }
        if let Some(events) = self.pointer_events {
            let pass_through = Sense::PASS_THROUGH.bits();
            decl.sense = match events {
                PointerEvents::Auto => Sense::from_bits(decl.sense.bits() & !pass_through),
                PointerEvents::None => Sense::from_bits(decl.sense.bits() | pass_through),
            };
        }
        if let Some(transitions) = &self.transitions {
            decl.transitions = transitions.lower();
        }
    }
}

#[cfg(test)]
mod tests {
    use ui_core::{
        Color, Corners, CursorShape, Decl, Easing, Id, Insets, NodeKind, PaintProperty, Sense,
    };

    use super::ComputedStyle;
    use crate::property::{Declaration, PointerEvents, PropertyId};
    use crate::sheet::{DeclarationBuilder, Origin, Selector, StyleSheet};
    use crate::transition::{Transition, TransitionList, TransitionTarget};
    use crate::value::{Value, var, var_or};
    use crate::variable::{Token, VariableSet};

    const ACCENT: Color = Color::rgb(0.2, 0.4, 0.9);

    #[test]
    fn a_style_lowers_the_declared_properties_into_a_sink() {
        let computed = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(ACCENT.into()),
                Declaration::BorderRadius(Corners::all(6.0).into()),
                Declaration::Padding(Insets::all(8.0).into()),
                Declaration::Opacity(0.5.into()),
                Declaration::PointerEvents(PointerEvents::None.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);

        let mut expected = ui_core::style::StyleSink::default();
        expected.fill(ACCENT);
        expected.radius(Corners::all(6.0));
        expected.padding(Insets::all(8.0));
        expected.opacity(0.5);
        expected.pointer_events(true);
        assert_eq!(sink, expected, "undeclared properties stay unsettled");
    }

    #[test]
    fn a_static_style_lowers_to_the_expected_decl() {
        let sheet = StyleSheet::builder(Origin::App)
            .rule(
                Selector::class("card"),
                |declarations: DeclarationBuilder| {
                    declarations
                        .background_color(ACCENT)
                        .border_radius(Corners::all(6.0))
                        .opacity(0.5)
                        .padding(Insets::all(8.0))
                        .cursor(CursorShape::PointingHand)
                        .pointer_events(PointerEvents::None)
                },
            )
            .build();
        let computed =
            ComputedStyle::resolve(&sheet.rules[0].declarations, &VariableSet::new(), None);
        let mut decl = Decl::container(Id::str("card"), NodeKind::Row);
        computed.lower_into(&mut decl);

        let paint = decl.declared_paint();
        assert_eq!(paint.fill, ACCENT);
        assert_eq!(paint.radius, Corners::all(6.0));
        assert_eq!(paint.opacity, 0.5);
        assert_eq!(decl.box_model.padding, Insets::all(8.0));
        assert_eq!(decl.cursor, Some(CursorShape::PointingHand));
        assert!(decl.sense.contains(Sense::PASS_THROUGH));
    }

    #[test]
    fn two_properties_transition_independently() {
        let mut transitions = TransitionList::new();
        transitions.push(TransitionTarget::All, Transition::new(1.0, Easing::Linear));
        transitions.push(
            PropertyId::BackgroundColor,
            Transition::new(0.1, Easing::Linear),
        );
        transitions.push(
            PropertyId::BorderRadius,
            Transition::new(0.3, Easing::EaseIn).delayed(0.05),
        );
        let computed = ComputedStyle::resolve(
            &[Declaration::Transition(transitions)],
            &VariableSet::new(),
            None,
        );
        let mut decl = Decl::container(Id::str("card"), NodeKind::Row);
        computed.lower_into(&mut decl);

        let fill = decl
            .transitions
            .get(PaintProperty::Fill)
            .expect("background-color entry");
        assert_eq!(
            (fill.duration, fill.easing, fill.delay),
            (0.1, Easing::Linear, 0.0)
        );
        let radius = decl
            .transitions
            .get(PaintProperty::Radius)
            .expect("border-radius entry");
        assert_eq!(
            (radius.duration, radius.easing, radius.delay),
            (0.3, Easing::EaseIn, 0.05)
        );
        let opacity = decl
            .transitions
            .get(PaintProperty::Opacity)
            .expect("all entry");
        assert_eq!((opacity.duration, opacity.easing), (1.0, Easing::Linear));
        assert!(decl.transitions.get(PaintProperty::Scale).is_none());
    }

    #[test]
    fn a_variable_resolves_by_its_typed_kind() {
        let variables = VariableSet::new()
            .with("--accent", Token::Colour(ACCENT))
            .with("--fast", Token::Number(0.25))
            .with("--corner", Token::Length(4.0));
        let declarations = [
            Declaration::BackgroundColor(var("--accent")),
            Declaration::Opacity(var("--fast")),
            Declaration::BorderRadius(var("--corner")),
            // A colour cannot feed padding; it falls to the initial value.
            Declaration::Padding(var("--accent")),
            Declaration::Cursor(var_or("--missing", CursorShape::PointingHand)),
        ];
        let computed = ComputedStyle::resolve(&declarations, &variables, None);

        assert_eq!(computed.background_color, Some(ACCENT));
        assert_eq!(computed.opacity, Some(0.25));
        assert_eq!(computed.border_radius, Some(Corners::all(4.0)));
        assert_eq!(computed.padding, Some(Insets::ZERO));
        assert_eq!(computed.cursor, Some(CursorShape::PointingHand));
    }

    #[test]
    fn an_inherited_property_reaches_a_child_and_a_box_property_does_not() {
        let parent = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(ACCENT.into()),
                Declaration::Cursor(CursorShape::PointingHand.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let child = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(Value::Unset),
                Declaration::Cursor(Value::Unset),
            ],
            &VariableSet::new(),
            Some(&parent),
        );

        assert_eq!(child.cursor, Some(CursorShape::PointingHand));
        assert_eq!(child.background_color, Some(Color::TRANSPARENT));

        // An inherited property with no declaration also takes the parent's value,
        // while a box property stays undeclared for the control to own.
        let bare = ComputedStyle::resolve(&[], &VariableSet::new(), Some(&parent));
        assert_eq!(bare.cursor, Some(CursorShape::PointingHand));
        assert_eq!(bare.background_color, None);
    }
}
