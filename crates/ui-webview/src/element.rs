use super::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use ui_core::input::clipboard::ClipboardContent;
use ui_core::input::embedded::{
    EmbeddedEvent, EmbeddedFocusRequest, EmbeddedIme, EmbeddedInput, EmbeddedTarget,
};
use ui_core::{
    Component, Cx, Div, EventHandler, Identity, Interactive, Keyed, NodeElement, RootAttributes,
    Styled, View,
};

/// A retained image browser. One mounted element owns one browser handle and closes
/// it when every handle is dropped. Keep a clone for navigation and requests; a temporary
/// remount no longer closes a handle that application code still holds.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct WebViewElement {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    bridge: Rc<Bridge>,
    #[ui(events)]
    on_event: EventHandler<WebViewEvent>,
}

impl WebViewElement {
    pub fn new(view: Rc<dyn WebView>) -> Self {
        let clipboard = view
            .capabilities()
            .clipboard
            .is_some_and(|capabilities| capabilities.read_text);
        let native_keyboard_focus = view
            .capabilities()
            .keyboard
            .is_some_and(|capabilities| capabilities.delivery == KeyboardDelivery::NativeFocus);
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            bridge: Rc::new(Bridge {
                view,
                state: Rc::new(BridgeState {
                    size: Cell::new(None),
                    visible: Cell::new(None),
                    pointer: Cell::new(ui_core::Point::ZERO),
                    pointer_inside: Cell::new(false),
                    ime_caret: Cell::new(None),
                    ime_purpose: Cell::new(ui_core::input::ime::ContentPurpose::Normal),
                    ime_surrounding: RefCell::new(None),
                    modifiers: Cell::new(WebViewModifiers::default()),
                    task: RefCell::new(None),
                    closed: Cell::new(false),
                    native_focused: Cell::new(false),
                    page_focused: Cell::new(false),
                    pointer_locked: Cell::new(false),
                    cursor: RefCell::new(None),
                    command_key: Cell::new(None),
                    paste_requested: Cell::new(false),
                    clipboard_writes: RefCell::new(VecDeque::new()),
                    focus_request: Cell::new(None),
                    drag_request: RefCell::new(None),
                    drag_finished: RefCell::new(None),
                    clipboard,
                    native_keyboard_focus,
                }),
                owner_handle: Cell::new(true),
            }),
            on_event: EventHandler::new(|_| {}),
        }
    }

    /// Observe loading, failures, popup requests and close from the mounted view.
    pub fn on_event(mut self, action: impl Fn(WebViewEvent) + 'static) -> Self {
        self.on_event = EventHandler::new(action);
        self
    }
}

pub(crate) struct BridgeState {
    size: Cell<Option<WebViewViewport>>,
    visible: Cell<Option<bool>>,
    pointer: Cell<ui_core::Point>,
    pointer_inside: Cell<bool>,
    ime_caret: Cell<Option<WebViewRect>>,
    ime_purpose: Cell<ui_core::input::ime::ContentPurpose>,
    ime_surrounding: RefCell<Option<(String, usize, usize)>>,
    modifiers: Cell<WebViewModifiers>,
    task: RefCell<Option<ui_core::TaskHandle>>,
    closed: Cell<bool>,
    native_focused: Cell<bool>,
    page_focused: Cell<bool>,
    pointer_locked: Cell<bool>,
    cursor: RefCell<Option<WebViewCursor>>,
    command_key: Cell<Option<ui_core::Key>>,
    paste_requested: Cell<bool>,
    clipboard_writes: RefCell<VecDeque<ClipboardContent>>,
    focus_request: Cell<Option<bool>>,
    drag_request: RefCell<Option<(u64, DragRequest)>>,
    drag_finished: RefCell<Option<(u64, Option<ui_core::DropEffect>)>>,
    clipboard: bool,
    native_keyboard_focus: bool,
}

impl PartialEq for Bridge {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.view, &other.view)
    }
}

impl Bridge {
    fn accepts_native_page_input(&self) -> bool {
        !self.closed.get() && self.native_focused.get() && self.visible.get() != Some(false)
    }

    fn accepts_page_state(&self) -> bool {
        self.accepts_native_page_input() && self.page_focused.get()
    }

    fn close(&self) {
        if !self.closed.replace(true) {
            self.revoke();
            self.report(self.view.set_focus(false));
            self.view.close();
        }
    }

    fn revoke(&self) {
        self.native_focused.set(false);
        self.page_focused.set(false);
        self.pointer_locked.set(false);
        self.pointer_inside.set(false);
        self.ime_caret.set(None);
        *self.ime_surrounding.borrow_mut() = None;
        self.ime_purpose
            .set(ui_core::input::ime::ContentPurpose::Normal);
        *self.cursor.borrow_mut() = None;
        self.command_key.set(None);
        self.paste_requested.set(false);
        self.clipboard_writes.borrow_mut().clear();
        self.focus_request.set(None);
        self.drag_request.borrow_mut().take();
        self.drag_finished.borrow_mut().take();
    }

    fn report(&self, result: Result<(), WebViewError>) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                log::warn!("webview {:?}: {error}", self.view.id());
                false
            }
        }
    }

    fn button(button: ui_core::PointerButton) -> WebViewButton {
        match button {
            ui_core::PointerButton::Primary => WebViewButton::Left,
            ui_core::PointerButton::Secondary => WebViewButton::Right,
            ui_core::PointerButton::Middle => WebViewButton::Middle,
        }
    }

    fn command_for_key(
        event: &ui_core::Event,
        modifiers: ui_core::Modifiers,
    ) -> Option<(ui_core::Key, Option<WebViewEdit>)> {
        let key = match event {
            ui_core::Event::KeyPressed { key } | ui_core::Event::KeyRepeated { key } => *key,
            _ => return None,
        };
        let command = modifiers.ctrl || modifiers.logo;
        if modifiers.shift && key == ui_core::Key::Insert {
            return Some((key, None));
        }
        if !command || modifiers.alt {
            return None;
        }
        let edit = match key {
            ui_core::Key::Char('c' | 'C') => Some(WebViewEdit::Copy),
            ui_core::Key::Char('x' | 'X') => Some(WebViewEdit::Cut),
            ui_core::Key::Char('v' | 'V') => None,
            ui_core::Key::Char('a' | 'A') => Some(WebViewEdit::SelectAll),
            ui_core::Key::Char('z' | 'Z') if modifiers.shift => Some(WebViewEdit::Redo),
            ui_core::Key::Char('z' | 'Z') => Some(WebViewEdit::Undo),
            ui_core::Key::Char('y' | 'Y') => Some(WebViewEdit::Redo),
            _ => return None,
        };
        Some((key, edit))
    }
}

impl EmbeddedInput for Bridge {
    fn input(&self, input: EmbeddedEvent<'_>) -> bool {
        if self.closed.get() {
            return false;
        }
        let mut modifiers = self.modifiers.get();
        modifiers.shift = input.modifiers.shift;
        modifiers.control = input.modifiers.ctrl;
        modifiers.alt = input.modifiers.alt;
        modifiers.meta = input.modifiers.logo;
        if let Some(key) = self.command_key.get()
            && matches!(input.event, ui_core::Event::KeyReleased { key: released } if *released == key)
        {
            self.command_key.set(None);
            return true;
        }
        if self.native_keyboard_focus
            && matches!(
                input.event,
                ui_core::Event::KeyPressed { .. }
                    | ui_core::Event::KeyRepeated { .. }
                    | ui_core::Event::KeyReleased { .. }
                    | ui_core::Event::Text(_)
                    | ui_core::Event::Ime(_)
            )
        {
            self.modifiers.set(modifiers);
            return false;
        }
        if let Some((key, edit)) = Self::command_for_key(input.event, input.modifiers) {
            if self.native_keyboard_focus {
                return false;
            }
            self.command_key.set(Some(key));
            match edit {
                Some(edit) => {
                    self.report(self.view.input(WebViewInput::Edit(edit)));
                }
                None if self.clipboard => {
                    self.paste_requested.set(true);
                }
                None => {
                    self.report(self.view.input(WebViewInput::Edit(WebViewEdit::Paste)));
                }
            }
            return true;
        }
        if let Some(local) = input.local {
            self.pointer.set(local);
        }
        if matches!(
            input.event,
            ui_core::Event::PointerPressed {
                button: ui_core::PointerButton::Primary,
                ..
            }
        ) {
            self.ime_caret.set(None);
        }
        let point = self.pointer.get();
        let event = match input.event {
            ui_core::Event::PointerMoved { .. } | ui_core::Event::PointerLeft => {
                let leave = matches!(input.event, ui_core::Event::PointerLeft);
                self.pointer_inside.set(!leave);
                if leave {
                    *self.cursor.borrow_mut() = None;
                }
                WebViewInput::PointerMove {
                    x: point.x,
                    y: point.y,
                    leave,
                    modifiers,
                }
            }
            ui_core::Event::PointerPressed { button, .. }
            | ui_core::Event::PointerReleased { button, .. } => {
                let pressed = matches!(input.event, ui_core::Event::PointerPressed { .. });
                self.pointer_inside.set(true);
                match button {
                    ui_core::PointerButton::Primary => modifiers.left_button = pressed,
                    ui_core::PointerButton::Secondary => modifiers.right_button = pressed,
                    ui_core::PointerButton::Middle => modifiers.middle_button = pressed,
                }
                WebViewInput::PointerButton {
                    x: point.x,
                    y: point.y,
                    button: Self::button(*button),
                    pressed,
                    clicks: input.clicks.clamp(1, 3) as u8,
                    modifiers,
                }
            }
            ui_core::Event::PointerCancelled => {
                *self.cursor.borrow_mut() = None;
                modifiers.left_button = false;
                modifiers.middle_button = false;
                modifiers.right_button = false;
                WebViewInput::PointerCancelled
            }
            ui_core::Event::Scroll {
                delta,
                input: scroll,
                ..
            } => WebViewInput::Scroll {
                x: point.x,
                y: point.y,
                delta_x: delta.x,
                delta_y: delta.y,
                scroll: *scroll,
                modifiers,
            },
            ui_core::Event::KeyPressed { key }
            | ui_core::Event::KeyRepeated { key }
            | ui_core::Event::KeyReleased { key } => WebViewInput::Key {
                key: *key,
                pressed: !matches!(input.event, ui_core::Event::KeyReleased { .. }),
                modifiers,
            },
            ui_core::Event::Text(text) => WebViewInput::Text(text.clone()),
            ui_core::Event::Ime(update) => WebViewInput::Ime(update.clone()),
            ui_core::Event::Modifiers(_) => {
                self.modifiers.set(modifiers);
                return false;
            }
            _ => return false,
        };
        self.modifiers.set(modifiers);
        self.report(self.view.input(event));
        true
    }

    fn focus(&self, focused: bool) {
        if !self.closed.get() {
            if focused {
                self.native_focused.set(true);
            } else {
                self.revoke();
                self.page_focused.set(false);
            }
            self.report(self.view.set_focus(focused));
        }
    }

    fn viewport(&self, rect: ui_core::Rect, scale: f32, visible: bool) {
        if self.closed.get() {
            return;
        }
        let visible = visible && rect.size.w > 0.0 && rect.size.h > 0.0;
        if self.visible.replace(Some(visible)) != Some(visible) {
            self.report(self.view.set_visible(visible));
        }
        if !visible {
            self.pointer_locked.set(false);
            self.pointer_inside.set(false);
            *self.cursor.borrow_mut() = None;
            self.ime_caret.set(None);
            *self.ime_surrounding.borrow_mut() = None;
            self.clipboard_writes.borrow_mut().clear();
            return;
        }
        let size = WebViewViewport {
            x: rect.min_x(),
            y: rect.min_y(),
            width: rect.size.w.ceil() as u32,
            height: rect.size.h.ceil() as u32,
            scale,
        };
        if self.size.get() != Some(size) && self.report(self.view.resize(size)) {
            self.size.set(Some(size));
        }
    }

    fn set_accelerator_chords(&self, chords: &[ui_core::input::shortcut::KeyChord]) {
        if self.native_keyboard_focus
            && let Err(error) = self.view.set_accelerator_chords(chords)
        {
            log::warn!("webview {:?}: set accelerators: {error}", self.view.id());
        }
    }

    fn take_focus_request(&self) -> Option<EmbeddedFocusRequest> {
        self.focus_request.take().map(|next| {
            if next {
                EmbeddedFocusRequest::Next
            } else {
                EmbeddedFocusRequest::Previous
            }
        })
    }

    fn ime(&self) -> Option<EmbeddedIme> {
        if !self.accepts_page_state() {
            return None;
        }
        let cursor = self.ime_caret.get().map_or_else(
            || {
                let point = self.pointer.get();
                ui_core::Rect::new(point.x, point.y, 1.0, 20.0)
            },
            |caret| ui_core::Rect::new(caret.x, caret.y, caret.width, caret.height),
        );
        Some(EmbeddedIme {
            cursor,
            purpose: self.ime_purpose.get(),
            surrounding: self.ime_surrounding.borrow().clone(),
        })
    }

    fn cursor(&self) -> Option<ui_core::CursorShape> {
        if self.closed.get() {
            return None;
        }
        match self.cursor.borrow().as_ref() {
            Some(WebViewCursor::Shape(shape)) => Some(*shape),
            Some(WebViewCursor::Hidden | WebViewCursor::Custom(_)) | None => None,
        }
    }

    fn cursor_icon(&self) -> Option<ui_core::CursorIcon> {
        if self.closed.get() {
            return None;
        }
        self.cursor.borrow().as_ref().map(|cursor| match cursor {
            WebViewCursor::Shape(shape) => ui_core::CursorIcon::Shape(*shape),
            WebViewCursor::Hidden => ui_core::CursorIcon::Hidden,
            WebViewCursor::Custom(image) => ui_core::CursorIcon::Custom(ui_core::CursorImage {
                width: image.width,
                height: image.height,
                hotspot_x: image.hotspot_x,
                hotspot_y: image.hotspot_y,
                scale: image.scale,
                rgba: image.rgba.clone(),
            }),
        })
    }

    fn take_paste_request(&self) -> bool {
        self.paste_requested.replace(false)
    }

    fn paste(&self, text: String) -> bool {
        if !self.accepts_native_page_input() {
            return false;
        }
        self.report(self.view.input(WebViewInput::Paste(text)))
    }

    fn take_clipboard_write(&self) -> Option<ClipboardContent> {
        self.clipboard_writes.borrow_mut().pop_front()
    }

    fn take_drag_request(&self) -> Option<ui_core::input::embedded::EmbeddedDrag> {
        let (serial, request) = self.drag_request.borrow_mut().take()?;
        self.drag_finished.borrow_mut().replace((serial, None));
        let image = request.image.map(|image| ui_core::CursorImage {
            width: image.width,
            height: image.height,
            hotspot_x: image.hotspot_x,
            hotspot_y: image.hotspot_y,
            scale: image.scale,
            rgba: image.rgba,
        });
        Some(ui_core::input::embedded::EmbeddedDrag {
            request: serial,
            data: request.data,
            origin: request.origin,
            image,
        })
    }

    fn drag_finished(&self, request: u64, effect: Option<ui_core::DropEffect>) {
        let mut pending = self.drag_finished.borrow_mut();
        let fulfilled = pending
            .as_ref()
            .is_some_and(|pending| pending.0 == request && pending.1.is_some());
        if !fulfilled {
            *pending = Some((request, effect));
        }
    }

    fn drag(&self, event: ui_core::input::embedded::EmbeddedDragEvent<'_>) -> bool {
        use ui_core::input::embedded::EmbeddedDragPhase;
        let input = match event.phase {
            EmbeddedDragPhase::Entered => WebViewInput::DragEnter {
                x: event.local.x,
                y: event.local.y,
                types: event.types.to_vec(),
                effect: event.effect,
            },
            EmbeddedDragPhase::Updated => WebViewInput::DragOver {
                x: event.local.x,
                y: event.local.y,
                effect: event.effect,
            },
            EmbeddedDragPhase::Left => WebViewInput::DragLeave,
            EmbeddedDragPhase::Dropped => {
                let Some(data) = event.data else {
                    return false;
                };
                WebViewInput::Drop {
                    x: event.local.x,
                    y: event.local.y,
                    data: data.clone(),
                    effect: event.effect,
                }
            }
        };
        if matches!(event.phase, EmbeddedDragPhase::Entered) {
            self.pointer.set(event.local);
            if let Err(error) = self.view.set_focus(true) {
                log::warn!("webview {:?}: drag enter focus: {error}", self.view.id());
            }
        }
        self.report(self.view.input(input))
    }
}

struct Subscription(Rc<Bridge>);

pub(crate) struct Bridge {
    view: Rc<dyn WebView>,
    state: Rc<BridgeState>,
    owner_handle: Cell<bool>,
}

impl std::ops::Deref for Bridge {
    type Target = BridgeState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if self.owner_handle.replace(false) {
            self.close();
        }
    }
}

impl Bridge {
    fn answer_pending_drag(&self) -> bool {
        let Some((serial, effect)) = self.drag_finished.borrow_mut().take() else {
            return false;
        };
        let response = WebViewResponse {
            request: WebViewRequestId {
                view: self.view.id(),
                serial,
            },
            result: WebViewResponseResult::Drag(effect),
        };
        if let Err(error) = self.view.respond(response) {
            log::warn!("webview drag response: {error}");
        }
        true
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Component for WebViewElement {
    fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
        let identity = Rc::as_ptr(&self.bridge.view) as *const () as usize;
        View::from(BrowserMount {
            bridge: Rc::clone(&self.bridge),
            on_event: self.on_event.clone(),
        })
        .key(identity)
    }
}

#[derive(Clone, PartialEq, ui_core::Component)]
struct BrowserMount {
    bridge: Rc<Bridge>,
    #[ui(events)]
    on_event: EventHandler<WebViewEvent>,
}

impl Component for BrowserMount {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let bridge = cx.state("webview-bridge", || self.bridge.clone()).get();
        let _ = cx
            .use_signal(ui_core::Id::str("webview-engine-wake"), || 0_u64)
            .get();
        let pixels = cx.state("webview-pixels", || None::<ImageEntry>);
        let visual = cx.state("webview-visual", || {
            None::<(ui_core::ExternalVisualId, Rc<dyn WebViewSurface>)>
        });
        let image = ui_core::Id::of(("webview-image", cx.scope())).as_u64();
        let mut node = Div::new()
            .class("ui-webview")
            .focusability(ui_core::Focusability::Sequential)
            .embedded_input(EmbeddedTarget(bridge));
        if let Some(frame) = pixels.get() {
            cx.register_image(frame);
            node = node.background_image(image, ui_core::tree::ImageFit::Fill);
        }
        if let Some((id, _)) = visual.get() {
            node = node.external_visual(id);
        }
        node
    }

    fn on_mount(&self, cx: &mut Cx<'_>) {
        let pixels = cx.state("webview-pixels", || None::<ImageEntry>);
        let visual = cx.state("webview-visual", || {
            None::<(ui_core::ExternalVisualId, Rc<dyn WebViewSurface>)>
        });
        let image = ui_core::Id::of(("webview-image", cx.scope())).as_u64();
        let bridge = cx.state("webview-bridge", || self.bridge.clone()).get();
        let engine_wake = cx.use_signal(ui_core::Id::str("webview-engine-wake"), || 0_u64);
        let on_event = self.on_event.clone();
        let subscription = Subscription(bridge.clone());
        let task = cx.tasks().spawn(async move {
            let _subscription = subscription;
            loop {
                let ready = std::future::poll_fn(|context| bridge.view.poll_update(context)).await;
                if let Err(error) = ready {
                    if error != WebViewError::Closed {
                        log::warn!("webview update: {error}");
                    }
                    break;
                }
                let frame = bridge.view.take_frame();
                if let Some(frame) = frame {
                    match frame {
                        WebViewFrame::Pixels(frame) => {
                            visual.set(None);
                            pixels.set(Some(frame.image(image)));
                        }
                        WebViewFrame::Texture(surface) => {
                            visual.set(None);
                            let Some(entry) = surface.image(image) else {
                                on_event.emit(WebViewEvent::ProcessFailed(
                                    WebViewError::Unsupported.to_string(),
                                ));
                                bridge.close();
                                break;
                            };
                            pixels.set(Some(entry));
                        }
                        WebViewFrame::Visual(surface) => {
                            let Some(id) = surface.visual() else {
                                on_event.emit(WebViewEvent::ProcessFailed(
                                    WebViewError::Unsupported.to_string(),
                                ));
                                bridge.close();
                                break;
                            };
                            pixels.set(None);
                            visual.set(Some((id, surface)));
                        }
                    }
                }
                let mut closed = false;
                for event in bridge.view.take_events() {
                    closed |= matches!(event, WebViewEvent::Closed);
                    match &event {
                        WebViewEvent::FocusMoveRequested { next } => {
                            bridge.focus_request.set(Some(*next));
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::ImeCaretChanged { rect } => {
                            if !bridge.accepts_page_state() {
                                continue;
                            }
                            bridge.ime_caret.set(*rect);
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::PageFocusChanged { focused } => {
                            if *focused
                                && (!bridge.native_focused.get()
                                    || bridge.visible.get() == Some(false))
                            {
                                continue;
                            }
                            bridge.page_focused.set(*focused);
                            if !focused {
                                bridge.ime_caret.set(None);
                                *bridge.ime_surrounding.borrow_mut() = None;
                                bridge.clipboard_writes.borrow_mut().clear();
                            }
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::ImePurposeChanged { purpose } => {
                            if !bridge.accepts_page_state() {
                                continue;
                            }
                            bridge.ime_purpose.set(*purpose);
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::ImeSurroundingChanged { surrounding } => {
                            if !bridge.accepts_page_state() {
                                continue;
                            }
                            *bridge.ime_surrounding.borrow_mut() = surrounding.clone();
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::PointerLockChanged { locked } => {
                            if *locked && !bridge.accepts_native_page_input() {
                                continue;
                            }
                            bridge.pointer_locked.set(*locked);
                            if *locked {
                                *bridge.cursor.borrow_mut() = None;
                            }
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::CursorChanged { shape } => {
                            if !bridge.pointer_locked.get()
                                && bridge.pointer_inside.get()
                                && !bridge.closed.get()
                                && bridge.visible.get() != Some(false)
                            {
                                *bridge.cursor.borrow_mut() = Some(WebViewCursor::Shape(*shape));
                                engine_wake.set(engine_wake.get().wrapping_add(1));
                            }
                        }
                        WebViewEvent::PageCursorChanged { cursor } => {
                            if !bridge.pointer_locked.get()
                                && bridge.pointer_inside.get()
                                && !bridge.closed.get()
                                && bridge.visible.get() != Some(false)
                            {
                                *bridge.cursor.borrow_mut() = Some(cursor.clone());
                                engine_wake.set(engine_wake.get().wrapping_add(1));
                            }
                        }
                        WebViewEvent::ClipboardWrite(content) => {
                            if !bridge.accepts_native_page_input()
                                || bridge.closed.get()
                                || bridge.visible.get() == Some(false)
                            {
                                continue;
                            }
                            bridge
                                .clipboard_writes
                                .borrow_mut()
                                .push_back(content.clone());
                            engine_wake.set(engine_wake.get().wrapping_add(1));
                        }
                        WebViewEvent::Requested { request, body } => {
                            if let WebViewRequest::Drag(drag) = body.clone() {
                                bridge
                                    .drag_request
                                    .borrow_mut()
                                    .replace((request.serial, drag));
                                bridge
                                    .drag_finished
                                    .borrow_mut()
                                    .replace((request.serial, None));
                                engine_wake.set(engine_wake.get().wrapping_add(1));
                            }
                        }
                        _ => {}
                    }
                    on_event.emit(event);
                }
                bridge.answer_pending_drag();
                if closed {
                    pixels.set(None);
                    visual.set(None);
                    bridge.closed.set(true);
                    bridge.revoke();
                    break;
                }
            }
        });
        let bridge = cx.state("webview-bridge", || self.bridge.clone()).get();
        match task {
            Ok(task) => *bridge.task.borrow_mut() = Some(task),
            Err(error) => {
                log::warn!("webview task unavailable: {error}");
                bridge.close();
            }
        }
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        let bridge = cx.state("webview-bridge", || self.bridge.clone()).get();
        if let Some(task) = bridge.task.borrow_mut().take() {
            task.cancel();
        }
        bridge.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};
    use ui_core::ParentElement;
    use ui_core::reactive::signal::SignalStore;
    use ui_platform::{surface::SurfaceHost, template_frame::TemplateFrame};

    struct Browser {
        clipboard: bool,
        sizes: RefCell<Vec<WebViewViewport>>,
        visible: RefCell<Vec<bool>>,
        closed: Cell<usize>,
        frame: RefCell<Option<WebViewFrame>>,
        events: RefCell<Vec<WebViewEvent>>,
        inputs: RefCell<Vec<WebViewInput>>,
        focus: RefCell<Vec<bool>>,
        waiter: RefCell<Option<Waker>>,
    }

    impl Default for Browser {
        fn default() -> Self {
            Self {
                clipboard: true,
                sizes: RefCell::new(Vec::new()),
                visible: RefCell::new(Vec::new()),
                closed: Cell::new(0),
                frame: RefCell::new(None),
                events: RefCell::new(Vec::new()),
                inputs: RefCell::new(Vec::new()),
                focus: RefCell::new(Vec::new()),
                waiter: RefCell::new(None),
            }
        }
    }

    impl Browser {
        fn publish(&self, value: u8) {
            *self.frame.borrow_mut() = Some(WebViewFrame::Pixels(WebViewPixels {
                width: 1,
                height: 1,
                rgba: Arc::new(vec![value; 4]),
            }));
            self.events.borrow_mut().push(WebViewEvent::Loading(false));
            if let Some(waiter) = self.waiter.borrow_mut().take() {
                waiter.wake();
            }
        }

        fn publish_events(&self, events: impl IntoIterator<Item = WebViewEvent>) {
            self.events.borrow_mut().extend(events);
            if let Some(waiter) = self.waiter.borrow_mut().take() {
                waiter.wake();
            }
        }
    }

    impl WebView for Browser {
        fn id(&self) -> WebViewId {
            WebViewId(1)
        }
        fn capabilities(&self) -> WebViewCapabilities {
            WebViewCapabilities {
                carrier: WebViewCarrier::Pixels,
                keyboard: Some(KeyboardCapabilities {
                    delivery: KeyboardDelivery::Forwarded,
                    named_keys: true,
                    committed_text: true,
                }),
                focus: Some(FocusCapabilities {
                    reports_page_focus: true,
                    engine_handoff: false,
                    pointer_lock: false,
                }),
                ime: Some(ImeCapabilities {
                    delivery: KeyboardDelivery::Forwarded,
                    preedit: true,
                    delete_surrounding: true,
                    surrounding_text: true,
                    purpose_and_hints: true,
                    caret_geometry: true,
                }),
                cursor: Some(CursorCapabilities {
                    named_shapes: true,
                    custom_images: false,
                    hidden: false,
                }),
                clipboard: self.clipboard.then_some(ClipboardCapabilities {
                    read_text: true,
                    write_text: true,
                    read_bytes: false,
                    write_bytes: false,
                    change_count: true,
                }),
                cookies: None,
                drag_drop: None,
                dialogs: None,
                accessibility: None,
            }
        }
        fn navigate(&self, _: &str) -> Result<(), WebViewError> {
            Ok(())
        }
        fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
            self.sizes.borrow_mut().push(viewport);
            Ok(())
        }
        fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
            self.visible.borrow_mut().push(visible);
            Ok(())
        }
        fn set_focus(&self, focused: bool) -> Result<(), WebViewError> {
            self.focus.borrow_mut().push(focused);
            Ok(())
        }
        fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
            self.inputs.borrow_mut().push(input);
            Ok(())
        }
        fn poll_update(&self, context: &mut Context<'_>) -> Poll<Result<(), WebViewError>> {
            *self.waiter.borrow_mut() = Some(context.waker().clone());
            if self.frame.borrow().is_some() || !self.events.borrow().is_empty() {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        }
        fn take_frame(&self) -> Option<WebViewFrame> {
            self.frame.borrow_mut().take()
        }
        fn take_events(&self) -> Vec<WebViewEvent> {
            self.events.take()
        }
        fn close(&self) {
            self.closed.set(self.closed.get() + 1);
        }
    }

    #[test]
    fn webview_element_owns_updates_geometry_replacement_and_unmount() {
        let mut tasks = ui_core::tasks::TaskDriver::new(|| {});
        let mut frame = TemplateFrame::new(SurfaceHost::default(), SignalStore::shared());
        frame.attach_tasks(tasks.scope());
        let browser = Rc::new(Browser::default());
        let observed = Rc::new(Cell::new(0));
        let element = WebViewElement::new(browser.clone())
            .on_event({
                let observed = observed.clone();
                move |_| observed.set(observed.get() + 1)
            })
            .width(120.0)
            .height(80.0);
        let content = || {
            Div::new()
                .width(300.0)
                .height(200.0)
                .child(element.clone())
                .into()
        };
        frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| content());
        assert_eq!(
            *browser.sizes.borrow(),
            [WebViewViewport {
                x: 0.0,
                y: 0.0,
                width: 120,
                height: 80,
                scale: 1.0
            }]
        );
        tasks.poll(16);
        assert!(
            !tasks.has_ready(),
            "drained browser waits rather than spinning"
        );
        browser.publish(17);
        assert!(tasks.has_ready(), "producer wakes the mounted subscription");
        tasks.poll(16);
        frame.build((300, 200), 1.5, 0.1, 0.1, None, |_| content());
        assert_eq!(observed.get(), 1);
        assert_eq!(
            browser.sizes.borrow().last(),
            Some(&WebViewViewport {
                x: 0.0,
                y: 0.0,
                width: 120,
                height: 80,
                scale: 1.5
            })
        );
        assert!(
            frame
                .surface()
                .resolved()
                .images
                .iter()
                .any(|image| image.pixels().is_some_and(|pixels| **pixels == vec![17; 4]))
        );
        browser.publish(29);
        tasks.poll(16);
        frame.build((300, 200), 1.5, 0.2, 0.1, None, |_| content());
        assert!(
            frame
                .surface()
                .resolved()
                .images
                .iter()
                .any(|image| image.pixels().is_some_and(|pixels| **pixels == vec![29; 4]))
        );
        assert_eq!(
            browser.sizes.borrow().len(),
            2,
            "pixel updates do not resize the browser"
        );
        let replacement = Rc::new(Browser::default());
        let next = WebViewElement::new(replacement.clone())
            .width(90.0)
            .height(60.0);
        frame.build((300, 200), 1.5, 0.3, 0.1, None, |_| {
            Div::new().child(next).into()
        });
        assert_eq!(
            browser.closed.get(),
            1,
            "replacing props retires the old browser mount"
        );
        tasks.poll(16);
        browser.publish(41);
        tasks.poll(16);
        assert_eq!(
            observed.get(),
            2,
            "retired subscription cannot deliver late events"
        );
        frame.build((300, 200), 1.5, 0.4, 0.1, None, |_| Div::new().into());
        assert_eq!(replacement.closed.get(), 1);
        tasks.poll(16);
        assert!(!tasks.has_ready());
        let window_browser = Rc::new(Browser::default());
        frame.build((300, 200), 1.5, 0.5, 0.1, None, |_| {
            WebViewElement::new(window_browser.clone())
                .width(80.0)
                .height(60.0)
                .into()
        });
        drop(frame);
        tasks.poll(16);
        assert_eq!(
            window_browser.closed.get(),
            1,
            "window teardown closes even with an external browser handle"
        );
    }

    #[test]
    fn embedded_shortcuts_deliver_edits_and_defer_paste_to_the_host_clipboard() {
        let browser = Rc::new(Browser::default());
        let element = WebViewElement::new(browser.clone())
            .width(120.0)
            .height(80.0);
        let bridge = element.bridge.clone();
        EmbeddedInput::viewport(
            &*bridge,
            ui_core::Rect::new(0.0, 0.0, 120.0, 80.0),
            1.0,
            true,
        );
        EmbeddedInput::focus(&*bridge, true);
        bridge.page_focused.set(true);
        let modifiers = ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let key = |event| EmbeddedEvent {
            event,
            local: None,
            modifiers,
            clicks: 0,
        };

        assert!(bridge.input(key(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Char('c'),
        })));
        assert!(bridge.input(key(&ui_core::Event::KeyReleased {
            key: ui_core::Key::Char('c'),
        })));
        assert!(matches!(
            browser.inputs.borrow().as_slice(),
            [WebViewInput::Edit(WebViewEdit::Copy)]
        ));

        browser.inputs.borrow_mut().clear();
        assert!(bridge.input(key(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Char('v'),
        })));
        assert!(browser.inputs.borrow().is_empty());
        assert!(bridge.take_paste_request());
        assert!(bridge.paste("clipboard".into()));
        assert!(matches!(
            browser.inputs.borrow().as_slice(),
            [WebViewInput::Paste(text)] if text == "clipboard"
        ));

        EmbeddedInput::focus(&*bridge, false);
        assert!(!bridge.paste("late".into()));
        assert_eq!(browser.inputs.borrow().len(), 1);
    }

    #[test]
    fn embedded_scroll_preserves_provider_normalization_metadata() {
        let browser = Rc::new(Browser::default());
        let bridge = WebViewElement::new(browser.clone()).bridge.clone();
        EmbeddedInput::viewport(
            &*bridge,
            ui_core::Rect::new(0.0, 0.0, 120.0, 80.0),
            1.0,
            true,
        );
        EmbeddedInput::focus(&*bridge, true);
        let position = ui_core::Point::new(12.0, 18.0);
        let scroll = ui_core::input::scroll::ScrollInput {
            source: ui_core::input::scroll::ScrollSource::Finger,
            precision: ui_core::input::scroll::ScrollPrecision::Precise,
            phase_x: ui_core::input::scroll::ScrollPhase::Updated,
            phase_y: ui_core::input::scroll::ScrollPhase::Started,
            time: Some(42),
        };
        let event = ui_core::Event::Scroll {
            pos: position,
            delta: ui_core::Point::new(3.0, 7.0),
            input: scroll,
        };
        assert!(bridge.input(EmbeddedEvent {
            event: &event,
            local: Some(position),
            modifiers: ui_core::Modifiers::default(),
            clicks: 0,
        }));
        assert!(matches!(
            browser.inputs.borrow().as_slice(),
            [WebViewInput::Scroll {
                scroll: forwarded,
                ..
            }] if *forwarded == scroll
        ));
    }

    #[test]
    fn page_input_state_is_bounded_by_native_focus_and_visibility() {
        let mut tasks = ui_core::tasks::TaskDriver::new(|| {});
        let mut frame = TemplateFrame::new(SurfaceHost::default(), SignalStore::shared());
        frame.attach_tasks(tasks.scope());
        let browser = Rc::new(Browser::default());
        let element = WebViewElement::new(browser.clone())
            .width(120.0)
            .height(80.0);
        let bridge = element.bridge.clone();
        frame.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            Div::new().child(element.clone()).into()
        });
        EmbeddedInput::focus(&*bridge, true);
        bridge.pointer_inside.set(true);
        browser.publish_events([
            WebViewEvent::PageFocusChanged { focused: true },
            WebViewEvent::ImeCaretChanged {
                rect: Some(WebViewRect {
                    x: 4.0,
                    y: 8.0,
                    width: 1.0,
                    height: 18.0,
                }),
            },
            WebViewEvent::ImePurposeChanged {
                purpose: ui_core::input::ime::ContentPurpose::Email,
            },
            WebViewEvent::ImeSurroundingChanged {
                surrounding: Some(("mail".into(), 4, 4)),
            },
            WebViewEvent::CursorChanged {
                shape: ui_core::CursorShape::Text,
            },
            WebViewEvent::ClipboardWrite(ClipboardContent::Text("copied".into())),
        ]);
        tasks.poll(16);
        let ime = bridge.ime().expect("editable page focus");
        assert_eq!(ime.purpose, ui_core::input::ime::ContentPurpose::Email);
        assert_eq!(ime.surrounding, Some(("mail".into(), 4, 4)));
        assert_eq!(bridge.cursor(), Some(ui_core::CursorShape::Text));
        assert!(matches!(
            bridge.take_clipboard_write(),
            Some(ClipboardContent::Text(text)) if text == "copied"
        ));

        EmbeddedInput::viewport(
            &*bridge,
            ui_core::Rect::new(0.0, 0.0, 120.0, 80.0),
            1.0,
            false,
        );
        assert!(
            bridge.ime().is_none(),
            "hidden pages must release IME ownership"
        );
        EmbeddedInput::viewport(
            &*bridge,
            ui_core::Rect::new(0.0, 0.0, 120.0, 80.0),
            1.0,
            true,
        );

        EmbeddedInput::focus(&*bridge, false);
        browser.publish_events([
            WebViewEvent::ImeCaretChanged {
                rect: Some(WebViewRect {
                    x: 40.0,
                    y: 8.0,
                    width: 1.0,
                    height: 18.0,
                }),
            },
            WebViewEvent::ImeSurroundingChanged {
                surrounding: Some(("late".into(), 4, 4)),
            },
            WebViewEvent::CursorChanged {
                shape: ui_core::CursorShape::PointingHand,
            },
            WebViewEvent::ClipboardWrite(ClipboardContent::Text("late".into())),
        ]);
        tasks.poll(16);
        assert!(bridge.ime().is_none());
        assert_eq!(bridge.cursor(), None);
        assert!(bridge.take_clipboard_write().is_none());

        EmbeddedInput::focus(&*bridge, true);
        browser.publish_events([WebViewEvent::ClipboardWrite(ClipboardContent::Text(
            "selection".into(),
        ))]);
        tasks.poll(16);
        assert!(
            bridge.ime().is_none(),
            "a non-editable selection does not open an IME session"
        );
        assert!(matches!(
            bridge.take_clipboard_write(),
            Some(ClipboardContent::Text(text)) if text == "selection"
        ));
    }

    #[test]
    fn a_native_clipboard_provider_keeps_paste_inside_the_browser() {
        let browser = Rc::new(Browser {
            clipboard: false,
            ..Default::default()
        });
        let element = WebViewElement::new(browser.clone())
            .width(120.0)
            .height(80.0);
        let bridge = element.bridge.clone();
        EmbeddedInput::viewport(
            &*bridge,
            ui_core::Rect::new(0.0, 0.0, 120.0, 80.0),
            1.0,
            true,
        );
        EmbeddedInput::focus(&*bridge, true);
        bridge.page_focused.set(true);
        assert!(bridge.input(EmbeddedEvent {
            event: &ui_core::Event::KeyPressed {
                key: ui_core::Key::Char('v'),
            },
            local: None,
            modifiers: ui_core::Modifiers {
                ctrl: true,
                ..Default::default()
            },
            clicks: 0,
        }));
        assert!(!bridge.take_paste_request());
        assert!(matches!(
            browser.inputs.borrow().as_slice(),
            [WebViewInput::Edit(WebViewEdit::Paste)]
        ));
    }
}
