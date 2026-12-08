//! The picker's `View` tree.
//!
//! The model, the services and the change table stay in `PickerState`; this module owns
//! only presentation and the translation from node events back into that table.

pub(super) use std::cell::{Cell, RefCell};
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::rc::Rc;

pub(super) use ui_core::foundation::geom::{Color, Insets, Point};
pub(super) use ui_core::input::change::Change;
pub(super) use ui_core::input::dnd::{DragData, DropEffect};
pub(super) use ui_core::input::handlers::{DropPhase, EventCtx, EventKind};
pub(super) use ui_core::input::sense::Sense;
pub(super) use ui_core::layout::{
    AxisSize, Clip, Grow, JustifyContent, Overflow, OverlayAlign, Presentation, SizeClass,
};
pub(super) use ui_core::menu::MenuItem;
pub(super) use ui_core::render::draw::ImageEntry;
pub(super) use ui_core::tree::ImageFit;
pub(super) use ui_core::view::Role;
pub(super) use ui_core::{
    Cx, ElementRef, Focusability, Id, Interactive, Key, KeyChord, Keyed, Modifiers, NodeElement,
    ParentElement, ShortcutId, Signal, Slotted, Styled, TextAlign, TextBlock, TextStyle,
    TranslationArg, View,
};
pub(super) use ui_i18n::Msg;
pub(super) use ui_platform::FileKind;
pub(super) use ui_platform::chooser::ChoiceKind;
pub(super) use ui_platform::file_icons::{FileIconRequest, FileIconState};
pub(super) use ui_platform::listing::Entry;
pub(super) use ui_platform::thumbnails::ThumbnailState;
pub(super) use ui_platform::uri_list;
pub(super) use ui_platform::volumes::VolumesState;
pub(super) use ui_style::MotionName;
pub(super) use ui_widgets::IconSource;
pub(super) use ui_widgets::control::{
    Button, CheckState, Checkbox, Dialog, EmptyState, Field, Icon, IconButton, IconSet, Link, Menu,
    MenuButton, NavRailEntry, Pressable, ProgressBar, Scroll, Scrollbar, ScrollbarConf, TextField,
    ToggleButton, Tooltip, ValueRequest,
};

pub(super) use crate::icons;
pub(super) use crate::ids;
pub(super) use crate::model::{Load, Mode, Subfolders};
pub(super) use crate::{Layout, PickerOutcome, PickerState, RenameError, RowGesture, RowTrigger};

/// Translate a generated message through the view context.
pub(super) trait MessageText {
    fn msg(&self, message: Msg) -> String;
    fn msg_args(&self, message: Msg, args: &[(&str, TranslationArg<'_>)]) -> String;
}

impl MessageText for Cx<'_> {
    fn msg(&self, message: Msg) -> String {
        self.tr(message.spec().id)
    }

    fn msg_args(&self, message: Msg, args: &[(&str, TranslationArg<'_>)]) -> String {
        self.tr_with(message.spec().id, args)
    }
}
