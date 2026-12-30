const assert = require("node:assert/strict");
const { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const vscode = require("vscode");
const { connectInspector, until } = require("./inspector.cjs");

const commands = vscode.commands;
const fixtures = path.join(__dirname, "..", "..", "..", "tests", "fixtures");
const fixture = name => readFileSync(path.join(fixtures, name), "utf8");

function offsetOf(document, text, after = "") {
    const source = document.getText();
    const start = after ? source.indexOf(after) : 0;
    assert.ok(start >= 0, after);
    const offset = source.indexOf(text, start + after.length);
    assert.ok(offset >= 0, text);
    return offset;
}

async function semantic(document) {
    const legend = await commands.executeCommand("vscode.provideDocumentSemanticTokensLegend", document.uri);
    const result = await commands.executeCommand("vscode.provideDocumentSemanticTokens", document.uri);
    assert.ok(legend && result?.data.length, document.uri.toString());
    let line = 0;
    let column = 0;
    let end = 0;
    const ranges = [];
    for (let i = 0; i < result.data.length; i += 5) {
        const [rows, cols, length, type, bits] = result.data.subarray(i, i + 5);
        line += rows;
        column = rows ? cols : column + cols;
        assert.ok(length && column + length <= document.lineAt(line).text.length, "single-line UTF-16 range");
        const start = document.offsetAt(new vscode.Position(line, column));
        assert.ok(start >= end, "sorted, non-overlapping tokens");
        end = start + length;
        ranges.push({ start, end, type: legend.tokenTypes[type],
            modifiers: legend.tokenModifiers.filter((_, j) => (bits & (1 << j)) !== 0) });
    }
    return ranges;
}

function expectToken(document, tokens, text, type, after = "", modifiers = []) {
    const start = offsetOf(document, text, after);
    assert.deepEqual(tokens.find(token => token.start === start), {
        start, end: start + text.length, type, modifiers,
    }, `${path.basename(document.fileName)}: ${text} after ${after}`);
}

function rangePair(range) {
    return [range.start.line, range.start.character, range.end.line, range.end.character];
}

async function testStructure(open) {
    const source = await open("structure.moth", [
        "DISPLAY_TEXT = {", "    must NOT_FAIL,", "    caption String,", "    display {This -> String},", "}",
        "run {:", "    $region region", "    {", "        message = [:-- {brace};", "            [name]", "        ]", "    }", "}",
        "scores [String -> I32] = [->]", "count = scores.length()", "",
    ].join("\n"));
    const mtf = await open("structure.mtf", "😀 [$md:\r\n  [from item] [name]\r\n]\r\n");
    const objects = await open("structure.mon", "first = (\n  x = 1,\n), second = (\n  y = 2,\n)\n");
    const broken = await open("broken.mon", "bad = (\n    item = [\n        1,\n    ],\n");
    const fold = async document => (await commands.executeCommand("vscode.executeFoldingRangeProvider", document.uri))
        .map(({ start, end }) => [start, end]);
    assert.deepEqual(await fold(source), [[0, 3], [5, 11], [7, 10], [8, 9]]);
    assert.deepEqual(await fold(mtf), [[0, 1]]);
    assert.deepEqual(await fold(objects), [[0, 1], [2, 3]]);
    assert.deepEqual(await fold(broken), [[1, 2]]);
    const symbols = async document => commands.executeCommand("vscode.executeDocumentSymbolProvider", document.uri);
    const summarize = values => values.map(({ name, children }) => [name, summarize(children)]);
    const sourceSymbols = await symbols(source);
    assert.deepEqual(summarize(sourceSymbols), [["DISPLAY_TEXT", [["caption", []], ["display", []]]],
        ["run", [["message", []]]], ["scores", []], ["count", []]]);
    assert.deepEqual(sourceSymbols[0].children.map(({ kind }) => kind), [vscode.SymbolKind.Field, vscode.SymbolKind.Method]);
    expectToken(source, await semantic(source), "length", "method", "scores.");
    assert.deepEqual(summarize(await symbols(objects)), [["first", [["x", []]]], ["second", [["y", []]]]]);
    const [template] = await symbols(mtf);
    assert.equal(template.name, "$md");
    assert.deepEqual(rangePair(template.selectionRange), [0, 4, 0, 7]);
    const [name] = await commands.executeCommand("vscode.executeSelectionRangeProvider", mtf.uri, [new vscode.Position(1, 17)]);
    assert.deepEqual(rangePair(name.range), [1, 15, 1, 19]);
    assert.deepEqual(rangePair(name.parent.range), [1, 14, 1, 20]);
    const [value] = await commands.executeCommand("vscode.executeSelectionRangeProvider", objects.uri, [new vscode.Position(3, 6)]);
    assert.deepEqual(rangePair(value.range), [3, 6, 3, 7]);
    assert.deepEqual(rangePair(value.parent.range), [3, 2, 3, 7]);
    const separated = await open("peer-symbols.mtf", "[$md:one] [:[from item]]\n");
    assert.deepEqual(summarize(await symbols(separated)), [["$md", []], ["item", []]]);
    const multiline = await open("multiline-key.mon", 'entries = [\r\n    "north\r\nsouth" -> (flag = true),\r\n]\r\n');
    const [entries] = await symbols(multiline);
    const [key] = entries.children;
    assert.equal(key.name, '"north\\r\\nsouth"');
    assert.equal(multiline.getText(key.selectionRange), '"north\r\nsouth"');
    assert.deepEqual(rangePair(key.selectionRange), [1, 4, 2, 6]);
    assert.equal(key.children[0].name, "flag");
}

async function testInspection(document, source, mon, raw, guestList, probes, inspector) {
    const observations = [];
    const semanticSetting = vscode.workspace.getConfiguration("editor.semanticHighlighting");
    const workbench = vscode.workspace.getConfiguration("workbench");
    async function inspect(editor, text, after, type, scope, language) {
        const position = editor.document.positionAt(offsetOf(editor.document, text, after));
        editor.selection = new vscode.Selection(position, position);
        editor.revealRange(new vscode.Range(position, position));
        await commands.executeCommand("editor.action.inspectTMScopes");
        await until(inspector.read, data => data && data.text === text &&
            data["semantic token type"] === type && data["textmate scopes"]?.includes(scope) &&
            data.language === language &&
            (data["textmate token"]?.replace(/ \(\d+\)$/, "") ?? data.text) === text,
        `${text} (${type ?? 'TextMate only'}, ${scope})`);
        await commands.executeCommand("editor.action.inspectTMScopes");
        await until(inspector.read, data => data === null, "Inspector closes between native observations");
    }
    for (const [setting, theme, enabled] of [[false, "Dark+", false], [true, "Dark+", true],
        ["configuredByTheme", "Default High Contrast Light", false], ["configuredByTheme", "Dark+", true]]) {
        await workbench.update("colorTheme", theme, vscode.ConfigurationTarget.Global);
        await semanticSetting.update("enabled", setting, vscode.ConfigurationTarget.Global);
        const sourceEditor = await vscode.window.showTextDocument(source, { preview: false });
        await inspect(sourceEditor, "assert", "Error!\n:\n    ", enabled ? "function" : undefined, "support.function.builtin.moth", "moth");
        const monEditor = await vscode.window.showTextDocument(mon, { preview: false });
        await inspect(monEditor, "true", "\n    ready", enabled ? "keyword" : undefined, "constant.language.boolean.mon", "mon");
        const editor = await vscode.window.showTextDocument(document, { preview: false });
        await inspect(editor, "article", "[$html:<", enabled ? "type" : undefined, "entity.name.tag.html", "html");
        await inspect(editor, "pré", 'data-theme="', enabled ? "string" : undefined, "string.quoted.double.html", "html");
        await inspect(editor, "paint", 'data-theme="pré[@site ', enabled ? "function" : undefined,
            "meta.embedded.inline.moth", "moth");
        await inspect(editor, "theme", 'data-theme="pré[@site paint(', enabled ? "variable" : undefined,
            "meta.embedded.inline.moth", "moth");
        await inspect(editor, "fix", 'data-theme="pré[@site paint(theme)]', enabled ? "string" : undefined,
            "string.quoted.double.html", "html");
        await inspect(editor, "color", '[$css "inline": ', enabled ? "property" : undefined, "support.type.property-name.css", "css");
        const listingEditor = await vscode.window.showTextDocument(guestList, { preview: false });
        await inspect(listingEditor, "enabled", '[$code "toml":', enabled ? "property" : undefined,
            "support.type.property-name.toml", "moth-toml");
        await inspect(listingEditor, "true", "enabled = ", enabled ? "keyword" : undefined,
            "constant.language.boolean.toml", "moth-toml");
        for (const [probe, guest, after, type, scope, language, beforeClose] of probes) {
            const probeEditor = await vscode.window.showTextDocument(probe, { preview: false });
            await inspect(probeEditor, guest, after, enabled ? type : undefined, scope, language);
            await inspect(probeEditor, "]", beforeClose, enabled ? "operator" : undefined,
                "punctuation.section.template.end.moth", "moth");
            await inspect(probeEditor, "healthy", "\n", enabled ? "variable" : undefined, "variable.other.moth", "moth");
        }
        observations.push(`Scope inspector: ${setting}, ${theme}: guest boundaries recover to Moth, including adjacent HTML interpolation and TOML scopes`);
    }
    const rawEditor = await vscode.window.showTextDocument(raw, { preview: false });
    await semanticSetting.update("enabled", false, vscode.ConfigurationTarget.Global);
    const position = raw.positionAt(offsetOf(raw, "-- ordinary"));
    rawEditor.selection = new vscode.Selection(position, position);
    const original = raw.getText();
    await commands.executeCommand("editor.action.commentLine");
    await commands.executeCommand("editor.action.blockComment");
    assert.equal(raw.getText(), original, "native Moth comment commands do not edit raw text");
    const literalBrace = raw.positionAt(offsetOf(raw, "{", "-- ordinary "));
    rawEditor.selection = new vscode.Selection(literalBrace, literalBrace);
    await commands.executeCommand("editor.action.jumpToBracket");
    const literalClose = raw.positionAt(offsetOf(raw, "}", "[text] "));
    assert.ok(!rawEditor.selection.active.isEqual(literalClose), "raw braces are not a Moth bracket pair");
    return observations;
}

async function testSourceEditing() {
    const text = "if ready {}";
    const document = await vscode.workspace.openTextDocument({ language: "moth", content: text });
    const editor = await vscode.window.showTextDocument(document);
    editor.options = { insertSpaces: true, tabSize: 4 };
    editor.selection = new vscode.Selection(0, 9, 0, 9);
    await commands.executeCommand("editor.action.jumpToBracket");
    assert.equal(editor.selection.active.character, 10, "authored source braces match");
    editor.selection = new vscode.Selection(0, 10, 0, 10);
    await commands.executeCommand("type", { text: "\n" });
    assert.equal(document.getText(), "if ready {\n    \n}", "native Enter indents between authored source braces");
    await commands.executeCommand("workbench.action.revertAndCloseActiveEditor");
}

async function run() {
    const profile = process.env.MOTH_VSCODE_TEST_PROFILE;
    assert.ok(profile, "expected a private VS Code profile");
    const harnessId = "moth-test.installed-moth-test";
    const harness = vscode.extensions.getExtension(harnessId);
    assert.ok(harness, "private VS Code test harness");
    // Read the storage location reported by the running host before any
    // ConfigurationTarget.Global updates.
    const storage = await harness.activate();
    assert.equal(storage.fsPath, path.join(profile, "user-data", "User", "globalStorage", harnessId),
        "VS Code selected the private user data directory");

    const directory = mkdtempSync(path.join(os.tmpdir(), "moth-host-documents-"));
    let inspector;
    try {
        const installed = vscode.extensions.getExtension("Nye.moth-highligher");
        assert.ok(installed, "locally installed development VSIX");
        assert.equal(path.dirname(realpathSync(installed.extensionPath)), path.join(profile, "extensions"),
            "VS Code loaded the VSIX from the private extensions directory");
        assert.match(readFileSync(path.join(installed.extensionPath, "TOML-LICENSE"), "utf8"), /MIT License/);
        await installed.activate();
        assert.ok(installed.isActive);
        const open = (name, text) => {
            const file = path.join(directory, name);
            writeFileSync(file, text);
            return vscode.workspace.openTextDocument(vscode.Uri.file(file));
        };
        // Exercise a cold root-only provider before any embedded body is selected.
        const mon = await open("preferences.mon", "settings = (\n    name = \"Café 🦋\",\n    ready = true,\n)\n");
        const monTokens = await semantic(mon);
        expectToken(mon, monTokens, "ready", "property", "\n    name");
        const source = await open("source.moth", fixture("source-structure.moth"));
        // Unlike workspace.openTextDocument, opening the workbench editor
        // does not leave a timed model reference alive after the tab closes.
        const mixedFile = path.join(directory, "mixed.mtf");
        writeFileSync(mixedFile, fixture("mixed-templates.mtf").replaceAll("\n", "\r\n"));
        const mixedUri = vscode.Uri.file(mixedFile);
        const openMixed = async () => {
            await commands.executeCommand("vscode.open", mixedUri, { preview: false });
            const editor = vscode.window.activeTextEditor;
            assert.equal(editor?.document.uri.toString(), mixedUri.toString());
            return editor.document;
        };
        const mixed = await openMixed();
        const guestList = await open("listings.mtf", fixture("code-listings.mtf"));
        const raw = await open("raw.moth", "run {:\n    line = [$raw:\n-- ordinary { [text] }\n]\n}\n");
        const probes = [
            [await open("css-final-value.moth", 'body = [$css "inline": color: red]\nhealthy = true\n'),
                "red", "color: ", "property", "support.constant.color.w3c-standard-color-name.css", "css", "red"],
            [await open("incomplete-tag.moth", 'body = [$html:\n<div data-v="prefix[name]"]\nhealthy = true\n'),
                "prefix", 'data-v="', "string", "string.quoted.double.html", "html", 'name]"'],
            [await open("markdown-final-line.moth", 'body = [$code "markdown":\nx]\nhealthy = true\n'),
                "x", "\n", undefined, "meta.paragraph.markdown", "markdown", "\nx"],
            [await open("adjacent-tag.moth", "body = [$html:<div[attrs]>]\nhealthy = true\n"),
                "attrs", "<div[", "variable", "meta.embedded.inline.moth", "moth", ">"],
        ];
        assert.deepEqual([source.languageId, mixed.languageId, mon.languageId], ["moth", "mtf", "mon"]);
        const sourceTokens = await semantic(source);
        expectToken(source, sourceTokens, "DISPLAY_TEXT", "interface");
        expectToken(source, sourceTokens, "assert", "function", "Error!\n:\n    ", ["defaultLibrary"]);
        const mixedBefore = await semantic(mixed);
        expectToken(mixed, mixedBefore, "article", "type", "[$html:<");
        expectToken(mixed, mixedBefore, "pré", "string", 'data-theme="');
        expectToken(mixed, mixedBefore, "theme", "variable", 'data-theme="pré[');
        expectToken(mixed, mixedBefore, "fix", "string", 'data-theme="pré[theme]');
        expectToken(mixed, mixedBefore, "padding", "property", '[$css "inline":');
        const listings = await semantic(guestList);
        expectToken(guestList, listings, "enabled", "property", '[$code "toml":');
        expectToken(guestList, listings, "const", "keyword", '[$code "javascript":');
        expectToken(guestList, listings, "42", "number", 'const answer = ');
        expectToken(guestList, listings, "SELECT", "keyword", '[$code "sql":');
        expectToken(guestList, listings, "inline", "string", "continued `", ["documentation"]);
        const mixedEditor = await vscode.window.showTextDocument(mixed, { preview: false });
        const positions = [offsetOf(mixed, "[class_name]"), offsetOf(mixed, "[keep]")];
        const theme = offsetOf(mixed, "theme", 'data-theme="pré[');
        assert.equal(await mixedEditor.edit(edit => {
            edit.replace(new vscode.Range(mixed.positionAt(positions[0] + 1), mixed.positionAt(positions[0] + 11)), "renamed");
            edit.insert(mixed.positionAt(positions[1] + 1), "moved_");
            edit.replace(new vscode.Range(mixed.positionAt(theme), mixed.positionAt(theme + "theme".length)), "@site paint(theme)");
        }), true);
        const edited = await semantic(mixed);
        expectToken(mixed, edited, "renamed", "variable", 'class="[');
        expectToken(mixed, edited, "moved_keep", "variable", "<footer>[");
        assert.deepEqual(await semantic(source), sourceTokens, "second document keeps its own unchanged tree");
        assert.deepEqual(await semantic(mon), monTokens, "third root remains available");
        await mixed.save();
        let closed = false;
        const listener = vscode.workspace.onDidCloseTextDocument(document => { if (document === mixed) closed = true; });
        try {
            await commands.executeCommand("workbench.action.closeActiveEditor");
            await until(() => closed, Boolean, "Workbench closed the MTF document, not only its editor tab");
            assert.ok(mixed.isClosed);
        } finally {
            listener.dispose();
        }
        const reopened = await openMixed();
        assert.notEqual(reopened, mixed);
        assert.deepEqual(await semantic(reopened), edited, "fresh-open tokens match incremental tokens");
        await testStructure(open);
        await testSourceEditing();
        inspector = await connectInspector(process.env.MOTH_VSCODE_INSPECT_PORT);
        const observations = await testInspection(reopened, source, mon, raw, guestList, probes, inspector);
        writeFileSync(process.env.MOTH_VSCODE_HOST_RECEIPT,
            ["Installed VSIX: all formats, guest highlighting, incremental reopen and structural providers passed.",
                "Profile isolation: host reported private user data and installed extension paths.",
                ...observations, ""].join("\n"));
    } finally {
        inspector?.close();
        rmSync(directory, { recursive: true, force: true });
    }
}

exports.run = run;
