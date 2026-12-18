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
        seq($._directive_target_start, field("target", ordinary)),
        seq($._directive_unicode_target_start, field("target", alias(identifierWithNonAsciiContinuation, $.identifier))),
    );
}

function formattedHead($, rule, suffix) {
    return seq(
        optional($._head_prefix),
        formatter(rule),
        repeat(seq(",", $._head_item)),
        suffix,
    );
}

function guardHead($, rule) {
    const format = formatter(rule);
    return choice(seq($.supplied_directive, ",", format), seq(format, ",", $.supplied_directive));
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
        field("head", choice("=", $.map_entries)),
        field("head", alias($._slot_head, $.construction_head)),
        seq(field("head", $.construction_head), optional(body($.template_body))),
        seq(field("head", alias($._controlled_head, $.construction_head)), body($.template_body)),
        seq(field("head", alias($._code_head, $.construction_head)), optional(body($.listing_body))),
        seq(field("head", alias($._controlled_code_head, $.construction_head)), body($.listing_body)),
        body($.template_body),
    ))),
    construction_head: $ => choice(
        seq(optional($._head_prefix), $._head_item),
        $._head_prefix,
        formattedHead($, $.formatter_directive, optional(",")),
    ),
    _head_prefix: $ => repeat1(seq($._head_item, ",")),
    _head_item: $ => choice($._value, $.insert_directive, $.before_directive, $.after_directive, $.fresh_directive),
    _control: $ => choice($.if_header, $.loop_header),
    _controlled_head: $ => choice(
        seq(optional($._head_prefix), $._control),
        formattedHead($, $.formatter_directive, seq(",", $._control)),
    ),
    _code_head: $ => formattedHead($, $.code_directive, optional(",")),
    _controlled_code_head: $ => formattedHead($, $.code_directive, seq(",", $._control)),
    _slot_head: $ => seq($.slot_directive, optional(",")),

    formatter_directive: $ => choice(
        "$html", "$md", "$raw", "$escape_html",
        seq("$css", optional(operand($))),
    ),
    code_directive: $ => seq("$code", optional(operand($))),
    note_directive: _ => "$note",
    slot_directive: $ => seq("$slot", optional(choice(
        seq($._slot_target, optional(seq(alias($.map_separator, "="), field("default", $._value)))),
        seq(choice(alias($._bare_slot_assign, "="), alias($.map_separator, "=")), field("default", $._value)),
    ))),
    _slot_target: $ => target($, choice($.identifier, alias(/(0_?)*[1-9](_?[0-9])*/, $.number))),
    insert_directive: $ => seq("$in", target($)),
    supplied_directive: $ => seq("$supplied", optional($._slot_target)),
    before_directive: $ => seq("$before", operand($)),
    after_directive: $ => seq("$after", operand($)),
    fresh_directive: _ => "$fresh",

    // Only an immediate body position permits a note or a supplied guard.
    // Aliases expose the same public construction/head family as value forms.
    _body_item: $ => choice($.template_text, $.construction, alias($._special_child, $.construction)),
    _special_child: $ => construction(choice(
        seq(field("head", alias($._note_head, $.construction_head)), body($.note_body)),
        seq(field("head", alias($._supplied_head, $.construction_head)), body($.template_body)),
        seq(field("head", alias($._supplied_code_head, $.construction_head)), body($.listing_body)),
    )),
    _note_head: $ => seq($.note_directive, optional(",")),
    _supplied_head: $ => seq(choice($.supplied_directive, guardHead($, $.formatter_directive)), optional(",")),
    _supplied_code_head: $ => seq(guardHead($, $.code_directive), optional(",")),
    template_body: $ => repeat1($._body_item),
    // Beat code extras so whitespace and -- stay in the authored text runs.
    template_text: bodyText,
    ...balancedRules("listing"),
    ...balancedRules("note"),
};

module.exports = { templateRules };
