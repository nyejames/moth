const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { mkdtempSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const executable = process.platform === "win32" ? "tree-sitter.exe" : "tree-sitter";
const cli = path.join(root, "node_modules", "tree-sitter-cli", executable);

function parserFixture(t, language, grammarDirectory = path.join(root, "grammars", language)) {
    const directory = mkdtempSync(path.join(tmpdir(), "moth-parser-"));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    const sourcePath = path.join(directory, `fixture.${language}`);
    const configPath = path.join(directory, "config.json");
    writeFileSync(configPath, '{"parser-directories":[]}');
    const cacheHome = process.platform === "win32" ? "LOCALAPPDATA" : "XDG_CACHE_HOME";
    const options = {
        cwd: grammarDirectory,
        encoding: "utf8",
        // The CLI uses separate directories for compiled parsers and rebuild locks.
        env: { ...process.env, TREE_SITTER_LIBDIR: path.join(directory, "lib"), [cacheHome]: directory },
    };
    return {
        sourcePath,
        write: (source) => writeFileSync(sourcePath, source),
        buildWasm() {
            const output = path.join(directory, `tree-sitter-${language}.wasm`);
            const result = spawnSync(cli, ["build", "--wasm", "--output", output], options);
            assert.ifError(result.error);
            assert.equal(result.status, 0, result.stderr);
            return output;
        },
        run(command, ...args) {
            const result = spawnSync(cli, [command, "--config-path", configPath, ...args], options);
            assert.ifError(result.error);
            return result;
        },
    };
}

function queriedByteRanges(fixture, source, query = "queries/highlights.scm") {
    const result = fixture.run("query", "--captures", query, fixture.sourcePath);
    assert.equal(result.status, 0, result.stderr);
    // Native Tree-sitter counts byte columns and advances rows only on LF.
    const lineStarts = [0];
    for (let offset = source.indexOf(10); offset !== -1; offset = source.indexOf(10, offset + 1)) {
        lineStarts.push(offset + 1);
    }
    const rows = /^ +pattern: +\d+, capture: +\d+ - (\S+), start: \((\d+), (\d+)\), end: \((\d+), (\d+)\), text:/gm;
    return Array.from(result.stdout.matchAll(rows), ([, name, row, column, endRow, endColumn]) => ({
        name,
        start: lineStarts[row] + Number(column),
        end: lineStarts[endRow] + Number(endColumn),
    }));
}

module.exports = { parserFixture, queriedByteRanges };
