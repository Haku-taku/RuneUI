//! Menu presentation over the existing menu snapshot and popup session.

use std::rc::Rc;

use ui_core::EventHandler;
use ui_core::menu::{MenuCheck, MenuItem, MenuRow};
use ui_core::tree::slot::SlotName;
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, Keyed, NodeElement,
    ParentElement, RootAttributes, Styled, View,
};

use super::{Activation, Pressable, Scroll};

/// A scrolling menu surface; its popup session belongs to the enclosing `Popup`.
///
/// The enclosing popup supplies available-space constraints; an explicit maximum
/// height can further limit the surface.
#[derive(PartialEq, ui_core::Component)]
pub struct MenuSurface {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
}

impl MenuSurface {
    pub fn new() -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
        }
    }
}

impl Default for MenuSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for MenuSurface {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        Scroll::vertical().class("ui-menu").role(Role::MENU).child(
            ui_core::div()
                .column()
                .class("ui-menu-list")
                .child(cx.children()),
        )
    }
}

/// An action-row adapter for the engine's existing menu presentation snapshot.
///
/// Execution, submenu sessions and checked-value changes stay with the owner.
/// Separators use `Divider`; this type represents an item or submenu trigger.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct MenuEntry {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    item: MenuItem,
    check_column: bool,
    check_state: Option<bool>,
    #[ui(events)]
    on_activate: Option<EventHandler<Activation>>,
}

impl MenuEntry {
    /// Replace the leading check column or compact icon.
    pub const LEADING: SlotName = SlotName::new("leading");
    /// Replace the shortcut and submenu indicator.
    pub const TRAILING: SlotName = SlotName::new("trailing");

    pub fn new(item: MenuItem) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            item,
            check_column: false,
            check_state: None,
            on_activate: None,
        }
    }

    /// Align ordinary rows when any peer has a checked mark.
    pub fn check_column(mut self, visible: bool) -> Self {
        self.check_column = visible;
        self
    }

    /// Declare a checkable item, including its unchecked state.
    ///
    /// The snapshot's legacy mark alone does not imply checkable semantics.
    pub fn check_state(mut self, checked: bool) -> Self {
        self.item.checked = checked;
        self.item.check = Some(MenuCheck::Checkbox);
        self.check_state = Some(checked);
        self
    }

    /// Set the sole pointer, keyboard and semantic action.
    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }

    /// Set the same action slot without invocation metadata.
    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(move |_| action()));
        self
    }
}

impl Component for MenuEntry {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let compact = self.item.compact && matches!(self.item.kind, MenuRow::Item);
        let mut root = Pressable::new()
            .node_id(self.item.id)
            .role(match self.item.check {
                Some(MenuCheck::Checkbox) => Role::MENU_ITEM_CHECKBOX,
                Some(MenuCheck::Radio { .. }) => Role::MENU_ITEM_RADIO,
                None => Role::MENU_ITEM,
            })
            .class("ui-menu-entry")
            .accessible_name(self.item.label.clone())
            .checked(self.item.checked)
            .unavailable(!self.item.enabled)
            .focusability(if self.on_activate.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            });
        if let Some(action) = &self.on_activate {
            let action = action.clone();
            root = root.on_activate(move |activation| action.emit(activation));
        }
        if compact {
            root = root.column().class("compact");
        }
        if !compact && !self.item.enabled && self.item.reason.is_some() {
            root = root.class("with-reason");
        }
        if let Some(checked) = self
            .check_state
            .or(self.item.check.map(|_| self.item.checked))
        {
            root = root.semantics(ui_core::input::event::Semantics {
                checked: Some(checked),
                ..Default::default()
            });
        }
        let leading = cx.slot(Self::LEADING);
        let custom_leading = leading.is_some();
        if let Some(content) = leading {
            root = root.child(content);
        } else if compact {
            if let Some(icon) = self.item.icon {
                root = root.child(
                    ui_core::text(icon.glyph.to_string())
                        .font_family(icon.family)
                        .class("ui-menu-icon")
                        .nowrap(),
                );
            }
        } else if self.check_column || self.item.checked {
            let mark = if !self.item.checked {
                ""
            } else if matches!(self.item.check, Some(MenuCheck::Radio { .. })) {
                "\u{2022}"
            } else {
                "\u{2713}"
            };
            root = root.child(ui_core::text(mark).class("ui-menu-mark"));
        }
        if !compact
            && !custom_leading
            && let Some(icon) = self.item.icon
        {
            root = root.child(
                ui_core::text(icon.glyph.to_string())
                    .font_family(icon.family)
                    .class("ui-menu-icon")
                    .nowrap(),
            );
        }
        let mut label = ui_core::text(self.item.label.clone()).class("ui-menu-label");
        if self.item.is_default {
            label = label.class("default");
        }
        let mut content = ui_core::div()
            .column()
            .class("ui-menu-content")
            .child(label);
        if !compact
            && !self.item.enabled
            && let Some(reason) = &self.item.reason
        {
            content = content
                .class("with-reason")
                .child(ui_core::text(reason.clone()).class("ui-menu-reason"));
        }
        root = root.child(content).child(cx.children());
        if let Some(content) = cx.slot(Self::TRAILING) {
            root = root.child(content);
        } else if !compact {
            if let Some(shortcut) = &self.item.shortcut {
                root = root.child(ui_core::text(shortcut.clone()).class("ui-menu-shortcut"));
            }
            if matches!(self.item.kind, MenuRow::Submenu(_)) {
                root = root.child(ui_core::text("\u{203a}").class("ui-menu-arrow"));
            }
        }
        root
    }
}

/// One accepted command, with a proposed check value for checkable items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuSelection {
    pub id: ui_core::Id,
    pub activation: Activation,
    pub checked: Option<bool>,
}

/// An owner-mounted menu over one immutable command presentation snapshot.
///
/// The owner queries command state and executes selections. Each mount owns only
/// navigation; it never mutates checked values or opens a second command registry.
#[derive(Clone, ui_core::Component)]
pub struct Menu {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    anchor: ui_core::view::PopupAnchor,
    items: Rc<Vec<MenuItem>>,
    entry: super::menu_session::MenuEntryFocus,
    presentation: ui_core::layout::Presentation,
    min_width: f32,
    max_height: Option<f32>,
    fixed_rows: Option<(f32, f32, f32)>,
    surface_class: Option<&'static str>,
    entry_class: Option<&'static str>,
    strip_class: Option<&'static str>,
    compact_class: Option<&'static str>,
    #[ui(events)]
    on_select: Option<EventHandler<MenuSelection>>,
    #[ui(events)]
    on_close: Option<EventHandler<ui_core::view::PopupDismissReason>>,
}

impl PartialEq for Menu {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.identity == other.identity
            && self.anchor == other.anchor
            && (Rc::ptr_eq(&self.items, &other.items) || self.items == other.items)
            && self.entry == other.entry
            && self.presentation == other.presentation
            && self.min_width == other.min_width
            && self.max_height == other.max_height
            && self.fixed_rows == other.fixed_rows
            && self.surface_class == other.surface_class
            && self.entry_class == other.entry_class
            && self.strip_class == other.strip_class
            && self.compact_class == other.compact_class
            && self.on_select == other.on_select
            && self.on_close == other.on_close
    }
}

impl Menu {
    /// Mount a command snapshot whose non-separator IDs are unique per level.
    pub fn new(
        anchor: impl Into<ui_core::view::PopupAnchor>,
        items: impl IntoIterator<Item = MenuItem>,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            anchor: anchor.into(),
            items: Rc::new(items.into_iter().collect()),
            entry: super::menu_session::MenuEntryFocus::First,
            presentation: ui_core::layout::Presentation::Parent,
            min_width: 240.0,
            max_height: None,
            fixed_rows: None,
            surface_class: None,
            entry_class: None,
            strip_class: None,
            compact_class: None,
            on_select: None,
            on_close: None,
        }
    }

    /// Mount an immutable snapshot without copying commands on owner rebuilds.
    pub fn from_shared(
        anchor: impl Into<ui_core::view::PopupAnchor>,
        items: Rc<Vec<MenuItem>>,
    ) -> Self {
        Self {
            items,
            ..Self::new(anchor, [])
        }
    }

    /// Realize only visible leaf rows, using fixed logical-pixel geometry.
    ///
    /// Grouped rows, submenus, accelerators and multiline reasons use normal layout.
    /// Labels stay single-line within the menu's minimum width. The owner must
    /// keep row styles within `height`; gap and padding replace list CSS geometry.
    pub fn virtualize_fixed_rows(mut self, height: f32, gap: f32, padding: f32) -> Self {
        if height.is_finite()
            && height > 0.0
            && gap.is_finite()
            && gap >= 0.0
            && padding.is_finite()
            && padding >= 0.0
        {
            self.fixed_rows = Some((height, gap, padding));
        } else {
            log::warn!("Menu fixed-row dimensions must be finite and nonnegative");
        }
        self
    }

    /// Choose the initial eligible row; later snapshots retain the active key.
    pub fn entry_focus(mut self, entry: super::menu_session::MenuEntryFocus) -> Self {
        self.entry = entry;
        self
    }
    /// Prefer a presentation, with host-capability fallback and surface inheritance.
    pub fn prefer_presentation(mut self, presentation: ui_core::layout::Presentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Compatibility spelling for [`Self::prefer_presentation`].
    pub fn presentation(self, presentation: ui_core::layout::Presentation) -> Self {
        self.prefer_presentation(presentation)
    }
    pub fn min_menu_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }
    /// Further limit the surface within the popup's available anchor-side space.
    pub fn max_menu_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }
    pub fn surface_class(mut self, class: &'static str) -> Self {
        self.surface_class = Some(class);
        self
    }
    pub fn entry_class(mut self, class: &'static str) -> Self {
        self.entry_class = Some(class);
        self
    }
    pub fn strip_class(mut self, class: &'static str) -> Self {
        self.strip_class = Some(class);
        self
    }
    pub fn compact_class(mut self, class: &'static str) -> Self {
        self.compact_class = Some(class);
        self
    }
    /// Receive one leaf command; the owner executes it and unmounts the menu.
    pub fn on_select(mut self, action: impl Fn(MenuSelection) + 'static) -> Self {
        self.on_select = Some(EventHandler::new(action));
        self
    }
    pub fn on_close(
        mut self,
        action: impl Fn(ui_core::view::PopupDismissReason) + 'static,
    ) -> Self {
        self.on_close = Some(EventHandler::new(action));
        self
    }

    fn level(
        &self,
        cx: &mut Cx<'_>,
        state: &super::menu_session::MenuSession,
        signal: &ui_core::Signal<super::menu_session::MenuSession>,
        depth: usize,
        anchor: ui_core::view::PopupAnchor,
    ) -> ui_core::view::Popup {
        use super::menu_session::Navigation;
        use ui_core::input::handlers::EventKind;
        use ui_core::input::shortcut::{KeyChord, ShortcutId};
        use ui_core::{Id, Key, Modifiers};
        let route = cx.scope().with(("ui-menu-level", depth));
        let mut popup = ui_core::view::Popup::menu(anchor)
            .key(("ui-menu-level", depth, state.parent(depth)))
            .node_id(route)
            .class("ui-menu-popup")
            .constrain_to_bounds(true)
            .role(Role::MENU)
            .menu_navigation(ui_core::view::MenuNavigation::ActiveItem)
            .presentation(self.presentation);
        if depth > 0 {
            popup = popup.side(ui_core::layout::Side::Right).gap(1.0);
        }
        for (key, command) in [
            (Key::Up, "ui.menu.previous"),
            (Key::Down, "ui.menu.next"),
            (Key::Home, "ui.menu.first"),
            (Key::End, "ui.menu.last"),
            (Key::Right, "ui.menu.open"),
            (Key::Left, "ui.menu.close"),
            (Key::Enter, "ui.menu.activate"),
            (Key::Space, "ui.menu.activate"),
        ] {
            popup = popup.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let keyboard_state = signal.clone();
        let select = self.on_select.clone();
        let close = self.on_close.clone();
        popup = popup.on(EventKind::Shortcut, move |event| {
            let navigation = match event.shortcut {
                Some(ShortcutId("ui.menu.previous")) => Navigation::Previous,
                Some(ShortcutId("ui.menu.next")) => Navigation::Next,
                Some(ShortcutId("ui.menu.first")) => Navigation::First,
                Some(ShortcutId("ui.menu.last")) => Navigation::Last,
                Some(ShortcutId("ui.menu.open")) => Navigation::Open,
                Some(ShortcutId("ui.menu.close")) => Navigation::Close,
                Some(ShortcutId("ui.menu.activate")) => Navigation::Activate,
                _ => {
                    event.set_command_result(ui_core::CommandResult::Continue);
                    return;
                }
            };
            event.stop();
            if matches!(event.event, ui_core::Event::KeyRepeated { .. })
                && matches!(
                    navigation,
                    Navigation::Activate | Navigation::Open | Navigation::Close
                )
            {
                return;
            }
            if navigation == Navigation::Close && depth == 0 {
                if let Some(close) = &close {
                    close.emit(ui_core::view::PopupDismissReason::Escape);
                }
                return;
            }
            let mut state = keyboard_state.peek();
            let selection = state.navigate(depth, navigation);
            keyboard_state.set(state);
            if let Some((id, checked)) = selection
                && let Some(select) = &select
            {
                select.emit(MenuSelection {
                    id,
                    checked,
                    activation: Activation {
                        origin: ui_core::input::event::ActivationOrigin::Keyboard,
                        modifiers: event.modifiers,
                    },
                });
            }
        });
        let text_state = signal.clone();
        popup = popup.on(EventKind::MenuText, move |event| {
            if let ui_core::Event::Text(text) = event.event {
                let mut state = text_state.peek();
                state.search(depth, text.as_str(), event.time);
                text_state.set(state);
                event.stop();
            }
        });
        let dismiss_state = signal.clone();
        let close = self.on_close.clone();
        popup = popup.on_dismiss(Callback::new(move |reason| {
            if depth == 0 {
                if let Some(close) = &close {
                    close.emit(reason);
                }
            } else {
                let mut state = dismiss_state.peek();
                state.close(depth);
                dismiss_state.set(state);
            }
        }));
        let items = state.items(depth);
        let active = state.active(depth);
        let keyboard_active = cx.focus_visible() && depth + 1 == state.depth();
        let last_active = cx.use_signal(Id::of(("ui-menu-visible", depth)), || None::<Id>);
        let fixed = self.fixed_geometry(state, depth);
        if active != last_active.get() {
            if let Some(active) = active {
                cx.bring_into_view(cx.scope().with(("ui-menu-item", depth, active)));
            }
            last_active.set(active);
        }
        let check_column = state.check_column(depth);
        if let Some((height, gap, padding)) = fixed {
            return self.fixed_level(cx, state, signal, depth, popup, (height, gap, padding));
        }
        let mut rows = Vec::new();
        let mut strip = Vec::new();
        let mut submenu = None;
        for item in items {
            let compact = item.compact && matches!(item.kind, MenuRow::Item);
            if !compact && !strip.is_empty() {
                rows.push(self.strip(std::mem::take(&mut strip)));
            }
            if matches!(item.kind, MenuRow::Separator) {
                rows.push(super::Divider::new().into());
                continue;
            }
            let reference = cx
                .use_signal(
                    Id::of(("ui-menu-item-ref", depth, item.id)),
                    ui_core::ElementRef::new,
                )
                .get();
            let node = cx.scope().with(("ui-menu-item", depth, item.id));
            let active = state.active(depth) == Some(item.id);
            let row = self
                .row(
                    item,
                    state,
                    signal,
                    depth,
                    Some(&reference),
                    check_column,
                    keyboard_active,
                )
                .node_id(node);
            if active {
                popup = popup.active_descendant(&reference);
            }
            if state.parent(depth + 1) == Some(item.id) {
                submenu = Some(reference);
            }
            if compact {
                strip.push(row.into());
            } else {
                rows.push(row.into());
            }
        }
        if !strip.is_empty() {
            rows.push(self.strip(strip));
        }
        let mut surface = MenuSurface::new()
            .role(Role::GROUP)
            .min_width(self.min_width)
            .children(rows);
        if let Some(height) = self.max_height {
            surface = surface.max_height(height);
        }
        if let Some(class) = self.surface_class {
            surface = surface.class(class);
        }
        popup = popup.child(surface);
        if let Some(anchor) = submenu {
            popup = popup.child(self.level(cx, state, signal, depth + 1, anchor.into()));
        }
        popup
    }

    fn fixed_level(
        &self,
        cx: &mut Cx<'_>,
        state: &super::menu_session::MenuSession,
        signal: &ui_core::Signal<super::menu_session::MenuSession>,
        depth: usize,
        mut popup: ui_core::view::Popup,
        geometry: (f32, f32, f32),
    ) -> ui_core::view::Popup {
        let (height, gap, padding) = geometry;
        let items = state.items(depth);
        let active = state.active(depth);
        let reference = cx
            .use_signal(
                ui_core::Id::of(("ui-menu-active-ref", depth)),
                ui_core::ElementRef::new,
            )
            .get();
        if active.is_some() {
            popup = popup.active_descendant(&reference);
        }
        let inputs = FixedMenuRows {
            menu: self.clone(),
            state: state.clone(),
            signal: signal.clone(),
            scope: cx.scope(),
            depth,
            reference,
            height,
            gap,
            padding,
            keyboard_active: cx.focus_visible() && depth + 1 == state.depth(),
        };
        let extent = items.len() as f32 * (height + gap) - if items.is_empty() { 0.0 } else { gap }
            + padding * 2.0;
        popup.child(FixedMenuSurface {
            inputs,
            extent: extent.min(self.max_height.unwrap_or(cx.height() as f32)),
        })
    }

    fn fixed_geometry(
        &self,
        state: &super::menu_session::MenuSession,
        depth: usize,
    ) -> Option<(f32, f32, f32)> {
        self.fixed_rows
            .filter(|_| state.fixed_items(depth).is_some())
    }

    fn row(
        &self,
        item: &MenuItem,
        state: &super::menu_session::MenuSession,
        signal: &ui_core::Signal<super::menu_session::MenuSession>,
        depth: usize,
        reference: Option<&ui_core::ElementRef>,
        check_column: bool,
        keyboard_active: bool,
    ) -> MenuEntry {
        use ui_core::{EventKind, ShortcutId};
        let compact = item.compact && matches!(item.kind, MenuRow::Item);
        let active = state.active(depth) == Some(item.id);
        let mut row = MenuEntry::new(item.clone())
            .key(item.id)
            .check_column(check_column)
            .focusability(Focusability::None)
            .class("ui-menu-command")
            .class(if active { "active" } else { "inactive" })
            .class(if active && keyboard_active {
                "keyboard-active"
            } else {
                "keyboard-inactive"
            });
        if let Some(reference) = reference {
            row = row.bind(reference);
        }
        if let Some(class) = if compact {
            self.compact_class
        } else {
            self.entry_class
        } {
            row = row.class(class);
        }
        if let MenuRow::Submenu(_) = item.kind {
            row = row
                .has_popup(Role::MENU)
                .expanded(state.parent(depth + 1) == Some(item.id));
        }
        if item.enabled {
            let item_state = signal.clone();
            let select = self.on_select.clone();
            let id = item.id;
            row = row.on_activate(move |activation| {
                let mut state = item_state.peek();
                let selection = state.invoke(depth, id);
                item_state.set(state);
                if let Some((id, checked)) = selection
                    && let Some(select) = &select
                {
                    select.emit(MenuSelection {
                        id,
                        checked,
                        activation,
                    });
                }
            });
            if let Some(chord) = item.accelerator {
                let item_state = signal.clone();
                let select = self.on_select.clone();
                // Row bindings remain within this popup's current Window tier.
                row = row
                    .window_shortcut(chord, ShortcutId("ui.menu.accelerator"))
                    .on(EventKind::Shortcut, move |event| {
                        if event.shortcut != Some(ShortcutId("ui.menu.accelerator")) {
                            return;
                        }
                        event.stop();
                        if matches!(event.event, ui_core::Event::KeyRepeated { .. }) {
                            return;
                        }
                        let mut state = item_state.peek();
                        let selection = state.invoke(depth, id);
                        item_state.set(state);
                        if let Some((id, checked)) = selection
                            && let Some(select) = &select
                        {
                            select.emit(MenuSelection {
                                id,
                                checked,
                                activation: Activation {
                                    origin: ui_core::input::event::ActivationOrigin::Keyboard,
                                    modifiers: event.modifiers,
                                },
                            });
                        }
                    });
            }
        }
        row
    }

    fn strip(&self, children: Vec<View>) -> View {
        let mut row = ui_core::div().row().class("ui-menu-strip");
        if let Some(class) = self.strip_class {
            row = row.class(class);
        }
        row.children(children).into()
    }
}

#[derive(Clone, PartialEq)]
struct FixedMenuRows {
    menu: Menu,
    state: super::menu_session::MenuSession,
    signal: ui_core::Signal<super::menu_session::MenuSession>,
    scope: ui_core::Id,
    depth: usize,
    reference: ui_core::ElementRef,
    height: f32,
    gap: f32,
    padding: f32,
    keyboard_active: bool,
}

impl FixedMenuRows {
    fn same_builder(&self, other: &Self) -> bool {
        self.menu == other.menu
            && self.state.same_source(&other.state)
            && self.signal == other.signal
            && self.scope == other.scope
            && self.depth == other.depth
            && self.reference == other.reference
            && self.height == other.height
            && self.gap == other.gap
            && self.padding == other.padding
            && self.keyboard_active == other.keyboard_active
    }

    fn surface(&self) -> Result<super::VirtualList, ui_core::ViewportBuildError> {
        let items = self
            .state
            .fixed_items(self.depth)
            .ok_or(ui_core::ViewportBuildError::ContentUnavailable)?;
        let rows = self.clone();
        let check_column = self.state.check_column(self.depth);
        super::VirtualList::new(items, self.height, move |index, _, rectangle| {
            let rows = rows.clone();
            View::reactive(move |_| {
                let state = rows.signal.get();
                let Some(item) = state.items(rows.depth).get(index) else {
                    return View::empty();
                };
                let reference =
                    (Some(item.id) == state.active(rows.depth)).then_some(&rows.reference);
                let node = rows.scope.with(("ui-menu-item", rows.depth, item.id));
                rows.menu
                    .row(
                        item,
                        &state,
                        &rows.signal,
                        rows.depth,
                        reference,
                        check_column,
                        rows.keyboard_active,
                    )
                    .node_id(node)
                    .class("ui-menu-fixed-entry")
                    .width(rectangle.width)
                    .height(rectangle.height.unwrap_or_default())
                    .into()
            })
            .into()
        })
        .and_then(|surface| surface.gap(self.gap))
        .and_then(|surface| surface.padding(self.padding))
    }
}

#[derive(PartialEq)]
struct FixedMenuSurface {
    inputs: FixedMenuRows,
    extent: f32,
}

impl ui_core::view::ComponentDefinition for FixedMenuSurface {}

impl Component for FixedMenuSurface {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let inputs = &self.inputs;
        let menu = &inputs.menu;
        let retained = cx.use_signal(ui_core::Id::str("ui-menu/fixed-source"), || {
            None::<(FixedMenuRows, super::VirtualList)>
        });
        let surface = match retained
            .get()
            .filter(|(previous, _)| inputs.same_builder(previous))
        {
            Some((_, surface)) => Ok(surface),
            None => inputs
                .surface()
                .inspect(|surface| retained.set(Some((inputs.clone(), surface.clone())))),
        };
        let mut surface = match surface {
            Ok(surface) => surface.overscan(inputs.height * 2.0),
            Err(error) => {
                log::error!("fixed menu geometry rejected: {error}");
                return View::empty();
            }
        };
        if let Some(active) = inputs.state.active(inputs.depth) {
            surface = surface.pin(active);
        }
        let mut surface = surface
            .node_id(inputs.scope.with(("ui-menu-scroll", inputs.depth)))
            .class("ui-menu")
            .role(Role::GROUP)
            .size(ui_core::layout::SizeClass {
                height: ui_core::layout::AxisSize::sized(ui_core::layout::Len::Px(self.extent)),
                ..ui_core::layout::SizeClass::hug(0.0, 0.0)
            })
            .width(menu.min_width);
        if let Some(height) = menu.max_height {
            surface = surface.max_height(height);
        }
        if let Some(class) = menu.surface_class {
            surface = surface.class(class);
        }
        surface.into()
    }
}

impl Component for Menu {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let signal = cx.use_signal(
            ui_core::Id::str("ui-menu/session"),
            super::menu_session::MenuSession::default,
        );
        let previous = signal.get();
        let mut state = previous.clone();
        state.synchronize(&self.items, self.entry);
        let pointer = cx.pointer();
        let last_pointer = cx.use_signal(ui_core::Id::str("ui-menu/pointer"), || pointer);
        if last_pointer.get() != pointer {
            for depth in 0..state.depth() {
                let items = state.items(depth);
                let range = self
                    .fixed_geometry(&state, depth)
                    .and_then(|(height, gap, padding)| {
                        let geometry = cx.scroll_of(cx.scope().with(("ui-menu-scroll", depth)))?;
                        ui_core::layout::virtual_axis::FixedAxis::new(
                            items.len(),
                            height,
                            gap,
                            padding,
                            padding,
                        )
                        .ok()?
                        .window(geometry.offset_y, geometry.viewport_h, height * 2.0)
                        .ok()
                        .map(|window| window.realized)
                    })
                    .unwrap_or(0..items.len());
                let hovered = items
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .find(|item| {
                        cx.hovered_within(cx.scope().with(("ui-menu-item", depth, item.id)))
                    })
                    .map(|item| item.id);
                state.pointer(depth, hovered);
            }
            last_pointer.set(pointer);
        }
        if state != previous {
            signal.set(state.clone());
        }
        self.level(cx, &state, &signal, 0, self.anchor.clone())
    }
}

/// A controlled menu trigger; the owner mounts Menu using the requested entry focus.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct MenuButton {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    label: String,
    opened: bool,
    disabled: bool,
    #[ui(events)]
    on_open: EventHandler<Option<super::menu_session::MenuEntryFocus>>,
}

impl MenuButton {
    /// Replace the visible label while retaining its accessible name.
    pub const CONTENT: SlotName = SlotName::new("content");

    pub fn new(
        label: impl Into<String>,
        opened: bool,
        request: impl Fn(Option<super::menu_session::MenuEntryFocus>) + 'static,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label: label.into(),
            opened,
            disabled: false,
            on_open: EventHandler::new(request),
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for MenuButton {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        use ui_core::input::handlers::EventKind;
        use ui_core::input::shortcut::{KeyChord, ShortcutId};
        let action = self.on_open.clone();
        let opened = self.opened;
        let request = self.on_open.clone();
        let content = cx.slot(Self::CONTENT);
        let mut button = super::Button::new(if content.is_some() {
            String::new()
        } else {
            self.label.clone()
        })
        .accessible_name(self.label.clone())
        .class("ui-menu-button")
        .expanded(opened)
        .has_popup(Role::MENU)
        .disabled(self.disabled)
        .on_click(move || {
            action.emit(if opened {
                None
            } else {
                Some(super::menu_session::MenuEntryFocus::First)
            })
        })
        .shortcut(
            KeyChord::new(ui_core::Key::Down, ui_core::Modifiers::NONE),
            ShortcutId("ui.menu-button.first"),
        )
        .shortcut(
            KeyChord::new(ui_core::Key::Up, ui_core::Modifiers::NONE),
            ShortcutId("ui.menu-button.last"),
        )
        .on(EventKind::Shortcut, move |event| {
            let entry = match event.shortcut {
                Some(ShortcutId("ui.menu-button.first")) => {
                    super::menu_session::MenuEntryFocus::First
                }
                Some(ShortcutId("ui.menu-button.last")) => {
                    super::menu_session::MenuEntryFocus::Last
                }
                _ => return,
            };
            event.stop();
            if !matches!(event.event, ui_core::Event::KeyRepeated { .. }) {
                request.emit(Some(entry));
            }
        })
        .child(cx.children());
        if let Some(content) = content {
            button = button.child(content);
        }
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::{Event, Id, Key};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn fixed_menu_bounds_mounted_rows_and_reveals_distant_keyboard_targets() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            ui_core::SignalStore::shared(),
        );
        let items = Rc::new(
            (0..1000usize)
                .map(|index| MenuItem::new(Id::of(index), format!("Folder {index}")))
                .collect::<Vec<_>>(),
        );
        let selected = Rc::new(RefCell::new(Vec::new()));
        let build = |frame: &mut TemplateFrame, time| {
            let selected = Rc::clone(&selected);
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                Menu::from_shared(ui_core::Point::new(10.0, 10.0), Rc::clone(&items))
                    .max_menu_height(180.0)
                    .virtualize_fixed_rows(28.0, 2.0, 4.0)
                    .on_select(move |selection| selected.borrow_mut().push(selection.id))
                    .into()
            });
        };
        build(&mut frame, 0.0);
        assert!(
            frame.node_count() < 100,
            "mount cost follows viewport, not item count"
        );
        frame.handle(&Event::KeyPressed { key: Key::End });
        build(&mut frame, 0.1);
        assert!(
            frame.node_count() < 100,
            "distant reveal cannot mount the intervening prefix"
        );
        let viewport = frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        assert_eq!(viewport.failure, None);
        let snapshot = viewport.snapshot.unwrap();
        assert!(snapshot.applied_offset.y <= 29974.0);
        assert!(
            snapshot.applied_offset.y + snapshot.size.h >= 30002.0,
            "the last command must be visible, not merely mounted outside the viewport"
        );
        frame.handle(&Event::KeyPressed { key: Key::Home });
        build(&mut frame, 0.2);
        let viewport = frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        assert_eq!(viewport.applied_offset.unwrap().y, 4.0);
        frame.handle(&Event::Text("Folder 999".into()));
        build(&mut frame, 0.3);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(&*selected.borrow(), &[Id::of(999usize)]);

        let mut last_frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            ui_core::SignalStore::shared(),
        );
        last_frame.build((400, 140), 1.0, 0.0, 0.0, None, |_| {
            Menu::from_shared(ui_core::Point::new(10.0, 90.0), Rc::clone(&items))
                .max_menu_height(180.0)
                .virtualize_fixed_rows(28.0, 2.0, 4.0)
                .entry_focus(super::super::menu_session::MenuEntryFocus::Last)
                .into()
        });
        let viewport = last_frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        assert_eq!(viewport.failure, None);
        let snapshot = viewport.snapshot.unwrap();
        assert!(
            snapshot.size.h <= 140.0,
            "a preferred menu height must shrink to available popup space: {:?}",
            snapshot.size
        );
        assert!(snapshot.applied_offset.y <= 29974.0);
        assert!(
            snapshot.applied_offset.y + snapshot.size.h >= 30002.0,
            "Last entry must reveal using the popup's solved available height on its first frame"
        );
        let mut hover_frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            ui_core::SignalStore::shared(),
        );
        let hovered_selection = Rc::new(RefCell::new(Vec::new()));
        let hover_build = |frame: &mut TemplateFrame, pointer| {
            let selected = hovered_selection.clone();
            frame.build((400, 300), 1.0, 0.0, 0.0, pointer, |_| {
                Menu::from_shared(ui_core::Point::new(10.0, 10.0), Rc::clone(&items))
                    .max_menu_height(180.0)
                    .virtualize_fixed_rows(28.0, 2.0, 4.0)
                    .on_select(move |selection| selected.borrow_mut().push(selection.id))
                    .into()
            });
        };
        hover_build(&mut hover_frame, None);
        let pointer = ui_core::Point::new(80.0, 85.0);
        hover_frame.handle(&Event::PointerMoved { pos: pointer });
        hover_build(&mut hover_frame, Some(pointer));
        hover_frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            &*hovered_selection.borrow(),
            &[Id::of(2usize)],
            "hover must change the active command before keyboard activation"
        );
    }

    #[test]
    fn mounted_menu_routes_text_and_nested_keys_to_one_owner_action() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selections = Rc::new(RefCell::new(Vec::new()));
        let build = |frame: &mut TemplateFrame, time| {
            let selections = selections.clone();
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                Menu::new(
                    ui_core::Point::new(10.0, 10.0),
                    [
                        MenuItem::new(Id::str("alpha"), "Alpha"),
                        MenuItem::new(Id::str("disabled"), "Absent").disabled(),
                        MenuItem::submenu(
                            Id::str("branch"),
                            "Branch",
                            vec![MenuItem::new(Id::str("child"), "Choice").checkable(false)],
                        ),
                    ],
                )
                .on_select(move |selection| selections.borrow_mut().push(selection))
                .into()
            });
        };
        let key = |frame: &mut TemplateFrame, key| {
            frame.handle(&Event::KeyPressed { key });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::Text("br".into()));
        build(&mut frame, 0.1);
        key(&mut frame, Key::Right);
        build(&mut frame, 0.2);
        key(&mut frame, Key::Left);
        build(&mut frame, 0.3);
        key(&mut frame, Key::Right);
        build(&mut frame, 0.4);
        key(&mut frame, Key::Enter);
        frame.handle(&Event::KeyRepeated { key: Key::Enter });
        key(&mut frame, Key::Enter);
        assert_eq!(
            selections.borrow().len(),
            1,
            "owner closes asynchronously; selection is latched"
        );
        let selection = selections.borrow()[0];
        assert_eq!(selection.id, Id::str("child"));
        assert_eq!(selection.checked, Some(true));
    }

    #[test]
    fn menu_button_up_enters_last_and_disabled_trigger_cannot_request_open() {
        use super::super::menu_session::MenuEntryFocus;
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let requests = Rc::new(RefCell::new(Vec::new()));
        let selections = Rc::new(RefCell::new(Vec::new()));
        let anchor = ui_core::ElementRef::new();
        let trigger = ui_core::Signal::new(frame.signals(), Id::str("trigger-props"), || {
            (false, None::<MenuEntryFocus>)
        });
        let build =
            |frame: &mut TemplateFrame, disabled: bool, entry: Option<MenuEntryFocus>, time| {
                trigger.set((disabled, entry));
                let requests = requests.clone();
                let selections = selections.clone();
                frame.build((400, 300), 1.0, time, 0.0, None, |cx| {
                    let (disabled, entry) = trigger.get();
                    if entry.is_none() && !disabled {
                        cx.request_focus(Id::str("trigger"));
                    }
                    ui_core::div()
                        .child(
                            MenuButton::new("Commands", entry.is_some(), move |entry| {
                                requests.borrow_mut().push(entry)
                            })
                            .node_id(Id::str("trigger"))
                            .bind(&anchor)
                            .width(100.0)
                            .height(30.0)
                            .disabled(disabled),
                        )
                        .child_if(entry.is_some(), || {
                            Menu::new(
                                &anchor,
                                [
                                    MenuItem::new(Id::str("first"), "First"),
                                    MenuItem::new(Id::str("last"), "Last"),
                                ],
                            )
                            .entry_focus(entry.unwrap_or(MenuEntryFocus::First))
                            .on_select(move |selection| selections.borrow_mut().push(selection.id))
                        })
                        .into()
                });
            };
        build(&mut frame, false, None, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Up });
        assert_eq!(&*requests.borrow(), &[Some(MenuEntryFocus::Last)]);
        build(
            &mut frame,
            false,
            requests.borrow().last().copied().flatten(),
            0.1,
        );
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(&*selections.borrow(), &[Id::str("last")]);
        requests.borrow_mut().clear();
        build(&mut frame, true, None, 0.2);
        for key in [Key::Up, Key::Down, Key::Enter] {
            frame.handle(&Event::KeyPressed { key });
        }
        assert!(
            requests.borrow().is_empty(),
            "disabled applies to arrow shortcuts and activation alike"
        );
    }

    #[test]
    fn menu_active_row_reports_active_without_claiming_selection() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            Menu::new(
                ui_core::Point::new(10.0, 10.0),
                [
                    MenuItem::new(Id::str("first"), "First"),
                    MenuItem::new(Id::str("second"), "Second"),
                ],
            )
            .into()
        });
        let active = frame
            .inspect()
            .elements()
            .find(|element| {
                element.style().is_some_and(|style| {
                    style.role == Some(Role::MENU_ITEM)
                        && style.classes.contains(&ui_core::view::Class::str("active"))
                })
            })
            .expect("the menu opens with one active row");
        let style = active.style().expect("the row declares style facts");
        assert!(
            !style.states.contains(ui_core::view::ControlState::SELECTED),
            "active navigation is not selection"
        );
    }
}
