//! Two persistent panes separated by one keyboard-operable resize handle.

use ui_core::EventHandler;
use ui_core::input::event::{
    Activation, ActivationOrigin, SemanticOrientation, SemanticRange, Semantics,
};
use ui_core::input::handlers::{DragPhase, EventKind};
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::tree::slot::SlotName;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, ElementRef, Id, Identity, Interactive, Key, Modifiers,
    NodeElement, ParentElement, Point, RootAttributes, Sense, Signal, View,
};
use ui_css::InlineStyle;
use ui_platform::CssViewExt;

use super::{ValueBinding, ValueRequest, custom_property};

/// A two-pane layout. The owner supplies the primary pane's fraction in `0..=1`.
///
/// Ordinary children form the primary pane; [`Self::SECONDARY`] supplies the other.
/// The container supplies a finite width and height. Each pane owns its scrolling.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct SplitView {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    name: String,
    #[ui(events)]
    fraction: ValueBinding<f32>,
    vertical: bool,
    minimum: f32,
    maximum: f32,
    step: f32,
    disabled: bool,
    read_only: bool,
}

impl SplitView {
    pub const SECONDARY: SlotName = SlotName::new("secondary");

    /// Side-by-side panes with a caller-localized primary pane name.
    pub fn bound(name: impl Into<String>, fraction: Signal<f32>) -> Self {
        Self::with_binding(name.into(), ValueBinding::Bound(fraction))
    }

    /// The owner may accept or reject each resize proposal.
    pub fn controlled(
        name: impl Into<String>,
        fraction: f32,
        request: impl Fn(ValueRequest<f32>) + 'static,
    ) -> Self {
        Self::with_binding(
            name.into(),
            ValueBinding::Controlled {
                value: fraction,
                request: EventHandler::new(request),
            },
        )
    }

    fn with_binding(name: String, fraction: ValueBinding<f32>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            name,
            fraction,
            vertical: false,
            minimum: 0.1,
            maximum: 0.9,
            step: 0.01,
            disabled: false,
            read_only: false,
        }
    }

    /// Stack the primary pane above the secondary pane.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Fractional bounds, normalized to `0..=1`; reversed bounds are exchanged.
    pub fn range(mut self, minimum: f32, maximum: f32) -> Self {
        if minimum.is_finite() && maximum.is_finite() {
            self.minimum = minimum.min(maximum).clamp(0.0, 1.0);
            self.maximum = minimum.max(maximum).clamp(0.0, 1.0);
        } else {
            log::warn!("SplitView ignored non-finite bounds");
        }
        self
    }

    /// Fraction moved by one arrow key. The default is one percent.
    pub fn step(mut self, step: f32) -> Self {
        if step.is_finite() && step > 0.0 {
            self.step = step.min(1.0);
        } else {
            log::warn!("SplitView ignored invalid keyboard step");
        }
        self
    }

    /// Disable resizing without disabling either pane's content.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Keep the separator focusable, without permitting resize gestures.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    fn normalized(&self, fraction: f32) -> f32 {
        if fraction.is_finite() {
            fraction.clamp(self.minimum, self.maximum)
        } else {
            self.minimum
        }
    }
}

impl Component for SplitView {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let fraction = self.normalized(self.fraction.get());
        let internal_container = cx
            .use_signal(Id::str("split/container"), ElementRef::new)
            .get();
        let container = self.root.reference().cloned().unwrap_or(internal_container);
        let separator = cx
            .use_signal(Id::str("split/separator"), ElementRef::new)
            .get();
        let primary = cx
            .use_signal(Id::str("split/primary"), ElementRef::new)
            .get();
        let secondary = cx
            .use_signal(Id::str("split/secondary"), ElementRef::new)
            .get();
        let drag = cx.use_signal(Id::str("split/drag"), || None::<SplitDrag>);
        let restore = cx.use_signal(Id::str("split/restore"), || 0.5_f32);
        if (self.disabled || self.read_only) && drag.get().is_some() {
            drag.set(None);
        }
        let mut handle = ui_core::div()
            .class("ui-split-handle")
            .role(Role::SEPARATOR)
            .bind(&separator)
            .accessible_name(self.name.clone())
            .controls(&primary)
            .sense(Sense::CLICK | Sense::FOCUSABLE)
            .disabled(self.disabled)
            .semantics(Semantics {
                orientation: Some(if self.vertical {
                    SemanticOrientation::Horizontal
                } else {
                    SemanticOrientation::Vertical
                }),
                range: Some(SemanticRange {
                    minimum: f64::from(self.minimum * 100.0),
                    maximum: f64::from(self.maximum * 100.0),
                    value: Some(f64::from(fraction * 100.0)),
                }),
                read_only: Some(self.read_only),
                ..Default::default()
            })
            .child(ui_core::div().class("ui-split-grip"));
        if self.read_only {
            handle = handle.class("read-only");
        }
        if !self.disabled && !self.read_only {
            let (decrease, increase) = if self.vertical {
                (Key::Up, Key::Down)
            } else {
                (Key::Left, Key::Right)
            };
            for (key, command) in [
                (decrease, "split.decrease"),
                (increase, "split.increase"),
                (Key::Home, "split.minimum"),
                (Key::End, "split.maximum"),
                (Key::Enter, "split.restore"),
            ] {
                handle = handle.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
            }
            let binding = self.fraction.clone();
            let minimum = self.minimum;
            let maximum = self.maximum;
            let step = self.step;
            handle = handle.on(EventKind::Shortcut, move |event| {
                let command = event.shortcut.map(|shortcut| shortcut.0);
                if !matches!(
                    command,
                    Some(
                        "split.decrease"
                            | "split.increase"
                            | "split.minimum"
                            | "split.maximum"
                            | "split.restore"
                    )
                ) {
                    return;
                }
                if command == Some("split.restore")
                    && matches!(event.event, ui_core::Event::KeyRepeated { .. })
                {
                    event.stop();
                    return;
                }
                binding.activate(
                    Activation {
                        origin: ActivationOrigin::Keyboard,
                        modifiers: event.modifiers,
                    },
                    |before| {
                        let before = if before.is_finite() {
                            before.clamp(minimum, maximum)
                        } else {
                            minimum
                        };
                        match command {
                            Some("split.decrease") => before - step,
                            Some("split.increase") => before + step,
                            Some("split.minimum") => minimum,
                            Some("split.restore") if before > minimum => {
                                restore.set(before);
                                minimum
                            }
                            Some("split.restore") => restore.peek().clamp(minimum, maximum),
                            _ => maximum,
                        }
                        .clamp(minimum, maximum)
                    },
                );
                event.stop();
            });
            let binding = self.fraction.clone();
            let vertical = self.vertical;
            let handle_ref = separator.clone();
            let container_ref = container.clone();
            let primary_ref = primary.clone();
            let secondary_ref = secondary.clone();
            handle = handle.on(
                EventKind::DragStarted
                    | EventKind::DragMoved
                    | EventKind::DragDropped
                    | EventKind::DragCancelled,
                move |event| {
                    if let Some(DragPhase::Started {
                        from,
                        button: ui_core::PointerButton::Primary,
                        ..
                    }) = event.drag
                    {
                        drag.set(Some(SplitDrag {
                            from,
                            before: binding.get(),
                        }));
                        event.focus(&handle_ref);
                    }
                    let Some(origin) = drag.peek() else {
                        return;
                    };
                    let activation = Activation {
                        origin: ActivationOrigin::Pointer,
                        modifiers: event.modifiers,
                    };
                    if matches!(event.drag, Some(DragPhase::Cancelled)) {
                        binding.activate(activation, |_| origin.before);
                        drag.set(None);
                    } else {
                        let geometry = (|| {
                            let primary = event.layout_rect(&primary_ref)?;
                            let secondary = event.layout_rect(&secondary_ref)?;
                            let from = event.local_point(&container_ref, origin.from)?;
                            let pointer = match event.pointer {
                                Some(pointer) => event.local_point(&container_ref, pointer)?,
                                None => None,
                            };
                            Ok::<_, ui_core::tree::reference::TargetError>(
                                primary.zip(secondary).zip(from.zip(pointer)),
                            )
                        })();
                        match geometry {
                            Ok(Some(((primary, secondary), (from, pointer)))) => {
                                let available = if vertical {
                                    primary.size.h + secondary.size.h
                                } else {
                                    primary.size.w + secondary.size.w
                                };
                                if available > 0.0 {
                                    let displacement = if vertical {
                                        pointer.y - from.y
                                    } else {
                                        pointer.x - from.x
                                    };
                                    let before = if origin.before.is_finite() {
                                        origin.before.clamp(minimum, maximum)
                                    } else {
                                        minimum
                                    };
                                    let proposed =
                                        (before + displacement / available).clamp(minimum, maximum);
                                    binding.activate(activation, |_| proposed);
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                log::warn!("SplitView resize target unavailable: {error}")
                            }
                        }
                        if matches!(event.drag, Some(DragPhase::Dropped { .. })) {
                            drag.set(None);
                        }
                    }
                    event.stop();
                },
            );
        }
        let mut root =
            ui_core::div()
                .class("ui-split-view")
                .bind(&container)
                .css(InlineStyle::new(vec![
                    custom_property("--ui-split-primary", &fraction.to_string()),
                    custom_property("--ui-split-secondary", &(1.0 - fraction).to_string()),
                ]));
        if self.vertical {
            root = root.column().class("vertical");
        } else {
            root = root.row();
        }
        let first = ui_core::div()
            .column()
            .class("ui-split-pane")
            .class("primary")
            .bind(&primary)
            .accessible_name(self.name.clone())
            .disabled(fraction == 0.0)
            .child(cx.children());
        let mut second = ui_core::div()
            .column()
            .class("ui-split-pane")
            .class("secondary")
            .bind(&secondary)
            .disabled(fraction == 1.0);
        if let Some(content) = cx.slot(Self::SECONDARY) {
            second = second.child(content);
        }
        root.child(first).child(handle).child(second)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct SplitDrag {
    from: Point,
    before: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_core::{Event, Styled};
    use ui_platform::{CssStyleResolver, TextPass, template_frame::TemplateFrame};

    #[test]
    fn split_resize_uses_live_values_and_scaled_local_geometry_and_cancel_restores_owner() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        frame.set_style_pass(Some(Rc::new(CssStyleResolver::new())), None);
        let fraction = Signal::new(frame.signals(), Id::str("fraction"), || 0.5_f32);
        let read_only = Signal::new(frame.signals(), Id::str("read-only"), || false);
        let external_root = ElementRef::new();
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((1000, 500), 1.0, time, 0.0, None, |_| {
                View::provide(
                    super::super::style::provider(),
                    ui_core::div().column().child(
                        FocusScope::new().initial_focus(InitialFocus::First).child(
                            SplitView::bound("Primary pane", fraction.clone())
                                .bind(&external_root)
                                .width(500.0)
                                .height(200.0)
                                .read_only(read_only.get())
                                .transform(ui_core::render::transform::TransformList::new([
                                    ui_core::render::transform::TransformOperation::Scale {
                                        x: 2.0,
                                        y: 2.0,
                                    },
                                ]))
                                .transform_origin(ui_core::render::transform::TransformOrigin {
                                    x: ui_core::layout::Len::Px(0.0),
                                    y: ui_core::layout::Len::Px(0.0),
                                }),
                        ),
                    ),
                )
                .into()
            });
        };
        build(&mut frame, 0.0);
        for _ in 0..3 {
            frame.handle(&Event::KeyPressed { key: Key::Right });
        }
        assert!(
            (fraction.peek() - 0.53).abs() < 0.0001,
            "consecutive events before a build use the live bound value"
        );
        fraction.set(0.5);
        build(&mut frame, 0.1);
        frame.handle(&Event::PointerPressed {
            pos: Point::new(500.0, 100.0),
            button: ui_core::PointerButton::Primary,
        });
        frame.handle(&Event::PointerMoved {
            pos: Point::new(598.0, 100.0),
        });
        assert!(
            (fraction.peek() - 0.6).abs() < 0.0001,
            "98 surface pixels are 49 local pixels over 490 pane pixels"
        );
        build(&mut frame, 0.2);
        frame.handle(&Event::PointerMoved {
            pos: Point::new(696.0, 100.0),
        });
        assert!(
            (fraction.peek() - 0.7).abs() < 0.0001,
            "rebuilding the moving handle must not reset the gesture origin"
        );
        frame.handle(&Event::KeyPressed { key: Key::Escape });
        assert_eq!(
            fraction.peek(),
            0.5,
            "cancel restores the pre-gesture owner value"
        );
        read_only.set(true);
        build(&mut frame, 0.3);
        frame.handle(&Event::KeyPressed { key: Key::End });
        assert_eq!(
            fraction.peek(),
            0.5,
            "read-only retains focus without writing"
        );
    }
}
