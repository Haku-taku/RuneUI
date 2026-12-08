//! A nested todo list in the application API.
//!
//! The point of this app is the lane, not a widget set: every row is a template
//! declaration, groups nest to any depth, and the app owns one signal. Adding,
//! toggling, collapsing and deleting all write that signal, so the reconciler
//! rebuilds the subtree and the style pass re-resolves only what moved.
//!
//! Run: `cargo run -p ui-demo --example todo`

use ui_host::{
    Component, Cx, Insets, Interactive, Keyed, NodeElement, Options, ParentElement, Signal, Styled,
    View, Weight, WindowCx, args, css_file, launch,
};

const EN: &str = include_str!("../locales/en-US/todo.ftl");
const ZH: &str = include_str!("../locales/zh-CN/todo.ftl");

const ROOT_ID: u32 = 1;

fn main() {
    let options = Options::new("Nested todos")
        .size(760.0, 640.0)
        .min_size(520.0, 420.0)
        .fonts(["Noto Sans CJK SC", "Segoe UI"])
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(css_file!("examples/todo.css"));
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| TodoApp {
        model: window.signal(Model::seed()),
    }) {
        eprintln!("todo: {error}");
        std::process::exit(1);
    }
}

#[derive(Clone, Component, PartialEq)]
struct TodoApp {
    model: Signal<Model>,
}

impl Component for TodoApp {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        TodoBoard {
            model: self.model.clone(),
        }
    }
}

#[derive(Clone, Component, PartialEq)]
struct TodoBoard {
    model: Signal<Model>,
}

impl Component for TodoBoard {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let snapshot = self.model.get();
        let root = &snapshot.root;
        let (done, total) = root.stats();
        let progress = cx.tr_with("todo-progress", args![done, total]);
        let add_group = self.model.clone();
        let reset = self.model.clone();

        View::column()
            .fill()
            .class("page")
            .padding(Insets {
                left: 28.0,
                top: 24.0,
                right: 28.0,
                bottom: 24.0,
            })
            .gap(14.0)
            .child(
                View::row()
                    .gap(12.0)
                    .child(
                        View::text(cx.tr("todo-app-title"))
                            .font_size(26.0)
                            .font_weight(Weight::BOLD)
                            .class("title"),
                    )
                    .child(View::text(progress).font_size(13.0).class("muted"))
                    .child(
                        View::button(cx.tr("todo-add-group"))
                            .primary()
                            .on_click(move || {
                                let model = add_group.clone();
                                model.update(|model| model.add_group(ROOT_ID));
                            }),
                    )
                    .child(View::button(cx.tr("todo-reset")).ghost().on_click(move || {
                        reset.set(Model::seed());
                    })),
            )
            .child(
                View::scroll().fill().child(
                    View::column()
                        .fill()
                        .gap(8.0)
                        .class("panel")
                        .padding(12.0)
                        .children(
                            root.children
                                .iter()
                                .map(|item| item_view(item, &self.model, cx)),
                        ),
                ),
            )
    }
}

fn item_view(item: &Item, model: &Signal<Model>, cx: &mut Cx<'_>) -> View {
    match item {
        Item::Task(task) => task_view(task, model, cx).key(task.id),
        Item::Group(group) => group_view(group, model, cx).key(group.id),
    }
}

fn group_view(group: &Group, model: &Signal<Model>, cx: &mut Cx<'_>) -> View {
    let id = group.id;
    let expanded = group.expanded;
    let (done, total) = group.stats();
    let progress = cx.tr_with("todo-progress", args![done, total]);
    let toggle = model.clone();
    let add_task = model.clone();
    let add_group = model.clone();
    let delete = model.clone();

    let mut header = View::row()
        .class("group-header")
        .padding(Insets::all(8.0))
        .gap(8.0)
        .child(
            View::button(if expanded { "-" } else { "+" })
                .ghost()
                .on_click(move || {
                    let model = toggle.clone();
                    model.update(|model| model.toggle_group(id));
                }),
        )
        .child(
            View::text(title_text(&group.title, cx))
                .font_size(16.0)
                .font_weight(Weight::BOLD)
                .class("title"),
        )
        .child(View::text(progress).font_size(12.0).class("muted"))
        .child(
            View::button(cx.tr("todo-add-task"))
                .ghost()
                .on_click(move || {
                    let model = add_task.clone();
                    model.update(|model| model.add_task(id));
                }),
        )
        .child(
            View::button(cx.tr("todo-add-group"))
                .ghost()
                .on_click(move || {
                    let model = add_group.clone();
                    model.update(|model| model.add_group(id));
                }),
        );
    if id != ROOT_ID {
        header = header.child(
            View::button(cx.tr("todo-delete"))
                .ghost()
                .class("danger")
                .on_click(move || {
                    let model = delete.clone();
                    model.update(|model| model.remove(id));
                }),
        );
    }

    let mut body = View::column().gap(4.0).child(header);
    if expanded {
        if group.children.is_empty() {
            body = body.child(
                View::text(cx.tr("todo-empty"))
                    .font_size(13.0)
                    .class("muted")
                    .padding(Insets {
                        left: 30.0,
                        top: 4.0,
                        right: 8.0,
                        bottom: 4.0,
                    }),
            );
        } else {
            body = body.child(
                View::column()
                    .gap(4.0)
                    .padding(Insets {
                        left: 22.0,
                        top: 2.0,
                        right: 0.0,
                        bottom: 2.0,
                    })
                    .children(group.children.iter().map(|item| item_view(item, model, cx))),
            );
        }
    }
    body.into()
}

fn task_view(task: &Task, model: &Signal<Model>, cx: &mut Cx<'_>) -> View {
    let id = task.id;
    let toggle = model.clone();
    let delete = model.clone();
    let mut label = View::text(title_text(&task.title, cx)).font_size(14.0);
    if task.done {
        label = label.class("done");
    }

    View::row()
        .class("todo-row")
        .padding(Insets {
            left: 30.0,
            top: 6.0,
            right: 6.0,
            bottom: 6.0,
        })
        .gap(8.0)
        .child(
            View::button(if task.done { "[x]" } else { "[ ]" })
                .ghost()
                .checked(task.done)
                .on_click(move || {
                    let model = toggle.clone();
                    model.update(|model| model.toggle_task(id));
                }),
        )
        .child(label)
        .child(
            View::button(cx.tr("todo-delete"))
                .ghost()
                .class("danger")
                .on_click(move || {
                    let model = delete.clone();
                    model.update(|model| model.remove(id));
                }),
        )
        .into()
}

fn title_text(title: &Title, cx: &mut Cx<'_>) -> String {
    match title {
        Title::Root => cx.tr("todo-root"),
        Title::Work => cx.tr("todo-seed-work"),
        Title::Home => cx.tr("todo-seed-home"),
        Title::Design => cx.tr("todo-seed-design"),
        Title::PlanRelease => cx.tr("todo-seed-plan"),
        Title::ReviewDesign => cx.tr("todo-seed-review"),
        Title::BuyGroceries => cx.tr("todo-seed-groceries"),
        Title::CallDentist => cx.tr("todo-seed-call"),
        Title::Group(number) => {
            let number = *number;
            cx.tr_with("todo-new-group", args![number])
        }
        Title::Task(number) => {
            let number = *number;
            cx.tr_with("todo-new-task", args![number])
        }
    }
}

#[derive(Clone, PartialEq)]
struct Model {
    root: Group,
    next_id: u32,
}

impl Model {
    fn seed() -> Self {
        let design = Group {
            id: 5,
            title: Title::Design,
            expanded: true,
            children: vec![Item::Task(Task {
                id: 9,
                title: Title::ReviewDesign,
                done: false,
            })],
        };
        let work = Group {
            id: 3,
            title: Title::Work,
            expanded: true,
            children: vec![
                Item::Task(Task {
                    id: 6,
                    title: Title::PlanRelease,
                    done: false,
                }),
                Item::Group(design),
            ],
        };
        let home = Group {
            id: 4,
            title: Title::Home,
            expanded: true,
            children: vec![
                Item::Task(Task {
                    id: 7,
                    title: Title::BuyGroceries,
                    done: true,
                }),
                Item::Task(Task {
                    id: 8,
                    title: Title::CallDentist,
                    done: false,
                }),
            ],
        };
        Self {
            root: Group {
                id: ROOT_ID,
                title: Title::Root,
                expanded: true,
                children: vec![Item::Group(work), Item::Group(home)],
            },
            next_id: 20,
        }
    }

    fn group_mut(&mut self, id: u32) -> Option<&mut Group> {
        group_mut(&mut self.root, id)
    }

    fn add_task(&mut self, group_id: u32) {
        let number = self.next_id;
        self.next_id += 1;
        if let Some(group) = self.group_mut(group_id) {
            group.children.push(Item::Task(Task {
                id: number,
                title: Title::Task(number),
                done: false,
            }));
        }
    }

    fn add_group(&mut self, group_id: u32) {
        let number = self.next_id;
        self.next_id += 1;
        let group = Group {
            id: number,
            title: Title::Group(number),
            expanded: true,
            children: Vec::new(),
        };
        if let Some(parent) = self.group_mut(group_id) {
            parent.expanded = true;
            parent.children.push(Item::Group(group));
        }
    }

    fn toggle_group(&mut self, id: u32) {
        if let Some(group) = self.group_mut(id) {
            group.expanded = !group.expanded;
        }
    }

    fn toggle_task(&mut self, id: u32) {
        toggle_task(&mut self.root, id);
    }

    fn remove(&mut self, id: u32) {
        remove_item(&mut self.root, id);
    }
}

fn group_mut(group: &mut Group, id: u32) -> Option<&mut Group> {
    if group.id == id {
        return Some(group);
    }
    for item in &mut group.children {
        if let Item::Group(child) = item
            && let Some(found) = group_mut(child, id)
        {
            return Some(found);
        }
    }
    None
}

fn toggle_task(group: &mut Group, id: u32) -> bool {
    for item in &mut group.children {
        match item {
            Item::Task(task) if task.id == id => {
                task.done = !task.done;
                return true;
            }
            Item::Group(child) => {
                if toggle_task(child, id) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn remove_item(group: &mut Group, id: u32) -> bool {
    if let Some(position) = group.children.iter().position(|item| item.id() == id) {
        group.children.remove(position);
        return true;
    }
    for item in &mut group.children {
        if let Item::Group(child) = item
            && remove_item(child, id)
        {
            return true;
        }
    }
    false
}

#[derive(Clone, PartialEq)]
enum Item {
    Task(Task),
    Group(Group),
}

impl Item {
    fn id(&self) -> u32 {
        match self {
            Self::Task(task) => task.id,
            Self::Group(group) => group.id,
        }
    }
}

#[derive(Clone, PartialEq)]
struct Group {
    id: u32,
    title: Title,
    expanded: bool,
    children: Vec<Item>,
}

impl Group {
    fn stats(&self) -> (u32, u32) {
        let mut done = 0;
        let mut total = 0;
        for item in &self.children {
            match item {
                Item::Task(task) => {
                    total += 1;
                    done += u32::from(task.done);
                }
                Item::Group(group) => {
                    let (child_done, child_total) = group.stats();
                    done += child_done;
                    total += child_total;
                }
            }
        }
        (done, total)
    }
}

#[derive(Clone, PartialEq)]
struct Task {
    id: u32,
    title: Title,
    done: bool,
}

#[derive(Clone, PartialEq)]
enum Title {
    Root,
    Work,
    Home,
    Design,
    PlanRelease,
    ReviewDesign,
    BuyGroceries,
    CallDentist,
    Group(u32),
    Task(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_task_lands_inside_the_named_nested_group() {
        let mut model = Model::seed();
        let before = model.root.stats().1;

        model.add_task(5);

        let design = model.group_mut(5).expect("the design group still exists");
        assert!(
            design
                .children
                .iter()
                .any(|item| matches!(item, Item::Task(task) if task.title == Title::Task(20))),
            "the new task belongs to the group that was named"
        );
        assert_eq!(model.root.stats().1, before + 1);
        assert!(
            !model
                .root
                .children
                .iter()
                .any(|item| matches!(item, Item::Task(_))),
            "the task did not land at the root"
        );
    }

    #[test]
    fn removing_a_nested_group_drops_its_subtree() {
        let mut model = Model::seed();
        let before = model.root.stats().1;

        model.remove(5);

        assert!(model.group_mut(5).is_none(), "the group is gone");
        assert_eq!(
            model.root.stats().1,
            before - 1,
            "its review task left with the subtree"
        );
    }
}
