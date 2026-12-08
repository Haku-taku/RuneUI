//! The picker's own sheet and the class vocabulary its views draw with.
//!
//! The dialog is deliberately pack-free: its colours, radii, cursors and state
//! transitions come from `styles/picker.css`, so a host can restyle it with a
//! stylesheet or a `--picker-*` variable instead of shipping a design kit.

use ui_core::view::Provider;

/// The picker's compact text size, in logical pixels.
pub(crate) const CAPTION_SIZE: f32 = 12.0;
/// The size a row's own name carries.
pub(crate) const BODY_SIZE: f32 = 14.0;

/// Keep the immutable sheets shared for the lifetime of a picker dialog.
pub(crate) fn provider() -> Provider {
    let env = ui_css::sheet_layer(
        None,
        ui_css::StyleEnv::new()
            .sheet(ui_widgets::control::style::sheet())
            .sheet(ui_css_macro::css_file!("styles/picker.css")),
    );
    Provider::new(env)
}

/// The class every other picker rule is scoped under.
pub(crate) const ROOT: &str = "picker";
pub(crate) const TOOLBAR: &str = "picker-toolbar";
pub(crate) const FOOTER: &str = "picker-footer";
pub(crate) const RULE: &str = "picker-rule";
pub(crate) const SIDEBAR: &str = "picker-sidebar";
pub(crate) const GRID: &str = "picker-grid";
pub(crate) const HEADING: &str = "picker-heading";
pub(crate) const NAME: &str = "picker-name";
pub(crate) const META: &str = "picker-meta";
pub(crate) const CAPTION: &str = "picker-caption";
pub(crate) const LABEL: &str = "picker-label";
pub(crate) const ICON_BUTTON: &str = "picker-icon-button";
pub(crate) const FIELD: &str = "picker-field";
pub(crate) const RENAME_FIELD: &str = "picker-rename";
pub(crate) const CRUMB_FIELD: &str = "picker-crumb-field";
pub(crate) const CRUMB: &str = "picker-crumb";
pub(crate) const CRUMB_ARROW: &str = "picker-crumb-arrow";
pub(crate) const CRUMB_CAPSULE: &str = "picker-crumb-capsule";
pub(crate) const CRUMB_SPACE: &str = "picker-crumb-space";
pub(crate) const SIDE_ROW: &str = "picker-side-row";
pub(crate) const ROW: &str = "picker-row";
pub(crate) const CELL: &str = "picker-cell";
pub(crate) const PANEL: &str = "picker-panel";
pub(crate) const STATE_MESSAGE: &str = "picker-state-message";
pub(crate) const BUTTON: &str = "picker-button";
pub(crate) const CHIP: &str = "picker-chip";
pub(crate) const CHOICE: &str = "picker-choice";
pub(crate) const CHOICE_BAND: &str = "picker-choice-band";
pub(crate) const MENU: &str = "picker-menu";
pub(crate) const MENU_ROW: &str = "picker-menu-row";
pub(crate) const MENU_STRIP: &str = "picker-menu-strip";
pub(crate) const MENU_CELL: &str = "picker-menu-cell";
pub(crate) const MODAL: &str = "picker-modal";
pub(crate) const MODAL_BODY: &str = "picker-modal-body";
pub(crate) const JOB_CARD: &str = "picker-job-card";
pub(crate) const JOB_PATH: &str = "picker-job-path";
pub(crate) const TRANSFER_ROW: &str = "picker-transfer-row";
pub(crate) const TOOLTIP: &str = "picker-tooltip";

/// The class a state change adds, kept in one place so CSS and the view agree.
pub(crate) const ACTIVE: &str = "active";
pub(crate) const CURSOR: &str = "cursor";
pub(crate) const CUT: &str = "cut";
pub(crate) const HIDDEN: &str = "hidden";
pub(crate) const HAS_ARROW: &str = "has-arrow";
pub(crate) const PRIMARY: &str = "primary";
pub(crate) const CURRENT: &str = "current";
pub(crate) const DROP_TARGET: &str = "drop-target";
pub(crate) const RENAMING: &str = "renaming";
pub(crate) const INK: &str = "ink";
pub(crate) const CHECK_ROW: &str = "picker-check-row";
