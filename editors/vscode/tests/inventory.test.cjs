const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const root = path.join(__dirname, "..");
const readJson = relative => JSON.parse(readFileSync(path.join(root, relative), "utf8"));
const manifest = readJson("package.json");
const registry = readJson("../tree-sitter-moth/runtime/registry.json");
const grammars = new Map(manifest.contributes.grammars.map(entry => [
    entry.scopeName, readJson(entry.path),
]));

function visit(value, callback) {
    if (!value || typeof value !== "object") return;
    callback(value);
    for (const child of Object.values(value)) visit(child, callback);
}

test("every local grammar and cross-grammar repository reference resolves", () => {
    for (const [scope, grammar] of grammars) {
        visit(grammar, rule => {
            if (typeof rule.include !== "string") return;
            const [owner, key] = rule.include.split("#");
            if (!key) return;
            const target = owner ? grammars.get(owner) : grammar;
            if (target) assert.ok(target.repository[key], scope + ": " + rule.include);
        });
    }
});

test("file formats and the embedded TOML language have distinct scopes and configurations", () => {
    assert.deepEqual(manifest.contributes.languages.flatMap(entry => entry.extensions ?? []).sort(),
        [".mon", ".moth", ".mtf"]);
    const configurations = new Map(manifest.contributes.languages.map(entry => [entry.id, readJson(entry.configuration)]));
    assert.deepEqual([...grammars.keys()].sort(), ["source.mon", "source.moth", "source.mtf", "source.toml.moth"]);
    assert.ok(!manifest.contributes.languages.some(entry => entry.id === "toml"));
    const toml = manifest.contributes.grammars.find(entry => entry.scopeName === "source.toml.moth");
    assert.equal(toml.language, "moth-toml");
    const tomlLanguage = manifest.contributes.languages.find(entry => entry.id === "moth-toml");
    assert.deepEqual(tomlLanguage, { id: "moth-toml", configuration: "./toml-language-configuration.json" });
    assert.equal(grammars.get(toml.scopeName).scopeName, toml.scopeName);
    assert.equal(configurations.get(tomlLanguage.id).comments.lineComment, "#");
    assert.ok(manifest.files.includes(tomlLanguage.configuration.slice(2)));
    assert.ok(manifest.files.includes("TOML-LICENSE"));
    assert.match(readFileSync(path.join(root, "TOML-LICENSE"), "utf8"), /MIT License/);
});

test("retired source scopes and grammar roles are removed", () => {
    const grammar = grammars.get("source.moth");
    assert.ok(!Object.hasOwn(grammar.repository, "raw-strings"));
    assert.ok(!JSON.stringify(grammar.repository.keywords).includes("cast!"));
    assert.ok(!JSON.stringify(grammar.repository.constants).includes("Wire|Route"));
    assert.ok(!JSON.stringify(grammar.repository.keywords).includes("async|checked|yield"));
    assert.equal(grammar.repository.punctuation.patterns.find(rule => rule.match === ";").name,
        "invalid.illegal.semicolon.moth");
    assert.ok(grammar.repository.keywords.patterns.some(rule => rule.match?.includes("|case|when|")));
    assert.ok(grammar.repository.keywords.patterns.some(rule => rule.match?.includes("through")));
    assert.ok(!JSON.stringify(grammar.repository.types).includes("type|of"));
    assert.ok(!JSON.stringify(grammar.repository.operators).includes("=>"));
    assert.ok(manifest.files.includes("snippets/*.json"));
    const snippets = readJson("snippets/moth.json");
    assert.ok(snippets.Function && snippets["Custom Type"] && snippets["Structured doc comment"]);
    assert.deepEqual(manifest.contributes.snippets.map(entry => entry.language).sort(), ["moth", "mtf"]);
});

test("literal listing aliases and embedded editing languages agree with the guest inventory", () => {
    const { repository } = grammars.get("source.moth");
    const directIncludes = repository["template-nested"].patterns.map(rule => rule.include);
    const fallbackRules = repository["template-formatter-fallbacks"].patterns;
    const directGenericIndex = directIncludes.indexOf("#template-code-generic");
    const fallbackGenericIndex = fallbackRules.findIndex(rule => rule.name === "meta.template.code.generic.moth");
    assert.ok(directGenericIndex >= 0, "missing generic direct rule");
    assert.ok(fallbackGenericIndex >= 0, "missing generic fallback rule");

    const aliasesIn = rule => rule.begin?.match(/"\(\?:([a-z|]+)\)"/)?.[1].split("|").sort();
    const ruleNames = { javascript: "js", typescript: "ts", python: "py", rust: "rs", bash: "shell" };
    const hostLanguages = { bash: "shellscript", text: "plaintext", toml: "moth-toml" };
    const expectedLanguages = { "meta.embedded.block.code.generic.moth": "plaintext" };
    for (const [id, guest] of Object.entries(registry)) {
        if (!guest.aliases) continue;
        const ruleName = ruleNames[id] ?? id;
        const scopeSuffix = id === "moth" ? "mothlang" : ruleName;
        const directInclude = `#template-code-${ruleName}`;
        const fallbackName = `meta.template.code.${scopeSuffix}.moth`;
        const directIndex = directIncludes.indexOf(directInclude);
        const fallbackIndex = fallbackRules.findIndex(rule => rule.name === fallbackName);
        assert.ok(directIndex >= 0 && directIndex < directGenericIndex, `${directInclude} must precede generic`);
        assert.ok(fallbackIndex >= 0 && fallbackIndex < fallbackGenericIndex, `${fallbackName} must precede generic`);

        const directRule = repository[directInclude.slice(1)];
        const expectedAliases = [...guest.aliases].sort();
        assert.deepEqual(aliasesIn(directRule.begin ? directRule : directRule.patterns[0]), expectedAliases, directInclude);
        assert.deepEqual(aliasesIn(fallbackRules[fallbackIndex]), expectedAliases, fallbackName);
        expectedLanguages[`meta.embedded.block.code.${scopeSuffix}.moth`] = hostLanguages[id] ?? id;
    }
    const bodyScopes = new Set();
    for (const [key, rule] of Object.entries(repository)) {
        if (!key.startsWith("template-body-code-")) continue;
        const contentName = rule.contentName ?? rule.patterns.find(pattern => pattern.contentName)?.contentName;
        assert.ok(contentName, key);
        bodyScopes.add(contentName.split(" ")[0]);
    }
    assert.deepEqual(bodyScopes, new Set(Object.keys(expectedLanguages)));
    for (const rootScope of ["source.moth", "source.mtf"]) {
        const { embeddedLanguages } = manifest.contributes.grammars.find(entry => entry.scopeName === rootScope);
        assert.deepEqual(Object.fromEntries(Object.entries(embeddedLanguages).filter(([scope]) =>
            scope.startsWith("meta.embedded.block.code."))), expectedLanguages, rootScope);
    }
});
