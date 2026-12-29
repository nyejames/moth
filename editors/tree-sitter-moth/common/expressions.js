const { identifierWithNonAsciiContinuation } = require("./lexical");
const { argumentList, commaList, namedEntry } = require("./records");
const { typeComma } = require("./types");

function binary(left, operator, right, continuation) {
    return seq(
        field("left", left), ...(continuation ? [continuation] : []),
        field("operator", operator), field("right", right),
    );
}

function member($, receiver, dot = ".", name = $.identifier) {
    return seq(field("receiver", receiver), dot, field("name", name));
}

function memberExpression($, name, alternateReceiver) {
    return choice(
        member($, choice($._plain_postfix, $._call_like, $._direct_propagation,
            ...(alternateReceiver ? [alternateReceiver] : [])), ".", name),
        // A dot attached to a bare component is path text, not a separator.
        member($, $._bare_file_value, alias($._path_member_dot, "."), name),
    );
}

function grouped(value) {
    return seq("(", field("value", value), ")");
}

function unary(operator, operand) {
    return seq(field("operator", operator), field("operand", operand));
}

// Paths live only in code positions, never in template body text. Keep the
// extensionless provider and explicitly extended file forms distinct.
const componentDelimiters = String.raw`\p{Cc}\p{White_Space}./\\\[\]{},()<>:"|?*`;
const bareStart = `[^${componentDelimiters};@]`;
const bareCharacter = `[^${componentDelimiters};]`;
const quotedCharacter = `(?: |[^${componentDelimiters}])`;

function pathComponents(start, character) {
    const undotted = `(?:${start}|\\.${character})${character}*`;
    const extended = `(?:${start}|\\.)(?:${character}|\\.)*\\.${character}+`;
    return { undotted, extended };
}

const bare = pathComponents(bareStart, bareCharacter);
const quoted = pathComponents(quotedCharacter, quotedCharacter);
const provider = `(?:${bare.undotted}|"${quoted.undotted}")`;
const quotedFile = `"${quoted.extended}"`;
const file = `(?:${bare.extended}|${quotedFile})`;
const pathPrefix = `@(?:(?:${provider}|${file})[/\\\\])*`;
const exportRoute = new RegExp(`@${bare.undotted}(?:/${bare.undotted})*`, "u");
// Match the complete broken path, not a standalone slash that could hide
// ordinary string escape or dependency errors during lexer recovery.
const unterminatedProviderPath = new RegExp(`${pathPrefix}${provider}[/\\\\]`, "u");

function binaryOperators($) {
    const symbolic = token => alias(token, $.symbolic_operator);
    return [
        "or", "and", choice("is", alias($._is_not, $.comparison_operator), symbolic($._order_operator)),
        symbolic($._sum_operator), symbolic($._product_operator), symbolic($._power_operator),
    ];
}

function binaryExpression($, comparisonBreak, sumBreak) {
    const expression = $._operator_expression;
    const [or, and, comparison, sum, product, power] = binaryOperators($);
    return choice(
        prec.left(1, binary(expression, or, expression)),
        prec.left(2, binary(expression, and, expression)),
        prec.left(3, binary(expression, comparison, expression, comparisonBreak && optional(comparisonBreak))),
        prec.left(4, binary(expression, sum, expression)),
        ...(sumBreak ? [prec.left(4, binary(
            expression, alias($._continued_sum_operator, $.symbolic_operator), expression, sumBreak,
        ))] : []),
        prec.left(5, binary(expression, product, expression)),
        prec.right(6, binary(expression, power, expression)),
    );
}

function qualifiedVariant($, variant = $._source_variant) {
    return [field("type", $.identifier), token.immediate("::"), field("variant", variant)];
}

const expressionRules = {
    _value: $ => $._ordinary_expression,
    _ordinary_expression: $ => choice($._operator_expression, $.cast_expression),
    _operator_expression: $ => choice($._postfix_expression, $._nonpostfix_operator),
    _nonpostfix_operator: $ => choice($.unary_expression, $.copy_expression, $.receive_expression, $.binary_expression),
    binary_expression: $ => binaryExpression($),
    _is_not: _ => prec(8, seq("is", "not")),
    unary_expression: $ => prec.right(7, unary(choice("not", alias($._negate, "-")), $._operator_expression)),
    receive_expression: $ => prec.right(7, unary("<<", $._operator_expression)),
    cast_expression: $ => seq("cast", field("operand", $._operator_expression)),
    copy_expression: $ => seq("copy", field("operand", $._place_expression)),
    exclusive_access: $ => unary(alias($._exclusive, "~"), $._place_expression),

    _place_expression: $ => choice(
        $.identifier,
        alias($._place_member, $.member),
        alias($._grouped_place, $.grouped_expression),
    ),
    _place_member: $ => member($, $._place_expression),
    _grouped_place: $ => grouped($._place_expression),
    _postfix_expression: $ => choice($._noncall_postfix, $._call_like, $._direct_propagation),
    _noncall_postfix: $ => choice($._plain_postfix, $._bare_file_value, $.exclusive_access),
    _plain_postfix: $ => choice(
        $._literal, $.identifier, $.record, $.construction, $.grouped_expression,
        $._quoted_file_value, $.site_root_url, $.qualified_reference, $.choice_expression, $.member,
    ),
    // Parentheses preserve whether the immediate operand is a call, an
    // explicit propagation, or neither, without cloning the operator rules.
    _noncall_expression: $ => choice($._noncall_postfix, $._nonpostfix_operator, $.cast_expression),
    grouped_expression: $ => grouped($._noncall_expression),
    _call_like: $ => choice($.call, alias($._grouped_call, $.grouped_expression)),
    _grouped_call: $ => grouped($._call_like),
    _direct_propagation: $ => choice(
        $.option_propagation, $.error_propagation, alias($._grouped_propagation, $.grouped_expression),
    ),
    _grouped_propagation: $ => grouped($._direct_propagation),
    member: $ => prec.left(memberExpression($)),
    _mutable_member: $ => member($, $.exclusive_access),
    call: $ => prec.left(seq(
        field("callee", choice($.identifier, $.qualified_reference, $.member, alias($._mutable_member, $.member))),
        field("arguments", $.arguments),
    )),
    arguments: $ => seq(alias($._payload_open, "("), optional(argumentList($, $.named_argument)), ")"),
    named_argument: $ => namedEntry($, $.identifier),
    choice_expression: $ => prec.right(seq(
        choice(
            seq(...qualifiedVariant($)),
            // Emit standalone `::` from the scanner so one token works in both
            // heads and ordinary expressions without shifting `else if` recovery.
            seq(alias($._inferred_variant_separator, "::"), field("variant", $._source_variant)),
        ),
        optional(field("arguments", $.arguments)),
    )),
    _source_variant: $ => choice(
        seq($._source_variant_start, $.identifier),
        seq($._source_variant_unicode_start, alias(identifierWithNonAsciiContinuation, $.identifier)),
    ),
    option_propagation: $ => prec(8, seq(field("operand", choice($._postfix_expression, $.receive_expression)), token.immediate("?"))),
    error_propagation: $ => seq(field("operand", $._call_like), token.immediate("!")),

    _bare_file_path: _ => token(new RegExp(pathPrefix + bare.extended, "u")),
    _quoted_file_path: _ => token(new RegExp(pathPrefix + quotedFile, "u")),
    // Share the gap with qualified references so the ordinary word lexer
    // can still select `is`/`and`/`or` after an unselected file path.
    _bare_file_value: $ => seq(alias($._bare_file_path, $.file_path), optional($._selection_gap)),
    _quoted_file_value: $ => seq(alias($._quoted_file_path, $.file_path), optional($._selection_gap)),
    site_root_url: $ => $._site_root_url,
    provider_path: _ => token(new RegExp(pathPrefix + provider, "u")),
    qualified_reference: $ => seq(
        field("provider", choice(
            $.provider_path,
            alias($._bare_file_path, $.provider_path),
            alias($._quoted_file_path, $.provider_path),
        )),
        $._selection_gap,
        field("name", $.identifier),
    ),

    // Capture syntax is a condition header, not a general comparison operator.
    option_condition: $ => prec.left(3, seq(
        field("value", $._operator_expression), "is", "|",
        optional(field("qualifier", alias($._exclusive, "~"))),
        field("name", $.identifier), "|",
    )),
    choice_condition: $ => prec.dynamic(1, prec.left(3, seq(
        field("value", $._operator_expression), "is",
        field("pattern", choice($.variant_pattern, alias($._common_payload, $.pattern_payload))),
    ))),
    // Only `case` disambiguates a bare name. In a producing or header condition,
    // leave `value is name` to ordinary equality unless the pattern has
    // a qualifier or payload.
    variant_pattern: $ => choice(
        seq(...qualifiedVariant($), optional(field("payload", $.pattern_payload))),
        seq(field("variant", $.identifier), field("payload", $.pattern_payload)),
    ),
    pattern_payload: $ => seq(alias($._capture_open, "|"), commaList($.payload_capture), "|"),
    // A single bare name keeps the existing option shape. A rename or a list
    // unambiguously selects common fields, with no variant before the pipes.
    _common_payload: $ => seq("|", commaList($.payload_capture), "|"),
    payload_capture: $ => seq(
        optional(field("qualifier", alias($._exclusive, "~"))),
        field("field", $.identifier),
        optional(seq("as", field("name", $.identifier))),
    ),
};

function expressionList($, name, expression) {
    const value = field(name, expression);
    return seq(value, repeat(seq(typeComma($), value)));
}

function catchExpression($, protectedExpression, fallback) {
    return prec.right(seq(
        // Inside an argument, recover `catch` as a word instead of
        // manufacturing a closing parenthesis to start an outer handler.
        field("protected", protectedExpression), token(prec(-1, "catch")),
        optional(seq(
            alias($._capture_open, "|"), $._inline_gap, field("binding", $.identifier),
            $._inline_gap, token.immediate("|"),
        )),
        choice(
            seq($._inline_gap, token.immediate("then"), $._inline_gap, fallback),
            field("handler", $.catch_body),
        ),
    ));
}

const catchRules = {
    // A direct propagation, even grouped, already handles its own result.
    // The compiler checks propagation nested inside other operands.
    _protected_expression: $ => choice($._noncall_expression, $._call_like),
    catch_expression: $ => catchExpression($, $._protected_expression, expressionList($, "fallback", $._ordinary_expression)),
    // A constant or typed default receives one value. A following comma
    // in a member list starts the next declaration, not another fallback.
    _constant_cast_catch: $ => catchExpression($, $.cast_expression, field("fallback", $._ordinary_expression)),
};

// A dot after `~place` may extend the place or begin the final method suffix.
// The argument opener distinguishes the two readings.
// A qualified or payload predicate can start as an ordinary expression.
const expressionConflicts = $ => [
    [$.exclusive_access, $._place_member],
    [$.choice_expression, $.variant_pattern],
];

module.exports = {
    binaryExpression, binaryOperators, catchRules, exportRoute,
    expressionConflicts, expressionList, expressionRules, memberExpression, qualifiedVariant,
    unterminatedProviderPath,
};
