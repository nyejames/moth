const assert = require('node:assert/strict');
const { mkdir, mkdtemp, rm, symlink, writeFile } = require('node:fs/promises');
const Module = require('node:module');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const test = require('node:test');
const { Parser, Query, Tree } = require('web-tree-sitter');

const dist = resolve(__dirname, '../../dist');
const assets = join(dist, 'assets');
const registry = require(join(dist, 'runtime/registry.json'));
const languages = Object.keys(registry).filter(id => registry[id].symbol);

class SemanticTokensLegend {
    constructor(tokenTypes, tokenModifiers) {
        this.tokenTypes = tokenTypes;
        this.tokenModifiers = tokenModifiers;
    }
}

class SemanticTokensBuilder {
    entries = [];
    push(line, start, length, type, modifiers) { this.entries.push({ line, start, length, type, modifiers }); }
    build() { return this.entries; }
}

function loadDocuments() {
    const load = Module._load;
    Module._load = function (id, ...args) {
        return id === 'vscode' ? { SemanticTokensBuilder, SemanticTokensLegend } : load.call(this, id, ...args);
    };
    try {
        return require(join(dist, 'documents.js'));
    } finally {
        Module._load = load;
    }
}

const { createDocuments, semanticLegend } = loadDocuments();
const neverCancelled = { isCancellationRequested: false };

class Document {
    version = 0;
    isClosed = false;

    constructor(languageId, source) {
        this.languageId = languageId;
        this.replace(source);
    }

    replace(source) {
        ++this.version;
        this.source = source;
        this.lines = source.split('\n');
    }

    getText() { return this.source; }

    positionAt(offset) {
        let line = 0;
        while (offset > this.lines[line].length) offset -= this.lines[line++].length + 1;
        return { line, character: Math.min(offset, this.lineAt(line).range.end.character) };
    }

    lineAt(line) {
        const length = this.lines[line].replace(/\r$/, '').length;
        return { range: { end: { character: length } } };
    }
}

function apply(documents, document, source, changes) {
    document.replace(source);
    documents.change({ document, contentChanges: changes });
}

function capture(document, tokens, context, spelling, type, modifiers = 0) {
    const contextStart = document.source.indexOf(context);
    assert.ok(contextStart >= 0 && context.includes(spelling), context);
    const { line, character } = document.positionAt(contextStart + context.indexOf(spelling));
    assert.ok(tokens.some(token => token.line === line && token.start === character && token.length === spelling.length &&
        token.type === semanticLegend.tokenTypes.indexOf(type) && token.modifiers === modifiers),
    `missing ${type} capture for '${spelling}' at ${line}:${character}`);
}

function unpainted(document, tokens, context, spelling) {
    const contextStart = document.source.indexOf(context);
    assert.ok(contextStart >= 0 && context.includes(spelling), context);
    const { line, character } = document.positionAt(contextStart + context.indexOf(spelling));
    assert.ok(tokens.every(token => token.line !== line || token.start >= character + spelling.length ||
        token.start + token.length <= character), `unexpected semantic paint for '${spelling}' at ${line}:${character}`);
}

function checkIntervals(document, tokens) {
    let lastLine = 0;
    let lastEnd = 0;
    for (const { line, start, length } of tokens) {
        assert.ok(line > lastLine || (line === lastLine && start >= lastEnd), 'tokens overlap or are unsorted');
        assert.ok(length > 0 && start + length <= document.lineAt(line).range.end.character, 'token crosses a line ending');
        lastLine = line;
        lastEnd = start + length;
    }
}

function traceWasm(t) {
    const parsed = [];
    const edited = new Map();
    const deletedTrees = [];
    const parsers = [];
    const deletedParsers = [];
    const deletedQueries = [];
    const parse = Parser.prototype.parse;
    const edit = Tree.prototype.edit;
    const deleteTree = Tree.prototype.delete;
    const setLanguage = Parser.prototype.setLanguage;
    const deleteParser = Parser.prototype.delete;
    const deleteQuery = Query.prototype.delete;
    t.mock.method(Parser.prototype, 'setLanguage', function (language) {
        parsers.push(this);
        return setLanguage.call(this, language);
    });
    t.mock.method(Parser.prototype, 'parse', function (source, previous, options) {
        const result = parse.call(this, source, previous, options);
        parsed.push({ parser: this, previous, tree: result, ranges: options?.includedRanges });
        return result;
    });
    t.mock.method(Tree.prototype, 'edit', function (change) {
        if (!edited.has(this)) edited.set(this, []);
        edited.get(this).push(change);
        return edit.call(this, change);
    });
    t.mock.method(Tree.prototype, 'delete', function () {
        deletedTrees.push(this);
        return deleteTree.call(this);
    });
    t.mock.method(Parser.prototype, 'delete', function () {
        deletedParsers.push(this);
        return deleteParser.call(this);
    });
    t.mock.method(Query.prototype, 'delete', function () {
        deletedQueries.push(this);
        return deleteQuery.call(this);
    });
    return { parsed, edited, deletedTrees, parsers, deletedParsers, deletedQueries };
}

function checkDeleted(all, deleted) {
    assert.equal(deleted.length, all.length, 'every allocated resource must be deleted once');
    const released = new Set(deleted);
    assert.equal(released.size, deleted.length, 'a resource was deleted twice');
    assert.ok(all.every(resource => released.has(resource)), 'an allocation was not deleted');
}

const original = '😀 lead\r\n[$html: <article data-theme="pré[theme]fix">raw</article>]\r\n' +
    '[$css: p { margin: 2rem; }]\r\n**Details** and @./help (Read more)\r\n';

test('UTF-16 CRLF batches reuse the root and rebuild guests; single edits reuse both', async t => {
    const trace = traceWasm(t);
    const reports = [];
    const documents = await createDocuments(assets, message => reports.push(message));
    t.after(() => documents.dispose());
    assert.deepEqual(reports, []);
    assert.equal(trace.parsers.length, languages.length);

    const document = new Document('mtf', original);
    const first = documents.tokens(document, neverCancelled);
    assert.ok(first.length);
    assert.strictEqual(documents.tokens(document, neverCancelled), first);
    checkIntervals(document, first);
    capture(document, first, '<article data-theme', 'article', 'type');
    capture(document, first, '<article data-theme', 'data-theme', 'property');
    capture(document, first, 'pré[theme]fix', 'pré', 'string');
    capture(document, first, 'pré[theme]fix', 'theme', 'variable');
    capture(document, first, 'pré[theme]fix', 'fix', 'string');
    capture(document, first, '2rem', '2', 'number');
    capture(document, first, '2rem', 'rem', 'type');
    capture(document, first, '@./help (Read more)', './help', 'string', 1 << semanticLegend.tokenModifiers.indexOf('documentation'));
    unpainted(document, first, '**Details**', '**Details**');
    unpainted(document, first, '>raw</article>', 'raw');

    const beforeBatch = trace.parsed.length;
    const root = trace.parsed.find(({ ranges }) => !ranges);
    const html = trace.parsed.find(({ ranges }) => ranges &&
        original.slice(ranges[0].startIndex, ranges[0].endIndex).includes('<article'));
    assert.ok(root && html);
    const bodyEdit = original.indexOf('fix');
    const nextSource = original.replace('lead', 'lead\r\nnote').replace('fix', 'tail');
    apply(documents, document, nextSource, [
        { rangeOffset: 3, rangeLength: 4, text: 'lead\r\nnote' },
        { rangeOffset: bodyEdit, rangeLength: 3, text: 'tail' },
    ]);
    const bodyColumn = bodyEdit - original.indexOf('\n') - 1;
    const normalised = [{
        startIndex: bodyEdit, oldEndIndex: bodyEdit + 3, newEndIndex: bodyEdit + 4,
        startPosition: { row: 1, column: bodyColumn }, oldEndPosition: { row: 1, column: bodyColumn + 3 },
        newEndPosition: { row: 1, column: bodyColumn + 4 },
    }, {
        startIndex: 3, oldEndIndex: 7, newEndIndex: 13,
        startPosition: { row: 0, column: 3 }, oldEndPosition: { row: 0, column: 7 },
        newEndPosition: { row: 1, column: 4 },
    }];
    assert.deepEqual(trace.edited.get(root.tree), normalised);
    assert.ok(trace.parsed.slice(beforeBatch).some(call => call.parser === root.parser && call.previous === root.tree));
    assert.ok(trace.deletedTrees.includes(root.tree));
    assert.equal(trace.edited.has(html.tree), false);
    assert.ok(trace.deletedTrees.includes(html.tree));
    const batchGuests = trace.parsed.slice(beforeBatch).filter(call => call.ranges);
    const batchHtml = batchGuests.find(call => call.parser === html.parser);
    assert.ok(batchHtml);
    assert.ok(batchGuests.every(call => call.previous === null), 'a multi-range batch must rebuild every guest');

    const incremental = documents.tokens(document, neverCancelled);
    checkIntervals(document, incremental);
    capture(document, incremental, 'pré[theme]tail', 'tail', 'string');
    assert.deepEqual(documents.tokens(new Document('mtf', nextSource), neverCancelled), incremental);
    const beforeSingle = trace.parsed.length;
    const finalSource = nextSource.replace('tail', 'finish');
    const finalOffset = nextSource.indexOf('tail');
    apply(documents, document, finalSource, [{ rangeOffset: finalOffset, rangeLength: 4, text: 'finish' }]);
    assert.ok(trace.parsed.slice(beforeSingle).some(call => call.parser === html.parser && call.previous === batchHtml.tree));
    assert.equal(trace.edited.get(batchHtml.tree).length, 1);
    assert.ok(trace.deletedTrees.includes(batchHtml.tree));
    const current = documents.tokens(document, neverCancelled);
    capture(document, current, 'pré[theme]finish', 'finish', 'string');
    const other = new Document('mtf', finalSource);
    assert.deepEqual(documents.tokens(other, neverCancelled), current);
    const retained = documents.root(document, neverCancelled).tree;
    document.isClosed = true;
    documents.close(document);
    assert.ok(trace.deletedTrees.includes(retained));
    assert.equal(documents.tokens(document, neverCancelled), undefined);
    assert.deepEqual(documents.tokens(other, neverCancelled), current);
    assert.equal(trace.parsers.length, languages.length, 'multiple documents must share the loaded parser set');

    documents.dispose();
    checkDeleted(trace.parsed.map(call => call.tree), trace.deletedTrees);
    checkDeleted(trace.parsers, trace.deletedParsers);
    assert.equal(new Set(trace.deletedQueries).size, languages.length);
    assert.equal(documents.root(other, neverCancelled), undefined);
});

test('local invalid annotations and TOML keys keep their precise syntactic roles', async t => {
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());
    const moth = new Document('moth', '$doc "Attached"\nvalue = true\n\n$doc "Detached"\n\nother = false\n');
    const mothTokens = documents.tokens(moth, neverCancelled);
    capture(moth, mothTokens, '$doc "Attached"', '$doc', 'decorator');
    capture(moth, mothTokens, '$doc "Detached"', '$doc', 'operator');
    capture(moth, mothTokens, '$doc "Detached"', '"Detached"', 'string');
    capture(moth, mothTokens, 'other = false', 'other', 'variable');

    const mtf = new Document('mtf', '[$code "toml":\ncolour = "blue"\n"gains" = 2\ncluster.\'part\' = true\n]');
    const guestTokens = documents.tokens(mtf, neverCancelled);
    capture(mtf, guestTokens, 'colour = "blue"', 'colour', 'property');
    unpainted(mtf, guestTokens, 'colour = "blue"', ' ');
    capture(mtf, guestTokens, 'colour = "blue"', '"blue"', 'string');
    capture(mtf, guestTokens, '"gains" = 2', '"gains"', 'property');
    capture(mtf, guestTokens, 'cluster.\'part\'', 'cluster', 'property');
    capture(mtf, guestTokens, 'cluster.\'part\'', '\'part\'', 'property');
});

test('cancelled and superseded results are not published or cached', async t => {
    const trace = traceWasm(t);
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());
    const document = new Document('mon', '(value = 1)');
    const token = { isCancellationRequested: true };
    assert.equal(documents.tokens(document, token), undefined);
    assert.equal(documents.root(document, token), undefined);
    assert.equal(trace.parsed.length, 0);

    const build = SemanticTokensBuilder.prototype.build;
    const cancellation = t.mock.method(SemanticTokensBuilder.prototype, 'build', function () {
        token.isCancellationRequested = true;
        return build.call(this);
    });
    token.isCancellationRequested = false;
    assert.equal(documents.tokens(document, token), undefined);
    assert.equal(cancellation.mock.callCount(), 1);
    cancellation.mock.restore();

    // Simulate a newer version arriving just before publication, with the
    // change event not yet delivered. Synchronous callers then must parse fresh.
    const stale = t.mock.method(SemanticTokensBuilder.prototype, 'build', function () {
        document.replace('(value = 42)');
        return build.call(this);
    });
    assert.equal(documents.tokens(document, neverCancelled), undefined);
    assert.equal(stale.mock.callCount(), 1, 'cancelled rendering must not populate the token cache');
    stale.mock.restore();
    capture(document, documents.tokens(document, neverCancelled), '= 42', '42', 'number');
    assert.equal(trace.parsed.length, 2);
    assert.equal(trace.parsed[1].previous, null);
    assert.ok(trace.deletedTrees.includes(trace.parsed[0].tree));
});

test('missing root and guest Wasm and an invalid query report once while healthy syntax still works', async t => {
    const trace = traceWasm(t);
    const scratch = await mkdtemp(join(tmpdir(), 'moth-vscode-assets-'));
    t.after(() => rm(scratch, { recursive: true, force: true }));
    await mkdir(join(scratch, 'wasm'));
    await mkdir(join(scratch, 'queries'));
    for (const id of languages) {
        if (id !== 'mon' && id !== 'html') {
            const wasm = `wasm/tree-sitter-${id}.wasm`;
            await symlink(join(assets, wasm), join(scratch, wasm));
        }
        const query = `queries/${id}.scm`;
        if (id === 'css') await writeFile(join(scratch, query), '(not_a_css_node) @property');
        else await symlink(join(assets, query), join(scratch, query));
    }
    const reports = [];
    const documents = await createDocuments(scratch, message => reports.push(message));
    t.after(() => documents.dispose());
    assert.equal(reports.length, 3);
    for (const file of ['wasm/tree-sitter-mon.wasm', 'wasm/tree-sitter-html.wasm', 'queries/css.scm']) {
        assert.ok(reports.some(message => message.includes(file) && message.includes('npm run build')));
    }
    assert.equal(trace.parsers.length, languages.length - 2);
    assert.equal(trace.deletedParsers.length, 1, 'roll back the parser allocated before the failed CSS query');
    assert.equal(documents.root(new Document('mon', '(value = 1)'), neverCancelled), undefined);
    assert.ok(documents.root(new Document('moth', 'value = 1'), neverCancelled));
    const document = new Document('mtf', '[$html: <p>Text</p>] [$css: p { margin: 2rem; }] [$code "json": {"n": 7}]');
    const tokens = documents.tokens(document, neverCancelled);
    capture(document, tokens, '"n": 7', '"n"', 'property');
    capture(document, tokens, ' <p>Text</p>', ' <p>Text</p>', 'string');
    capture(document, tokens, ' p { margin: 2rem; }', ' p { margin: 2rem; }', 'string');
    document.replace(document.source + ' tail');
    documents.tokens(document, neverCancelled);
    assert.equal(reports.length, 3, 'missing components must not be reported again on use');

    documents.dispose();
    checkDeleted(trace.parsers, trace.deletedParsers);
    assert.equal(new Set(trace.deletedQueries).size, languages.length - 3);
});
