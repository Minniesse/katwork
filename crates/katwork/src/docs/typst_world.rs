//! KatWork's own Typst World: one template, its data and the bundled fonts (SP2a Task 32). It
//! reads no file, no package and no system font: a Typst import of anything else fails.
use std::{
    path::PathBuf,
    sync::{
        LazyLock, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use typst::{
    Library, LibraryExt, World,
    diag::{FileError, FileResult},
    foundations::{Bytes, Datetime, Duration},
    syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot},
    text::{Font, FontBook},
    utils::LazyHash,
};

use super::{DocError, deadline};

const TEMPLATE: &str = include_str!("report.typ");

/// The six bundled fonts (Task 5's set, guarded by tests/fonts.rs), in `font()`'s index order.
const FONT_FILES: [&[u8]; 6] = [
    include_bytes!("../../assets/fonts/Sarabun-Regular.ttf"),
    include_bytes!("../../assets/fonts/Sarabun-Bold.ttf"),
    include_bytes!("../../assets/fonts/Sarabun-Italic.ttf"),
    include_bytes!("../../assets/fonts/Sarabun-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/NotoSansThai-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansThai-Bold.ttf"),
];

static FONTS: LazyLock<Vec<Font>> = LazyLock::new(|| {
    FONT_FILES
        .iter()
        .map(|file| Font::new(Bytes::new(*file), 0).expect("a bundled font"))
        .collect()
});
static BOOK: LazyLock<LazyHash<FontBook>> =
    LazyLock::new(|| LazyHash::new(FontBook::from_fonts(FONTS.iter())));
static LIBRARY: LazyLock<LazyHash<Library>> = LazyLock::new(|| LazyHash::new(Library::default()));
static MAIN: LazyLock<FileId> = LazyLock::new(|| project_file("/report.typ"));
static DATA: LazyLock<FileId> = LazyLock::new(|| project_file("/data.json"));

// `FileId`s are interned in a global table that panics after 65,535 distinct paths: the world
// interns two, once per process.
fn project_file(path: &str) -> FileId {
    RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new(path).expect("a fixed path"),
    )
    .intern()
}

/// Whether a bundled font has a glyph for `c`.
pub fn covers(c: char) -> bool {
    FONTS
        .iter()
        .any(|font| font.info().coverage.contains(c as u32))
}

/// The payload `ReportWorld::font` unwinds with when the job's deadline, cancel token or memory
/// budget ends it. It is raised with `resume_unwind`, so no panic message is printed.
pub struct DeadlineStop;

/// One report's World: the template, its data (`/data.json`) and the bundled fonts.
pub struct ReportWorld {
    data: Bytes,
    source: Source,
    /// The deadline error `font()` met, which stopped the compile.
    failed: OnceLock<DocError>,
    /// Requests for any file but the report's data.
    foreign: AtomicUsize,
}

impl ReportWorld {
    pub fn new(data_json: Vec<u8>) -> ReportWorld {
        ReportWorld {
            data: Bytes::new(data_json),
            source: Source::new(*MAIN, TEMPLATE.into()),
            failed: OnceLock::new(),
            foreign: AtomicUsize::new(0),
        }
    }

    /// The deadline error `font()` recorded, if any.
    pub fn failed(&self) -> Option<DocError> {
        self.failed.get().copied()
    }

    /// How many files, other than the report's own data and template, Typst asked for.
    pub fn foreign_requests(&self) -> usize {
        self.foreign.load(Ordering::Relaxed)
    }

    fn refuse<T>(&self) -> FileResult<T> {
        self.foreign.fetch_add(1, Ordering::Relaxed);
        // An empty path: the error never reaches anyone, and it carries no content.
        Err(FileError::NotFound(PathBuf::new()))
    }
}

impl World for ReportWorld {
    fn library(&self) -> &LazyHash<Library> {
        &LIBRARY
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &BOOK
    }

    fn main(&self) -> FileId {
        *MAIN
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == *MAIN {
            Ok(self.source.clone())
        } else {
            self.refuse()
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == *DATA {
            Ok(self.data.clone())
        } else {
            self.refuse()
        }
    }

    /// Checks the pool's deadline (and memory budget): Typst calls this thousands of times per
    /// layout and has no deadline of its own.
    ///
    /// On an error it records it and unwinds with `DeadlineStop`, which the Typst draw adapter
    /// (`typst_draw.rs`) catches: returning no font instead would make a memoized call impure,
    /// which comemo refuses.
    fn font(&self, index: usize) -> Option<Font> {
        if let Err(error) = deadline::check() {
            let _ = self.failed.set(error);
            std::panic::resume_unwind(Box::new(DeadlineStop));
        }
        FONTS.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}
