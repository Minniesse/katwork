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
      // The columns the old sequence draws this table with.
      let main_columns = if fresh {
        range(n).map(j => {
          let w = calc.max(0pt, ..b.figures_new.map(r => figure_width(r.at(j))))
          if w == 0pt { auto } else { w + 4pt }
        })
      } else { columns }
      // A date range with a Thai month name (`rows_tied`) is drawn whole on its line, with each of
      // its dates as a column's width, also where the table has room: its old figures leave the
      // letters of the month out, so the old widths cross. `tied` is that draw's columns, or
      // `none` where the table is drawn as before: on the first draw of the table (not a retry),
      // when it does not fit on a line, and when the columns fit the page. A column with a date is
      // as wide as its widest date or word (a Thai word counts as itself here, not as one syllable;
      // the header is measured bold, as it is drawn; a footnote mark is added), and the other
      // columns are `auto`, each at least as wide as its widest word. A table that does not fit
      // would run past the margin. A retry draws the old rows and widths (the marker below says so,
      // unless this is also the fresh draw), and a report whose draw with such a table was refused
      // is drawn again from the start without them (`data.untie`), so they only add successes.
      let tied = if data.untie or need != none or data.fixed.contains(b.group) or fits or b.rows_tied == none { none } else {
        let bold(i, x) = if b.head and i == 0 { strong(x) } else { x }
        let whole_word = range(n).map(j => calc.max(0pt, ..b.rows.enumerate().map(((i, r)) =>
          calc.max(0pt, ..words(r.at(j)).map(w => measure(bold(i, w)).width)))))
        let date_width(i, c) = {
          let w = 0pt
          for (pieces, cited) in c { for piece in pieces { w = calc.max(w, measure(bold(i, piece)).width + mark(cited)) } }
          w
        }
        let dates = range(n).map(j => calc.max(0pt, ..b.figures_tied.enumerate().map(((i, r)) => date_width(i, r.at(j)))))
        // The footnote mark of a cited word is in the cell too.
        let cited = range(n).map(j => if b.rows.any(r => r.at(j).any(x => type(x) != str and x.claim.cite.len() > 0)) { mark(true) } else { 0pt })
        let widths = range(n).map(j => calc.max(dates.at(j), whole_word.at(j)) + cited.at(j) + 4pt)
        // The old sequence draws a column as wide as its length, or as an `auto` column shrunk to
        // what the lengths leave. A column drawn narrower than that draws more lines than before,
        // so no column is given less (a column with dates is at least as wide as its dates).
        let before_rest = size.width - main_columns.filter(c => c != auto).sum(default: 0pt)
        let before_natural = range(n).filter(j => main_columns.at(j) == auto).map(j => natural.at(j) + 4pt).sum(default: 0pt)
        let before(j) = if main_columns.at(j) != auto { main_columns.at(j) }
          else if before_natural <= before_rest { natural.at(j) + 4pt }
          else { before_rest * ((natural.at(j) + 4pt) / before_natural) }
        let dated = range(n).map(j => if dates.at(j) > 0pt { calc.max(widths.at(j), before(j)) } else { 0pt })
        // The other columns are `auto` while they fit beside the dates; else each is given its share of
        // what the dates leave (the ratio first: Typst does not multiply two lengths), never less
        // than its widest word, so that a Thai word is not cut in two where the old widths kept it
        // whole, nor than the old sequence gave it.
        let rest = size.width - dated.sum()
        let others = range(n).filter(j => dates.at(j) == 0pt)
        let others_natural = others.map(j => natural.at(j) + 4pt).sum(default: 0pt)
        let roomy = others_natural <= rest
        let given = range(n).map(j => if dates.at(j) > 0pt { dated.at(j) }
          else if roomy { auto }
          else { calc.max(widths.at(j), before(j), rest * ((natural.at(j) + 4pt) / others_natural)) })
        if given.map(w => if w == auto { 0pt } else { w }).sum() <= size.width and dated.sum() + others.map(j => widths.at(j)).sum(default: 0pt) <= size.width { given } else { none }
      }
      let rows = if tied != none { b.rows_tied } else if fresh { b.rows_new } else { b.rows }
      let columns = if tied != none { tied } else { main_columns }
      // The marker tells the renderer which table the text after it belongs to, and whether the
      // old widths would lay it out differently: not the fresh draw, whose retry is the old one.
      { [#metadata((group: b.group, differs: not fresh and columns != pick(false), tied: tied != none)) <kw-table>]; table(columns: columns, inset: 2pt,
        ..rows.enumerate().map(((i, r)) => r.map(c => cell(i, c))).flatten()) }
    }))
  }
}
