//! Whether a page's text layer can be trusted, from what a person would see of it: the visible
//! text after `pdf_visibility::classify` and the images on the page. A suspect or absent page
//! still yields its blocks; the reader warns, and OCR (Task 41) reads such pages instead.
use super::TextLayer;

/// What `check_page` reads of one page.
#[derive(Debug, Clone, Default)]
pub struct PageText {
    /// The visible text of each line, in reading order.
    pub lines: Vec<String>,
    /// Visible glyphs that a person sees as a mark: any but known spaces, so a glyph whose
    /// code has no text still counts.
    pub visible_glyphs: usize,
    /// A visible glyph came from a font with no `/ToUnicode` map: a composite font (whose codes
    /// then have no text at all), or a simple font whose text is not ASCII.
    pub unmapped_font: bool,
    /// Image XObjects and inline images painted on the page.
    pub images: usize,
}

/// Thai above and below marks: MAI HAN-AKAT, SARA I to PHINTHU, MAITAIKHU to YAMAKKAN.
pub(crate) fn is_thai_mark(c: char) -> bool {
    matches!(c, '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}')
}

fn is_thai_consonant(c: char) -> bool {
    matches!(c, '\u{0E01}'..='\u{0E2E}')
}

fn is_private(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

/// Reads text one character at a time and says which Thai marks have no base: it remembers
/// whether the last base character (one that is neither a mark nor SARA AM) is a Thai consonant,
/// so a text of any length costs one step a character.
#[derive(Default)]
pub(crate) struct StrayMarks {
    consonant_base: bool,
}

impl StrayMarks {
    /// The next character of the text: `Some(c)` when `c` is a mark with no consonant base, or
    /// one that starts the line.
    pub(crate) fn push(&mut self, c: char) -> Option<char> {
        if is_thai_mark(c) {
            return (!self.consonant_base).then_some(c);
        }
        if c != '\u{0E33}' {
            self.consonant_base = is_thai_consonant(c);
        }
        None
    }
}

/// The first Thai mark of `text` with no consonant base, in one pass.
pub(crate) fn first_stray_mark_in(text: impl IntoIterator<Item = char>) -> Option<char> {
    let mut marks = StrayMarks::default();
    text.into_iter().find_map(|c| marks.push(c))
}

pub(crate) fn first_stray_mark(line: &str) -> Option<char> {
    first_stray_mark_in(line.chars())
}

fn stray_mark(line: &str) -> bool {
    first_stray_mark(line).is_some()
}

/// `Absent` when nothing visible is on the page but an image is; else `Suspect("fffd")` when
/// more than 1% of the visible characters are U+FFFD or private-use, `Suspect("marks")` for a
/// Thai mark with no base consonant, `Suspect("tounicode")` for a font with no ToUnicode map;
/// else `Ok`.
pub fn check_page(page: &PageText) -> TextLayer {
    if page.visible_glyphs == 0 {
        return if page.images > 0 {
            TextLayer::Absent
        } else {
            TextLayer::Ok
        };
    }
    let total: usize = page.lines.iter().map(|line| line.chars().count()).sum();
    let bad: usize = page
        .lines
        .iter()
        .map(|line| {
            line.chars()
                .filter(|c| *c == '\u{FFFD}' || is_private(*c))
                .count()
        })
        .sum();
    if total > 0 && bad * 100 > total {
        return TextLayer::Suspect("fffd");
    }
    if page.lines.iter().any(|line| stray_mark(line)) {
        return TextLayer::Suspect("marks");
    }
    if page.unmapped_font {
        return TextLayer::Suspect("tounicode");
    }
    TextLayer::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(lines: &[&str]) -> PageText {
        PageText {
            lines: lines.iter().map(|line| line.to_string()).collect(),
            visible_glyphs: lines
                .iter()
                .map(|line| line.chars().filter(|c| !c.is_whitespace()).count())
                .sum(),
            ..PageText::default()
        }
    }

    #[test]
    fn marks_need_a_consonant() {
        assert_eq!(check_page(&page(&["น้ำ กำไร ไม่"])), TextLayer::Ok);
        assert_eq!(
            check_page(&page(&["น\u{E49}\u{E4D}\u{E32}"])),
            TextLayer::Ok
        );
        assert_eq!(
            check_page(&page(&["\u{E48}ก"])),
            TextLayer::Suspect("marks")
        );
        assert_eq!(
            check_page(&page(&["a\u{E49}"])),
            TextLayer::Suspect("marks")
        );
    }

    #[test]
    fn the_stray_mark_check_is_one_pass_over_the_text() {
        // `check_doc`'s limit is 200,000 characters: one consonant, then marks only, which the
        // old rule re-walked from every mark back to the consonant. The checker takes an
        // iterator, so the pulls count its steps: each character is read exactly once.
        let text = format!("ก{}", "\u{0E48}".repeat(199_999));
        let pulled = std::cell::Cell::new(0usize);
        let steps = text.chars().inspect(|_| pulled.set(pulled.get() + 1));
        assert_eq!(first_stray_mark_in(steps), None);
        assert_eq!(pulled.get(), text.chars().count());
        let stray = format!("\u{0E48}ก{}", "\u{0E48}".repeat(199_998));
        let pulled = std::cell::Cell::new(0usize);
        let steps = stray.chars().inspect(|_| pulled.set(pulled.get() + 1));
        assert_eq!(first_stray_mark_in(steps), Some('\u{0E48}'));
        assert_eq!(pulled.get(), 1);
    }

    #[test]
    fn the_stray_mark_state_is_one_flag_so_it_cannot_hold_a_history_to_walk() {
        // Counting the pulls does not rule out a checker that keeps its own history and walks it;
        // a state of one flag cannot.
        assert_eq!(size_of::<StrayMarks>(), size_of::<bool>());
    }

    #[test]
    fn replacement_characters_past_one_percent() {
        let clean = "x".repeat(200);
        assert_eq!(
            check_page(&page(&[&format!("{clean}\u{FFFD}")])),
            TextLayer::Ok
        );
        assert_eq!(
            check_page(&page(&[&format!("{clean}\u{FFFD}\u{E000}\u{FFFD}")])),
            TextLayer::Suspect("fffd")
        );
    }

    #[test]
    fn nothing_visible() {
        assert_eq!(
            check_page(&PageText {
                images: 1,
                ..page(&[" "])
            }),
            TextLayer::Absent
        );
        assert_eq!(check_page(&page(&[])), TextLayer::Ok);
        // Glyphs with no text are still marks on the page.
        let unmapped = PageText {
            visible_glyphs: 3,
            unmapped_font: true,
            images: 1,
            ..page(&[])
        };
        assert_eq!(check_page(&unmapped), TextLayer::Suspect("tounicode"));
    }
}
