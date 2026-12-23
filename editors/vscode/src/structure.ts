import {
    Disposable, DocumentSymbol, FoldingRange, Range, SelectionRange, SymbolKind, languages,
} from "vscode";
import type { CancellationToken, DocumentSelector, Position, TextDocument } from "vscode";
import type { Node } from "web-tree-sitter";

export function registerStructure(
    selector: DocumentSelector,
    rootFor: (document: TextDocument, token: CancellationToken) => Node | undefined,
): Disposable {
    return Disposable.from(
        languages.registerFoldingRangeProvider(selector, {
            provideFoldingRanges(document, _context, token) {
                const root = token.isCancellationRequested ? undefined : rootFor(document, token);
                return root && foldingRanges(document, root, token);
            },
        }),
        languages.registerDocumentSymbolProvider(selector, {
            provideDocumentSymbols(document, token) {
                const root = token.isCancellationRequested ? undefined : rootFor(document, token);
                return root && documentSymbols(document, root, token);
            },
        }),
        languages.registerSelectionRangeProvider(selector, {
            provideSelectionRanges(document, positions, token) {
                const root = token.isCancellationRequested ? undefined : rootFor(document, token);
                return root && selectionRanges(document, root, positions, token);
            },
        }),
    );
}

function visitNamed(root: Node, token: CancellationToken, visit: (node: Node, depth: number) => void): boolean {
    const cursor = root.walk();
    try {
        while (!token.isCancellationRequested) {
            if (cursor.nodeIsNamed && !cursor.nodeIsMissing) visit(cursor.currentNode, cursor.currentDepth);
            if (cursor.gotoFirstChild()) continue;
            while (!cursor.gotoNextSibling()) {
                if (!cursor.gotoParent()) return !token.isCancellationRequested;
            }
        }
        return false;
    } finally {
        cursor.delete();
    }
}

function authored(node: Node | null | undefined): node is Node {
    return !!node && !node.isMissing && !node.isError && node.startIndex < node.endIndex;
}

function rangeOf(document: TextDocument, node: Node): Range {
    // web-tree-sitter's JS input and indices use UTF-16, as does VS Code.
    return new Range(document.positionAt(node.startIndex), document.positionAt(node.endIndex));
}

// The node types and their own delimiter children come from the pinned CST.
// In particular, listing/note bracket-balancing nodes are not guest folds.
const foldDelimiters: Partial<Record<string, readonly [string, string]>> = {
    function_definition: ["{", "}"],
    closure_expression: ["{", "}"],
    callback_signature: ["{", "}"],
    statement_block: ["{", "}"],
    catch_body: ["{", "}"],
    match_expression: ["{", "}"],
    select_statement: ["{", "}"],
    trait_declaration: ["{", "}"],
    type_body: ["(", ")"],
    construction: ["[", "]"],
    documentation_comment: ["--[", "]"],
    map: ["[", "]"],
    sequence: ["[", "]"],
    record: ["(", ")"],
    arguments: ["(", ")"],
    pattern_payload: ["|", "|"],
};

function delimiterPair(node: Node, [openType, closeType]: readonly [string, string]): [Node, Node] | undefined {
    const hasFields = node.type === "construction" || node.type === "documentation_comment"
        || node.type === "function_definition" || node.type === "closure_expression";
    let close = hasFields ? node.childForFieldName("close") : node.lastChild;
    while (close?.isExtra) close = close.previousSibling;
    if (close?.type !== closeType || !authored(close)) return undefined;

    // Some rules own a header before the opener, but it must still be a
    // direct child. A recovered child cannot lend its delimiter to a parent.
    let open = hasFields
        ? (node.childForFieldName("open") ?? node.firstChild)
        : node.firstChild;
    while (open && open.startIndex < close.startIndex) {
        if (open.type === openType && authored(open) && open.endIndex <= close.startIndex) return [open, close];
        open = open.nextSibling;
    }
    return undefined;
}

function foldingRanges(document: TextDocument, root: Node, token: CancellationToken): FoldingRange[] | undefined {
    const endsByStart = new Map<number, number>();
    const complete = visitNamed(root, token, node => {
        const delimiters = foldDelimiters[node.type];
        const pair = delimiters && delimiterPair(node, delimiters);
        if (!pair) return;
        const start = document.positionAt(pair[0].startIndex).line;
        const close = document.positionAt(pair[1].startIndex);
        if (close.line <= start) return;
        const closingLine = document.lineAt(close.line);
        // Keep a standalone closer and any next sibling visible. An inline
        // closer at the end of a content line can fold with that line.
        const closesContentLine = closingLine.firstNonWhitespaceCharacterIndex < close.character
            && document.positionAt(pair[1].endIndex).isEqual(closingLine.range.end);
        const end = closesContentLine ? close.line : close.line - 1;
        if (end <= start) return;
        // VS Code can display only one fold per start line. Prefer the outer fold.
        if (end > (endsByStart.get(start) ?? start)) endsByStart.set(start, end);
    });
    if (!complete) return undefined;
    return [...endsByStart].sort(([left], [right]) => left - right).map(([start, end]) => new FoldingRange(start, end));
}

const namedSymbolKinds: Partial<Record<string, SymbolKind>> = {
    trait_declaration: SymbolKind.Interface,
    trait_requirement: SymbolKind.Method,
    custom_type_declaration: SymbolKind.Struct,
    generic_declaration: SymbolKind.TypeParameter,
    field_declaration: SymbolKind.Field,
    choice_variant: SymbolKind.EnumMember,
    type_alias: SymbolKind.Object,
    binding_target: SymbolKind.Variable,
    record_field: SymbolKind.Property,
};

const monKeyKinds: Partial<Record<string, true>> = { string: true, character: true, number: true, boolean: true };

function symbolOf(document: TextDocument, node: Node): DocumentSymbol | undefined {
    const type = node.type;
    let kind: SymbolKind;
    let name: Node | null | undefined;
    let detail = "";
    let delimited = node;
    switch (type) {
        case "function_definition": {
            const signature = node.childForFieldName("signature");
            const isMethod = signature?.namedChildren.some(child => child?.type === "receiver_parameter") ?? false;
            name = node.childForFieldName("name");
            kind = isMethod ? SymbolKind.Method : SymbolKind.Function;
            break;
        }
        case "trait_requirement": {
            name = node.childForFieldName("name");
            kind = node.childForFieldName("type") ? SymbolKind.Field : SymbolKind.Method;
            break;
        }
        case "binding": {
            const operator = node.childForFieldName("operator");
            const qualifier = node.childForFieldName("type")?.childForFieldName("qualifier");
            kind = operator?.type === "#=" || qualifier?.type === "#" ? SymbolKind.Constant : SymbolKind.Variable;
            name = node.childForFieldName("name");
            break;
        }
        case "map_entry":
            if (document.languageId !== "mon") return undefined;
            name = node.childForFieldName("key");
            if (!name || monKeyKinds[name.type] !== true) return undefined;
            kind = SymbolKind.Property;
            break;
        case "construction": {
            const head = node.childForFieldName("head");
            const formatter = head?.childForFieldName("formatter");
            let item = head?.firstNamedChild;
            while (item?.isExtra) item = item.nextNamedSibling;
            if (item?.type === "slot_read") {
                name = item.childForFieldName("target") ?? item.firstChild;
                kind = SymbolKind.Property;
                detail = "template slot";
            } else if (formatter && authored(node.childForFieldName("separator"))) {
                name = formatter.firstChild;
                kind = SymbolKind.Object;
                detail = "template";
            } else {
                return undefined;
            }
            break;
        }
        default: {
            const namedKind = namedSymbolKinds[type];
            if (namedKind === undefined) return undefined;
            kind = namedKind;
            name = node.childForFieldName("name");
            if (type === "custom_type_declaration") {
                const definition = node.childForFieldName("definition");
                if (!definition) return undefined;
                delimited = definition;
            }
            if (type === "type_alias") detail = "type alias";
            if (type === "generic_declaration") detail = "generic limit";
        }
    }

    if (!authored(name) || name.hasError) return undefined;
    const delimiters = foldDelimiters[delimited.type];
    if (delimiters && !delimiterPair(delimited, delimiters)) return undefined;
    const selection = rangeOf(document, name);
    const label = document.getText(selection);
    // A MON string key can span physical lines. Escape those breaks only in
    // the outline label, leaving the selection on the full authored key.
    const displayName = selection.isSingleLine ? label : label.replace(/\r/g, "\\r").replace(/\n/g, "\\n");
    return new DocumentSymbol(displayName, detail, kind, rangeOf(document, node), selection);
}

function documentSymbols(document: TextDocument, root: Node, token: CancellationToken): DocumentSymbol[] | undefined {
    const symbols: DocumentSymbol[] = [];
    const ancestors: { depth: number; symbol: DocumentSymbol }[] = [];
    const complete = visitNamed(root, token, (node, depth) => {
        while (ancestors.length && ancestors[ancestors.length - 1].depth >= depth) ancestors.pop();
        const symbol = symbolOf(document, node);
        if (!symbol) return;
        const parent = ancestors[ancestors.length - 1]?.symbol;
        (parent?.children ?? symbols).push(symbol);
        ancestors.push({ depth, symbol });
    });
    return complete ? symbols : undefined;
}

function selectionRanges(
    document: TextDocument, root: Node, positions: readonly Position[], token: CancellationToken,
): SelectionRange[] | undefined {
    const selections: SelectionRange[] = [];
    for (const position of positions) {
        if (token.isCancellationRequested) return undefined;
        const offset = document.offsetAt(position);
        const ranges: Range[] = [];
        // At a token boundary select the token on the right, not the prior sibling.
        let node = offset < root.endIndex ? root.namedDescendantForIndex(offset, offset + 1) : root;
        for (; node; node = node.parent) {
            if (token.isCancellationRequested) return undefined;
            if (!authored(node) || offset < node.startIndex || offset > node.endIndex) continue;
            if (node.hasError) {
                const delimiters = foldDelimiters[node.type];
                if (delimiters && !delimiterPair(node, delimiters)) continue;
            }
            const range = rangeOf(document, node);
            if (!ranges[ranges.length - 1]?.isEqual(range)) ranges.push(range);
        }
        let selection: SelectionRange | undefined;
        for (let index = ranges.length - 1; index >= 0; index--) selection = new SelectionRange(ranges[index], selection);
        selections.push(selection ?? new SelectionRange(new Range(position, position)));
    }
    return token.isCancellationRequested ? undefined : selections;
}
