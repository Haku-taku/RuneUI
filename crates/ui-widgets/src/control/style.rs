//! The generic kit's compiled default sheet.
//!
//! The sheet is part of the crate, compiled by `css_file!`, so a release build
//! starts from the same IR a runtime parse would have produced. Install it once
//! where the application owns the subtree, and give that root
//! [`ROOT_CLASS`] so the `--ui-*` token block resolves. Controls never install
//! a provider themselves.
//!
//! The sheet deliberately declares no `font-family`: the host platform's UI
//! face is the default. Applications replace appearance by composing their own
//! sheet after [`sheet`], or by overriding `--ui-*` tokens on a subtree.

use ui_core::view::Provider;
use ui_css::{Sheet, StyleEnv, sheet_layer};
use ui_css_macro::css_file;

/// The class the token block is rooted at.
pub const ROOT_CLASS: &str = "ui-root";

/// The compiled default sheet, ready to compose into an application's [`StyleEnv`].
///
/// ```ignore
/// let styles = ui_css::StyleEnv::new()
///     .sheet(ui_widgets::control::style::sheet())
///     .sheet(ui_host::css_file!("app.css"));
/// ```
///
/// The application sheet comes after the default, so an equal-specificity rule
/// in it wins by source order.
pub fn sheet() -> Sheet {
    Sheet::from(css_file!("styles/default.css"))
}

/// The default sheet as a [`StyleEnv`], for callers that install a provider.
pub fn style_env() -> StyleEnv {
    StyleEnv::new().sheet(sheet())
}

/// A provider for a subtree whose root carries [`ROOT_CLASS`].
///
/// An application that already has a `StyleEnv` should prefer [`sheet`] and
/// compose its own sheet into that environment; this helper is for a subtree
/// that wants exactly the baseline.
pub fn provider() -> Provider {
    Provider::new(sheet_layer(None, style_env()))
}

#[cfg(test)]
mod tests {
    use super::{ROOT_CLASS, sheet};
    use ui_core::CursorShape;
    use ui_css::{ElementStyle, StateSet, cascade_element, element_layer, sheet_layer};

    #[test]
    fn the_default_sheet_is_compiled_and_sets_no_font_family() {
        let source = include_str!("../../styles/default.css");
        assert!(
            !source.contains("font-family:"),
            "the kit must inherit the host's platform UI face"
        );
        assert!(source.contains(".ui-root"));
        assert_eq!(ROOT_CLASS, "ui-root");
        let _ = sheet();
    }

    #[test]
    fn the_token_root_and_button_state_rules_reach_the_cascade() {
        let sheets = sheet_layer(None, super::style_env());
        let root = element_layer(Some(sheets), ElementStyle::new().class(ROOT_CLASS));
        let button = ElementStyle::new().class("ui-button");

        let base = cascade_element(&root, &button, StateSet::NONE, None).expect("the sheet");
        assert_eq!(base.cursor, Some(CursorShape::PointingHand));
        assert!(
            base.background_color.is_some(),
            "the button resolves its surface through --ui-surface-muted"
        );
        assert!(
            base.font_family.is_none(),
            "the default sheet must not choose a UI face"
        );

        let hover = cascade_element(&root, &button, StateSet::HOVER, None).expect("the sheet");
        assert_ne!(
            base.background_color, hover.background_color,
            "the hover rule reaches the same element"
        );

        let disabled =
            cascade_element(&root, &button, StateSet::DISABLED, None).expect("the sheet");
        assert_eq!(disabled.opacity, Some(0.45));
        assert_eq!(disabled.cursor, Some(CursorShape::Arrow));
    }

    #[test]
    fn navigation_selected_and_disabled_states_reach_the_cascade() {
        let sheets = sheet_layer(None, super::style_env());
        let root = element_layer(Some(sheets), ElementStyle::new().class(ROOT_CLASS));
        let tabs = element_layer(Some(root.clone()), ElementStyle::new().class("ui-tabs"));
        let nav_rail = element_layer(Some(root.clone()), ElementStyle::new().class("ui-nav-rail"));
        let breadcrumb = element_layer(Some(root), ElementStyle::new().class("ui-breadcrumb"));

        let tab = ElementStyle::new().class("ui-tab");
        let base = cascade_element(&tabs, &tab, StateSet::NONE, None).expect("the sheet");
        let selected = cascade_element(&tabs, &tab, StateSet::SELECTED, None).expect("the sheet");
        assert_eq!(base.cursor, Some(CursorShape::PointingHand));
        assert_ne!(
            base.color, selected.color,
            ":selected reaches the same tab element"
        );
        let disabled = cascade_element(&tabs, &tab, StateSet::DISABLED, None).expect("the sheet");
        assert_eq!(disabled.opacity, Some(0.45));

        let nav = ElementStyle::new().class("ui-nav-item");
        let base = cascade_element(&nav_rail, &nav, StateSet::NONE, None).expect("the sheet");
        let selected =
            cascade_element(&nav_rail, &nav, StateSet::SELECTED, None).expect("the sheet");
        assert_ne!(
            base.background_color, selected.background_color,
            ":selected reaches the same nav row"
        );

        let crumb = ElementStyle::new()
            .class("ui-breadcrumb-item")
            .class("link");
        let base = cascade_element(&breadcrumb, &crumb, StateSet::NONE, None).expect("the sheet");
        assert_eq!(base.cursor, Some(CursorShape::PointingHand));
    }
}
