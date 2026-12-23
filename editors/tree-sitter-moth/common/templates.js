// Both Moth roots enter the same authored construction grammar.
const { identifierWithNonAsciiContinuation } = require("./lexical");

function construction(headOrBody) {
    return seq(field("open", "["), headOrBody, field("close", "]"));
}

function body(rule) {
    return seq(field("separator", ":"), optional(field("body", rule)));
}

function formatter(rule) {
    return field("formatter", rule);
}

function operand($) {
    return seq($._directive_operand_start, field("operand", $._value));
}

function target($, ordinary = $.identifier) {
    // A reserved ASCII prefix may start a name only with a valid identifier continuation.
    return choice(
        seq($._slot_key_start, field("target", ordinary)),
        seq($._slot_key_unicode_start, field("target", alias(identifierWithNonAsciiContinuation, $.identifier))),
    );
}

// A read, guard or slot loop names a bare key or a positive position.
const slotKey = $ => target($, choice($.identifier, alias(/(0_?)*[1-9](_?[0-9])*/, $.number)));

// A type follows its key. An empty key keeps its comma, so `[from Name]` stays
// a key and `[from, Name]` a type.
function typedSlot($, introducer, suffix) {
    const type = field("type", $._type);
    return choice(
        seq(introducer, slotKey($), type, suffix),
        // This comma starts the type. It never trails a bare `from`.
        prec(1, seq(introducer, ",", type, suffix)),
    );
}

const slotDefault = $ => optional(seq("=", field("default", $._value)));
const slotTest = $ => seq("is", choice(
    field("test", choice($.boolean, $.none)),
    seq("|", field("name", $.identifier), "|"),
));

const headItem = $ => choice($._value, $.spread_expression, $.slot_insert);
const headComments = $ => repeat($.head_comment);
const headComma = $ => seq(headComments($), ",", headComments($));
// Keep a leading insert's comma apart from the other items, so a whole
// argument and an ordinary head stay together until `]` or `:` decides.
const headPrefix = $ => choice($._insert_prefix, seq(optional($._insert_prefix), $._head_items));

function formattedHead($, rule, suffix) {
    return seq(
        headComments($),
        optional(headPrefix($)),
        formatter(rule),
        repeat(seq(headComma($), headItem($))),
        suffix,
    );
}
// Comments can stand where an optional trailing comma would.
const headEnd = $ => choice(headComments($), headComma($));
// Slot loops and guards own their heads and share them only with a preceding formatter.
function slotHead($, rule, form) {
    return seq(headComments($), rule, form);
}

// Quoting and comments do not shield brackets in literal bodies. Generate
// the same balanced structure for each mode, retaining distinct public nodes.
const bodyText = () => token(prec(2, /[^\[\]]+/));
function balancedRules(name) {
    const body = `${name}_body`;
    const brackets = `${name}_brackets`;
    const text = `${name}_text`;
    return {
        [body]: $ => repeat1(choice($[text], $[brackets])),
        [brackets]: $ => seq("[", optional($[body]), "]"),
        [text]: bodyText,
    };
}

const templateRules = {
    construction: $ => construction(optional(choice(
        seq(headComments($), field("head", choice("=", $.map_entries))),
        field("head", alias($._slot_read_head, $.construction_head)),
        field("head", alias($._whole_insert_head, $.construction_head)),
        seq(field("head", $.construction_head), optional(body($.template_body))),
        seq(field("head", alias($._controlled_head, $.construction_head)), body($.template_body)),
        seq(field("head", alias($._slot_loop_head, $.construction_head)), body($.template_body)),
        seq(field("head", alias($._slot_loop_code_head, $.construction_head)), body($.listing_body)),
        seq(field("head", alias($._code_head, $.construction_head)), optional(body($.listing_body))),
        seq(field("head", alias($._controlled_code_head, $.construction_head)), body($.listing_body)),
        body($.template_body),
    ))),
    construction_head: $ => choice(
        seq(
            headComments($),
            choice(
                seq(optional(headPrefix($)), headItem($), headComments($)),
                headPrefix($),
            ),
        ),
        formattedHead($, $.formatter_directive, headEnd($)),
        repeat1($.head_comment),
    ),
    _insert_prefix: $ => prec(1, seq($.slot_insert, headComma($))),
    _head_items: $ => repeat1(seq(headItem($), headComma($))),
    // One value and no body is the insert's whole argument. The head owns it
    // because the insert node has already closed when the colon could follow.
    _whole_insert_head: $ => prec(1, seq(
        headComments($), $._insert_prefix, field("value", $._value),
        headEnd($),
    )),
    spread_expression: $ => seq("..", field("operand", $._ordinary_expression)),
    _control: $ => choice($.if_header, $.loop_header),
    _controlled_head: $ => choice(
        seq(headComments($), optional(headPrefix($)), $._control),
        formattedHead($, $.formatter_directive, seq(headComma($), $._control)),
    ),
    _code_head: $ => formattedHead($, $.code_directive, headEnd($)),
    _controlled_code_head: $ => formattedHead($, $.code_directive, seq(headComma($), $._control)),
    _slot_read_head: $ => seq(headComments($), $.slot_read, headEnd($)),
    // A code formatter keeps the listing body mode.
    _slot_loop_head: $ => slotHead($, optional(seq(formatter($.formatter_directive), headComma($))),
        alias($._slot_loop, $.loop_header)),
    _slot_loop_code_head: $ => slotHead($, seq(formatter($.code_directive), headComma($)),
        alias($._slot_loop, $.loop_header)),
    _slot_loop: $ => seq("loop", field("source", $.slot_source), field("bindings", $.loop_bindings)),

    formatter_directive: $ => choice(
        "$html", "$md", "$raw", "$escape_html",
        seq("$css", optional(operand($))),
    ),
    code_directive: $ => seq("$code", optional(operand($))),
    // A read owns its whole head and has no body.
    slot_read: $ => choice(
        seq("from", optional(slotKey($)), slotDefault($)),
        typedSlot($, "from", slotDefault($)),
    ),
    // An insert always names its destination.
    slot_insert: $ => seq("in", target($)),
    // Without a test a guard asks for presence, so only a predicate takes a type.
    slot_guard: $ => choice(
        seq("if", "from", optional(slotKey($)), optional(slotTest($))),
        typedSlot($, seq("if", "from"), slotTest($)),
    ),
    slot_source: $ => seq("from", optional(slotKey($)), field("type", $.slot_type)),
    // The outer type is one growable collection. Its element uses the root's
    // ordinary type syntax, so fixed and optional elements remain valid.
    slot_type: $ => seq("[", field("element", $._type), "]"),

    // Only an immediate body position permits a presence guard.
    // Aliases expose the same public construction/head family as value forms.
    _body_item: $ => choice($.template_text, $.construction, alias($._special_child, $.construction)),
    _special_child: $ => construction(choice(
        seq(field("head", alias($._guard_head, $.construction_head)), body($.template_body)),
        seq(field("head", alias($._guard_code_head, $.construction_head)), body($.listing_body)),
    )),
    _guard_head: $ => slotHead($, optional(seq(formatter($.formatter_directive), headComma($))),
        seq($.slot_guard, headEnd($))),
    _guard_code_head: $ => slotHead($, seq(formatter($.code_directive), headComma($)),
        seq($.slot_guard, headEnd($))),
    template_body: $ => repeat1($._body_item),
    // Beat code extras so whitespace and -- stay in the authored text runs.
    template_text: bodyText,
    ...balancedRules("listing"),
};

module.exports = { templateRules };
