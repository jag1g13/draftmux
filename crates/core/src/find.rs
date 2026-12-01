//! Finding text: the paragraph registration and matching that both find
//! surfaces share, independent of where the text shows.

use std::ops::Range;

use crate::source_map::{Key, Pos};

/// Where each of the preview's paragraphs starts in the text they make
/// with a line break between them, in reading order.
#[derive(Default)]
pub struct Paragraphs(Vec<(usize, Key)>);

impl Paragraphs {
    /// Joins `paragraphs`, which are in reading order, into one text.
    pub fn new<'a>(paragraphs: impl IntoIterator<Item = (Key, &'a str)>) -> (Self, String) {
        let (mut starts, mut text) = (Vec::new(), String::new());
        for (key, paragraph) in paragraphs {
            if !starts.is_empty() {
                text.push('\n');
            }
            starts.push((text.len(), key));
            text.push_str(paragraph);
        }
        (Self(starts), text)
    }

    /// The place in its paragraph of byte `offset` of the joined text.
    pub fn pos(&self, offset: usize) -> Pos {
        let ix = self.0.partition_point(|(start, _)| *start <= offset);
        let (start, key) = ix.checked_sub(1).map_or((0, (0, 0)), |ix| self.0[ix]);
        Pos {
            key,
            offset: offset - start,
        }
    }

    /// The paragraph places `range` of the joined text starts and ends at.
    pub fn range(&self, range: Range<usize>) -> (Pos, Pos) {
        (self.pos(range.start), self.pos(range.end))
    }

    /// The byte of the joined text at `pos`; past its end when `pos` is in
    /// none of the paragraphs.
    pub fn offset(&self, pos: Pos) -> usize {
        self.0
            .iter()
            .find(|(_, key)| *key == pos.key)
            .map_or(usize::MAX, |(start, _)| start + pos.offset)
    }
}

/// Where `text` contains `query`, ignoring case, in order and without
/// overlaps; nowhere for an empty query.
pub fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    // Lowercasing can change a character's length in bytes, so the search
    // runs over the folded text and maps what it finds back.
    const INSIDE: usize = usize::MAX;
    let mut folded = String::with_capacity(text.len());
    // For each byte of `folded`, where the character it came from starts in
    // `text`, or `INSIDE` when it isn't the first byte that character gave.
    let mut origin = Vec::with_capacity(text.len() + 1);
    for (at, ch) in text.char_indices() {
        folded.extend(ch.to_lowercase());
        origin.push(at);
        origin.resize(folded.len(), INSIDE);
    }
    origin.push(text.len());
    let query: String = query.chars().flat_map(char::to_lowercase).collect();
    folded
        .match_indices(&query)
        .filter_map(|(start, found)| {
            let (start, end) = (origin[start], origin[start + found.len()]);
            // A match can't split what one character lowercased to.
            (start != INSIDE && end != INSIDE).then_some(start..end)
        })
        .collect()
}

#[cfg(test)]
// A list holding one match is a one-element array of ranges.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::{Paragraphs, matches};
    use crate::source_map::Pos;

    #[test]
    fn joined_paragraphs_map_to_their_places_and_back() {
        let (paragraphs, text) = Paragraphs::new([((0, 1), "One"), ((0, 2), ""), ((2, 1), "two")]);
        assert_eq!(text, "One\n\ntwo");
        let pos = |key, offset| Pos { key, offset };
        assert_eq!(paragraphs.range(0..3), (pos((0, 1), 0), pos((0, 1), 3)));
        assert_eq!(paragraphs.range(5..8), (pos((2, 1), 0), pos((2, 1), 3)));
        // A range over a line break ends in the paragraph after it.
        assert_eq!(paragraphs.range(2..6), (pos((0, 1), 2), pos((2, 1), 1)));
        assert_eq!(paragraphs.offset(pos((2, 1), 2)), 7);
        assert_eq!(paragraphs.offset(pos((9, 9), 0)), usize::MAX);
    }

    #[test]
    fn finds_every_occurrence_ignoring_case() {
        assert_eq!(
            matches("The cat. THE dog; the end", "the"),
            [0..3, 9..12, 18..21]
        );
        assert_eq!(matches("The cat", "CAT"), [4..7]);
        assert!(matches("The cat", "dog").is_empty());
        assert!(matches("The cat", "").is_empty());
        assert!(matches("", "cat").is_empty());
    }

    #[test]
    fn matches_do_not_overlap() {
        assert_eq!(matches("aaaaa", "aa"), [0..2, 2..4]);
    }

    #[test]
    fn matches_span_lines() {
        assert_eq!(matches("one\ntwo", "e\nt"), [2..5]);
    }

    #[test]
    fn ranges_are_in_the_text_where_lowercasing_changes_its_length() {
        // `İ` is two bytes and lowercases to three; `ẞ` is three and
        // lowercases to two.
        let text = "İstanbul STRAẞE café Straße";
        for (query, found) in [("stra", vec!["STRA", "Stra"]), ("ße", vec!["ẞE", "ße"])] {
            let ranges = matches(text, query);
            let texts: Vec<_> = ranges.iter().map(|range| &text[range.clone()]).collect();
            assert_eq!(texts, found);
        }
        assert_eq!(&text[matches(text, "CAFÉ")[0].clone()], "café");
        assert_eq!(
            &text[matches(text, "i\u{307}stanbul")[0].clone()],
            "İstanbul"
        );
        // Half of what `İ` lowercases to isn't a match.
        assert!(matches("İ", "i").is_empty());
    }
}
