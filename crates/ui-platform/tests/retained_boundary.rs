use std::path::{Path, PathBuf};

use syn::visit::Visit;

const RETAINED_SOURCES: &[(&str, &[&str])] = &[
    (
        "ui-core",
        &[
            "view.rs",
            "view",
            "tree/attributes.rs",
            "tree/element.rs",
            "tree/inspect.rs",
            "tree/output.rs",
            "tree/reconcile.rs",
            "tree/reconcile",
            "tree/reference.rs",
            "tree/state.rs",
            "tree/template.rs",
        ],
    ),
    ("ui-host", &["application.rs"]),
    (
        "ui-platform",
        &[
            "application.rs",
            "retained_root.rs",
            "retained_runtime.rs",
            "style_pass.rs",
            "template_frame.rs",
        ],
    ),
];

fn rust_sources(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).expect("read retained source directory") {
            rust_sources(&entry.expect("read retained source entry").path(), files);
        }
    } else if path.extension().is_some_and(|extension| extension == "rs") {
        files.push(path.to_owned());
    }
}

struct Boundary<'a> {
    krate: &'a str,
    violations: Vec<String>,
}

impl Boundary<'_> {
    fn check(&mut self, path: &[String]) {
        let mut segments: Vec<&str> = path.iter().map(String::as_str).collect();
        if segments.first() == Some(&"crate") {
            segments[0] = self.krate;
        }
        let legacy_lane = segments.ends_with(&["Root", "Element"])
            || segments.ends_with(&["Lane", "Element"])
            || segments.last() == Some(&"lower_into");
        let forbidden = legacy_lane
            || match segments.as_slice() {
                ["ui_core", "tree", "slot", name, ..] => {
                    matches!(*name, "SlotFills" | "slot_id" | "*")
                }
                ["ui_core", "reactive", "memo", name, ..] => {
                    matches!(*name, "DeclCache" | "CachedKey" | "*")
                }
                ["ui_core", "tree", name, ..] | ["ui_core", name, ..] => matches!(
                    *name,
                    "Decl"
                        | "NodeData"
                        | "ContainerParams"
                        | "NodeKind"
                        | "Tree"
                        | "SlotFills"
                        | "slot_id"
                        | "DeclCache"
                        | "CachedKey"
                        | "*"
                ),
                ["ui_platform", name, ..] => matches!(
                    *name,
                    "element"
                        | "view"
                        | "App"
                        | "AppLoop"
                        | "Element"
                        | "Container"
                        | "Leaf"
                        | "from_decl"
                        | "WidgetState"
                        | "Change"
                        | "*"
                ),
                [
                    "ui_widgets" | "ui_widgets_md3" | "ui_widgets_fluent" | "ui_widgets_glass",
                    ..,
                ] => true,
                _ => false,
            };
        if forbidden {
            self.violations.push(path.join("::"));
        }
    }

    fn use_tree(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.use_tree(&path.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.use_tree(item, prefix);
                }
            }
            syn::UseTree::Name(name) => {
                prefix.push(name.ident.to_string());
                self.check(prefix);
                prefix.pop();
            }
            syn::UseTree::Rename(rename) => {
                prefix.push(rename.ident.to_string());
                self.check(prefix);
                prefix.pop();
            }
            syn::UseTree::Glob(_) => {
                prefix.push("*".into());
                self.check(prefix);
                prefix.pop();
            }
        }
    }
}

impl<'ast> Visit<'ast> for Boundary<'_> {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.use_tree(&item.tree, &mut Vec::new());
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.check(
            &path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>(),
        );
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        if expression.method == "lower_into" {
            self.violations.push("legacy CSS lower_into call".into());
        }
        syn::visit::visit_expr_method_call(self, expression);
    }
}

#[test]
fn retained_authors_and_runtime_do_not_depend_on_legacy_protocols() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("UI workspace root");
    let mut violations = Vec::new();
    for (krate, sources) in RETAINED_SOURCES {
        let crate_name = krate.replace('-', "_");
        let mut files = Vec::new();
        for source in *sources {
            rust_sources(
                &root.join("crates").join(krate).join("src").join(source),
                &mut files,
            );
        }
        for file in files {
            let source = std::fs::read_to_string(&file).expect("read retained source");
            let syntax = syn::parse_file(&source).expect("parse retained source");
            let mut boundary = Boundary {
                krate: &crate_name,
                violations: Vec::new(),
            };
            boundary.visit_file(&syntax);
            for dependency in boundary.violations {
                violations.push(format!(
                    "{}: {dependency}",
                    file.strip_prefix(root).expect("workspace source").display()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "retained code must not depend on legacy construction or runtime protocols; \
         keep compatibility in the existing adapters:\n{}",
        violations.join("\n")
    );
}
