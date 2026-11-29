//! The diff's text selection, VS Code's way: drag over the code to select it, across
//! lines; a double click selects a word and a triple click a line, and dragging on from
//! one goes by words or lines; Shift+click extends; a click alone clears it. Only the
//! code is ever selected, never the line numbers or the +/− signs.
//!
//! Where the mouse is comes from `select_area`, in pixels from the code's top-left
//! corner. Every line is `DIFF_LINE_HEIGHT` tall, so the line is a division. Along the
//! line, plain ASCII is all Fira Code, one `DIFF_CHAR_WIDTH` per character (a tab is
//! four, see `expand_tabs`); any other line is shaped the way it's drawn, and its
//! glyphs' positions read back.

use iced::Point;
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::mouse::click;
use iced::advanced::text::Paragraph as _;

use super::{lines_height, push_display_text, shape};
use crate::git::DiffLine;
use crate::theme::layouts;

/// One end of a selection: a line, a byte offset into its text (always on a character
/// boundary), and how far from the code's left edge that is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Caret {
    pub line: usize,
    pub byte: usize,
    pub x: f32,
}

impl Caret {
    /// Whether it comes before `other` in the text.
    fn is_before(&self, other: &Caret) -> bool {
        (self.line, self.byte) < (other.line, other.byte)
    }
}

/// What a drag goes by: characters after a single click, words after a double click,
/// whole lines after a triple click.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unit {
    Char,
    Word,
    Line,
}

#[derive(Debug, Clone, PartialEq)]
struct Range {
    /// Where it was started, and where it's been dragged (or Shift+clicked) to: either
    /// may come first.
    anchor: Caret,
    head: Caret,
    /// The word or line the drag started on (a single click's place, twice), which
    /// stays selected whichever way the drag goes.
    origin: (Caret, Caret),
    unit: Unit,
    /// The mouse button is still down.
    dragging: bool,
}

/// A diff's selection, and what it takes to work one out.
#[derive(Default)]
pub(super) struct Selection {
    range: Option<Range>,
    /// The character positions of the line last looked at (see `stops`), since a drag
    /// asks about the same line over and over, and a line that isn't ASCII is shaped
    /// for it.
    last_line: Option<(usize, Vec<Stop>)>,
}

/// A place between two characters of a line (or at either end): its byte offset in the
/// line's text, and how far from the line's start it's drawn.
type Stop = (usize, f32);

impl Selection {
    /// The left mouse button went down at `point` over the code of `lines`, as a single,
    /// double or triple click; with `extend` (Shift held), the selection is extended
    /// there instead.
    pub(super) fn press(
        &mut self,
        lines: &[DiffLine],
        point: Point,
        clicks: click::Kind,
        extend: bool,
    ) {
        if lines.is_empty() {
            return;
        }
        let unit = match clicks {
            click::Kind::Single => Unit::Char,
            click::Kind::Double => Unit::Word,
            click::Kind::Triple => Unit::Line,
        };
        if extend
            && unit == Unit::Char
            && let Some(anchor) = self.range.as_ref().map(|range| range.anchor)
        {
            let head = self.caret_at(lines, point);
            self.range = Some(Range {
                anchor,
                head,
                origin: (anchor, anchor),
                unit,
                dragging: true,
            });
            return;
        }
        let (start, end) = self.unit_at(lines, point, unit);
        self.range = Some(Range {
            anchor: start,
            head: end,
            origin: (start, end),
            unit,
            dragging: true,
        });
    }

    /// The mouse moved to `point` with the button down: the selection runs from where
    /// it started to there.
    pub(super) fn drag(&mut self, lines: &[DiffLine], point: Point) {
        let Some(unit) = self
            .range
            .as_ref()
            .filter(|range| range.dragging)
            .map(|range| range.unit)
        else {
            return;
        };
        let (start, end) = self.unit_at(lines, point, unit);
        let Some(range) = &mut self.range else {
            return;
        };
        let (origin_start, origin_end) = range.origin;
        if start.is_before(&origin_start) {
            range.anchor = origin_end;
            range.head = start;
        } else {
            range.anchor = origin_start;
            range.head = if end.is_before(&origin_end) {
                origin_end
            } else {
                end
            };
        }
    }

    /// The mouse button came up: the selection stays as it is.
    pub(super) fn release(&mut self) {
        if let Some(range) = &mut self.range {
            range.dragging = false;
        }
    }

    /// Selects all of `lines` (Ctrl+A).
    pub(super) fn select_all(&mut self, lines: &[DiffLine]) {
        let Some(last) = lines.len().checked_sub(1) else {
            return;
        };
        let (start, end) = (start_of(0), self.end_of(lines, last));
        self.range = Some(Range {
            anchor: start,
            head: end,
            origin: (start, end),
            unit: Unit::Char,
            dragging: false,
        });
    }

    /// Whether the mouse button that started it is still down.
    pub(super) fn is_dragging(&self) -> bool {
        self.range.as_ref().is_some_and(|range| range.dragging)
    }

    pub(super) fn clear(&mut self) {
        self.range = None;
    }

    /// Takes over `other`'s selection: the same text with new colors (see
    /// `DiffView::set_colors`), where every position is still where it was.
    pub(super) fn take_from(&mut self, other: &mut Selection) {
        self.range = other.range.take();
    }

    /// What's selected, start first, or `None` when nothing is (a click selects
    /// nothing).
    pub(super) fn ends(&self) -> Option<(Caret, Caret)> {
        let range = self.range.as_ref()?;
        let (anchor, head) = (range.anchor, range.head);
        match () {
            _ if anchor == head => None,
            _ if head.is_before(&anchor) => Some((head, anchor)),
            _ => Some((anchor, head)),
        }
    }

    /// The selected text of `lines`, lines joined by `\n`, for the clipboard.
    pub(super) fn text(&self, lines: &[DiffLine]) -> Option<String> {
        let (start, end) = self.ends()?;
        let mut text = String::new();
        let selected = lines.iter().enumerate().take(end.line + 1).skip(start.line);
        for (line, diff_line) in selected {
            let whole = diff_line.text();
            let from = if line == start.line { start.byte } else { 0 };
            let to = if line == end.line {
                end.byte
            } else {
                whole.len()
            };
            if line > start.line {
                text.push('\n');
            }
            // Carriage returns aren't drawn (see `display_text`), so they aren't copied.
            text.extend(whole[from..to].chars().filter(|&c| c != '\r'));
        }
        Some(text)
    }

    /// The caret nearest `point`: above the code, its start; below it, its end.
    fn caret_at(&mut self, lines: &[DiffLine], point: Point) -> Caret {
        let line = match line_at(lines, point) {
            Place::Above => return start_of(0),
            Place::Below => return self.end_of(lines, lines.len() - 1),
            Place::Line(line) => line,
        };
        let stops = self.stops(lines, line);
        let (byte, x) = stops[nearest(stops, point.x)];
        Caret { line, byte, x }
    }

    /// The word, line or caret at `point`, as its start and end.
    fn unit_at(&mut self, lines: &[DiffLine], point: Point, unit: Unit) -> (Caret, Caret) {
        let line = match (unit, line_at(lines, point)) {
            (_, Place::Above) => return (start_of(0), start_of(0)),
            (_, Place::Below) => {
                let end = self.end_of(lines, lines.len() - 1);
                return (end, end);
            }
            (Unit::Char, Place::Line(_)) => {
                let caret = self.caret_at(lines, point);
                return (caret, caret);
            }
            (_, Place::Line(line)) => line,
        };
        if unit == Unit::Line {
            // With its line break, as in VS Code: up to the next line's start.
            let end = if line + 1 < lines.len() {
                start_of(line + 1)
            } else {
                self.end_of(lines, line)
            };
            return (start_of(line), end);
        }

        let text = lines[line].text();
        let stops = self.stops(lines, line);
        let (from, to) = word_around(text, stops, point.x);
        let caret = |(byte, x): Stop| Caret { line, byte, x };
        (caret(stops[from]), caret(stops[to]))
    }

    fn end_of(&mut self, lines: &[DiffLine], line: usize) -> Caret {
        let &(byte, x) = self.stops(lines, line).last().expect("a line has an end");
        Caret { line, byte, x }
    }

    /// `line`'s stops, worked out once while the mouse stays on it.
    fn stops(&mut self, lines: &[DiffLine], line: usize) -> &[Stop] {
        if self
            .last_line
            .as_ref()
            .is_none_or(|(last, _)| *last != line)
        {
            self.last_line = Some((line, stops(lines[line].text())));
        }
        &self.last_line.as_ref().expect("just set").1
    }
}

enum Place {
    Above,
    Below,
    Line(usize),
}

/// Which line `point` is on, or whether it's above or below them all.
fn line_at(lines: &[DiffLine], point: Point) -> Place {
    if point.y < 0.0 {
        return Place::Above;
    }
    let line = (point.y / layouts::DIFF_LINE_HEIGHT) as usize;
    if line < lines.len() && point.y < lines_height(lines.len()) {
        Place::Line(line)
    } else {
        Place::Below
    }
}

fn start_of(line: usize) -> Caret {
    Caret {
        line,
        byte: 0,
        x: 0.0,
    }
}

/// Every place between `text`'s characters, both ends included, in order.
fn stops(text: &str) -> Vec<Stop> {
    if !text.is_ascii() {
        return shaped_stops(text);
    }
    let mut stops = Vec::with_capacity(text.len() + 1);
    let mut x = 0.0;
    for (byte, character) in text.char_indices() {
        stops.push((byte, x));
        let columns = match character {
            '\t' => 4,
            '\r' => 0,
            _ => 1,
        };
        x += columns as f32 * layouts::DIFF_CHAR_WIDTH;
    }
    stops.push((text.len(), x));
    stops
}

/// `stops` for a line that isn't plain ASCII: it's shaped as it's drawn (see `shape`),
/// and each character's place read from the glyph it's in. Glyphs come in order (the
/// diff draws left to right), so one pass over them finds every character's.
fn shaped_stops(text: &str) -> Vec<Stop> {
    // Each character's byte offset in `text`, and in the text as drawn, where tabs are
    // expanded and joiners added (see `display_text`).
    let mut shown = String::new();
    let mut after_punctuation = false;
    let mut starts = Vec::with_capacity(text.len() + 1);
    for (byte, character) in text.char_indices() {
        let before = shown.len();
        let piece = &text[byte..byte + character.len_utf8()];
        push_display_text(&mut shown, piece, &mut after_punctuation);
        // Where the character itself is drawn: after the joiner pushed before it, if
        // any (the text engine may fold a joiner into the glyph before it). A tab is
        // its spaces; a dropped `\r` is where it would have been.
        let at = match character {
            '\t' | '\r' => before,
            _ => shown.len() - character.len_utf8(),
        };
        starts.push((byte, at));
    }

    let paragraph: Paragraph = shape(&shown);
    let end = paragraph.min_width();
    let buffer = paragraph.buffer();
    let mut glyphs = buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .peekable();

    let mut stops = Vec::with_capacity(starts.len() + 1);
    for (byte, at) in starts {
        while glyphs.next_if(|glyph| glyph.end <= at).is_some() {}
        let x = match glyphs.peek() {
            // Inside a glyph of several characters (a ligature): a share of its width.
            Some(glyph) if glyph.start < at => {
                let cluster = &shown[glyph.start..glyph.end];
                let before = shown[glyph.start..at].chars().count();
                glyph.x + glyph.w * before as f32 / cluster.chars().count() as f32
            }
            Some(glyph) => glyph.x,
            // A character with no glyph of its own at the end, like a dropped `\r`.
            None => end,
        };
        stops.push((byte, x));
    }
    stops.push((text.len(), end));
    stops
}

/// The index of the stop nearest `x`: a character is passed once the mouse is past its
/// middle.
fn nearest(stops: &[Stop], x: f32) -> usize {
    let after = stops.partition_point(|&(_, stop)| stop < x);
    match after {
        0 => 0,
        _ if after == stops.len() => after - 1,
        _ if x - stops[after - 1].1 < stops[after].1 - x => after - 1,
        _ => after,
    }
}

/// What a double click selects, as VS Code does: the run of word characters or of
/// whitespace the click is on, or the one other character it's on. As indexes into
/// `stops` (`text`'s), start and end.
fn word_around(text: &str, stops: &[Stop], x: f32) -> (usize, usize) {
    let characters = stops.len() - 1;
    if characters == 0 {
        return (0, 0);
    }
    // The character under `x`: its start stop is the last one at or before it.
    let under = stops
        .partition_point(|&(_, stop)| stop <= x)
        .saturating_sub(1)
        .min(characters - 1);
    let kind = |index: usize| {
        let character = text[stops[index].0..].chars().next().expect("a character");
        CharKind::of(character)
    };
    let clicked = kind(under);
    if clicked == CharKind::Other {
        return (under, under + 1);
    }
    let mut start = under;
    while start > 0 && kind(start - 1) == clicked {
        start -= 1;
    }
    let mut end = under + 1;
    while end < characters && kind(end) == clicked {
        end += 1;
    }
    (start, end)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CharKind {
    Word,
    Space,
    Other,
}

impl CharKind {
    fn of(character: char) -> CharKind {
        if character.is_alphanumeric() || character == '_' {
            CharKind::Word
        } else if character.is_whitespace() {
            CharKind::Space
        } else {
            CharKind::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = layouts::DIFF_CHAR_WIDTH;
    const H: f32 = layouts::DIFF_LINE_HEIGHT;

    fn lines(texts: &[&str]) -> Vec<DiffLine> {
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| DiffLine::Added {
                new: index + 1,
                text: text.to_string(),
            })
            .collect()
    }

    /// The middle of `line`, `column` characters in (ASCII, no tabs).
    fn at(line: usize, column: f32) -> Point {
        Point::new(column * W, line as f32 * H + H / 2.0)
    }

    fn drag(lines: &[DiffLine], from: Point, to: Point) -> Selection {
        let mut selection = Selection::default();
        selection.press(lines, from, click::Kind::Single, false);
        selection.drag(lines, to);
        selection.release();
        selection
    }

    #[test]
    fn test_a_drag_selects_across_lines_either_way() {
        let lines = lines(&["fn main() {", "    let x = 1;", "}"]);
        let down = drag(&lines, at(0, 3.0), at(1, 7.0));
        assert_eq!(down.text(&lines).as_deref(), Some("main() {\n    let"));
        let up = drag(&lines, at(1, 7.0), at(0, 3.0));
        assert_eq!(up.text(&lines), down.text(&lines));
    }

    #[test]
    fn test_a_character_is_passed_at_its_middle() {
        let lines = lines(&["abc"]);
        assert_eq!(
            drag(&lines, at(0, 0.0), at(0, 1.4)).text(&lines).as_deref(),
            Some("a")
        );
        assert_eq!(
            drag(&lines, at(0, 0.0), at(0, 1.6)).text(&lines).as_deref(),
            Some("ab")
        );
        // Past the end of the line: up to its end.
        assert_eq!(
            drag(&lines, at(0, 0.0), at(0, 40.0))
                .text(&lines)
                .as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn test_a_click_alone_selects_nothing() {
        let lines = lines(&["abc"]);
        let mut selection = drag(&lines, at(0, 0.0), at(0, 3.0));
        selection.press(&lines, at(0, 1.0), click::Kind::Single, false);
        selection.release();
        assert_eq!(selection.ends(), None);
        assert_eq!(selection.text(&lines), None);
    }

    #[test]
    fn test_tabs_are_four_columns_and_copied_as_tabs() {
        let lines = lines(&["\tx"]);
        // The tab is drawn as four spaces: x starts at column 4.
        let selection = drag(&lines, at(0, 0.0), at(0, 4.6));
        assert_eq!(selection.text(&lines).as_deref(), Some("\tx"));
        assert_eq!(selection.ends().map(|(_, end)| end.x), Some(5.0 * W));
    }

    #[test]
    fn test_dragging_past_the_top_or_bottom_selects_to_the_start_or_end() {
        let lines = lines(&["one", "two"]);
        let below = drag(&lines, at(0, 1.0), Point::new(0.0, H * 5.0));
        assert_eq!(below.text(&lines).as_deref(), Some("ne\ntwo"));
        let above = drag(&lines, at(1, 1.0), Point::new(50.0, -20.0));
        assert_eq!(above.text(&lines).as_deref(), Some("one\nt"));
    }

    #[test]
    fn test_a_double_click_selects_a_word_and_a_drag_goes_by_words() {
        let lines = lines(&["let some_name = other;"]);
        let mut selection = Selection::default();
        selection.press(&lines, at(0, 6.0), click::Kind::Double, false);
        assert_eq!(selection.text(&lines).as_deref(), Some("some_name"));
        // Dragged back into "let": the whole first word stays selected.
        selection.drag(&lines, at(0, 1.0));
        assert_eq!(selection.text(&lines).as_deref(), Some("let some_name"));
        // And on into "other".
        selection.drag(&lines, at(0, 18.0));
        assert_eq!(selection.text(&lines).as_deref(), Some("some_name = other"));

        // Punctuation is one character; whitespace a run.
        selection.press(&lines, at(0, 21.5), click::Kind::Double, false);
        assert_eq!(selection.text(&lines).as_deref(), Some(";"));
    }

    #[test]
    fn test_a_triple_click_selects_the_line_with_its_break() {
        let lines = lines(&["one", "two"]);
        let mut selection = Selection::default();
        selection.press(&lines, at(0, 1.0), click::Kind::Triple, false);
        assert_eq!(selection.text(&lines).as_deref(), Some("one\n"));
        selection.press(&lines, at(1, 1.0), click::Kind::Triple, false);
        assert_eq!(selection.text(&lines).as_deref(), Some("two"));
    }

    #[test]
    fn test_shift_click_extends_the_selection() {
        let lines = lines(&["abcdef"]);
        let mut selection = drag(&lines, at(0, 1.0), at(0, 2.0));
        selection.press(&lines, at(0, 5.0), click::Kind::Single, true);
        selection.release();
        assert_eq!(selection.text(&lines).as_deref(), Some("bcde"));
    }

    #[test]
    fn test_select_all_takes_every_line() {
        let lines = lines(&["one", "", "three"]);
        let mut selection = Selection::default();
        selection.select_all(&lines);
        assert_eq!(selection.text(&lines).as_deref(), Some("one\n\nthree"));
        assert!(!selection.is_dragging());

        // Nothing to select in an empty diff.
        let mut empty = Selection::default();
        empty.select_all(&[]);
        assert_eq!(empty.ends(), None);
    }

    #[test]
    fn test_carriage_returns_are_not_copied() {
        let lines = lines(&["a\r", "b\r"]);
        let selection = drag(&lines, at(0, 0.0), at(1, 9.0));
        assert_eq!(selection.text(&lines).as_deref(), Some("a\nb"));
    }

    #[test]
    fn test_shaped_stops_match_the_counted_ones_on_ascii() {
        super::super::tests::load_fira_code();
        let line = "\tlet x = a -> b != c; // <= =>";
        let counted = stops(line);
        let shaped = shaped_stops(line);
        assert_eq!(counted.len(), shaped.len());
        for (count, shape) in counted.iter().zip(&shaped) {
            assert_eq!(count.0, shape.0);
            assert!((count.1 - shape.1).abs() < 0.01, "{count:?} vs {shape:?}");
        }
    }

    #[test]
    fn test_wide_characters_are_measured() {
        super::super::tests::load_fira_code();
        let line = "a漢字b";
        let stops = stops(line);
        // One stop per character, plus the end, at increasing places.
        assert_eq!(
            stops.iter().map(|stop| stop.0).collect::<Vec<_>>(),
            [0, 1, 4, 7, 8]
        );
        assert!(
            stops.windows(2).all(|pair| pair[0].1 < pair[1].1),
            "{stops:?}"
        );
        assert!((stops[1].1 - W).abs() < 0.01);
    }
}
