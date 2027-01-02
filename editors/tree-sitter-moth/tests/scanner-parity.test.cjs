const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const test = require("node:test");
const { parserFixture } = require("./tree-sitter.cjs");

test("MON separators and character quotes agree across native and Wasm after edits", (t) => {
    const original = Buffer.from(`λ²\u00a0= 1,\r\nwide =\u20001,\r\nletter = 'x',\r\nitems = ["🦋" --comment\r\n -> 2],\r\nevent = Window::Resized\u00a0(1280)`);
    const horizontalGap = original.indexOf("\u00a0");
    const afterEquals = original.indexOf("= 1") + 1;
    const character = original.indexOf("'x'") + 1;
    const commentLineFeed = original.indexOf(10, original.indexOf("--comment"));
    const separator = original.indexOf("::");
    const payloadGap = original.indexOf("\u00a0", separator);
    const steps = [
        [afterEquals, 1, "", 1],
        [afterEquals, 0, " ", 0],
        [character, 1, "\\t", 0],
        [character, 2, "x", 0],
        [commentLineFeed, 1, "", 0],
        [commentLineFeed, 0, "\n", 0],
        [horizontalGap, 2, "\r\n", 1],
        [horizontalGap, 2, "\u00a0", 0],
        [separator, 0, " ", 1],
        [separator, 1, "", 0],
        [payloadGap, 2, "\r\n", 1],
        [payloadGap, 2, "\u00a0", 0],
        // Changing only the last byte of a lookahead scalar must invalidate `=`.
        [original.indexOf("\u2000") + 2, 1, "x", 1],
    ];
    assertReplay(parserFixture(t, "mon"), original, steps, /\(map_entry\b/);
});

test("map arrows relex whitespace, comments and punctuation across native and Wasm", (t) => {
    for (const [language, prefix, suffix] of [
        ["moth", "scores = ", "\nkeep = [->]"],
        ["mtf", "", "\n[->]"],
        ["mon", "scores = ", ",\nkeep = [->]"],
    ]) {
        const original = Buffer.from(`${prefix}[-1\n->\u2000-2]${suffix}`);
        const arrow = original.indexOf("->");
        const entry = /\(map_entry\b/;
        assertReplay(parserFixture(t, language), original, [
            [arrow, 0, " ", 0, entry],
            [arrow - 1, 2, "", 1],
            [arrow - 1, 0, "\n", 0, entry],
            [arrow + 1, 0, " ", 1],
            [arrow + 1, 1, "", 0, entry],
            // The last byte of the following scalar is part of arrow lookahead.
            [arrow + 4, 1, "x", 1],
            [arrow + 2, 3, "\u2000", 0, entry],
            [arrow + 2, 3, "-- note\n", 1],
            [arrow + 2, 0, " ", 0, entry],
            [arrow, 2, "=", 1],
            [arrow, 1, "->", 0, entry],
        ], language === "mon" ? /\(map\b/ : /\(construction\b/);
    }
});

test("Moth code boundaries agree across native and Wasm after edits", (t) => {
    const original = Buffer.from(
        'snapshot #= 1\u2000+\u20002\r\nvalue = @child/forms\tbutton("🦋")\r' +
        'loop items by -2 |item| { show(item) }\r\nlast = [:keep]\r\n' +
        'listed = [$code\u00a0("moth"): x]\r\nfallback = source +\r\namount',
    );
    const afterPlus = original.indexOf("+") + 1;
    const selection = original.indexOf("\t");
    const block = original.indexOf(" {");
    const docGap = original.indexOf("\u00a0");
    const operandEnd = original.length;
    assertReplay(parserFixture(t, "moth"), original, [
        [afterPlus + 2, 1, "x", 1],
        [afterPlus, 3, "\u2000", 0],
        [selection, 1, "\r", 1],
        [selection, 1, "\t", 0],
        [block, 1, "\r", 1],
        [block, 1, " ", 0],
        [docGap, 2, "", 1],
        [docGap, 0, "\u00a0", 0],
        [operandEnd, 0, " = 3", 1],
        [operandEnd, 4, "", 0],
    ], /\(template_text\b/);
});

test("declaration delimiter and trait receiver boundaries survive native and Wasm edits", (t) => {
    const original = Buffer.from("arrêt { value I32 , step I32 -> String , I32 : }\r\n" +
        "COMPARE = {\r\n    reset {~This},\r\n    mirror {This -> This},\r\n}\r\nhealthy = true");
    const parameterGap = original.indexOf(" ,");
    const returnGap = original.indexOf(" ,", parameterGap + 1);
    const receiver = original.indexOf("~This") + 1;
    assertReplay(parserFixture(t, "moth"), original, [
        [returnGap, 1, "\r\n", 1],
        [returnGap, 2, " ", 0],
        [parameterGap, 1, "\r\n\r\n", 0],
        [parameterGap, 4, "\u00a0", 0],
        [parameterGap, 2, " ", 0],
        [receiver, 1, "t", 1],
        [receiver, 1, "T", 0],
    ], /\(trait_requirement\b[^]*\(binding\b/);
});

test("misplaced documentation tracks later closers across runtimes", (t) => {
    const original = Buffer.from("y = f(\n    --[note]\n    1)\nz = 1\n");
    const start = original.indexOf("y = ") + 4;
    assertReplay(parserFixture(t, "moth"), original, [
        // An enclosing head turns the same bytes into a comment, decided by a distant bracket.
        [start, 0, "[", 1],
        [original.indexOf("1)") + 3, 0, "]", 0, /\(comment \[1, 4\]/],
        [original.indexOf("1)") + 3, 1, "", 1],
        [start, 1, "", 0, /\(invalid_documentation_comment \[1, 4\] - \[1, 12\]\)/],
    ], /\(call\b/);
});

test("comment and documentation edits replay across runtimes", (t) => {
    const original = Buffer.from("run {:\r\n    --[: note]\r\n    first = 1\r\n}\r\n" +
        "head = [a -- é: \"x] \r\nlast = [:keep]");
    const line = original.indexOf("\r\n    --[");
    const marker = original.indexOf("--[");
    const closer = original.indexOf("] \r\n");
    const dashes = original.indexOf("-- é");
    assertReplay(parserFixture(t, "moth"), original, [
        // The same bytes are documentation on their own line and a comment beside the opener.
        [line, 2, "", 0, /\(comment \[0, 10\] - \[0, 20\]\)/],
        [line, 0, "\r\n", 0, /\(documentation_comment \[1, 4\] - \[1, 14\]/],
        [marker + 2, 0, " ", 0, /\(comment \[1, 4\] - \[1, 15\]\)/],
        [marker + 2, 1, "", 0, /\(documentation_comment \[1, 4\] - \[1, 14\]/],
        // Opening a bracket in a head comment moves the head's closer.
        [closer, 0, "[", 1],
        [closer, 1, "", 0, /\(comment \[4, 10\]/],
        [dashes, 2, "+", 0],
        [dashes, 1, "--", 0, /\(comment \[4, 10\]/],
    ], /\(template_text\b/);
});

test("compound writes and line-leading comparisons replay across runtimes", (t) => {
    const original = Buffer.from("ajuster { compte ~I32, actif Bool -> Bool :\r\n" +
        "    ~compte //=\u00a02\r\n    return actif\r\n\r\n    -- compare the result\r\n" +
        "        is true\r\n}\r\nindependent = [:keep 🦋]");
    const beforeOperator = original.indexOf(" //=");
    const afterOperator = beforeOperator + Buffer.byteLength(" //=");
    const comparison = original.indexOf("is true");
    assertReplay(parserFixture(t, "moth"), original, [
        [beforeOperator, 1, "", 1],
        [beforeOperator, 0, " ", 0],
        [afterOperator, 2, "", 1],
        [afterOperator, 0, "\u00a0", 0],
        [comparison, 2, "island", 1],
        [comparison, 6, "is", 0],
        [comparison, 7, "island = true", 0],
        [comparison, 13, "is true", 0],
    ], /\(binding\b[^]*\(template_text\b/);
});

test("line-leading additive edits preserve the next binding and case arm across runtimes", (t) => {
    const original = Buffer.from("value = 1\r\n + 2\r\nhealthy = true\r\nrun {:\r\n" +
        "    if value {\r\n        case 1: total = 1\r\n            + 2\r\n" +
        "        case 2: done()\r\n    }\r\n}\r\nindependent = [:keep]");
    const operator = original.indexOf("+");
    const gap = operator + 1;
    const armOperator = original.indexOf("+", gap);
    assertReplay(parserFixture(t, "moth"), original, [
        [gap, 1, "", 1],
        [gap, 0, " ", 0, /operator: \(symbolic_operator \[1, 1\] - \[1, 2\]\)/],
        [gap + 1, 1, "", 1],
        [gap + 1, 0, "2", 0],
        [operator, 1, "*", 1],
        [operator, 1, "+", 0],
        [armOperator, 1, "-", 0, /operator: \(symbolic_operator \[6, 12\] - \[6, 13\]\)/],
    ], /\n  \(binding \[2, 0\][^]*\n      arm: \(match_arm \[7, 8\][^]*\n  \(binding \[10, 0\]/);
});

test("editing the final byte of rejected additive spacing reparses the statement break", (t) => {
    const prefix = Buffer.from("value = 1\n+\u200B");
    // CLI edit text must be UTF-8. Delete U+200B's last byte to expose the
    // following raw byte and leave U+2000 (E2 80 80) instead.
    const original = Buffer.concat([prefix, Buffer.from([0x80]), Buffer.from("2\nhealthy = true")]);
    assertReplay(parserFixture(t, "moth"), original, [
        [prefix.length - 1, 1, "", 0, /operator: \(symbolic_operator \[1, 0\] - \[1, 1\]\)/],
    ], /\n  \(binding \[2, 0\]/, 1);
});

test("editing the second backslash of a Char preserves the next case arm across runtimes", (t) => {
    const source = readFileSync(join(__dirname, "../../tests/fixtures/character-arms.moth"));
    const secondSlash = source.indexOf(String.raw`'\\'`) + 2;
    assertReplay(parserFixture(t, "moth"), source, [
        [secondSlash, 1, "", 1],
        [secondSlash, 0, "\\", 0],
    ], /arm: \(match_arm \[6, 8\][^]*\n  \(binding \[15, 0\]/);
});

test("match arm recovery preserves the next guard and root sibling across runtimes", (t) => {
    const original = Buffer.from("describe { event Event -> String :\r\n" +
        "    return if event {\r\n        case Event::Opened: then \"open\"\r\n" +
        "        case Received |message as text| if text is [:🦋: [title]]: then text\r\n" +
        "        else: then \"other\"\r\n    }\r\n}\r\nindependent = [:keep]");
    const variant = original.indexOf("Opened:");
    const armColon = variant + Buffer.byteLength("Opened");
    const templateColon = original.indexOf(": [title]");
    assertReplay(parserFixture(t, "moth"), original, [
        [armColon, 1, "", 1],
        [armColon, 0, ":", 0],
        [templateColon, 1, "", 0],
        [templateColon, 0, ":", 0],
        [variant, 6, "if", 1],
        [variant, 2, "trueé", 0],
        [variant, Buffer.byteLength("trueé"), "Opened", 0],
    ], /\(binary_expression\b[^]*\(template_text \[3, [^\]]+\][^]*\(binding \[7, 0\]/);
});

test("facade selections relex reserved prefixes and line boundaries after edits", (t) => {
    const original = Buffer.from("$export\r\nCounter.count, Counter.returné -- public\r\nkeep = true");
    const suffix = original.indexOf("é");
    const method = original.indexOf("return");
    const selection = /\(receiver_method_selection_list\b/;
    assertReplay(parserFixture(t, "moth"), original, [
        [suffix, 2, "", 1],
        [suffix, 0, "é", 0, selection],
        [method, 0, "\n", 1],
        [method, 1, "", 0, selection],
    ], /\(binding\b/);
});

test("annotation stacks replay across comment, blank and horizontal boundaries", (t) => {
    const original = Buffer.from("$fast_math $export @forms\r\n-- keep this comment\r\n" +
        'headline #= "OK"\r\nindependent = [:keep]');
    const comment = original.indexOf("-- keep");
    const target = original.indexOf("headline");
    const stackGap = original.indexOf(" $export");
    const detached = /\(invalid_source_annotations\b[^]*\n  \(binding \[3, 0\]/;
    assertReplay(parserFixture(t, "moth"), original, [
        [target, 0, "\r\n", 0, detached],
        [target, 2, "", 0],
        [comment, 0, "\u00a0\r\n", 0, detached],
        [comment, Buffer.byteLength("\u00a0\r\n"), "", 0],
        [stackGap, 1, "", 1],
        [stackGap, 0, " ", 0],
    ], /\n  \(binding\b[^]*\(template_text\b/);
});

test("dangling source directives cannot adopt the next branch during an edit", (t) => {
    const complete = "\r\n    work()";
    const original = Buffer.from("run {:\r\n  if ready {\r\n    $fast_math" + complete +
        "\r\n  else:\r\n    fallback()\r\n  }\r\n}\r\nindependent = true");
    const target = original.indexOf(complete);
    assertReplay(parserFixture(t, "moth"), original, [
        [target, Buffer.byteLength(complete), "", 0,
            /\(invalid_source_annotations \[2, 4\][^]*alternative: \(else_clause \[3, 2\]/],
        [target, 0, complete, 0],
    ], /alternative: \(else_clause\b[^]*\n  \(binding\b/);
});

test("source-structure directive attachment survives native and Wasm edits", (t) => {
    const source = readFileSync(join(__dirname, "../../tests/fixtures/source-structure.moth"), "utf8");
    const original = Buffer.from(source.replaceAll("\n", "\r\n"));
    const blank = original.indexOf("\r\nshow_card {") + 2;
    assert.ok(blank > 1);
    assertReplay(parserFixture(t, "moth"), original, [
        [blank, 0, "\r\n", 0, /\(invalid_source_annotations\b[^]*\(function_definition\b/],
        [blank, 2, "", 0, /\(export_directive\b[^]*target: \(function_definition\b/],
    ], /\n  \(binding \[[^\n]+\n    name: \(identifier [^\n]+\n    value: \(boolean [^\n]+\)\)\n  \(dependency_clause\b/);
});

test("a dangling directive retains its marker at EOF across runtimes", (t) => {
    const complete = "\r\nvalue = true";
    const original = Buffer.from("independent = true\r\n$fast_math" + complete);
    const target = original.indexOf(complete);
    assertReplay(parserFixture(t, "moth"), original, [
        [target, complete.length, "", 0,
            /\(invalid_source_annotations \[1, 0\][^]*\(fast_math_directive \[1, 0\]/],
        [target, 0, complete, 0],
    ], /\n  \(binding \[0, 0\]/);
});

test("dependency lookahead cannot steal a following binding across a CRLF", (t) => {
    const original = Buffer.from("@core/math sin,\r\n-- select π\r\ncos\r\n" +
        "@vendor/entrée.js as drawing\r\nindependent = drawing.value");
    const selection = original.indexOf("cos\r\n") + Buffer.byteLength("cos");
    const alias = original.indexOf(" drawing\r\n");
    assertReplay(parserFixture(t, "moth"), original, [
        [selection, 0, " = 2", 1],
        [selection, 4, "", 0],
        [selection, 0, ", tangent = 2", 1, /\n  \(multi_binding \[2, 0\]/],
        [selection, Buffer.byteLength(", tangent = 2"), "", 0],
        [selection, 0, ",\r\ntangent = 2", 1, /\n  \(multi_binding \[2, 0\]/],
        [selection, Buffer.byteLength(",\r\ntangent = 2"), "", 0],
        [alias, 8, "", 1],
        [alias, 0, " drawing", 0],
    ], /\n  \(binding \[[45], 0\][^]*\(member\b/);
});

test("MTF formatter mode edits agree with fresh native and Wasm trees", (t) => {
    const original = Buffer.from(
        'café [banner, $code: [-- [old 🦋]]] \r\n[$html:<b>[title]</b>]\r\n' +
        '[in\r\ntrue_name:ok][in trueé:ok][from="Fallback"]',
    );
    const formatter = original.indexOf("$code") + 1;
    const operand = formatter + "code".length;
    const targetSuffix = original.indexOf("true_name") + "true".length;
    const unicodeSuffix = original.indexOf("trueé") + "true".length;
    const slotDefault = original.indexOf('="Fallback"');
    assertReplay(parserFixture(t, "mtf"), original, [
        [formatter, 4, "html", 0],
        [formatter, 4, "code", 0],
        [operand, 0, ' ("moth")', 0],
        [operand, 1, "", 1],
        [operand, 8, "", 0],
        [targetSuffix, 5, "", 1],
        [targetSuffix, 0, "_name", 0],
        [unicodeSuffix, 2, "—", 1],
        [unicodeSuffix, 3, "é", 0],
        [slotDefault, 0, " 0", 1],
        [slotDefault, 2, "", 0],
    ], /\(template_text\b/);
});

test("Markdown anchor and reference edits agree with fresh native and Wasm trees", (t) => {
    const original = Buffer.from("## Café🦋 @#intro\r\n`before [] after`\r\n@/route\r\n (Label)\r\n\r\n@/other (Title\n1)\u2000 tail");
    const anchor = original.indexOf("[]") + 1;
    const closer = original.indexOf("`\r\n");
    const lineBreak = original.indexOf("\r\n", original.indexOf("@/route"));
    const label = original.indexOf(")");
    const unicodeSeparator = original.indexOf("\u2000");
    assertReplay(parserFixture(t, "moth-markdown"), original, [
        [anchor, 1, "", 0],
        [anchor, 0, "]", 0],
        [closer, 1, "", 0],
        [closer, 0, "`", 0],
        [label, 1, "", 0],
        [label, 0, ")", 0],
        [lineBreak, 0, "\r\n", 0],
        [lineBreak, 2, "", 0],
        // Delete just the last UTF-8 byte that changed the speculative list marker.
        [unicodeSeparator + 2, 1, "", 0],
        [unicodeSeparator, 2, "\u2000", 0],
    ], /\(heading\b/);
});

function assertReplay(fixture, original, steps, survivingNode, initialStatus = 0) {
    const parse = (wasm, expectedStatus, edits = []) => {
        const args = wasm ? ["--wasm"] : [];
        args.push(fixture.sourcePath);
        if (edits.length) args.push("--edits", ...edits);
        const result = fixture.run("parse", ...args);
        assert.equal(result.status, expectedStatus, result.stdout + result.stderr);
        // On failure the CLI appends a path/timing summary after the tree.
        return result.stdout.split(`\n${fixture.sourcePath}\t`, 1)[0].trimEnd();
    };

    fixture.write(original);
    assert.equal(parse(true, initialStatus), parse(false, initialStatus));

    const edits = [];
    let snapshot = original;
    for (const [offset, remove, insert, status, expectedTree] of steps) {
        edits.push(`${offset} ${remove} ${insert}`);
        snapshot = Buffer.concat([snapshot.subarray(0, offset), Buffer.from(insert), snapshot.subarray(offset + remove)]);
        fixture.write(snapshot);
        const fresh = parse(false, status);
        assert.match(fresh, survivingNode);
        if (expectedTree) assert.match(fresh, expectedTree);
        assert.equal(parse(true, status), fresh);
        fixture.write(original);
        assert.equal(parse(false, status, edits), fresh);
        assert.equal(parse(true, status, edits), fresh);
    }
}
