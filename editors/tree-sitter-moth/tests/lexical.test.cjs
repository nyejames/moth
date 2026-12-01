const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { createRequire } = require("node:module");
const { resolve } = require("node:path");
const test = require("node:test");
const { runInNewContext } = require("node:vm");
const { lexicalRules } = require("../common/lexical");

// Exercise Unicode property boundaries beyond the representative parser fixtures.
const { source, flags } = lexicalRules().identifier();
const identifier = new RegExp(`^(?:${source})$`, flags);

test("identifier spelling uses Alphabetic and Number, not XID", () => {
    for (const value of ["_", "\u0345", "λ\u0345", "a\u00b2", "a\u2160", "a\u0663"]) {
        assert.match(value, identifier);
    }
    for (const value of ["\u00b2a", "\u0663a", "e\u0301", "a\u00b7", "🦋"]) {
        assert.doesNotMatch(value, identifier);
    }
});

test("external scanner ordinals agree with the grammar declarations", () => {
    const root = resolve(__dirname, "..");
    const grammarSymbols = new Proxy({}, { get: (_, name) => name.replace(/^_/, "").toUpperCase() });

    for (const language of ["moth", "mtf", "mon", "moth-markdown"]) {
        const grammarPath = resolve(root, "grammars", language, "grammar.js");
        // Read the source declarations directly so this catches drift before regeneration.
        const module = {};
        runInNewContext(readFileSync(grammarPath, "utf8"), {
            module, require: createRequire(grammarPath), process, grammar: specification => specification,
        }, { filename: grammarPath });
        const grammarTokens = Array.from(module.exports.externals(grammarSymbols));

        const scannerPath = resolve(root, language === "moth-markdown"
            ? "grammars/moth-markdown/src/scanner.c" : "common/scanner.h");
        const scanner = readFileSync(scannerPath, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, "");
        const tokenEnum = scanner.match(/\benum(?: Token)?\s*\{([^}]*)\};/);
        assert.ok(tokenEnum, `No external token enum in ${scannerPath}`);
        const scannerTokens = tokenEnum[1].split(",").map(name => name.trim()).filter(Boolean);
        for (const name of scannerTokens) {
            assert.match(name, /^[A-Z][A-Z_0-9]*$/, `Expected an implicit token ordinal for "${name}" in ${scannerPath}`);
        }

        // MTF and MON use only a prefix of the common scanner's token enum.
        const lastSharedToken = language === "mtf" ? "SOURCE_VARIANT_UNICODE_START"
            : language === "mon" ? "PAYLOAD_OPEN" : null;
        const count = lastSharedToken === null ? scannerTokens.length : scannerTokens.indexOf(lastSharedToken) + 1;
        assert.ok(count > 0, lastSharedToken === null
            ? `No external tokens in ${scannerPath}` : `${language}: missing ${lastSharedToken} in ${scannerPath}`);
        assert.deepEqual(grammarTokens, scannerTokens.slice(0, count), `${language}: grammar externals must match scanner token order`);
    }
});
