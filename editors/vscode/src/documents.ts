import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { Language, Parser, Query } from 'web-tree-sitter';
import type { Edit, Node, Point, Range, Tree } from 'web-tree-sitter';
import { SemanticTokensBuilder, SemanticTokensLegend } from 'vscode';
import type { CancellationToken, SemanticTokens, TextDocument, TextDocumentChangeEvent } from 'vscode';

export const rootLanguages = ['moth', 'mtf', 'mon'] as const;

type Assets = Map<string, { parser: Parser; query: Query }>;
type GuestUnit = { language: string; body: Node; includedRanges: Range[]; contentRanges: Range[] };
type GuestCapture = { language: string; name: string; range: Range };
type GuestSession = {
    update(units: GuestUnit[], source: string, edits?: Edit[]): {
        captures: GuestCapture[];
        missing: { language: string; reason: string }[];
    };
    delete(): void;
};
const { GuestSession, guestUnits } = require('./runtime/guests.cjs') as {
    GuestSession: new (assets: Assets) => GuestSession;
    guestUnits(root: Node): Iterable<GuestUnit>;
};
const registry = require('./runtime/registry.json') as Record<string, { symbol?: string; abi?: number; companion?: string }>;
const repair = 'Rebuild the development extension (npm run build) or reinstall it.';

export interface Documents {
    root(document: TextDocument, token: CancellationToken): Node | undefined;
    tokens(document: TextDocument, token: CancellationToken): Promise<SemanticTokens | undefined>;
    change(event: TextDocumentChangeEvent): void;
    close(document: TextDocument): void;
    dispose(): void;
}

type Snapshot = {
    language: string;
    version: number;
    source: string;
    lineStarts: number[];
    tree: Tree;
    root: Node;
    guests?: { session: GuestSession; edits?: Edit[]; captures?: GuestCapture[] };
    selection?: { units: GuestUnit[]; ready?: Promise<void> };
    tokens?: SemanticTokens;
};

export async function createDocuments(assetDirectory: string, report: (message: string) => void): Promise<Documents> {
    const reported = new Set<string>();
    function reportOnce(key: string, message: string): void {
        if (reported.has(key)) return;
        reported.add(key);
        report(message);
    }
    const assets = new SyntaxAssets(assetDirectory, reportOnce);
    try {
        await Parser.init();
    } catch (error) {
        reportOnce('runtime', `Could not initialise the Moth Tree-sitter runtime: ${String(error)}. ${repair}`);
        return new DocumentCache(assets, reportOnce);
    }

    for (const id of rootLanguages) await assets.ensure(id);
    return new DocumentCache(assets, reportOnce);
}

class SyntaxAssets {
    readonly loaded: Assets = new Map();
    private readonly requests = new Map<string, Promise<void> | null>();
    private disposed = false;
    private loading = Promise.resolve();

    constructor(
        private readonly directory: string,
        private readonly reportOnce: (key: string, message: string) => void,
    ) {}

    ensure(id: string): Promise<void> | undefined {
        if (this.disposed || !registry[id]?.symbol) return;
        const existing = this.requests.get(id);
        if (existing !== undefined) return existing ?? undefined;

        // The Wasm binding's dynamic linker shares relocation state between loads.
        const request = this.loading.then(() => this.load(id)).finally(() => {
            if (!this.disposed) this.requests.set(id, null);
        });
        this.loading = request.catch(() => {}); // Leave the error with this request's callers.
        this.requests.set(id, request);
        return request;
    }

    prepareGuests(units: GuestUnit[]): Promise<void> | undefined {
        const pending: Promise<void>[] = [];
        const seen = new Set<string>();
        for (const { language } of units) {
            if (seen.has(language)) continue;
            seen.add(language);
            const asset = this.ensure(language);
            const companion = registry[language]?.companion;
            if (asset && companion) {
                pending.push(asset.then(() => this.loaded.has(language) ? this.ensure(companion) : undefined));
            } else if (asset) {
                pending.push(asset);
            } else if (companion && this.loaded.has(language)) {
                const inline = this.ensure(companion);
                if (inline) pending.push(inline);
            }
        }
        if (pending.length) return Promise.all(pending).then(() => {});
    }

    dispose(): void {
        this.disposed = true;
        for (const { parser, query } of this.loaded.values()) {
            query.delete();
            parser.delete();
        }
        this.loaded.clear();
        this.requests.clear();
    }

    private async load(id: string): Promise<void> {
        if (this.disposed) return;
        const { abi } = registry[id];
        let parser: Parser | undefined;
        let component = `wasm/tree-sitter-${id}.wasm`;
        try {
            const language = await Language.load(join(this.directory, component));
            if (this.disposed) return;
            if (language.abiVersion !== abi) throw new Error(`expected ABI ${abi}, got ${language.abiVersion}`);
            component = `queries/${id}.scm`;
            const source = await readFile(join(this.directory, component), 'utf8');
            if (this.disposed) return;
            parser = new Parser();
            parser.setLanguage(language);
            const query = new Query(language, source);
            this.loaded.set(id, { parser, query });
        } catch (error) {
            parser?.delete();
            if (!this.disposed) {
                this.reportOnce(`asset:${id}`, `Cannot load the '${id}' syntax asset ${component}: ${String(error)}. ${repair}`);
            }
        }
    }
}

class DocumentCache implements Documents {
    private readonly snapshots = new Map<TextDocument, Snapshot>();
    private disposed = false;

    constructor(
        private readonly assets: SyntaxAssets,
        private readonly reportOnce: (key: string, message: string) => void,
    ) {}

    root(document: TextDocument, token: CancellationToken): Node | undefined {
        const snapshot = this.current(document, token);
        return snapshot && this.canServe(document, snapshot, token) ? snapshot.root : undefined;
    }

    async tokens(document: TextDocument, token: CancellationToken): Promise<SemanticTokens | undefined> {
        const snapshot = this.current(document, token);
        if (!snapshot || !this.canServe(document, snapshot, token)) return;
        if (snapshot.tokens) return snapshot.tokens;

        let units: GuestUnit[] | undefined;
        if (snapshot.language !== 'mon' && !snapshot.guests?.captures) {
            // Share discovery and loading across requests for this snapshot.
            if (!snapshot.selection) {
                const selected = [...guestUnits(snapshot.root)];
                snapshot.selection = { units: selected, ready: this.assets.prepareGuests(selected) };
            }
            const selection = snapshot.selection;
            if (selection.ready) {
                await selection.ready;
                if (!this.canServe(document, snapshot, token)) return;
                if (snapshot.tokens) return snapshot.tokens;
            }
            if (!snapshot.guests?.captures) units = selection.units;
        }

        const candidates: Candidate[] = [];
        const { query } = this.assets.loaded.get(snapshot.language)!;
        for (const { name, node } of query.captures(snapshot.root, { progressCallback: () => token.isCancellationRequested })) {
            appendCandidate(candidates, name, snapshot.language, node, false);
        }
        if (!this.canServe(document, snapshot, token)) return;

        if (units && (units.length || snapshot.guests)) this.updateGuests(snapshot, units);
        snapshot.selection = undefined;
        if (!this.canServe(document, snapshot, token)) return;
        for (const { name, language, range } of snapshot.guests?.captures ?? []) {
            appendCandidate(candidates, name, language, range, true);
        }

        const builder = new SemanticTokensBuilder(semanticLegend);
        for (const { start, end, type, modifiers } of compose(candidates)) {
            const first = document.positionAt(start);
            const last = document.positionAt(end);
            for (let line = first.line; line <= last.line; ++line) {
                const from = line === first.line ? first.character : 0;
                const limit = document.lineAt(line).range.end.character;
                const to = line === last.line ? Math.min(last.character, limit) : limit;
                if (from < to) builder.push(line, from, to - from, type, modifiers);
            }
        }
        const result = builder.build();
        if (!this.canServe(document, snapshot, token)) return;
        snapshot.tokens = result;
        if (snapshot.guests) snapshot.guests.captures = undefined;
        return result;
    }

    change({ document, contentChanges }: TextDocumentChangeEvent): void {
        const previous = this.snapshots.get(document);
        if (!previous || document.version === previous.version) return;
        this.refresh(document, previous, contentChanges);
    }

    close(document: TextDocument): void {
        const snapshot = this.snapshots.get(document);
        if (!snapshot) return;
        this.snapshots.delete(document);
        snapshot.guests?.session.delete();
        snapshot.tree.delete();
    }

    dispose(): void {
        this.disposed = true;
        for (const document of this.snapshots.keys()) this.close(document);
        this.assets.dispose();
    }

    private canServe(document: TextDocument, snapshot: Snapshot, token: CancellationToken): boolean {
        return !this.disposed && !token.isCancellationRequested && !document.isClosed && document.version === snapshot.version &&
            document.languageId === snapshot.language && this.snapshots.get(document) === snapshot;
    }

    private current(document: TextDocument, token: CancellationToken): Snapshot | undefined {
        if (this.disposed || token.isCancellationRequested || document.isClosed) return;
        const snapshot = this.snapshots.get(document);
        if (snapshot?.version === document.version && snapshot.language === document.languageId) return snapshot;
        // A request can see a new version before its change event. Never try to
        // invent edits for a snapshot that did not receive the original ranges.
        return this.refresh(document, snapshot, undefined, token);
    }

    private refresh(
        document: TextDocument,
        previous: Snapshot | undefined,
        changes: TextDocumentChangeEvent['contentChanges'] | undefined,
        token?: CancellationToken,
    ): Snapshot | undefined {
        this.snapshots.delete(document);
        const { languageId, version } = document;
        const previousGuests = previous?.guests;
        let tree: Tree | null | undefined;
        let retained = false;
        let transferredGuests = false;
        try {
            if (document.isClosed || !rootLanguages.some(id => id === languageId)) return;
            const asset = this.assets.loaded.get(languageId);
            if (!asset) return;
            const source = document.getText();
            if (token?.isCancellationRequested || document.version !== version || document.languageId !== languageId) return;
            const edits = changes && previous?.language === languageId ? normaliseEdits(previous, changes, source) : undefined;
            try {
                if (edits) for (const edit of edits) previous!.tree.edit(edit);
                tree = asset.parser.parse(source, edits ? previous!.tree : null,
                    token ? { progressCallback: () => token.isCancellationRequested } : undefined);
                if (!tree && !token?.isCancellationRequested) throw new Error('no syntax tree produced');
            } catch (error) {
                this.reportOnce(`parse:${languageId}`, `Cannot parse '${languageId}' syntax: ${String(error)}. Rebuild or reinstall the Moth extension.`);
                return;
            } finally {
                if (!tree) asset.parser.reset();
            }
            if (!tree || token?.isCancellationRequested) return;
            const snapshot: Snapshot = { language: languageId, version, source, lineStarts: lineStarts(source), tree, root: tree.rootNode };
            // Guests run only when tokens are requested. Retain trees only when
            // one observed edit (or no text change) can take them to this version.
            if (this.disposed || document.isClosed || document.version !== version || document.languageId !== languageId) return;
            // Transfer only after this snapshot has run the guest update. Captures
            // survive a cancelled render, but published tokens replace them.
            if (previous && previousGuests && (previous.tokens || previousGuests.captures) &&
                edits && edits.length <= 1 && version === previous.version + 1) {
                snapshot.guests = { session: previousGuests.session, edits };
                transferredGuests = true;
            }
            this.snapshots.set(document, snapshot);
            retained = true;
            return snapshot;
        } finally {
            previous?.tree.delete();
            if (!transferredGuests) previousGuests?.session.delete();
            if (!retained) tree?.delete();
        }
    }

    private updateGuests(snapshot: Snapshot, units: GuestUnit[]): void {
        const guests = snapshot.guests ??= { session: new GuestSession(this.assets.loaded) };
        try {
            const { captures, missing } = guests.session.update(units, snapshot.source, guests.edits);
            guests.captures = captures;
            for (const { language, reason } of missing) this.reportOnce(`asset:${language}`, reason);
        } catch (error) {
            guests.captures = [];
            this.reportOnce(`guests:${snapshot.language}`, `Cannot highlight embedded syntax in '${snapshot.language}': ${String(error)}. Rebuild or reinstall the Moth extension.`);
        } finally {
            guests.edits = undefined;
        }
    }
}

// The pinned Wasm JS binding uses UTF-16 code units for indices and columns,
// but advances rows only on LF. In CRLF the CR belongs to the old row here.
function lineStarts(source: string): number[] {
    const starts = [0];
    for (let newline = source.indexOf('\n'); newline >= 0; newline = source.indexOf('\n', newline + 1)) {
        starts.push(newline + 1);
    }
    return starts;
}

function point(starts: number[], offset: number): Point {
    let low = 0;
    let high = starts.length;
    while (low + 1 < high) {
        const middle = (low + high) >>> 1;
        if (starts[middle] <= offset) low = middle;
        else high = middle;
    }
    return { row: low, column: offset - starts[low] };
}

function normaliseEdits(
    previous: Snapshot,
    changes: TextDocumentChangeEvent['contentChanges'],
    source: string,
): Edit[] | undefined {
    if (!changes.length) return previous.source === source ? [] : undefined;
    // High offsets first: lower positions still belong to the original source.
    // Keep the host's order for same-position inserts.
    const ordered = [...changes].sort((a, b) => b.rangeOffset - a.rangeOffset || b.rangeLength - a.rangeLength);
    const edits: Edit[] = [];
    let oldBoundary = previous.source.length;
    let newBoundary = source.length;
    for (const { rangeOffset: startIndex, rangeLength, text } of ordered) {
        const oldEndIndex = startIndex + rangeLength;
        if (startIndex < 0 || oldEndIndex > oldBoundary) return;
        const suffixStart = newBoundary - (oldBoundary - oldEndIndex);
        const replacementStart = suffixStart - text.length;
        // Verify replay without materialising a second copy of the document.
        if (replacementStart < 0 || !source.startsWith(text, replacementStart) ||
            !source.startsWith(previous.source.slice(oldEndIndex, oldBoundary), suffixStart)) return;
        const startPosition = point(previous.lineStarts, startIndex);
        let rows = 0;
        let lastNewline = -1;
        for (let next = text.indexOf('\n'); next >= 0; next = text.indexOf('\n', next + 1)) {
            ++rows;
            lastNewline = next;
        }
        edits.push({
            startIndex,
            oldEndIndex,
            newEndIndex: startIndex + text.length,
            startPosition,
            oldEndPosition: point(previous.lineStarts, oldEndIndex),
            newEndPosition: {
                row: startPosition.row + rows,
                column: rows ? text.length - lastNewline - 1 : startPosition.column + text.length,
            },
        });
        oldBoundary = startIndex;
        newBoundary = replacementStart;
    }
    // EOL-only changes can be reported independently of text ranges. Replay
    // only a complete edit sequence, otherwise parse from the current source.
    return oldBoundary === newBoundary && source.startsWith(previous.source.slice(0, oldBoundary)) ? edits : undefined;
}

const tokenTypes = [
    'namespace', 'type', 'interface', 'typeParameter', 'parameter', 'variable', 'property', 'enumMember',
    'decorator', 'function', 'method', 'macro', 'label', 'comment', 'string', 'keyword', 'number', 'operator',
] as const;
const tokenModifiers = ['definition', 'readonly', 'documentation', 'defaultLibrary'] as const;
export const semanticLegend = new SemanticTokensLegend([...tokenTypes], [...tokenModifiers]);

type Style = { type: number; modifiers: number; specificity: number };
type Candidate = Style & { start: number; end: number; guest: boolean; ordinal: number };

function style(type: typeof tokenTypes[number], specificity = 1, modifier?: typeof tokenModifiers[number]): Style {
    return { type: tokenTypes.indexOf(type), specificity, modifiers: modifier ? 1 << tokenModifiers.indexOf(modifier) : 0 };
}

// Prefer explicit roles to generic leaf captures when their ranges are equal
// (JSON key/string, JS method/property, Moth assert/call, CSS pseudo/tag).
// No standard semantic style expresses emphasis or an uncoloured hole.
// Prevent broad string/heading tokens from painting over TextMate here.
const textMateOnly: Style = { type: -1, modifiers: 0, specificity: 3 };
const captureStyles: Record<string, Style | undefined> = {
    attribute: style('property', 3),
    boolean: style('keyword'),
    character: style('string'),
    comment: style('comment'),
    'comment.documentation': style('comment', 2, 'documentation'),
    conditional: style('keyword'),
    constant: style('variable', 2, 'readonly'),
    'constant.builtin': style('keyword', 2),
    'constant.enum': style('enumMember', 3),
    constructor: style('type', 2),
    delimiter: style('operator'),
    embedded: textMateOnly,
    escape: style('operator', 2),
    // The shared query marks only a concrete malformed range, not a diagnostic.
    error: style('operator', 6),
    field: style('property', 2),
    float: style('number'),
    function: style('function', 3),
    'function.builtin': style('function', 5, 'defaultLibrary'),
    'function.macro': style('macro', 4),
    'function.method': style('method', 4),
    import: style('keyword'),
    keyword: style('keyword', 2),
    'keyword.directive': style('decorator', 3),
    label: style('label'),
    'markup.heading': style('type', 2, 'documentation'),
    'markup.italic': textMateOnly,
    'markup.link.label': style('label', 2, 'documentation'),
    'markup.link.url': style('string', 2, 'documentation'),
    'markup.list': style('operator', 2, 'documentation'),
    'markup.raw': style('string', 2),
    'markup.strong': textMateOnly,
    module: style('namespace'),
    'module.builtin': style('namespace', 2, 'defaultLibrary'),
    namespace: style('namespace'),
    number: style('number'),
    operator: style('operator'),
    parameter: style('parameter', 3),
    property: style('property', 2),
    punctuation: style('operator'),
    storageclass: style('keyword'),
    string: style('string', 0),
    'string.escape': style('operator', 2),
    'string.special.key': style('property', 3),
    tag: style('type', 2),
    'text.emphasis': textMateOnly,
    'text.literal': style('string', 2, 'documentation'),
    'text.reference': style('label', 2, 'documentation'),
    'text.strong': textMateOnly,
    'text.title': style('type', 2, 'documentation'),
    'text.uri': style('string', 2, 'documentation'),
    type: style('type'),
    'type.builtin': style('type', 2, 'defaultLibrary'),
    'type.definition': style('type', 2, 'definition'),
    'type.parameter': style('typeParameter', 3),
    'type.trait': style('interface', 2),
    variable: style('variable', 0),
    'variable.builtin': style('variable', 2),
    'variable.member': style('property', 2),
    'variable.parameter': style('parameter', 3),
};
const cssValue = style('keyword');
const mothMarkdownCode = style('string', 2, 'documentation');

function appendCandidate(
    candidates: Candidate[],
    name: string,
    language: string,
    { startIndex: start, endIndex: end }: Pick<Range, 'startIndex' | 'endIndex'>,
    guest: boolean,
): void {
    if (start >= end) return;
    let classification = language === 'css' && name === 'constant' ? cssValue
        : language === 'moth-markdown' && name === 'markup.raw' ? mothMarkdownCode
        : (language === 'html' && name === 'text') || (language === 'toml' && name === 'none') ? textMateOnly
        : undefined;
    while (!classification) {
        classification = Object.hasOwn(captureStyles, name) ? captureStyles[name] : undefined;
        const suffix = name.lastIndexOf('.');
        if (classification || suffix < 0) break;
        name = name.slice(0, suffix);
    }
    if (classification) candidates.push({ ...classification, start, end, guest, ordinal: candidates.length });
}

function wins(a: Candidate, b: Candidate): boolean {
    if (a.guest !== b.guest) return a.guest;
    const width = a.end - a.start - (b.end - b.start);
    if (width !== 0) return width < 0;
    return a.specificity > b.specificity || (a.specificity === b.specificity && a.ordinal > b.ordinal);
}

function* compose(candidates: Candidate[]): Iterable<Style & { start: number; end: number }> {
    candidates.sort((a, b) => a.start - b.start);
    // The heap avoids rescanning or shifting a result list on every overlap.
    // An expired capture can be ignored until it reaches the top.
    const active: Candidate[] = [];
    let i = 0;
    let offset = candidates[0]?.start ?? 0;
    let pending: (Style & { start: number; end: number; owner: Candidate }) | undefined;
    while (i < candidates.length || active.length) {
        while (i < candidates.length && candidates[i].start === offset) {
            const candidate = candidates[i++];
            let index = active.length;
            while (index > 0) {
                const parent = (index - 1) >>> 1;
                if (!wins(candidate, active[parent])) break;
                active[index] = active[parent];
                index = parent;
            }
            active[index] = candidate;
        }
        while (active.length && active[0].end <= offset) {
            const tail = active.pop()!;
            if (!active.length) break;
            let index = 0;
            while (2 * index + 1 < active.length) {
                let child = 2 * index + 1;
                if (child + 1 < active.length && wins(active[child + 1], active[child])) ++child;
                if (!wins(active[child], tail)) break;
                active[index] = active[child];
                index = child;
            }
            active[index] = tail;
        }
        const winner = active[0];
        const nextStart = candidates[i]?.start ?? Infinity;
        if (!winner) {
            offset = nextStart;
            continue;
        }
        const end = Math.min(winner.end, nextStart);
        if (winner.type >= 0) {
            if (pending?.owner === winner && pending.end === offset) pending.end = end;
            else {
                if (pending) yield pending;
                pending = { start: offset, end, owner: winner, type: winner.type, modifiers: winner.modifiers, specificity: winner.specificity };
            }
        }
        offset = end;
    }
    if (pending) yield pending;
}
