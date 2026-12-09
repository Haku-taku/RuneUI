use super::*;
use crate::input::embedded::{EmbeddedEvent, EmbeddedFocusRequest, EmbeddedTarget};
use crate::{CursorShape, Rect};

#[derive(Clone)]
pub(super) struct Owner {
    pub node: NodeId,
    target: EmbeddedTarget,
}

pub(super) struct Capture {
    pub owner: Owner,
    buttons: u8,
}

impl Owner {
    fn live(&self, tree: &Reconciler) -> bool {
        tree.accepts_input(self.node)
            && tree.node(self.node).is_some_and(|node| {
                node.element.state.layout.has_box
                    && node.element.interaction.embedded.as_ref() == Some(&self.target)
            })
            && tree.embedded_visible(self.node)
            && crate::render::transform::template_point(tree, self.node, Point::ZERO).is_some()
    }

    fn deliver(
        &self,
        tree: &Reconciler,
        event: &Event,
        pointer: Option<Point>,
        modifiers: Modifiers,
        clicks: u32,
    ) -> bool {
        let local = pointer
            .and_then(|point| crate::render::transform::template_point(tree, self.node, point));
        self.target.0.input(EmbeddedEvent {
            event,
            local,
            modifiers,
            clicks,
        })
    }
}

impl Router {
    #[doc(hidden)]
    pub fn suspend_embedded(&mut self, tree: &Reconciler, suspended: bool) {
        self.embedded_suspended = suspended;
        if suspended {
            self.cancel_embedded(tree);
        }
        self.sync_embedded_focus(tree);
    }

    /// A foreign consumer owns its pointer stream before an ancestor can start panning.
    pub fn embedded_pointer_at(&self, tree: &Reconciler, point: Point) -> bool {
        self.embedded_capture.is_some()
            || (!self.ordinary_pointer_owned()
                && Self::embedded_at(tree, hit_test_template(tree, point)).is_some())
    }

    #[doc(hidden)]
    pub fn embedded_target_at(&self, tree: &Reconciler, point: Point) -> Option<EmbeddedTarget> {
        Self::embedded_at(tree, hit_test_template(tree, point)).map(|owner| owner.target)
    }

    /// The embedded target under `point` and its border box, without requiring capture or focus.
    #[doc(hidden)]
    pub fn embedded_viewport_at(
        &self,
        tree: &Reconciler,
        point: Point,
    ) -> Option<(EmbeddedTarget, Rect)> {
        let owner = Self::embedded_at(tree, hit_test_template(tree, point))?;
        Some((
            owner.target,
            crate::render::transform::template_unclipped_node_bounds(tree, owner.node)?,
        ))
    }

    /// The page cursor owns the pointer only over its hit region or after it captured the stream.
    pub fn embedded_cursor_at(&self, tree: &Reconciler, point: Point) -> Option<CursorShape> {
        self.embedded_cursor_icon_at(tree, point)
            .and_then(|cursor| match cursor {
                crate::CursorIcon::Shape(shape) => Some(shape),
                crate::CursorIcon::Hidden | crate::CursorIcon::Custom(_) => None,
            })
    }

    /// The full cursor request for the embedded target under `point` or a captured stream.
    pub fn embedded_cursor_icon_at(
        &self,
        tree: &Reconciler,
        point: Point,
    ) -> Option<crate::CursorIcon> {
        let owner = self
            .embedded_capture
            .as_ref()
            .map(|capture| capture.owner.clone())
            .or_else(|| Self::embedded_at(tree, hit_test_template(tree, point)))?;
        owner.target.0.cursor_icon()
    }

    /// The focused page, if one currently owns keyboard input.
    pub fn focused_embedded_target(&self) -> Option<EmbeddedTarget> {
        self.embedded_focus
            .as_ref()
            .map(|owner| owner.target.clone())
    }

    #[doc(hidden)]
    pub fn embedded_viewport(&self, tree: &Reconciler, target: &EmbeddedTarget) -> Option<Rect> {
        let owner = self
            .embedded_capture
            .as_ref()
            .map(|capture| &capture.owner)
            .or(self.embedded_focus.as_ref())
            .filter(|owner| &owner.target == target)?;
        Some(crate::render::transform::template_unclipped_node_bounds(
            tree, owner.node,
        )?)
    }

    fn ordinary_pointer_owned(&self) -> bool {
        self.pressed.is_some()
            || self.secondary_press.is_some()
            || self.middle_press.is_some()
            || self.drag.state().owner().is_some()
            || self.selecting.is_some()
    }

    fn embedded_at(tree: &Reconciler, node: Option<NodeId>) -> Option<Owner> {
        let mut current = node;
        while let Some(id) = current {
            let node = tree.node(id)?;
            if let Some(target) = &node.element.interaction.embedded {
                return Some(Owner {
                    node: id,
                    target: target.clone(),
                })
                .filter(|owner| owner.live(tree));
            }
            current = node.parent;
        }
        None
    }

    pub(super) fn sync_embedded_focus(&mut self, tree: &Reconciler) {
        let next = if !self.embedded_suspended && self.native_focused != Some(false) {
            Self::embedded_at(tree, self.focused).filter(|owner| owner.live(tree))
        } else {
            None
        };
        let same = self
            .embedded_focus
            .as_ref()
            .zip(next.as_ref())
            .is_some_and(|(old, new)| old.node == new.node && old.target == new.target);
        if same {
            return;
        }
        if let Some(old) = self.embedded_focus.take() {
            old.target.0.focus(false);
        }
        if let Some(next) = &next {
            next.target.0.focus(true);
        }
        self.embedded_focus = next;
        if let Some(owner) = &self.embedded_focus {
            owner
                .target
                .0
                .set_accelerator_chords(&self.shortcut_chords(tree));
        }
    }

    pub(super) fn settle_embedded(&mut self, tree: &Reconciler) {
        if self
            .embedded_capture
            .as_ref()
            .is_some_and(|capture| !capture.owner.live(tree))
        {
            self.cancel_embedded(tree);
        }
        if self
            .embedded_hover
            .as_ref()
            .is_some_and(|owner| !owner.live(tree))
            && let Some(owner) = self.embedded_hover.take()
        {
            owner.deliver(tree, &Event::PointerLeft, self.pointer, self.modifiers, 0);
        }
        if !self.embedded_suspended
            && self.native_focused != Some(false)
            && let Some(owner) = self
                .embedded_focus
                .as_ref()
                .filter(|owner| owner.live(tree))
            && let Some(request) = owner.target.0.take_focus_request()
        {
            self.focus_step(tree, request == EmbeddedFocusRequest::Next);
        }
        self.sync_embedded_focus(tree);
    }

    fn cancel_embedded(&mut self, tree: &Reconciler) {
        if let Some(capture) = self.embedded_capture.take() {
            self.reset_clicks();
            capture.owner.deliver(
                tree,
                &Event::PointerCancelled,
                self.pointer,
                self.modifiers,
                0,
            );
        }
    }

    pub(super) fn route_embedded(
        &mut self,
        tree: &Reconciler,
        event: &Event,
        now: f64,
    ) -> Option<bool> {
        if self.embedded_capture.is_none()
            && self.ordinary_pointer_owned()
            && matches!(
                event,
                Event::PointerMoved { .. }
                    | Event::PointerPressed { .. }
                    | Event::PointerReleased { .. }
            )
        {
            return None;
        }
        match event {
            Event::Focused(focused) => {
                self.native_focused = Some(*focused);
                if !focused {
                    self.cancel_embedded(tree);
                    self.embedded_shortcuts.clear();
                }
                self.sync_embedded_focus(tree);
                None
            }
            Event::PointerCancelled => {
                self.cancel_embedded(tree);
                None
            }
            Event::PointerMoved { pos } => {
                let hit = hit_test_template(tree, *pos);
                let hovered = Self::embedded_at(tree, hit);
                let same = self
                    .embedded_hover
                    .as_ref()
                    .zip(hovered.as_ref())
                    .is_some_and(|(old, new)| old.node == new.node && old.target == new.target);
                if !same && let Some(old) = self.embedded_hover.take() {
                    old.deliver(tree, &Event::PointerLeft, Some(*pos), self.modifiers, 0);
                }
                self.embedded_hover = hovered.clone();
                let owner = self
                    .embedded_capture
                    .as_ref()
                    .map(|capture| capture.owner.clone())
                    .or(hovered)?;
                self.pointer = Some(*pos);
                self.hovered = hit;
                self.track_click(tree, event, now);
                Some(owner.deliver(tree, event, Some(*pos), self.modifiers, 0))
            }
            Event::PointerLeft => {
                if let Some(owner) = self.embedded_hover.take() {
                    owner.deliver(tree, event, self.pointer, self.modifiers, 0);
                }
                None
            }
            Event::PointerPressed { pos, button } => {
                let hit = hit_test_template(tree, *pos);
                let owner = self
                    .embedded_capture
                    .as_ref()
                    .map(|capture| capture.owner.clone())
                    .or_else(|| Self::embedded_at(tree, hit))?;
                self.pointer = Some(*pos);
                self.hovered = hit;
                if tree.dismiss_top_popup_on_outside_press(hit) {
                    return Some(true);
                }
                self.track_click(tree, event, now);
                let clicks =
                    self.click_presses[button_index(*button)].map_or(1, |press| press.click.count);
                self.request_focus(tree, Some(owner.node), false);
                self.sync_embedded_focus(tree);
                let bit = 1 << button_index(*button);
                match &mut self.embedded_capture {
                    Some(capture) => capture.buttons |= bit,
                    None => {
                        self.embedded_capture = Some(Capture {
                            owner: owner.clone(),
                            buttons: bit,
                        })
                    }
                }
                Some(owner.deliver(tree, event, Some(*pos), self.modifiers, clicks.max(1)))
            }
            Event::PointerReleased { pos, button } => {
                let capture = self.embedded_capture.as_mut()?;
                let bit = 1 << button_index(*button);
                if capture.buttons & bit == 0 {
                    return Some(false);
                }
                capture.buttons &= !bit;
                let owner = capture.owner.clone();
                if capture.buttons == 0 {
                    self.embedded_capture = None;
                }
                self.pointer = Some(*pos);
                let clicks = self.track_click(tree, event, now);
                Some(owner.deliver(tree, event, Some(*pos), self.modifiers, clicks.max(1)))
            }
            Event::Scroll { pos, .. } => {
                let owner = Self::embedded_at(tree, hit_test_template(tree, *pos))?;
                Some(owner.deliver(tree, event, Some(*pos), self.modifiers, 0))
            }
            Event::Modifiers(modifiers) => {
                self.modifiers = *modifiers;
                if let Some(owner) = &self.embedded_focus {
                    owner.deliver(tree, event, self.pointer, self.modifiers, 0);
                }
                None
            }
            Event::KeyPressed { key } | Event::KeyRepeated { key } => {
                let owner = self.embedded_focus.clone()?;
                if *key == Key::Tab {
                    if tree.input_menu().is_some() {
                        return None;
                    }
                } else if self.route_shortcut(tree, event, *key) {
                    if !self.embedded_shortcuts.contains(key) {
                        self.embedded_shortcuts.push(*key);
                    }
                    return Some(true);
                }
                if owner.deliver(tree, event, None, self.modifiers, 0) {
                    self.command_result = CommandResult::Handled;
                    Some(true)
                } else {
                    None
                }
            }
            Event::KeyReleased { key } if self.embedded_shortcuts.contains(key) => {
                self.embedded_shortcuts.retain(|held| held != key);
                Some(true)
            }
            Event::KeyReleased { .. } | Event::Text(_) | Event::Ime(_) => {
                let owner = self.embedded_focus.as_ref()?;
                Some(owner.deliver(tree, event, None, self.modifiers, 0))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::embedded::{EmbeddedFocusRequest, EmbeddedInput};
    use crate::input::shortcut::KeyChord;
    use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
    use crate::layout::{Constraints, LayoutEngine, SizeClass};
    use crate::render::transform::{TransformList, TransformOperation};
    use crate::{AnimStore, Cx, Div, Focusability, Interactive, ParentElement, Styled, View};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Default)]
    struct Consumer {
        events: RefCell<Vec<(Event, Option<Point>)>>,
        focus: RefCell<Vec<bool>>,
        consume: Cell<bool>,
        focus_request: Cell<Option<EmbeddedFocusRequest>>,
    }

    impl EmbeddedInput for Consumer {
        fn input(&self, input: EmbeddedEvent<'_>) -> bool {
            self.events
                .borrow_mut()
                .push((input.event.clone(), input.local));
            self.consume.get()
        }
        fn focus(&self, focused: bool) {
            self.focus.borrow_mut().push(focused);
        }
        fn viewport(&self, _: crate::Rect, _: f32, _: bool) {}
        fn take_focus_request(&self) -> Option<EmbeddedFocusRequest> {
            self.focus_request.take()
        }
    }

    #[test]
    fn embedded_routing_preserves_transformed_capture_and_revokes_stale_owners() {
        let consumer = Rc::new(Consumer::default());
        consumer.consume.set(true);
        let shortcuts = Rc::new(Cell::new(0));
        let target = EmbeddedTarget(consumer.clone());
        let mut tree = Reconciler::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let root: View = Div::new()
            .size(SizeClass::fixed(400.0, 300.0))
            .window_shortcut(KeyChord::new(Key::Char('k'), control), ShortcutId("host"))
            .on(EventKind::Shortcut, {
                let shortcuts = shortcuts.clone();
                move |_| shortcuts.set(shortcuts.get() + 1)
            })
            .child(
                Div::new()
                    .size(SizeClass::fixed(100.0, 80.0))
                    .focusability(Focusability::Sequential)
                    .transform(TransformList::new([TransformOperation::Translate {
                        x: crate::Len::Px(30.0),
                        y: crate::Len::Px(20.0),
                    }]))
                    .embedded_input(target),
            )
            .child(
                Div::new()
                    .size(SizeClass::fixed(50.0, 40.0))
                    .focusability(Focusability::Sequential),
            )
            .into();
        tree.render(root, &mut cx);
        let root = tree.root().unwrap();
        BuiltinLayout::new(MonospaceMeasure::default()).solve(
            &mut tree,
            root,
            Constraints::tight(crate::Size::new(400.0, 300.0)),
        );
        let press = |button| Event::PointerPressed {
            pos: Point::new(40.0, 30.0),
            button,
        };
        let mut router = Router::new();
        router.handle(&tree, &press(PointerButton::Primary), 1.0);
        assert_eq!(consumer.events.borrow()[0].1, Some(Point::new(10.0, 10.0)));
        assert_eq!(*consumer.focus.borrow(), [true]);
        let owner = router.captured().unwrap();
        router.handle(&tree, &press(PointerButton::Secondary), 1.1);
        let outside = Point::new(300.0, 250.0);
        router.handle(&tree, &Event::PointerMoved { pos: outside }, 1.2);
        router.handle(
            &tree,
            &Event::PointerReleased {
                pos: outside,
                button: PointerButton::Primary,
            },
            1.3,
        );
        assert_eq!(
            router.captured(),
            Some(owner),
            "secondary button retains capture"
        );
        router.handle(
            &tree,
            &Event::PointerReleased {
                pos: outside,
                button: PointerButton::Secondary,
            },
            1.4,
        );
        assert_eq!(router.captured(), None);
        assert_eq!(
            consumer.events.borrow().last().unwrap().1,
            Some(Point::new(270.0, 230.0))
        );
        router.handle(&tree, &Event::Modifiers(control), 1.5);
        let before = consumer.events.borrow().len();
        router.handle(
            &tree,
            &Event::KeyPressed {
                key: Key::Char('k'),
            },
            1.6,
        );
        router.handle(
            &tree,
            &Event::KeyReleased {
                key: Key::Char('k'),
            },
            1.7,
        );
        assert_eq!(shortcuts.get(), 1);
        assert_eq!(
            consumer.events.borrow().len(),
            before,
            "host shortcut owns both key edges"
        );
        router.handle(&tree, &Event::Modifiers(Modifiers::NONE), 1.8);
        router.handle(&tree, &Event::Text("page".into()), 1.9);
        assert!(matches!(
            consumer.events.borrow().last().unwrap().0,
            Event::Text(_)
        ));
        router.handle(
            &tree,
            &Event::Ime(crate::input::ime::ImeUpdate {
                commit: Some("中".into()),
                ..Default::default()
            }),
            1.95,
        );
        assert!(matches!(
            consumer.events.borrow().last().unwrap().0,
            Event::Ime(_)
        ));
        consumer.consume.set(false);
        router.handle(&tree, &Event::KeyPressed { key: Key::Tab }, 2.0);
        assert_ne!(
            router.focused(),
            Some(owner),
            "declined Tab falls through to engine focus navigation"
        );
        assert_eq!(*consumer.focus.borrow(), [true, false]);
        consumer.consume.set(true);
        router.handle(&tree, &press(PointerButton::Primary), 2.02);
        consumer.focus_request.set(Some(EmbeddedFocusRequest::Next));
        router.settle_interactions(&tree, 2.03);
        assert_ne!(
            router.focused(),
            Some(owner),
            "an asynchronous next request leaves the browser"
        );
        assert_eq!(consumer.focus.borrow().last(), Some(&false));
        router.handle(&tree, &press(PointerButton::Primary), 2.04);
        consumer
            .focus_request
            .set(Some(EmbeddedFocusRequest::Previous));
        router.settle_interactions(&tree, 2.05);
        assert_ne!(
            router.focused(),
            Some(owner),
            "an asynchronous previous request leaves the browser"
        );
        assert_eq!(consumer.focus.borrow().last(), Some(&false));
        consumer.consume.set(true);
        router.handle(&tree, &press(PointerButton::Primary), 2.1);
        router.handle(&tree, &Event::Focused(false), 2.2);
        assert_eq!(router.captured(), None);
        assert!(
            consumer
                .events
                .borrow()
                .iter()
                .any(|(event, _)| matches!(event, Event::PointerCancelled))
        );
        assert_eq!(consumer.focus.borrow().last(), Some(&false));
        router.handle(&tree, &Event::Focused(true), 2.3);
        router.handle(&tree, &press(PointerButton::Primary), 2.4);
        tree.node_mut(root).unwrap().element.paint.hidden = true;
        router.settle_interactions(&tree, 2.5);
        assert_eq!(
            router.captured(),
            None,
            "hidden ancestors revoke a captured stream"
        );
        assert_eq!(consumer.focus.borrow().last(), Some(&false));
        tree.node_mut(root).unwrap().element.paint.hidden = false;
        router.handle(&tree, &press(PointerButton::Primary), 2.6);
        let replacement = Rc::new(Consumer::default());
        tree.node_mut(owner).unwrap().element.interaction.embedded =
            Some(EmbeddedTarget(replacement.clone()));
        router.settle_interactions(&tree, 2.7);
        assert_eq!(
            router.captured(),
            None,
            "reusing the node does not transfer capture"
        );
        assert!(matches!(
            consumer.events.borrow().last().unwrap().0,
            Event::PointerCancelled | Event::PointerLeft
        ));
        assert_eq!(*replacement.focus.borrow(), [true]);
    }
}
