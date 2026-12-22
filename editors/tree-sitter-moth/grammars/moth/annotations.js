const { identifier } = require("../../common/lexical");
const { binaryOperators, memberExpression, qualifiedVariant, unterminatedProviderPath } = require("../../common/expressions");

const valueDirective = ($, marker) => seq(marker, $._directive_operand_start, field("operand", $._value));
const invalid = ($, rule) => alias(rule, $.invalid_source_annotations);
const unfinishedDirective = ($, marker) => seq(marker, choice(
    $._annotation_operand_end,
    seq($._directive_operand_start, $._unfinished_annotation_operand),
));
const unfinishedMember = $ => memberExpression($, $._annotation_operand_end, $.exclusive_access);
const unfinishedCopy = $ => seq("copy", choice(
    $._annotation_operand_end, seq($._place_expression, ".", $._annotation_operand_end),
));

function annotationTail($, stack, target, gate = $._annotation_break) {
    // The external gate never consumes the physical break. Keep the ordinary
    // statement-break token available to the surrounding code on recovery.
    return choice(seq($._annotation_gap, stack),
        seq(gate, token.immediate(/\r\n?|\n/), choice(stack, target)));
}

const configurationTail = $ => annotationTail($, $._configuration_annotation_run,
    choice(
        field("target", alias($._configuration_binding, $.binding)),
        invalid($, $._malformed_configuration_binding),
    ), $._configuration_break);

const annotationRules = {
    annotated_declaration: $ => $._root_annotation_run,
    // After `$config`, the same run must end at an explicitly typed constant.
    _root_annotation_run: $ => choice(
        seq($._source_annotation, annotationTail($, $._root_annotation_run, field("target", $._root_item))),
        seq($.configuration_directive, configurationTail($)),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
        invalid($, $._unfinished_annotation),
    ),
    _configuration_annotation_run: $ => choice(
        seq(choice($._source_annotation, $.configuration_directive), configurationTail($)),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
        invalid($, $._unfinished_annotation),
    ),
    annotated_statement: $ => $._body_annotation_run,
    _body_annotation_run: $ => choice(
        seq($._source_annotation, annotationTail($, $._body_annotation_run, field("target", $._body_source_item))),
        invalid($, $._dangling_annotation),
        invalid($, $._misplaced_configuration),
        invalid($, $._unfinished_annotation),
    ),
    // Recognise an unfinished outer operand without changing the shared grammar
    // for complete expressions and their balanced children.
    _unfinished_annotation: $ => choice(
        alias($._unfinished_documentation, $.documentation), alias($._unfinished_todo, $.todo_directive),
    ),
    _unfinished_documentation: $ => unfinishedDirective($, "$doc"),
    _unfinished_todo: $ => unfinishedDirective($, "$todo"),
    _unfinished_annotation_operand: $ => choice(
        seq(
            field("operand", $._operator_expression), choice(...binaryOperators($)),
            choice($._annotation_operand_end, $._unfinished_prefix_operand),
        ),
        $._unfinished_prefix_operand,
    ),
    // A real line boundary terminates an unfinished outer prefix instead of
    // letting regular expression recovery consume the next statement.
    _unfinished_prefix_operand: $ => choice(
        seq(choice("not", "cast", "-", "~"), choice($._annotation_operand_end, $._unfinished_prefix_operand)),
        unfinishedMember($), unfinishedCopy($),
        seq(...qualifiedVariant($, $._annotation_operand_end)),
        seq(choice($.provider_path, token(unterminatedProviderPath)), $._annotation_operand_end),
    ),
    _dangling_annotation: $ => seq($._source_annotation, $._annotation_stop),
    _dangling_configuration: $ => seq($.configuration_directive, $._annotation_stop),
    _misplaced_configuration: $ => seq($.configuration_directive),
    _source_annotation: $ => choice(
        $.documentation, $.todo_directive, $.export_directive,
        $.fast_math_directive, $.safe_math_directive, $.infallible_directive,
        $.unknown_source_directive,
    ),
    documentation: $ => valueDirective($, "$doc"),
    todo_directive: $ => valueDirective($, "$todo"),
    export_directive: $ => seq("$export", optional(seq($._directive_operand_start, field("operand", $.export_route)))),
    configuration_directive: _ => "$config",
    fast_math_directive: _ => "$fast_math",
    safe_math_directive: _ => "$safe_math",
    infallible_directive: _ => "$infallible",
    unknown_source_directive: _ => new RegExp(String.raw`\$${identifier.source}`, "u"),
};

module.exports = { annotationRules };
