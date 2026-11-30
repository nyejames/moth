const assert = require("node:assert/strict");
const { writeFileSync } = require("node:fs");
const test = require("node:test");
const { parserFixture } = require("./tree-sitter.cjs");

function captureRanges(fixture, text, status = 0) {
    const source = Buffer.from(text);
    fixture.write(source);
    const parsed = fixture.run("parse", "--quiet", fixture.sourcePath);
    assert.equal(parsed.status, status, parsed.stdout + parsed.stderr);
    const result = fixture.run("query", "--captures", "queries/highlights.scm", fixture.sourcePath);
    assert.equal(result.status, 0, result.stderr);
    const captures = result.stdout;

    // Native Tree-sitter counts byte columns and advances rows only on LF.
    const lineStarts = [0];
    for (let offset = source.indexOf(10); offset !== -1; offset = source.indexOf(10, offset + 1)) {
        lineStarts.push(offset + 1);
    }
    return Array.from(captures.matchAll(/^ +pattern: +\d+, capture: +\d+ - (\S+), start: \((\d+), (\d+)\), end: \((\d+), (\d+)\), text:/gm),
        ([, role, startRow, startColumn, endRow, endColumn]) => [
            role,
            lineStarts[startRow] + Number(startColumn),
            lineStarts[endRow] + Number(endColumn),
        ]);
}

function namedRange(source, role, spelling, from = 0) {
    const start = source.indexOf(spelling, from);
    assert.notEqual(start, -1, `Fixture is missing ${spelling}`);
    return [role, start, start + Buffer.byteLength(spelling)];
}

test("MON operators and comments exclude surrounding trivia", (t) => {
    const text = 'λ²\u00a0= 1,\r\nitems = ["🦋" --comment\r\n = 2],\rnext\u0085=\n3';
    const captures = captureRanges(parserFixture(t, "mon"), text)
        .filter(([role]) => role === "operator" || role === "comment");
    assert.deepEqual(captures, [
        ["operator", 6, 7],
        ["operator", 18, 19],
        ["comment", 28, 37],
        ["operator", 40, 41],
        ["operator", 52, 53],
    ]);
});

test("numeric and quoted literal captures use original UTF-8 ranges", (t) => {
    const cases = [
        ["moth", "letter = '🦋'\r\nlabel = \"é\\n\"\rvalue = -2.5e+3", [
            ["character", "'🦋'"],
            ["string.escape", "\\n"],
            ["number.float", "-2.5e+3"],
        ]],
        ["mon", 'value = -42,\r\ntext = "one\r\ntwo\rthree\\u{1F98B}\\t"', [
            ["number", "-42"],
            ["string", '"one\r\ntwo\rthree\\u{1F98B}\\t"'],
            ["string.escape", "\\u{1F98B}"],
            ["string.escape", "\\t"],
        ]],
    ];
    for (const [language, text, expected] of cases) {
        const source = Buffer.from(text);
        const roles = new Set(expected.map(([role]) => role));
        const captures = captureRanges(parserFixture(t, language), text).filter(([role]) => roles.has(role));
        assert.deepEqual(captures, expected.map(([role, spelling]) => namedRange(source, role, spelling)), language);
    }
});

test("recovery does not highlight an unquoted escape as string syntax", (t) => {
    const captures = captureRanges(parserFixture(t, "mon"), String.raw`bad = [\n, \u{41}, true], next = false`, 1);
    assert.deepEqual(captures.filter(([role]) => role === "string.escape"), []);
    assert.ok(captures.some(([role, start, end]) => role === "property" && start === 26 && end === 30));
});

test("MON field labels, qualifiers and variants have separate syntax roles", (t) => {
    const text = "μέγεθος = Size(width = 1280), previous = Window::Opened, state = ::Ready, widget = Widget::Progress\u00a0(value = 0.4)";
    const source = Buffer.from(text);
    const roles = new Set(["property", "type", "constructor", "constant.enum", "variable", "function.call"]);
    const expected = [
        ["property", "μέγεθος"],
        ["constructor", "Size"],
        ["property", "width"],
        ["property", "previous"],
        ["type", "Window"],
        ["constant.enum", "Opened"],
        ["property", "state"],
        ["constant.enum", "Ready"],
        ["property", "widget"],
        ["type", "Widget"],
        ["constructor", "Progress"],
        ["property", "value"],
    ];
    const captures = captureRanges(parserFixture(t, "mon"), text);
    assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling]) => namedRange(source, role, spelling)));
    const delimiters = captures.filter(([role]) => role.startsWith("punctuation."));
    assert.deepEqual(delimiters, Array.from(text.matchAll(/::|[,()]/g), ({ 0: spelling, index }) => {
        const start = Buffer.byteLength(text.slice(0, index));
        return [spelling === "(" || spelling === ")" ? "punctuation.bracket" : "punctuation.delimiter", start, start + spelling.length];
    }));
});

test("Moth binding names and type annotations use original UTF-8 ranges", (t) => {
    const text = "échelle I32 = 1\r\nétape Étape = échelle\nversion #= 2";
    const source = Buffer.from(text);
    const roles = new Set(["variable", "type.builtin", "type", "constant"]);
    const expected = [
        ["variable", "échelle"],
        ["type.builtin", "I32"],
        ["variable", "étape"],
        ["type", "Étape"],
        ["variable", "version"],
        ["constant", "version"],
    ];
    const captures = captureRanges(parserFixture(t, "moth"), text);
    assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling]) => namedRange(source, role, spelling)));
});

test("Moth and MTF queries capture the named note directive, not an anonymous token", (t) => {
    const noteBody = "discard [$raw:secret] tail";
    const body = `avant é[$note:${noteBody}][$raw:après]`;
    const roles = new Set(["string", "keyword.directive", "comment"]);

    for (const [language, text] of [["moth", `message = [:${body}]`], ["mtf", body]]) {
        const fixture = parserFixture(t, language);
        const source = Buffer.from(text);
        const comment = namedRange(source, "comment", noteBody);
        const captures = captureRanges(fixture, text);
        assert.deepEqual(captures.filter(([role]) => roles.has(role)), [
            namedRange(source, "string", "avant é"),
            namedRange(source, "keyword.directive", "$note"),
            comment,
            namedRange(source, "comment", "$raw:secret"),
            namedRange(source, "keyword.directive", "$raw", comment[2]),
            namedRange(source, "string", "après"),
        ], language);

        // The shipped query above matches (note_directive); its spelling alone is not a node type.
        const invalidQueryPath = `${fixture.sourcePath}.scm`;
        writeFileSync(invalidQueryPath, '"$note" @keyword.directive\n');
        const invalid = fixture.run("query", "--captures", invalidQueryPath, fixture.sourcePath);
        assert.ok(invalid.status > 0, `${language}: ${invalid.stdout}${invalid.stderr}`);
        assert.match(invalid.stderr, /Invalid node type[^\n]*\$note/);
    }
});

test("shared source captures distinguish calls, operators, named arguments and paths", (t) => {
    const expression = 'panel.badge(1\u00a0+\u00a02, icon = @docs/"my file.md", label = @web/forms title)';
    const roles = new Set(["function.call", "module", "operator", "property", "string.special.path", "variable.member"]);
    const cases = [
        ["moth", `café #= ${expression}`, [["operator", "#="]]],
        ["mtf", `café @docs/other.svg [${expression}]`, []],
    ];
    for (const [language, text, leading] of cases) {
        const source = Buffer.from(text);
        const expected = [
            ...leading,
            ["variable.member", "badge"],
            ["function.call", "badge"],
            ["operator", "+"],
            ["property", "icon"],
            ["operator", "="],
            ["string.special.path", '@docs/"my file.md"'],
            ["property", "label"],
            ["operator", "="],
            ["module", "@web/forms"],
        ];
        const captures = captureRanges(parserFixture(t, language), text);
        let searchStart = 0;
        assert.deepEqual(captures.filter(([role]) => roles.has(role)), expected.map(([role, spelling]) => {
            const range = namedRange(source, role, spelling, searchStart);
            searchStart = range[1];
            return range;
        }), language);
    }
});

test("comparison operators capture the words and leave line comments separate", (t) => {
    const text = "result = entrée is -- comment\r\nnot sortie\r\nif maybe is |valeur| {}";
    const source = Buffer.from(text);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text)
        .filter(([role]) => role === "operator" || role === "comment"), [
        namedRange(source, "operator", "="),
        namedRange(source, "operator", "is"),
        namedRange(source, "comment", "-- comment"),
        namedRange(source, "operator", "not"),
        namedRange(source, "operator", "is", source.indexOf("if maybe")),
    ]);
});

test("zero-argument signatures and Never contracts highlight their punctuation", (t) => {
    const text = "arrêt || -> ! {}";
    const source = Buffer.from(text);
    assert.deepEqual(captureRanges(parserFixture(t, "moth"), text)
        .filter(([role]) => role === "operator" || role === "punctuation.bracket" || role === "type.builtin"), [
        namedRange(source, "punctuation.bracket", "||"),
        namedRange(source, "operator", "->"),
        namedRange(source, "operator", "!"),
        namedRange(source, "punctuation.bracket", "{"),
        namedRange(source, "punctuation.bracket", "}"),
    ]);
});
