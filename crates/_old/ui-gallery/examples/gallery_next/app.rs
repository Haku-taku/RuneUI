//! The retained gallery's state and root composition.

use ui_core::view::{Component, View};
use ui_core::{Cx, Signal};
use ui_design::Appearance;
use ui_widgets_md3::pack_of;

use crate::pages::{self, Page};
use crate::shell;

#[derive(Clone, PartialEq, ui_host::Component)]
pub(crate) struct GalleryApp {
    pub(crate) page: Signal<Page>,
    pub(crate) dark: Signal<bool>,
    pub(crate) clicks: Signal<u32>,
}

impl Component for GalleryApp {
    fn view(&self, _context: &mut Cx<'_>) -> impl Into<View> {
        let page = self.page.get();
        let dark = self.dark.get();
        let pack = pack_of(if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        });
        let provider = ui_widgets_md3::css::provider(&pack);
        let frame = shell::frame(page, dark, pack, &self.page, &self.dark, &self.clicks);
        View::provide(provider, frame)
    }
}

#[derive(Clone, PartialEq, ui_host::Component)]
pub(crate) struct GalleryPage {
    pub(crate) page: Page,
    pub(crate) dark: bool,
    pub(crate) pack: ui_style::Style,
    pub(crate) clicks: Signal<u32>,
}

impl Component for GalleryPage {
    fn view(&self, context: &mut Cx<'_>) -> impl Into<View> {
        page_body(self.page, self.dark, &self.pack, &self.clicks, context)
    }
}

pub(crate) fn page_body(
    page: Page,
    dark: bool,
    pack: &ui_style::Style,
    clicks: &Signal<u32>,
    cx: &mut Cx<'_>,
) -> View {
    match page {
        Page::Buttons => pages::buttons::view(dark, pack, clicks, cx),
        Page::IconButton => pages::buttons::icon_buttons(dark, pack, cx),
        Page::Switch => pages::inputs::switches(dark, pack, cx),
        Page::Checkbox => pages::inputs::checkboxes(dark, pack, cx),
        Page::Radio => pages::inputs::radios(dark, pack, cx),
        Page::Slider => pages::inputs::sliders(dark, pack, cx),
        Page::Progress => pages::inputs::progress(dark, pack, cx),
        Page::TextField => pages::text::text_fields(dark, pack, cx),
        Page::Cards => pages::surfaces::cards(dark, pack, cx),
        Page::Chips => pages::surfaces::chips(dark, pack, cx),
        Page::Lists => pages::surfaces::lists(dark, pack, cx),
        Page::Tabs => pages::actions::tabs(dark, pack, cx),
        Page::Segmented => pages::actions::segmented(dark, pack, cx),
        Page::Fab => pages::actions::fabs(dark, pack, cx),
        Page::AppBar => pages::navigation::app_bar(dark, pack, cx),
        Page::NavBar => pages::navigation::nav_bar(dark, pack, cx),
        Page::NavRail => pages::navigation::nav_rail(dark, pack, cx),
        Page::NavDrawer => pages::navigation::nav_drawer(dark, pack, cx),
        Page::Toolbar => pages::navigation::toolbar(dark, pack, cx),
        Page::Carousel => pages::navigation::carousel(dark, pack, cx),
        Page::Dialogs => pages::overlays::dialogs(dark, pack, cx),
        Page::Menu => pages::overlays::menus(dark, pack, cx),
        Page::Snackbar => pages::overlays::snackbar(dark, pack, cx),
        Page::Sheets => pages::overlays::sheets(dark, pack, cx),
        Page::Tooltip => pages::overlays::tooltips(dark, pack, cx),
        Page::Combo => pages::misc::combo(dark, pack, cx),
        Page::InfoBar => pages::misc::info_bar(dark, pack, cx),
        Page::Stepper => pages::misc::stepper(dark, pack, cx),
        Page::Toast => pages::misc::toast(dark, pack, cx),
        Page::DatePicker => pages::pickers::date_picker(dark, pack, cx),
        Page::TimePicker => pages::pickers::time_picker(dark, pack, cx),
    }
}
