const { codeExtras, identifierWithNonAsciiContinuation, mothExternals } = require("../../common/lexical");
const { binaryExpression, catchRules, choiceExpression, expressionConflicts, expressionList } = require("../../common/expressions");
const { mothRules, statementLines } = require("../../common/moth");
const { typeComma, typeRules } = require("../../common/types");
const { branchingRules } = require("./branching");
const { declarationRules, sourceIdentifier } = require("./declarations");

const blockOpen = $ => alias($._block_open, "{");
const assign = $ => alias($.field_separator, "=");
const executableValue = $ => choice($._value, $.catch_expression);
const producer = $ => choice($.if_expression, alias($._producing_match, $.match_expression));
const receivedValue = $ => choice(executableValue($), producer($));
const bindingType = $ => field("type", $.type_annotation);
const bindingTarget = $ => field("target", choice($.binding_target, $.exclusive_access));

module.exports = grammar({
    name: "moth",
    extras: codeExtras,
    externals: $ => [
        ...mothExternals($),
        $._const_type_marker, $._mutable_type_marker,
        $._const_binding, $._mutable_binding,
        $._binding_type_gap,
        $._type_comma, $._return_arrow, $._trait_receiver_open,
        $.assignment_operator, $._comparison_break, $._inline_branch_gap, $._match_is, $._arm_colon,
        $._case_pattern_start, $._required_arm_colon,
        $._source_variant_start, $._source_variant_unicode_start,
    ],
    word: $ => $.identifier,
    conflicts: $ => [
        ...expressionConflicts($),
        // Producer predicates and comparisons share the `is Name` prefix.
        [$._plain_postfix, $.variant_pattern],
        [$.choice_expression, $.variant_pattern],
        [$._plain_postfix, $.payload_capture],
        // A break before another statement stays in the body; a break
        // before a branch marker or closer belongs to the arm list.
        [$.match_arm_body],
        [$.match_else_arm],
        [$.generic_type],
        // The gap before `into` can also begin an `of` application.
        [$._base_type, $.generic_type],
        // In `[name ...]`, look past the gap to distinguish `[name of T]`
        // from a fixed collection whose capacity is `name`.
        [$.type_name, $._fixed_collection_type_tail],
    ],
    rules: {
        source_file: $ => statementLines($, choice(
            $._statement, $.function_definition, $.documentation,
            $.construction, $.catch_expression, $.error_propagation,
            $.struct_declaration, $.choice_declaration, $.type_alias,
            $.trait_declaration, $.trait_conformance,
        )),
        _statement: $ => choice(
            $.binding, $.multi_binding, $.assignment, $.if_statement, $.match_expression, $.loop_statement, $.region_statement,
        ),
        _body_statement: $ => choice(
            // The compiler decides which expression statements have effects.
            $._statement, executableValue($),
            $.return_statement, $.break_statement, $.continue_statement, $.then_statement,
        ),
        statement_block: $ => seq(blockOpen($), statementLines($, $._body_statement), "}"),
        loop_statement: $ => seq(field("header", $.loop_header), field("body", $.statement_block)),
        break_statement: _ => "break",
        continue_statement: _ => "continue",
        return_statement: $ => choice(
            seq("return", optional(choice(
                expressionList($, "value", executableValue($)),
                seq($._inline_branch_gap, field("value", producer($))),
            ))),
            seq("return!", $._inline_gap, field("value", executableValue($))),
        ),
        region_statement: $ => seq(field("name", $.identifier), field("body", $.statement_block)),
        function_definition: $ => seq(
            field("signature", choice($.function_signature, $.method_signature)), field("body", $.statement_block),
        ),
        binding: $ => seq(
            field("name", $.identifier),
            choice(
                seq(
                    choice(
                        seq(field("type", alias($._constant_type_annotation, $.type_annotation)), field("operator", assign($))),
                        field("operator", alias($._const_binding, "#=")),
                    ),
                    field("value", choice($._value, alias($._constant_cast_catch, $.catch_expression), producer($))),
                ),
                seq(
                    choice(
                        seq(
                            optional(bindingType($)),
                            optional(seq($._binding_type_gap, "into", $._binding_type_gap, field("region", $.identifier))),
                            field("operator", assign($)),
                        ),
                        field("operator", alias($._mutable_binding, "~=")),
                    ),
                    field("value", receivedValue($)),
                ),
            ),
        ),
        binding_target: $ => seq(field("name", $.identifier), optional(bindingType($))),
        multi_binding: $ => seq(
            bindingTarget($), repeat1(seq(typeComma($), bindingTarget($))),
            field("operator", assign($)), field("value", receivedValue($)),
        ),
        assignment: $ => seq(
            field("target", $.exclusive_access),
            choice(
                seq(field("operator", assign($)), field("value", receivedValue($))),
                seq(field("operator", $.assignment_operator), field("value", executableValue($))),
            ),
        ),
        ...typeRules,
        ...declarationRules,
        documentation: $ => seq("$doc", $._directive_operand_start, field("operand", $._value)),
        catch_body: $ => seq(blockOpen($), statementLines($, $._body_statement), "}"),
        ...mothRules,
        ...branchingRules,
        binary_expression: $ => binaryExpression($, $._comparison_break),
        choice_expression: $ => choiceExpression($, $._source_variant),
        _source_variant: $ => choice(
            seq($._source_variant_start, $.identifier),
            seq($._source_variant_unicode_start, alias(identifierWithNonAsciiContinuation, $.identifier)),
        ),
        ...catchRules,
        identifier: _ => sourceIdentifier,
    },
});
