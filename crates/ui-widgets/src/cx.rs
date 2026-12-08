//! The one build context: engine facts, derived routing queries, and the two writable doors.
//!
//! Everything that used to be four near-duplicate structs (`FrameInfo`, `Fx`, `BuildCtx`,
//! `Frame`) is one type here. A narrower capability is *derived* from it, never declared
//! beside it, so `now` and `scale` can only be wrong in one place.

use std::sync::Arc;

use ui_core::Env;
use ui_core::{AnimSpec, AnimStore, Id, MotionPreference};
use ui_i18n::{Args, Catalog, Msg};

use crate::messages::Messages;
use crate::state::WidgetState;

/// Engine facts for one build, plus what may be written during it.
pub struct Cx<'a, 'b> {
    /// Everything the engine knows and the one door it opens, owned by `ui-core`.
    core: &'b mut ui_core::cx::Cx<'a>,
    env: Arc<Env>,
    /// The scope's typed properties, already merged nearest-wins.
    props: Arc<ui_core::Props>,
    /// Derived from the snapshot, so every node view carries the same answer.
    motion: MotionPreference,
    /// Resolved once per element build; the Env chain is not walked per lookup.
    messages: Option<Arc<dyn Messages>>,
}

/// A message source installed as a property wins over the `Language` parameter.
fn resolve_messages(props: &ui_core::Props, env: &Env) -> Option<Arc<dyn Messages>> {
    props.get::<Arc<dyn Messages>>().cloned().or_else(|| {
        env.find::<Arc<ui_i18n::Language>>()
            .map(|language| language.catalog() as Arc<dyn Messages>)
    })
}

impl<'a, 'b> Cx<'a, 'b> {
    /// Wrap the engine context the app was handed; the widget layer adds scope and state.
    pub fn new(core: &'b mut ui_core::cx::Cx<'a>, env: Arc<Env>) -> Cx<'a, 'b> {
        let props = env.resolved_props();
        let motion = props.get::<MotionPreference>().copied().unwrap_or_default();
        let messages = resolve_messages(&props, &env);
        // The store is the one place every spec passes through: a leg a control
        // declares, a paint transition a declaration states, or CSS's lowering.
        core.anim_mut().set_motion(motion);
        Cx {
            core,
            env,
            props,
            motion,
            messages,
        }
    }

    /// A typed context property for this scope; other properties keep inheriting.
    pub fn context<T: 'static>(&self) -> Option<&T> {
        self.props.get::<T>()
    }

    /// The reduced-motion setting and duration scale in force here.
    pub fn motion(&self) -> MotionPreference {
        self.motion
    }

    /// The logical width of this window.
    pub fn width(&self) -> u32 {
        self.core.width()
    }

    /// The logical height of this window.
    pub fn height(&self) -> u32 {
        self.core.height()
    }

    /// A built-in message: one array index and one refcount bump.
    pub fn t(&self, msg: Msg) -> Arc<str> {
        self.messages().text(msg)
    }

    /// A built-in message with arguments, formatted on demand.
    pub fn t_args(&self, msg: Msg, args: &Args<'_>) -> Arc<str> {
        self.messages().text_with(msg, args)
    }

    /// A civil date in the catalogue's locale, at CLDR's medium length.
    pub fn date(&self, year: i32, month: u8, day: u8) -> Option<Arc<str>> {
        self.messages().date(year, month, day)
    }

    /// The installed messages, or the built-in English one for tests and `Env::root()`.
    pub(crate) fn messages(&self) -> &dyn Messages {
        if let Some(messages) = self.messages.as_deref() {
            return messages;
        }
        static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::warn!("ui-widgets: no i18n source in Env; using built-in English");
        }
        Catalog::english()
    }

    /// A throwaway context for tests: no routing, one frame, its own store.
    pub fn for_test<R>(f: impl FnOnce(&Cx<'_, '_>) -> R) -> R {
        let mut store = ui_core::AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        core.route(ui_core::cx::Routing::default());
        let cx = Cx::new(&mut core, Env::root());
        f(&cx)
    }

    /// The same as `for_test`, for callers that build controls and need `&mut`.
    pub fn for_test_mut<R>(f: impl FnOnce(&mut Cx<'_, '_>) -> R) -> R {
        let mut store = ui_core::AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        core.route(ui_core::cx::Routing::default());
        let mut cx = Cx::new(&mut core, Env::root());
        f(&mut cx)
    }

    /// The engine facts, for code that only needs routing or the clock.
    pub fn core(&self) -> &ui_core::cx::Cx<'a> {
        self.core
    }

    /// The size `block` takes at `max_width`, from the host's own text measurer.
    ///
    /// `None` where no measurer is attached, which is every test context.
    pub fn text_size(
        &self,
        block: &ui_core::text::TextBlock,
        max_width: f32,
    ) -> Option<ui_core::foundation::geom::Size> {
        self.core.text_size(block, max_width)
    }

    /// The layout `block` takes at `max_width`, for a caller that needs its baseline.
    pub fn text_layout(
        &self,
        block: &ui_core::text::TextBlock,
        max_width: f32,
    ) -> Option<std::sync::Arc<ui_core::text::InlineLayout>> {
        self.core.text_layout(block, max_width)
    }

    /// The rect `id` took in the last layout, for a control that measures its siblings.
    ///
    /// `None` before the first layout, or when the host attached no retained tree.
    pub fn rect_of(&self, id: Id) -> Option<ui_core::foundation::geom::Rect> {
        self.core.rect_of(id)
    }

    /// The same frame under a narrower scope; store, clock and routing are shared.
    pub fn at_scope<'c>(&'c mut self, env: Arc<Env>) -> Cx<'a, 'c> {
        let props = env.resolved_props();
        let motion = props.get::<MotionPreference>().copied().unwrap_or_default();
        let messages = resolve_messages(&props, &env);
        Cx {
            core: &mut *self.core,
            env,
            props,
            motion,
            messages,
        }
    }

    /// Turn a control into an engine element bound to the scope in force here.
    pub fn element(
        &self,
        control: Box<dyn crate::widget::Widget>,
    ) -> Box<dyn ui_platform::Element> {
        Box::new(crate::styled::Styled::new(control, self.env.clone()))
    }

    /// The same, marked with the facts a sheet selects it by.
    ///
    /// The sheets themselves come from the scope: install them with
    /// [`ui_css::sheet_layer`]. An unmarked element is not selectable.
    pub fn element_with(
        &self,
        control: Box<dyn crate::widget::Widget>,
        style: ui_css::ElementStyle,
    ) -> Box<dyn ui_platform::Element> {
        Box::new(crate::styled::Styled::new(control, self.env.clone()).with_style(style))
    }

    /// Run a closure over a context of the same frame, for building a subtree once.
    pub fn with_cx<R>(&mut self, f: impl FnOnce(&Cx<'_, '_>) -> R) -> R {
        let env = self.env.clone();
        let props = env.resolved_props();
        let motion = props.get::<MotionPreference>().copied().unwrap_or_default();
        let messages = resolve_messages(&props, &env);
        let cx = Cx {
            core: &mut *self.core,
            env,
            props,
            motion,
            messages,
        };
        f(&cx)
    }

    pub fn now(&self) -> f64 {
        self.core.now()
    }

    pub fn scale(&self) -> f32 {
        self.core.scale()
    }

    /// This node's interaction state.
    pub fn state(&self, id: Id) -> WidgetState {
        WidgetState::of(self.core(), id)
    }

    /// The scope in force, for a style to resolve its parameters against.
    pub fn env(&self) -> &Env {
        &self.env
    }

    /// The scope as a handle, for code that needs to share or re-layer it.
    pub fn env_handle(&self) -> &Arc<Env> {
        &self.env
    }

    /// Scene `id` to one node: animation writes and state reads are all it exposes.
    pub fn at(&mut self, id: Id) -> NodeCx<'_> {
        let state = self.state(id);
        let scale = self.core.scale();
        // The clock is snapshotted, not recorded: the values derived from it are recorded
        // per animation below, which is what actually decides whether the decl changed.
        let now = self.core.clock();
        let rec = self.core.recorder_handle();
        // Text editing facts belong to the node being built, so they are snapshotted here;
        // a control must not have to reach past its own node view for its own caret.
        let caret = self.core.caret_for(id);
        let preedit = self.core.preedit_for(id);
        let selection = self.core.selection_for(id);
        let motion = self.motion;
        NodeCx {
            id,
            state,
            scale,
            now,
            motion,
            anim: self.core.anim_mut(),
            rec: Some(rec),
            caret,
            preedit,
            selection,
        }
    }
}

/// One node's slice of the build: its state, and the animations it owns.
pub struct NodeCx<'a> {
    id: Id,
    state: WidgetState,
    scale: f32,
    motion: MotionPreference,
    anim: &'a mut ui_core::AnimStore,
    now: f64,
    /// Where animation reads are recorded, so a cached subtree can tell it went stale.
    rec: Option<std::rc::Rc<std::cell::RefCell<ui_core::reactive::memo::Recorder>>>,
    /// This node's caret, composition and selection, as the engine holds them.
    caret: Option<usize>,
    preedit: Option<ui_core::input::ime::Preedit>,
    selection: Option<ui_core::TextSelection>,
}

impl<'a> NodeCx<'a> {
    /// Build a node view directly from the pieces the engine context holds.
    pub fn new(id: Id, state: WidgetState, scale: f32, now: f64, anim: &'a mut AnimStore) -> Self {
        Self {
            id,
            state,
            scale,
            motion: MotionPreference::default(),
            anim,
            now,
            rec: None,
            caret: None,
            preedit: None,
            selection: None,
        }
    }

    /// The reduced-motion setting this node drives its animations under.
    pub fn motion(&self) -> MotionPreference {
        self.motion
    }

    /// This node's caret offset, when it holds focus.
    pub fn caret(&self) -> Option<usize> {
        self.caret
    }

    /// The input method's composition for this node, never merged into the buffer.
    pub fn preedit(&self) -> Option<&ui_core::input::ime::Preedit> {
        self.preedit.as_ref()
    }

    /// This node's text selection, when it has one.
    pub fn selection(&self) -> Option<ui_core::TextSelection> {
        self.selection
    }

    fn record(&self, dep: ui_core::Dep) {
        if let Some(rec) = self.rec.as_ref()
            && let Ok(mut rec) = rec.try_borrow_mut()
        {
            rec.push(dep);
        }
    }

    pub fn id(&self) -> Id {
        self.id
    }

    /// Interaction state of the node being built.
    pub fn state(&self) -> WidgetState {
        self.state
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The frame's time in seconds, for a widget that turns a delta into a rate.
    pub fn now(&self) -> f64 {
        self.now
    }

    /// Drive one atomic animation instance and read what to draw this frame.
    pub fn animate(&mut self, id: Id, target: f32, spec: AnimSpec) -> f32 {
        let v = self.anim.animate(id, target, spec, self.now);
        self.record(ui_core::Dep::Anim {
            id,
            target,
            spec,
            value: v,
        });
        v
    }

    /// Drive one spring instance in engine seconds; its velocity is units per second.
    ///
    /// The spring keeps the frame loop awake until it rests, so it never freezes mid-ring.
    pub fn spring(
        &mut self,
        id: Id,
        target: f32,
        stiffness: f32,
        damping: f32,
    ) -> ui_core::reactive::anim::SpringState {
        let state = self.anim.spring(id, target, stiffness, damping, self.now);
        self.record(ui_core::Dep::Value { id, value: state.x });
        state
    }

    /// The spring's current value, unadvanced: for choosing which spring to hand it to.
    pub fn spring_value(&self, id: Id) -> Option<f32> {
        self.anim.spring_value(id).map(|s| s.x)
    }

    /// Drop a spring so the next drive starts at its target, not on the old trajectory.
    pub fn forget_spring(&mut self, id: Id) {
        self.anim.forget_spring(id);
    }

    /// [`spring`](Self::spring) that starts at `hint` units/s when the target changes.
    pub fn spring_hinted(
        &mut self,
        id: Id,
        target: f32,
        stiffness: f32,
        damping: f32,
        hint: f32,
    ) -> ui_core::reactive::anim::SpringState {
        let state = self
            .anim
            .spring_hinted(id, target, stiffness, damping, hint, self.now);
        self.record(ui_core::Dep::Value { id, value: state.x });
        state
    }

    /// Drive a colour; the engine carries the blend on one clock.
    pub fn animate_colour(
        &mut self,
        id: Id,
        target: ui_core::foundation::geom::Color,
        spec: AnimSpec,
    ) -> ui_core::foundation::geom::Color {
        let v = self.anim.animate_colour(id, target, spec, self.now);
        self.record(ui_core::Dep::AnimColour {
            id,
            target,
            spec,
            value: v,
        });
        v
    }

    /// Drive a parameter along keyframes; the last stop is its target.
    pub fn animate_stops(
        &mut self,
        id: Id,
        stops: &[ui_core::reactive::anim::Stop],
        spec: AnimSpec,
    ) -> f32 {
        let v = self.anim.animate_stops(id, stops, spec, self.now);
        self.record(ui_core::Dep::AnimStops {
            id,
            stops: stops.to_vec(),
            spec,
            value: v,
        });
        v
    }

    /// The current value without asking it to move.
    pub fn value(&self, id: Id) -> f32 {
        let v = self.anim.value(id, self.now).unwrap_or(0.0);
        self.record(ui_core::Dep::Value { id, value: v });
        v
    }

    /// Seconds since this id first asked: a loop's own clock, zero on the first frame.
    ///
    /// Reading it asks for every frame; a control that stops reading stops asking.
    pub fn age(&mut self, id: Id) -> f32 {
        let age = self.anim.age(id, self.now) as f32;
        self.record(ui_core::Dep::Age { id, age });
        age
    }

    /// Forget an id's age, so the next [`age`] read counts from zero: a gesture that
    /// ended must not leave its clock running into the next one.
    pub fn forget_age(&mut self, id: Id) {
        self.anim.forget_age(id);
    }

    /// One instance's state; read it *after* retargeting so it describes this frame.
    pub fn status(&self, id: Id) -> Option<ui_core::reactive::anim::Status> {
        let status = self.anim.status(id, self.now);
        self.record(ui_core::Dep::Status { id, status });
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests hold the engine context on the stack so both lives are concrete.
    fn wrap<'a>(core: &'a mut ui_core::cx::Cx<'a>, env: Arc<Env>) -> Cx<'a, 'a> {
        Cx::new(core, env)
    }

    #[test]
    fn a_catalog_on_the_env_reaches_the_widget_context() {
        // The Env layer is the only wiring point; a widget asks `cx`, never a global.
        let zh: ui_i18n::LanguageIdentifier = "zh-CN".parse().expect("zh-CN");
        let language =
            ui_i18n::Language::builtin(ui_i18n::LanguageChoice::Fixed(zh), &[]).expect("language");
        let env = Env::with(Some(Env::root()), language);
        let mut anim = AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let cx = wrap(&mut core, env);
        assert_eq!(&*cx.t(ui_i18n::Msg::MD3_DATE_PICKER_HEADER), "选择日期");
        let mut args = ui_i18n::Args::new();
        args.set("count", 3);
        assert_eq!(
            &*cx.t_args(ui_i18n::Msg::WIDGETS_LIST_SELECTED_COUNT, &args),
            "已选择 3 个项目"
        );
    }

    #[test]
    fn a_context_property_is_read_at_the_nearest_scope() {
        #[derive(Debug, PartialEq)]
        struct Accent(u32);
        #[derive(Debug, PartialEq)]
        struct Scale(f32);

        let mut base = ui_core::Props::new();
        base.set(Accent(1)).set(Scale(1.5));
        let root = Env::with_props(Some(Env::root()), (), base);

        let mut anim = AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let mut cx = wrap(&mut core, root.clone());
        assert_eq!(cx.context::<Accent>(), Some(&Accent(1)));
        assert_eq!(cx.context::<Scale>(), Some(&Scale(1.5)));

        let mut over = ui_core::Props::new();
        over.set(Accent(2));
        let narrower = Env::with_props(Some(root), (), over);
        let scoped = cx.at_scope(narrower);
        assert_eq!(scoped.context::<Accent>(), Some(&Accent(2)));
        assert_eq!(
            scoped.context::<Scale>(),
            Some(&Scale(1.5)),
            "a property the inner scope leaves unset keeps inheriting"
        );
        assert_eq!(scoped.context::<u8>(), None);
    }

    #[test]
    fn a_motion_preference_property_reaches_every_node_view() {
        let mut props = ui_core::Props::new();
        props.set(MotionPreference::new(true, 0.5));
        let env = Env::with_props(Some(Env::root()), (), props);

        let mut anim = AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let mut cx = wrap(&mut core, env);
        assert_eq!(cx.motion(), MotionPreference::new(true, 0.5));
        let value_id = Id::str("value");
        let spec = AnimSpec::new(0.3, ui_core::reactive::anim::Easing::Linear);
        let landed = cx.at(Id::str("button")).animate(value_id, 1.0, spec);
        assert_eq!(
            landed, 1.0,
            "the store the build context installs lands a reduced-motion leg at once"
        );
    }

    #[test]
    fn an_installed_message_source_wins_over_the_language_parameter() {
        struct Stub;
        impl Messages for Stub {
            fn text(&self, _: Msg) -> Arc<str> {
                Arc::from("stub")
            }
            fn text_with(&self, _: Msg, _: &Args<'_>) -> Arc<str> {
                Arc::from("stub")
            }
            fn date(&self, _: i32, _: u8, _: u8) -> Option<Arc<str>> {
                None
            }
        }

        let zh: ui_i18n::LanguageIdentifier = "zh-CN".parse().expect("zh-CN");
        let language =
            ui_i18n::Language::builtin(ui_i18n::LanguageChoice::Fixed(zh), &[]).expect("language");
        let parent = Env::with(Some(Env::root()), language);
        let mut props = ui_core::Props::new();
        let source: Arc<dyn Messages> = Arc::new(Stub);
        props.set(source);
        let env = Env::with_props(Some(parent), (), props);

        let mut anim = AnimStore::new();
        let mut core = ui_core::cx::Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let cx = wrap(&mut core, env);
        assert_eq!(&*cx.t(ui_i18n::Msg::MD3_DATE_PICKER_HEADER), "stub");
    }
}
