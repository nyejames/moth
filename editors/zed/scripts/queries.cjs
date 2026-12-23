const fs = require("node:fs/promises");
const path = require("node:path");
const { mapQueryCaptures } = require("../../tree-sitter-moth/scripts/build.cjs");

// Zed already falls back to the leading components of dotted capture names.
// Translate only portable roles whose leading component has a different meaning
// or no native counterpart. Leave @none and @spell intentionally unstyled.
const zedRoles = new Map(Object.entries({
    "character": "string",
    "comment.documentation": "comment.doc",
    "comment.todo": "comment.doc",
    "constant.enum": "variant",
    "conditional": "keyword",
    "delimiter": "punctuation.delimiter",
    "escape": "string.escape",
    "field": "property",
    "float": "number",
    "import": "keyword.import",
    "markup.heading": "title",
    "markup.italic": "emphasis",
    "markup.link.label": "link_text",
    "markup.link.url": "link_uri",
    "markup.list": "punctuation.list_marker",
    "markup.raw": "text.literal",
    "markup.strong": "emphasis.strong",
    "module": "namespace",
    "module.builtin": "namespace.builtin",
    "parameter": "variable.parameter",
    "storageclass": "keyword",
    "string.special.key": "property",
    "text.emphasis": "emphasis",
    "text.reference": "link_text",
    "text.strong": "emphasis.strong",
    "text.title": "title",
    "text.uri": "link_uri",
    "variable.builtin": "variable.special",
    "variable.member": "property",
}));

function projectHighlightRoles(source) {
    return mapQueryCaptures(source, role => zedRoles.get(role));
}

function guestName(id) {
    return JSON.stringify(`Moth Guest ${id}`);
}

function injection(pattern, guest, predicates = []) {
    return `(${pattern}\n  ${[...predicates, `(#set! injection.language ${guestName(guest)})`].join("\n  ")})`;
}

function alternatives(types, extra = []) {
    return `[${[...types.map(type => `(${type})`), ...extra].join(" ")}]`;
}

function grouped(value) {
    return `(grouped_expression "(" . (comment)* . value: ${value} . (comment)* . ")")`;
}

function expressionMarker(expressions) {
    const leaf = alternatives(expressions);
    const groupedLeaf = grouped(leaf);
    const simple = alternatives(expressions, [groupedLeaf, grouped(groupedLeaf), "(comment)"]);
    const headOnly = (items, capture = "") => `(construction !separator !body
  open: "[" @_marker_open . (comment)* . head: (construction_head . ${items}+ .)
  . (comment)* . close: "]" @_marker_close${capture})`;

    // In native queries an opaque child supplies '['. A head-only expression
    // supplies ']' too. Unwrap common immediate group/head wrappers without
    // letting a grouped template value look like a dynamic expression.
    const nested = headOnly(simple);
    return headOnly(alternatives(expressions, [groupedLeaf, grouped(groupedLeaf), nested, grouped(nested), "(comment)"]),
        " @injection.content");
}

function templateInjections(nodes, registry, language) {
    const headTypes = nodes.find(node => node.type === "construction_head").children.types.map(({ type }) => type);
    const headItems = types => alternatives(types.filter(type => type !== "grouped_expression"), [grouped("(_)"), "(comment)"]);
    const formats = headItems(headTypes);
    // A presence guard changes composition, not formatting. An insert does not inherit the default.
    const defaultTypes = headTypes.filter(type => !type.endsWith("_directive") && type !== "slot_insert" && type !== "head_comment");
    // A step for leading head comments exhausts the stock cursor, so those bodies get no default guest.
    const implicitHead = `(construction_head !formatter . ${headItems(defaultTypes)}+ .)`;
    // Slot forms, head comments and control headers never mark dynamic expressions.
    const expressions = defaultTypes.filter(type => !type.startsWith("slot_") &&
        !["construction", "grouped_expression", "if_header", "loop_header", "head_comment"].includes(type));
    const text = "(template_text) @injection.content";
    const markdown = `[${text}
  (construction open: "[" @injection.content @_marker_open)
  ${expressionMarker(expressions)}]`;
    const markerPredicates = ['(#eq? @_marker_open "[")', '(#eq? @_marker_close "]")'];

    const formattedHead = format => `head: (construction_head . ${formats}* . formatter: ${format} . ${formats}* .)`;
    // Keep the bracket, head and colon adjacent except for comments, so a
    // recovered ERROR sibling cannot select a guest. Do not capture the
    // opener: early captures occupy the stock cursor's 64 match slots.
    const construction = (head, body) => `(construction${head ? "" : " !head"}
  open: "[" . (comment)* . ${head ? `${head} . (comment)* . ` : ""}separator: ":" @_separator
  . body: ${body} @injection.host)`;
    const body = content => `(template_body ${content})`;
    const separator = '(#eq? @_separator ":")';
    const live = (token, guest, content, predicates = []) => injection(
        construction(formattedHead(`(formatter_directive . "${token}" . (comment)* . ${token === "$css" ? "operand: (_)? . (comment)* . " : ""})`), body(content)),
        guest, [separator, ...predicates]);
    const queries = [
        live("$html", "html", text),
        live("$css", "css", text),
        live("$md", "moth-markdown", markdown, markerPredicates),
    ];

    // Leave other head items to the parser. Repeating the live head's
    // quantified alternatives once per alias exhausts the native cursor.
    const operand = `(code_directive . "$code" . (comment)* . operand: (string) @_language . (comment)* .)`;
    const listing = construction(`head: (construction_head formatter: ${operand})`, "(listing_body) @injection.content");
    for (const [id, { aliases, symbol }] of Object.entries(registry)) {
        if (!aliases?.length || !symbol) continue;
        const strings = aliases.map(alias => JSON.stringify(JSON.stringify(alias))).join(" ");
        queries.push(injection(listing, id, [separator, `(#any-of? @_language ${strings})`]));
    }

    const defaultBodies = [construction(null, body(markdown)), construction(`head: ${implicitHead}`, body(markdown))];
    if (language === "mtf") {
        queries.push(injection(`(template_file ${markdown}) @injection.host`, "moth-markdown", markerPredicates));
        for (const pattern of defaultBodies) {
            queries.push(injection(pattern, "moth-markdown", [separator, ...markerPredicates]));
        }
    } else {
        queries.push(injection(
            `(documentation_comment "--[" . (comment)* . ${formattedHead(`(formatter_directive . "$html" . (comment)* .)`)} . (comment)* . separator: ":" @_separator . body: ${body(text)} @injection.host)`,
            "html", [separator]));
        queries.push(injection(
            `(documentation_comment "--[" . (comment)* . ${formattedHead(`(formatter_directive . "$css" . (comment)* . operand: (_)? . (comment)* .)`)} . (comment)* . separator: ":" @_separator . body: ${body(text)} @injection.host)`,
            "css", [separator]));
        queries.push(injection(
            `(documentation_comment "--[" . (comment)* . ${formattedHead(`(formatter_directive . "$md" . (comment)* .)`)} . (comment)* . separator: ":" @_separator . body: ${body(markdown)} @injection.host)`,
            "moth-markdown", [separator, ...markerPredicates]));
        queries.push(injection(
            `(documentation_comment "--[" . (comment)* . separator: ":" @_separator . body: ${body(markdown)} @injection.host)`,
            "moth-markdown", [separator, ...markerPredicates]));
    }
    return `${queries.join("\n\n")}\n`;
}

async function materializeQueries(extensionPath, grammarPath, queryPath, registry) {
    const languagePath = path.join(extensionPath, "languages");
    const local = name => fs.readFile(path.join(queryPath, name), "utf8");
    const genericListing = await local("generic-listing.scm");
    for (const [id, destinations] of Object.entries({
        moth: ["moth", "guest-moth"],
        mtf: ["mtf"],
        mon: ["mon"],
        "moth-markdown": ["guest-moth-markdown"],
    })) {
        const entry = registry[id];
        const portable = await fs.readFile(path.join(grammarPath, entry.queryPath), "utf8");
        const highlights = projectHighlightRoles(portable);
        for (const name of destinations) {
            const suffix = name === id && (id === "moth" || id === "mtf") ? `\n${genericListing}` : "";
            await fs.writeFile(path.join(languagePath, name, "highlights.scm"), highlights + suffix);
        }
        if (id === "moth" || id === "mtf") {
            const nodes = JSON.parse(await fs.readFile(path.join(grammarPath, entry.grammarPath, "src/node-types.json"), "utf8"));
            await fs.writeFile(path.join(languagePath, id, "injections.scm"), templateInjections(nodes, registry, id));
        }
    }
    await fs.writeFile(path.join(languagePath, "guest-markdown", "injections.scm"), await local("markdown-inline.scm"));
}

module.exports = { materializeQueries, projectHighlightRoles };
