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
    text(size: b.size * 1pt, table(columns: (auto,) * b.rows.at(0).len(), inset: 2pt,
      ..b.rows.enumerate().map(((i, r)) => r.map(c => cell(i, c))).flatten()))
  }
}
