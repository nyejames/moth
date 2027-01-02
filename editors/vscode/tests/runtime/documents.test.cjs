const assert = require('node:assert/strict');
const { mkdir, mkdtemp, readFile, rm, symlink, writeFile } = require('node:fs/promises');
const Module = require('node:module');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const test = require('node:test');
const { Language, Parser, Query, Tree } = require('web-tree-sitter');

const dist = resolve(__dirname, '../../dist');
const assets = join(dist, 'assets');
const roots = ['moth', 'mtf', 'mon'];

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
    const loads = [];
    const queried = [];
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
    const load = Language.load;
    const captures = Query.prototype.captures;
    t.mock.method(Language, 'load', function (file) {
        loads.push(file.match(/tree-sitter-(.+)\.wasm$/)?.[1]);
        return load.call(this, file);
    });
    t.mock.method(Query.prototype, 'captures', function (...args) {
        queried.push(this);
        return captures.apply(this, args);
    });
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
    return { loads, queried, parsed, edited, deletedTrees, parsers, deletedParsers, deletedQueries };
}

function checkDeleted(all, deleted) {
    assert.equal(deleted.length, all.length, 'every allocated resource must be deleted once');
    const released = new Set(deleted);
    assert.equal(released.size, deleted.length, 'a resource was deleted twice');
    assert.ok(all.every(resource => released.has(resource)), 'an allocation was not deleted');
}

test('Wasm semantic tokens keep escaped Char delimiters separate from arm punctuation', async t => {
    const source = await readFile(join(__dirname, '../../../tests/fixtures/character-arms.moth'), 'utf8');
    const document = new Document('moth', source);
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());

    const tokens = await documents.tokens(document, neverCancelled);
    checkIntervals(document, tokens);
    const slashArm = String.raw`case ch is '\\':`;
    capture(document, tokens, slashArm, String.raw`\\`, 'operator');
    capture(document, tokens, String.raw`\\':`, "'", 'string');
    capture(document, tokens, slashArm, ':', 'operator');
    // The later keyword and colon must still be code, including the colon
    // after an astral character whose UTF-16 width differs from its UTF-8 width.
    const unicodeArm = "case ch is '🦋':";
    capture(document, tokens, unicodeArm, 'case', 'keyword');
    capture(document, tokens, unicodeArm, "'🦋'", 'string');
    capture(document, tokens, unicodeArm, ':', 'operator');
    capture(document, tokens, "ending #= ['é'", "'é'", 'string');
});

const original = '😀 lead\r\n[$html: <article data-theme="pré[@site paint(theme)]fix">raw</article>]\r\n' +
    '[$css: p { margin: 2rem; }]\r\n**Details** and @./help (Read more)\r\n[(caption)] [(incomplete]\r\n';

test('UTF-16 CRLF batches reuse the root and rebuild guests; single edits reuse both', async t => {
    const trace = traceWasm(t);
    const reports = [];
    const documents = await createDocuments(assets, message => reports.push(message));
    t.after(() => documents.dispose());
    assert.deepEqual(reports, []);
    assert.deepEqual(trace.loads, roots);
    const mon = new Document('mon', '(ready = true)');
    capture(mon, await documents.tokens(mon, neverCancelled), '= true', 'true', 'keyword');
    assert.deepEqual(trace.loads, roots, 'MON must not request off-path Wasm such as SQL');

    const document = new Document('mtf', original);
    const structure = documents.root(document, neverCancelled);
    assert.ok(structure);
    assert.deepEqual(trace.loads, roots);
    assert.equal(trace.queried.length, 1, 'structural access must not query guests');
    assert.ok(trace.parsed.every(call => !call.ranges), 'structural access must not parse guests');
    const first = await documents.tokens(document, neverCancelled);
    assert.ok(first.length);
    assert.strictEqual(await documents.tokens(document, neverCancelled), first);
    assert.equal(documents.snapshots.get(document).guests.captures, undefined);
    assert.deepEqual(trace.loads.slice(roots.length).sort(), ['css', 'html', 'moth-markdown']);
    checkIntervals(document, first);
    capture(document, first, '<article data-theme', 'article', 'type');
    capture(document, first, '<article data-theme', 'data-theme', 'property');
    capture(document, first, 'pré[@site paint(theme)]fix', 'pré', 'string');
    capture(document, first, 'pré[@site paint(theme)]fix', '@site', 'namespace');
    capture(document, first, 'pré[@site paint(theme)]fix', 'paint', 'function');
    capture(document, first, 'pré[@site paint(theme)]fix', 'theme', 'variable');
    capture(document, first, 'pré[@site paint(theme)]fix', 'fix', 'string');
    capture(document, first, '2rem', '2', 'number');
    capture(document, first, '2rem', 'rem', 'type');
    capture(document, first, '@./help (Read more)', './help', 'string', 1 << semanticLegend.tokenModifiers.indexOf('documentation'));
    unpainted(document, first, '**Details**', '**Details**');
    unpainted(document, first, '>raw</article>', 'raw');
    capture(document, first, '[(caption)]', 'caption', 'variable');
    unpainted(document, first, '[(incomplete]', 'incomplete');

    const beforeBatch = trace.parsed.length;
    const beforeBatchQueries = trace.queried.length;
    const root = trace.parsed.find(({ tree }) => tree === structure.tree);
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
    assert.equal(trace.queried.length, beforeBatchQueries, 'editing must not run guest queries');
    assert.equal(trace.parsed.slice(beforeBatch).filter(call => call.ranges).length, 0);
    const incremental = await documents.tokens(document, neverCancelled);
    const batchGuests = trace.parsed.slice(beforeBatch).filter(call => call.ranges);
    const batchHtml = batchGuests.find(call => call.parser === html.parser);
    assert.ok(batchHtml);
    assert.ok(batchGuests.every(call => call.previous === null), 'a multi-range batch must rebuild every guest');

    checkIntervals(document, incremental);
    capture(document, incremental, ')]tail', 'tail', 'string');
    assert.deepEqual(await documents.tokens(new Document('mtf', nextSource), neverCancelled), incremental);
    const batchSession = documents.snapshots.get(document).guests.session;
    assert.equal(documents.snapshots.get(document).guests.captures, undefined);
    const beforeSingle = trace.parsed.length;
    const finalSource = nextSource.replace('tail', 'finish');
    const finalOffset = nextSource.indexOf('tail');
    apply(documents, document, finalSource, [{ rangeOffset: finalOffset, rangeLength: 4, text: 'finish' }]);
    assert.strictEqual(documents.snapshots.get(document).guests.session, batchSession);
    assert.equal(documents.snapshots.get(document).guests.captures, undefined);
    const pending = trace.parsed.slice(beforeSingle);
    assert.equal(pending.length, 1, 'only the root reparses before a token request');
    assert.ok(pending[0].previous, 'root still uses the previous tree');
    assert.equal(trace.edited.has(batchHtml.tree), false);
    assert.equal(trace.deletedTrees.includes(batchHtml.tree), false, 'one replayable guest snapshot is retained');
    const current = await documents.tokens(document, neverCancelled);
    assert.equal(documents.snapshots.get(document).guests.captures, undefined);
    assert.ok(trace.parsed.slice(beforeSingle).some(call => call.parser === html.parser && call.previous === batchHtml.tree));
    assert.equal(trace.edited.get(batchHtml.tree).length, 1);
    assert.ok(trace.deletedTrees.includes(batchHtml.tree));
    capture(document, current, ')]finish', 'finish', 'string');
    const other = new Document('mtf', finalSource);
    assert.deepEqual(await documents.tokens(other, neverCancelled), current);
    const beforeSkipped = trace.parsed.length;
    const skippedSource = finalSource.replace('finish', 'last');
    const skippedOffset = finalSource.indexOf('finish');
    apply(documents, document, skippedSource, [{ rangeOffset: skippedOffset, rangeLength: 6, text: 'last' }]);
    apply(documents, document, skippedSource.replace('last', 'done'), [{ rangeOffset: skippedOffset, rangeLength: 4, text: 'done' }]);
    assert.equal(trace.parsed.slice(beforeSkipped).filter(call => call.ranges).length, 0);
    capture(document, await documents.tokens(document, neverCancelled), ')]done', 'done', 'string');
    const rebuilt = trace.parsed.slice(beforeSkipped).filter(call => call.ranges);
    assert.ok(rebuilt.length && rebuilt.every(call => call.previous === null), 'two unrequested edits rebuild guests');
    const retained = documents.root(document, neverCancelled).tree;
    document.isClosed = true;
    documents.close(document);
    assert.equal(documents.snapshots.has(document), false);
    assert.ok(trace.deletedTrees.includes(retained));
    assert.equal(await documents.tokens(document, neverCancelled), undefined);
    assert.deepEqual(await documents.tokens(other, neverCancelled), current);
    assert.equal(trace.loads.length, roots.length + 3, 'multiple documents share the selected assets');

    documents.dispose();
    assert.equal(documents.snapshots.size, 0);
    checkDeleted(trace.parsed.map(call => call.tree), trace.deletedTrees);
    checkDeleted(trace.parsers, trace.deletedParsers);
    assert.equal(new Set(trace.deletedQueries).size, trace.loads.length);
    assert.equal(documents.root(other, neverCancelled), undefined);
});

test('local invalid annotations and TOML keys keep their precise syntactic roles', async t => {
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());
    const moth = new Document('moth', '$fast_math\nvalue = true\n\n$fast_math\n\nother = false\n');
    const mothTokens = await documents.tokens(moth, neverCancelled);
    capture(moth, mothTokens, '$fast_math\nvalue', '$fast_math', 'decorator');
    capture(moth, mothTokens, '$fast_math\n\nother', '$fast_math', 'operator');
    capture(moth, mothTokens, 'other = false', 'other', 'variable');

    const mtf = new Document('mtf', '[$code "toml":\ncolour = "blue"\n"gains" = 2\ncluster.\'part\' = true\n]');
    const guestTokens = await documents.tokens(mtf, neverCancelled);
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
    assert.equal(await documents.tokens(document, token), undefined);
    assert.equal(documents.root(document, token), undefined);
    assert.equal(trace.parsed.length, 0);

    const build = SemanticTokensBuilder.prototype.build;
    const cancellation = t.mock.method(SemanticTokensBuilder.prototype, 'build', function () {
        token.isCancellationRequested = true;
        return build.call(this);
    });
    token.isCancellationRequested = false;
    assert.equal(await documents.tokens(document, token), undefined);
    assert.equal(cancellation.mock.callCount(), 1);
    cancellation.mock.restore();

    // Simulate a newer version arriving just before publication, with the
    // change event not yet delivered. Synchronous callers then must parse fresh.
    const stale = t.mock.method(SemanticTokensBuilder.prototype, 'build', function () {
        document.replace('(value = 42)');
        return build.call(this);
    });
    assert.equal(await documents.tokens(document, neverCancelled), undefined);
    assert.equal(stale.mock.callCount(), 1, 'cancelled rendering must not populate the token cache');
    stale.mock.restore();
    capture(document, await documents.tokens(document, neverCancelled), '= 42', '42', 'number');
    assert.equal(trace.parsed.length, 2);
    assert.equal(trace.parsed[1].previous, null);
    assert.ok(trace.deletedTrees.includes(trace.parsed[0].tree));
});

test('cancellation before guest token publication preserves retry and single-edit reuse', async t => {
    const trace = traceWasm(t);
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());
    const source = '[$html: <p class="plain">Text</p>]';
    const document = new Document('mtf', source);
    const token = { isCancellationRequested: false };
    const build = SemanticTokensBuilder.prototype.build;
    let unpublished;
    const cancellation = t.mock.method(SemanticTokensBuilder.prototype, 'build', function () {
        token.isCancellationRequested = true;
        unpublished = build.call(this);
        return unpublished;
    });
    assert.equal(await documents.tokens(document, token), undefined);
    const cancelledTokens = unpublished;
    const editing = new Document('mtf', source);
    const beforeSecondRequest = trace.parsed.length;
    token.isCancellationRequested = false;
    assert.equal(await documents.tokens(editing, token), undefined);
    const previousHtml = trace.parsed.slice(beforeSecondRequest).find(({ ranges }) => ranges &&
        source.slice(ranges[0].startIndex, ranges[0].endIndex).includes('<p class'));
    assert.ok(previousHtml);
    cancellation.mock.restore();
    const snapshot = documents.snapshots.get(document);
    assert.equal(snapshot.tokens, undefined);
    assert.ok(snapshot.guests.captures.length, 'retry needs the guest captures');
    assert.equal(snapshot.selection, undefined, 'discovery is finished even though publication was cancelled');

    const parsed = trace.parsed.length;
    const retried = await documents.tokens(document, neverCancelled);
    assert.equal(trace.parsed.length, parsed, 'retry must not reparse the root or guests');
    assert.notStrictEqual(retried, cancelledTokens, 'the cancelled result was not cached');
    assert.deepEqual(retried, cancelledTokens);
    assert.deepEqual(retried, await documents.tokens(new Document('mtf', source), neverCancelled));
    capture(document, retried, '<p class', 'class', 'property');
    assert.equal(snapshot.guests.captures, undefined);

    const nextSource = source.replace('plain', 'bright');
    const beforeEdit = trace.parsed.length;
    apply(documents, editing, nextSource, [{ rangeOffset: source.indexOf('plain'), rangeLength: 5, text: 'bright' }]);
    const editedTokens = await documents.tokens(editing, neverCancelled);
    assert.ok(trace.parsed.slice(beforeEdit).some(call =>
        call.parser === previousHtml.parser && call.previous === previousHtml.tree),
        'a guest tree from the cancelled render is still reusable after one edit');
    assert.deepEqual(editedTokens, await documents.tokens(new Document('mtf', nextSource), neverCancelled));
});

test('missing root and guest Wasm and an invalid query report once while healthy syntax still works', async t => {
    const trace = traceWasm(t);
    const scratch = await mkdtemp(join(tmpdir(), 'moth-vscode-assets-'));
    t.after(() => rm(scratch, { recursive: true, force: true }));
    await mkdir(join(scratch, 'wasm'));
    await mkdir(join(scratch, 'queries'));
    for (const id of [...roots, 'html', 'css', 'json', 'moth-markdown']) {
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
    assert.equal(reports.length, 1, 'only the missing root is requested during activation');
    assert.ok(reports[0].includes('wasm/tree-sitter-mon.wasm'));
    assert.deepEqual(trace.loads, roots);
    assert.equal(trace.parsers.length, 2);
    assert.equal(trace.deletedParsers.length, 0);
    assert.equal(documents.root(new Document('mon', '(value = 1)'), neverCancelled), undefined);
    assert.ok(documents.root(new Document('moth', 'value = 1'), neverCancelled));
    const empty = new Document('moth', 'value = 1');
    const rootOnly = await documents.tokens(empty, neverCancelled);
    capture(empty, rootOnly, '= 1', '1', 'number');
    assert.strictEqual(await documents.tokens(empty, neverCancelled), rootOnly);
    assert.equal(documents.snapshots.get(empty).guests, undefined);
    assert.deepEqual(trace.loads, roots, 'empty guest selection must not load guest assets');
    const document = new Document('mtf', '[$html: <p>Text</p>] [$css: p { margin: 2rem; }] [$code "json": {"n": 7}]');
    const [tokens, duplicate] = await Promise.all([
        documents.tokens(document, neverCancelled), documents.tokens(document, neverCancelled),
    ]);
    assert.strictEqual(tokens, duplicate);
    assert.equal(reports.length, 3);
    for (const file of ['wasm/tree-sitter-mon.wasm', 'wasm/tree-sitter-html.wasm', 'queries/css.scm']) {
        assert.ok(reports.some(message => message.includes(file) && message.includes('npm run build')));
    }
    assert.equal(trace.deletedParsers.length, 1, 'roll back the parser allocated before the failed CSS query');
    capture(document, tokens, '"n": 7', '"n"', 'property');
    capture(document, tokens, ' <p>Text</p>', ' <p>Text</p>', 'string');
    capture(document, tokens, ' p { margin: 2rem; }', ' p { margin: 2rem; }', 'string');
    assert.equal(documents.snapshots.get(document).guests.captures, undefined);

    const missing = new Document('moth', 'value = [$html: <p>Text</p>]');
    const beforeMissing = trace.parsed.length;
    const missingTokens = await documents.tokens(missing, neverCancelled);
    capture(missing, missingTokens, ' <p>Text</p>', ' <p>Text</p>', 'string');
    assert.strictEqual(await documents.tokens(missing, neverCancelled), missingTokens);
    assert.equal(trace.parsed.length, beforeMissing + 1, 'only the root can parse without the guest asset');
    assert.equal(documents.snapshots.get(missing).guests.captures, undefined);

    document.replace(document.source + ' tail');
    await documents.tokens(document, neverCancelled);
    assert.deepEqual(trace.loads.slice(roots.length).sort(), ['css', 'html', 'json', 'moth-markdown']);
    assert.equal(reports.length, 3, 'missing components must not be reported again on use');

    documents.dispose();
    checkDeleted(trace.parsers, trace.deletedParsers);
    assert.equal(new Set(trace.deletedQueries).size, 4);
});

test('awaiting guest requests reject stale ownership and share the one valid result', { timeout: 5000 }, async t => {
    const trace = traceWasm(t);
    const documents = await createDocuments(assets, message => assert.fail(message));
    const gates = new Map(['html', 'css'].map(id => [id, {
        started: Promise.withResolvers(), release: Promise.withResolvers(),
    }]));
    t.after(() => {
        for (const { release } of gates.values()) release.resolve();
        documents.dispose();
    });
    const load = Language.load;
    t.mock.method(Language, 'load', async function (file) {
        const gate = gates.get(file.match(/tree-sitter-(.+)\.wasm$/)?.[1]);
        if (gate) {
            gate.started.resolve();
            await gate.release.promise;
        }
        return load.call(this, file);
    });

    const source = '[$html:<p data-value="[theme]">x</p>]';
    const closing = new Document('mtf', source);
    const changing = new Document('mtf', source);
    const cancelling = new Document('mtf', source);
    const token = { isCancellationRequested: false };
    const closedResult = documents.tokens(closing, neverCancelled);
    const staleResult = documents.tokens(changing, neverCancelled);
    const cancelledResult = documents.tokens(cancelling, token);
    await gates.get('html').started.promise;
    const staleSnapshot = documents.snapshots.get(changing);
    const closingTree = documents.root(closing, neverCancelled).tree;
    closing.isClosed = true;
    documents.close(closing);
    assert.ok(trace.deletedTrees.includes(closingTree));
    const offset = source.indexOf('theme');
    apply(documents, changing, source.replace('theme', 'current'), [{ rangeOffset: offset, rangeLength: 5, text: 'current' }]);
    token.isCancellationRequested = true;
    const currentResult = documents.tokens(changing, neverCancelled);
    const duplicateResult = documents.tokens(changing, neverCancelled);
    assert.equal(trace.queried.length, 0);
    assert.ok(trace.parsed.every(call => !call.ranges));
    gates.get('html').release.resolve();
    const [closed, stale, cancelled, current, duplicate] = await Promise.all([
        closedResult, staleResult, cancelledResult, currentResult, duplicateResult,
    ]);
    assert.deepEqual([closed, stale, cancelled], [undefined, undefined, undefined]);
    assert.equal(staleSnapshot.tokens, undefined);
    assert.equal(staleSnapshot.guests, undefined);
    assert.strictEqual(current, duplicate);
    assert.strictEqual(await documents.tokens(changing, neverCancelled), current);
    const currentSnapshot = documents.snapshots.get(changing);
    assert.strictEqual(currentSnapshot.tokens, current);
    assert.equal(currentSnapshot.guests.captures, undefined);
    assert.equal(currentSnapshot.selection, undefined);
    capture(changing, current, 'data-value="[current]"', 'current', 'variable');
    capture(changing, current, '<p data-value', 'data-value', 'property');
    assert.deepEqual(trace.loads.slice(roots.length).sort(), ['html', 'moth-markdown']);
    assert.equal(trace.parsed.filter(call => call.ranges &&
        changing.source.slice(call.ranges[0].startIndex, call.ranges[0].endIndex).startsWith('<p')).length, 1);

    const disposing = documents.tokens(new Document('mtf', '[$css:p { color: red; }]'), neverCancelled);
    await gates.get('css').started.promise;
    documents.dispose();
    gates.get('css').release.resolve();
    assert.equal(await disposing, undefined);
    checkDeleted(trace.parsed.map(call => call.tree), trace.deletedTrees);
    checkDeleted(trace.parsers, trace.deletedParsers);
    assert.equal(new Set(trace.deletedQueries).size, trace.parsers.length);
});

test('standard Markdown companion parses only on token demand', async t => {
    const trace = traceWasm(t);
    const documents = await createDocuments(assets, message => assert.fail(message));
    t.after(() => documents.dispose());
    const document = new Document('mtf', '`canonical`');
    const documentation = 1 << semanticLegend.tokenModifiers.indexOf('documentation');
    capture(document, await documents.tokens(document, neverCancelled), '`canonical`', 'canonical', 'string', documentation);
    assert.deepEqual(trace.loads, [...roots, 'moth-markdown']);

    const source = '[$code "markdown":\nPlain `inline` text.\n]';
    apply(documents, document, source, [{ rangeOffset: 0, rangeLength: document.source.length, text: source }]);
    assert.deepEqual(trace.loads, [...roots, 'moth-markdown'], 'editing alone does not load Markdown');
    capture(document, await documents.tokens(document, neverCancelled), '`inline`', 'inline', 'string', documentation);
    assert.deepEqual(trace.loads, [...roots, 'moth-markdown', 'markdown', 'markdown-inline']);
    const inline = trace.parsed.find(call => call.ranges && call.ranges[0].startIndex === source.indexOf('Plain'));
    assert.ok(inline?.tree && trace.deletedTrees.includes(inline.tree), 'inline trees live only for capture collection');
    const count = trace.parsed.length;
    const offset = source.indexOf('inline');
    apply(documents, document, source.replace('inline', 'edited'), [{ rangeOffset: offset, rangeLength: 6, text: 'edited' }]);
    assert.equal(trace.parsed.length, count + 1, 'editing a previous listing still reparses only the root');
    capture(document, await documents.tokens(document, neverCancelled), '`edited`', 'edited', 'string', documentation);
    assert.equal(trace.loads.length, roots.length + 3, 'Markdown assets stay loaded');
});
