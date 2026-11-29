const assert = require("node:assert/strict");
const test = require("node:test");
const { parserFixture } = require("./tree-sitter.cjs");

test("external tokens agree across native and Wasm after edits", (t) => {
    const fixture = parserFixture(t, "mon");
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
        assert.match(fresh, /\(map_entry\b/);
        assert.equal(parse(true, status), fresh);
        fixture.write(original);
        assert.equal(parse(false, status, edits), fresh);
        assert.equal(parse(true, status, edits), fresh);
    }
});
