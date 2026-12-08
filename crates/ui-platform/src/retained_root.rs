use ui_core::{Cx, view::View};

use crate::application::{CloseContext, CloseDecision, CloseRequest};

type Initializer = Box<dyn FnOnce(&mut Cx<'_>) -> View>;
type CompatibilityBuild = Box<dyn FnMut(&mut Cx<'_>) -> View>;

pub(crate) enum RetainedRoot {
    Owned {
        initialize: Option<Initializer>,
        declaration: View,
        committed: Option<Box<dyn FnMut(crate::application::WindowInfo)>>,
        close: Option<CloseContext>,
    },
    Compatibility(CompatibilityBuild),
}

impl<Build> From<Build> for RetainedRoot
where
    Build: FnOnce(&mut Cx<'_>) -> View + 'static,
{
    fn from(initialize: Build) -> Self {
        Self::Owned {
            initialize: Some(Box::new(initialize)),
            declaration: View::empty(),
            committed: None,
            close: None,
        }
    }
}

impl RetainedRoot {
    pub(crate) fn with_commit(
        mut self,
        commit: impl FnMut(crate::application::WindowInfo) + 'static,
    ) -> Self {
        if let Self::Owned { committed, .. } = &mut self {
            *committed = Some(Box::new(commit));
        }
        self
    }

    pub(crate) fn committed(&mut self, size: (u32, u32), scale: f32) {
        if let Self::Owned {
            initialize: None,
            committed: Some(commit),
            ..
        } = self
        {
            commit(crate::application::WindowInfo {
                size: ui_core::Size::new(size.0 as f32, size.1 as f32),
                scale,
            });
        }
    }

    pub(crate) fn compatibility(build: CompatibilityBuild) -> Self {
        Self::Compatibility(build)
    }

    pub(crate) fn with_close(mut self, close: CloseContext) -> Self {
        if let Self::Owned { close: slot, .. } = &mut self {
            *slot = Some(close);
        }
        self
    }

    pub(crate) fn negotiate_close(&mut self, request: &CloseRequest) -> CloseDecision {
        match self {
            Self::Owned {
                close: Some(close), ..
            } => close.negotiate(request),
            Self::Owned { close: None, .. } | Self::Compatibility(_) => CloseDecision::Accept,
        }
    }

    pub(crate) fn declare(&mut self, cx: &mut Cx<'_>) -> View {
        match self {
            Self::Owned {
                initialize,
                declaration,
                ..
            } => {
                if let Some(initialize) = initialize.take() {
                    *declaration = initialize(cx);
                    if cx.has_root_external_dependencies() {
                        log::warn!(
                            "ui-platform: external reads in a one-shot root cannot refresh; move the read into a component"
                        );
                    }
                }
                declaration.clone()
            }
            Self::Compatibility(build) => build(cx),
        }
    }
}
