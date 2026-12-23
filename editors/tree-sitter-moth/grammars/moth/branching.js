const { blockLines, openerLine } = require("../../common/moth");
const { expressionList, qualifiedVariant } = require("../../common/expressions");
const { commaList } = require("../../common/records");
const { typeComma } = require("../../common/types");

const blockOpen = $ => alias($._block_open, "{");

// A producing `if` needs an `else:`, but the compiler reports a missing one.
// Accepting it here keeps the code after an unfinished producer structured.
function ifBlock($) {
    const line = $._body_statement;
    const separator = $._statement_break;
    const alternative = field("alternative", $.else_clause);
    const tail = seq(separator, repeat(choice(separator, seq(line, separator))));
    // An else can start only after a physical line break.
    return seq(blockOpen($), openerLine($), optional(line),
        optional(seq(tail, optional(choice(line, alternative)))), "}");
}

function match($, producing) {
    const next = repeat1($._statement_break);
    const alternative = producing ? alias($._producing_match_else, $.match_else_arm) : $.match_else_arm;
    return seq(
        "if",
        ...(producing ? [$._inline_gap] : []),
        optional(field("subject", $._ordinary_expression)),
        blockOpen($),
        repeat1(seq(next, field("arm", $.match_arm))),
        optional(seq(next, field("alternative", alternative))),
        repeat($._statement_break), "}",
    );
}

function readinessSelect($) {
    const next = repeat1($._statement_break);
    return seq(
        "if", blockOpen($),
        repeat1(seq(next, field("arm", $.when_arm))),
        optional(seq(next, field("alternative", $.match_else_arm))),
        repeat($._statement_break), "}",
    );
}

function inlineValues($) {
    const value = seq($._inline_gap, field("value", $._value));
    return seq(value, repeat(seq(typeComma($), value)));
}

const branchingRules = {
    _producer_header: $ => seq("if", $._inline_gap, field("condition", choice(
        $._ordinary_expression, $.option_condition, $.choice_condition,
    ))),
    choice_condition: $ => prec.dynamic(1, prec.left(3, seq(
        field("value", $._operator_expression), "is", field("pattern", $.variant_pattern),
    ))),
    if_statement: $ => seq(field("header", $.if_header), field("body", alias($._if_block, $.statement_block))),
    _if_block: $ => ifBlock($),
    else_clause: $ => seq("else", ":", blockLines($)),
    if_expression: $ => seq(field("header", alias($._producer_header, $.if_header)), choice(
        field("body", alias($._if_block, $.statement_block)),
        seq(
            $._inline_branch_gap, field("consequence", alias($._inline_then, $.then_statement)),
            $._inline_branch_gap, field("alternative", $.inline_else_clause),
        ),
    )),
    _inline_then: $ => seq("then", inlineValues($)),
    inline_else_clause: $ => seq("else", inlineValues($)),
    then_statement: $ => seq("then", expressionList($, "value", $._value)),

    match_expression: $ => match($, false),
    _producing_match: $ => match($, true),
    select_statement: $ => readinessSelect($),
    when_arm: $ => seq(
        "when",
        choice(
            seq(optional(seq(field("binding", $.identifier), alias($.field_separator, "="))), field("operation", $.receive_expression)),
            field("operation", $.send_expression),
        ),
        optional(seq($._inline_branch_gap, "if", field("guard", $._ordinary_expression))),
        alias($._required_arm_colon, ":"),
        field("body", $.match_arm_body),
    ),
    send_expression: $ => seq(field("value", $._ordinary_expression), ">>", field("channel", $._ordinary_expression)),

    match_arm: $ => seq("case", $._case_pattern_start, field("pattern", $._match_pattern),
        optional(seq($._inline_branch_gap, "if", field("guard", $._ordinary_expression))),
        alias($._required_arm_colon, ":"), field("body", $.match_arm_body)),
    match_else_arm: $ => seq("else", alias($._arm_colon, ":"), optional(field("body", $.match_arm_body))),
    _producing_match_else: $ => seq("else", alias($._required_arm_colon, ":"), field("body", $.match_arm_body)),
    match_arm_body: $ => seq(openerLine($), repeat($._statement_break), $._body_statement,
        repeat(seq(repeat1($._statement_break), $._body_statement))),
    _match_pattern: $ => choice(
        $._literal, $.option_pattern, $.relational_pattern, $.variant_pattern,
        alias($._bare_variant_pattern, $.variant_pattern),
    ),
    option_pattern: $ => seq("|", field("name", $.identifier), "|"),
    relational_pattern: $ => seq(
        field("operator", alias(choice("<", "<=", ">", ">="), $.symbolic_operator)),
        field("value", choice($.number, $.float, $.character)),
    ),
    // Only `case` disambiguates a bare name. In a producing condition,
    // leave `value is name` to ordinary equality unless the pattern has
    // a qualifier or payload.
    _bare_variant_pattern: $ => field("variant", $.identifier),
    variant_pattern: $ => choice(
        seq(...qualifiedVariant($), optional(field("payload", $.pattern_payload))),
        seq(field("variant", $.identifier), field("payload", $.pattern_payload)),
    ),
    pattern_payload: $ => seq(alias($._capture_open, "|"), commaList($.payload_capture), "|"),
    payload_capture: $ => seq(field("field", $.identifier), optional(seq("as", field("name", $.identifier)))),
};

module.exports = { branchingRules };
