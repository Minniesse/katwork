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
      // The widest word a column cannot break. Where a Thai word breaks is Typst's to find, and
      // its pieces cannot be measured, but their number can: the word laid out in no width at
      // all has a line for each. A word of many pieces counts as one syllable, as its pieces are
      // short; one of two (a run of marks breaks once, `ก่ก่ก่…`) or none counts as itself, for a
      // piece may be most of it. Typst shares the page between `auto` columns and does not keep
      // a word its width, so a column with such a word is given it: the word never runs into
      // an empty cell beside it. Where the table is then too wide it runs off the page, and the
      // render is made again for this table, in which only a word that cannot break at all
      // counts as itself.
      let thai(w) = w.clusters().any(k => k >= "\u{0e00}" and k <= "\u{0e7f}")
      let syllable = measure("\u{0e01}\u{0e35}\u{0e49}").width
      let line = measure(par("\u{0e01}")).height
      let step = measure(width: 0pt, par("\u{0e01} \u{0e01}")).height - line
      let again = data.fixed.contains(b.block)
      let few(w) = thai(w) and measure(width: 0pt, par(w)).height - line < (if again { 0.5 } else { 1.5 }) * step
      let words(c) = plain(c).replace("\u{200b}", " ").split(" ")
      let word(c) = words(c).map(w => if thai(w) and not few(w) { syllable } else { measure(w).width })
      let hard(c) = words(c).map(w => if few(w) { measure(w).width } else { 0pt })
      let hardest = range(n).map(j => calc.max(0pt, ..b.rows.map(r => calc.max(0pt, ..hard(r.at(j))))))
      let widest = range(n).map(j => calc.max(0pt, ..b.rows.map(r => calc.max(0pt, ..word(r.at(j))))))
      // Whole tokens only where every column still keeps its widest word, else the pieces.
      let roomy = range(n).map(j => calc.max(whole.at(j), widest.at(j)) + 4pt).sum() <= size.width
      let roomy = roomy and not data.fixed.contains(b.block)
      let given = range(n).map(j => if roomy { calc.max(whole.at(j), widest.at(j)) } else { calc.max(fixed.at(j), hardest.at(j)) })
      let columns = range(n).map(j => if fits or (fixed.at(j) == 0pt and hardest.at(j) == 0pt) { auto } else { given.at(j) + 4pt })
      // The marker tells the renderer which table the text after it belongs to.
      { [#metadata((block: b.block)) <kw-table>]; table(columns: columns, inset: 2pt,
        ..b.rows.enumerate().map(((i, r)) => r.map(c => cell(i, c))).flatten()) }
    }))
  }
}
