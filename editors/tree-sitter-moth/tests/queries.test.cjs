const assert = require("node:assert/strict");
const test = require("node:test");
const { assembleQuery } = require("../scripts/build.cjs");
const { highlights } = require("../../neovim/scripts/queries.cjs");
const { projectHighlightRoles } = require("../../zed/scripts/queries.cjs");

test("both hosts rewrite captures without changing quoted or commented text", () => {
    const quoted = `"@field; \\"@escape\\\\${"\\\n"}@float"`;
    const comment = '; "@delimiter\r@float\r\n';
    const query = role => `${comment}((node) @${role} (#eq? @${role} ${quoted})) @unknown\r\n`;
    const source = query("field");
    assert.equal(projectHighlightRoles(source), query("property"));
    assert.equal(highlights("html", source), query("variable.member"));
});

test("portable queries keep primary, base and first-party extension bytes in order", async () => {
    const registry = {
        child: { queryPath: "highlights.scm", queryBase: "parent", queryExtension: "ext.scm" },
        parent: { queryPath: "highlights.scm" },
    };
    const read = async (file, parser) => ({
        "child:highlights.scm": "child\r\n",
        "parent:highlights.scm": "parent",
        "undefined:ext.scm": "extension\n",
    })[`${parser}:${file}`];
    assert.equal(await assembleQuery(registry, "child", read), "child\r\n\nparent\nextension\n");
    assert.equal(await assembleQuery(registry, "parent", read), "parent");
});
