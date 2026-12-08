use super::*;
use crate::input::edit::{Editor, InputFilter, TextEditor};
use crate::reactive::signal::Signal;
use crate::render::draw::Caret;
use crate::render::selection::SelectionPrim;

pub(crate) struct Editable {
    pub initial: String,
    pub multiline: bool,
    pub read_only: bool,
    pub keymap: crate::input::edit::EditorKeymap,
    pub purpose: crate::input::ime::ContentPurpose,
    pub obscured: Option<bool>,
    pub model: Option<Signal<TextEditor>>,
    pub placeholder: String,
    pub on_input: Option<Rc<dyn Fn(String)>>,
    pub filter: Option<InputFilter>,
}

pub(crate) struct EditableState {
    editor: Editor,
    paragraph: Paragraph,
    paragraph_state: ParagraphState,
    hint: Paragraph,
    hint_state: ParagraphState,
    hint_style: ContentStyle,
    text_style: crate::style::TextStyleValues,
    ink: Option<Color>,
    version: Option<((u64, u64), u64)>,
    placeholder: String,
    multiline: bool,
}

impl Editable {
    fn geometry(
        &self,
        state: &EditableState,
        rect: Rect,
        inset: Insets,
    ) -> crate::text::TextGeometry {
        let height = (rect.size.h - inset.top - inset.bottom).max(0.0);
        crate::text::TextGeometry {
            block: state.paragraph_state.block.clone(),
            layout: state.paragraph_state.lines.clone(),
            origin: Point::new(rect.min_x() + inset.left, rect.min_y() + inset.top),
            max_width: resolve_wrap_width(state.paragraph_state.wrap_width, rect.size.w, inset),
            height: if self.multiline {
                state
                    .paragraph_state
                    .lines
                    .as_ref()
                    .map_or(height, |layout| height.min(layout.height))
            } else {
                height
            },
        }
    }

    fn paragraph(&self, editor: &Editor) -> Paragraph {
        let displayed = editor.display();
        self.text_paragraph(displayed.text())
    }

    fn text_paragraph(&self, text: &str) -> Paragraph {
        let mut block = TextBlock::plain(text, crate::text::TextStyle::default());
        if self.multiline {
            block.overflow_wrap = crate::text::OverflowWrap::BreakWord;
        }
        block.base_style = Some(crate::text::TextStyle::default());
        let paragraph =
            Paragraph::with_stated(block, Color::BLACK, vec![StatedTextStyle::default()]);
        if self.multiline {
            paragraph
        } else {
            paragraph.nowrap()
        }
    }

    fn configure(&self, editor: &mut Editor) {
        editor.set_multiline(self.multiline);
        editor.set_read_only(self.read_only);
        editor.set_keymap(self.keymap.clone());
        editor.configure_display(self.purpose, self.obscured);
        editor.on_input = self.on_input.clone();
        editor.filter = self.filter.clone();
    }
}

impl Content for Editable {
    type State = EditableState;

    fn style_parts(&self) -> &[StylePart] {
        const PARTS: &[StylePart] = &[StylePart {
            id: PLACEHOLDER,
            needs: crate::style::StyleNeeds::TEXT
                .union(crate::style::StyleNeeds::INK)
                .union(crate::style::StyleNeeds::OPACITY),
        }];
        PARTS
    }

    fn presentation_states(
        &self,
        state: &Self::State,
    ) -> (crate::view::ControlState, crate::view::ControlState) {
        let owned = crate::view::ControlState::PLACEHOLDER_SHOWN;
        (
            owned,
            if !self.placeholder.is_empty() && state.editor.display().text().is_empty() {
                owned
            } else {
                crate::view::ControlState::NONE
            },
        )
    }

    fn create_state(&self) -> Self::State {
        let mut editor = self
            .model
            .clone()
            .map_or_else(|| Editor::local(&self.initial), Editor::from_signal);
        self.configure(&mut editor);
        let paragraph = self.paragraph(&editor);
        let paragraph_state = paragraph.create_state();
        let hint = self.text_paragraph(&self.placeholder);
        let hint_state = hint.create_state();
        let version = (editor.version(), editor.configuration());
        EditableState {
            editor,
            paragraph,
            paragraph_state,
            hint,
            hint_state,
            hint_style: Default::default(),
            version: Some(version),
            placeholder: self.placeholder.clone(),
            multiline: self.multiline,
            text_style: Default::default(),
            ink: None,
        }
    }

    fn update_state(&self, previous: &Self, state: &mut Self::State) -> ContentChanges {
        if self.model != previous.model {
            state.editor.set_focused(false);
            state.editor.update(|editor| editor.set_preedit(None));
            state.editor = self
                .model
                .clone()
                .map_or_else(|| Editor::local(&self.initial), Editor::from_signal);
            state.version = None;
        }
        self.configure(&mut state.editor);
        self.sync_state(state)
    }

    fn editor(&self, state: &Self::State) -> Option<Editor> {
        Some(state.editor.clone())
    }

    fn editor_geometry(
        &self,
        state: &Self::State,
        rect: Rect,
        inset: Insets,
    ) -> Option<crate::text::TextGeometry> {
        Some(self.geometry(state, rect, inset))
    }

    fn sync_state(&self, state: &mut Self::State) -> ContentChanges {
        let version = (state.editor.version(), state.editor.configuration());
        if state.version == Some(version)
            && state.placeholder == self.placeholder
            && state.multiline == self.multiline
        {
            return ContentChanges::empty();
        }
        let paragraph = self.paragraph(&state.editor);
        let changed = paragraph.update_state(&state.paragraph, &mut state.paragraph_state);
        state.paragraph = paragraph;
        let hint = self.text_paragraph(&self.placeholder);
        let hint_changed = hint.update_state(&state.hint, &mut state.hint_state);
        state.hint = hint;
        state.version = Some(version);
        state.placeholder = self.placeholder.clone();
        state.multiline = self.multiline;
        state.hint_state.set_ink(state.hint_style.ink.or(state.ink));
        let mut hint_text = state.text_style.clone();
        hint_text.overlay(&state.hint_style.text);
        let hint_styled = state.hint_state.apply_text_style(&hint_text);
        state.paragraph_state.set_ink(state.ink);
        let styled = state.paragraph_state.apply_text_style(&state.text_style);
        let mut changes =
            changed | hint_changed | ContentChanges::PAINT | ContentChanges::INTERACTION;
        if hint_styled || styled {
            changes |= ContentChanges::LAYOUT;
        }
        changes
    }

    fn measure(&self, state: &mut Self::State, ctx: &mut MeasureCtx<'_>) -> Measured {
        let measured = state.paragraph.measure(&mut state.paragraph_state, ctx);
        if !self.placeholder.is_empty() && state.editor.display().text().is_empty() {
            state.hint.measure(&mut state.hint_state, ctx);
        }
        measured
    }

    fn paint(&self, state: &Self::State, ctx: &mut PaintCtx<'_>) {
        let ink = ctx.color.unwrap_or(state.paragraph_state.ink);
        let display = state.editor.display();
        let composing = display.composition();
        let caret = display.caret();
        let selection = display.selection(state.editor.with(|editor| editor.value().selection));
        ctx.list.push_clip(
            Rect::new(
                ctx.rect.min_x() + ctx.padding.left,
                ctx.rect.min_y() + ctx.padding.top,
                (ctx.rect.size.w - ctx.padding.left - ctx.padding.right).max(0.0),
                (ctx.rect.size.h - ctx.padding.top - ctx.padding.bottom).max(0.0),
            ),
            crate::Corners::ZERO,
        );
        if !self.placeholder.is_empty() && display.text().is_empty() {
            let opacity = state.hint_style.opacity.unwrap_or(1.0);
            let layered = opacity != 1.0;
            if layered {
                ctx.list.push_layer(
                    ctx.rect,
                    vec![crate::render::effect::Effect::opacity(opacity)],
                    crate::Corners::ZERO,
                );
            }
            let hint_wrap =
                resolve_wrap_width(state.hint_state.wrap_width, ctx.rect.size.w, ctx.padding);
            let decorations = std::mem::take(&mut ctx.decorations);
            let hint = push_text(
                ctx,
                &state.hint_state.block,
                state.hint_state.ink,
                state.hint_state.lines.clone(),
                hint_wrap,
                None,
                None,
                None,
            );
            if self.multiline
                && let Some(text) = ctx.list.prims.texts.get_mut(hint as usize)
                && let Some(layout) = &text.layout
            {
                text.height = text.height.min(layout.height);
            }
            ctx.decorations = decorations;
            if layered {
                ctx.list.pop_layer();
            }
        }
        let geometry = self.geometry(state, ctx.rect, ctx.padding);
        let primitive = ctx.list.push_text(
            ctx.owner,
            TextPrim {
                decorations: ctx.decorations.clone(),
                block: geometry.block,
                origin: geometry.origin,
                max_width: geometry.max_width,
                layout: geometry.layout,
                height: geometry.height,
                ink,
                caret: state.editor.focused().then_some(Caret {
                    offset: caret.offset,
                    affinity: if composing.is_some() {
                        crate::TextAffinity::Downstream
                    } else {
                        selection.caret.affinity
                    },
                    color: ink,
                }),
                selection: (state.editor.focused()
                    && composing.is_none()
                    && !selection.is_collapsed())
                .then(|| SelectionPrim {
                    range: selection.range(),
                    fill: Color::rgba(0.2, 0.45, 0.9, 0.3),
                    painter: None,
                }),
                composing,
                zoom: None,
                shape_scale: 1.0,
            },
        );
        ctx.list.editing_texts.insert(ctx.owner, primitive);
        ctx.list.pop_clip();
    }

    fn inline_layout<'state>(
        &self,
        state: &'state Self::State,
    ) -> Option<&'state Arc<InlineLayout>> {
        state.paragraph_state.lines.as_ref()
    }

    fn wrap_width(&self, state: &Self::State) -> Option<WrapWidth> {
        state.paragraph_state.wrap_width
    }

    fn size_class(&self, _state: &Self::State, size_class: SizeClass) -> SizeClass {
        text_size_class(size_class)
    }

    fn apply_style(&self, state: &mut Self::State, styles: &ContentStyles<'_>) -> ContentChanges {
        state.text_style = styles.own.text.clone();
        state.ink = styles.own.ink;
        state.hint_style = styles
            .part(PLACEHOLDER)
            .cloned()
            .unwrap_or_else(|| styles.own.clone());
        let mut hint_text = styles.own.text.clone();
        hint_text.overlay(&state.hint_style.text);
        state.hint_state.set_ink(state.hint_style.ink.or(state.ink));
        let hint_changed = state.hint_state.apply_text_style(&hint_text);
        state.paragraph_state.set_ink(state.ink);
        let changed = state.paragraph_state.apply_text_style(&styles.own.text);
        let mut changes = ContentChanges::PAINT;
        if changed || hint_changed {
            changes |= ContentChanges::LAYOUT;
        }
        changes
    }
}
