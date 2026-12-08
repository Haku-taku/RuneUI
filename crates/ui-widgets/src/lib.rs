//! Legacy `Decl` widgets and the retained generic control kit.
//!
//! The root modules are the retiring `Decl` surface. [`control`] is the
//! framework's generic kit: it owns behaviour, structure, roles and the public
//! part/class contract, while CSS owns appearance. The kit ships no default UI
//! font and sets no font stack; the host's platform UI face is the default.
//! New controls must not take a style pack or resolve colours and durations in
//! Rust. The visual baseline is documented in `docs/default-style.md`.

pub mod build;
pub mod button;
pub mod control;
pub mod cx;
pub mod file_icon;
pub mod fingerprint;
pub mod group;
pub mod icon;
mod icon_codepoints;
pub mod list;
pub mod markdown;
pub mod math;
pub mod messages;
pub mod pressable;
pub mod scaffold;
pub mod scroll;
mod sf_symbol_codepoints;
pub mod shortcut;
pub mod state;
pub mod style;
pub mod styled;
pub mod surface;
pub mod text;
pub mod widget;

pub use button::Button;
pub use cx::{Cx, NodeCx};
pub use file_icon::file_icon;
pub use group::GroupPosition;
pub use icon::{Icon, IconSet, IconSource, SF_SYMBOLS_FAMILY};
pub use list::List;
pub use markdown::{
    CodeHeight, CodeOptions, CodeStyle, ImageSource, ImageTexture, Markdown, MathEditing,
};
pub use math::{Math, MathErrorStyle};
pub use messages::Messages;
pub use pressable::Pressable;
pub use scaffold::ScaffoldSpec;
pub use scroll::{RowHeights, RowWindow, Scroll};
pub use shortcut::{modifiers_label, shortcut_label, shortcut_label_in};
pub use state::WidgetState;
pub use style::StyleKit;
pub use styled::Styled;
pub use surface::{Card, Panel};
pub use text::{LINE_HINT, Text, icon_extent, leaf};
pub use ui_core::MotionPreference;
pub use ui_core::input::change::Change;
pub use ui_platform::menu::{MenuRowText, MenuStyle, TextMenuLabels};
pub use ui_platform::{Container, Element, from_decl};
pub use widget::Widget;
