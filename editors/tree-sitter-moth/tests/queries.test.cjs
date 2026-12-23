const assert = require("node:assert/strict");
const { execFileSync, spawnSync } = require("node:child_process");
const {
    appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync,
} = require("node:fs");
const { devNull, tmpdir } = require("node:os");
const { dirname, join } = require("node:path");
const test = require("node:test");
const { assembleQuery } = require("../scripts/build.cjs");
const { highlights } = require("../../neovim/scripts/queries.cjs");
const { materializeQueries, projectHighlightRoles } = require("../../zed/scripts/queries.cjs");
const registry = require("../runtime/registry.json");
const formatterPolicy = require("../../tests/fixtures/formatter-policy.json");
const { parserFixture } = require("./tree-sitter.cjs");

test("both hosts rewrite captures without changing quoted or commented text", () => {
    const quoted = `"@field; \\"@escape\\\\${"\\\n"}@float"`;
    const comment = '; "@delimiter\r@float\r\n';
    const query = role => `${comment}((node) @${role} (#eq? @${role} ${quoted})) @unknown\r\n`;
    const source = query("field");
    assert.equal(projectHighlightRoles(source), query("property"));
    assert.equal(highlights("html", source), query("variable.member"));
});

test("portable queries keep primary, base and first-party extension bytes in order", async () => {
    const fixtureRegistry = {
        child: { queryPath: "highlights.scm", queryBase: "parent", queryExtension: "ext.scm" },
        parent: { queryPath: "highlights.scm" },
    };
    const read = async (file, parser) => ({
        "child:highlights.scm": "child\r\n",
        "parent:highlights.scm": "parent",
        "undefined:ext.scm": "extension\n",
    })[`${parser}:${file}`];
    assert.equal(await assembleQuery(fixtureRegistry, "child", read), "child\r\n\nparent\nextension\n");
    assert.equal(await assembleQuery(fixtureRegistry, "parent", read), "parent");
});

test("Zed rejects escaping scanner dependencies and drifted projection tools", (t) => {
    const scratch = mkdtempSync(join(tmpdir(), "moth-zed-project-"));
    t.after(() => rmSync(scratch, { recursive: true, force: true }));
    const env = {
        ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_"))),
        GIT_CONFIG_GLOBAL: devNull,
        GIT_ATTR_NOSYSTEM: "1",
        GIT_CONFIG_NOSYSTEM: "1",
        GIT_NO_REPLACE_OBJECTS: "1",
    };
    const options = { cwd: scratch, env, encoding: "utf8" };
    const git = (...args) => execFileSync("git", args, options).trim();
    const zed = "editors/zed";
    const shared = "editors/tree-sitter-moth";
    const projector = `${zed}/scripts/project.cjs`;
    const mapper = `${zed}/scripts/queries.cjs`;
    const builder = `${shared}/scripts/build.cjs`;
    const write = (file, contents) => {
        const destination = join(scratch, file);
        mkdirSync(dirname(destination), { recursive: true });
        writeFileSync(destination, contents);
    };
    const copy = file => write(file, readFileSync(join(__dirname, "../../..", file)));
    for (const tool of [projector, mapper, builder]) copy(tool);

    // The archive needs each requested path, but the scanner check precedes reading the other inputs.
    for (const file of [
        "LICENSE", `${shared}/grammars/.keep`, `${shared}/query-src/.keep`, `${shared}/runtime/registry.json`,
        `${shared}/licenses/tree-sitter.txt`, `${zed}/extension.toml`, `${zed}/languages/.keep`, `${zed}/queries/.keep`,
    ]) write(file, "");
    const descriptor = `${shared}/tree-sitter.json`;
    write(descriptor, JSON.stringify({ grammars: [{ "external-files": ["../scanner.h"] }] }));
    git("init", "--quiet", "--object-format=sha1", "--template=");
    git("add", "--all");
    git("-c", "user.name=Projection Test", "-c", "user.email=projection@example.invalid",
        "commit", "--quiet", "-m", "Projection inputs");
    const commit = git("rev-parse", "HEAD");
    const output = join(scratch, "output");
    const reject = message => {
        const result = spawnSync(process.execPath, [join(scratch, projector), commit, output], options);
        assert.ifError(result.error);
        assert.equal(result.status, 1, result.stderr);
        assert.ok(result.stderr.startsWith(message), `Expected: ${message}\nActual: ${result.stderr}`);
        assert.equal(existsSync(output), false, message);
    };

    reject(`${descriptor} at ${commit}: invalid scanner dependency path "../scanner.h".`);
    appendFileSync(join(scratch, mapper), "\n");
    reject(`Projection tool ${mapper} does not match ${commit}.`);
    copy(mapper);
    const relocated = join(scratch, "relocated-build.cjs");
    renameSync(join(scratch, builder), relocated);
    symlinkSync(relocated, join(scratch, builder));
    reject(`Projection tool ${builder} does not match ${commit}.`);
});

test("Zed's projected injections select the shared formatter policy bodies", async (t) => {
    const extension = mkdtempSync(join(tmpdir(), "moth-zed-queries-"));
    t.after(() => rmSync(extension, { recursive: true, force: true }));
    const languages = join(extension, "languages");
    for (const id of ["moth", "mtf", "mon", "guest-moth", "guest-moth-markdown", "guest-markdown"]) {
        mkdirSync(join(languages, id), { recursive: true });
    }
    await materializeQueries(extension, join(__dirname, ".."), join(__dirname, "../../zed/queries"), registry);

    for (const language of new Set(formatterPolicy.map(entry => entry.language))) {
        const parser = parserFixture(t, language);
        const query = join(languages, language, "injections.scm");
        // The CLI reports the pattern index, but not its properties. The projection
        // emits one language setting per pattern in that same order.
        const guests = Array.from(readFileSync(query, "utf8").matchAll(/\(#set! injection\.language "([^"]+)"\)/g),
            ([, guest]) => guest);
        for (const { name, language: root, file, source: authored, units } of formatterPolicy) {
            if (root !== language) continue;
            const source = file ? readFileSync(join(__dirname, "../../tests/fixtures", file)) : Buffer.from(authored);
            parser.write(source);
            const result = parser.run("query", query, parser.sourcePath);
            assert.equal(result.status, 0, `${name}: ${result.stderr}`);
            const lineStarts = [0];
            for (let offset = source.indexOf(10); offset !== -1; offset = source.indexOf(10, offset + 1)) {
                lineStarts.push(offset + 1);
            }

            // Zed groups Markdown fragments and their parser markers by host.
            const selected = new Map();
            const matches = result.stdout.split(/^  pattern: (\d+)\r?$/gm);
            for (let i = 1; i < matches.length; i += 2) {
                const guest = guests[Number(matches[i])];
                const included = [];
                let host;
                const captures = /^    capture: (?:\d+ - )?injection\.(host|content), start: \((\d+), (\d+)\), end: \((\d+), (\d+)\)/gm;
                for (const [, kind, row, column, endRow, endColumn] of matches[i + 1].matchAll(captures)) {
                    const span = [lineStarts[row] + Number(column), lineStarts[endRow] + Number(endColumn)];
                    if (kind === "host") host = span;
                    else included.push(span);
                }
                assert.ok(guest && host && included.length, `${name}: incomplete injection match`);
                const key = `${guest}:${host}`;
                if (!selected.has(key)) selected.set(key, { guest, included: [] });
                selected.get(key).included.push(...included);
            }
            const actual = [...selected.values()];
            for (const { included } of actual) included.sort(([a], [b]) => a - b);
            actual.sort((a, b) => a.included[0][0] - b.included[0][0]);

            const expected = units.map(({ language, included }) => ({ guest: `Moth Guest ${language}`, included }));
            // Declarative selection cannot truncate the root Markdown at a malformed child.
            if (name === "malformed-root") {
                expected.unshift({ guest: "Moth Guest moth-markdown", included: [[1, 2], [2, 3], [17, 18]] });
            }
            if (name === "malformed-root-prefix") {
                expected[0].included = [...expected[0].included, [99, 100], [100, 101], [124, 125], [125, 126], [157, 158]];
            }
            // Matching a leading head comment too would exhaust stock Zed's query cursor.
            if (name === "head-comment-keeps-default-markdown") expected.length = 1;
            // The policy keeps a marker for a lone '[', which has no matching host in the projection.
            if (name === "unterminated-open-bracket") expected.length = 0;
            assert.deepEqual(actual, expected, name);
        }
    }
});
