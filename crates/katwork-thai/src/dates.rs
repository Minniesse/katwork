//! Buddhist-Era, Common-Era and fiscal dates, and their comparison by meaning.

use std::ops::Range;

use chrono::{Datelike, NaiveDate};

use crate::context::CONF_CAP;
use crate::found::{
    View, char_len, check_len, code_letter, digits_end, foreign_separator, has_at, has_before,
    is_digit, is_latin_letter, is_numeral, is_thai, unknown_glyph,
};
use crate::{Flags, Found, TooLong};

/// The era a year was written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Era {
    /// Buddhist Era, พ.ศ.: CE + 543.
    Be,
    /// Common Era, ค.ศ.
    Ce,
    /// Rattanakosin era, ร.ศ.: BE − 2324.
    Rattanakosin,
    /// Only for the Chula Sakarat era (จ.ศ.), which KatWork does not convert.
    Unknown,
}

/// What kind of year a period is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PeriodKind {
    Calendar,
    Fiscal,
    Academic,
    Unknown,
}

/// A date or period, with every year in CE except a `Year` of era `Unknown`, whose year is the
/// number as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateValue {
    Day {
        date: NaiveDate,
        era: Era,
    },
    Month {
        year: i32,
        month: u32,
        era: Era,
    },
    Year {
        year: i32,
        era: Era,
        period: PeriodKind,
    },
    /// A fiscal year or quarter: `label` is the CE year in which the fiscal year ends.
    Period {
        kind: PeriodKind,
        label: i32,
        start: NaiveDate,
        end: NaiveDate,
    },
}

/// What the scanners know about the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    /// The document's date when known; two-digit years are read in the century nearest it.
    /// `None` uses today's UTC date.
    pub anchor: Option<NaiveDate>,
}

/// How two dates or periods relate in meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PeriodCmp {
    /// The same day, month, year or period.
    Same,
    /// The same kind of value, another day, month, year or period.
    Different,
    /// The same years in two known kinds, such as a fiscal and a calendar year.
    KindDiffers,
    /// One side does not say which kind of year it is.
    Ambiguous,
    /// Values that do not compare: different granularities, or an unconverted era.
    Incomparable,
}

/// BE = CE + 543.
const BE_OFFSET: i32 = 543;
/// Rattanakosin year N is BE N + 2324.
const RATTANAKOSIN_OFFSET: i32 = 2324;
/// The Thai year began on 1 April before BE 2484 (1941).
const FIRST_JANUARY_YEAR: i32 = 2484;

const CONF_MARKED: f32 = 0.9;
const CONF_NUMERIC: f32 = 0.6;
const CONF_FISCAL: f32 = 0.85;
const CONF_ACADEMIC: f32 = 0.5;
const CONF_OTHER_ERA: f32 = 0.5;
const CONF_TWO_DIGIT: f32 = 0.6;
const CONF_PRE_1941: f32 = 0.7;
/// A range: neither endpoint is the date of what the range covers.
const CONF_RANGE: f32 = 0.5;
/// A quarter of a year that is not fiscal: which months it covers is unknown.
const CONF_QUARTER_OF_YEAR: f32 = 0.5;

// Markers, as normalize_th writes them.
const PI: &str = "\u{0E1B}\u{0E35}"; // ปี
const FISCAL: &str =
    "\u{0E1B}\u{0E35}\u{0E07}\u{0E1A}\u{0E1B}\u{0E23}\u{0E30}\u{0E21}\u{0E32}\u{0E13}"; // ปีงบประมาณ
const FISCAL_SHORT: &str = "\u{0E1B}\u{0E35}\u{0E07}\u{0E1A}"; // ปีงบ
const QUARTER: &str = "\u{0E44}\u{0E15}\u{0E23}\u{0E21}\u{0E32}\u{0E2A}"; // ไตรมาส
/// The words that make a bare year a period (see [`Scanner::temporal_year`]): in, during, for, ใน.
const TEMPORAL_WORDS: [&str; 4] = ["in", "during", "for", "\u{0E43}\u{0E19}"];
const THI: &str = "\u{0E17}\u{0E35}\u{0E48}"; // ที่
const KHONG: &str = "\u{0E02}\u{0E2D}\u{0E07}"; // ของ
const THUENG: &str = "\u{0E16}\u{0E36}\u{0E07}"; // ถึง
const LAE: &str = "\u{0E41}\u{0E25}\u{0E30}"; // และ

/// Words that join the two ends of a range, longest first.
const RANGE_WORDS: [&str; 4] = [
    "\u{0E44}\u{0E1B}\u{0E08}\u{0E19}\u{0E16}\u{0E36}\u{0E07}", // ไปจนถึง
    "\u{0E08}\u{0E19}\u{0E01}\u{0E23}\u{0E30}\u{0E17}\u{0E31}\u{0E48}\u{0E07}", // จนกระทั่ง
    "\u{0E08}\u{0E19}\u{0E16}\u{0E36}\u{0E07}",                 // จนถึง
    THUENG,
];

/// Latin words that join the two ends of a range, longest first.
const LATIN_RANGE_WORDS: [&str; 7] = [
    "up to and including",
    "through",
    "up to",
    "until",
    "thru",
    "till",
    "to",
];

const BETWEEN: &str = "\u{0E23}\u{0E30}\u{0E2B}\u{0E27}\u{0E48}\u{0E32}\u{0E07}"; // ระหว่าง

/// Words that join the items of a list, which count where a list is read.
const LIST_WORDS: [&str; 3] = [
    LAE,
    "\u{0E2B}\u{0E23}\u{0E37}\u{0E2D}", // หรือ
    "\u{0E01}\u{0E31}\u{0E1A}",         // กับ
];

/// Words that may stand between a connector and the date it joins: `ถึงวันที่ 31 ธ.ค.`.
const FILLERS: [&str; 3] = [
    "\u{0E27}\u{0E31}\u{0E19}\u{0E17}\u{0E35}\u{0E48}", // วันที่
    "\u{0E40}\u{0E14}\u{0E37}\u{0E2D}\u{0E19}",         // เดือน
    "\u{0E27}\u{0E31}\u{0E19}",                         // วัน
];

/// Words after a bare ปี and two digits that make them a length of time, not a year.
const DURATIONS: [&str; 5] = [
    "\u{0E40}\u{0E14}\u{0E37}\u{0E2D}\u{0E19}", // เดือน
    "\u{0E27}\u{0E31}\u{0E19}",                 // วัน
    "\u{0E2A}\u{0E31}\u{0E1B}\u{0E14}\u{0E32}\u{0E2B}\u{0E4C}", // สัปดาห์
    "\u{0E0A}\u{0E31}\u{0E48}\u{0E27}\u{0E42}\u{0E21}\u{0E07}", // ชั่วโมง
    PI,
];

/// Year markers other than the fiscal ones, longest first.
const YEAR_MARKERS: [(&str, PeriodKind); 8] = [
    (
        "\u{0E23}\u{0E2D}\u{0E1A}\u{0E1B}\u{0E35}\u{0E1A}\u{0E31}\u{0E0D}\u{0E0A}\u{0E35}",
        PeriodKind::Unknown,
    ), // รอบปีบัญชี
    (
        "\u{0E1B}\u{0E35}\u{0E01}\u{0E32}\u{0E23}\u{0E28}\u{0E36}\u{0E01}\u{0E29}\u{0E32}",
        PeriodKind::Academic,
    ), // ปีการศึกษา
    (
        "\u{0E1B}\u{0E35}\u{0E1B}\u{0E0F}\u{0E34}\u{0E17}\u{0E34}\u{0E19}",
        PeriodKind::Calendar,
    ), // ปีปฏิทิน
    (
        "\u{0E1B}\u{0E35}\u{0E1A}\u{0E31}\u{0E0D}\u{0E0A}\u{0E35}",
        PeriodKind::Unknown,
    ), // ปีบัญชี
    (
        "\u{0E1B}\u{0E35}\u{0E20}\u{0E32}\u{0E29}\u{0E35}",
        PeriodKind::Unknown,
    ), // ปีภาษี
    (PI, PeriodKind::Unknown),
    ("calendar year", PeriodKind::Calendar),
    ("cy", PeriodKind::Calendar),
];

/// Thai era markers, written before the year.
const THAI_ERAS: [(&str, Era); 8] = [
    ("\u{0E1E}.\u{0E28}.", Era::Be),           // พ.ศ.
    ("\u{0E1E}.\u{0E28}", Era::Be),            // พ.ศ
    ("\u{0E1E}\u{0E28}.", Era::Be),            // พศ.
    ("\u{0E04}.\u{0E28}.", Era::Ce),           // ค.ศ.
    ("\u{0E04}.\u{0E28}", Era::Ce),            // ค.ศ
    ("\u{0E04}\u{0E28}.", Era::Ce),            // คศ.
    ("\u{0E23}.\u{0E28}.", Era::Rattanakosin), // ร.ศ.
    ("\u{0E08}.\u{0E28}.", Era::Unknown),      // จ.ศ.
];

/// Latin era markers, before or after the year, as they must be written in the input: in
/// capitals, because `be` and `ad` are English words.
const LATIN_ERAS: [(&str, &str, Era); 4] = [
    ("b.e.", "B.E.", Era::Be),
    ("be", "BE", Era::Be),
    ("ad", "AD", Era::Ce),
    ("ce", "CE", Era::Ce),
];

/// Thai month names in full and truncated, as normalize_th writes them.
const THAI_MONTHS: [(&str, &str); 12] = [
    (
        "\u{0E21}\u{0E01}\u{0E23}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E21}\u{0E01}\u{0E23}\u{0E32}",
    ), // มกราคม มกรา
    (
        "\u{0E01}\u{0E38}\u{0E21}\u{0E20}\u{0E32}\u{0E1E}\u{0E31}\u{0E19}\u{0E18}\u{0E4C}",
        "\u{0E01}\u{0E38}\u{0E21}\u{0E20}\u{0E32}",
    ), // กุมภาพันธ์ กุมภา
    (
        "\u{0E21}\u{0E35}\u{0E19}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E21}\u{0E35}\u{0E19}\u{0E32}",
    ), // มีนาคม มีนา
    (
        "\u{0E40}\u{0E21}\u{0E29}\u{0E32}\u{0E22}\u{0E19}",
        "\u{0E40}\u{0E21}\u{0E29}\u{0E32}",
    ), // เมษายน เมษา
    (
        "\u{0E1E}\u{0E24}\u{0E29}\u{0E20}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E1E}\u{0E24}\u{0E29}\u{0E20}\u{0E32}",
    ), // พฤษภาคม พฤษภา
    (
        "\u{0E21}\u{0E34}\u{0E16}\u{0E38}\u{0E19}\u{0E32}\u{0E22}\u{0E19}",
        "\u{0E21}\u{0E34}\u{0E16}\u{0E38}\u{0E19}\u{0E32}",
    ), // มิถุนายน มิถุนา
    (
        "\u{0E01}\u{0E23}\u{0E01}\u{0E0E}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E01}\u{0E23}\u{0E01}\u{0E0E}\u{0E32}",
    ), // กรกฎาคม กรกฎา
    (
        "\u{0E2A}\u{0E34}\u{0E07}\u{0E2B}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E2A}\u{0E34}\u{0E07}\u{0E2B}\u{0E32}",
    ), // สิงหาคม สิงหา
    (
        "\u{0E01}\u{0E31}\u{0E19}\u{0E22}\u{0E32}\u{0E22}\u{0E19}",
        "\u{0E01}\u{0E31}\u{0E19}\u{0E22}\u{0E32}",
    ), // กันยายน กันยา
    (
        "\u{0E15}\u{0E38}\u{0E25}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E15}\u{0E38}\u{0E25}\u{0E32}",
    ), // ตุลาคม ตุลา
    (
        "\u{0E1E}\u{0E24}\u{0E28}\u{0E08}\u{0E34}\u{0E01}\u{0E32}\u{0E22}\u{0E19}",
        "\u{0E1E}\u{0E24}\u{0E28}\u{0E08}\u{0E34}\u{0E01}\u{0E32}",
    ), // พฤศจิกายน พฤศจิกา
    (
        "\u{0E18}\u{0E31}\u{0E19}\u{0E27}\u{0E32}\u{0E04}\u{0E21}",
        "\u{0E18}\u{0E31}\u{0E19}\u{0E27}\u{0E32}",
    ), // ธันวาคม ธันวา
];

/// The two parts of each abbreviated Thai month: ม.ค. is (ม, ค).
const THAI_ABBREVIATIONS: [(&str, &str); 12] = [
    ("\u{0E21}", "\u{0E04}"),         // ม.ค.
    ("\u{0E01}", "\u{0E1E}"),         // ก.พ.
    ("\u{0E21}\u{0E35}", "\u{0E04}"), // มี.ค.
    ("\u{0E40}\u{0E21}", "\u{0E22}"), // เม.ย.
    ("\u{0E1E}", "\u{0E04}"),         // พ.ค.
    ("\u{0E21}\u{0E34}", "\u{0E22}"), // มิ.ย.
    ("\u{0E01}", "\u{0E04}"),         // ก.ค.
    ("\u{0E2A}", "\u{0E04}"),         // ส.ค.
    ("\u{0E01}", "\u{0E22}"),         // ก.ย.
    ("\u{0E15}", "\u{0E04}"),         // ต.ค.
    ("\u{0E1E}", "\u{0E22}"),         // พ.ย.
    ("\u{0E18}", "\u{0E04}"),         // ธ.ค.
];

const ENGLISH_MONTHS: [(&str, &str); 12] = [
    ("january", "jan"),
    ("february", "feb"),
    ("march", "mar"),
    ("april", "apr"),
    ("may", "may"),
    ("june", "jun"),
    ("july", "jul"),
    ("august", "aug"),
    ("september", "sep"),
    ("october", "oct"),
    ("november", "nov"),
    ("december", "dec"),
];

/// A date the scanner read, in normalized code points.
pub(crate) struct Hit {
    pub(crate) range: Range<usize>,
    pub(crate) value: DateValue,
    pub(crate) conf: f32,
    flags: Flags,
    pub(crate) alts: Vec<(DateValue, f32)>,
    /// The year that ends a marked year or a fiscal year, which a bare year may continue as a
    /// range.
    year: Option<YearToken>,
    /// A range or list `ranges` made: a later item adds its value to `alts`.
    joined: bool,
}

/// What `find_numbers` needs from the dates: their spans, the day numbers written before a
/// month name with no year, and every month name.
pub(crate) struct Scan {
    pub(crate) hits: Vec<Hit>,
    pub(crate) day_parts: Vec<Range<usize>>,
    pub(crate) months: Vec<Range<usize>>,
}

/// Finds dates and periods in `text`.
///
/// A four-digit year in 2400–2600 is BE and in 1800–2100 CE (`ERA_INFERRED`); with an explicit
/// era marker (พ.ศ., ค.ศ., ร.ศ., จ.ศ. and their spellings before the year; `BE`, `B.E.`, `AD`,
/// `CE` in capitals before or after it) any year from 1000 to 9999 is read in that era. A year
/// is a date only with a marker (ปี and its compounds, `FY`, `CY`, `calendar year`, an era), a
/// month name or a numeric day and month; `2,567` with a separator never is, and neither is a
/// number that a numeral of any script touches, directly or across a separator or a thin space.
/// A two-digit year is BE 25yy or CE 20yy, whichever is nearer the anchor in days (BE on a tie),
/// with the other in `alts`; after a bare ปี, two digits that a figure precedes or that a
/// duration, number, scale or unit word follows are no year (`ครบ 3 ปี 12 เดือน`,
/// `ต่อปี 25 ล้านบาท`). Thai month names (full, abbreviated with or without dots, truncated) and
/// English ones count only as whole tokens next to a day or a year. Numeric dates are day first
/// (`d/m/y`, `d.m.y`, `d-m-y`), or year first as `yyyy-mm-dd` and `yyyy/mm/dd`. A date is
/// checked after conversion to CE, so 29 February needs a CE leap year.
///
/// A fiscal year runs 1 October to 30 September and is named by the year it ends in, which is
/// the Thai government's year (Budget Procedure Act B.E. 2561, section 4); a company's fiscal
/// year need not follow it. Its quarters start in October. A quarter with no year beside it is
/// not read; a quarter beside a year that is not fiscal (`ไตรมาส 2 ปี 2568`, `ปี 2568 ไตรมาส 2`,
/// `Q2 CY2025`, `Q2 2025`, `ไตรมาส 2/2568`) is one reading of that year over both, at 0.5.
///
/// A range or a list is one reading over the whole of it at 0.5, its first date as the value and
/// the others in `alts`: two dates joined by a dash, `~`, an arrow, ถึง, จนถึง, ไปจนถึง,
/// จนกระทั่ง, `to`, `through`, `thru`, `till`, `until` or `up to (and including)`, with a filler
/// word such as วันที่ or เดือน after it (and by และ, หรือ, กับ, a comma, `&`, `and` or `or` when
/// both are years or ระหว่าง or `between` stands before them); numeric dates joined by a dash with
/// no space and ISO intervals (`1/10/2568-31/12/2568`, `2025-10-01/2025-12-31`); bare years after
/// a marked one (`ปี 2567-2569`, `FY2024-2026`, `ปี 2567/68`, `ปี 2566, 2567 และ 2568`); a bare
/// day, month, or day and month before a date (`1-31 ต.ค. 2568`, `ต.ค.-ธ.ค. 2568`,
/// `15 และ 16 ต.ค. 2568`, `Oct 1-15, 2025`); and a range of quarters
/// (`ไตรมาส 1-2 ปีงบประมาณ 2569`, `Q1-Q2 FY2026`). English ordinal days (`1st October 2025`,
/// `October 1st, 2025`) and `25-Jan-2025` are days; `Jan-2025` is a month.
///
/// Confidence: 0.9 for a marked four-digit year or a date with a month name, and for a numeric
/// date that is year first or whose day is above 12; 0.6 for other numeric dates and every
/// two-digit year; 0.85 for fiscal years and quarters; 0.5 for academic years, the ร.ศ. and
/// จ.ศ. eras, ranges, lists and a quarter of a year that is not fiscal; at most 0.7 for a BE
/// year before 2484 (`PRE_1941`); at most 0.6 under the clean-paragraph rule (see the crate
/// documentation): a second date, a second figure, a code or a signal word anywhere in `text`
/// (one figure may share it, and the weekday written with the date is part of it), or Latin
/// letters glued to the date's end (`FY2025YTD`), with the dates beside it in `alts`; a day
/// written with a stop after it (`15. October 2025`); and a
/// month whose
/// name follows a day the reader could not read (`໑໕ ต.ค. 2568`, `15x ต.ค.`, `สิบห้า ต.ค.`). The
/// lowest rule that applies wins.
///
/// The text is read through [`crate::normalize_th`], and Latin era markers are matched in the
/// original capitals. Spans are code points of `text`; a text longer than
/// [`crate::MAX_SCAN_CODE_POINTS`] is refused whole.
pub fn find_dates(text: &str, ctx: &Ctx) -> Result<Vec<Found<DateValue>>, TooLong> {
    check_len(text)?;
    let view = View::new(text);
    let (_, scan) = crate::numbers::read(&view, anchor(ctx));
    Ok(scan
        .hits
        .into_iter()
        .map(|hit| view.found(&hit.range, hit.value, hit.alts, hit.conf, hit.flags))
        .collect())
}

pub(crate) fn anchor(ctx: &Ctx) -> NaiveDate {
    ctx.anchor
        .unwrap_or_else(|| chrono::Utc::now().date_naive())
}

pub(crate) fn scan(view: &View, anchor: NaiveDate) -> Scan {
    let mut scanner = Scanner {
        view,
        t: &view.chars,
        anchor,
        out: Scan {
            hits: Vec::new(),
            day_parts: Vec::new(),
            months: Vec::new(),
        },
        day_months: Vec::new(),
    };
    let mut at = 0;
    while at < scanner.t.len() {
        at = scanner.at(at).unwrap_or(at + 1);
    }
    let mut at = 0;
    while at < scanner.t.len() {
        match scanner.month_at(at) {
            Some((_, end)) => {
                scanner.out.months.push(at..end);
                at = end;
            }
            None => at += 1,
        }
    }
    scanner.ranges();
    scanner.out
}

struct Scanner<'v> {
    view: &'v View,
    t: &'v [char],
    anchor: NaiveDate,
    out: Scan,
    /// Each day written before a month name with no year: its span, day and month.
    day_months: Vec<(Range<usize>, u32, u32)>,
}

/// A year as written, with the marker that gave its era.
#[derive(Clone, Copy)]
struct YearToken {
    written: i32,
    digits: usize,
    end: usize,
}

/// A reading of a year in one pattern: its value, confidence, flags and the other reading.
struct Reading {
    value: DateValue,
    conf: f32,
    flags: Flags,
    alts: Vec<(DateValue, f32)>,
}

impl Scanner<'_> {
    fn get(&self, at: usize) -> Option<char> {
        self.t.get(at).copied()
    }

    /// `at` with one space skipped.
    fn space(&self, at: usize) -> usize {
        if self.get(at) == Some(' ') {
            at + 1
        } else {
            at
        }
    }

    fn at(&mut self, at: usize) -> Option<usize> {
        let c = self.get(at)?;
        if is_digit(c) {
            return self.day_first(at).or_else(|| self.year_then_era(at));
        }
        self.quarter_first(at)
            .or_else(|| self.fiscal_first(at))
            .or_else(|| self.marked_year(at))
            .or_else(|| self.era_first(at))
            .or_else(|| self.month_first(at))
            .or_else(|| self.temporal_year(at))
    }

    /// A bare four-digit year in a complete temporal phrase: `in`, `during`, `for` or `ใน` right
    /// before it (spaces aside), and after it the end of the text, a line break or one of
    /// `. , ; : ! ? )`. It is a period of unknown kind, read at 0.9 in its inferred era (a BE
    /// year before 2484 keeps its cap). A word after it (`in 2024 print publications`), a joiner
    /// (`in 2023-2024`, `in 2024, 2025`), a unit or a separator leaves it a quantity. Returns
    /// where the reading ends.
    fn temporal_year(&mut self, at: usize) -> Option<usize> {
        let word_end = TEMPORAL_WORDS
            .iter()
            .find(|word| has_at(self.t, at, word))
            .map(|word| at + char_len(word))?;
        let latin = self.get(at).is_some_and(is_latin_letter);
        if latin && !(self.latin_start(at) && self.latin_end(word_end)) {
            return None;
        }
        let mut start = word_end;
        while self.get(start) == Some(' ') {
            start += 1;
        }
        if latin && start == word_end {
            return None;
        }
        let year = self.year(start, &[4])?;
        let era = match year.written {
            1900..=2100 => Era::Ce,
            2443..=2643 => Era::Be,
            _ => return None,
        };
        let mut after = year.end;
        while self.get(after) == Some(' ') {
            after += 1;
        }
        let stops = match self.get(after) {
            None | Some('\n' | '.' | ';' | ':' | '!' | '?' | ')') => true,
            // A comma ends the phrase unless another number follows (`in 2024, 2025`).
            Some(',') => {
                let mut next = after + 1;
                while self.get(next) == Some(' ') {
                    next += 1;
                }
                !self.get(next).is_some_and(is_numeral)
            }
            Some(_) => false,
        };
        if !stops {
            return None;
        }
        let mut reading = self.read(year, Some(era), CONF_MARKED, |ce, era| {
            Some(DateValue::Year {
                year: ce,
                era,
                period: PeriodKind::Unknown,
            })
        })?;
        reading.flags |= Flags::ERA_INFERRED;
        self.push_year(start..year.end, reading, None);
        Some(year.end)
    }

    fn push(&mut self, range: Range<usize>, reading: Reading) {
        self.push_year(range, reading, None);
    }

    /// A hit whose span ends with `year`, a year a bare year may continue as a range.
    fn push_year(&mut self, range: Range<usize>, reading: Reading, year: Option<YearToken>) {
        self.out.hits.push(Hit {
            range,
            value: reading.value,
            conf: reading.conf,
            flags: reading.flags,
            alts: reading.alts,
            year,
            joined: false,
        });
    }

    /// A Latin word at `at`: no letter right before it.
    fn latin_start(&self, at: usize) -> bool {
        at.checked_sub(1)
            .and_then(|prev| self.get(prev))
            .is_none_or(|prev| !is_latin_letter(prev))
    }

    /// No Latin letter at `at`.
    fn latin_end(&self, at: usize) -> bool {
        self.get(at).is_none_or(|next| !is_latin_letter(next))
    }

    /// A digit run that starts at `at` and is not part of a longer figure: no numeral (of any
    /// script) touches it, directly or across a separator or a thin space, no glyph the text
    /// layer could not name touches it, and no control or filler step 1 deleted stands inside it
    /// or right before it.
    fn number(&self, at: usize) -> Option<(u32, usize, usize)> {
        if !self.get(at).is_some_and(is_digit) {
            return None;
        }
        let joins = |at: usize| {
            self.get(at)
                .is_some_and(|c| c == ',' || c == '.' || foreign_separator(c))
                || self.view.group_space(at)
        };
        let before = at.checked_sub(1);
        let before_that = at.checked_sub(2).and_then(|prev| self.get(prev));
        if before
            .and_then(|prev| self.get(prev))
            .is_some_and(|c| is_numeral(c) || unknown_glyph(c))
            || (before.is_some_and(joins) && before_that.is_some_and(is_numeral))
            || self.view.broken_before(at)
        {
            return None;
        }
        let (value, end) = self.field(at, 1..=4)?;
        let after = self.get(end);
        if after.is_some_and(|c| is_numeral(c) || unknown_glyph(c))
            || (after.is_some_and(|c| c != ',' && c != '.')
                && joins(end)
                && self.get(end + 1).is_some_and(is_numeral))
            || (at + 1..end).any(|inside| self.view.broken_before(inside))
        {
            return None;
        }
        Some((value, end - at, end))
    }

    /// A run of digits at `at` whose length is in `len`: its value and where it ends.
    fn field(&self, at: usize, len: std::ops::RangeInclusive<usize>) -> Option<(u32, usize)> {
        let end = digits_end(self.t, at);
        if !len.contains(&(end - at)) {
            return None;
        }
        Some((
            self.t[at..end]
                .iter()
                .fold(0, |value, c| value * 10 + c.to_digit(10).unwrap_or(0)),
            end,
        ))
    }

    /// A year of `digits` digits at `at` that no thousands separator or decimal point continues.
    fn year(&self, at: usize, digits: &[usize]) -> Option<YearToken> {
        let (value, len, end) = self.number(at)?;
        if !digits.contains(&len) {
            return None;
        }
        let after = self.get(end);
        let continued = |sep: char, count: usize| {
            after == Some(sep)
                && digits_end(self.t, end + 1) - (end + 1) >= count
                && self.get(end + 1).is_some_and(is_digit)
        };
        if continued(',', 3) || continued('.', 1) {
            return None;
        }
        Some(YearToken {
            written: i32::try_from(value).ok()?,
            digits: len,
            end,
        })
    }

    /// A Thai era marker at `at`, with the position after it and one space.
    fn thai_era(&self, at: usize) -> Option<(Era, usize)> {
        THAI_ERAS
            .iter()
            .find(|(marker, _)| has_at(self.t, at, marker))
            .map(|(marker, era)| (*era, self.space(at + char_len(marker))))
    }

    /// A Latin era marker at `at`, written in capitals in the input.
    fn latin_era(&self, at: usize) -> Option<(Era, usize)> {
        if !self.latin_start(at) {
            return None;
        }
        LATIN_ERAS.iter().find_map(|(marker, written, era)| {
            let end = at + char_len(marker);
            (has_at(self.t, at, marker)
                && self.latin_end(end)
                && self.view.written(&(at..end)) == *written)
                .then_some((*era, end))
        })
    }

    /// An era marker of either script before a year.
    fn era_before(&self, at: usize) -> Option<(Era, usize)> {
        self.thai_era(at)
            .or_else(|| self.latin_era(at).map(|(era, end)| (era, self.space(end))))
    }

    /// An optional era marker and then a year, from `at`.
    fn era_and_year(&self, at: usize) -> Option<(Option<Era>, YearToken)> {
        if let Some((era, after)) = self.era_before(at) {
            let digits: &[usize] = if matches!(era, Era::Rattanakosin | Era::Unknown) {
                &[1, 2, 3, 4]
            } else {
                &[2, 4]
            };
            return self.year(after, digits).map(|year| (Some(era), year));
        }
        self.year(at, &[2, 4]).map(|year| (None, year))
    }

    /// Reads `year` in its era and builds the value with it; `None` when it is not a year.
    fn read(
        &self,
        year: YearToken,
        era: Option<Era>,
        base: f32,
        build: impl Fn(i32, Era) -> Option<DateValue>,
    ) -> Option<Reading> {
        let mut flags = Flags::default();
        let mut conf = base;
        let (ce, era, be) = match era {
            Some(Era::Rattanakosin) => {
                let be = year.written + RATTANAKOSIN_OFFSET;
                flags |= Flags::OTHER_ERA;
                conf = conf.min(CONF_OTHER_ERA);
                (be - BE_OFFSET, Era::Rattanakosin, Some(be))
            }
            Some(Era::Unknown) => return None,
            Some(era) if year.digits == 2 => {
                flags |= Flags::TWO_DIGIT_YEAR;
                conf = conf.min(CONF_TWO_DIGIT);
                match era {
                    Era::Be => (
                        2500 + year.written - BE_OFFSET,
                        era,
                        Some(2500 + year.written),
                    ),
                    _ => (2000 + year.written, era, None),
                }
            }
            Some(era) if (1000..=9999).contains(&year.written) => match era {
                Era::Be => (year.written - BE_OFFSET, era, Some(year.written)),
                _ => (year.written, era, None),
            },
            Some(_) => return None,
            None if year.digits == 2 => return self.two_digit(year, base, build),
            None if (2400..=2600).contains(&year.written) => {
                flags |= Flags::ERA_INFERRED;
                (year.written - BE_OFFSET, Era::Be, Some(year.written))
            }
            None if (1800..=2100).contains(&year.written) => {
                flags |= Flags::ERA_INFERRED;
                (year.written, Era::Ce, None)
            }
            None => return None,
        };
        if be.is_some_and(|be| be < FIRST_JANUARY_YEAR) {
            flags |= Flags::PRE_1941;
            conf = conf.min(CONF_PRE_1941);
        }
        Some(Reading {
            value: build(ce, era)?,
            conf,
            flags,
            alts: Vec::new(),
        })
    }

    /// A two-digit year: BE 25yy or CE 20yy, whichever is nearer the anchor in days, BE on a tie.
    fn two_digit(
        &self,
        year: YearToken,
        base: f32,
        build: impl Fn(i32, Era) -> Option<DateValue>,
    ) -> Option<Reading> {
        let be = build(2500 + year.written - BE_OFFSET, Era::Be);
        let ce = build(2000 + year.written, Era::Ce);
        let (value, other) = match (be, ce) {
            (Some(be), Some(ce)) if self.distance(&ce) < self.distance(&be) => (ce, Some(be)),
            (Some(be), ce) => (be, ce),
            (None, Some(ce)) => (ce, None),
            (None, None) => return None,
        };
        let conf = base.min(CONF_TWO_DIGIT);
        Some(Reading {
            value,
            conf,
            flags: Flags::TWO_DIGIT_YEAR | Flags::ERA_INFERRED,
            alts: other.map(|other| (other, 1.0 - conf)).into_iter().collect(),
        })
    }

    /// Days from the anchor to the nearest day of `value`.
    fn distance(&self, value: &DateValue) -> i64 {
        let Some((first, last)) = days_of(value) else {
            return i64::MAX;
        };
        if self.anchor < first {
            (first - self.anchor).num_days()
        } else if self.anchor > last {
            (self.anchor - last).num_days()
        } else {
            0
        }
    }

    /// `ไตรมาส`, `ไตรมาสที่` or `Q` at `at`: where the quarter number starts.
    fn quarter_marker(&self, at: usize) -> Option<usize> {
        if has_at(self.t, at, QUARTER) {
            let mut next = at + char_len(QUARTER);
            if has_at(self.t, next, THI) {
                next += char_len(THI);
            }
            Some(self.space(next))
        } else if self.get(at) == Some('q') && self.latin_start(at) {
            Some(at + 1)
        } else {
            None
        }
    }

    /// A quarter number at `at`, perhaps with a range to another (`1-2`, `1 ถึง 2`, `Q1-Q2`):
    /// the first, the last when there is a range, and where they end.
    fn quarters(&self, at: usize) -> Option<(u32, Option<u32>, usize)> {
        let first = self.quarter_number(at)?;
        let end = at + 1;
        let last = self.connector_end(end, true).and_then(|to| {
            let number = self.quarter_marker(to).unwrap_or(to);
            self.quarter_number(number).map(|last| (last, number + 1))
        });
        Some(match last {
            Some((last, last_end)) => (first, Some(last), last_end),
            None => (first, None, end),
        })
    }

    /// `ไตรมาส N [ของ] <fiscal year>` and `QN FY <year>`, also for a range of quarters. A quarter
    /// beside a year that is not fiscal (`ไตรมาส 2 ปี 2568`, `Q2 CY2025`, `Q2 2025`,
    /// `ไตรมาส 2/2568`) is one reading of that year at 0.5: which months the quarter covers
    /// depends on the kind of year, and that is unknown.
    fn quarter_first(&mut self, at: usize) -> Option<usize> {
        let number = self.quarter_marker(at)?;
        let (first, last, quarters_end) = self.quarters(number)?;
        if self.get(quarters_end) == Some('/') {
            let year = self.year(quarters_end + 1, &[2, 4])?;
            let reading = self.read(year, None, CONF_MARKED, |ce, era| {
                Some(DateValue::Year {
                    year: ce,
                    era,
                    period: PeriodKind::Unknown,
                })
            })?;
            self.push(at..year.end, quarter_of_year(reading));
            return Some(year.end);
        }
        let mut next = self.space(quarters_end);
        if has_at(self.t, next, KHONG) {
            next = self.space(next + char_len(KHONG));
        }
        if let Some((era, year)) = self.fiscal_year(next) {
            let reading = self.read(year, era, CONF_FISCAL, |ce, _| quarter_period(ce, first))?;
            let mut reading = with_flags(reading, Flags::FISCAL);
            if let Some(last) = last {
                let end = self.read(year, era, CONF_FISCAL, |ce, _| quarter_period(ce, last))?;
                reading = as_range(reading, end.value);
            }
            self.push(at..year.end, reading);
            return Some(year.end);
        }
        let (reading, end) = self.year_of_quarter(next)?;
        self.push(at..end, quarter_of_year(reading));
        Some(end)
    }

    /// The year beside a quarter that is not fiscal: a year marker or an era marker and a year,
    /// or a bare four-digit year.
    fn year_of_quarter(&self, at: usize) -> Option<(Reading, usize)> {
        let marker = YEAR_MARKERS.iter().find(|(marker, _)| {
            has_at(self.t, at, marker)
                && (!marker.starts_with(|c: char| c.is_ascii_alphabetic()) || self.latin_start(at))
        });
        let (era, year, period) = match marker {
            Some((marker, period)) => {
                let (era, year) = self.era_and_year(self.space(at + char_len(marker)))?;
                (era, year, *period)
            }
            None if self.era_before(at).is_some() => {
                let (era, year) = self.era_and_year(at)?;
                (era, year, PeriodKind::Unknown)
            }
            None => {
                let year = self.year(at, &[4])?;
                // A bare four digits before an amount word are the amount: ไตรมาส 2 2568 ล้านบาท.
                // A currency written before the next figure is that figure's (`Q2 2025 THB 500`).
                let after = self.space(year.end);
                if crate::numbers::amount_word_at(self.t, after) && !self.currency_prefix(after) {
                    return None;
                }
                (None, year, PeriodKind::Unknown)
            }
        };
        if era == Some(Era::Unknown) {
            return None;
        }
        let reading = self.read(year, era, CONF_MARKED, |ce, era| {
            Some(DateValue::Year {
                year: ce,
                era,
                period,
            })
        })?;
        Some((reading, year.end))
    }

    /// `ไตรมาส N` or `QN` (or a range of quarters) after a year, one space between: where it
    /// ends.
    fn trailing_quarter(&self, end: usize) -> Option<usize> {
        let number = self.quarter_marker(self.space(end))?;
        self.quarters(number)
            .map(|(_, _, quarters_end)| quarters_end)
    }

    /// A currency word or symbol at `at` written before a figure, one space allowed: `THB 500`,
    /// `$500`.
    fn currency_prefix(&self, at: usize) -> bool {
        ["thb", "usd", "us$", "$", "\u{0E3F}"]
            .iter()
            .find(|word| has_at(self.t, at, word))
            .is_some_and(|word| {
                self.get(self.space(at + char_len(word)))
                    .is_some_and(is_digit)
            })
    }

    fn quarter_number(&self, at: usize) -> Option<u32> {
        let c = self.get(at)?;
        let quarter = c.to_digit(10).filter(|q| (1..=4).contains(q))?;
        // Not the head of a longer figure: `ไตรมาส 1 ถึง 3,500 ล้านบาท` ends at the 1.
        let continues = self.get(at + 1).is_some_and(is_digit)
            || (matches!(self.get(at + 1), Some(',' | '.'))
                && self.get(at + 2).is_some_and(is_digit));
        (!continues).then_some(quarter)
    }

    /// `ปีงบประมาณ`, `ปีงบ` or `FY`, an optional era marker, and a year.
    fn fiscal_year(&self, at: usize) -> Option<(Option<Era>, YearToken)> {
        let after = if has_at(self.t, at, FISCAL) {
            self.space(at + char_len(FISCAL))
        } else if has_at(self.t, at, FISCAL_SHORT) {
            self.space(at + char_len(FISCAL_SHORT))
        } else if has_at(self.t, at, "fy") && self.latin_start(at) {
            self.space(at + 2)
        } else {
            return None;
        };
        self.era_and_year(after)
    }

    /// A fiscal year, and a quarter written after it: `ปีงบประมาณ 2569 ไตรมาส 4`.
    fn fiscal_first(&mut self, at: usize) -> Option<usize> {
        let (era, year) = self.fiscal_year(at)?;
        let after = self.space(year.end);
        if has_at(self.t, after, QUARTER) {
            let mut next = after + char_len(QUARTER);
            if has_at(self.t, next, THI) {
                next += char_len(THI);
            }
            let next = self.space(next);
            if let Some((first, last, quarters_end)) = self.quarters(next) {
                if let Some(reading) =
                    self.read(year, era, CONF_FISCAL, |ce, _| quarter_period(ce, first))
                {
                    let mut reading = with_flags(reading, Flags::FISCAL);
                    if let Some(last) = last
                        && let Some(end) =
                            self.read(year, era, CONF_FISCAL, |ce, _| quarter_period(ce, last))
                    {
                        reading = as_range(reading, end.value);
                    }
                    self.push(at..quarters_end, reading);
                }
                return Some(quarters_end);
            }
        }
        if let Some(reading) = self.read(year, era, CONF_FISCAL, |ce, _| fiscal_period(ce)) {
            self.push_year(at..year.end, with_flags(reading, Flags::FISCAL), Some(year));
        }
        Some(year.end)
    }

    /// `ปี`, `ปีปฏิทิน`, `ปีการศึกษา`, `ปีบัญชี`, `ปีภาษี`, `รอบปีบัญชี`, `calendar year` or
    /// `CY`, an optional era marker, and a year.
    fn marked_year(&mut self, at: usize) -> Option<usize> {
        let (marker, period) = YEAR_MARKERS
            .iter()
            .find(|(marker, _)| has_at(self.t, at, marker))?;
        if is_latin_letter(marker.chars().next()?) && !self.latin_start(at) {
            return None;
        }
        let (era, year) = self.era_and_year(self.space(at + char_len(marker)))?;
        // Two digits after a bare ปี are a length of time or an amount, not a year, when a figure
        // stands before ปี or a duration, number, scale or unit word follows them: ครบ 3 ปี 12
        // เดือน, ต่อปี 25 ล้านบาท.
        if *marker == PI && year.digits == 2 && era.is_none() {
            let before = if at > 0 && self.get(at - 1) == Some(' ') {
                at - 1
            } else {
                at
            };
            let after = self.space(year.end);
            if before
                .checked_sub(1)
                .and_then(|prev| self.get(prev))
                .is_some_and(is_numeral)
                || crate::numbers::amount_word_at(self.t, after)
                || DURATIONS.iter().any(|word| has_at(self.t, after, word))
            {
                return None;
            }
        }
        let base = if *period == PeriodKind::Academic {
            CONF_ACADEMIC
        } else {
            CONF_MARKED
        };
        let reading = if era == Some(Era::Unknown) {
            chula(year)
        } else {
            self.read(year, era, base, |ce, era| {
                Some(DateValue::Year {
                    year: ce,
                    era,
                    period: *period,
                })
            })?
        };
        Some(self.push_year_or_quarter(at, year, reading))
    }

    /// Pushes a year that ends at `year`; a quarter written after it makes it one reading of the
    /// year at 0.5 over both (`ปี 2568 ไตรมาส 2`). Returns where the reading ends.
    fn push_year_or_quarter(&mut self, at: usize, year: YearToken, reading: Reading) -> usize {
        match self.trailing_quarter(year.end) {
            Some(end) => {
                self.push(at..end, quarter_of_year(reading));
                end
            }
            None => {
                self.push_year(at..year.end, reading, Some(year));
                year.end
            }
        }
    }

    /// An era marker and a year: `พ.ศ. 2567`, `ร.ศ. 130`, `จ.ศ. 1387`, `B.E. 2567`, `AD 2024`.
    fn era_first(&mut self, at: usize) -> Option<usize> {
        self.era_before(at)?;
        let (era, year) = self.era_and_year(at)?;
        let reading = if era == Some(Era::Unknown) {
            chula(year)
        } else {
            self.read(year, era, CONF_MARKED, |ce, era| {
                Some(DateValue::Year {
                    year: ce,
                    era,
                    period: PeriodKind::Unknown,
                })
            })?
        };
        Some(self.push_year_or_quarter(at, year, reading))
    }

    /// A year and a Latin era marker after it: `2567 B.E.`, `2024 AD`.
    fn year_then_era(&mut self, at: usize) -> Option<usize> {
        let year = self.year(at, &[2, 4])?;
        let (era, end) = self.latin_era(self.space(year.end))?;
        let reading = self.read(year, Some(era), CONF_MARKED, |ce, era| {
            Some(DateValue::Year {
                year: ce,
                era,
                period: PeriodKind::Unknown,
            })
        })?;
        self.push(at..end, reading);
        Some(end)
    }

    /// A day, then a month name or a numeric month, then a year.
    fn day_first(&mut self, at: usize) -> Option<usize> {
        let (day, digits, end) = self.number(at)?;
        if digits <= 2
            && let Some(end) = self.dashed(at, day, end)
        {
            return Some(end);
        }
        // `15. October 2025`, `15, October 2025`: a day with a stop after it, as some forms write
        // it, or a numbered line before a date; read as the day, below 0.8.
        let stopped = digits <= 2
            && matches!(self.get(end), Some('.' | ','))
            && self.get(end + 1) == Some(' ')
            && self.month_at(end + 2).is_some();
        if matches!(self.get(end), Some('/' | '.' | '-')) && !stopped {
            return self.numeric(at);
        }
        if digits > 2 {
            return None;
        }
        // A letter glued before the day (`l5`, `A15`) leaves no day the reader can read; after
        // it, only an English ordinal suffix (`1st October`, `the 3rd of October`) or a month
        // name (`15Oct 2025`) may follow.
        if at
            .checked_sub(1)
            .and_then(|prev| self.get(prev))
            .is_some_and(code_letter)
        {
            return None;
        }
        let ordinal = self.ordinal_suffix(day, end).filter(|_| !stopped);
        let mut month_at = if stopped {
            end + 2
        } else {
            self.space(ordinal.unwrap_or(end))
        };
        if ordinal.is_some() && has_at(self.t, month_at, "of") && self.latin_end(month_at + 2) {
            month_at = self.space(month_at + 2);
        }
        let (month, month_end) = self.month_at(month_at)?;
        let english = self.get(month_at).is_some_and(is_latin_letter);
        if ordinal.is_some() && !english {
            return None;
        }
        let year_at = self.space(month_end);
        let year = if english {
            self.year(year_at, &[2, 4]).map(|year| (None, year))
        } else {
            self.era_and_year(year_at)
        };
        let Some((era, year)) = year else {
            self.out.day_parts.push(at..end);
            self.day_months.push((at..month_end, day, month));
            return Some(month_end);
        };
        if era == Some(Era::Unknown) {
            return Some(year.end);
        }
        if let Some(reading) = self.read(year, era, CONF_MARKED, |ce, era| {
            NaiveDate::from_ymd_opt(ce, month, day).map(|date| DateValue::Day { date, era })
        }) {
            let conf = if stopped {
                reading.conf.min(CONF_CAP)
            } else {
                reading.conf
            };
            self.push(at..year.end, Reading { conf, ..reading });
        }
        Some(year.end)
    }

    /// An English ordinal suffix right after the day `day` that ends at `end` (`1st`, `2nd`,
    /// `3rd`, `11th`, `22nd`): where it ends.
    fn ordinal_suffix(&self, day: u32, end: usize) -> Option<usize> {
        let suffix = match (day % 10, day % 100) {
            (_, 11..=13) => "th",
            (1, _) => "st",
            (2, _) => "nd",
            (3, _) => "rd",
            _ => "th",
        };
        (has_at(self.t, end, suffix) && self.latin_end(end + 2)).then_some(end + 2)
    }

    /// `25-Jan-2025` or `25-ต.ค.-2568`: a day, a month name and a year joined by dashes.
    fn dashed(&mut self, at: usize, day: u32, end: usize) -> Option<usize> {
        if self.get(end) != Some('-') {
            return None;
        }
        let (month, month_end) = self.month_at(end + 1)?;
        if self.get(month_end) != Some('-') {
            return None;
        }
        let year = self.year(month_end + 1, &[2, 4])?;
        if let Some(reading) = self.read(year, None, CONF_MARKED, |ce, era| {
            NaiveDate::from_ymd_opt(ce, month, day).map(|date| DateValue::Day { date, era })
        }) {
            self.push(at..year.end, reading);
        }
        Some(year.end)
    }

    /// `d/m/y`, `d.m.y` and `d-m-y` with a two- or four-digit year, or `yyyy-mm-dd` and
    /// `yyyy/mm/dd`. A second complete date after a dash ends a range (`1/10/2568-31/12/2568`),
    /// and so does one after a slash when this one is `yyyy-mm-dd`; `ranges` joins them. Any
    /// other figure that continues the date (`1/2/2568,3`, `1/2/3/4`) leaves no date.
    fn numeric(&mut self, at: usize) -> Option<usize> {
        let (first, first_digits, first_end) = self.number(at)?;
        let sep = self.get(first_end)?;
        let (second, second_end) = self.field(first_end + 1, 1..=2)?;
        if self.get(second_end) != Some(sep) {
            return None;
        }
        let third_at = second_end + 1;
        let third_end = digits_end(self.t, third_at);
        let continued = matches!(self.get(third_end), Some('/' | '.' | '-' | ','))
            && self.get(third_end + 1).is_some_and(is_digit);
        let range = match self.get(third_end) {
            Some('-') => self.numeric_shape(third_end + 1),
            Some('/') => first_digits == 4 && sep == '-' && self.numeric_shape(third_end + 1),
            _ => false,
        };
        if continued && !range {
            return None;
        }
        let (third, _) = self.field(third_at, 1..=4)?;
        let third_digits = third_end - third_at;
        let (day, month, year, base) =
            if first_digits == 4 && sep != '.' && (1..=2).contains(&third_digits) {
                (
                    third,
                    second,
                    YearToken {
                        written: i32::try_from(first).ok()?,
                        digits: 4,
                        end: first_end,
                    },
                    CONF_MARKED,
                )
            } else if (1..=2).contains(&first_digits) && matches!(third_digits, 2 | 4) {
                let base = if first > 12 {
                    CONF_MARKED
                } else {
                    CONF_NUMERIC
                };
                (
                    first,
                    second,
                    YearToken {
                        written: i32::try_from(third).ok()?,
                        digits: third_digits,
                        end: third_end,
                    },
                    base,
                )
            } else {
                return None;
            };
        if let Some(reading) = self.read(year, None, base, |ce, era| {
            NaiveDate::from_ymd_opt(ce, month, day).map(|date| DateValue::Day { date, era })
        }) {
            self.push(at..third_end, reading);
        }
        Some(third_end)
    }

    /// A whole numeric date at `at`: the shape `numeric` reads, without what follows it.
    fn numeric_shape(&self, at: usize) -> bool {
        let Some((_, first_digits, first_end)) = self.number(at) else {
            return false;
        };
        let Some(sep) = self
            .get(first_end)
            .filter(|sep| matches!(sep, '/' | '.' | '-'))
        else {
            return false;
        };
        let Some((_, second_end)) = self.field(first_end + 1, 1..=2) else {
            return false;
        };
        let third_digits = digits_end(self.t, second_end + 1) - (second_end + 1);
        self.get(second_end) == Some(sep)
            && ((first_digits == 4 && (1..=2).contains(&third_digits))
                || ((1..=2).contains(&first_digits) && matches!(third_digits, 2 | 4)))
    }

    /// A day the reader could not read right before the month name at `at` (one space allowed,
    /// and `of`): a numeral, letters glued to one (`1st`, `15x`), number words (`สิบห้า`), or a
    /// glyph the text layer could not name. A month read alone there would read one day's
    /// figure as the month's, so it stays below 0.8.
    fn day_unread(&self, at: usize) -> bool {
        let back = |at: usize| {
            if at > 0 && self.get(at - 1) == Some(' ') {
                at - 1
            } else {
                at
            }
        };
        let mut end = back(at);
        if has_before(self.t, end, "of") && self.latin_start(end - 2) {
            end = back(end - 2);
        }
        let mut letters = end;
        while letters > 0 && self.get(letters - 1).is_some_and(code_letter) {
            letters -= 1;
        }
        let before = letters.checked_sub(1).and_then(|prev| self.get(prev));
        if letters < end {
            return before.is_some_and(is_numeral);
        }
        before.is_some_and(|c| is_numeral(c) || unknown_glyph(c))
            || crate::numbers::number_word_ends_at(self.t, end)
    }

    /// A month name, then an optional era marker and a year; or, in English, a day and a year.
    fn month_first(&mut self, at: usize) -> Option<usize> {
        let (month, month_end) = self.month_at(at)?;
        let next = self.space(month_end);
        if self.get(at).is_some_and(is_latin_letter) {
            // `Jan-25`, `Jan-2025`: a month and a year joined by a dash.
            if self.get(month_end) == Some('-')
                && let Some(year) = self.year(month_end + 1, &[2, 4])
            {
                if let Some(reading) = self.read(year, None, CONF_MARKED, |ce, era| {
                    Some(DateValue::Month {
                        year: ce,
                        month,
                        era,
                    })
                }) {
                    self.push(at..year.end, reading);
                }
                return Some(year.end);
            }
            if let Some((day, _, day_end)) = self.number(next).filter(|(_, digits, _)| *digits <= 2)
            {
                // `October 1st, 2025`; another letter glued to the day leaves no date.
                let day_end = match self.ordinal_suffix(day, day_end) {
                    Some(suffix_end) => suffix_end,
                    None if self.get(day_end).is_some_and(code_letter) => return None,
                    None => day_end,
                };
                // Oct 1-15, 2025: a range of days.
                let (last, days_end) = match self
                    .connector_end(day_end, false)
                    .and_then(|to| self.number(to).filter(|(_, digits, _)| *digits <= 2))
                {
                    Some((last, _, last_end)) => (Some(last), last_end),
                    None => (None, day_end),
                };
                let mut year_at = days_end;
                if self.get(year_at) == Some(',') {
                    year_at += 1;
                }
                let year_at = self.space(year_at);
                return match self.year(year_at, &[4]) {
                    Some(year) => {
                        if let Some(reading) = self.read(year, None, CONF_MARKED, |ce, era| {
                            NaiveDate::from_ymd_opt(ce, month, day)
                                .map(|date| DateValue::Day { date, era })
                        }) {
                            let reading = match (last, reading.value) {
                                (Some(last), DateValue::Day { date, era }) => {
                                    let end = date
                                        .with_day(last)
                                        .map(|date| DateValue::Day { date, era });
                                    match end {
                                        Some(end) => as_range(reading, end),
                                        None => Reading {
                                            conf: reading.conf.min(CONF_RANGE),
                                            ..reading
                                        },
                                    }
                                }
                                _ => reading,
                            };
                            self.push(at..year.end, reading);
                        }
                        Some(year.end)
                    }
                    None => {
                        self.out.day_parts.push(next..days_end);
                        self.day_months.push((at..days_end, day, month));
                        Some(days_end)
                    }
                };
            }
            let year = self.year(next, &[4])?;
            let reading = self.read(year, None, CONF_MARKED, |ce, era| {
                Some(DateValue::Month {
                    year: ce,
                    month,
                    era,
                })
            })?;
            let reading = self.unread_day_caps(at, reading);
            self.push(at..year.end, reading);
            return Some(year.end);
        }
        let (era, year) = self.era_and_year(next)?;
        if era == Some(Era::Unknown) {
            return Some(year.end);
        }
        if let Some(reading) = self.read(year, era, CONF_MARKED, |ce, era| {
            Some(DateValue::Month {
                year: ce,
                month,
                era,
            })
        }) {
            let reading = self.unread_day_caps(at, reading);
            self.push(at..year.end, reading);
        }
        Some(year.end)
    }

    /// A month whose name at `at` follows a day the reader could not read, capped below 0.8.
    fn unread_day_caps(&self, at: usize, reading: Reading) -> Reading {
        if self.day_unread(at) {
            Reading {
                conf: reading.conf.min(CONF_CAP),
                ..reading
            }
        } else {
            reading
        }
    }

    /// A month name at `at` as a whole token, longest alias first: its month and end.
    pub(crate) fn month_at(&self, at: usize) -> Option<(u32, usize)> {
        let c = self.get(at)?;
        if is_latin_letter(c) {
            if !self.latin_start(at) {
                return None;
            }
            return (1..)
                .zip(ENGLISH_MONTHS)
                .find_map(|(month, (full, short))| {
                    let mut found = None;
                    for alias in [full, "sept", short] {
                        if alias == "sept" && month != 9 {
                            continue;
                        }
                        if has_at(self.t, at, alias) {
                            let mut end = at + char_len(alias);
                            if alias != full && self.get(end) == Some('.') {
                                end += 1;
                            }
                            if self.latin_end(end) {
                                found = Some((month, end));
                                break;
                            }
                        }
                    }
                    found
                });
        }
        if !is_thai(c) {
            return None;
        }
        let thai_end = |end: usize| self.get(end).is_none_or(|next| !is_thai(next));
        for (month, (full, truncated)) in (1..).zip(THAI_MONTHS) {
            for name in [full, truncated] {
                let end = at + char_len(name);
                if has_at(self.t, at, name) && thai_end(end) {
                    return Some((month, end));
                }
            }
        }
        let before = at.checked_sub(1).and_then(|prev| self.get(prev));
        if before.is_some_and(|prev| is_thai(prev) || prev == '.') {
            return None;
        }
        for (month, (first, second)) in (1..).zip(THAI_ABBREVIATIONS) {
            if let Some(end) = self.abbreviation(at, first, second)
                && thai_end(end)
            {
                return Some((month, end));
            }
        }
        None
    }

    /// `ม.ค.`, `ม.ค`, `ม. ค.`, `ม. ค` or `มค` at `at`: where it ends.
    fn abbreviation(&self, at: usize, first: &str, second: &str) -> Option<usize> {
        if !has_at(self.t, at, first) {
            return None;
        }
        let mut next = at + char_len(first);
        if self.get(next) == Some('.') {
            next = self.space(next + 1);
            if !has_at(self.t, next, second) {
                return None;
            }
            next += char_len(second);
            if self.get(next) == Some('.') {
                next += 1;
            }
            return Some(next);
        }
        has_at(self.t, next, second).then_some(next + char_len(second))
    }

    /// A connector at `at`, one space allowed before and after it and a filler word (วันที่,
    /// เดือน, วัน) after it: where the right part starts. Range connectors: `-`, `—`, `~`, `→`,
    /// `->`, ถึง, จนถึง, ไปจนถึง, จนกระทั่ง, `to`, `through`, `thru`, `till`, `until`, `up to` and
    /// `up to and including`; when `lists` is true, list connectors too: และ, หรือ, กับ, `,`, `&`,
    /// `and` and `or`.
    fn connector_end(&self, at: usize, lists: bool) -> Option<usize> {
        let from = self.space(at);
        let latin = |word: &str| {
            has_at(self.t, from, word)
                && self.latin_start(from)
                && self.latin_end(from + char_len(word))
        };
        let end = if has_at(self.t, from, "->") {
            from + 2
        } else if matches!(self.get(from), Some('-' | '\u{2014}' | '~' | '\u{2192}')) {
            from + 1
        } else if let Some(word) = RANGE_WORDS.iter().find(|word| has_at(self.t, from, word)) {
            from + char_len(word)
        } else if let Some(word) = LATIN_RANGE_WORDS.iter().find(|word| latin(word)) {
            from + char_len(word)
        } else if !lists {
            return None;
        } else if matches!(self.get(from), Some(',' | '&')) {
            from + 1
        } else if let Some(word) = LIST_WORDS.iter().find(|word| has_at(self.t, from, word)) {
            from + char_len(word)
        } else {
            let word = ["and", "or"].into_iter().find(|word| latin(word))?;
            from + char_len(word)
        };
        let next = self.space(end);
        Some(
            FILLERS
                .iter()
                .find(|filler| has_at(self.t, next, filler))
                .map_or(next, |filler| self.space(next + char_len(filler))),
        )
    }

    /// A connector right before `right_start`, one space allowed on each side and a filler word
    /// before the right part: where the left part ends. The connectors of `connector_end`.
    fn connector_before(&self, right_start: usize, lists: bool) -> Option<usize> {
        let back = |at: usize| {
            if at > 0 && self.get(at - 1) == Some(' ') {
                at - 1
            } else {
                at
            }
        };
        let mut at = back(right_start);
        if let Some(filler) = FILLERS.iter().find(|filler| has_before(self.t, at, filler)) {
            at = back(at - char_len(filler));
        }
        let latin = |word: &str| {
            has_before(self.t, at, word)
                && self.latin_start(at - char_len(word))
                && self.latin_end(at)
        };
        let start = if has_before(self.t, at, "->") {
            at - 2
        } else if at > 0 && matches!(self.get(at - 1), Some('-' | '\u{2014}' | '~' | '\u{2192}')) {
            at - 1
        } else if let Some(word) = RANGE_WORDS.iter().find(|word| has_before(self.t, at, word)) {
            at - char_len(word)
        } else if let Some(word) = LATIN_RANGE_WORDS.iter().find(|word| latin(word)) {
            at - char_len(word)
        } else if !lists {
            return None;
        } else if at > 0 && matches!(self.get(at - 1), Some(',' | '&')) {
            at - 1
        } else if let Some(word) = LIST_WORDS.iter().find(|word| has_before(self.t, at, word)) {
            at - char_len(word)
        } else {
            let word = ["and", "or"].into_iter().find(|word| latin(word))?;
            at - char_len(word)
        };
        Some(back(start))
    }

    /// Joins ranges and lists: two dates with a range connector between (and a list connector
    /// when both are years), an ISO interval (`2025-10-01/2025-12-31`), bare years after a marked
    /// one (`ปี 2567-2569`, `FY2024-2026`, `ปี 2567/68`, `ปี 2566, 2567 และ 2568`), and a bare day,
    /// month, or day and month before a date (`1-31 ต.ค. 2568`, `ต.ค.-ธ.ค. 2568`,
    /// `15 และ 16 ต.ค. 2568`). Each is one reading over the whole range or list at 0.5, its first
    /// date as the value and the others as the alternatives, so no item reads as the date of
    /// what they cover together.
    fn ranges(&mut self) {
        let mut hits = std::mem::take(&mut self.out.hits).into_iter().peekable();
        let mut out: Vec<Hit> = Vec::with_capacity(hits.len());
        while let Some(mut hit) = hits.next() {
            crate::found::work(1);
            if let Some(year) = hit.year {
                let next_start = hits.peek().map_or(usize::MAX, |next| next.range.start);
                if let Some((end, values)) = self
                    .years_after(&hit, year)
                    .filter(|(end, _)| *end <= next_start)
                {
                    hit = into_list(hit, end, values);
                }
            }
            if let Some(prev) = out.last() {
                // A list connector joins years, and any two dates after ระหว่าง or `between`.
                let lists = (is_year(&prev.value) && is_year(&hit.value))
                    || self.between_before(prev.range.start);
                let days = matches!(
                    (prev.value, hit.value),
                    (DateValue::Day { .. }, DateValue::Day { .. })
                );
                let interval = days
                    && self.get(prev.range.end) == Some('/')
                    && hit.range.start == prev.range.end + 1;
                if (interval || self.connector_end(prev.range.end, lists) == Some(hit.range.start))
                    && let Some(prev) = out.pop()
                {
                    out.push(into_range(prev, &hit));
                    continue;
                }
            }
            let floor = out.last().map_or(0, |prev| prev.range.end);
            if let Some((start, value)) = self.left_part(&hit, floor) {
                out.push(Hit {
                    range: start..hit.range.end,
                    value,
                    conf: CONF_RANGE.min(hit.conf),
                    flags: hit.flags,
                    alts: vec![(hit.value, CONF_RANGE)],
                    year: None,
                    joined: true,
                });
                continue;
            }
            out.push(hit);
        }
        self.out.hits = out;
        // A bare day before a day and month with no year is a date part too: 15-16 ต.ค.
        let mut parts = Vec::new();
        for (range, _, _) in &self.day_months {
            if let Some(start) = self
                .connector_before(range.start, true)
                .and_then(|left_end| self.bare_day(left_end, 0).map(|(start, _)| start..left_end))
            {
                parts.push(start);
            }
        }
        if !parts.is_empty() {
            self.out.day_parts.extend(parts);
            self.out.day_parts.sort_by_key(|part| part.start);
        }
    }

    /// ระหว่าง or `between` right before `start` (one space and a filler word allowed): the
    /// two dates after it, joined by และ, กับ or `and`, are the ends of a range.
    fn between_before(&self, start: usize) -> bool {
        let back = |at: usize| {
            if at > 0 && self.get(at - 1) == Some(' ') {
                at - 1
            } else {
                at
            }
        };
        let mut at = back(start);
        if let Some(filler) = FILLERS.iter().find(|filler| has_before(self.t, at, filler)) {
            at = back(at - char_len(filler));
        }
        has_before(self.t, at, BETWEEN)
            || (has_before(self.t, at, "between")
                && self.latin_start(at - char_len("between"))
                && self.latin_end(at))
    }

    /// Bare years after the marked year `year` that ends `hit`: a range (`ปี 2567-2569`,
    /// `ปี 2567/68`, `ปี 2567 จนถึง 2569`) or a list (`ปี 2566, 2567 และ 2568`, with a space for a
    /// comma too). Where the last ends and the reading of each. No amount word may follow one
    /// (`ยอดขายปี 2567 ถึง 2570 ล้านบาท` reached an amount), and a year after a plain space joins
    /// only when another connector follows it.
    fn years_after(&self, hit: &Hit, year: YearToken) -> Option<(usize, Vec<DateValue>)> {
        let mut values = Vec::new();
        let mut end = year.end;
        loop {
            let (at, spaced) = if self.get(end) == Some('/') {
                (end + 1, false)
            } else if let Some(at) = self.connector_end(end, true) {
                (at, false)
            } else if self.get(end) == Some(' ') {
                (end + 1, true)
            } else {
                break;
            };
            let Some(next) = self.year(at, &[2, 4]) else {
                break;
            };
            if crate::numbers::amount_word_at(self.t, self.space(next.end))
                || (spaced && self.connector_end(next.end, true).is_none())
            {
                break;
            }
            let Some(value) =
                continued_delta(year, next).and_then(|delta| shift_years(&hit.value, delta))
            else {
                break;
            };
            values.push(value);
            end = next.end;
        }
        (!values.is_empty()).then_some((end, values))
    }

    /// A bare day, a month name, or a day and month with no year, before `hit` with a connector
    /// between and after `floor` (the end of the hit before): where it starts and its reading,
    /// in the year of `hit` (the year before when its month comes later).
    fn left_part(&self, hit: &Hit, floor: usize) -> Option<(usize, DateValue)> {
        let (year, end_month, era) = match hit.value {
            DateValue::Day { date, era } => (date.year(), date.month(), era),
            DateValue::Month { year, month, era } => (year, month, era),
            _ => return None,
        };
        let left_end = self.connector_before(hit.range.start, true)?;
        let in_year = |month: u32| if month > end_month { year - 1 } else { year };
        let day_month = self
            .day_months
            .get(
                self.day_months
                    .partition_point(|(range, _, _)| range.end < left_end),
            )
            .filter(|(range, _, _)| range.end == left_end && range.start >= floor);
        if let Some((range, day, month)) = day_month {
            let date = NaiveDate::from_ymd_opt(in_year(*month), *month, *day)?;
            return Some((range.start, DateValue::Day { date, era }));
        }
        let months = &self.out.months;
        let month_name = months
            .get(months.partition_point(|range| range.end < left_end))
            .filter(|range| range.end == left_end && range.start >= floor);
        if let Some(range) = month_name {
            let (month, _) = self.month_at(range.start)?;
            let year = in_year(month);
            return Some((range.start, DateValue::Month { year, month, era }));
        }
        if !matches!(hit.value, DateValue::Day { .. }) {
            return None;
        }
        let (start, day) = self.bare_day(left_end, floor)?;
        let date = NaiveDate::from_ymd_opt(year, end_month, day)?;
        Some((start, DateValue::Day { date, era }))
    }

    /// A day number of one or two digits that ends at `end`, after `floor`: where it starts and
    /// its value.
    fn bare_day(&self, end: usize, floor: usize) -> Option<(usize, u32)> {
        let start = (floor.max(end.saturating_sub(2))..end)
            .find(|start| self.t[*start..end].iter().all(|c| is_digit(*c)))?;
        let (day, _, day_end) = self.number(start)?;
        (day_end == end).then_some((start, day))
    }
}

fn with_flags(mut reading: Reading, flags: Flags) -> Reading {
    reading.flags |= flags;
    reading
}

/// A reading of a range: its start, with its end as the alternative, both at 0.5 at most.
fn as_range(mut reading: Reading, end: DateValue) -> Reading {
    reading.conf = reading.conf.min(CONF_RANGE);
    reading.alts = vec![(end, CONF_RANGE)];
    reading
}

/// A quarter of a year that is not fiscal: the year is read, but which months the quarter
/// covers depends on the kind of year, so the reading drops to 0.5.
fn quarter_of_year(mut reading: Reading) -> Reading {
    reading.conf = reading.conf.min(CONF_QUARTER_OF_YEAR);
    reading
}

/// `left` stretched over `right` as a range or list that ends with it: `right` is one more
/// alternative of a list `left` already began, else the only one (a two-digit year's other
/// century is not repeated there).
fn into_range(left: Hit, right: &Hit) -> Hit {
    let mut alts = if left.joined { left.alts } else { Vec::new() };
    alts.push((right.value, CONF_RANGE));
    Hit {
        range: left.range.start..right.range.end,
        value: left.value,
        conf: CONF_RANGE.min(left.conf).min(right.conf),
        flags: left.flags | right.flags,
        alts,
        year: None,
        joined: true,
    }
}

/// `hit` stretched to `end` over the years `values` after it.
fn into_list(hit: Hit, end: usize, values: Vec<DateValue>) -> Hit {
    Hit {
        range: hit.range.start..end,
        conf: CONF_RANGE.min(hit.conf),
        alts: values
            .into_iter()
            .map(|value| (value, CONF_RANGE))
            .collect(),
        year: None,
        joined: true,
        ..hit
    }
}

/// How many years `next` is after `first` when it may continue it in a range or a list: two
/// digits continue the century of four (`2567-69`) and are 1 to 20 years on; four digits are
/// within 100 years either way.
fn continued_delta(first: YearToken, next: YearToken) -> Option<i32> {
    if next.digits == 2 && first.digits == 4 {
        let mut written = first.written - first.written.rem_euclid(100) + next.written;
        if written <= first.written {
            written += 100;
        }
        Some(written - first.written).filter(|delta| (1..=20).contains(delta))
    } else {
        Some(next.written - first.written).filter(|delta| (1..=100).contains(&delta.abs()))
    }
}

fn is_year(value: &DateValue) -> bool {
    matches!(value, DateValue::Year { .. } | DateValue::Period { .. })
}

/// The same kind of value `delta` years later (earlier when negative); a fiscal period stays a
/// fiscal year.
fn shift_years(value: &DateValue, delta: i32) -> Option<DateValue> {
    Some(match *value {
        DateValue::Year { year, era, period } => DateValue::Year {
            year: year.checked_add(delta)?,
            era,
            period,
        },
        DateValue::Month { year, month, era } => DateValue::Month {
            year: year.checked_add(delta)?,
            month,
            era,
        },
        DateValue::Day { date, era } => DateValue::Day {
            date: NaiveDate::from_ymd_opt(
                date.year().checked_add(delta)?,
                date.month(),
                date.day(),
            )?,
            era,
        },
        DateValue::Period { label, .. } => fiscal_period(label.checked_add(delta)?)?,
    })
}

/// `จ.ศ. N`: kept as written, because KatWork does not convert the Chula Sakarat era.
fn chula(year: YearToken) -> Reading {
    Reading {
        value: DateValue::Year {
            year: year.written,
            era: Era::Unknown,
            period: PeriodKind::Unknown,
        },
        conf: CONF_OTHER_ERA,
        flags: Flags::OTHER_ERA,
        alts: Vec::new(),
    }
}

/// The fiscal year named by the CE year it ends in: 1 October of the year before to 30 September.
fn fiscal_period(label: i32) -> Option<DateValue> {
    Some(DateValue::Period {
        kind: PeriodKind::Fiscal,
        label,
        start: NaiveDate::from_ymd_opt(label - 1, 10, 1)?,
        end: NaiveDate::from_ymd_opt(label, 9, 30)?,
    })
}

/// Quarter 1 is October to December of the year before the label, quarters 2 to 4 the
/// following three-month runs of the label year.
fn quarter_period(label: i32, quarter: u32) -> Option<DateValue> {
    let (year, first, last, last_day) = match quarter {
        1 => (label - 1, 10, 12, 31),
        2 => (label, 1, 3, 31),
        3 => (label, 4, 6, 30),
        4 => (label, 7, 9, 30),
        _ => return None,
    };
    Some(DateValue::Period {
        kind: PeriodKind::Fiscal,
        label,
        start: NaiveDate::from_ymd_opt(year, first, 1)?,
        end: NaiveDate::from_ymd_opt(year, last, last_day)?,
    })
}

/// The first and last day a value covers.
fn days_of(value: &DateValue) -> Option<(NaiveDate, NaiveDate)> {
    match *value {
        DateValue::Day { date, .. } => Some((date, date)),
        DateValue::Month { year, month, .. } => {
            let first = NaiveDate::from_ymd_opt(year, month, 1)?;
            let next = if month == 12 {
                NaiveDate::from_ymd_opt(year + 1, 1, 1)?
            } else {
                NaiveDate::from_ymd_opt(year, month + 1, 1)?
            };
            Some((first, next.pred_opt()?))
        }
        DateValue::Year { year, .. } => Some((
            NaiveDate::from_ymd_opt(year, 1, 1)?,
            NaiveDate::from_ymd_opt(year, 12, 31)?,
        )),
        DateValue::Period { start, end, .. } => Some((start, end)),
    }
}

/// Compares two dates or periods by meaning, never by text: the first rule that applies.
///
/// A value of era `Unknown` is `Incomparable` with anything. `Day` with `Day` and `Month` with
/// `Month` are `Same` or `Different`. `Year` with `Year`: equal years of one kind are `Same`,
/// equal years with one kind `Unknown` `Ambiguous`, equal years of two known kinds
/// `KindDiffers`, other years `Different`. `Period` with `Period`: one kind and the same days
/// `Same`, one kind and other days `Different`, two kinds `KindDiffers`. A calendar `Year` and a
/// fiscal `Period` are `KindDiffers`; a `Year` of kind `Unknown` and a fiscal `Period`
/// `Ambiguous`, whatever the years. Anything else, such as a `Day` and a `Year`, is
/// `Incomparable`.
pub fn compare_periods(a: &DateValue, b: &DateValue) -> PeriodCmp {
    let unknown_era = |value: &DateValue| {
        matches!(
            value,
            DateValue::Day {
                era: Era::Unknown,
                ..
            } | DateValue::Month {
                era: Era::Unknown,
                ..
            } | DateValue::Year {
                era: Era::Unknown,
                ..
            }
        )
    };
    if unknown_era(a) || unknown_era(b) {
        return PeriodCmp::Incomparable;
    }
    let same = |equal: bool| {
        if equal {
            PeriodCmp::Same
        } else {
            PeriodCmp::Different
        }
    };
    match (*a, *b) {
        (DateValue::Day { date: x, .. }, DateValue::Day { date: y, .. }) => same(x == y),
        (
            DateValue::Month {
                year: xy,
                month: xm,
                ..
            },
            DateValue::Month {
                year: yy,
                month: ym,
                ..
            },
        ) => same(xy == yy && xm == ym),
        (
            DateValue::Year {
                year: xy,
                period: xk,
                ..
            },
            DateValue::Year {
                year: yy,
                period: yk,
                ..
            },
        ) => {
            if xy != yy {
                PeriodCmp::Different
            } else if xk == yk {
                PeriodCmp::Same
            } else if xk == PeriodKind::Unknown || yk == PeriodKind::Unknown {
                PeriodCmp::Ambiguous
            } else {
                PeriodCmp::KindDiffers
            }
        }
        (
            DateValue::Period {
                kind: xk,
                start: xs,
                end: xe,
                ..
            },
            DateValue::Period {
                kind: yk,
                start: ys,
                end: ye,
                ..
            },
        ) => {
            if xk != yk {
                PeriodCmp::KindDiffers
            } else {
                same(xs == ys && xe == ye)
            }
        }
        (
            DateValue::Year { period, .. },
            DateValue::Period {
                kind: PeriodKind::Fiscal,
                ..
            },
        )
        | (
            DateValue::Period {
                kind: PeriodKind::Fiscal,
                ..
            },
            DateValue::Year { period, .. },
        ) => match period {
            PeriodKind::Calendar => PeriodCmp::KindDiffers,
            PeriodKind::Unknown => PeriodCmp::Ambiguous,
            _ => PeriodCmp::Incomparable,
        },
        _ => PeriodCmp::Incomparable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_written_as_normalize_th_writes_them() {
        let mut words: Vec<&str> = vec![PI, FISCAL, FISCAL_SHORT, QUARTER, THI, KHONG];
        words.extend(YEAR_MARKERS.iter().map(|(marker, _)| *marker));
        words.extend(THAI_ERAS.iter().map(|(marker, _)| *marker));
        words.extend(
            THAI_MONTHS
                .iter()
                .flat_map(|(full, truncated)| [*full, *truncated]),
        );
        words.extend(
            THAI_ABBREVIATIONS
                .iter()
                .flat_map(|(first, second)| [*first, *second]),
        );
        for word in words {
            assert_eq!(crate::normalize_th(word).text, word, "{word:?}");
        }
    }
}
