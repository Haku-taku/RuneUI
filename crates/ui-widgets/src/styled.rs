//! Bridges a style-aware control to the engine's element contract.

use std::sync::Arc;

use ui_core::Decl;
use ui_core::Env;
use ui_core::foundation::geom::{Rect, Size};
use ui_core::input::change::Change;

use crate::cx::Cx;
use crate::widget::Widget;

/// A control plus the scope it was built under, as the engine sees it.
pub struct Styled {
    control: Box<dyn Widget>,
    env: Arc<Env>,
    /// The element facts a sheet selects it by; `None` keeps it out of matching.
    style: Option<ui_css::ElementStyle>,
}

impl Styled {
    pub fn new(control: Box<dyn Widget>, env: Arc<Env>) -> Self {
        Self {
            control,
            env,
            style: None,
        }
    }

    /// Mark this control for selectors; the sheets must be on the scope.
    pub fn with_style(mut self, style: ui_css::ElementStyle) -> Self {
        self.style = Some(style);
        self
    }
}

impl ui_platform::Element for Styled {
    fn decl(&self, core: &mut ui_core::cx::Cx<'_>) -> Decl {
        // The committed routing still describes last frame's tree: a control the app just
        // re-enabled would read itself inert and stay faded one frame. The declaration this
        // build produced, plus the inertness its containers declared, is the current fact.
        let inherited = core.inherited_disabled();
        let cx = Cx::new(core, self.env.clone());
        let mut decl = self.control.decl(&cx);
        let disabled = inherited || decl.disabled;
        // Read the selection facts while the widget context is alive; the engine
        // context is borrowed exclusively from here on.
        let selection = self.style.as_ref().map(|_| {
            let state = cx.state(decl.id);
            let viewport = Size::new(cx.core().width() as f32, cx.core().height() as f32);
            (state_set(&state, disabled), viewport)
        });
        core.note_disabled(decl.id, disabled);
        // A control that paints its own disabled colours must not be faded again.
        if disabled && !self.control.handles_disabled() {
            let base = decl_opacity(&decl);
            decl = decl.opacity(base * DISABLED_OPACITY);
        }
        // A sheet is an author style: it lands after the control's own look and the
        // engine's inertness fade, so `:disabled` can state the result it wants.
        if let (Some(style), Some((states, viewport))) = (&self.style, selection)
            && let Some(computed) =
                ui_css::cascade_element(&self.env, style, states, Some(viewport))
        {
            computed.lower_into(&mut decl);
        }
        decl
    }

    fn cache_key(&self) -> Option<ui_core::CachedKey> {
        // A marked control resolves against this frame's routing and its ancestry;
        // the control's own fingerprint cannot prove either, so it rebuilds until
        // the computed-style cache exists.
        if self.style.is_some() {
            return None;
        }
        // The scope travels in `env`; the app announces a theme change by invalidating
        // declarations, which is the same contract the engine already documents.
        self.control.cache_key()
    }

    fn change(&self, state: &ui_platform::WidgetState, bounds: Rect) -> Option<Change> {
        // One choke point: an inert control never reports, whatever its own code says.
        if state.disabled {
            return None;
        }
        self.control.change(state, bounds)
    }
}

/// Reference opacity for disabled content: MD3 states `onSurface` at 38%.
const DISABLED_OPACITY: f32 = 0.38;

/// The root's own group opacity, so the fade composes with what the control already set.
fn decl_opacity(decl: &Decl) -> f32 {
    decl.data.params().map(|p| p.opacity).unwrap_or(1.0)
}

/// The pseudo-classes this frame's routing and declaration make true.
///
/// `disabled` is the folded flag the build just produced, not the committed one,
/// so a control enabled this frame already looks enabled to `:disabled`.
fn state_set(state: &ui_platform::WidgetState, disabled: bool) -> ui_css::StateSet {
    use ui_css::StateSet;
    let mut set = StateSet::NONE;
    if state.hovered {
        set = set.union(StateSet::HOVER);
    }
    if state.pressed {
        set = set.union(StateSet::ACTIVE);
    }
    if state.focused {
        set = set.union(StateSet::FOCUS);
    }
    if state.focus_visible {
        set = set.union(StateSet::FOCUS_VISIBLE);
    }
    if state.selected {
        set = set.union(StateSet::SELECTED);
    }
    if disabled {
        set = set.union(StateSet::DISABLED);
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_core::{Id, NodeKind};
    use ui_platform::Element;

    struct Block {
        id: Id,
        disabled: bool,
        self_drawn: bool,
    }

    impl Block {
        fn new(self_drawn: bool, disabled: bool) -> Self {
            Self {
                id: Id::str("x"),
                disabled,
                self_drawn,
            }
        }
    }

    impl Widget for Block {
        fn decl(&self, _cx: &Cx<'_, '_>) -> Decl {
            Decl::container(self.id, NodeKind::Box)
                .sense(ui_core::Sense::HOVER)
                .disabled(self.disabled)
        }

        fn handles_disabled(&self) -> bool {
            self.self_drawn
        }
    }

    #[test]
    fn a_control_that_handles_disabled_is_not_faded_a_second_time() {
        // The whole point of `handles_disabled`: a control that already paints 12%/38% must
        // reach the engine at full opacity, or it is dimmed twice.
        let opacity = |d: &Decl| d.data.params().map(|p| p.opacity).unwrap_or(1.0);
        let run = |widget: Box<dyn Widget>, stale: bool, scope: bool| {
            let mut store = ui_core::AnimStore::new();
            let mut core = ui_core::cx::Cx::new(&mut store, 0, 100, 100, 0.0, 0.0, 1.0, None);
            if stale {
                core.route(ui_core::cx::Routing {
                    disabled: vec![Id::str("x")],
                    ..ui_core::cx::Routing::default()
                });
            }
            let styled = Styled::new(widget, Env::root());
            let decl = if scope {
                core.with_disabled_scope(true, |core| styled.decl(core))
            } else {
                styled.decl(&mut core)
            };
            opacity(&decl)
        };
        assert!(
            (run(Box::new(Block::new(true, true)), false, false) - 1.0).abs() < 1e-6,
            "a self-drawing control keeps its opacity"
        );
        assert!(
            (run(Box::new(Block::new(false, true)), false, false) - 0.38).abs() < 1e-6,
            "a plain control that declares itself inert fades to 38%"
        );
        assert!(
            (run(Box::new(Block::new(false, true)), false, true) - 0.38).abs() < 1e-6,
            "an inert container fades the plain controls inside it"
        );
        // The bug this pins: the fade read the committed routing, so a control the same
        // build just enabled stayed faded until a second frame committed the change.
        assert!(
            (run(Box::new(Block::new(false, false)), true, false) - 1.0).abs() < 1e-6,
            "last frame's inertness must not fade a control this build enabled"
        );
    }

    #[test]
    fn a_marked_control_takes_its_style_from_the_scope_sheet() {
        use ui_core::Color;
        use ui_css::{
            Compound, DeclarationBuilder, ElementStyle, Origin, Selector, StyleEnv, StyleSheet,
        };

        const RED: Color = Color::rgb(1.0, 0.0, 0.0);
        let sheet = StyleSheet::builder(Origin::App)
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(RED)
            })
            .rule(
                Selector::class("panel").descendant(Compound::class("card")),
                |rules: DeclarationBuilder| rules.opacity(0.5),
            )
            .build();

        // The only difference between the two runs is the element layer above the
        // control: a descendant selector has to walk the Env chain to see it.
        let run = |ancestor: bool| {
            let sheets = ui_css::sheet_layer(
                Some(Env::root()),
                StyleEnv::new().sheet(std::sync::Arc::new(sheet.clone())),
            );
            let env = if ancestor {
                ui_css::element_layer(Some(sheets), ElementStyle::new().class("panel"))
            } else {
                sheets
            };
            let styled = Styled::new(Box::new(Block::new(false, false)), env)
                .with_style(ElementStyle::new().class("card"));
            let mut store = ui_core::AnimStore::new();
            let mut core = ui_core::cx::Cx::new(&mut store, 0, 100, 100, 0.0, 0.0, 1.0, None);
            let decl = styled.decl(&mut core);
            (decl.declared_paint().fill, decl.paint.opacity)
        };

        let (fill, opacity) = run(false);
        assert_eq!(fill, RED, "a marked control matches its own class");
        assert_eq!(
            opacity, None,
            "a descendant rule must not match without an ancestor layer"
        );

        let (fill, opacity) = run(true);
        assert_eq!(fill, RED);
        assert_eq!(
            opacity,
            Some(0.5),
            "the element layer above the control feeds the selector path"
        );
    }
}
