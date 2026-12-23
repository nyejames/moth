const registry = require("./registry.json");

const aliases = new Map();
for (const [language, { aliases: spellings = [] }] of Object.entries(registry)) {
    for (const spelling of spellings) aliases.set(spelling, language);
}

function rangeOf(node) {
    return {
        startIndex: node.startIndex,
        endIndex: node.endIndex,
        startPosition: node.startPosition,
        endPosition: node.endPosition,
    };
}

function isDelimiter(node, type) {
    return node?.type === type && !node.isMissing;
}

// A recovered body or missing closing bracket need not invalidate a real head.
// ERROR siblings before the colon do invalidate it, even when the head itself is clean.
function validHead(construction, boundary) {
    const head = construction.childForFieldName("head");
    if (head && (head.type !== "construction_head" || head.isMissing || head.hasError)) return undefined;
    if (construction.hasError) {
        for (const child of construction.children) {
            if (child.equals(boundary)) break;
            if (child.isMissing || child.hasError) return undefined;
        }
    }
    return head;
}

function expressionClose(construction, open) {
    // A head can nest as deeply as the root grammar accepts.
    const pending = [];
    let outerClose;
    for (let current = construction; current; current = pending.pop()) {
        const opening = current === construction ? open : current.childForFieldName("open");
        if (!isDelimiter(opening, "[") ||
            current.childForFieldName("separator") || current.childForFieldName("body")) return null;
        const close = current.childForFieldName("close");
        if (!isDelimiter(close, "]")) return null;
        const head = validHead(current, close);
        if (!head) return null;
        outerClose ??= close;

        let hasExpression = false;
        for (const child of head.namedChildren) {
            if (child.isExtra || child.type === "head_comment") continue;
            const type = child.type;
            if (type.endsWith("_directive") || type.startsWith("slot_") || type === "if_header" || type === "loop_header") return null;

            // Grouping and a head-only construction can wrap another template value.
            // Calls and other expressions are opaque without type information.
            let value = child;
            while (value?.type === "grouped_expression") value = value.childForFieldName("value");
            if (!value) return null;
            if (value.type === "construction") pending.push(value);
            hasExpression = true;
        }
        if (!hasExpression) return null;
    }
    return outerClose;
}

function bodyLanguage(body, implicitMarkdown) {
    const construction = body.parent;
    if (construction?.type === "documentation_comment" && construction.childForFieldName("body")?.equals(body)) {
        const formatter = construction.childForFieldName("head")?.childForFieldName("formatter");
        if (!formatter) return "moth-markdown";
        switch (formatter.firstChild?.type) {
            case "$html": return "html";
            case "$css": return "css";
            case "$md": return "moth-markdown";
            default: return;
        }
    }
    if (construction?.type !== "construction" || !construction.childForFieldName("body")?.equals(body)) return;
    const open = construction.childForFieldName("open");
    const separator = construction.childForFieldName("separator");
    if (!isDelimiter(open, "[") || !isDelimiter(separator, ":")) return;
    const head = validHead(construction, separator);
    if (head === undefined) return;

    const formatter = head?.childForFieldName("formatter");
    if (body.type === "listing_body") {
        if (formatter?.type !== "code_directive") return;
        const operand = formatter.childForFieldName("operand");
        if (!operand) return "generic";
        // Escapes in Moth strings cannot spell any character in the alias table.
        return operand.type === "string" ? aliases.get(operand.text.slice(1, -1)) ?? "text" : "text";
    }
    if (formatter) {
        switch (formatter.firstChild?.type) {
            case "$html": return "html";
            case "$css": return "css";
            case "$md": return "moth-markdown";
            default: return;
        }
    }
    // A presence guard changes composition, not formatting. An insert does not inherit the default.
    if (head?.namedChildren.some(child => child.type.endsWith("_directive") || child.type === "slot_insert")) return;
    if (implicitMarkdown) return "moth-markdown";
}

// Project only the original delimiters: [] for a dynamic expression anchor,
// [ for an opaque child template. Never include live syntax.
function appendReverseMarkdown(child, type, included, content) {
    if (type === "template_text" && !child.isMissing) {
        const range = rangeOf(child);
        if (range.startIndex < range.endIndex) {
            included.push(range);
            content.push(range);
        }
        return true;
    }
    let open;
    if (type === "construction") {
        open = child.childForFieldName("open");
        const close = expressionClose(child, open);
        if (close) included.push(rangeOf(close));
    } else if (child.isError) {
        const first = child.firstChild;
        open = first?.type === "construction" ? first.childForFieldName("open") : first;
        if (open?.startIndex !== child.startIndex) return false;
    }
    if (!isDelimiter(open, "[")) return false;
    included.push(rangeOf(open));
    return true;
}

function* guestUnits(root) {
    let implicitMarkdown = root.type === "template_file";
    if (root.isError) {
        const { language } = root.tree;
        const name = language?.name;
        // ABI 14 has no language name. Consult the loaded grammar's symbols.
        implicitMarkdown = name ? name === "moth_template" : language?.types.includes("template_file");
    }
    const pending = [root];
    while (pending.length) {
        const node = pending.pop();
        const type = node.type;
        if (type === "listing_body") {
            const language = bodyLanguage(node, implicitMarkdown);
            if (language && node.startIndex < node.endIndex) {
                const ranges = [rangeOf(node)];
                yield { body: node, language, includedRanges: ranges, contentRanges: ranges };
            }
            continue;
        }

        const language = type === "template_file" ? "moth-markdown"
            : type === "template_body" ? bodyLanguage(node, implicitMarkdown) : undefined;
        const content = language ? [] : null;
        const markdown = language === "moth-markdown";
        const included = markdown ? [] : content;
        const children = node.namedChildren;
        for (let index = children.length - 1; index >= 0; --index) {
            const child = children[index];
            const childType = child.type;
            if (childType !== "template_text") pending.push(child);
            if (!included) continue;
            if (markdown) {
                // An unrepresentable error is a hard boundary. In reverse order,
                // discard the later suffix so the projection keeps a safe prefix.
                if (!appendReverseMarkdown(child, childType, included, content)) {
                    included.length = content.length = 0;
                }
            } else if (childType === "template_text" && !child.isMissing && child.startIndex < child.endIndex) {
                content.push(rangeOf(child));
            }
        }
        if (included?.length) {
            content.reverse();
            if (markdown) included.reverse();
            yield { body: node, language, includedRanges: included, contentRanges: content };
        }
    }
}

// Captures can be nested or cross holes. Find the first possible intersection
// without revisiting earlier ranges, then use original endpoints and points.
function appendCaptures(unit, tree, query, captures, contentRanges = unit.contentRanges) {
    const { body, language } = unit;
    for (const { name, node } of query.captures(tree.rootNode)) {
        const { startIndex, endIndex } = node;
        if (startIndex >= endIndex) continue;
        let lo = 0;
        let hi = contentRanges.length;
        while (lo < hi) {
            const mid = (lo + hi) >>> 1;
            if (contentRanges[mid].endIndex <= startIndex) lo = mid + 1;
            else hi = mid;
        }
        for (let index = lo; index < contentRanges.length; ++index) {
            const content = contentRanges[index];
            if (content.startIndex >= endIndex) break;
            const start = startIndex >= content.startIndex ? node : content;
            const end = endIndex <= content.endIndex ? node : content;
            captures.push({ body, language, name, range: {
                startIndex: start.startIndex,
                endIndex: end.endIndex,
                startPosition: start.startPosition,
                endPosition: end.endPosition,
            } });
        }
    }
}

function sameRanges(previous, current) {
    return previous === current || (previous.length === current.length && previous.every((range, index) => {
        const next = current[index];
        return range.startIndex === next.startIndex && range.endIndex === next.endIndex &&
            range.startPosition.row === next.startPosition.row && range.startPosition.column === next.startPosition.column &&
            range.endPosition.row === next.endPosition.row && range.endPosition.column === next.endPosition.column;
    }));
}

// Edits outside the body leave its text intact. Even a same-width edit
// before it can change row or column, so compare both absolute projections.
function canRetainProjection(entry, unit, edits) {
    const { start, end } = entry;
    return start === unit.body.startIndex && end === unit.body.endIndex &&
        edits.every(({ startIndex, oldEndIndex, newEndIndex }) =>
            startIndex >= end || (oldEndIndex <= start && newEndIndex === oldEndIndex)) &&
        sameRanges(entry.includedRanges, unit.includedRanges) &&
        ((entry.contentRanges === entry.includedRanges && unit.contentRanges === unit.includedRanges) ||
            sameRanges(entry.contentRanges, unit.contentRanges));
}

function keyOf(language, start, end) {
    return `${language}:${start}:${end}`;
}

// Edits use the coordinates of each successive document. A change crossing a
// body's boundary may replace its identity; do not guess which new body owns it.
function editedKey(entry, edits) {
    let { start, end } = entry;
    for (const { startIndex, oldEndIndex, newEndIndex } of edits) {
        const delta = newEndIndex - oldEndIndex;
        if (startIndex >= end) continue;
        if (oldEndIndex <= start && startIndex < start) {
            start += delta;
            end += delta;
        } else if (startIndex >= start && oldEndIndex < end &&
            !(startIndex === start && oldEndIndex === start)) {
            end += delta;
        } else {
            return;
        }
    }
    return keyOf(entry.language, start, end);
}

function parseUnit(parser, source, oldTree, language, includedRanges) {
    try {
        const tree = parser.parse(source, oldTree, { includedRanges });
        if (!tree) throw new Error(`Moth guest parser '${language}' did not produce a tree`);
        return tree;
    } catch (error) {
        // A borrowed parser must not resume a failed parse in another body.
        parser.reset();
        throw error;
    }
}

function guestAsset(assets, language, missing) {
    const asset = assets.get(language);
    if (asset?.parser && asset.query) return asset;
    if (!missing.has(language)) {
        const component = asset?.parser ? "highlight query" : asset?.query ? "parser" : "parser and highlight query";
        missing.set(language, {
            language,
            reason: `Missing ${component} for '${language}'; build and load the guest assets for this language.`,
        });
    }
}

function inlineRanges(node) {
    const ranges = [];
    let { startIndex, startPosition } = node;
    // The block grammar gives continuation prefixes (e.g. "> ") named nodes.
    // Keep them owned by the block grammar, but keep authored punctuation.
    for (let child = node.firstNamedChild; child; child = child.nextNamedSibling) {
        if (startIndex < child.startIndex) {
            ranges.push({ startIndex, startPosition, endIndex: child.startIndex, endPosition: child.startPosition });
        }
        startIndex = child.endIndex;
        startPosition = child.endPosition;
    }
    if (startIndex < node.endIndex) {
        ranges.push({ startIndex, startPosition, endIndex: node.endIndex, endPosition: node.endPosition });
    }
    return ranges;
}

function appendMarkdownInline(unit, blockTree, language, asset, source, captures) {
    if (!asset) return;
    // Follow only the Markdown block/inline split, never its fenced/HTML/YAML
    // injections. Each authored inline node has an independent parse.
    const { parser, query } = asset;
    for (const inline of blockTree.rootNode.descendantsOfType("inline")) {
        const ranges = inlineRanges(inline);
        if (!ranges.length) continue;
        const tree = parseUnit(parser, source, null, language, ranges);
        try {
            appendCaptures(unit, tree, query, captures, ranges);
        } finally {
            // No inline CST consumer; keep just the captures on the listing.
            tree.delete();
        }
    }
}

class GuestSession {
    #assets;
    #entries = [];
    #source;
    // Trees are borrowed only until update. Share one input callback so
    // retained siblings cannot keep older source snapshots alive.
    #read = (index) => this.#source.slice(index);

    constructor(assets) {
        this.#assets = assets;
    }

    // Accept one snapshot's selected units and a complete edit sequence since
    // the last update. Returned trees are borrowed until the next update/delete.
    update(units, source, edits) {
        const previous = this.#entries;
        const previousSource = this.#source;
        const next = [];
        const retained = new Set();
        const selected = [];
        this.#entries = [];
        this.#source = source;
        try {
            const captures = [];
            const missing = new Map();
            const reusable = new Map();
            const seen = new Set();
            if (edits && (edits.length || source === previousSource)) {
                for (const entry of previous) {
                    const key = editedKey(entry, edits);
                    if (key !== undefined) reusable.set(key, reusable.has(key) ? null : entry);
                }
                for (const { body, language } of units) {
                    const key = keyOf(language, body.startIndex, body.endIndex);
                    if (seen.has(key)) reusable.delete(key);
                    else if (reusable.has(key)) seen.add(key);
                }
            }

            for (const unit of units) {
                const { body, language, contentRanges } = unit;
                if (language === "text") continue;
                if (language === "generic") {
                    captures.push({ body, language, name: "markup.raw", range: contentRanges[0] });
                    continue;
                }
                const asset = guestAsset(this.#assets, language, missing);
                if (!asset) continue;
                const { parser, query } = asset;

                const start = body.startIndex;
                const end = body.endIndex;
                const kind = body.type;
                const old = reusable.get(keyOf(language, start, end));
                const oldTree = old?.parser === parser ? old.tree : null;
                const companion = registry[language]?.companion;
                const inlineAsset = companion ? guestAsset(this.#assets, companion, missing) : undefined;
                let tree;
                let cachedCaptures;
                if (oldTree && old.kind === kind && old.query === query && old.inlineAsset === inlineAsset &&
                    canRetainProjection(old, unit, edits)) {
                    tree = oldTree;
                    cachedCaptures = old.cachedCaptures;
                    for (const [name, range] of cachedCaptures) captures.push({ body, language, name, range });
                    retained.add(tree);
                } else {
                    if (oldTree) for (const edit of edits) oldTree.edit(edit);
                    tree = parseUnit(parser, this.#read, oldTree, language, unit.includedRanges);
                }
                const entry = { language, kind, start, end, parser, query, tree, inlineAsset,
                    includedRanges: unit.includedRanges, contentRanges, cachedCaptures };
                next.push(entry);
                selected.push(unit);
                if (!cachedCaptures) {
                    const first = captures.length;
                    appendCaptures(unit, tree, query, captures);
                    appendMarkdownInline(unit, tree, companion, inlineAsset, this.#read, captures);
                    // Keep ranges and names, not Nodes from this root snapshot.
                    entry.cachedCaptures = [];
                    for (let index = first; index < captures.length; ++index) {
                        const { name, range } = captures[index];
                        entry.cachedCaptures.push([name, range]);
                    }
                }
            }

            selected.forEach((unit, index) => { unit.tree = next[index].tree; });
            this.#entries = next;
            if (!next.length) this.#source = undefined;
            return { units, captures, missing: [...missing.values()] };
        } catch (error) {
            for (const { tree } of next) if (!retained.has(tree)) tree.delete();
            retained.clear();
            this.#source = undefined;
            throw error;
        } finally {
            for (const { tree } of previous) if (!retained.has(tree)) tree.delete();
        }
    }

    delete() {
        for (const { tree } of this.#entries) tree.delete();
        this.#entries = [];
        this.#source = undefined;
    }
}

module.exports = { guestUnits, GuestSession };
