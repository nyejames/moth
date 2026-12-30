const { mapQueryCaptures } = require("../../tree-sitter-moth/scripts/build.cjs");

const roles = {
    conditional: "keyword.conditional",
    delimiter: "punctuation.delimiter",
    escape: "string.escape",
    field: "variable.member",
    float: "number.float",
    "function.special": "function.builtin",
    import: "keyword.import",
    namespace: "module",
    parameter: "variable.parameter",
    storageclass: "keyword.modifier",
    "text.emphasis": "markup.italic",
    "text.literal": "markup.raw",
    "text.reference": "markup.link.label",
    "text.strong": "markup.strong",
    "text.title": "markup.heading",
    "text.uri": "markup.link.url",
    "type.qualifier": "keyword.modifier",
};

function guestKey(id) {
    return `moth_guest_${id.replaceAll("-", "_")}`;
}

function highlights(id, source) {
    let result = mapQueryCaptures(source, role => {
        if (id === "html" && role === "attribute") return "tag.attribute";
        return Object.hasOwn(roles, role) ? roles[role] : undefined;
    });
    // Neovim's native highlighter has no locals query pass. Keep these as
    // syntactic captures, not claims about resolved JavaScript bindings.
    result = result.replace(/\n\s*\(#is-not\? local\)/g, "");
    if (id === "css") {
        // The declaration grammar can recover zero-width values at a range gap.
        result = result.replace("(integer_value) @number", '((integer_value) @number (#not-eq? @number ""))');
    }
    return result;
}

function inject(pattern, id, filters = []) {
    return `(${pattern}\n  ${[...filters, `(#moth-guest! "${guestKey(id)}" @injection.content)`].join("\n  ")})`;
}

function injections(id, registry) {
    const body = "(template_body) @injection.content";
    const formatter = marker => `(construction
      head: (construction_head formatter: (formatter_directive "${marker}"))
      body: ${body})`;
    const valid = '(#moth-body? @injection.content "explicit")';
    const text = '(#moth-project! @injection.content "text")';
    const markers = '(#moth-project! @injection.content "markdown")';
    const queries = [
        inject(formatter("$html"), "html", [valid, text]),
        inject(formatter("$css"), "css", [valid, text]),
        inject(formatter("$md"), "moth-markdown", [valid, markers]),
    ];
    if (id === "moth") {
        // Only a documentation template's own body defaults to Moth Markdown.
        queries.push(inject(`(construction body: ${body})`, "moth-markdown", [
            '(#moth-body? @injection.content "doc")', markers,
        ]));
    } else {
        // Only the outer .mtf template_file defaults to Moth Markdown.
        queries.push(inject("(template_file) @injection.content", "moth-markdown", [markers]));
    }
    const listing = `(construction
      head: (construction_head formatter: (code_directive operand: (string) @_selector))
      body: (listing_body) @injection.content)`;
    for (const [guest, { symbol, aliases }] of Object.entries(registry)) {
        if (!symbol || !aliases?.length) continue;
        const spellings = aliases.map(alias => JSON.stringify(JSON.stringify(alias)));
        queries.push(inject(listing, guest, [
            `(#any-of? @_selector ${spellings.join(" ")})`, valid,
            "(#set! injection.include-children)",
        ]));
    }
    return `; Generated Neovim queries. Each match belongs to one template body.\n\n${queries.join("\n\n")}\n`;
}

module.exports = { guestKey, highlights, injections };
