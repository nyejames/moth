const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { Language, Parser, Query } = require("web-tree-sitter");
const registry = require("../runtime/registry.json");
const { GuestSession, guestUnits } = require("../runtime/guests.cjs");
const { nativeProbe } = require("./native-range.cjs");
const { parserFixture, queriedByteRanges } = require("./tree-sitter.cjs");

const workspace = path.resolve(__dirname, "..");
const build = path.join(workspace, "build");
const fixtures = path.join(workspace, "../tests/fixtures");
const revision = "da6fe9beb4f7f67beb75914ca8e0d48ae48d6406"; // Tree-sitter v0.25.10, same as tree-sitter-cli.
const archiveDigest = "d7ccf512347cac69a151ff174140ae6563ea01c6424b62dd963c977cfa8a0992";
const extension = process.platform === "darwin" ? "dylib" : process.platform === "win32" ? "dll" : "so";

// This expectation is independent of the registry. Keep the pinned compiler's
// alias spellings and one consumer-visible capture per guest family here.
const listingCases = {
    moth: [["moth"], "42", "number", "(number) @number"],
    html: [["html"], "[literal]", "string", "(attribute_value) @string"],
    markdown: [["md", "markdown"], "Guest heading", "text.title", "(atx_heading heading_content: (inline) @text.title)"],
    toml: [["toml"], "enabled", "property"],
    json: [["json"], "42", "number", "(number) @number"],
    yaml: [["yaml", "yml"], "42", "number", "(integer_scalar) @number"],
    css: [["css"], "padding", "property", "(property_name) @property"],
    c: [["c"], "42", "number", "(number_literal) @number"],
    sql: [["sql"], "SELECT", "keyword", "(keyword_select) @keyword"],
    javascript: [["js", "javascript"], "42", "number", "(number) @number"],
    typescript: [["ts", "typescript"], "number", "type.builtin", "(predefined_type) @type.builtin"],
    python: [["py", "python"], "42", "number", "(integer) @number"],
    rust: [["rs", "rust"], "42", "constant.builtin", "(integer_literal) @constant.builtin"],
    bash: [["bash", "sh", "shell"], "printf", "function", "(command_name) @function"],
};
const mixedQueries = {
    html: "(tag_name) @tag (attribute_name) @attribute (attribute_value) @string",
    css: "(class_name) @property (property_name) @property (integer_value) @number (unit) @type",
    "moth-markdown": "(section_id) @label (link_target) @markup.link.url (link_label) @markup.link.label",
};

async function runtimeSource(t) {
    const cache = path.join(build, "test-core");
    const archive = path.join(cache, `${revision}.tar.gz`);
    mkdirSync(cache, { recursive: true });
    const bytes = existsSync(archive) ? readFileSync(archive) : await (async () => {
        const url = `https://codeload.github.com/tree-sitter/tree-sitter/tar.gz/${revision}`;
        const response = await fetch(url, { signal: AbortSignal.timeout(30_000) });
        if (!response.ok) throw new Error(`Cannot fetch pinned native test runtime (${response.status}): ${url}`);
        return Buffer.from(await response.arrayBuffer());
    })();
    assert.equal(createHash("sha256").update(bytes).digest("hex"), archiveDigest,
        `Pinned Tree-sitter test archive failed verification: ${archive}`);
    const source = mkdtempSync(path.join(tmpdir(), "moth-native-core-"));
    t.after(() => rmSync(source, { recursive: true, force: true }));
    if (!existsSync(archive)) {
        // The cache and the operating system's scratch directory can be on
        // different volumes. Publish atomically within the cache directory.
        const download = mkdtempSync(path.join(cache, ".download-"));
        try {
            const pending = path.join(download, "source.tar.gz");
            writeFileSync(pending, bytes);
            renameSync(pending, archive);
        } finally { rmSync(download, { recursive: true, force: true }); }
    }
    execFileSync("tar", ["-xzf", "-", "--strip-components=1", "-C", source,
        `tree-sitter-${revision}/lib/src`, `tree-sitter-${revision}/lib/include`], { input: bytes });
    return source;
}

function trackTrees(id, parser, counts) {
    const parse = parser.parse.bind(parser);
    parser.parse = (source, old, options) => {
        if (id === registry.markdown.companion) counts.inlineParses++;
        else if (options?.includedRanges) counts.guestParses++;
        else counts.rootParses++;
        counts.observeParse?.(id, options?.includedRanges);
        if (old) counts.reused.set(id, (counts.reused.get(id) ?? 0) + 1);
        const tree = parse(source, old, options);
        assert.ok(tree, "runtime parse did not produce a tree");
        counts.live.add(tree);
        const dispose = tree.delete.bind(tree);
        tree.delete = () => {
            assert.ok(counts.live.delete(tree), "guest tree was deleted twice");
            dispose();
        };
        return tree;
    };
    return parser;
}

async function loadAssets(t, counts) {
    await Parser.init();
    const assets = new Map();
    for (const [id, asset] of Object.entries(registry)) {
        if (!asset.symbol) continue;
        const module = path.join(build, `wasm/tree-sitter-${id}.wasm`);
        const native = path.join(build, `native/tree-sitter-${id}.${extension}`);
        const queryPath = path.join(build, `queries/${id}.scm`);
        for (const file of [module, native, queryPath]) {
            assert.ok(existsSync(file), `Missing ${file}. Run npm run build:native and npm run build:wasm in editors/tree-sitter-moth.`);
        }
        const language = await Language.load(module);
        assert.equal(language.abiVersion, asset.abi, id);
        const parser = trackTrees(id, new Parser().setLanguage(language), counts);
        t.after(() => parser.delete());
        const query = new Query(language, readFileSync(queryPath, "utf8"));
        const captures = query.captures.bind(query);
        query.captures = (root, options) => {
            counts.captureQueries++;
            return captures(root, options);
        };
        t.after(() => query.delete());
        assets.set(id, { parser, query, native, language });
    }
    return assets;
}

function bytesAt(source, index) {
    return Buffer.byteLength(source.slice(0, index));
}

function byteRanges(source, ranges) {
    return ranges.map(({ startIndex, endIndex }) => ({ start: bytesAt(source, startIndex), end: bytesAt(source, endIndex) }));
}

function compareRanges(a, b) {
    return a.start - b.start || a.end - b.end || a.name.localeCompare(b.name);
}

function byteCaptures(query, root, source) {
    return query.captures(root).map(({ name, node }) => ({
        name, start: bytesAt(source, node.startIndex), end: bytesAt(source, node.endIndex),
    }));
}

function clipCaptures(captures, ranges) {
    return captures.flatMap(({ name, start, end }) => ranges.flatMap((range) => {
        const first = Math.max(start, range.start);
        const last = Math.min(end, range.end);
        return first < last ? [{ name, start: first, end: last }] : [];
    })).sort(compareRanges);
}

function assertNative(probe, assets, source, unit, queryText) {
    const { language: id, tree, includedRanges, contentRanges } = unit;
    const { native, language } = assets.get(id);
    const ranges = byteRanges(source, includedRanges);
    const authored = byteRanges(source, contentRanges);
    const actual = probe(native, registry[id].symbol, source, ranges, queryText);
    assert.equal(actual.abi, registry[id].abi, id);
    assert.equal(actual.tree, tree.rootNode.toString(), id);
    const query = new Query(language, queryText);
    try {
        const wasm = byteCaptures(query, tree.rootNode, source);
        const expected = clipCaptures(wasm, authored);
        assert.deepEqual(clipCaptures(actual.captures, authored), expected, id);
        return expected;
    } finally { query.delete(); }
}

function inBody(result, unit) {
    return result.captures.filter(({ body }) => body.equals(unit.body));
}

function relativeCaptures(result, unit) {
    return inBody(result, unit).map(({ name, range }) => [name,
        range.startIndex - unit.body.startIndex, range.endIndex - unit.body.startIndex]);
}

function concreteSnapshot(result) {
    return {
        units: result.units.map(({ body, tree, ...unit }) => ({ ...unit,
            body: [body.type, body.startIndex, body.endIndex], tree: tree?.rootNode.toString(),
        })),
        captures: result.captures.map(({ body, ...capture }) => ({ ...capture, owner: body.startIndex })),
        missing: result.missing,
    };
}

function point(source, index) {
    const prefix = source.slice(0, index);
    return { row: prefix.split("\n").length - 1, column: index - prefix.lastIndexOf("\n") - 1 };
}

function oneEdit(source, spelling, replacement) {
    const startIndex = source.indexOf(spelling);
    assert.notEqual(startIndex, -1, spelling);
    const oldEndIndex = startIndex + spelling.length;
    const newEndIndex = startIndex + replacement.length;
    const next = source.slice(0, startIndex) + replacement + source.slice(oldEndIndex);
    return [next, {
        startIndex, oldEndIndex, newEndIndex, startPosition: point(source, startIndex),
        oldEndPosition: point(source, oldEndIndex), newEndPosition: point(next, newEndIndex),
    }];
}

function measureUpdate(counts, session, root, source, edits) {
    const { guestParses, inlineParses, captureQueries } = counts;
    const start = performance.now();
    const units = [...guestUnits(root.rootNode)];
    const discovered = performance.now();
    const result = session.update(units, source, edits);
    return {
        result,
        work: [counts.guestParses - guestParses, counts.captureQueries - captureQueries,
            counts.inlineParses - inlineParses, units.filter(({ tree }) => tree).length],
        discoveryMs: discovered - start,
        updateMs: performance.now() - discovered,
    };
}

test("pinned parser inventory and mixed-range edits agree on actual native and Wasm trees", async (t) => {
    assert.ok(["darwin", "linux"].includes(process.platform), "The native guest parity gate needs macOS or Linux.");
    const counts = { live: new Set(), rootParses: 0, guestParses: 0, inlineParses: 0, captureQueries: 0, reused: new Map() };
    const assets = await loadAssets(t, counts);
    const probe = nativeProbe(t, await runtimeSource(t));
    const host = assets.get("mtf");
    await t.test("guest selection agrees with the shared formatter policy byte intervals", () => {
        // Neovim and Emacs check the same half-open UTF-8 intervals. Included
        // ranges retain parser markers, while content alone can carry colour.
        const cases = JSON.parse(readFileSync(path.join(fixtures, "formatter-policy.json"), "utf8"));
        for (const { name, language, file, source: authored, error, units } of cases) {
            const source = file ? readFileSync(path.join(fixtures, file), "utf8") : authored;
            const tree = assets.get(language).parser.parse(source);
            try {
                const root = tree.rootNode;
                const span = ({ startIndex, endIndex }) => [bytesAt(source, startIndex), bytesAt(source, endIndex)];
                assert.equal(root.hasError, error, name);
                assert.deepEqual([...guestUnits(root)].map(({ language, includedRanges, contentRanges }) => ({
                    language,
                    included: includedRanges.map(span),
                    content: contentRanges.map(span),
                })), units, name);
            } finally { tree.delete(); }
        }
    });

    await t.test("every literal alias selects a tested guest or explicit plain text", () => {
        const source = readFileSync(path.join(fixtures, "code-listings.mtf"), "utf8").replaceAll("\n", "\r\n");
        const root = host.parser.parse(source);
        const session = new GuestSession(assets);
        try {
            assert.equal(root.rootNode.hasError, false, root.rootNode.toString());
            const calls = [];
            counts.observeParse = (id, ranges) => calls.push({ id, ranges });
            let result;
            try {
                result = session.update([...guestUnits(root.rootNode)], source);
            } finally {
                delete counts.observeParse;
            }
            assert.deepEqual(result.missing, []);
            assert.equal(probe(host.native, registry.mtf.symbol, source).tree, root.rootNode.toString());
            const markdown = result.units.find(({ language }) => language === "markdown");
            const authored = (spelling) => {
                const startIndex = source.indexOf(spelling);
                assert.notEqual(startIndex, -1, spelling);
                assert.equal(source.indexOf(spelling, startIndex + spelling.length), -1, spelling);
                const endIndex = startIndex + spelling.length;
                return { startIndex, endIndex, startPosition: point(source, startIndex), endPosition: point(source, endIndex) };
            };
            const heading = authored("Guest heading");
            const firstLine = authored("café 🦋 first\r\n");
            const secondLine = authored("continued `inline` end.");
            const inline = authored("`inline`");
            const inlineId = registry.markdown.companion;
            const inlineAsset = assets.get(inlineId);
            assert.deepEqual(calls.filter(({ id }) => id === inlineId).map(({ ranges }) => ranges),
                [[heading], [firstLine, secondLine]]);
            assert.equal(source.slice(firstLine.endIndex, secondLine.startIndex), ">   ");
            assert.deepEqual(result.units.filter(({ language }) => language === "markdown"), [markdown]);
            assert.ok(result.units.every(({ language }) => language !== inlineId));
            for (const id of ["html", "javascript"]) {
                const [listing] = result.units.filter(({ language }) => language === id);
                assert.deepEqual(calls.filter((call) => call.id === id).map(({ ranges }) => ranges), [listing.includedRanges]);
                assert.ok(result.captures.filter(({ language }) => language === id).every(({ body }) => body.equals(listing.body)));
            }
            // The block query intentionally captures the whole fence, not its inner code span.
            const fence = authored("```js\r\nconst fenced = `not inline`;\r\n```\r\n");
            assert.deepEqual(inBody(result, markdown).filter(({ name }) => name === "text.literal")
                .map(({ range }) => range), [fence, inline]);
            const nativeInline = probe(inlineAsset.native, registry[inlineId].symbol, source,
                byteRanges(source, [firstLine, secondLine]), "(code_span) @text.literal");
            assert.equal(nativeInline.abi, registry[inlineId].abi);
            assert.deepEqual(nativeInline.captures, [{ name: "text.literal",
                start: bytesAt(source, inline.startIndex), end: bytesAt(source, inline.endIndex) }]);
            const html = result.units.find(({ language }) => language === "html");
            for (const [spelling, role, query] of [
                ["&amp;", "string.special", "(entity) @string.special"],
                ["café", "text", "(text) @text"],
            ]) {
                const from = source.indexOf(spelling);
                const to = from + spelling.length;
                assert.ok(inBody(result, html).some(({ name, range }) =>
                    name === role && range.startIndex === from && range.endIndex === to), spelling);
                assert.ok(assertNative(probe, assets, source, html, query).some(({ name, start, end }) =>
                    name === role && start === bytesAt(source, from) && end === bytesAt(source, to)), spelling);
            }
            for (const [id, [aliases, witness, role, query]] of Object.entries(listingCases)) {
                const [unit, duplicate] = result.units.filter((item) => item.language === id && item.body.type === "listing_body");
                assert.ok(unit?.tree && !duplicate, id);
                assert.deepEqual(registry[id].aliases.toSorted(), aliases.toSorted(), id);
                const expectedStart = source.indexOf(witness, unit.body.startIndex);
                const expectedEnd = expectedStart + witness.length;
                assert.ok(inBody(result, unit).some(({ name, range }) =>
                    name === role && range.startIndex === expectedStart && range.endIndex === expectedEnd), `${id}: ${role} ${witness}`);
                const expectedBytes = { name: role, start: bytesAt(source, expectedStart), end: bytesAt(source, expectedEnd) };
                const nativeQuery = query ?? readFileSync(path.join(build, "queries", `${id}.scm`), "utf8");
                assert.ok(assertNative(probe, assets, source, unit, nativeQuery).some(({ name, start, end }) =>
                    name === expectedBytes.name && start === expectedBytes.start && end === expectedBytes.end), id);
                for (const alias of aliases) {
                    const listing = `[$code "${alias}":${unit.body.text}]`;
                    const aliasRoot = host.parser.parse(listing);
                    const alternate = new GuestSession(assets);
                    try {
                        const aliasResult = alternate.update([...guestUnits(aliasRoot.rootNode)], listing);
                        const actual = aliasResult.units.find(({ body }) => body.type === "listing_body");
                        assert.equal(actual?.language, id, alias);
                        assert.equal(actual.tree.rootNode.toString(), unit.tree.rootNode.toString(), alias);
                        assert.deepEqual(relativeCaptures(aliasResult, actual), relativeCaptures(result, unit), alias);
                    } finally { alternate.delete(); aliasRoot.delete(); }
                }
            }
            const plain = result.units.filter(({ language }) => language === "text");
            assert.deepEqual(plain.map(({ body }) => body.text), ["literal [42]", "unrecognised [42]", "computed [42]"]);
            assert.ok(plain.every((unit) => !unit.tree && inBody(result, unit).length === 0));
            const text = '[$code "txt":literal [42]]';
            const txtRoot = host.parser.parse(text);
            const txtSession = new GuestSession(assets);
            try {
                const txt = txtSession.update([...guestUnits(txtRoot.rootNode)], text).units.find(({ body }) => body.type === "listing_body");
                assert.equal(txt?.language, "text");
                assert.equal(txt.tree, undefined);
            } finally { txtSession.delete(); txtRoot.delete(); }
            const generic = result.units.find(({ language }) => language === "generic");
            assert.deepEqual(relativeCaptures(result, generic), [["markup.raw", 0, "generic [42]".length]]);
            const { result: repeated, work } = measureUpdate(counts, session, root, source, []);
            assert.deepEqual(work, [0, 0, 0, result.units.filter(({ tree }) => tree).length]);
            assert.deepEqual(concreteSnapshot(repeated), concreteSnapshot(result));
        } finally { session.delete(); root.delete(); }
    });

    await t.test("a missing guest is explicit and leaves MTF highlighting intact", () => {
        const partial = new Map(assets);
        partial.delete("html");
        partial.delete(registry.markdown.companion);
        const source = '[still][$html:<b>[live]</b>][$code "html":<i>x</i>][$css:color: red;]' +
            '[$code "md":## Heading\n\nPlain `code` text.]';
        const root = host.parser.parse(source);
        const session = new GuestSession(partial);
        try {
            const { result: snapshot, work } = measureUpdate(counts, session, root, source);
            assert.deepEqual(work, [3, 3, 0, 3]);
            assert.deepEqual(snapshot.missing.map(({ language }) => language), ["html", registry.markdown.companion]);
            for (const { language, reason } of snapshot.missing) {
                assert.ok(reason.includes(language));
                assert.match(reason, /install|build|bundle/i);
            }
            assert.ok(snapshot.captures.some(({ language, name }) => language === "markdown" && name === "text.title"));
            assert.ok(!snapshot.captures.some(({ name }) => name === "text.literal"));
            assert.ok(snapshot.captures.some(({ language, name }) => language === "css" && name === "property"));
            assert.deepEqual(host.query.captures(root.rootNode).filter(({ name }) => name === "variable")
                .map(({ node }) => node.text), ["still", "live"]);
            partial.set(registry.markdown.companion, assets.get(registry.markdown.companion));
            const { result: recovered, work: recoveryWork } = measureUpdate(counts, session, root, source, []);
            assert.deepEqual(recoveryWork, [1, 3, 2, 3]);
            assert.deepEqual(recovered.missing.map(({ language }) => language), ["html"]);
            assert.ok(recovered.captures.some(({ name }) => name === "text.literal"));
        } finally { session.delete(); root.delete(); }
    });

    await t.test("the shipped CSS query colours a declaration value but not a custom property reference", (t) => {
        const directory = mkdtempSync(path.join(tmpdir(), "moth-native-css-"));
        t.after(() => rmSync(directory, { recursive: true, force: true }));
        const css = registry.css;
        const archive = path.join(build, "cache", `${css.package.split("/").at(-1)}-${css.version}.tgz`);
        const bytes = readFileSync(archive);
        const hash = createHash("sha512").update(bytes).digest("base64");
        assert.equal(`sha512-${hash}`, css.integrity, archive);
        execFileSync("tar", ["-xzf", "-", "--strip-components=1", "-C", directory,
            "package/src", "package/tree-sitter.json"], { input: bytes });
        const fixture = parserFixture(t, "css", directory);
        const cssSource = "border: 1px solid; view-transition-name: --example;";
        fixture.write(cssSource);
        const queryPath = path.join(build, "queries/css.scm");
        const nativeRoles = queriedByteRanges(fixture, Buffer.from(cssSource), queryPath)
            .filter(({ name }) => name === "constant" || name === "variable")
            .map(({ name, start, end }) => [name, start, end]);
        const offset = cssSource.indexOf("solid");
        const variable = cssSource.indexOf("--example");
        assert.deepEqual(nativeRoles, [["constant", offset, offset + 5], ["variable", variable, variable + 9]]);
        const prefix = "[$css \"inline\":";
        const source = prefix + cssSource + "]";
        const root = host.parser.parse(source);
        const session = new GuestSession(assets);
        try {
            const snapshot = session.update([...guestUnits(root.rootNode)], source);
            const roles = snapshot.captures.filter(({ language, name }) =>
                language === "css" && (name === "constant" || name === "variable")).map(({ name, range }) =>
                [name, range.startIndex - prefix.length, range.endIndex - prefix.length]);
            assert.deepEqual(roles, nativeRoles);
        } finally { session.delete(); root.delete(); }
    });

    await t.test("source-structure captures match native byte ranges through a detached directive edit", (t) => {
        const original = readFileSync(path.join(fixtures, "source-structure.moth"), "utf8").replaceAll("\n", "\r\n");
        const annotation = "$export @cards/demo\r\n";
        const moth = assets.get("moth");
        const fixture = parserFixture(t, "moth");
        const queryPath = path.join(build, "queries/moth.scm");
        let source = original;
        let root = moth.parser.parse(source);

        function compare(detached) {
            const fresh = moth.parser.parse(source);
            try {
                const bytes = Buffer.from(source);
                const shape = fresh.rootNode.toString();
                assert.equal(root.rootNode.toString(), shape);
                assert.equal(fresh.rootNode.hasError, false, shape);
                const native = probe(moth.native, registry.moth.symbol, bytes);
                assert.equal(native.abi, registry.moth.abi);
                assert.equal(native.tree, shape);
                assert.equal(shape.includes("(invalid_source_annotations"), detached);

                // The standalone C probe only accepts predicate-free witnesses.
                // Use the native CLI to evaluate the full shipped query, including predicates.
                fixture.write(bytes);
                const nativeCaptures = queriedByteRanges(fixture, bytes, queryPath).sort(compareRanges);
                const captures = byteCaptures(moth.query, root.rootNode, source).sort(compareRanges);
                assert.deepEqual(captures, byteCaptures(moth.query, fresh.rootNode, source).sort(compareRanges));
                assert.deepEqual(captures, nativeCaptures);

                // Anchor in authored UTF-8 bytes, independently of either parser's node positions.
                function span(context, leaf) {
                    const anchor = bytes.indexOf(context);
                    assert.notEqual(anchor, -1, context);
                    assert.equal(bytes.indexOf(context, anchor + 1), -1, context);
                    const start = bytes.indexOf(leaf, anchor);
                    const end = start + Buffer.byteLength(leaf);
                    assert.ok(anchor <= start && end <= anchor + Buffer.byteLength(context), `${leaf} in ${context}`);
                    return [start, end];
                }
                function roles(context, leaf, ...names) {
                    const [start, end] = span(context, leaf);
                    assert.deepEqual(captures.filter((capture) => capture.start === start && capture.end === end)
                        .map(({ name }) => name), names.sort(), `${leaf} in ${context}`);
                }

                roles("DISPLAY_LIMIT #=", "DISPLAY_LIMIT", "constant");
                roles("DISPLAY_TEXT = {", "DISPLAY_TEXT", "type.trait");
                roles("display {This,", "display", "function.method");
                roles("display {\r\n    this Label,", "display", "function", "function.method");
                roles("this.title", "this", "variable", "variable.builtin");
                roles("this Label,", "this", "variable.builtin");
                roles("item.display(", "display", "function.method.call", "variable.member");
                roles("render {\r\n", "render", "function");
                roles("[render(label)]", "render", "function.call");
                roles("assert(ready)", "assert", "function.builtin", "function.call");
                roles("fallback String -> String\r\n", "fallback", "variable.parameter");
                roles("|caption|", "caption", "variable.parameter");
                roles("fallback = \"Café 🦋\"", "fallback", "property");
                roles("title String?", "title", "property");
                roles("Card of Item", "Card", "type.definition");
                roles("Card of Item", "Item", "type.parameter");
                roles("@vendor/drawing.js as drawing", "@vendor/drawing.js", "module");
                roles("@project as project_values", "@project", "module.builtin");
                roles("as drawing", "drawing", "module");
                roles("icon = @vendor/drawing.js", "@vendor/drawing.js", "string.special.path");
                roles("home = @/", "@/", "string.special.path");
                roles("$export @cards/demo", "@cards/demo", "string.special.path");
                roles("$export @cards/demo", "$export", ...(detached ? ["error"] : []), "keyword.directive");
                roles("must NOT_FAIL", "must", "keyword");
                const [exportStart, exportEnd] = span("$export @cards/demo", "$export");
                assert.deepEqual(captures.filter(({ name }) => name === "error"),
                    detached ? [{ name: "error", start: exportStart, end: exportEnd }] : []);
                roles("title String?", "?", "operator");
                roles("String?, Error!\r\n", "!", "operator");
                roles("Number = NUMERIC", "Number", "type.definition");
                roles("Number = NUMERIC", "NUMERIC", "constant.builtin");
                roles("abs(value)!", "!", "operator");
                roles("healthy = true", "healthy", "variable");
                roles("healthy = true", "true", "boolean");
                const raw = "-- return fake_call() 🦋";
                const [start, end] = span(`[$raw:${raw}]`, raw);
                assert.deepEqual(captures.filter((capture) => capture.start < end && start < capture.end),
                    [{ name: "string", start, end }]);
            } finally { fresh.delete(); }
        }

        try {
            compare(false);
            for (const detached of [true, false]) {
                const blank = annotation + "\r\n";
                const [next, edit] = oneEdit(source, detached ? annotation : blank, detached ? blank : annotation);
                root.edit(edit);
                const oldRoot = root;
                root = moth.parser.parse(next, oldRoot);
                oldRoot.delete();
                source = next;
                compare(detached);
            }
            assert.equal(source, original);
        } finally { root.delete(); }
    });

    await t.test("live mixed edits keep each child and sibling in its own byte intervals", () => {
        const original = readFileSync(path.join(fixtures, "mixed-templates.mtf"), "utf8").replaceAll("\n", "\r\n");
        const child = '[$md:**Details** @#article-details @./details (Read details)]';
        const operations = [
            [0, ["[keep]", "[keep"]], [0, ["[keep</footer>", "[keep]</footer>"]],
            [4, ["$html:<aside", "$raw:<aside"]], [4, ["$raw:<aside", "$html:<aside"]],
            [6, ["Independent", "Indépendant 🦋"], ["class_name", "class_名"]],
            [6, [child, ""], ["Before 🦋", "Before\r\n🦋"]],
            [5, ["</h2></article>", `</h2>${child}</article>`], ["Before\r\n🦋", "Before 🦋"]],
            [0, ["$html:<footer", "$ht:<footer"]], [0, ["$ht:<footer", "$html:<footer"]],
            [6, ["Indépendant 🦋", "Independent"], ["class_名", "class_name"]],
        ];
        const incremental = new GuestSession(assets);
        const fresh = new GuestSession(assets);
        let source = original;
        let root = host.parser.parse(source);
        function compare(edits) {
            const baseline = host.parser.parse(source);
            try {
                assert.equal(root.rootNode.toString(), baseline.rootNode.toString());
                assert.equal(probe(host.native, registry.mtf.symbol, source).tree, baseline.rootNode.toString());
                const current = incremental.update([...guestUnits(root.rootNode)], source, edits);
                const reference = fresh.update([...guestUnits(baseline.rootNode)], source);
                assert.deepEqual(concreteSnapshot(current), concreteSnapshot(reference));
                assert.deepEqual(current.missing, []);
                const article = current.units.find(({ body }) => body.text.startsWith("<article"));
                const inline = current.units.find(({ body }) => body.text.startsWith(" color:"));
                const markdown = current.units.find((unit) => unit.body.text.startsWith("**Details**") &&
                    unit.language === "moth-markdown");
                function assertRole(unit, name, spelling, first = source.indexOf(spelling)) {
                    const last = first + spelling.length;
                    assert.ok(unit?.tree && inBody(current, unit).some((capture) =>
                        capture.name === name && capture.range.startIndex === first && capture.range.endIndex === last),
                    `${name} ${spelling} not captured by its own body`);
                }
                assertRole(article, "string", "pré");
                assertRole(article, "string", "fix");
                assertRole(inline, "property", "padding", source.lastIndexOf("padding"));
                assertRole(inline, "constant", "solid");
                if (source.includes(child)) {
                    assertRole(markdown, "label", "@#article-details");
                    assertRole(markdown, "markup.link.url", "./details");
                    assertRole(markdown, "markup.link.label", "Read details");
                } else {
                    assert.equal(markdown, undefined);
                }
                for (const unit of current.units) {
                    if (!mixedQueries[unit.language] || !unit.tree) continue;
                    assertNative(probe, assets, source, unit, mixedQueries[unit.language]);
                    for (const { range } of inBody(current, unit)) {
                        assert.ok(unit.contentRanges.some(({ startIndex, endIndex }) =>
                            startIndex <= range.startIndex && range.startIndex < range.endIndex && range.endIndex <= endIndex),
                        `${unit.language} capture crossed an excluded part of the body`);
                        assert.deepEqual(range.startPosition, point(source, range.startIndex));
                        assert.deepEqual(range.endPosition, point(source, range.endIndex));
                    }
                }
                const aside = current.captures.filter(({ name, range }) =>
                    name === "tag" && source.slice(range.startIndex, range.endIndex) === "aside");
                assert.equal(aside.length, source.includes("$html:<aside") ? 2 : 0);
                return current;
            } finally { baseline.delete(); }
        }
        try {
            let current = compare();
            const abandoned = new Query(host.language, readFileSync(path.join(fixtures, "single-chunk-injections.scm"), "utf8"));
            try {
                const article = current.units.find(({ body }) => body.text.startsWith("<article"));
                const separate = abandoned.captures(root.rootNode).filter(({ name, node }) =>
                    name === "injection.content" && node.parent.equals(article.body));
                assert.equal(separate.length, 5);
                const html = assets.get("html");
                const firstChunk = byteRanges(source, [separate[0].node]);
                assert.match(probe(html.native, registry.html.symbol, source, firstChunk).tree, /\(ERROR\b/);
                assert.equal(article.tree.rootNode.hasError, false);
            } finally { abandoned.delete(); }
            for (const [expectedReuses, ...operation] of operations) {
                const oldGuestTrees = current.units.flatMap(({ tree }) => tree ? [tree] : []);
                const edits = [];
                for (const [before, after] of operation) {
                    const [next, edit] = oneEdit(source, before, after);
                    root.edit(edit);
                    edits.push(edit);
                    source = next;
                }
                const oldRoot = root;
                root = host.parser.parse(source, oldRoot);
                oldRoot.delete();
                const reused = counts.reused.get("html") ?? 0;
                current = compare(edits);
                assert.equal((counts.reused.get("html") ?? 0) - reused, expectedReuses, JSON.stringify(operation));
                const retained = new Set(current.units.flatMap(({ tree }) => tree ? [tree] : []));
                for (const tree of oldGuestTrees) assert.equal(counts.live.has(tree), retained.has(tree));
                assert.equal(counts.live.size, 1 + retained.size + current.units.filter(({ tree }) => tree).length);
            }
            assert.equal(source, original);
        } finally { incremental.delete(); fresh.delete(); root.delete(); }
    });

    await t.test("removing a guard or loop formatter matches a fresh parse and clears its markup", () => {
        let source = "# Outer @#outer\n[$md, if from title:Guard @#guard]\n" +
            "[$md, loop from [String] |item|:Loop @#loop]";
        let root = host.parser.parse(source);
        const incremental = new GuestSession(assets);
        const fresh = new GuestSession(assets);

        function compare(labels, edits) {
            const baseline = host.parser.parse(source);
            try {
                assert.equal(baseline.rootNode.hasError, false, baseline.rootNode.toString());
                assert.equal(root.rootNode.toString(), baseline.rootNode.toString());
                assert.equal(probe(host.native, registry.mtf.symbol, source).tree, baseline.rootNode.toString());
                const current = incremental.update([...guestUnits(root.rootNode)], source, edits);
                const reference = fresh.update([...guestUnits(baseline.rootNode)], source);
                assert.deepEqual(concreteSnapshot(current), concreteSnapshot(reference));
                assert.deepEqual(current.captures.filter(({ name }) => name === "label").map(({ range }) =>
                    source.slice(range.startIndex, range.endIndex)), labels);
            } finally { baseline.delete(); }
        }

        try {
            compare(["@#outer", "@#guard", "@#loop"]);
            for (const [before, after, labels] of [
                ["$md, if from", "if from", ["@#outer", "@#loop"]],
                ["$md, loop from", "loop from", ["@#outer"]],
                ["if from", "$md, if from", ["@#outer", "@#guard"]],
                ["loop from", "$md, loop from", ["@#outer", "@#guard", "@#loop"]],
            ]) {
                const [next, edit] = oneEdit(source, before, after);
                const old = root;
                old.edit(edit);
                root = host.parser.parse(next, old);
                old.delete();
                source = next;
                compare(labels, [edit]);
            }
        } finally { incremental.delete(); fresh.delete(); root.delete(); }
    });

    await t.test("a failed guest query releases old and partial new trees", () => {
        const source = '[$md:**heading**][$css:color: red;][$html:<b>guest</b>]';
        const root = host.parser.parse(source);
        const [next, edit] = oneEdit(source, "red", "tan");
        const editedRoot = host.parser.parse(next);
        const baseline = counts.live.size;
        const partial = new Map(assets);
        const session = new GuestSession(partial);
        try {
            const initial = session.update([...guestUnits(root.rootNode)], source);
            assert.deepEqual(initial.missing, []);
            const heading = initial.units.find(({ body }) => body.text === "**heading**");
            assert.ok(heading?.tree);
            const html = partial.get("html");
            const expected = Error("injected guest query failure");
            partial.set("html", { ...html, query: { captures() {
                counts.captureQueries++;
                assert.ok(counts.live.has(heading.tree), "failure did not exercise a retained sibling");
                throw expected;
            } } });
            const selected = [...guestUnits(editedRoot.rootNode)];
            const { guestParses, captureQueries } = counts;
            assert.throws(() => session.update(selected, next, [edit]), (error) => error === expected);
            assert.equal(counts.guestParses - guestParses, 3, "the heading sibling should not be reparsed");
            assert.equal(counts.captureQueries - captureQueries, 3, "the heading sibling should not be queried");
            assert.ok(selected.every(({ tree }) => tree === undefined), "failed update published a partial selection");
            assert.equal(counts.live.size, baseline, "failed query retained stale or partial guest trees");
            partial.set("html", html);
            const recovered = session.update([...guestUnits(root.rootNode)], source);
            assert.deepEqual(recovered.captures.filter(({ name }) => name === "tag").map(({ range }) =>
                source.slice(range.startIndex, range.endIndex)), ["b", "b"]);
        } finally { session.delete(); root.delete(); editedRoot.delete(); }
    });

    await t.test("deep grouped heads distinguish expression markers from opaque recovery", () => {
        for (const [leaf, markerText] of [["title", "[]"], ["[$html !:<i>broken</i>]", "["]]) {
            const source = '[$md:`before [' + '[('.repeat(10_000) + leaf + ')]'.repeat(10_000) +
                '] after`] [$html:<b>Sibling</b>]';
            const root = host.parser.parse(source);
            try {
                assert.equal(root.rootNode.hasError, markerText !== "[]");
                const units = [...guestUnits(root.rootNode)];
                const markdown = units.find(({ body }) => body.type === "template_body");
                const html = units.filter(({ language }) => language === "html");
                assert.deepEqual(html.map(({ body }) => body.text), ["<b>Sibling</b>"]);
                const marker = markdown.includedRanges.filter((range) => !markdown.contentRanges.includes(range));
                assert.equal(marker.map(({ startIndex, endIndex }) => source.slice(startIndex, endIndex)).join(""), markerText);
            } finally { root.delete(); }
        }
    });

    await t.test("only affected guests reparse or query across a scaled Moth document", (t) => {
        const parser = assets.get("moth").parser;
        const totalReuses = () => [...counts.reused.values()].reduce((total, count) => total + count, 0);
        for (const size of [0, 1, 16, 64, 256]) {
            const declarations = [];
            for (let index = 0; index < (size || 256); ++index) {
                const slot = index % 8;
                const binding = `body_${index} = `;
                if (!size) declarations.push(binding + index);
                else if (slot === 4) {
                    // The parent and nested Markdown child occupy two guest slots.
                    declarations.push(binding + "[$md:**Details** [$md:*Read more*]]");
                    ++index;
                } else if (slot >= 6) declarations.push(binding + "[$css: b { margin: 0 }]");
                else declarations.push(binding + `[$html:<b aria-label="Welcome">${index === 1 ? "Contenu principal" : "Contenu"} 🦋 [user]</b>]`);
            }
            const source = ["-- start", ...declarations, "outside = true", ""].join("\r\n");
            const session = new GuestSession(assets);
            const fresh = new GuestSession(assets);
            const rootParses = counts.rootParses;
            const root = parser.parse(source);
            try {
                assert.equal(root.rootNode.hasError, false);
                const initial = measureUpdate(counts, session, root, source);
                assert.deepEqual(initial.work, [size, size, 0, size]);
                assert.equal(counts.rootParses - rootParses, 1);
                const authored = (role, text) => initial.result.captures.filter(({ name, range }) =>
                    name === role && source.slice(range.startIndex, range.endIndex) === text).length;
                assert.equal(authored("attribute", "aria-label"), size === 1 ? 1 : size / 2);
                assert.equal(authored("markup.strong", "Details"), Math.floor(size / 8));
                assert.equal(authored("markup.italic", "Read more"), Math.floor(size / 8));
                assert.equal(authored("property", "margin"), Math.floor(size / 8) * 2);
                const cases = [
                    ["identical", "", "", 0, size],
                    ["unrelated source", "outside = true", "outside = none", 0, size],
                ];
                if (size) cases.push(
                    ["inside one body", "Contenu", "Heading", 1, size],
                    ["inside an interpolation", "[user]", "[name]", 1, size],
                    ["same-width edit before a range", "start", "     ", 0, size],
                    ["edit before a range changes the row only", "start", "    \n", size, size],
                    ["shift before all bodies", "start", "later start", size, size],
                    ["formatter change", "$html:", "$raw :", 0, size - 1],
                );
                if (size > 1) cases.unshift(
                    ["length-changing edit inside the second body", "Contenu principal", "Contenus principal", size - 1, size, 1],
                );
                for (const [label, before, after, parsed, retained, firstReparse] of cases) {
                    // Seed each replay from the original source. Build a new root
                    // even for identical text to check capture ownership.
                    const original = measureUpdate(counts, session, root, source);
                    const [next, edit] = before ? oneEdit(source, before, after) : [source];
                    const nextRoot = parser.parse(next);
                    try {
                        const reused = totalReuses();
                        const current = measureUpdate(counts, session, nextRoot, next, edit ? [edit] : []);
                        assert.deepEqual(current.work, [parsed, parsed, 0, retained], `${size}: ${label}`);
                        assert.equal(totalReuses() - reused, parsed, label);
                        assert.equal(counts.live.size, 2 + retained, `${size}: ${label} leaked trees`);
                        assert.ok(current.result.captures.every(({ body }) => body.tree === nextRoot), label);
                        const previous = new Set(original.result.units.map(({ tree }) => tree));
                        assert.equal(current.result.units.filter(({ tree }) => tree && previous.has(tree)).length,
                            retained - parsed, label);
                        if (firstReparse !== undefined) {
                            // The unchanged prefix keeps its positions, unlike every body after the edit.
                            assert.deepEqual(current.result.units.map(({ tree }) => previous.has(tree)),
                                current.result.units.map((_, index) => index < firstReparse), label);
                        }
                        const reference = fresh.update([...guestUnits(nextRoot.rootNode)], next);
                        assert.deepEqual(concreteSnapshot(current.result), concreteSnapshot(reference), `${size}: ${label}`);
                        fresh.delete();
                        t.diagnostic(`${size} bodies, ${label}: ${parsed} parses and queries, ${retained} live guest trees, ` +
                            `discovery ${current.discoveryMs.toFixed(2)} ms, update ${current.updateMs.toFixed(2)} ms`);
                    } finally { nextRoot.delete(); }
                }
            } finally { session.delete(); fresh.delete(); root.delete(); }
            assert.equal(counts.live.size, 0, "guest and root trees leaked");
        }
    });
});
