use super::grapheme;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

#[cfg(not(feature = "icu-segmentation"))]
fn raw_boundaries(text: &str) -> Vec<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    text.split_word_bound_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect()
}

#[cfg(feature = "icu-segmentation")]
fn raw_boundaries(text: &str) -> Vec<usize> {
    icu_segmenter::WordSegmenter::new_auto(Default::default())
        .segment_str(text)
        .collect()
}

fn boundaries(text: &str) -> Vec<usize> {
    let legal: Vec<usize> = grapheme::clusters(text)
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect();
    raw_boundaries(text)
        .into_iter()
        .filter(|offset| legal.binary_search(offset).is_ok())
        .collect()
}

pub(super) fn containing(text: &str, offset: usize) -> std::ops::Range<usize> {
    let offset = grapheme::snap(text, offset);
    let bounds = boundaries(text);
    let end = bounds.partition_point(|boundary| *boundary <= offset);
    let start = bounds.get(end.saturating_sub(1)).copied().unwrap_or(0);
    if let Some(end) = bounds.get(end) {
        start..*end
    } else {
        bounds.get(end.saturating_sub(2)).copied().unwrap_or(0)..text.len()
    }
}

fn hard_break(character: char) -> bool {
    matches!(
        character,
        '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn eligible(text: &str, offset: usize, forward: bool) -> bool {
    let before = text
        .get(..offset)
        .and_then(|prefix| prefix.chars().next_back());
    let after = text.get(offset..).and_then(|suffix| suffix.chars().next());
    if before.is_none()
        || after.is_none()
        || before.is_some_and(hard_break)
        || after.is_some_and(hard_break)
    {
        return true;
    }
    let inner = if forward { before } else { after };
    inner.is_some_and(|character| {
        character.general_category() != GeneralCategory::SpaceSeparator
            && character.general_category_group() != GeneralCategoryGroup::Punctuation
    })
}

pub(super) fn step(text: &str, offset: usize, forward: bool) -> usize {
    let offset = grapheme::snap(text, offset);
    let mut bounds = targets(text, forward);
    if forward {
        bounds
            .find(|boundary| *boundary > offset)
            .unwrap_or(text.len())
    } else {
        bounds
            .rev()
            .find(|boundary| *boundary < offset)
            .unwrap_or(0)
    }
}

pub(super) fn targets(text: &str, forward: bool) -> impl DoubleEndedIterator<Item = usize> + '_ {
    boundaries(text)
        .into_iter()
        .filter(move |offset| eligible(text, *offset, forward))
}
