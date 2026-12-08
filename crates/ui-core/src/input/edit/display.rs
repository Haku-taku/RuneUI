use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::TextEditor;
use crate::{TextPosition, TextSelection};

#[derive(Debug)]
pub struct EditorDisplay {
    text: String,
    boundaries: Option<Vec<(usize, usize)>>,
    composition: Option<Range<usize>>,
    caret: TextPosition,
    splice: Option<(Range<usize>, usize)>,
    source_len: usize,
}

impl EditorDisplay {
    pub(super) fn new(
        editor: &TextEditor,
        obscured: bool,
        multiline: bool,
        composition: bool,
    ) -> Self {
        let (source, composing, caret) = if composition {
            editor.displayed()
        } else {
            (
                editor.value.text.clone(),
                None,
                editor.value.selection.caret.offset,
            )
        };
        let splice = composition
            .then_some(editor.composition.as_ref())
            .flatten()
            .map(|composition| {
                (
                    composition.selection.range(),
                    composition.preedit.text.len(),
                )
            });
        let mut display = Self {
            text: source.clone(),
            boundaries: None,
            composition: None,
            caret: TextPosition::new(caret, editor.value.selection.caret.affinity),
            splice,
            source_len: editor.value.text.len(),
        };
        if obscured {
            display.text.clear();
            let mut boundaries = vec![(0, 0)];
            for (offset, grapheme) in source.grapheme_indices(true) {
                if multiline
                    && matches!(
                        grapheme,
                        "\r\n"
                            | "\n"
                            | "\r"
                            | "\u{b}"
                            | "\u{c}"
                            | "\u{0085}"
                            | "\u{2028}"
                            | "\u{2029}"
                    )
                {
                    display.text.push_str(grapheme);
                } else {
                    display.text.push('•');
                }
                boundaries.push((offset + grapheme.len(), display.text.len()));
            }
            display.boundaries = Some(boundaries);
        }
        display.composition =
            composing.map(|range| display.map_display(range.start)..display.map_display(range.end));
        display.caret.offset = display.map_display(caret);
        if display.composition.is_some() {
            display.caret.affinity = crate::TextAffinity::Downstream;
        }
        display
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn composition(&self) -> Option<Range<usize>> {
        self.composition.clone()
    }
    pub fn caret(&self) -> TextPosition {
        self.caret
    }

    fn map_display(&self, offset: usize) -> usize {
        self.boundaries
            .as_ref()
            .map_or(offset.min(self.text.len()), |boundaries| {
                let index = boundaries
                    .partition_point(|(source, _)| *source <= offset)
                    .saturating_sub(1);
                boundaries.get(index).map_or(0, |(_, display)| *display)
            })
    }

    pub fn to_display(&self, mut position: TextPosition) -> TextPosition {
        position.offset = position.offset.min(self.source_len);
        if let Some((range, inserted)) = &self.splice {
            position.offset = if position.offset <= range.start {
                position.offset
            } else if position.offset >= range.end {
                position.offset - range.len() + inserted
            } else {
                range.start
            };
        }
        position.offset = self.map_display(position.offset);
        position
    }

    pub fn to_source(&self, mut position: TextPosition) -> TextPosition {
        position.offset =
            self.boundaries
                .as_ref()
                .map_or(position.offset.min(self.text.len()), |boundaries| {
                    let index = boundaries
                        .partition_point(|(_, display)| *display <= position.offset)
                        .saturating_sub(1);
                    boundaries.get(index).map_or(0, |(source, _)| *source)
                });
        if let Some((range, inserted)) = &self.splice {
            position.offset = if position.offset <= range.start {
                position.offset
            } else if position.offset >= range.start + inserted {
                position.offset - inserted + range.len()
            } else {
                range.start
            };
        }
        position.offset = position.offset.min(self.source_len);
        position
    }

    pub fn selection(&self, selection: TextSelection) -> TextSelection {
        TextSelection::new(
            self.to_display(selection.anchor),
            self.to_display(selection.caret),
        )
    }
}
