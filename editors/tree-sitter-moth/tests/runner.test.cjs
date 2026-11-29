const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { copyFileSync, mkdirSync, mkdtempSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const test = require("node:test");

test("missing Tree-sitter executable reports the local install remedy", (t) => {
    const root = mkdtempSync(path.join(tmpdir(), "moth-grammar-runner-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    mkdirSync(path.join(root, "scripts"));
    mkdirSync(path.join(root, "grammars", "moth"), { recursive: true });
    mkdirSync(path.join(root, "node_modules", "tree-sitter-cli"), { recursive: true });
    const runner = path.join(root, "scripts", "grammar.cjs");
    copyFileSync(path.join(__dirname, "..", "scripts", "grammar.cjs"), runner);

    const result = spawnSync(process.execPath, [runner, "test"], { encoding: "utf8" });

    assert.ifError(result.error);
    assert.equal(result.status, 1);
    const diagnostic = result.stderr.trim();
    assert.doesNotMatch(diagnostic, /[\r\n]|\bENOENT\b/);
    assert.match(diagnostic, /\bTree-sitter CLI\b/i);
    assert.match(diagnostic, /\bmissing\b/i);
    assert.match(diagnostic, /\bnpm ci\b/);
    assert.match(diagnostic, /\beditors\/tree-sitter-moth\b/);
    assert.match(diagnostic, /\btree-sitter-cli\b/);
    assert.match(diagnostic, /\bapproved\b/i);
    assert.match(diagnostic, /\binstall script\b/i);
});
