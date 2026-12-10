const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const { Language, Parser, Query } = require("web-tree-sitter");
const { GuestSession, guestUnits } = require("../runtime/guests.cjs");
const { parserFixture } = require("./tree-sitter.cjs");

const fixture = readFileSync(path.join(__dirname, "../../tests/fixtures/moth-markdown.mtf"), "utf8");
const rootMarkup = {
    "markup.heading": ["# One ", "## Two", "### Three", "#### Four", "##### Five", "###### Six"],
    "markup.list": [["- Parent", "-"], "1.", "2)", ["+ Nested bullet", "+"], ["* Another bullet", "*"], ["- Sibling", "-"]],
    "markup.strong": ["**bold**"],
    "markup.italic": ["*italic*"],
    "markup.raw": [
        "`@#code-marker @/ignored (Not a link)`",
        ["`before [show(item)]", "`before "],
        ['] ["[literal]"] after`', " "],
        ['["[literal]"] after`', " after`"],
    ],
    "markup.link.url": ["./missing-page", "/missing-route", "https://example.invalid/missing", "#not-defined", "./labels", "../one-break"],
    "markup.link.label": ["Relative", "Site", "Absolute", "Fragment", "A label with @#label-marker", "One break"],
    label: ["@#Café42", "@#Δelta_2", "@#list-item"],
};

function loadQuery(language, grammar) {
    const query = readFileSync(path.join(__dirname, "../grammars", grammar, "queries/highlights.scm"), "utf8");
    return new Query(language, query);
}

function byteOffset(source, index) {
    return Buffer.byteLength(source.slice(0, index));
}

function uniqueOffset(source, text) {
    const index = source.indexOf(text);
    assert.notEqual(index, -1, `missing fixture witness ${JSON.stringify(text)}`);
    assert.equal(source.indexOf(text, index + text.length), -1, `duplicated fixture witness ${JSON.stringify(text)}`);
    return index;
}

function spans(source, expected) {
    return Object.fromEntries(Object.entries(expected).map(([name, fragments]) => [name, fragments.map((fragment) => {
        const [context, text] = Array.isArray(fragment) ? fragment : [fragment, fragment];
        const start = uniqueOffset(source, context) + context.indexOf(text);
        return [byteOffset(source, start), byteOffset(source, start + text.length), text];
    })]));
}

// Token-sized query leaves can style adjacent parts of a single authored span.
// A skipped anchor must never be present in their union.
function styledBytes(source, captures) {
    const grouped = new Map();
    for (const { name, range } of captures) {
        for (const [index, position] of [[range.startIndex, range.startPosition], [range.endIndex, range.endPosition]]) {
            const prefix = source.slice(0, index);
            assert.deepEqual(position, {
                row: prefix.split("\n").length - 1,
                column: index - prefix.lastIndexOf("\n") - 1,
            });
        }
        const start = byteOffset(source, range.startIndex);
        const end = byteOffset(source, range.endIndex);
        assert.ok(start < end, `${name} has no authored text`);
        if (!grouped.has(name)) grouped.set(name, []);
        grouped.get(name).push([start, end]);
    }
    const bytes = Buffer.from(source);
    return Object.fromEntries([...grouped].map(([name, ranges]) => {
        const joined = [];
        for (const [start, end] of ranges.sort(([a], [b]) => a - b)) {
            const previous = joined.at(-1);
            if (previous && previous[1] >= start) {
                previous[1] = Math.max(previous[1], end);
            } else {
                joined.push([start, end]);
            }
        }
        return [name, joined.map(([start, end]) => [start, end, bytes.subarray(start, end).toString()])];
    }));
}

function createCase(source, parser, hostQuery, assets, run, expectError = false) {
    const tree = parser.parse(source);
    const session = new GuestSession(assets);
    try {
        const root = tree.rootNode;
        assert.equal(root.hasError, expectError, root.toString());
        const { units, captures: markup } = session.update([...guestUnits(root)], source);
        const host = hostQuery.captures(root);
        run(markup, host, root, units);
    } finally {
        session.delete();
        tree.delete();
    }
}

test("actual Markdown guest uses the same authored fixture and offsets in all three contexts", async (t) => {
    await Parser.init();
    const parsers = {};
    const queries = {};
    for (const grammar of ["moth", "mtf", "moth-markdown"]) {
        const language = await Language.load(parserFixture(t, grammar).buildWasm());
        assert.equal(language.abiVersion, 14);
        parsers[grammar] = new Parser().setLanguage(language);
        queries[grammar] = loadQuery(language, grammar);
        t.after(() => {
            queries[grammar].delete();
            parsers[grammar].delete();
        });
    }
    const assets = new Map([["moth-markdown", { parser: parsers["moth-markdown"], query: queries["moth-markdown"] }]]);
    for (const ending of ["\n", "\r\n", "\r"]) {
        // An astral scalar before a code span separates Web's UTF-16 indices from UTF-8 offsets.
        const body = fixture.replace("Dynamic `", "Dynamic 🦋 `").replaceAll("\n", ending);
        for (const [context, rootLanguage, source] of [
            ["implicit file", "mtf", body],
            ["explicit formatter", "moth", `page = [$md:${ending}${body}]${ending}`],
            ["plain documentation", "moth", `$doc [:${ending}${body}]${ending}page = true${ending}`],
        ]) {
            await t.test(`${context}, ${JSON.stringify(ending)} line endings`, () => {
                createCase(source, parsers[rootLanguage], queries[rootLanguage], assets, (markup, host, root) => {
                    const expected = rootLanguage === "mtf" ? {
                        ...rootMarkup,
                        "markup.strong": [...rootMarkup["markup.strong"], "**HTML child**"],
                        "markup.italic": [...rootMarkup["markup.italic"], "*Raw child*"],
                    } : rootMarkup;
                    assert.deepEqual(styledBytes(source, markup), spans(source, expected));
                    const calls = host.filter(({ name }) => name === "function.call").map(({ name, node }) => ({ name, range: node }));
                    assert.deepEqual(styledBytes(source, calls), spans(source, { "function.call": ["show", "choose", "fetch"] }));
                    const raw = root.descendantsOfType("template_text");
                    const sourceCaptures = host.filter(({ name, node }) => name !== "string" || node.type !== "template_text");
                    for (const { name, node } of sourceCaptures) {
                        assert.ok(!raw.some(text => node.startIndex < text.endIndex && node.endIndex > text.startIndex),
                            `${name} overlaps raw text: ${JSON.stringify(node.text)}`);
                    }
                });
            });
        }
    }

    await t.test("equal raw holes retain typed boundaries and nested bodies never share a parse", () => {
        const source = '🌿 `pré🦀 [type] après`\n🌿 `pré🦀 [:kid] après`\n' +
            '🌿 `début [\n  f("🦋]", "[")\n] fin`\n[$md:`first]\n[$md:second`]';
        createCase(source, parsers.mtf, queries.mtf, assets, (markup, host, root, units) => {
            const { includedRanges, contentRanges } = units.find(({ body }) => body.equals(root));
            const text = ({ startIndex, endIndex }) => source.slice(startIndex, endIndex);
            assert.deepEqual(includedRanges.map(text).filter(chunk => chunk === "[" || chunk === "]"),
                ["[", "]", "[", "[", "]", "[", "["]);
            assert.ok(contentRanges.every(range => !["[", "]"].includes(text(range))));
            assert.deepEqual(styledBytes(source, markup), spans(source, {
                "markup.raw": [["`pré🦀 [type]", "`pré🦀 "], ["[type] après`", " après`"], "`début ", " fin`"],
            }));
        });
    });

    await t.test("documentation overrides beat the editor default and nested explicit bodies remain independent", () => {
        const source = '$doc [$raw:**ignored**]\na = true\n$doc "*string*"\nb = true\n' +
            'c = [: **ordinary Moth text** [$md:*nested*]]\n$doc [$md:*explicit*]\nd = true\n' +
            '$doc (([:*grouped*]))\ne = true\n$doc (compose([:*not a plain operand*]))\nf = true\n' +
            '$doc [:**pré 🦋**] +\r\nnormal = 1\r\n';
        createCase(source, parsers.moth, queries.moth, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, {
                "markup.italic": ["*nested*", "*explicit*", "*grouped*"],
                "markup.strong": ["**pré 🦋**"],
            }));
        });
    });

    await t.test("a directly grouped template is opaque, unlike a call with a template argument", () => {
        const source = '`grouped [([$raw: child [value]])] no span`\n`call [show([:child])] stays code`';
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, { "markup.raw": ["`call ", " stays code`"] }));
        });
    });

    await t.test("supplied guards inherit the MTF default but keep a local formatter override", () => {
        const source = "[$supplied title: *Inherited*]\n[$supplied title, $raw: *Suppressed*]";
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, { "markup.italic": ["*Inherited*"] }));
        });
    });

    await t.test("a recovered formatter head cannot select its guest or poison a sibling", () => {
        const source = "pre [💥 $md: # Hidden one] post\n[$md 💥: # Hidden two]\n[$md:## Still heading]";
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, { "markup.heading": ["## Still heading"] }));
        }, true);
    });

    await t.test("an unfinished child preserves the safe preceding Markdown", () => {
        const source = "**safe** [: *unfinished*";
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, { "markup.strong": ["**safe**"] }));
        }, true);
    });

    await t.test("an unclosed note cannot hide completed sibling Markdown bodies during recovery", () => {
        const source = "[:[$md:*safe*][:**also safe**][$note:keep [x]";
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, {
                "markup.italic": ["*safe*"], "markup.strong": ["**also safe**"],
            }));
        }, true);
    });

    await t.test("the first emphasis opener and Unicode block starts match the Moth spelling", () => {
        const source = "**outer *one* *two* tail**\n\n*@#id *\n\n**@#pending *new* **\n\nA *@#padding  *word*\n\n" +
            "- \u00a0@#\u{10940}\n- \u00a0*Listed*\n  \u00a0@/route (Unicode continuation)\n" +
            "  Inline\u00a0@#not-separate\n- @#linked\n  \u00a0(Unicode label)";
        createCase(source, parsers.mtf, queries.mtf, assets, (markup) => {
            assert.deepEqual(styledBytes(source, markup), spans(source, {
                "markup.strong": ["**outer *one* *two* tail**"],
                label: ["@#id", "@#pending", "@#padding", "@#\u{10940}"],
                "markup.list": [["- \u00a0@#", "-"], ["- \u00a0*Listed*", "-"], ["- @#linked", "-"]],
                "markup.italic": ["*new*", "*word*", "*Listed*"],
                "markup.link.url": ["/route", "#linked"],
                "markup.link.label": ["Unicode continuation", "Unicode label"],
            }));
        });
    });
});
