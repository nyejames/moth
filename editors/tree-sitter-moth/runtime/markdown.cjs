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

function expressionClose(construction, open = construction.childForFieldName("open")) {
    if (!isDelimiter(open, "[") ||
        construction.childForFieldName("separator") || construction.childForFieldName("body")) return null;
    const close = construction.childForFieldName("close");
    if (!isDelimiter(close, "]")) return null;
    const head = validHead(construction, close);
    if (!head) return null;

    let hasExpression = false;
    for (const child of head.namedChildren) {
        if (child.isExtra) continue;
        const type = child.type;
        if (type.endsWith("_directive") || type === "if_header" || type === "loop_header") return null;

        // Grouping and a head-only construction can wrap another template value.
        // A call, operator, or other expression is opaque without type information.
        let value = child;
        while (value?.type === "grouped_expression") value = value.childForFieldName("value");
        if (!value || (value.type === "construction" && !expressionClose(value))) return null;
        hasExpression = true;
    }
    return hasExpression ? close : null;
}

function isMarkdownBody(body, implicitMarkdown) {
    const construction = body.parent;
    if (construction?.type !== "construction" || !construction.childForFieldName("body")?.equals(body)) return false;
    const open = construction.childForFieldName("open");
    const separator = construction.childForFieldName("separator");
    if (!isDelimiter(open, "[") || !isDelimiter(separator, ":")) return false;
    const head = validHead(construction, separator);
    if (head === undefined) return false;

    const formatter = head?.childForFieldName("formatter");
    if (formatter) return formatter.type === "formatter_directive" && formatter.firstChild?.type === "$md";

    // Other explicit template directives override the default; a supplied guard
    // only chooses whether its body is used and does not choose its style.
    if (head?.namedChildren.some(child => child.type.endsWith("_directive") && child.type !== "supplied_directive")) {
        return false;
    }
    if (implicitMarkdown) return true;

    let operand = construction;
    let owner = operand.parent;
    while (owner?.type === "grouped_expression" && owner.childForFieldName("value")?.equals(operand)) {
        operand = owner;
        owner = operand.parent;
    }
    return owner?.type === "documentation" && owner.childForFieldName("operand")?.equals(operand);
}

// Append in reverse traversal order. Use only the original delimiters to encode
// [] for a head-expression insert and [ for an opaque child. Never include live syntax.
function appendReverseRanges(child, type, ranges) {
    if (type === "template_text" && !child.isMissing) {
        ranges.push(rangeOf(child));
        return true;
    }
    let open;
    if (type === "construction") {
        open = child.childForFieldName("open");
        const close = expressionClose(child, open);
        if (close) ranges.push(rangeOf(close));
    } else if (child.isError) {
        const first = child.firstChild;
        open = first?.type === "construction" ? first.childForFieldName("open") : first;
        if (open?.startIndex !== child.startIndex) return false;
    }
    if (!isDelimiter(open, "[")) return false;
    ranges.push(rangeOf(open));
    return true;
}

function* markdownUnits(root) {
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
        if (type === "note_body" || type === "listing_body") continue;

        const ranges = type === "template_file" || (type === "template_body" && isMarkdownBody(node, implicitMarkdown))
            ? [] : null;
        const children = node.namedChildren;
        for (let index = children.length - 1; index >= 0; --index) {
            const child = children[index];
            const childType = child.type;
            if (childType !== "template_text") pending.push(child);
            // An unrepresentable error is a hard boundary. In reverse order,
            // discard the later suffix so the single projection keeps a safe prefix.
            if (ranges && !appendReverseRanges(child, childType, ranges)) ranges.length = 0;
        }
        if (ranges?.length) yield { body: node, includedRanges: ranges.reverse() };
    }
}

function* markdownHighlights(root, source, parser, query) {
    for (const { body, includedRanges } of markdownUnits(root)) {
        const tree = parser.parse(source, null, { includedRanges });
        if (!tree) throw new Error("Moth Markdown parse did not produce a tree");
        try {
            for (const { name, node } of query.captures(tree.rootNode)) {
                yield { body, name, range: rangeOf(node) };
            }
        } finally {
            tree.delete();
        }
    }
}

module.exports = { markdownUnits, markdownHighlights };
