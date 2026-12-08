use super::*;
use crate::host::{OpenOptions, PointerTiming, engine_for};
use crate::present::OffscreenTarget;
use ui_core::{Interactive, NodeElement, ParentElement, Styled};

#[test]
fn a_modal_panel_accepts_its_own_clicks_while_parent_input_waits() {
    use std::cell::Cell;
    let clicks = Rc::new(Cell::new(0));
    let observed = Rc::clone(&clicks);
    let commands = Rc::new(Cell::new(0));
    let received = Rc::clone(&commands);
    let help = ui_core::ShortcutId("application.help");
    let mut engine = Engine::retained(
        RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
            ui_core::div()
                .fill()
                .application_shortcut(
                    ui_core::KeyChord::new(ui_core::Key::Function(1), ui_core::Modifiers::NONE),
                    help,
                )
                .on(ui_core::EventKind::Shortcut, move |_| {
                    received.set(received.get() + 1)
                })
                .child(
                    ui_core::Popup::centered()
                        .presentation(ui_core::layout::Presentation::Window)
                        .modal(true)
                        .allow_application_commands([help])
                        .width(100.0)
                        .height(40.0)
                        .child(
                            ui_core::div()
                                .width(100.0)
                                .height(40.0)
                                .on_click(move || observed.set(observed.get() + 1)),
                        ),
                )
                .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0; 32]));
    }
    engine.template_mut().unwrap().set_panel_surfaces(true);
    let mut target = OffscreenTarget::new(300, 160);
    engine.frame(&mut target, None).unwrap();
    let panel = engine.platform_panels().first().unwrap().node;
    engine.set_panel_presentation(panel, true);
    engine.frame(&mut target, None).unwrap();
    engine.set_parent_input_blocked(true);
    let press = Event::PointerPressed {
        pos: Point::new(150.0, 80.0),
        button: ui_core::PointerButton::Primary,
    };
    let release = Event::PointerReleased {
        pos: Point::new(150.0, 80.0),
        button: ui_core::PointerButton::Primary,
    };
    engine.dispatch(press.clone());
    engine.dispatch(release.clone());
    assert_eq!(clicks.get(), 0);
    let help_key = Event::KeyPressed {
        key: ui_core::Key::Function(1),
    };
    engine.dispatch(help_key.clone());
    assert_eq!(commands.get(), 0, "parent raw keys remain filtered");
    engine.dispatch_panel(panel, help_key.clone());
    assert_eq!(
        commands.get(),
        1,
        "the active panel routes allowed application commands"
    );
    engine.dispatch_panel(panel, press.clone());
    // Reapplying unchanged modality between press and release must preserve capture.
    engine.set_input_blocked(false);
    engine.set_parent_input_blocked(true);
    engine.dispatch_panel(panel, release.clone());
    assert_eq!(
        clicks.get(),
        1,
        "the modal panel must receive its own click"
    );
    engine.set_input_blocked(true);
    engine.dispatch_panel(panel, help_key);
    assert_eq!(
        commands.get(),
        1,
        "an external dialog also blocks application commands"
    );
    engine.dispatch_panel(panel, press);
    engine.dispatch_panel(panel, release);
    assert_eq!(
        clicks.get(),
        1,
        "an external dialog blocks the whole engine"
    );
}

#[test]
fn an_unfocused_popup_does_not_disable_its_owners_keyboard() {
    use ui_core::input::edit::TextEditor;
    let signals = ui_core::SignalStore::shared();
    let editor = ui_core::Signal::new(&signals, ui_core::Id::str("field"), || TextEditor::new(""));
    let model = editor.clone();
    let mut engine = Engine::retained(
        RetainedRoot::from(move |cx: &mut ui_core::Cx<'_>| {
            cx.request_focus(ui_core::Id::str("field"));
            ui_core::div()
                .fill()
                .child(
                    ui_core::View::text_input()
                        .node_id(ui_core::Id::str("field"))
                        .editor(model.clone())
                        .width(100.0)
                        .height(40.0),
                )
                .child(
                    ui_core::Popup::centered()
                        .presentation(ui_core::layout::Presentation::Platform)
                        .width(80.0)
                        .height(20.0),
                )
                .into()
        }),
        &[],
        signals,
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0; 32]));
    }
    engine.template_mut().unwrap().set_panel_surfaces(true);
    let mut target = OffscreenTarget::new(300, 160);
    engine.frame(&mut target, None).unwrap();
    let panel = engine.platform_panels().first().unwrap().node;
    engine.set_panel_presentation(panel, true);
    engine.dispatch(Event::Focused(true));
    engine.dispatch_panel(panel, Event::Focused(false));
    engine.dispatch(Event::Text("a".to_string()));
    assert_eq!(
        editor.peek().value().text,
        "a",
        "popup startup must not clear owner focus"
    );
    engine.dispatch_panel(panel, Event::Focused(true));
    engine.dispatch(Event::Focused(false));
    engine.dispatch_panel(panel, Event::Text("b".to_string()));
    assert_eq!(
        editor.peek().value().text,
        "ab",
        "the panel can hold the shared keyboard"
    );
    engine.dispatch_panel(panel, Event::Focused(false));
    engine.dispatch(Event::Text("ignored".to_string()));
    assert_eq!(editor.peek().value().text, "ab");
    engine.dispatch(Event::Focused(true));
    engine.dispatch(Event::Text("c".to_string()));
    assert_eq!(editor.peek().value().text, "abc");
}

#[test]
fn retained_platform_panels_follow_the_host_output_bounds() {
    use ui_core::layout::Presentation;

    let mut engine = Engine::retained(
        RetainedRoot::from(|_: &mut ui_core::Cx<'_>| {
            ui_core::View::column()
                .fill()
                .child(
                    ui_core::Popup::new(Point::new(20.0, 80.0))
                        .presentation(Presentation::Platform)
                        .width(100.0)
                        .height(40.0),
                )
                .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    engine.template_mut().unwrap().set_panel_surfaces(true);
    engine.set_output_bounds(Some(ui_core::Rect::new(0.0, 0.0, 300.0, 100.0)));
    let mut target = OffscreenTarget::new(300, 160);
    engine.frame(&mut target, None).unwrap();
    assert_eq!(
        engine.platform_panels()[0].rect,
        ui_core::Rect::new(20.0, 40.0, 100.0, 40.0),
        "the panel flips above an anchor that would leave the host output"
    );

    engine.set_output_bounds(Some(ui_core::Rect::new(0.0, 0.0, 300.0, 200.0)));
    assert!(
        engine.frame_due(),
        "a changed output invalidates the panel's placement"
    );
    engine.frame(&mut target, None).unwrap();
    assert_eq!(
        engine.platform_panels()[0].rect,
        ui_core::Rect::new(20.0, 80.0, 100.0, 40.0),
        "the panel returns below the anchor when the host output grows"
    );
}

#[test]
fn explicit_invalidation_refreshes_external_state_while_scheduling_preserves_reuse() {
    use std::cell::Cell;

    let ready = Rc::new(Cell::new(false));
    let shown = Rc::new(Cell::new(false));
    let observed_ready = Rc::clone(&ready);
    let observed_shown = Rc::clone(&shown);
    let mut engine = Engine::retained(
        RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
            ui_core::View::reactive(move |_| {
                let ready = observed_ready.get();
                observed_shown.set(ready);
                ui_core::div().fill().background(if ready {
                    ui_core::Color::WHITE
                } else {
                    ui_core::Color::BLACK
                })
            })
            .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0; 8]));
    }
    let mut target = OffscreenTarget::new(80, 40);
    engine.frame(&mut target, None).unwrap();
    assert!(!shown.get());

    ready.set(true);
    engine.request_frame();
    engine.frame(&mut target, None).unwrap();
    assert!(
        !shown.get(),
        "scheduling must preserve clean component output"
    );
    engine.invalidate_build();
    engine.frame(&mut target, None).unwrap();
    assert!(
        shown.get(),
        "external completion must replace the cached fallback"
    );
    assert!(!engine.frame_due(), "the explicit request is consumed once");
}

#[test]
fn external_publication_reaches_each_reader_tree_and_preserves_unrelated_output() {
    use std::cell::Cell;
    let source = ui_core::DependencySource::default();
    let ready = Rc::new(Cell::new(false));
    let readers_seeing_ready = Rc::new(Cell::new(0));
    let reader_builds = Rc::new(Cell::new(0));
    let sibling_builds = Rc::new(Cell::new(0));
    let mut engines = (0..2)
        .map(|_| {
            let source = source.clone();
            let ready = Rc::clone(&ready);
            let readers_seeing_ready = Rc::clone(&readers_seeing_ready);
            let reader = reader_builds.clone();
            let sibling = sibling_builds.clone();
            let mut engine = Engine::retained(
                RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
                    ui_core::div()
                        .child(ui_core::View::reactive(move |cx| {
                            cx.track_dependency(&source.stamp());
                            reader.set(reader.get() + 1);
                            if ready.get() {
                                readers_seeing_ready.set(readers_seeing_ready.get() + 1);
                            }
                            ui_core::div()
                        }))
                        .child(ui_core::View::reactive(move |_| {
                            sibling.set(sibling.get() + 1);
                            ui_core::div()
                        }))
                        .into()
                }),
                &[],
                ui_core::SignalStore::shared(),
            );
            if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
                runtime.set_clock(FrameClock::scripted(vec![0.0; 8]));
            }
            engine
        })
        .collect::<Vec<_>>();
    let mut target = OffscreenTarget::new(80, 40);
    for engine in &mut engines {
        engine.frame(&mut target, None).unwrap();
    }
    assert_eq!((reader_builds.get(), sibling_builds.get()), (2, 2));
    assert_eq!(readers_seeing_ready.get(), 0);
    ready.set(true);
    source.notify_changed();
    for (index, engine) in engines.iter_mut().enumerate() {
        assert!(engine.invalidate_external_dependencies());
        engine.frame(&mut target, None).unwrap();
        assert_eq!(reader_builds.get(), index + 3);
        assert_eq!(readers_seeing_ready.get(), index + 1);
        assert_eq!(sibling_builds.get(), 2, "a clean sibling must stay cached");
        assert!(!engine.frame_due());
    }
}

#[test]
fn publication_during_declaration_remains_pending_after_commit() {
    use std::cell::Cell;
    let source = ui_core::DependencySource::default();
    let builds = Rc::new(Cell::new(0));
    let observed = builds.clone();
    let mut engine = Engine::retained(
        RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
            ui_core::View::reactive(move |cx| {
                cx.track_dependency(&source.stamp());
                observed.set(observed.get() + 1);
                if observed.get() == 1 {
                    source.notify_changed();
                }
                ui_core::div()
            })
            .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0; 8]));
    }
    let mut target = OffscreenTarget::new(80, 40);
    engine.frame(&mut target, None).unwrap();
    assert!(
        engine.frame_due(),
        "commit cannot acknowledge a newer publication"
    );
    engine.frame(&mut target, None).unwrap();
    assert_eq!(builds.get(), 2);
    assert!(!engine.frame_due());
}

#[test]
fn retained_host_delivers_grouped_trajectory_without_replaying_gesture_handlers() {
    use ui_core::PointerButton;
    use ui_core::input::handlers::{DragPhase, EventKind};

    let observed = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&observed);
    let mut engine = Engine::retained(
        RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
            ui_core::div()
                .fill()
                .cursor(ui_core::CursorShape::ResizeColumn)
                .child(
                    ui_core::div()
                        .width(10.0)
                        .height(100.0)
                        .cursor(ui_core::CursorShape::Text),
                )
                .on(
                    EventKind::Click
                        | EventKind::DragStarted
                        | EventKind::DragMoved
                        | EventKind::DragDropped
                        | EventKind::DragCancelled,
                    move |event| {
                        recorded
                            .borrow_mut()
                            .push((event.drag, event.coalesced_events().collect::<Vec<_>>()));
                    },
                )
                .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0]));
    }
    engine
        .frame(&mut OffscreenTarget::new(200, 100), None)
        .unwrap();
    let origin = Point::new(20.0, 20.0);
    let crossing = Point::new(40.0, 20.0);
    let positions = [Point::new(50.0, 20.0), Point::new(21.0, 20.0)];
    for cancelled in [false, true] {
        observed.borrow_mut().clear();
        engine.dispatch(Event::PointerMoved { pos: origin });
        engine.dispatch(Event::PointerPressed {
            pos: origin,
            button: PointerButton::Primary,
        });
        assert!(!engine.pointer_move_boundary(positions[1]));
        assert!(engine.pointer_move_boundary(crossing));
        engine.dispatch(Event::PointerMoved { pos: crossing });
        assert!(
            !engine.pointer_move_boundary(Point::new(5.0, 20.0)),
            "captured geometry drags group moves across ordinary hover and cursor boundaries"
        );
        assert_eq!(
            engine
                .template_mut()
                .unwrap()
                .cursor_shape_at(Point::new(5.0, 20.0)),
            ui_core::CursorShape::ResizeColumn,
            "the captured owner keeps its resize cursor over other content"
        );
        engine.dispatch_pointer_moves(&positions);
        engine.dispatch(if cancelled {
            Event::PointerCancelled
        } else {
            Event::PointerReleased {
                pos: positions[1],
                button: PointerButton::Primary,
            }
        });
        assert_eq!(
            engine
                .template_mut()
                .unwrap()
                .cursor_shape_at(Point::new(5.0, 20.0)),
            ui_core::CursorShape::Text,
            "release and cancellation restore ordinary cursor hit testing"
        );
        let observed = observed.borrow();
        assert_eq!(
            observed.len(),
            3,
            "start, one move, and termination; no click"
        );
        assert!(matches!(observed[0].0, Some(DragPhase::Started { .. })));
        assert!(matches!(observed[1].0, Some(DragPhase::Moved { .. })));
        assert_eq!(
            observed[1].1,
            positions.map(|pos| Event::PointerMoved { pos }),
            "the host forwards every sample, not only the endpoint"
        );
        assert!(if cancelled {
            matches!(observed[2].0, Some(DragPhase::Cancelled))
        } else {
            matches!(observed[2].0, Some(DragPhase::Dropped { .. }))
        });
        assert!(observed[2].1.is_empty());
    }

    let offset = Rc::new(std::cell::Cell::new(0.0));
    let observed_offset = Rc::clone(&offset);
    let owner = ui_core::Id::str("sampled-pan");
    let mut engine = Engine::retained(
        RetainedRoot::from(move |_: &mut ui_core::Cx<'_>| {
            ui_core::View::reactive(move |cx| {
                observed_offset.set(
                    cx.scroll_of(owner)
                        .map_or(0.0, |geometry| geometry.offset_y),
                );
                ui_core::div()
                    .node_id(owner)
                    .fill()
                    .clip(ui_core::layout::Clip {
                        x: ui_core::layout::Overflow::Hidden,
                        y: ui_core::layout::Overflow::Scroll,
                    })
                    .scroll_config(ui_core::input::scroll::ScrollConfig {
                        pan_buttons: Some(ui_core::input::scroll::PanButtons::MIDDLE),
                        kinetic_scrolling: Some(false),
                        ..Default::default()
                    })
                    .child(ui_core::div().height(400.0))
            })
            .into()
        }),
        &[],
        ui_core::SignalStore::shared(),
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![0.0]));
    }
    engine
        .frame(&mut OffscreenTarget::new(200, 100), None)
        .unwrap();
    engine.dispatch(Event::PointerMoved { pos: origin });
    engine.dispatch(Event::PointerPressed {
        pos: origin,
        button: PointerButton::Middle,
    });
    assert!(!engine.pointer_move_boundary(Point::new(21.0, 20.0)));
    assert!(engine.pointer_move_boundary(Point::new(20.0, 10.0)));
    engine.dispatch(Event::PointerMoved {
        pos: Point::new(20.0, 10.0),
    });
    assert_eq!(offset.get(), 10.0);
    assert!(!engine.pointer_move_boundary(Point::new(20.0, -20.0)));
    let before = match &engine.runtime {
        Runtime::Retained { runtime, .. } => runtime.transaction_number(),
        _ => unreachable!(),
    };
    engine.dispatch_pointer_moves(&[Point::new(20.0, 30.0), Point::new(20.0, -20.0)]);
    assert_eq!(
        offset.get(),
        50.0,
        "clamping preserves the grouped reversal, not just its endpoint"
    );
    if let Runtime::Retained { runtime, .. } = &engine.runtime {
        assert_eq!(
            runtime.transaction_number() - before,
            1,
            "one pan group owns one commit"
        );
        assert_eq!(
            runtime.frame_number(),
            1,
            "input groups must not produce new scene versions"
        );
    }
    engine.dispatch(Event::PointerReleased {
        pos: Point::new(20.0, -20.0),
        button: PointerButton::Middle,
    });
}

#[test]
fn window_root_initializes_once_and_survives_signal_and_viewport_commits() {
    use std::cell::Cell;

    struct Lifetime(Rc<Cell<usize>>);

    impl Drop for Lifetime {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let signals = ui_core::SignalStore::shared();
    let value = ui_core::Signal::new(&signals, ui_core::Id::str("owned-root"), || 0);
    let initialized = Rc::new(Cell::new(0));
    let geometry = Rc::new(Cell::new((0, 0, 0.0)));
    let rendered = Rc::new(Cell::new((0, 0)));
    let dropped = Rc::new(Cell::new(0));
    let lifetime = Lifetime(Rc::clone(&dropped));
    let reference = ui_core::ElementRef::new();
    let content = WindowContent::Retained(RetainedRoot::from({
        let value = value.clone();
        let initialized = Rc::clone(&initialized);
        let geometry = Rc::clone(&geometry);
        let rendered = Rc::clone(&rendered);
        let reference = reference.clone();
        move |cx: &mut ui_core::Cx<'_>| {
            initialized.set(initialized.get() + 1);
            geometry.set((cx.width(), cx.height(), cx.scale()));
            ui_core::div()
                .fill()
                .bind(&reference)
                .on_click({
                    let value = value.clone();
                    move || value.update(|value| *value += 1)
                })
                .child(ui_core::view::View::reactive(move |cx| {
                    let _lifetime = &lifetime;
                    rendered.set((value.get(), cx.width()));
                    ui_core::div().height(10.0)
                }))
                .into()
        }
    }));
    let mut options = OpenOptions {
        signals: Some(signals),
        ..OpenOptions::default()
    };
    let mut engine = engine_for(content, &mut options, PointerTiming::default()).unwrap();
    assert_eq!(
        initialized.get(),
        0,
        "construction waits for configured geometry"
    );
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![1.0; 16]));
    }
    let mut target = OffscreenTarget::new(80, 40);
    engine.set_scale(2.0);
    engine.frame(&mut target, None).unwrap();
    assert_eq!(geometry.get(), (40, 20, 2.0));
    assert_eq!(rendered.get(), (0, 40));
    engine.frame(&mut target, None).unwrap();
    assert_eq!(engine.template_mut().unwrap().node_count(), 2);
    assert_eq!(initialized.get(), 1);

    value.set(5);
    for event in [
        Event::PointerPressed {
            pos: Point::new(15.0, 15.0),
            button: ui_core::PointerButton::Primary,
        },
        Event::PointerReleased {
            pos: Point::new(15.0, 15.0),
            button: ui_core::PointerButton::Primary,
        },
    ] {
        engine.dispatch(event);
    }
    assert_eq!(
        rendered.get(),
        (6, 40),
        "event commits use the retained root"
    );
    let mut resized = OffscreenTarget::new(120, 60);
    engine.frame(&mut resized, None).unwrap();
    assert_eq!(rendered.get(), (6, 60));
    assert_eq!(
        initialized.get(),
        1,
        "resize must not repeat initialization"
    );
    assert_eq!(dropped.get(), 0);
    drop(engine);
    assert_eq!(
        dropped.get(),
        1,
        "retained root ownership ends with the window"
    );
}

struct Root;

impl App for Root {
    fn view(&mut self, _: &mut ui_core::Cx<'_>) -> Box<dyn crate::Element> {
        panic!("a retained host must not build a legacy element")
    }

    fn root(&mut self, cx: &mut ui_core::Cx<'_>) -> crate::Root {
        cx.copy_text("retained");
        crate::Root::View(
            ui_core::view::View::column()
                .fill()
                .background(ui_core::Color::WHITE)
                .into(),
        )
    }
}

#[test]
fn host_constructs_retained_storage_and_preserves_output_across_presentation() {
    let contents = [
        WindowContent::Retained(RetainedRoot::compatibility(Box::new(|cx| {
            cx.copy_text("retained");
            ui_core::view::View::column()
                .fill()
                .background(ui_core::Color::WHITE)
                .into()
        }))),
        WindowContent::retained_compatibility(Box::new(Root)),
    ];
    for content in contents {
        let mut options = OpenOptions {
            template: true,
            signals: Some(Rc::new(RefCell::new(ui_core::SignalStore::new()))),
            ..OpenOptions::default()
        };
        let mut engine = engine_for(content, &mut options, PointerTiming::default()).unwrap();
        assert!(engine.legacy_mut().is_none());
        let Runtime::Retained { runtime, .. } = &mut engine.runtime else {
            panic!("the host allocated legacy runtime storage for a retained window");
        };
        runtime.set_clock(FrameClock::scripted(vec![0.0, 0.0]));
        let mut target = OffscreenTarget::new(40, 20);
        let first = engine.frame(&mut target, None).unwrap();
        assert!(!first.damage.is_none());
        let still = engine.frame(&mut target, None).unwrap();
        assert!(still.damage.is_none());
        assert_eq!(engine.frame_number(), 2);
        let (operations, _) = engine.take_host_output().into_parts();
        assert_eq!(operations.len(), 2);
        assert!(engine.take_host_output().into_parts().0.is_empty());
    }

    let reference = ui_core::ElementRef::new();
    let accepted = Rc::new(RefCell::new(None::<ui_core::input::scroll::ScrollRequest>));
    let observed = Rc::new(std::cell::Cell::new(0.0));
    let content = WindowContent::Retained(RetainedRoot::compatibility(Box::new({
        let reference = reference.clone();
        let accepted = Rc::clone(&accepted);
        let observed = Rc::clone(&observed);
        move |cx| {
            if let Some(geometry) = cx.scroll_of(ui_core::Id::str("scroller")) {
                observed.set(geometry.offset_y);
            }
            ui_core::view::View::column()
                .fill()
                .node_id(ui_core::Id::str("scroller"))
                .bind(&reference)
                .clip(ui_core::layout::Clip {
                    x: ui_core::layout::Overflow::Hidden,
                    y: ui_core::layout::Overflow::Scroll,
                })
                .on(ui_core::input::handlers::EventKind::Click, {
                    let reference = reference.clone();
                    let accepted = Rc::clone(&accepted);
                    move |event| {
                        *accepted.borrow_mut() = Some(event.scroll_to(
                            &reference,
                            ui_core::input::scroll::ScrollToOptions {
                                y: Some(80.0),
                                behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                                ..Default::default()
                            },
                        ));
                    }
                })
                .child(
                    ui_core::view::View::column()
                        .height(200.0)
                        .background(ui_core::Color::WHITE),
                )
                .into()
        }
    })));
    let mut options = OpenOptions {
        template: true,
        signals: Some(Rc::new(RefCell::new(ui_core::SignalStore::new()))),
        ..OpenOptions::default()
    };
    let mut engine = engine_for(content, &mut options, PointerTiming::default()).unwrap();
    if let Runtime::Retained { runtime, .. } = &mut engine.runtime {
        runtime.set_clock(FrameClock::scripted(vec![1.0; 8]));
    }
    let mut target = OffscreenTarget::new(80, 40);
    engine.frame(&mut target, None).unwrap();
    for event in [
        Event::PointerPressed {
            pos: Point::new(20.0, 20.0),
            button: ui_core::PointerButton::Primary,
        },
        Event::PointerReleased {
            pos: Point::new(20.0, 20.0),
            button: ui_core::PointerButton::Primary,
        },
        Event::Scroll {
            pos: Point::new(20.0, 20.0),
            delta: Point::new(0.0, 30.0),
            input: Default::default(),
        },
    ] {
        engine.dispatch(event);
    }
    assert_eq!(
        accepted.borrow().as_ref().unwrap().try_result(),
        Some(Ok(ui_core::input::scroll::ScrollOutcome::Applied)),
        "input acceptance does not wait for a presentation opportunity"
    );
    engine.frame(&mut target, None).unwrap();
    assert_eq!(
        observed.get(),
        110.0,
        "the later wheel is not overwritten by an earlier click request"
    );
}
