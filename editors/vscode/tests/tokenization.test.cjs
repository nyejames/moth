// Based on the original extension's real vscode-textmate / Oniguruma harness.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const oniguruma = require("vscode-oniguruma");
const textmate = require("vscode-textmate");
const { codeInstallation } = require("../scripts/code-installation.cjs");

const root = path.join(__dirname, "..");
const readJson = filename => JSON.parse(fs.readFileSync(filename, "utf8"));
const manifest = readJson(path.join(root, "package.json"));
const fixtures = path.join(root, "../tests/fixtures");

function contributedGrammars() {
    const paths = new Map();
    const injections = new Map();
    function add(directory, entries) {
        for (const entry of entries) {
            paths.set(entry.scopeName, path.resolve(directory, entry.path));
            for (const target of entry.injectTo ?? []) {
                if (!injections.has(target)) injections.set(target, []);
                injections.get(target).push(entry.scopeName);
            }
        }
    }
    const { extensions: builtins } = codeInstallation();
    for (const extension of fs.readdirSync(builtins).sort()) {
        const directory = path.join(builtins, extension);
        const filename = path.join(directory, "package.json");
        if (fs.existsSync(filename)) add(directory, readJson(filename).contributes?.grammars ?? []);
    }
    add(root, manifest.contributes.grammars);
    return { paths, injections };
}

function fixture(name) {
    return fs.readFileSync(path.join(fixtures, name), "utf8").trimEnd().split(/\r?\n/);
}

let registryPromise;
function loadRegistry() {
    if (!registryPromise) {
        registryPromise = (async () => {
            const wasm = fs.readFileSync(require.resolve("vscode-oniguruma/release/onig.wasm"));
            await oniguruma.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength));
            const { paths, injections } = contributedGrammars();
            return new textmate.Registry({
                onigLib: Promise.resolve({
                    createOnigScanner: patterns => new oniguruma.OnigScanner(patterns),
                    createOnigString: source => new oniguruma.OnigString(source),
                }),
                getInjections: scope => injections.get(scope) ?? [],
                loadGrammar: async scope => {
                    const filename = paths.get(scope);
                    return filename ? textmate.parseRawGrammar(fs.readFileSync(filename, "utf8"), filename) : null;
                },
            });
        })();
    }
    return registryPromise;
}

async function tokenize(scope, lines) {
    const registry = await loadRegistry();
    const grammar = await registry.loadGrammar(scope);
    let stack = textmate.INITIAL;
    return lines.map(line => {
        const result = grammar.tokenizeLine(line, stack);
        stack = result.ruleStack;
        return result.tokens.map(token => ({
            start: token.startIndex,
            end: Math.min(line.length, token.endIndex),
            text: line.slice(token.startIndex, token.endIndex),
            scopes: token.scopes,
        }));
    });
}

function hasScope(tokens, text, scope) {
    return tokens.some(token => token.text.trim() === text && token.scopes.includes(scope));
}

function assertToken(tokens, start, text, leaf, parent) {
    const token = tokens.find(candidate => candidate.start === start);
    assert.deepEqual(token && [token.end, token.text, token.scopes.at(-1)], [start + text.length, text, leaf]);
    if (parent) assert.ok(token.scopes.includes(parent), `${text}: ${token.scopes.join(" ")}`);
    return token;
}

test("braces, case, when and new arm separator have code scopes", async () => {
    const [header, arm, whenArm, end] = await tokenize("source.moth", [
        "if status {", "    case Ready: then 1", "    when incoming = << reader: handle(incoming)", "}",
    ]);
    assert.ok(hasScope(header, "{", "punctuation.section.block.moth"));
    assert.ok(hasScope(arm, "case", "keyword.control.flow.moth"));
    assert.ok(hasScope(arm, ":", "punctuation.separator.colon.moth"));
    assert.ok(hasScope(whenArm, "when", "keyword.control.flow.moth"));
    assert.ok(hasScope(whenArm, "<<", "keyword.operator.channel.moth"));
    assert.ok(hasScope(end, "}", "punctuation.section.block.moth"));
});

test("TextMate alone closes escaped characters before the arm colon and recovers at the next arm", async () => {
    const lines = fixture("character-arms.moth");
    const slash = String.raw`'\\'`;
    const slashArm = lines.findIndex(line => line.includes(slash));
    const apostrophe = String.raw`'\''`;
    const nextArm = lines.findIndex(line => line.includes(apostrophe));
    const unicodeArm = lines.findIndex(line => line.includes("'🦋'"));
    const open = lines[slashArm].indexOf(slash);
    const char = "string.quoted.single.char.moth";
    const escape = "constant.character.escape.moth";
    const start = "punctuation.definition.char.begin.moth";
    const end = "punctuation.definition.char.end.moth";
    const colon = "punctuation.separator.colon.moth";

    for (const [literal, escapeScope] of [
        [slash, escape],
        [String.raw`'\q'`, "invalid.illegal.string.escape.moth"],
        [String.raw`'\'`, undefined],
    ]) {
        const tokens = await tokenize("source.moth", lines.map((line, row) =>
            row === slashArm ? line.replace(slash, literal) : line));
        assertToken(tokens[slashArm], open, "'", start, char);
        if (escapeScope) {
            assertToken(tokens[slashArm], open + 1, literal.slice(1, -1), escapeScope, char);
            assertToken(tokens[slashArm], open + literal.length - 1, "'", end, char);
            assertToken(tokens[slashArm], open + literal.length, ":", colon);
        }
        const nextKeyword = assertToken(tokens[nextArm], lines[nextArm].indexOf("case"), "case", "keyword.control.flow.moth");
        assert.ok(!nextKeyword.scopes.includes(char), `${literal}: the next arm is code`);
        const nextOpen = lines[nextArm].indexOf(apostrophe);
        assertToken(tokens[nextArm], nextOpen + 1, String.raw`\'`, escape, char);
        assertToken(tokens[nextArm], nextOpen + apostrophe.length - 1, "'", end, char);
        const unicode = lines[unicodeArm].indexOf("🦋");
        assertToken(tokens[unicodeArm], unicode, "🦋", char);
        assertToken(tokens[unicodeArm], unicode + "🦋'".length, ":", colon);
        assertToken(tokens.at(-1), lines.at(-1).indexOf("é"), "é", char);
    }
});

test("ordinary code and template body comment markers differ", async () => {
    const [code, body] = await tokenize("source.moth", ["-- comment", "message = [: -- text]"]);
    assertToken(code, 0, "-- comment", "comment.line.double-dash.moth");
    assertToken(body, 12, " -- text", "string.unquoted.template.body.moth", "meta.embedded.block.raw.moth");
    assert.ok(!body.some(token => token.scopes.includes("comment.line.double-dash.moth")));

    for (const [id, marker] of [["moth", undefined], ["mtf", undefined], ["mon", "--"]]) {
        const language = manifest.contributes.languages.find(entry => entry.id === id);
        assert.equal(readJson(path.resolve(root, language.configuration)).comments?.lineComment, marker, id);
    }
});

test("source retains documentation, guest and raw-body boundaries", async () => {
    const [doc, raw] = await tokenize("source.moth", ["--[: **important**]", "--[$raw: **literal**]"]);
    assertToken(doc, 7, "important", "markup.bold.markdown", "meta.embedded.block.markdown.moth");
    assertToken(raw, 8, " **literal**", "string.unquoted.template.body.moth", "meta.embedded.block.raw.moth");
    assert.ok(!raw.some(token => token.scopes.includes("meta.embedded.block.markdown.moth")));

    const source = await tokenize("source.moth", fixture("source-structure.moth"));
    assertToken(source[28], 9, "Cards", "markup.bold.markdown", "meta.documentation.moth");
    assertToken(source[38], 31, "data-icon", "entity.other.attribute-name.html");
    assertToken(source[38], 43, "icon", "variable.other.moth", "meta.embedded.inline.moth");
    const literal = assertToken(source[38], 109, "-- return fake_call() 🦋", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");
    assert.ok(!literal.scopes.includes("comment.line.double-dash.moth"));
    assertToken(source[43], 10, "true", "constant.language.boolean.moth");
});

test("fallback distinguishes numeric limits, ordered of and ordinary type identifiers", async () => {
    const family = "constant.language.numeric-family.moth";
    const listingSource = '[$code "moth":Number = NUMERIC]';
    const [numeric, decimal, floating, applied, ordinary, slot, listing, ...controls] =
        await tokenize("source.moth", [
            "Number = NUMERIC", "Amount = DEC", "Floating = FLOAT",
            "Pair of Element, Item = (first Element, second Item)",
            "type = 1", "[from, Box of String]", listingSource,
            "Mode = (: FLOAT, Fixed)", "mode = Mode::FLOAT", "Bad = FLOAT + 1",
            "Longer = NUMERICExtra", "Unicode = NUMERIC帳", "Lower = numeric",
            "Legacy = DECIMAL", "Prefixed = _NUMERIC", 'text = "NUMERIC"',
        ]);
    assertToken(numeric, 9, "NUMERIC", family);
    assertToken(decimal, 9, "DEC", family);
    assertToken(floating, 11, "FLOAT", family);
    assertToken(applied, 5, "of", "keyword.other.moth");
    assertToken(ordinary, 0, "type", "variable.other.moth");
    assertToken(slot, 11, "of", "keyword.other.moth");
    assertToken(listing, listingSource.indexOf("NUMERIC"), "NUMERIC", family, "meta.embedded.block.code.mothlang.moth");
    for (const tokens of controls) {
        assert.ok(!tokens.some(token => token.scopes.includes(family)), tokens.map(token => token.text).join(""));
    }
});

test("constraint contracts, directives, typed slots and head comments follow final design", async () => {
    const [constraint, directives, slots, comment] = await tokenize("source.moth", [
        "    must NOT_FAIL",
        "$runtime $region scratch $test",
        "[from count I32][from, U32][in name, 42]",
        "[:Ready[-- Old [name] text.]!]",
    ]);
    assert.ok(hasScope(constraint, "must", "keyword.other.moth"));
    assert.ok(hasScope(constraint, "NOT_FAIL", "constant.language.constraint.moth"));
    for (const directive of ["$runtime", "$region", "$test"]) {
        assert.ok(hasScope(directives, directive, "keyword.control.directive.source.moth"), directive);
    }
    assertToken(slots, 1, "from", "keyword.other.template.slot.moth");
    assertToken(slots, 6, "count", "variable.parameter.template.slot.moth");
    assertToken(slots, 12, "I32", "support.type.primitive.moth");
    assertToken(slots, 17, "from", "keyword.other.template.slot.moth");
    assertToken(slots, 23, "U32", "support.type.primitive.moth");
    assertToken(slots, 28, "in", "keyword.other.template.slot.fill.moth");
    assertToken(slots, 31, "name", "variable.parameter.template.slot.target.moth");
    assert.ok(comment.some(token => token.scopes.includes("comment.line.double-dash.template-head.moth")));
    assertToken(comment, 28, "!", "string.unquoted.template.body.moth");
});

test("head comments run to the line ending or the head closer in every template form", async () => {
    const comment = "comment.line.double-dash.template-head.moth";
    for (const [scope, offset] of [["source.moth", 1], ["source.mtf", 0]]) {
        // [head, comment, rest of the line, next line, its literal body]
        for (const [head, note, rest, next, body] of [
            ["[name ", "-- a: \"b, [c]", "]", " tail", ""],
            ["[", "-- a $md: b", "]", " tail", ""],
            ["[from title String ", "-- c: d", "]", " tail", ""],
            ["[a -> 1 ", "-- c: d", "]", " tail", ""],
            ["[$raw, ", "-- open [ $css: x]", "", ":Ready]", "Ready"],
            ["[", "-- $css \"inline", "", "$raw:Ready]", "Ready"],
        ]) {
            const prefix = offset ? "[:" : "";
            const [first, second] = await tokenize(scope, [prefix + head + note + rest, next]);
            const start = prefix.length + head.length;
            assertToken(first, start, note, comment);
            if (rest) {
                assert.ok(first.at(-1).scopes.includes("punctuation.section.template.end.moth"), head);
                assert.ok(!second[0].scopes.some(name => /comment|template\.head/.test(name)), head);
            } else {
                assertToken(second, next.indexOf(body), body, "string.unquoted.template.body.moth");
            }
        }
    }
});

test("documentation starts only at the start of a line", async () => {
    const [beside, spaced, value, head, body, after] = await tokenize("source.moth", [
        "run {: --[note", "    -- [note", "    first = 1 --[$md:note", "    --[-- why: [see", "    :**Ready** [-- TODO] -- text] --[after", "    second = 2",
    ]);
    assertToken(beside, 7, "--[note", "comment.line.double-dash.moth");
    assertToken(spaced, 4, "-- [note", "comment.line.double-dash.moth");
    assertToken(value, 14, "--[$md:note", "comment.line.double-dash.moth");
    assertToken(head, 4, "--[", "comment.block.documentation.begin.moth");
    assertToken(head, 7, "-- why: [see", "comment.line.double-dash.template-head.moth", "meta.documentation.moth");
    assertToken(body, 7, "Ready", "markup.bold.markdown", "meta.documentation.moth");
    assertToken(body, 16, "-- TODO", "comment.line.double-dash.template-head.moth");
    assertToken(body, 34, "--[after", "comment.line.double-dash.moth");
    assertToken(after, 13, "2", "constant.numeric.moth");
});

test("a bracketed slot type leaves the read and its parent template balanced", async () => {
    const reads = ["[from title [I32]]", "[from, [I32]]", "[from 2 [I32?] = [1]]"];
    const lines = await tokenize("source.moth", reads.map(read => `[:${read} tail]`));
    for (const [index, line] of lines.entries()) {
        assertToken(line, reads[index].length + 2, " tail", "string.unquoted.template.body.moth");
    }
});

test("structural trait members and retired claims keep ordinary lexical scopes", async () => {
    const [declaration, guarantee, field, method, , claim, exclusion, primitive] = await tokenize("source.moth", [
        "DISPLAY_TEXT = {",
        "    must NOT_FAIL,",
        "    caption String,",
        "    display {must NOT_SUSPEND, This -> String},",
        "}",
        "Label must DISPLAY_TEXT",
        "READABLE must not WRITABLE",
        "must I32",
    ]);
    assertToken(declaration, 0, "DISPLAY_TEXT", "constant.other.caps.moth");
    assertToken(guarantee, 9, "NOT_FAIL", "constant.language.constraint.moth");
    assertToken(field, 4, "caption", "variable.other.moth");
    assertToken(field, 12, "String", "support.type.primitive.moth");
    assertToken(method, 4, "display", "variable.other.moth");
    assertToken(method, 18, "NOT_SUSPEND", "constant.language.constraint.moth");
    assertToken(claim, 6, "must", "keyword.other.moth");
    assertToken(claim, 11, "DISPLAY_TEXT", "constant.other.caps.moth");
    assertToken(exclusion, 14, "not", "keyword.control.logical.moth");
    assertToken(exclusion, 18, "WRITABLE", "constant.other.caps.moth");
    assertToken(primitive, 5, "I32", "support.type.primitive.moth");
});

test("retired directives stay unknown", async () => {
    const [retired] = await tokenize("source.moth", ["$doc $todo $safe_math $infallible $note"]);
    for (const token of ["$doc", "$todo", "$safe_math", "$infallible", "$note"]) {
        assert.ok(hasScope(retired, token, "invalid.illegal.directive.unknown.moth"), token);
    }
});

test("MON keeps escaped text and quoted arrows apart from field and map operators", async () => {
    const map = 'scores = ["Priya ->" -> -10], empty = [->]';
    const [line, scores] = await tokenize("source.mon", ['name = "\\u{41}[name]",', map]);
    assert.ok(line.some(token => token.scopes.includes("constant.character.escape.mon")));
    assert.ok(!line.some(token => token.scopes.includes("meta.template.moth")));
    assertToken(scores, 0, "scores", "variable.other.property.mon");
    for (const [text, start] of [["=", map.indexOf("=")], ["->", map.indexOf('" ->') + 2], ["->", map.lastIndexOf("->")]]) {
        assertToken(scores, start, text, "keyword.operator.mon");
    }
    assertToken(scores, map.indexOf("Priya"), "Priya ->", "string.quoted.double.mon");
});

test("native HTML and CSS retain their exact scopes around Moth children and siblings", async () => {
    const [, html, sibling, css, inline, nested, empty, footer] =
        await tokenize("source.mtf", fixture("mixed-templates.mtf"));
    assertToken(html, 8, "article", "entity.name.tag.html", "meta.tag.structure.article.start.html");
    assertToken(html, 16, "class", "entity.other.attribute-name.html", "meta.attribute.class.html");
    assertToken(html, 24, "class_name", "variable.other.moth", "meta.embedded.inline.moth");
    assertToken(html, 37, "data-theme", "entity.other.attribute-name.html", "meta.attribute.data-x.data-theme.html");
    assertToken(html, 49, "pré", "string.quoted.double.html");
    assertToken(html, 53, "theme", "variable.other.moth", "meta.embedded.inline.moth");
    assertToken(html, 59, "fix", "string.quoted.double.html");
    assertToken(html, 87, "Details", "markup.bold.markdown", "meta.embedded.block.markdown.moth");
    assertToken(html, 143, "article", "entity.name.tag.html", "meta.tag.structure.article.end.html");
    assertToken(sibling, 14, "aria-label", "entity.other.attribute-name.html", "meta.tag.structure.aside.start.html");
    assertToken(sibling, 26, "Independent", "string.quoted.double.html");

    assertToken(css, 15, "color", "support.type.property-name.css", "meta.property-list.css");
    assertToken(css, 23, "colour", "variable.other.moth", "meta.property-value.css");
    assertToken(css, 43, "scale", "variable.other.moth", "meta.property-value.css");
    assertToken(inline, 33, "padding", "support.type.property-name.css", "meta.embedded.block.css.moth");
    assertToken(inline, 42, "1", "constant.numeric.css", "meta.property-value.css");
    assertToken(inline, 43, "rem", "keyword.other.unit.rem.css");
    assertToken(inline, 61, "style", "variable.other.moth", "meta.embedded.inline.moth");
    assertToken(inline, 68, "solid", "support.constant.property-value.css");

    assertToken(nested, 22, "<b>", "string.unquoted.template.body.moth", "meta.embedded.block.raw.moth");
    assertToken(nested, 26, "live_name", "variable.other.moth", "meta.embedded.inline.moth");
    const note = assertToken(nested, 42, "-- not_live", "comment.line.double-dash.template-head.moth");
    assert.ok(!note.scopes.includes("meta.embedded.inline.moth"));
    const literal = assertToken(nested, 80, "[literal]", "string.quoted.double.html", "meta.embedded.block.code.html.moth");
    assert.ok(!literal.scopes.includes("meta.embedded.inline.moth"));
    assertToken(empty, 10, "]", "punctuation.section.template.end.moth");
    assertToken(empty, 18, "]", "punctuation.section.template.end.moth");
    assertToken(footer, 16, "keep", "variable.other.moth", "meta.embedded.inline.moth");
});

test("HTML wrapper slot reads and slot loops keep Moth scopes, but head strings stay literal", async () => {
    const filename = path.resolve(root,
        "../../tests/cases/template_slot_loop_named_slot_per_element/input/row_helpers.moth");
    const rows = fs.readFileSync(filename, "utf8").trimEnd();
    const row = 'row #String = [$html:<tr style="[from row_style]">[from]</tr>]';
    for (const [scope, offset] of [["source.moth", 0], ["source.mtf", 8]]) {
        const [wrapper, loop, opaque] = await tokenize(scope, [
            row.slice(offset), rows.slice(offset), '[$html:<p>[card, "[literal]":...]</p>]',
        ]);
        assertToken(wrapper, 22 - offset, "tr", "entity.name.tag.html", "meta.tag.structure.tr.start.html");
        assertToken(wrapper, 25 - offset, "style", "entity.other.attribute-name.html", "meta.attribute.style.html");
        assertToken(wrapper, 32 - offset, "[", "punctuation.definition.slot.begin.moth");
        assertToken(wrapper, 33 - offset, "from", "keyword.other.template.slot.moth", "meta.embedded.inline.moth");
        assertToken(wrapper, 38 - offset, "row_style", "variable.parameter.template.slot.moth", "meta.embedded.inline.moth");
        assertToken(wrapper, 47 - offset, "]", "punctuation.definition.slot.end.moth");
        assertToken(wrapper, 51 - offset, "from", "keyword.other.template.slot.moth", "meta.template.slot.marker.moth");
        assertToken(wrapper, 58 - offset, "tr", "entity.name.tag.html", "meta.tag.structure.tr.end.html");
        assertToken(wrapper, 61 - offset, "]", "punctuation.section.template.end.moth");
        assertToken(loop, 23 - offset, "loop", "keyword.control.flow.template.moth", "meta.template.head.moth");
        assertToken(loop, 28 - offset, "from", "keyword.other.template.slot.moth", "meta.template.head.moth");
        assertToken(loop, 33 - offset, "[", "punctuation.brackets.square.moth", "meta.template.head.moth");
        assertToken(loop, 34 - offset, "String", "support.type.primitive.moth", "meta.template.head.moth");
        assertToken(loop, 40 - offset, "]", "punctuation.brackets.square.moth", "meta.template.head.moth");
        assertToken(loop, 47 - offset, ":", "punctuation.separator.template.head-body.moth");
        assertToken(loop, 65 - offset, "row_style", "variable.parameter.template.slot.moth", "meta.template.slot.marker.moth");
        assertToken(opaque, 18, "[literal]", "string.quoted.double.moth");
        assertToken(opaque, 28, ":", "punctuation.separator.template.head-body.moth");
    }
});

test("insert and presence guard keys keep their slot roles in template heads", async () => {
    for (const scope of ["source.moth", "source.mtf"]) {
        const [line] = await tokenize(scope, ["[card:[in title, $md:Guide][if from title:x][in 1:x][from 0]]"]);
        assertToken(line, 7, "in", "keyword.other.template.slot.fill.moth", "meta.template.head.moth");
        assertToken(line, 10, "title", "variable.parameter.template.slot.target.moth");
        assertToken(line, 17, "$md", "keyword.control.directive.template.moth");
        assertToken(line, 28, "if", "keyword.control.flow.template.moth");
        assertToken(line, 31, "from", "keyword.other.template.slot.moth");
        assertToken(line, 36, "title", "variable.parameter.template.slot.target.moth");
        assertToken(line, 48, "1", "invalid.illegal.template.slot.target.moth");
        assertToken(line, 58, "0", "invalid.illegal.template.slot.position.moth");
    }
});

test("typed reads, predicates and whole inserts keep key, type, test and capture scopes", async () => {
    const head = "meta.template.head.moth";
    for (const scope of ["source.moth", "source.mtf"]) {
        const [read, empty, predicate, unkeyed, keyed, insert] = await tokenize(scope, [
            "[:[from title String? = none]]", "[:[from, Title]]", "[:[if from title String? is |text|:x]]",
            "[:[if from is true:x]]", "[:[if from island is true:x]]", "[card:[in title, value]]",
        ]);
        assertToken(read, 8, "title", "variable.parameter.template.slot.moth");
        assertToken(read, 14, "String", "support.type.primitive.moth");
        assertToken(read, 20, "?", "support.type.option.moth");
        assertToken(read, 24, "none", "constant.language.none.moth");
        assertToken(empty, 9, "Title", "entity.name.type.moth");
        assertToken(predicate, 11, "title", "variable.parameter.template.slot.target.moth");
        assertToken(predicate, 17, "String", "support.type.primitive.moth");
        assertToken(predicate, 25, "is", "keyword.control.logical.moth", head);
        assertToken(predicate, 29, "text", "variable.other.moth", head);
        assertToken(predicate, 34, ":", "punctuation.separator.template.head-body.moth");
        assertToken(unkeyed, 11, "is", "keyword.control.logical.moth", head);
        assertToken(unkeyed, 14, "true", "constant.language.boolean.moth");
        assertToken(keyed, 11, "island", "variable.parameter.template.slot.target.moth");
        assertToken(insert, 10, "title", "variable.parameter.template.slot.target.moth");
        assertToken(insert, 17, "value", "variable.other.moth", head);
    }
});

test("retired template directives are unknown in heads", async () => {
    const [line] = await tokenize("source.moth", ["[:[$slot title][$supplied title:x][$fresh:x]]"]);
    for (const [start, text] of [[3, "$slot"], [16, "$supplied"], [35, "$fresh"]]) {
        assertToken(line, start, text, "invalid.illegal.directive.unknown.moth");
    }
});

test("MTF root Markdown leaves authored templates plain unless $md is local", async () => {
    const markdown = await tokenize("source.mtf", fixture("moth-markdown.mtf"));
    assertToken(markdown[0], 0, "#", "punctuation.definition.heading.markdown", "meta.embedded.block.markdown.moth");
    assertToken(markdown[0], 8, "Café42", "entity.other.attribute-name.id.moth");
    assertToken(markdown[6], 0, "####### Seven is plain text", "meta.paragraph.markdown");
    assertToken(markdown[54], 13, "**HTML override** ", "text.html.basic");
    assertToken(markdown[55], 2, " **HTML child** ", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");
    assert.ok(!markdown[55].some(token => token.scopes.includes("markup.bold.markdown")));
    assertToken(markdown[55], 19, "html_child_value", "variable.other.moth", "meta.embedded.inline.moth");
    assertToken(markdown[57], 6, "**Raw override** ", "string.unquoted.template.body.moth");
    assertToken(markdown[58], 2, " *Raw child* ", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");
    assert.ok(!markdown[58].some(token => token.scopes.includes("markup.italic.markdown")));
    assertToken(markdown[58], 16, "raw_child_value", "variable.other.moth", "meta.embedded.inline.moth");
    assert.ok(!markdown[32].some(token => token.scopes.includes("comment.line.double-dash.moth")));

    const plain = [
        ["[: **Plain child**]", " **Plain child**"],
        ["[if from ready: **Plain guard**]", " **Plain guard**"],
        ["[loop from [String] |item|: **Plain loop**]", " **Plain loop**"],
        ["[in title: **Plain insert**]", " **Plain insert**"],
    ];
    const marked = [
        ["[$md:**Bold child**]", "Bold child"],
        ["[$md, if from ready:**Bold guard**]", "Bold guard"],
        ["[$md, loop from [String] |item|:**Bold loop**]", "Bold loop"],
        ["[in title, $md:**Bold insert**]", "Bold insert"],
    ];
    for (const scope of ["source.moth", "source.mtf"]) {
        const tokens = await tokenize(scope, [...plain, ...marked].map(([source]) => source));
        for (const [index, [source, body]] of plain.entries()) {
            const line = tokens[index];
            assertToken(line, source.indexOf(":") + 1, body, "string.unquoted.template.body.moth",
                "meta.embedded.block.raw.moth");
            assert.ok(!line.some(token => token.scopes.includes("markup.bold.markdown")), `${scope}: ${source}`);
        }
        for (const [index, [source, body]] of marked.entries()) {
            const line = tokens[plain.length + index];
            assertToken(line, source.indexOf(":") + 3, body, "markup.bold.markdown",
                "meta.embedded.block.markdown.moth");
        }
    }

    const parent = "[$md:**Bold parent** [:**Plain nested**]]";
    const [nested] = await tokenize("source.mtf", [parent]);
    assertToken(nested, parent.indexOf("Bold parent"), "Bold parent", "markup.bold.markdown",
        "meta.embedded.block.markdown.moth");
    assertToken(nested, parent.indexOf("**Plain nested**"), "**Plain nested**", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");

    const after = "[: **plain**] **Outer bold**";
    const [cleared] = await tokenize("source.mtf", [after]);
    assertToken(cleared, after.indexOf(" **plain**"), " **plain**", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");
    const outer = assertToken(cleared, after.indexOf("Outer bold"), "Outer bold", "markup.bold.markdown",
        "meta.embedded.block.markdown.moth");
    assert.ok(!outer.scopes.includes("meta.template.moth"), "child formatting ends at its close");

    const multiline = ["[: **plain", "**still plain**] **Outer bold**"];
    const [open, closed] = await tokenize("source.mtf", multiline);
    assertToken(open, 2, " **plain", "string.unquoted.template.body.moth", "meta.embedded.block.raw.moth");
    assertToken(closed, 0, "**still plain**", "string.unquoted.template.body.moth",
        "meta.embedded.block.raw.moth");
    assertToken(closed, multiline[1].indexOf("Outer bold"), "Outer bold", "markup.bold.markdown",
        "meta.embedded.block.markdown.moth");
});

test("literal listings load guest grammars and balance separately from interpolation", async () => {
    const listings = await tokenize("source.mtf", fixture("code-listings.mtf"));
    for (const [line, start, text, leaf, parent] of [
        [1, 23, "42", "constant.numeric.moth", "meta.embedded.block.code.mothlang.moth"],
        [2, 30, "[literal]", "string.quoted.double.html", "meta.embedded.block.code.html.moth"],
        [2, 46, "amp", "constant.character.entity.named.amp.html"],
        [4, 3, "Guest heading", "entity.name.section.markdown", "meta.embedded.block.code.markdown.moth"],
        [7, 15, "inline", "markup.inline.raw.string.markdown"],
        [10, 0, "const", "storage.type.js", "meta.embedded.block.code.markdown.moth"],
        [13, 5, "data-nested", "entity.other.attribute-name.html"],
        [14, 0, "]", "punctuation.section.template.end.moth"],
        [15, 14, "enabled", "support.type.property-name.toml", "source.toml.moth"],
        [15, 24, "true", "constant.language.boolean.toml", "meta.embedded.block.code.toml.moth"],
        [17, 16, "ready", "support.type.property-name.json", "meta.embedded.block.code.json.moth"],
        [17, 24, "true", "constant.language.json"],
        [17, 32, "}", "punctuation.definition.dictionary.end.json"],
        [17, 33, "]", "punctuation.section.template.end.moth"],
        [18, 14, "answer", "string.unquoted.plain.out.yaml", "meta.embedded.block.code.yaml.moth"],
        [20, 21, "padding", "support.type.property-name.css", "meta.embedded.block.code.css.moth"],
        [21, 28, "return", "keyword.control.c", "meta.embedded.block.code.c.moth"],
        [22, 13, "SELECT", "keyword.other.DML.sql", "meta.embedded.block.code.sql.moth"],
        [23, 20, "const", "storage.type.js", "meta.embedded.block.code.js.moth"],
        [24, 32, "number", "support.type.primitive.ts", "meta.embedded.block.code.ts.moth"],
        [26, 4, "return", "keyword.control.flow.python", "meta.embedded.block.code.py.moth"],
        [28, 14, "fn", "keyword.other.fn.rust", "meta.embedded.block.code.rs.moth"],
        [29, 22, "café", "string.quoted.double.shell", "meta.embedded.block.code.shell.moth"],
    ]) {
        assertToken(listings[line - 1], start, text, leaf, parent);
    }
    for (const [line, start] of [[32, 16], [33, 31], [34, 35]]) {
        const tokens = listings[line - 1];
        const literal = assertToken(tokens, start, "42", "string.unquoted.code.generic.moth",
            "meta.embedded.block.code.generic.moth");
        assert.ok(!literal.scopes.includes("meta.embedded.inline.moth"));
        assertToken(tokens, start + 3, "]", "punctuation.section.template.end.moth");
    }

    const [siblings] = await tokenize("source.mtf", ['[$code "md":**bold** [literal]][$code "js":const y = 5;]']);
    assertToken(siblings, 14, "bold", "markup.bold.markdown", "meta.embedded.block.code.markdown.moth");
    assertToken(siblings, 30, "]", "punctuation.section.template.end.moth");
    assertToken(siblings, 43, "const", "storage.type.js", "meta.embedded.block.code.js.moth");

    const [, , nestedClose, body, outerClose] =
        await tokenize("source.mtf", ['[$code "markdown":', "[inner", "]", "outer", "]"]);
    assertToken(nestedClose, 0, "]", "meta.embedded.block.code.markdown.moth");
    assertToken(body, 0, "outer", "meta.paragraph.markdown", "meta.embedded.block.code.markdown.moth");
    assertToken(outerClose, 0, "]", "punctuation.section.template.end.moth");
});

test("plain listing aliases do not use the operand-less generic code presentation", async () => {
    for (const scope of ["source.moth", "source.mtf"]) {
        const [txt, text, generic] = await tokenize(scope, ['[$code "txt":[42]]', '[$code "text":[42]]', "[$code:[42]]"]);
        for (const [tokens, literal] of [[txt, 13], [text, 14]]) {
            assertToken(tokens, literal, "[", "meta.embedded.block.code.text.moth");
            assertToken(tokens, literal + 1, "42", "meta.embedded.block.code.text.moth");
            assertToken(tokens, literal + 3, "]", "meta.embedded.block.code.text.moth");
            assertToken(tokens, literal + 4, "]", "punctuation.section.template.end.moth");
        }
        assertToken(generic, 8, "42", "string.unquoted.code.generic.moth");
        assertToken(generic, 11, "]", "punctuation.section.template.end.moth");
    }
});

test("TOML tables, nested array values and the template close have distinct scopes", async () => {
    const [, table, matrix, first, second, arrayClose, inline, close, healthy] = await tokenize("source.moth", [
        '[$code "toml":', "[server]", "matrix = [", "  [1],", "  [true],", "]",
        "config = { enabled = true }", "]", "healthy = true",
    ]);
    assertToken(table, 1, "server", "support.type.property-name.table.toml", "source.toml.moth");
    assertToken(matrix, 0, "matrix", "support.type.property-name.toml", "source.toml.moth");
    assertToken(matrix, 9, "[", "punctuation.definition.array.toml", "meta.array.toml");
    assertToken(first, 2, "[", "punctuation.definition.array.toml", "meta.array.toml");
    assertToken(first, 3, "1", "constant.numeric.integer.toml", "meta.array.toml");
    assertToken(first, 5, ",", "punctuation.separator.array.toml", "meta.array.toml");
    assertToken(second, 3, "true", "constant.language.boolean.toml", "meta.array.toml");
    assertToken(arrayClose, 0, "]", "punctuation.definition.array.toml", "meta.array.toml");
    assertToken(inline, 9, "{", "punctuation.definition.table.inline.toml", "meta.table.inline.toml");
    assertToken(inline, 11, "enabled", "support.type.property-name.toml", "meta.table.inline.toml");
    assertToken(close, 0, "]", "punctuation.section.template.end.moth");
    assertToken(healthy, 0, "healthy", "variable.other.moth");
});

test("inline CSS, HTML templates and Markdown listings leave the template close to Moth", async () => {
    for (const scope of ["source.moth", "source.mtf"]) {
        for (const [lines, text, leaf, parent] of [
            [['[$css "inline": color: red]'], "red", "support.constant.color.w3c-standard-color-name.css"],
            [['[$css "inline": color: red;]'], "red", "support.constant.color.w3c-standard-color-name.css"],
            [['[$html:<div data-v="[name]"]'], "name", "variable.other.moth", "meta.embedded.inline.moth"],
            [['b = [$html:', '<div data-v="[name]"]'], "name", "variable.other.moth", "meta.embedded.inline.moth"],
            [['[$html:<div data-v="[name]"></div>]'], "name", "variable.other.moth", "meta.embedded.inline.moth"],
            [['[$code "markdown":', "x]"], "x", "meta.paragraph.markdown"],
            [['[$code "markdown":', "x", "]"], "x", "meta.paragraph.markdown"],
            [['[$html:<div[attrs]]'], "attrs", "variable.other.moth", "meta.embedded.inline.moth"],
            [['[$html:<div[attrs]>]'], "attrs", "variable.other.moth", "meta.embedded.inline.moth"],
            [['[$html:<div[attrs]></div>]'], "attrs", "variable.other.moth", "meta.embedded.inline.moth"],
        ]) {
            const tokens = await tokenize(scope, [...lines, "healthy = true"]);
            const index = lines.findIndex(line => line.includes(text));
            assertToken(tokens[index], lines[index].indexOf(text), text, leaf, parent);
            assertToken(tokens.at(-2), lines.at(-1).length - 1, "]", "punctuation.section.template.end.moth");
            const healthy = scope === "source.moth"
                ? assertToken(tokens.at(-1), 0, "healthy", "variable.other.moth")
                : assertToken(tokens.at(-1), 0, "healthy = true", "meta.paragraph.markdown");
            assert.ok(!healthy.scopes.includes("meta.template.moth"), lines.join("\n"));
        }
    }
});

test("direct listing heads keep guest styling during an adjacent operand edit", async () => {
    const [tokens] = await tokenize("source.moth", ['[$code"javascript":const x = 1;]']);
    assertToken(tokens, 1, "$code", "keyword.control.directive.template.moth", "meta.template.code.js.moth");
    assertToken(tokens, 19, "const", "storage.type.js", "meta.embedded.block.code.js.moth");
});

test("incomplete formatter heads do not start guest content", async () => {
    for (const [scope, head, body] of [
        ["source.moth", "[$html", ":<b>[value]</b>]"],
        ["source.mtf", '[$code "javascript"', ":const value = 42;]"],
    ]) {
        const [first, next] = await tokenize(scope, [head, body]);
        assertToken(first, 1, head.startsWith("[$html") ? "$html" : "$code", "keyword.control.directive.template.moth");
        assert.ok(!first.some(token => token.scopes.some(name => /meta\.embedded\.block\.(html|code)/.test(name))));
        assertToken(next, 0, ":", "punctuation.separator.template.head-body.moth");
        assertToken(next, body.length - 1, "]", "punctuation.section.template.end.moth");
    }
});
