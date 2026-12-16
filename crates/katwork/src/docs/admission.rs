//! Admission: the one step per written format that takes a Kat's content and returns the content
//! to write, or a refusal code. The writers record what admission returns (ADR-0007), so every
//! pre-write content check of a format lives here, in the order the format has always run them.

use super::{
    content::{
        DocContent, SheetSpec, check_doc, check_sheets, doubled_mark_in_doc, stray_start_in_doc,
        thai_mark_checks_in_doc, thai_mark_checks_in_sheets,
    },
    typst_report::{check_pdf_content, strip_word_joiners},
};

/// The refusal code, with its place where the rule gives one (`stray_thai_mark U+0E48 block:1`).
/// Never content.
pub type Refusal = String;

/// Admits content for a DOCX. Word joiners stay in the recorded text.
pub fn admit_docx(mut content: DocContent) -> Result<DocContent, Refusal> {
    check_doc(&mut content).map_err(|e| e.0.to_owned())?;
    thai_mark_checks_in_doc(&content)?;
    Ok(content)
}

/// Admits sheets for an XLSX. Word joiners stay in the recorded text.
pub fn admit_xlsx(mut sheets: Vec<SheetSpec>) -> Result<Vec<SheetSpec>, Refusal> {
    check_sheets(&mut sheets).map_err(|e| e.0.to_owned())?;
    thai_mark_checks_in_sheets(&sheets)?;
    Ok(sheets)
}

/// Admits content for a PDF report. Word joiners are dropped first (the fonts have no glyph for
/// one), so what is recorded is what is drawn (ADR-0007). It has no `stray_mark_in_doc` of its own:
/// `check_pdf_content` covers a stray mark.
pub fn admit_pdf(mut content: DocContent) -> Result<DocContent, Refusal> {
    strip_word_joiners(&mut content);
    check_doc(&mut content).map_err(|e| e.0.to_owned())?;
    check_pdf_content(&content)?;
    stray_start_in_doc(&content)?;
    doubled_mark_in_doc(&content)?;
    Ok(content)
}
