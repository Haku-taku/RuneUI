//! Tests for this module, split from the source file; one module per contract area.

mod image_fit_tests {
    use crate::foundation::geom::Rect;
    use crate::tree::*;

    const TEX: (u32, u32) = (400, 300);

    #[test]
    fn no_fit_ever_samples_outside_the_texture() {
        // The invariant behind "never repeat": every source rect stays within the texture.
        let boxes = [
            Rect::new(0.0, 0.0, 10.0, 1000.0),
            Rect::new(0.0, 0.0, 1000.0, 10.0),
            Rect::new(-5.0, 7.0, 1.0, 1.0),
            Rect::new(0.0, 0.0, 400.0, 300.0),
        ];
        for fit in [ImageFit::Cover, ImageFit::Contain, ImageFit::Fill] {
            for b in boxes {
                let (_, src) = fit.place(b, TEX);
                assert!(
                    src.min_x() >= -1e-3
                        && src.min_y() >= -1e-3
                        && src.max_x() <= 400.0 + 1e-3
                        && src.max_y() <= 300.0 + 1e-3,
                    "{fit:?} on {b:?} gave {src:?}"
                );
            }
        }
    }
}

mod contracts {
    use crate::tree::*;

    fn box_node(id: &'static str, w: f32, h: f32) -> Decl {
        Decl {
            id: Id::str(id),
            kind: NodeKind::Box,
            shapes: Vec::new(),
            data: NodeData::Container(ContainerParams::default()),
            box_model: BoxModel::default(),
            size_class: SizeClass::fixed(w, h),
            ink_margin: Insets::ZERO,
            offset: crate::foundation::geom::Point::new(0.0, 0.0),
            paint: PaintDecl::NONE,
            transitions: PaintTransitions::NONE,
            cursor: None,
            sense: crate::input::sense::Sense::NONE,
            disabled: false,
            grid: GridItem::default(),
            placement: crate::layout::Placement::default(),
            env: None,
            drag: None,
            drag_out: false,
            drop_types: None,
            children: Vec::new(),
        }
    }

    // The check itself is `#[cfg(debug_assertions)]`, so release builds have nothing to panic.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "duplicate sibling Id")]
    fn duplicate_sibling_ids_are_rejected_in_debug() {
        // Without this check the second declaration silently reuses the first node and
        // the first one's content disappears — six rows rendering as one, in practice.
        let mut tree = Tree::new();
        tree.apply(
            &Decl::container(Id::str("root"), NodeKind::Column)
                .child(box_node("row", 10.0, 10.0))
                .child(box_node("row", 10.0, 10.0)),
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "reuses its parent's Id")]
    fn a_child_sharing_its_parents_id_is_rejected_in_debug() {
        // A wrapper sized around a widget that carries the same id loses its own size:
        // the two declarations become one node, so the widget fills the grandparent.
        let mut tree = Tree::new();
        tree.apply(&Decl::container(Id::str("root"), NodeKind::Column).child(
            Decl::container(Id::str("slot"), NodeKind::Column).child(box_node("slot", 10.0, 10.0)),
        ));
    }

    #[test]
    fn same_id_across_frames_reuses_the_node() {
        let mut tree = Tree::new();
        let decl =
            Decl::container(Id::str("root"), NodeKind::Column).child(box_node("a", 10.0, 10.0));
        let first = tree.apply(&decl);
        let root_before = tree.root();
        let child_before = tree.find_by_id(Id::str("a"));

        let second = tree.apply(&decl);

        assert_eq!(first.created, 2);
        assert_eq!(second.reused, 2);
        assert_eq!(second.created, 0);
        assert_eq!(tree.root(), root_before);
        assert_eq!(tree.find_by_id(Id::str("a")), child_before);
    }

    fn linear(duration: f32) -> crate::reactive::anim::AnimSpec {
        crate::reactive::anim::AnimSpec::new(duration, crate::reactive::anim::Easing::Linear)
    }

    #[test]
    fn a_node_is_born_at_its_declared_paint() {
        let mut tree = Tree::new();
        tree.apply(
            &Decl::container(Id::str("root"), NodeKind::Box).animate_opacity(0.4, linear(0.2)),
        );
        let nid = tree.find_by_id(Id::str("root")).expect("the root");
        let node = tree.get(nid).expect("the root");
        assert_eq!(
            node.paint.current.opacity, 0.4,
            "a node born with a transition is already at its declared value"
        );
        assert!(!node.paint.active());
        assert!(
            tree.paint_nodes().is_empty(),
            "there is no previous value to travel from"
        );
    }

    #[test]
    fn a_changed_value_with_a_transition_keeps_the_current_value() {
        let mut tree = Tree::new();
        let id = Id::str("root");
        let red = crate::foundation::geom::Color::from_rgba8(255, 0, 0, 255);
        let blue = crate::foundation::geom::Color::from_rgba8(0, 0, 255, 255);
        tree.apply(
            &Decl::container(id, NodeKind::Box)
                .background(red, crate::foundation::geom::Corners::ZERO),
        );
        tree.apply(
            &Decl::container(id, NodeKind::Box)
                .background(blue, crate::foundation::geom::Corners::ZERO)
                .transition(crate::render::paint::PaintProperty::Fill, linear(0.2)),
        );
        let nid = tree.find_by_id(id).expect("the root");
        let node = tree.get(nid).expect("the root");
        assert_eq!(
            node.paint.current.fill, red,
            "apply states the target; only the resolve step moves the value"
        );
        assert_eq!(node.paint.target.fill, blue);
        assert!(
            node.paint
                .spec(crate::render::paint::PaintProperty::Fill)
                .is_some()
        );
        assert_eq!(tree.paint_nodes(), &[nid]);
    }

    #[test]
    fn a_changed_value_without_a_transition_lands_at_once() {
        let mut tree = Tree::new();
        let id = Id::str("root");
        let red = crate::foundation::geom::Color::from_rgba8(255, 0, 0, 255);
        let blue = crate::foundation::geom::Color::from_rgba8(0, 0, 255, 255);
        tree.apply(
            &Decl::container(id, NodeKind::Box)
                .background(red, crate::foundation::geom::Corners::ZERO),
        );
        tree.apply(
            &Decl::container(id, NodeKind::Box)
                .background(blue, crate::foundation::geom::Corners::ZERO),
        );
        let node = tree
            .get(tree.find_by_id(id).expect("the root"))
            .expect("the root");
        assert_eq!(node.paint.current.fill, blue);
        assert_eq!(node.paint.target.fill, blue);
        assert!(tree.paint_nodes().is_empty());
    }

    #[test]
    fn a_travelling_translate_is_folded_as_the_owed_delta() {
        let mut tree = Tree::new();
        let target = crate::foundation::geom::Point::new(10.0, 4.0);
        tree.apply(
            &Decl::container(Id::str("root"), NodeKind::Box).child(box_node("child", 10.0, 10.0)),
        );
        tree.apply(
            &Decl::container(Id::str("root"), NodeKind::Box)
                .animate_offset(target, linear(0.2))
                .child(box_node("child", 10.0, 10.0)),
        );
        tree.fold_presence();

        let root = tree
            .get(tree.find_by_id(Id::str("root")).expect("root"))
            .expect("root");
        let child = tree
            .get(tree.find_by_id(Id::str("child")).expect("child"))
            .expect("child");
        assert_eq!(
            root.paint.current.translate,
            crate::foundation::geom::Point::ZERO
        );
        let owed = crate::foundation::geom::Point::new(-target.x, -target.y);
        assert_eq!(root.paint_shift, owed);
        assert_eq!(
            child.paint_shift, owed,
            "the subtree travels with the node whose translate is still owed"
        );
    }
}
