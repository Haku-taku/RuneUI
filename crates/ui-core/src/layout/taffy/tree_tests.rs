use taffy::geometry::Point;

use super::*;

#[test]
fn a_recycled_slot_with_matching_children_rejoins_its_parent() {
    let mut tree = LayoutTree::new();
    let parent = tree.new_leaf(Style::DEFAULT, 1_u8);
    let child = tree.new_leaf(Style::DEFAULT, 2_u8);
    tree.set_children(parent, vec![child]);
    tree.set_test_location(parent, Point { x: 181.0, y: -44.0 });

    tree.recycle(child, Style::DEFAULT, 2_u8);
    tree.set_children(parent, vec![child]);
    let child_location = Point { x: 12.0, y: 608.0 };
    tree.set_test_location(child, child_location);

    assert_eq!(
        tree.relative_location(child, parent),
        Some(child_location),
        "a matching child vector must not skip relationship repair"
    );
}
