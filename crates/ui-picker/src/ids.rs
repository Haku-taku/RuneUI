//! Stable node identities for the picker.
//!
//! Ids are the contract between the model's change table and the tree that reports
//! events, so they live apart from any one drawing lane.

use std::path::{Component, Path};

use ui_core::Id;
use ui_core::input::dnd::DropEffect;
use ui_platform::chooser::ChooserPlace;
use ui_platform::listing::Entry;
use ui_platform::places::{Device, Place};

pub(crate) fn up_id() -> Id {
    Id::str("picker/up")
}

pub(crate) fn hidden_id() -> Id {
    Id::str("picker/hidden")
}

/// The search field, and the toolbar button that opens or closes it.
pub(crate) fn search_id() -> Id {
    Id::str("picker/search")
}

pub(crate) fn search_button_id() -> Id {
    Id::str("picker/search/button")
}

/// The address field a typed path goes into.
pub(crate) fn path_entry_id() -> Id {
    Id::str("picker/path")
}

pub(crate) fn open_id() -> Id {
    Id::str("picker/open")
}

pub(crate) fn cancel_id() -> Id {
    Id::str("picker/cancel")
}

pub(crate) fn retry_id() -> Id {
    Id::str("picker/retry")
}

/// The field a single mode's answer is typed into: a save's name, or a path.
pub(crate) fn answer_id() -> Id {
    Id::str("picker/answer")
}

/// The sidebar's own scroller, which a drag near its edge moves.
pub(crate) fn sidebar_scroll_id() -> Id {
    Id::str("picker/sidebar/scroll")
}

/// The footer toggle that unfolds the caller's extra controls.
pub(crate) fn options_id() -> Id {
    Id::str("picker/options")
}

/// The toolbar toggle that switches between the list and the grid.
pub(crate) fn view_id() -> Id {
    Id::str("picker/view")
}

/// The column header's horizontal scroller; the list below follows its offset.
pub(crate) fn header_scroll_id() -> Id {
    Id::str("picker/header/scroll")
}

/// The grid's scroller, which is per directory so each folder keeps its own offset.
pub(crate) fn grid_id(path: &Path) -> Id {
    Id::of(("picker/grid", path))
}

/// One row of cells in the grid; the scroll window measures its height by this id.
pub(crate) fn grid_row_id(row: usize) -> Id {
    Id::of(("picker/grid/row", row))
}

/// One cell in the grid.
///
/// A cell never reuses the list's [`row_id`]: the list measures each row by reading the rect
/// its node had last frame, and the rect a cell left behind is a cell, not a row.
pub(crate) fn grid_cell_id(entry: &Entry) -> Id {
    Id::of(("picker/grid/cell", &entry.path))
}

/// The type menu's button, its panel, and one filter in it.
pub(crate) fn filter_id() -> Id {
    Id::str("picker/filter")
}

pub(crate) fn filter_menu_id() -> Id {
    Id::str("picker/filter/menu")
}

pub(crate) fn filter_item_id(index: usize) -> Id {
    Id::of(("picker/filter/item", index))
}

/// One of the caller's extra places in the sidebar.
pub(crate) fn extra_place_id(place: &ChooserPlace) -> Id {
    Id::of(("picker/place/extra", &place.path))
}

/// A choice's button, its menu, and one option in it.
pub(crate) fn choice_button_id(index: usize) -> Id {
    Id::of(("picker/choice", index))
}

pub(crate) fn choice_menu_id(index: usize) -> Id {
    Id::of(("picker/choice/menu", index))
}

pub(crate) fn choice_item_id(index: usize, value: &str) -> Id {
    Id::of(("picker/choice/item", index, value))
}

/// The Replace question: its panel and its two answers.
pub(crate) fn overwrite_id() -> Id {
    Id::str("picker/overwrite")
}

pub(crate) fn overwrite_replace_id() -> Id {
    Id::str("picker/overwrite/replace")
}

pub(crate) fn overwrite_cancel_id() -> Id {
    Id::str("picker/overwrite/cancel")
}

/// The in-place rename field, wherever the selected row's name is drawn.
pub(crate) fn rename_id() -> Id {
    Id::str("picker/rename")
}

/// The footer's progress: its cancel button and the failure notice beside it.
pub(crate) fn operation_cancel_id() -> Id {
    Id::str("picker/operation/cancel")
}

pub(crate) fn failures_id() -> Id {
    Id::str("picker/failures")
}

pub(crate) fn failures_close_id() -> Id {
    Id::str("picker/failures/close")
}

/// The conflict panel: its answers, their Apply-to-all toggle, and its Rename field.
pub(crate) fn conflict_id() -> Id {
    Id::str("picker/conflict")
}

pub(crate) fn conflict_replace_id() -> Id {
    Id::str("picker/conflict/replace")
}

pub(crate) fn conflict_skip_id() -> Id {
    Id::str("picker/conflict/skip")
}

pub(crate) fn conflict_keep_both_id() -> Id {
    Id::str("picker/conflict/keep-both")
}

pub(crate) fn conflict_rename_id() -> Id {
    Id::str("picker/conflict/rename")
}

pub(crate) fn conflict_rename_ok_id() -> Id {
    Id::str("picker/conflict/rename-ok")
}

pub(crate) fn conflict_name_id() -> Id {
    Id::str("picker/conflict/name")
}

pub(crate) fn conflict_apply_all_id() -> Id {
    Id::str("picker/conflict/apply-all")
}

pub(crate) fn conflict_cancel_id() -> Id {
    Id::str("picker/conflict/cancel")
}

/// The permanent delete's confirmation.
pub(crate) fn delete_ask_id() -> Id {
    Id::str("picker/delete")
}

pub(crate) fn delete_confirm_id() -> Id {
    Id::str("picker/delete/confirm")
}

pub(crate) fn delete_cancel_id() -> Id {
    Id::str("picker/delete/cancel")
}

/// The question an Undo asks before it removes what a copy made.
pub(crate) fn undo_ask_id() -> Id {
    Id::str("picker/undo")
}

pub(crate) fn undo_confirm_id() -> Id {
    Id::str("picker/undo/confirm")
}

pub(crate) fn undo_cancel_id() -> Id {
    Id::str("picker/undo/cancel")
}

/// The panel that reports the selection's facts.
pub(crate) fn properties_id() -> Id {
    Id::str("picker/properties")
}

pub(crate) fn properties_close_id() -> Id {
    Id::str("picker/properties/close")
}

/// The folder chooser a Move to / Copy to command opens.
pub(crate) fn transfer_id() -> Id {
    Id::str("picker/transfer")
}

pub(crate) fn transfer_accept_id() -> Id {
    Id::str("picker/transfer/accept")
}

pub(crate) fn transfer_cancel_id() -> Id {
    Id::str("picker/transfer/cancel")
}

pub(crate) fn transfer_up_id() -> Id {
    Id::str("picker/transfer/up")
}

/// A shortcut row, a volume row and a subfolder row each carry their own namespace, because
/// a path may be both a place and a folder of the one being browsed.
pub(crate) fn transfer_place_id(path: &Path) -> Id {
    Id::of(("picker/transfer/place", path))
}

/// The caller's own shortcuts keep their own namespace, as the sidebar's do: a caller may
/// name a folder the platform already offers as a place.
pub(crate) fn transfer_extra_place_id(path: &Path) -> Id {
    Id::of(("picker/transfer/extra-place", path))
}

pub(crate) fn transfer_device_id(path: &Path) -> Id {
    Id::of(("picker/transfer/device", path))
}

pub(crate) fn transfer_folder_id(path: &Path) -> Id {
    Id::of(("picker/transfer/folder", path))
}

/// The right-drag decision menu: its panel, one row per effect, and its cancel row.
pub(crate) fn drop_menu_id() -> Id {
    Id::str("picker/drop/menu")
}

pub(crate) fn drop_menu_item_id(effect: DropEffect) -> Id {
    Id::of(("picker/drop/item", effect.bit()))
}

pub(crate) fn drop_menu_cancel_id() -> Id {
    Id::str("picker/drop/cancel")
}

/// The effect a decision-menu row stands for, if `id` is one of its rows.
pub(crate) fn drop_menu_effect(id: Id) -> Option<DropEffect> {
    [DropEffect::Move, DropEffect::Copy, DropEffect::Link]
        .into_iter()
        .find(|effect| drop_menu_item_id(*effect) == id)
}

pub(crate) fn place_id(place: &Place) -> Id {
    Id::of(("picker/place", &place.path))
}

pub(crate) fn device_id(device: &Device) -> Id {
    Id::of(("picker/device", &device.path))
}

/// One removable volume's row, keyed by the platform's volume name.
pub(crate) fn mountable_id(id: &str) -> Id {
    Id::of(("picker/mountable", id))
}

pub(crate) fn row_id(entry: &Entry) -> Id {
    Id::of(("picker/row", &entry.path))
}

pub(crate) fn list_id(path: &Path) -> Id {
    Id::of(("picker/list", path))
}

pub(crate) fn crumb_id(path: &Path) -> Id {
    Id::of(("picker/crumb", path))
}

/// The arrow half of a crumb's capsule, which opens the folder's subfolders.
pub(crate) fn crumb_arrow_id(path: &Path) -> Id {
    Id::of(("picker/crumb/arrow", path))
}

/// One subfolder of the open menu.
pub(crate) fn crumb_item_id(path: &Path) -> Id {
    Id::of(("picker/crumb/item", path))
}

/// The address field's empty space after the last crumb; a click there starts typing.
pub(crate) fn crumb_space_id() -> Id {
    Id::str("picker/crumbs/space")
}

/// The menu's window: the id the engine attributes a press outside it to.
pub(crate) fn crumb_menu_id() -> Id {
    Id::str("picker/crumb/menu")
}

/// The band above the footer that lists the files a job or a save names, and one card in it.
pub(crate) fn job_band_id() -> Id {
    Id::str("picker/job/band")
}

pub(crate) fn job_card_id(index: usize) -> Id {
    Id::of(("picker/job/card", index))
}

/// The text one ancestor shows: its own name, or for a root the path prefix it stands for.
///
/// A root has no file name. Unix shows `/`; Windows shows the drive (`C:`) or the share, so
/// the first crumb of a `C:\...` path is the drive rather than a nameless slash.
pub(crate) fn crumb_label(segment: &Path) -> String {
    if let Some(name) = segment.file_name() {
        return name.to_string_lossy().into_owned();
    }
    match segment.components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().into_owned(),
        _ => segment.as_os_str().to_string_lossy().into_owned(),
    }
}
