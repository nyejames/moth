const { identifier } = require("../../common/lexical");

const invalid = ($, rule) => alias(rule, $.invalid_source_annotations);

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
        seq($.documentation_comment, $._annotation_break, token.immediate(/\r\n?|\n/), choice($._root_annotation_run, field("target", $._root_item))),
        seq($.configuration_directive, configurationTail($)),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
    ),
    _configuration_annotation_run: $ => choice(
        seq(choice($._source_annotation, $.configuration_directive), configurationTail($)),
        seq($.documentation_comment, $._annotation_break, token.immediate(/\r\n?|\n/), choice($._configuration_annotation_run, field("target", alias($._configuration_binding, $.binding)))),
        invalid($, $._dangling_annotation),
        invalid($, $._dangling_configuration),
    ),
    annotated_statement: $ => $._body_annotation_run,
    _body_annotation_run: $ => choice(
        seq($._source_annotation, annotationTail($, $._body_annotation_run, field("target", $._body_source_item))),
        seq($.constraint_clause, $._annotation_break, token.immediate(/\r\n?|\n/), choice($._body_annotation_run, field("target", $._body_source_item))),
        seq($.documentation_comment, $._annotation_break, token.immediate(/\r\n?|\n/), choice($._body_annotation_run, field("target", $._body_source_item))),
        invalid($, $._dangling_annotation),
        invalid($, $._misplaced_configuration),
        invalid($, $.constraint_clause),
    ),
    _dangling_annotation: $ => seq($._source_annotation, $._annotation_stop),
    _dangling_configuration: $ => seq($.configuration_directive, $._annotation_stop),
    _misplaced_configuration: $ => seq($.configuration_directive),
    _source_annotation: $ => choice(
        $.export_directive,
        $.fast_math_directive,
        $.runtime_directive,
        $.region_directive,
        $.test_directive,
        $.unknown_source_directive,
    ),
    // Structured doc comment: `--[...]` at the start of a logical code line.
    // Its body uses the ordinary template construction grammar (minus the opening `[`).
    documentation_comment: $ => seq(
        alias($._doc_comment_open, "--["),
        optional(choice(
            seq(field("head", $.construction_head), optional(seq(field("separator", ":"), optional(field("body", $.template_body))))),
            seq(field("separator", ":"), optional(field("body", $.template_body))),
        )),
        field("close", "]"),
    ),
    export_directive: $ => seq("$export", optional(seq($._directive_operand_start, field("operand", $.export_route)))),
    configuration_directive: _ => "$config",
    fast_math_directive: _ => "$fast_math",
    runtime_directive: _ => "$runtime",
    region_directive: $ => seq("$region", $._directive_operand_start, field("name", $.identifier)),
    test_directive: _ => "$test",
    unknown_source_directive: _ => new RegExp(String.raw`\$${identifier.source}`, "u"),
};

module.exports = { annotationRules };
