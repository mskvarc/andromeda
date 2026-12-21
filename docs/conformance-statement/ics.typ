#let pf = toml("pro-forma.toml")
#let st = toml("statement.toml")
#let id = st.identification
#let version = sys.inputs.at("version", default: "")
#assert(
  version.match(regex("^(v\d+\.\d+\.\d+(-(alpha|beta|rc)\.\d+)?|[0-9a-f]{7,40})$")) != none,
  message: "version is a release tag such as v1.2.0 or a short commit hash such as 67ea1eb, given as --input version=...",
)
#let doc-id = "andromeda-ics-" + version
// In UTC, so a rebuild in any time zone gives the same file.
#let statement-date = datetime.today(offset: 0).display("[day padding:none] [month repr:long] [year]")

#let brand-deep = rgb("#002452")
#let brand-bright = rgb("#004EAD")
#let glow = rgb(94, 170, 255)
#let ink = rgb("#18222D")
#let sky = rgb("#A8CCFF")
#let muted = rgb("#5A6776")
#let hairline = rgb("#D6DCE4")
#let head-fill = rgb("#F1F4F8")
#let yes-fill = rgb("#DCF2E3")
#let yes-ink = rgb("#155A31")
#let no-fill = rgb("#FAE3E1")
#let no-ink = rgb("#8A1C1C")
#let corr-fill = rgb("#FFF5E3")
#let corr-bar = rgb("#B86E00")
#let corr-ink = rgb("#7A4600")
#let remark-fill = rgb("#EDF2F9")
#let del-ink = rgb("#A4161A")
#let del-fill = rgb("#FCECEA")
#let ins-ink = rgb("#13653A")
#let ins-fill = rgb("#E4F4E9")
#let param-ink = rgb("#5E6F86")
#let zero-ink = rgb("#A9B3BF")
// The hues stay clear of the green and red of the support badges and the amber of corrections,
// except DELETE, which keeps its usual red.
#let methods = (
  GET: (rgb("#E1ECFB"), rgb("#0A4A9C")),
  POST: (rgb("#DDF1F3"), rgb("#0B5E68")),
  PUT: (rgb("#ECE7F8"), rgb("#4A2C85")),
  PATCH: (rgb("#F6E5F0"), rgb("#7D1F57")),
  DELETE: (rgb("#FBE4E2"), rgb("#8E1D1D")),
)

#let body-font = "Inter"
#let display-font = "Sora"
#let mono-font = "Iosevka"
// Iosevka sets smaller than Inter at the same size.
#let mono-scale = 1.12
#let (h1-size, h2-size, h3-size) = (16pt, 12.5pt, 10.5pt)
#let heading-tracking = -0.01em
#let table-text = 8.6pt

#let all-items = pf.table.map(t => t.items.map(i => (ref: t.id + "/" + str(i.n), table: t, item: i))).flatten()
#let entries-of(t) = all-items.filter(e => e.table.id == t.id)
#let answer(ref) = st.answers.at(ref)
#let evidence-of(a) = a.at("evidence", default: ())
#let note-of(a) = a.at("notes", default: "")
#let detail-label(ref) = label("detail:" + ref)
#let tally(entries, v) = entries.filter(e => answer(e.ref).support == v).len()
#let finding(id) = pf.correction.find(c => c.id == id)
#let marks-of(item, kind) = item.at("marks", default: ()).filter(m => finding(m).kind == kind)
#let marked-by(id) = all-items.filter(e => id in e.item.at("marks", default: ()))

// TS 104 187 clause 4 keeps the published numbering and order of the items.
#let item-refs = all-items.map(e => e.ref)
#let finding-ids = pf.correction.map(c => c.id)
#for t in pf.table {
  for (i, item) in t.items.enumerate() {
    let ref = t.id + "/" + str(item.n)
    assert(item.n == i + 1, message: ref + ": items are numbered 1, 2, 3 in published order")
    for m in item.at("marks", default: ()) {
      assert(m in finding-ids, message: ref + ": unknown correction or remark " + m)
    }
    let corrected = marks-of(item, "correction").len() > 0
    assert(corrected == ("published_clauses" in item), message: ref + ": an item marked with a correction, and only such an item, keeps its published Clauses value in published_clauses")
    if corrected { assert(item.published_clauses != item.clauses, message: ref + ": published_clauses repeats clauses") }
    if "subfeature" in item { assert(item.subfeature in methods, message: ref + ": subfeature is an HTTP method") }
  }
}
#for c in pf.correction {
  let has(key) = key in c
  if c.kind == "remark" {
    assert(has("observation") and has("handling") and not has("published"), message: c.id + ": a remark has an observation and a handling")
  } else {
    assert(c.kind == "correction", message: c.id + ": kind is correction or remark")
    let shapes = (
      (has("published") or has("observation")) and has("handling"),
      marked-by(c.id).len() > 0,
    )
    assert(shapes.filter(s => s).len() == 1, message: c.id + ": a correction records a handling, or corrects the Clauses of the items that mark it")
    assert(has("reason"), message: c.id + ": a correction gives its reason")
  }
}
#assert(st.global.all_mandatory_implemented in ("Yes", "No"), message: "A.4: all_mandatory_implemented is Yes or No")
#let test-id-shape = regex("^([noap]_[a-z0-9]{3}_[a-z0-9]{3}_\d{4}|c(_\d+)+|[de]\d{3}(_\d{2})*(_(inc|exc|aux|red))?|iop_\d{3}(_\d{2})*)$")
// TS 104 187 clause A.1.3 asks for an explicit answer to every item.
#for ref in item-refs {
  assert(ref in st.answers, message: ref + ": every item is answered")
}
#for (ref, a) in st.answers {
  assert(ref in item-refs, message: ref + ": answer for an item the pro forma does not have")
  assert(a.support in ("Y", "N"), message: ref + ": support is Y or N")
  let ev = evidence-of(a)
  assert(ev.len() >= 1 and ev.len() <= 3, message: ref + ": evidence names one to three tests")
  for x in ev {
    assert(type(x) == str and x.match(test-id-shape) != none, message: ref + ": evidence is a test id such as n_ent_cre_0001, not a test name")
  }
  assert(ev.dedup().len() == ev.len(), message: ref + ": evidence names a test twice")
  if a.support == "N" { assert(note-of(a) != "", message: ref + ": an item answered N says why in a note") }
}
#let fields(path, d) = d.pairs().map(((k, v)) => if type(v) == dictionary { fields(path + "." + k, v) } else { ((name: path + "." + k, value: v),) }).flatten()
#for f in fields("identification", st.identification) {
  assert(f.value != "", message: f.name + ": every identification field is filled in")
}

#let disp(body, ..style) = text(..((font: display-font, weight: "semibold", tracking: 0pt, number-width: "tabular") + style.named()), body)
#let eyebrow(body, fill: muted) = disp(upper(body), size: 7.4pt, fill: fill, tracking: 0.07em)
#let mono(body, ..style) = text(..((font: mono-font, size: 0.88em * mono-scale, ligatures: false, features: (calt: 0)) + style.named()), body)
#let logo(variant, height) = image("../assets/andromeda-logo-horizontal-" + variant + ".svg", height: height, alt: "Andromeda")

// A label smaller than its line looks sunk when it sits on the baseline. An inline box keeps
// its text on the line's baseline whatever its inset, so lifting it by half the difference of
// the two cap heights centres it on the cap height of the text around it.
#let centred-box(body, ..style) = context {
  let outer = measure([H]).height
  let inner = measure(body).height
  box(..style, baseline: (inner - outer) / 2, body)
}

#let chip(body, fill: white, stroke: none, color: ink) = centred-box(
  disp(body, size: 7.8pt, weight: "bold", fill: color),
  fill: fill,
  stroke: stroke,
  radius: 2.5pt,
  inset: (x: 5pt, y: 2.2pt),
)
#let badge(value) = if value in ("Y", "Yes") {
  chip(value, fill: yes-fill, color: yes-ink)
} else {
  chip(value, fill: no-fill, color: no-ink)
}

#let finding-tag(id, size: 6.8pt) = {
  let c = finding(id)
  let (fill, edge, color) = if c.kind == "correction" { (corr-fill, corr-bar, corr-ink) } else { (remark-fill, brand-bright, brand-deep) }
  centred-box(
    disp(id, size: size, weight: "bold", fill: color),
    fill: fill,
    stroke: 0.6pt + edge,
    radius: 2pt,
    inset: (x: size * 0.38, y: size * 0.21),
  )
}
#let marker(id) = link(label(id), finding-tag(id))

#let method(m) = {
  let (fill, color) = methods.at(m)
  centred-box(
    box(width: 32pt, [#h(1fr)#disp(m, size: 6.6pt, weight: "bold", fill: color, tracking: 0.04em)#h(1fr)]),
    fill: fill,
    radius: 2pt,
    inset: (y: 1.9pt),
  )
}

#let path-text(p) = {
  let (parts, last) = ((), 0)
  for m in p.matches(regex("\{[^}]*\}")) {
    parts += (mono(p.slice(last, m.start)), mono(m.text, fill: param-ink))
    last = m.end
  }
  (..parts, mono(p.slice(last))).join()
}
#let feature-text(item) = if item.feature.starts-with("/") { path-text(item.feature) } else { item.feature }

#let note-block(body) = block(inset: (left: 12pt, y: 3pt), stroke: (left: 2pt + sky), [#eyebrow[Note]#h(6pt)#body])

// A clause heading carries its published number as numbering, so the outline can set the number
// apart.
#let clause(level, number, title, tag: none) = {
  let hd = heading(level: level, numbering: (..counts) => number, title)
  if tag == none { hd } else [#hd#label(tag)]
}
#let numbered(hd, gap) = if hd.numbering == none { hd.body } else [#text(fill: brand-bright)[#(hd.numbering)()]#h(gap)#hd.body]

#let form-grid(columns: (44mm, 1fr), inset: 6.5pt, ..cells) = block(breakable: false, grid(
  columns: columns,
  column-gutter: 6mm,
  inset: (y: inset),
  stroke: (bottom: 0.5pt + hairline),
  align: horizon,
  ..cells,
))
#let form(..rows) = form-grid(..rows.pos().map(((k, v)) => (eyebrow(k), v)).flatten())

#let tile(number, caption, color: brand-deep) = {
  let color = if number == 0 { zero-ink } else { color }
  block(
    width: 100%,
    stroke: (top: 2pt + color),
    inset: (top: 9pt),
    [#disp(str(number), size: 28pt, fill: color) \ #eyebrow(caption)],
  )
}

#let th(body, al: left) = table.cell(
  fill: head-fill,
  align: al + horizon,
  inset: (x: 5pt, y: 6.5pt),
  disp(upper(body), size: 7pt, fill: muted, tracking: 0.07em),
)

#let page-ref-text(n) = disp([p.#h(1.5pt)#n], size: 8.2pt, weight: "medium", fill: brand-bright)
#let page-ref(target) = context {
  let loc = locate(target)
  link(loc, page-ref-text(counter(page).at(loc).first()))
}

#let item-columns = (
  (key: "item", label: [Item], align: left, cell: (e, a) => disp(str(e.item.n), size: 8.5pt, weight: "medium", fill: muted)),
  (key: "feature", label: [Feature], align: left, cell: (e, a) => [#feature-text(e.item)#for m in marks-of(e.item, "remark") [#h(4pt)#marker(m)]]),
  (key: "subfeature", label: [Subfeature], align: left, cell: (e, a) => if "subfeature" in e.item { method(e.item.subfeature) } else []),
  (key: "clauses", label: [Clauses], align: left, cell: (e, a) => [#mono(e.item.clauses)#for m in marks-of(e.item, "correction") [#h(4pt)#marker(m)]]),
  (key: "mnemonic", label: [Mnemonic], align: left, cell: (e, a) => mono(e.item.mnemonic)),
  (key: "support", label: [Support], align: center, cell: (e, a) => badge(a.support)),
  (key: "details", label: [Details], align: right, cell: (e, a) => page-ref(detail-label(e.ref))),
)
// Every row of an item table carries the id of its A.5 table, so the running header can name the
// tables a page shows.
#let row-mark(t) = [#metadata(t.id)<table-row>]

// A subheader does not repeat, since a repeated heading would repeat its label.
#let title-row(t, span, first: false, tag: none) = table.header(
  level: 2,
  repeat: false,
  table.cell(colspan: span, inset: (x: 0pt, top: if first { 9pt } else { 16pt }, bottom: 7pt), clause(3, t.id, t.title, tag: tag)),
)
#let group-table(tables) = {
  let with-methods = tables.any(t => t.items.any(i => "subfeature" in i))
  let columns = item-columns.filter(c => c.key != "subfeature" or with-methods)
  let rows = ()
  for (k, t) in tables.enumerate() {
    rows.push(title-row(t, columns.len(), first: k == 0, tag: t.id))
    for e in entries-of(t) {
      let a = answer(e.ref)
      for (i, c) in columns.enumerate() {
        let body = (c.cell)(e, a)
        rows.push(table.cell(align: c.align + horizon, if i == 0 [#row-mark(t)#body] else { body }))
      }
    }
  }
  table(
    columns: columns.map(c => if c.key == "feature" { 1fr } else { auto }),
    inset: (x: 5pt, y: 5pt),
    table.header(..columns.map(c => th(c.label, al: c.align))),
    ..rows,
  )
}

#let test-ids(ids) = ids.map(i => box(mono(i))).join[, ]

#let evidence-table(tables) = context {
  let evidence-width = measure(text(size: table-text, test-ids(("n_ent_cre_0000",) * 3))).width + 10pt
  let rows = ()
  for (k, t) in tables.enumerate() {
    rows.push(title-row(t, 4, first: k == 0))
    for e in entries-of(t) {
      let a = answer(e.ref)
      let note = note-of(a)
      let span = if note == "" { 1 } else { 2 }
      let above-note = if note == "" { (:) } else { (stroke: none) }
      rows += (
        table.cell(rowspan: span, breakable: false)[#row-mark(t)#link(label(t.id), mono(e.ref, fill: brand-bright))#detail-label(e.ref)],
        table.cell(..above-note)[#feature-text(e.item)#if "subfeature" in e.item [#h(4pt)#method(e.item.subfeature)]],
        table.cell(..above-note, test-ids(evidence-of(a))),
        table.cell(rowspan: span, badge(a.support)),
      )
      if note != "" { rows.push(table.cell(colspan: 2, inset: (x: 5pt, top: 0pt, bottom: 8pt), note-block(note))) }
    }
  }
  table(
    columns: (auto, 1fr, evidence-width, auto),
    inset: (x: 5pt, y: 6pt),
    align: (left + top, left + top, left + top, center + top),
    table.header(th[Item], th[Feature], th[Evidence], th(al: center)[Support]),
    ..rows,
  )
}

// Longest common subsequence of two token lists as (op, token) pairs: "=" in both, "-" only in
// a, "+" only in b. At one place, removed tokens come before inserted ones.
#let diff(a, b) = {
  let (n, m) = (a.len(), b.len())
  let lcs = range(n + 1).map(_ => range(m + 1).map(_ => 0))
  for i in range(n - 1, -1, step: -1) {
    for j in range(m - 1, -1, step: -1) {
      lcs.at(i).at(j) = if a.at(i) == b.at(j) { lcs.at(i + 1).at(j + 1) + 1 } else { calc.max(lcs.at(i + 1).at(j), lcs.at(i).at(j + 1)) }
    }
  }
  let (i, j, ops) = (0, 0, ())
  while i < n or j < m {
    if i < n and j < m and a.at(i) == b.at(j) {
      ops.push(("=", a.at(i)))
      i += 1
      j += 1
    } else if i < n and (j == m or lcs.at(i + 1).at(j) >= lcs.at(i).at(j + 1)) {
      ops.push(("-", a.at(i)))
      i += 1
    } else {
      ops.push(("+", b.at(j)))
      j += 1
    }
  }
  ops
}

// Struck or underlined as well as tinted, so a change does not rely on colour alone. A space gets
// the tint but no line, since an underlined space reads as an underscore.
#let changed(op, s, style) = if op == "=" { style(s) } else {
  let (fill, ink, mark) = if op == "-" {
    (del-fill, del-ink, w => strike(stroke: 0.7pt + del-ink, w))
  } else {
    (ins-fill, ins-ink, w => underline(stroke: 0.7pt + ins-ink, offset: 1.8pt, w))
  }
  let words = s.split(" ").map(w => if w == "" { [] } else { mark(style(w)) })
  highlight(fill: fill, radius: 1.5pt, extent: 0.6pt, text(fill: ink, words.join(style(" "))))
}

// A separator belongs to the token it precedes. Where both texts have it before a substitution, it
// is shown once and unmarked.
#let tracked(published, corrected, sep, style: body => body) = {
  let runs = ()
  for (op, token) in diff(published.split(sep), corrected.split(sep)) {
    if runs.len() > 0 and runs.at(-1).op == op { runs.at(-1).tokens.push(token) } else { runs.push((op: op, tokens: (token,))) }
  }
  let (in-published, in-corrected, shared, out) = (false, false, false, ())
  for (k, run) in runs.enumerate() {
    let next = runs.at(k + 1, default: none)
    let sep-op = if run.op == "=" {
      if in-published and in-corrected { "=" } else if in-published { "-" } else if in-corrected { "+" } else { none }
    } else if run.op == "-" {
      if in-published and in-corrected and next != none and next.op == "+" { "=" } else if in-published { "-" } else { none }
    } else {
      if not shared and in-corrected { "+" } else { none }
    }
    if sep-op != none { out.push(changed(sep-op, sep, style)) }
    if run.op == "+" and k > 0 and runs.at(k - 1).op == "-" and sep-op == none { out.push(h(0.3em)) }
    out.push(changed(run.op, run.tokens.join(sep), style))
    shared = run.op == "-" and sep-op == "="
    in-published = in-published or run.op != "+"
    in-corrected = in-corrected or run.op != "-"
  }
  out.join()
}

#let change-list(entries) = grid(
  columns: (auto, auto, 1fr),
  column-gutter: 10pt,
  row-gutter: 7pt,
  align: horizon,
  ..entries.map(e => (
    link(label(e.table.id), mono(e.ref, fill: brand-bright)),
    if "subfeature" in e.item { method(e.item.subfeature) } else [],
    tracked(e.item.published_clauses, e.item.clauses, "; ", style: mono),
  )).flatten(),
)

#let callout(c) = {
  let edge = if c.kind == "correction" { corr-bar } else { brand-bright }
  let rows = ([Applies to], c.applies_to)
  if "published" in c { rows += ([Published], c.published) }
  if "observation" in c { rows += ([Observation], c.observation) }
  if c.kind == "correction" and "handling" not in c {
    rows += ([Change], change-list(marked-by(c.id)))
  }
  if "handling" in c { rows += ([Handling], c.handling) }
  if "reason" in c { rows += ([Reason], c.reason) }
  block(width: 100%, stroke: (left: 2.5pt + edge), inset: (left: 14pt, y: 3pt), breakable: false, above: 22pt)[
    #show heading: set text(size: 11.5pt)
    #show heading: set block(above: 0pt, below: 11pt)
    #[#heading(level: 2, outlined: false)[#finding-tag(c.id, size: 9pt)#h(0.6em)#c.title]#label(c.id)]
    #grid(
      columns: (22mm, 1fr),
      column-gutter: 10pt,
      row-gutter: 9pt,
      ..rows.enumerate().map(((i, v)) => if calc.even(i) { eyebrow(v) } else { v }),
    )
  ]
}

// Dots fainter than 24% white do not show on paper.
#let dot-field(width, height, pitch: 16.5pt, radius: 1pt, peak: 24%, reach: 85%) = {
  let rows = int(calc.ceil(height / pitch))
  for r in range(rows) {
    let fade = 1 - (r * pitch + pitch / 2) / (height * reach)
    if fade > 0 {
      place(top + left, dy: r * pitch, box(width: width, height: pitch, fill: tiling(
        size: (pitch, pitch),
        place(center + horizon, circle(radius: radius, fill: white.transparentize(100% - peak * fade))),
      )))
    }
  }
}
#let band-height = 118mm
#let cover-band = pdf.artifact(box(
  width: 210mm,
  height: band-height,
  fill: gradient.linear(brand-deep, brand-bright, angle: 45deg),
  {
    place(top + left, box(width: 100%, height: 100%, fill: gradient.radial(
      glow.transparentize(60%),
      glow.transparentize(100%),
      center: (50%, 0%),
      radius: 62%,
    )))
    place(top + left, dot-field(210mm, band-height))
  },
))

#let running-header = context {
  let pg = here().page()
  let on-page = query(heading.where(level: 1)).filter(h => h.location().page() == pg)
  let before = query(heading.where(level: 1).before(here()))
  let current = if on-page.len() > 0 { on-page.first() } else if before.len() > 0 { before.last() } else { none }
  let rows = query(<table-row>).filter(m => m.location().page() == pg)
  let tables = if rows.len() == 0 { () } else { (rows.first().value, rows.last().value).dedup() }
  set text(font: display-font, size: 8pt, fill: muted, weight: "medium")
  block(width: 100%, stroke: (bottom: 0.5pt + hairline), inset: (bottom: 6pt), grid(
    columns: (auto, 1fr, auto),
    column-gutter: 8pt,
    align: (left + horizon, left + horizon, right + horizon),
    logo("mono", 3.8mm),
    [#text(fill: hairline)[|]#h(8pt)Conformance statement #version],
    if current != none {
      let span = if tables.len() > 0 [#h(0.5em)#text(fill: hairline)[|]#h(0.5em)#tables.map(t => mono(t, fill: brand-bright)).join[#h(0.25em)–#h(0.25em)]]
      [#numbered(current, 0.4em)#span]
    },
  ))
}

#let running-footer = context {
  set text(font: display-font, size: 8pt, fill: muted, weight: "medium", number-width: "tabular")
  grid(
    columns: (1fr, auto),
    statement-date,
    [Page #counter(page).display() of #counter(page).final().first()],
  )
}

#set document(
  title: "NGSI-LD Implementation Conformance Statement for Andromeda " + version,
  author: id.supplier.name,
)
#set text(font: body-font, size: 9.5pt, fill: ink, lang: "en", region: "gb")
#set par(leading: 0.72em, spacing: 1.25em)
#show regex("\b(NGSI|JSON)-LD\b"): box
#set table(stroke: (bottom: 0.5pt + hairline, rest: none))
#show table: set text(size: table-text)

#set heading(numbering: none)
#show heading: set text(font: display-font, weight: "semibold", fill: brand-deep, tracking: heading-tracking)
#show heading.where(level: 1): set text(size: h1-size)
#show heading.where(level: 1): set block(above: 30pt, below: 16pt)
#show heading.where(level: 2): set text(size: h2-size)
#show heading.where(level: 2): set block(above: 22pt, below: 10pt)
#show heading.where(level: 3): set text(size: h3-size)
#show heading.where(level: 3): set block(above: 18pt, below: 9pt)
#show heading: it => if it.level == 1 {
  block(sticky: true, width: 100%, stack(numbered(it, 0.5em), 10pt, line(length: 100%, stroke: 0.8pt + brand-deep)))
} else if it.numbering == none { it } else {
  block(sticky: true, numbered(it, 0.5em))
}
#show outline.entry: it => link(
  it.element.location(),
  it.indented(if it.prefix() != none { mono(it.prefix(), fill: brand-bright) }, it.inner(), gap: 0.7em),
)
#show outline.entry.where(level: 1): set block(above: 1.1em)
#show outline.entry.where(level: 1): set text(font: display-font, weight: "semibold", size: 10.5pt, fill: brand-deep)

#set page(
  paper: "a4",
  margin: (x: 20mm, top: 26mm, bottom: 22mm),
  header: running-header,
  footer: running-footer,
)

#page(margin: 0pt, header: none, footer: none, background: place(top + left, cover-band))[
  #block(width: 100%, height: band-height, inset: (x: 20mm, top: 18mm, bottom: 18mm))[
    #grid(
      columns: (auto, 1fr),
      align: (left + horizon, right + horizon),
      logo("mono-dark", 7.5mm),
      eyebrow(fill: sky)[#pf.pro_forma.document#h(0.6em)·#h(0.6em)Annex A#h(0.6em)·#h(0.6em)Completed pro forma],
    )
    #v(1fr)
    #show title: set text(font: display-font, size: 36pt, weight: "semibold", fill: white)
    #show title: set par(leading: 0.32em)
    #title[NGSI-LD Implementation \ Conformance Statement]
    #v(7mm)
    #disp(size: 20pt, weight: "medium", fill: sky)[Andromeda #version]
  ]
  #block(inset: (x: 20mm, top: 15mm))[
    #form-grid(
      inset: 7.5pt,
      eyebrow[Implementation], id.iut.name,
      eyebrow[Version], mono(version),
      eyebrow[Date of statement], statement-date,
      eyebrow[Document], mono(doc-id),
      eyebrow[Pro forma], [#pf.pro_forma.document #pf.pro_forma.version, Annex A],
      eyebrow[Answered against], [#st.statement.answered_against#h(5pt)#marker("C1")],
      eyebrow[Supplier], id.supplier.name,
    )
    #v(13mm)
    #grid(
      columns: (1fr, 1fr, 1fr),
      column-gutter: 8mm,
      tile(all-items.len(), [Items]),
      tile(tally(all-items, "Y"), [Supported], color: yes-ink),
      tile(tally(all-items, "N"), [Not supported], color: no-ink),
    )
  ]
  #place(bottom + left, dx: 20mm, dy: -18mm, block(width: 170mm)[
    #set text(size: 7.6pt, fill: muted)
    #set par(leading: 0.62em)
    The ICS pro forma is reproduced from #pf.pro_forma.document #pf.pro_forma.version, Annex A, as its clause A.0 permits. © ETSI 2026.
  ])
]

// The Support summary lists and links every A.5 table, so the contents stop at clause level; the
// PDF bookmarks keep every heading.
#outline(title: [Contents], depth: 2)

#pagebreak(weak: true)
= Support summary

#{
  let count(n, weight: "medium", color: ink, target: none) = {
    let digits = disp(str(n), size: 8.8pt, weight: weight, fill: if n == 0 { zero-ink } else { color })
    if n == 0 or target == none { digits } else { link(target, digits) }
  }
  let first-no = all-items.find(e => answer(e.ref).support == "N")
  let rows = ()
  for g in pf.group {
    rows.push(table.cell(colspan: 5, inset: (x: 6pt, top: 8pt, bottom: 4pt), disp([#mono(g.id, fill: brand-bright)#h(0.6em)#g.title], size: 9.5pt, fill: brand-deep)))
    for t in pf.table.filter(t => t.group == g.id) {
      let entries = entries-of(t)
      rows += (
        link(label(t.id), mono(t.id, fill: brand-bright)),
        t.title,
        count(entries.len()),
        count(tally(entries, "Y")),
        count(tally(entries, "N"), color: no-ink, target: label(t.id)),
      )
    }
  }
  table(
    columns: (auto, 1fr, auto, auto, auto),
    inset: (x: 6pt, y: 3.3pt),
    align: (left, left, right, right, right).map(a => a + horizon),
    table.header(th[Table], th[Title], th(al: right)[Items], th(al: right)[Y], th(al: right)[N]),
    ..rows,
    table.hline(stroke: 0.8pt + muted),
    table.cell(colspan: 2, disp(upper[Total], size: 7.6pt, fill: brand-deep, tracking: 0.07em)),
    count(all-items.len(), weight: "bold"),
    count(tally(all-items, "Y"), weight: "bold"),
    count(tally(all-items, "N"), weight: "bold", color: no-ink, target: if first-no != none { label(first-no.table.id) }),
  )
}

#pagebreak(weak: true)
= About this statement

Item numbers, their order and mnemonics are those of #pf.pro_forma.document #pf.pro_forma.version, Annex A. A.0, A.1, A.2.1 and A.2.6 address the supplier and are left out, and so are the mnemonic tables of A.6 and A.7, since each table of A.5 gives the mnemonics of its items.

A tag such as #marker("C2") marks a correction to the published pro forma, and one such as #marker("R1") a remark on a gap that only ETSI can close. Each links to its entry under Corrections and remarks, which gives the published text.

#pagebreak(weak: true)
#clause(1, "A.2", "Identification of the implementation")

#clause(2, "A.2.2", "Date of the statement")
#form(([Date], statement-date))

#clause(2, "A.2.3", "Implementation Under Test (IUT) identification")
#form(([IUT name], id.iut.name), ([IUT version], mono(version)))

#clause(2, "A.2.4", "System Under Test (SUT) identification")
#form(([SUT name], id.sut.name), ([Hardware], id.sut.hardware), ([Operating system], id.sut.operating_system))

#clause(2, "A.2.5", "Product supplier")
#form(([Name], id.supplier.name), ([E-mail address], id.supplier.email))

#clause(2, "A.2.7", "ICS contact person")
#form(([Name], id.contact.name), ([E-mail address], id.contact.email))

#pagebreak(weak: true)
#clause(1, "A.3", "Identification of the reference specifications")

This ICS pro forma (and column "Clauses" of tables of clause A.5) applies to ETSI GS CIM 009 [1].

#block(inset: (left: 12pt), grid(
  columns: (10mm, 1fr),
  column-gutter: 8pt,
  mono[[1]], [ETSI GS CIM 009 (V1.6.1): "cross-cutting Context Information Management (CIM); NGSI-LD API".],
))

Answers in this statement are given against #st.statement.answered_against #marker("C1").

#clause(1, "A.4", "Global statement of conformance")

#block(width: 100%, stroke: 0.8pt + hairline, radius: 4pt, inset: (x: 16pt, y: 14pt), below: 16pt, grid(
  columns: (1fr, auto),
  column-gutter: 14pt,
  align: horizon,
  text(size: 11pt)[Are all mandatory capabilities implemented? (Yes/No)],
  badge(st.global.all_mandatory_implemented),
))

#pagebreak(weak: true)
#clause(1, "A.5", "Tables")

#for (i, g) in pf.group.enumerate() {
  if i > 0 { pagebreak(weak: true) }
  clause(2, g.id, g.title)
  group-table(pf.table.filter(t => t.group == g.id))
}

#pagebreak(weak: true)
= Evidence and notes

A test id is the leading part of a test's name and names one test of the Andromeda test suite: #mono[n_ent_cre_0001] is #mono[n_ent_cre_0001_a_minimal_entity_is_created_and_reads_back].

#for g in pf.group {
  clause(2, g.id, g.title)
  evidence-table(pf.table.filter(t => t.group == g.id))
}

#pagebreak(weak: true)
= Corrections and remarks

In a change, struck text is the published text and underlined text replaces it.

#for c in pf.correction { callout(c) }
