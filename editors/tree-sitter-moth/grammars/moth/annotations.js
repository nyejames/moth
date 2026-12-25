const { identifier } = require("../../common/lexical");

const invalid = ($, rule) => alias(rule, $.invalid_source_annotations);

// The external gate never consumes the physical break. Keep the ordinary
// statement-break token available to the surrounding code on recovery.
const lineTail = ($, stack, target, gate = $._annotation_break) =>
    seq(gate, token.immediate(/\r\n?|\n/), choice(stack, target));

const annotationTail = ($, stack, ...rest) =>
    choice(seq($._annotation_gap, stack), lineTail($, stack, ...rest));

// Documentation ends its line. Only a directive can share one.
const documented = ($, ...tail) => seq($.documentation_comment, lineTail($, ...tail));

const configurationTail = $ => [
    $._configuration_annotation_run,
    choice(
        field("target", alias($._configuration_binding, $.binding)),
        invalid($, $._malformed_configuration_binding),
    ),
    $._configuration_break,
];

const annotationRules = {
    annotated_declaration: $ => $._root_annotation_run,
    // After `$config`, the same run must end at an explicitly typed constant.
    _root_annotation_run: $ => choice(
        seq($._source_annotation, annotationTail($, $._root_annotation_run, field("target", $._root_item))),
        documented($, $._root_annotation_run, field("target", $._root_item)),
        seq($.constraint_clause, lineTail($, $._root_annotation_run, field("target", $._root_item))),
        seq($.configuration_directive, annotationTail($, ...configurationTail($))),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
        invalid($, $._dangling_constraint),
    ),
    _configuration_annotation_run: $ => choice(
        seq(choice($._source_annotation, $.configuration_directive), annotationTail($, ...configurationTail($))),
        documented($, ...configurationTail($)),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
    ),
    annotated_statement: $ => $._body_annotation_run,
    _body_annotation_run: $ => choice(
        documented($, $._body_annotation_run, field("target", $._body_source_item)),
        seq($._source_annotation, annotationTail($, $._body_annotation_run, field("target", $._body_source_item))),
        seq($.constraint_clause, lineTail($, $._body_annotation_run, field("target", $._body_source_item))),
        invalid($, $._dangling_annotation),
        invalid($, $._misplaced_configuration),
        invalid($, $._dangling_constraint),
    ),
    _dangling_annotation: $ => seq($._source_annotation, $._annotation_stop),
    _dangling_configuration: $ => seq($.configuration_directive, $._annotation_stop),
    _dangling_constraint: $ => seq($.constraint_clause),
    _misplaced_configuration: $ => seq($.configuration_directive),
    _source_annotation: $ => choice(
        $.export_directive,
        $.fast_math_directive,
        $.runtime_directive,
        $.region_directive,
        $.test_directive,
        $.unknown_source_directive,
    ),
    // `--[...]` at the start of a code line is an ordinary template.
    documentation_comment: $ => seq(alias($._doc_comment_open, "--"), $.construction),
    export_directive: $ => seq("$export", optional(seq($._directive_operand_start, field("operand", $.export_route)))),
    configuration_directive: _ => "$config",
    fast_math_directive: _ => "$fast_math",
    runtime_directive: _ => "$runtime",
    region_directive: $ => seq("$region", $._directive_operand_start, field("name", $.identifier)),
    test_directive: _ => "$test",
    unknown_source_directive: _ => new RegExp(String.raw`\$${identifier.source}`, "u"),
};

module.exports = { annotationRules };
