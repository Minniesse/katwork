// KatWork's PDF report. Every string comes from /data.json and is inserted as a value, never
// parsed as markup or code, so a Kat's text is always literal.
#let data = json("/data.json")
// One `set page`, no page breaks: layout must stay on the calling thread for the deadline and
// memory budget.
#set page(paper: "a4", margin: 2.5cm)
#set text(font: ("Sarabun", "Noto Sans Thai"), lang: "th", size: 11pt)
#set par(justify: false, linebreaks: "simple")
#set footnote(numbering: "[1]")
#let src = data.sources.map(s => (s.citation_id, s.display)).to-dict()
#let inl(xs) = for x in xs {
  if type(x) == str { x } else {
    x.claim.text
    for c in x.claim.cite { footnote(src.at(c)) }
  }
}
#if data.title != none { heading(level: 1, data.title) }
#for b in data.blocks {
  if b.type == "heading" { heading(level: b.level + 1, [#inl(b.text)]) }
  else if b.type == "paragraph" { par[#inl(b.text)] }
  else if b.type == "list" {
    let items = b.items.map(i => [#inl(i)])
    if b.ordered { enum(..items) } else { list(..items) }
  } else if b.type == "table" {
    // The header is an ordinary first row, so it is never repeated on a later page.
    let cell(i, c) = if b.head and i == 0 { strong[#inl(c)] } else { [#inl(c)] }
    // A figure is never given a break, so its column is at least as wide as it: otherwise Typst
    // shrinks `auto` columns to a share of the text width and draws the figure over the next
    // cell. Where the table fits, every column stays `auto`. Where it does not, a column with a
    // figure gets that figure's width (plus the insets), the others share the rest, and a table
    // whose figures alone are wider than the page runs past the margin and is refused.
    // The figures of each cell come from the data (`figures`, one `(pieces, cited)` pair per token
    // that holds a numeral: the pieces it may break between, a figure with its unit letters being
    // one), made by the same rule that softens long runs and held to the scanner's `uncited_claims`
    // by a test: one definition of a figure's characters, not a copy here.
    let plain(c) = c.map(x => if type(x) == str { x } else { x.claim.text }).join("")
    let mark(cited) = if cited { measure(super[\[00\]]).width } else { 0pt }
    // The widest piece of a column's figures: what the column must give at least.
    let figure_width(c) = {
      let w = 0pt
      for (pieces, cited) in c {
        for piece in pieces { w = calc.max(w, measure(piece).width + mark(cited)) }
      }
      w
    }
    // The widest whole token: what the column gives when the table has room, so that a range such
    // as `2019–2023` that fits is not drawn on two lines.
    let whole_width(c) = {
      let w = 0pt
      for (pieces, cited) in c { w = calc.max(w, measure(pieces.join("")).width + mark(cited)) }
      w
    }
    // On a retry a row listed in `data.keep` for this group stays whole on its page: a footnote in
    // a cell that a page breaks cannot be tagged or read back.
    let n = b.rows.at(0).len()
    text(size: b.size * 1pt, layout(size => {
      let natural = range(n).map(j => calc.max(0pt, ..b.rows.map(r => measure(plain(r.at(j))).width)))
      let fixed = range(n).map(j => calc.max(0pt, ..b.figures.map(r => figure_width(r.at(j)))))
      let whole = range(n).map(j => calc.max(0pt, ..b.figures.map(r => whole_width(r.at(j)))))
      let fits = natural.sum() + n * 4pt <= size.width
      // The widest word of a column, to choose roomy widths. A Thai word counts as one syllable:
      // where it breaks is Typst's to find. A guess that is wrong draws a word across a rule,
      // which the renderer refuses, and the table is drawn again with the old widths.
      let thai(w) = w.clusters().any(k => k >= "\u{0e00}" and k <= "\u{0e7f}")
      let syllable = measure("\u{0e01}\u{0e35}\u{0e49}").width
      let words(c) = plain(c).replace("\u{200b}", " ").split(" ")
      let word(c) = words(c).map(w => if thai(w) { syllable } else { measure(w).width })
      let widest = range(n).map(j => calc.max(0pt, ..b.rows.map(r => calc.max(0pt, ..word(r.at(j))))))
      // Whole tokens only where every column still keeps its widest word, else the pieces.
      let room = range(n).map(j => calc.max(whole.at(j), widest.at(j)) + 4pt).sum() <= size.width
      let pick(r) = range(n).map(j => if fits or fixed.at(j) == 0pt { auto }
        else if r { calc.max(whole.at(j), widest.at(j)) + 4pt } else { fixed.at(j) + 4pt })
      // A group crossed with no other widths to try gets, in its retry, the width its crossing
      // line needs, measured by the renderer (`need`, per column, 0 where nothing crossed).
      let need = data.need.at(str(b.group), default: none)
      let columns = if need == none { pick(room and not data.fixed.contains(b.group)) }
        else { pick(false).enumerate().map(((j, c)) => if need.at(j, default: 0) > 0 { need.at(j) * 1pt } else { c }) }
      // Every draw is as it was before the date-range break (`rows`, `figures`), but the first
      // draw of a table without room: its rows may break a date range after its dash and take a
      // Thai digit as part of its figure (`rows_new`), with the narrower widths of its pieces.
      // The decisions above (`fits`, `room`) are always made from the old rows.
      let fresh = need == none and not data.fixed.contains(b.group) and not room and not fits
      let rows = if fresh { b.rows_new } else { b.rows }
      let columns = if fresh {
        range(n).map(j => {
          let w = calc.max(0pt, ..b.figures_new.map(r => figure_width(r.at(j))))
          if w == 0pt { auto } else { w + 4pt }
        })
      } else { columns }
      // The marker tells the renderer which table the text after it belongs to, and whether the
      // old widths would lay it out differently: not the fresh draw, whose retry is the old one.
      let differs = not fresh and columns != pick(false)
      // Tied dates (#280): in the last draw of the report, the renderer gives each group the
      // widths Typst drew it with (`data.tie`, read from the document), and the cells of a Thai
      // month-name date range (`rows_tied`) are drawn as two dates that never break inside. Every
      // column keeps exactly its width there, never `auto`, which would resolve again against the
      // new text and take room from the columns beside it; only a date column grows, to its
      // widest piece, from the room the line has left. Where that is more than the line, the
      // table is drawn as before.
      let tie = data.tie.at(str(b.group), default: none)
      let tied = tie != none and tie.len() == n and b.rows_tied != none
      let dates(j) = {
        let w = 0pt
        for (i, r) in b.figures_tied.enumerate() {
          if r.at(j) != none {
            for (pieces, cited) in r.at(j) {
              for piece in pieces {
                let shown = if b.head and i == 0 { strong[#piece] } else { piece }
                w = calc.max(w, measure(shown).width + mark(cited))
              }
            }
          }
        }
        w
      }
      let widths = if tied { range(n).map(j => {
        let date = dates(j)
        if date > 0pt { calc.max(tie.at(j) * 1pt, date + 4pt) } else { tie.at(j) * 1pt }
      }) } else { none }
      // The sum is compared with a rounding margin: main's own columns may fill the line exactly.
      let tied = tied and widths.sum() <= size.width + 0.01pt
      let columns = if tied { widths } else { columns }
      let rows = if tied {
        rows.enumerate().map(((i, r)) => r.enumerate().map(((j, c)) => {
          let t = b.rows_tied.at(i).at(j)
          if t == none { c } else { t }
        }))
      } else { rows }
      // The rows #295 kept whole (`data.keep`) stay whole in the tied draw too.
      let keep = data.keep.at(str(b.group), default: ())
      { [#metadata((group: b.group, differs: differs)) <kw-table>]; table(columns: columns, inset: 2pt,
        ..rows.enumerate().map(((i, r)) => r.map(c => if keep.contains(i) { table.cell(breakable: false, cell(i, c)) } else { cell(i, c) })).flatten()) }
    }))
  }
}
