const assert = require("node:assert/strict");
const test = require("node:test");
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
