//! The retained gallery's page registry.

pub(crate) mod actions;
pub(crate) mod buttons;
pub(crate) mod common;
pub(crate) mod inputs;
pub(crate) mod misc;
pub(crate) mod navigation;
pub(crate) mod overlays;
pub(crate) mod pickers;
pub(crate) mod surfaces;
pub(crate) mod text;

use ui_core::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Buttons,
    IconButton,
    Fab,
    Segmented,
    Tabs,
    Switch,
    Checkbox,
    Radio,
    Slider,
    Progress,
    Cards,
    Chips,
    Lists,
    Dialogs,
    Menu,
    Snackbar,
    Sheets,
    Tooltip,
    DatePicker,
    TimePicker,
    TextField,
    AppBar,
    NavBar,
    NavRail,
    NavDrawer,
    Toolbar,
    Carousel,
    Combo,
    InfoBar,
    Stepper,
    Toast,
}

impl Page {
    pub(crate) const GROUPS: &'static [&'static [Page]] = &[
        &[Page::Buttons, Page::IconButton, Page::Fab, Page::Segmented],
        &[
            Page::Tabs,
            Page::Switch,
            Page::Checkbox,
            Page::Radio,
            Page::Slider,
            Page::Progress,
        ],
        &[
            Page::Cards,
            Page::Chips,
            Page::Lists,
            Page::Dialogs,
            Page::Menu,
            Page::Snackbar,
            Page::Sheets,
            Page::Tooltip,
        ],
        &[
            Page::DatePicker,
            Page::TimePicker,
            Page::TextField,
            Page::AppBar,
            Page::NavBar,
            Page::NavRail,
            Page::NavDrawer,
            Page::Toolbar,
            Page::Carousel,
        ],
        &[Page::Combo, Page::InfoBar, Page::Stepper, Page::Toast],
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Page::Buttons => "Buttons",
            Page::IconButton => "Icon buttons",
            Page::Fab => "FAB & menu",
            Page::Segmented => "Segmented",
            Page::Tabs => "Tabs",
            Page::Switch => "Switches",
            Page::Checkbox => "Checkboxes",
            Page::Radio => "Radio",
            Page::Slider => "Sliders",
            Page::Progress => "Progress",
            Page::Cards => "Cards",
            Page::Chips => "Chips",
            Page::Lists => "Lists",
            Page::Dialogs => "Dialogs",
            Page::Menu => "Menus",
            Page::Snackbar => "Snackbar",
            Page::Sheets => "Sheets",
            Page::Tooltip => "Tooltip",
            Page::DatePicker => "Date picker",
            Page::TimePicker => "Time picker",
            Page::TextField => "Text fields",
            Page::AppBar => "App bar",
            Page::NavBar => "Nav bar",
            Page::NavRail => "Nav rail",
            Page::NavDrawer => "Nav drawer",
            Page::Toolbar => "Toolbar",
            Page::Carousel => "Carousel",
            Page::Combo => "Combo box",
            Page::InfoBar => "Info bar",
            Page::Stepper => "Stepper",
            Page::Toast => "Toast",
        }
    }

    pub(crate) fn nav_id(self) -> Id {
        Id::of(("gallery/nav", self.title()))
    }

    /// Resolve a command-line slug such as `text-fields` or `fab`.
    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        let slug = slug.trim().to_ascii_lowercase();
        let slug = match slug.as_str() {
            "fab" => "fab-and-menu".to_owned(),
            "text" | "text-field" => "text-fields".to_owned(),
            "date" => "date-picker".to_owned(),
            "time" => "time-picker".to_owned(),
            "nav" => "nav-bar".to_owned(),
            "combo-box" => "combo-box".to_owned(),
            _ => slug,
        };
        Self::GROUPS
            .iter()
            .flat_map(|group| group.iter())
            .copied()
            .find(|page| {
                page.title()
                    .to_ascii_lowercase()
                    .replace(' ', "-")
                    .replace('&', "and")
                    == slug
            })
    }
}
