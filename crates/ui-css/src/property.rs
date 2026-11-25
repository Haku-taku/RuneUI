//! The property table: one row per authored property.
//!
//! Every row generates the `Declaration` variant, its `PropertySpec` constant, the
//! `PropertyId` discriminant, and the arm that resolves it into a `ComputedStyle`.
//! Adding a property is one row.

use ui_core::{Color, Corners, CursorShape, Insets, PaintProperty};

use crate::computed::ComputedStyle;
use crate::transition::TransitionList;
use crate::value::Value;
use crate::variable::{VariableSet, resolve};

/// Which engine work a changed value schedules.
///
/// Metadata, never an authoring surface: an author writes `background-color`, not
/// "paint". A property that cannot name its invalidation class is not in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Invalidates {
    Paint,
    Layout,
    Hit,
    Text,
}

/// One property's metadata and the value it takes when nothing declares it.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertySpec<T> {
    pub name: &'static str,
    pub inherited: bool,
    pub animatable: bool,
    pub invalidates: Invalidates,
    pub initial: T,
}

/// `pointer-events`: only whether the node is a hit target, never what it can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerEvents {
    #[default]
    Auto,
    None,
}

macro_rules! properties {
    ($(
        $variant:ident {
            field: $field:ident,
            spec: $spec:ident,
            name: $name:literal,
            ty: $ty:ty,
            initial: $initial:expr,
            inherited: $inherited:literal,
            animatable: $animatable:literal,
            paint: $paint:expr,
            invalidates: $invalidates:ident,
        }
    )*) => {
        /// One authored property value.
        #[derive(Clone, Debug, PartialEq)]
        pub enum Declaration {
            $( $variant(Value<$ty>), )*
            /// The transition shorthand: a list, so it is not a scalar table row.
            Transition(TransitionList),
        }

        impl Declaration {
            /// The scalar property this declaration sets; `None` for `transition`.
            pub fn property_id(&self) -> Option<PropertyId> {
                match self {
                    $( Self::$variant(_) => Some(PropertyId::$variant), )*
                    Self::Transition(_) => None,
                }
            }

            pub(crate) fn resolve_into(
                &self,
                style: &mut ComputedStyle,
                variables: &VariableSet,
                parent: Option<&ComputedStyle>,
            ) {
                match self {
                    $(
                        Self::$variant(value) => {
                            style.$field = Some(resolve(
                                value,
                                $spec.initial,
                                $spec.inherited,
                                parent.and_then(|parent| parent.$field.as_ref()),
                                variables,
                            ));
                        }
                    )*
                    Self::Transition(list) => style.transitions = Some(list.clone()),
                }
            }
        }

        $(
            /// One property's metadata and initial value.
            pub const $spec: PropertySpec<$ty> = PropertySpec {
                name: $name,
                inherited: $inherited,
                animatable: $animatable,
                invalidates: Invalidates::$invalidates,
                initial: $initial,
            };
        )*

        /// The identity of one authored property, stable across runs.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum PropertyId {
            $( $variant, )*
        }

        impl PropertyId {
            /// Every property in table order.
            pub const ALL: &'static [PropertyId] = &[ $( PropertyId::$variant, )* ];

            pub const fn name(self) -> &'static str {
                match self { $( Self::$variant => $name, )* }
            }

            pub const fn inherited(self) -> bool {
                match self { $( Self::$variant => $inherited, )* }
            }

            /// The engine paint property this one travels on, when it can travel.
            pub const fn paint(self) -> Option<PaintProperty> {
                match self { $( Self::$variant => $paint, )* }
            }

            pub const fn animatable(self) -> bool {
                self.paint().is_some()
            }

            pub const fn invalidates(self) -> Invalidates {
                match self { $( Self::$variant => Invalidates::$invalidates, )* }
            }
        }

        impl ComputedStyle {
            /// An inherited property with no declaration takes the parent's value.
            pub(crate) fn inherit_missing_from(&mut self, parent: Option<&ComputedStyle>) {
                let Some(parent) = parent else {
                    return;
                };
                $(
                    if $inherited && self.$field.is_none() {
                        self.$field = parent.$field.clone();
                    }
                )*
            }
        }
    };
}

properties! {
    BackgroundColor {
        field: background_color,
        spec: BACKGROUND_COLOR,
        name: "background-color",
        ty: Color,
        initial: Color::TRANSPARENT,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Fill),
        invalidates: Paint,
    }
    Color {
        field: color,
        spec: COLOR,
        name: "color",
        ty: Color,
        initial: Color::TRANSPARENT,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    BorderRadius {
        field: border_radius,
        spec: BORDER_RADIUS,
        name: "border-radius",
        ty: Corners,
        initial: Corners::ZERO,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Radius),
        invalidates: Paint,
    }
    Opacity {
        field: opacity,
        spec: OPACITY,
        name: "opacity",
        ty: f32,
        initial: 1.0,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Opacity),
        invalidates: Paint,
    }
    Padding {
        field: padding,
        spec: PADDING,
        name: "padding",
        ty: Insets,
        initial: Insets::ZERO,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    Cursor {
        field: cursor,
        spec: CURSOR,
        name: "cursor",
        ty: CursorShape,
        initial: CursorShape::Arrow,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    PointerEvents {
        field: pointer_events,
        spec: POINTER_EVENTS,
        name: "pointer-events",
        ty: PointerEvents,
        initial: PointerEvents::Auto,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
}
