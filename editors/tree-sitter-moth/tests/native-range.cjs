const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { mkdtempSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");

function run(command, args) {
    const result = spawnSync(command, args, { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
    assert.ifError(result.error);
    assert.equal(result.status, 0, `${command} failed: ${result.stderr.trim() || result.signal}`);
    return result.stdout;
}

function nativeProbe(t, sourceTreeDir) {
    assert(["darwin", "linux"].includes(process.platform), "native range probe requires macOS or Linux");
    const directory = mkdtempSync(path.join(tmpdir(), "moth-native-range-"));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    const executable = path.join(directory, "native-range-probe");
    const sourcePath = path.join(directory, "source");
    const queryPath = path.join(directory, "witness.scm");
    const lib = path.resolve(sourceTreeDir, "lib");
    run(process.env.CC || "cc", [
        "-std=c11", "-O2", "-D_POSIX_C_SOURCE=200112L", "-D_DEFAULT_SOURCE", "-D_DARWIN_C_SOURCE",
        "-I", path.join(lib, "include"), "-I", path.join(lib, "src"),
        path.join(lib, "src", "lib.c"), path.join(__dirname, "native-range-probe.c"), "-o", executable,
        ...(process.platform === "linux" ? ["-ldl"] : []),
    ]);

    // Ranges and returned captures are UTF-8 byte offsets into the untouched source.
    // Omit ranges for a full parse. A body with no included ranges needs no parse.
    return (libraryPath, symbol, source, includedRanges, queryText) => {
        assert(typeof source === "string" || Buffer.isBuffer(source), "source must be a string or Buffer");
        assert(typeof symbol === "string" && /^[a-zA-Z_][a-zA-Z_0-9]*$/.test(symbol), "invalid grammar symbol");
        const entry = symbol.startsWith("tree_sitter_") ? symbol : `tree_sitter_${symbol}`;
        if (queryText !== undefined) {
            assert.equal(typeof queryText, "string", "witness query must be a string");
            writeFileSync(queryPath, queryText);
        }
        const offsets = [];
        if (includedRanges !== undefined) {
            assert(Array.isArray(includedRanges) && includedRanges.length > 0, "included ranges must be nonempty or omitted");
            for (const { start, end } of includedRanges) {
                assert(Number.isInteger(start) && Number.isInteger(end), "range endpoints must be integer byte offsets");
                offsets.push(String(start), String(end));
            }
        }
        writeFileSync(sourcePath, source);
        const input = [path.resolve(libraryPath), entry, sourcePath, queryText === undefined ? "" : queryPath, ...offsets];
        const result = JSON.parse(run(executable, input));
        result.captures.sort((a, b) => a.start - b.start || a.end - b.end || (a.name > b.name) - (a.name < b.name));
        return result;
    };
}

module.exports = { nativeProbe };
