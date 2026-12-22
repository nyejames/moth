// Moth Markdown presentation, not a renderer. The projection encodes an expression as
// `[]` and an opaque child as `[`. Their tokens and all enclosing nodes are uncaptured.
function emphasis($, open, close, delimiter) {
  return choice(
    // A zero-width section ID does not give its surrounding stars styled content.
    prec.dynamic(2, seq(
      alias(open, $.text), $._valid_section, repeat(alias($._section_padding, $.text)), alias(close, $.text),
    )),
    prec.dynamic(1, seq(alias(open, delimiter), repeat1($._emphasis), alias(close, delimiter))),
  );
}

// Tree-sitter's regex tables predate the compiler's Unicode 17 identifier rules.
// Generate explicit ranges from pinned Node, not the CLI's Unicode properties.
if (process.versions.unicode !== "17.0") {
  throw new Error("Moth Markdown generation requires Unicode 17.0; use pinned Node 24.21.0.");
}
function ranges(property) {
  const result = [];
  for (let start = 0; start <= 0x10ffff; ++start) {
    if (!property.test(String.fromCodePoint(start))) continue;
    let end = start;
    while (end < 0x10ffff && property.test(String.fromCodePoint(end + 1))) ++end;
    const first = String.fromCodePoint(start);
    result.push(start === end ? first : `${first}-${String.fromCodePoint(end)}`);
    start = end;
  }
  return result.join("");
}
const alphabetic = ranges(/\p{Alphabetic}/u);
const alphanumeric = ranges(/[\p{Alphabetic}\p{Number}]/u);
const sectionId = new RegExp(`@#[${alphabetic}][${alphanumeric}_-]*`, "u");

module.exports = grammar({
  name: "moth_markdown",
  extras: $ => [],
  externals: $ => [
    $._block_break, $._soft_break, $._indent, $.heading_marker, $.list_marker,
    $.text, $.expression_anchor, $.opaque_child,
    $._code_open, $._code_text, $._code_close,
    $._italic_open, $._strong_open, $._strong_italic_open,
    $._italic_close, $._strong_close, $._strong_italic_close,
    $._link_candidate, $.link_target, $._label_open, $.link_label, $._label_close,
    $._section_candidate, $._literal_at, $._section_padding,
  ],
  conflicts: $ => [$.italic, $.strong, $.strong_italic].flatMap(rule => [
    [$._literal_star, rule], [$._section, rule],
  ]),
  rules: {
    document: $ => seq(repeat(seq(optional($._block), $._block_break)), optional($._block)),
    _block: $ => seq(optional($._indent), choice($.heading, $.list_item, $.paragraph)),
    heading: $ => seq($.heading_marker, repeat(choice(alias($.text, $.heading_text), $._heading_inline))),
    list_item: $ => seq($.list_marker, repeat($._inline)),
    paragraph: $ => repeat1($._inline),
    _inline: $ => choice($.text, $._soft_break, $._heading_inline),
    _heading_inline: $ => choice(
      $.code_span, $.italic, $.strong, $.strong_italic, $.link, $._section,
      $.expression_anchor, $.opaque_child, alias($._literal_star, $.text),
      alias($._section_padding, $.text),
      seq($._literal_at, alias("@", $.text)),
    ),
    _literal_star: $ => choice($._italic_open, $._strong_open, $._strong_italic_open),
    italic: $ => emphasis($, $._italic_open, $._italic_close, $.italic_delimiter),
    strong: $ => emphasis($, $._strong_open, $._strong_close, $.strong_delimiter),
    strong_italic: $ => emphasis($, $._strong_italic_open, $._strong_italic_close, $.strong_italic_delimiter),
    _emphasis: $ => choice(
      alias($.text, $.emphasis_text), alias($._soft_break, $.emphasis_text),
      alias($._section_padding, $.emphasis_text),
      $.code_span, $.link, $._section, $.expression_anchor, seq($._literal_at, alias("@", $.emphasis_text)),
    ),
    code_span: $ => seq(alias($._code_open, $.code_delimiter), repeat1(choice(alias($._code_text, $.code_text), $.expression_anchor)), alias($._code_close, $.code_delimiter)),
    link: $ => seq($._link_candidate, "@", $.link_target, $._label_open, $.link_label, $._label_close),
    _section: $ => choice($._valid_section, seq($._section_candidate, alias($._invalid_id, $.text))),
    _valid_section: $ => seq($._section_candidate, $.section_id),
    section_id: _ => sectionId,
    _invalid_id: $ => /@#[^\p{White_Space}*\[]*/u,
  },
});
