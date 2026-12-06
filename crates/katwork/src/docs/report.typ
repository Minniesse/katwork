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
    let figs(s) = {
      let runs = ()
      let run = ""
      for ch in s.clusters() + (" ",) {
        if "0123456789,.+%-".contains(ch) { run += ch } else {
          if run != "" and "0123456789".clusters().any(d => run.contains(d)) { runs.push(run) }
          run = ""
        }
      }
      runs
    }
    let plain(c) = c.map(x => if type(x) == str { x } else { x.claim.text }).join("")
    let figure_width(c) = {
      let w = 0pt
      for x in c {
        let t = if type(x) == str { x } else { x.claim.text }
        let mark = if type(x) != str and x.claim.cite.len() > 0 { measure(super[\[00\]]).width } else { 0pt }
        for f in figs(t) { w = calc.max(w, measure(f).width + mark) }
      }
      w
    }
    let n = b.rows.at(0).len()
    text(size: b.size * 1pt, layout(size => {
      let natural = range(n).map(j => calc.max(0pt, ..b.rows.map(r => measure(plain(r.at(j))).width)))
      let fixed = range(n).map(j => calc.max(0pt, ..b.rows.map(r => figure_width(r.at(j)))))
      let fits = natural.sum() + n * 4pt <= size.width
      let columns = range(n).map(j => if fits or fixed.at(j) == 0pt { auto } else { fixed.at(j) + 4pt })
      table(columns: columns, inset: 2pt,
        ..b.rows.enumerate().map(((i, r)) => r.map(c => cell(i, c))).flatten())
    }))
  }
}
