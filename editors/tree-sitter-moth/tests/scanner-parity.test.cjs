const assert = require("node:assert/strict");
const test = require("node:test");
const { parserFixture } = require("./tree-sitter.cjs");

test("MON separators and character quotes agree across native and Wasm after edits", (t) => {
    const original = Buffer.from(`λ²\u00a0= 1,\r\nwide =\u20001,\r\nletter = 'x',\r\nitems = ["🦋" --comment\r\n = 2],\r\nevent = Window::Resized\u00a0(1280)`);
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

test("Moth code boundaries agree across native and Wasm after edits", (t) => {
    const original = Buffer.from(
        'snapshot #= 1\u2000+\u20002\r\nvalue = @child/forms\tbutton("🦋")\r' +
        'loop items by -2 |item| { show(item) }\r\nlast = [:keep]\r\n' +
        '$doc\u00a0("Hello")\r\ndocumented = true\r\nfallback = source +\r\namount',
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
    const original = Buffer.from("arrêt |value I32 , step I32| -> String , I32 {}\r\n" +
        "COMPARE must {\r\n    reset |~This|\r\n    mirror |This| -> This\r\n}\r\nhealthy = true");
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

test("compound writes and line-leading comparisons replay across runtimes", (t) => {
    const original = Buffer.from("ajuster |compte ~I32, actif Bool| -> Bool {\r\n" +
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

test("match arm recovery preserves the next guard and root sibling across runtimes", (t) => {
    const original = Buffer.from("describe |event Event| -> String {\r\n" +
        "    return if event is {\r\n        case Event::Opened: then \"open\"\r\n" +
        "        case Received(message as text) if text is [:🦋: [title]]: then text\r\n" +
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

test("MTF formatter mode edits agree with fresh native and Wasm trees", (t) => {
    const original = Buffer.from(
        'café [banner, $code: [$note: [old 🦋]]] \r\n[$html:<b>[title]</b>]\r\n' +
        '[$in\r\ntrue_name:ok][$in trueé:ok][$slot="Fallback"]',
    );
    const formatter = original.indexOf("$code") + 1;
    const operand = formatter + "code".length;
    const targetSuffix = original.indexOf("true_name") + "true".length;
    const unicodeSuffix = original.indexOf("trueé") + "true".length;
    const bareAssign = original.indexOf('="Fallback"');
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
        [bareAssign, 0, "\r\n", 1],
        [bareAssign, 2, "", 0],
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

function assertReplay(fixture, original, steps, survivingNode) {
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
    assert.equal(parse(true, 0), parse(false, 0));

    const edits = [];
    let snapshot = original;
    for (const [offset, remove, insert, status] of steps) {
        edits.push(`${offset} ${remove} ${insert}`);
        snapshot = Buffer.concat([snapshot.subarray(0, offset), Buffer.from(insert), snapshot.subarray(offset + remove)]);
        fixture.write(snapshot);
        const fresh = parse(false, status);
        assert.match(fresh, survivingNode);
        assert.equal(parse(true, status), fresh);
        fixture.write(original);
        assert.equal(parse(false, status, edits), fresh);
        assert.equal(parse(true, status, edits), fresh);
    }
}
