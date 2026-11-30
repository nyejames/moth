const {
    codeExtras, identifierWithNonAsciiContinuation, malformedUnicodeIdentifier, mothExternals,
} = require("../../common/lexical");
const { binaryExpression, catchRules, choiceExpression, exportRoute, expressionConflicts, expressionList } = require("../../common/expressions");
const { mothRules, statementLines } = require("../../common/moth");
const { typeComma, typeRules } = require("../../common/types");
const { annotationRules } = require("./annotations");
const { branchingRules } = require("./branching");
const { declarationRules, sourceIdentifier } = require("./declarations");
const { dependencyRules } = require("./dependencies");

const blockOpen = $ => alias($._block_open, "{");
const assign = $ => alias($.field_separator, "=");
const executableValue = $ => choice($._value, $.catch_expression);
const producer = $ => choice($.if_expression, alias($._producing_match, $.match_expression));
const receivedValue = $ => choice(executableValue($), producer($));
const bindingType = $ => field("type", $.type_annotation);
const bindingTarget = $ => field("target", choice($.binding_target, $.exclusive_access));
const constantType = $ => field("type", alias($._constant_type_annotation, $.type_annotation));
const constantValue = $ => field("value", choice($._value, alias($._constant_cast_catch, $.catch_expression), producer($)));
const configurationBinding = ($, name) => seq(
    name, constantType($), optional(seq(field("operator", assign($)), constantValue($))),
);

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
        $._annotation_gap, $._annotation_break, $._annotation_stop, $._configuration_break, $._annotation_operand_end,
        $._dependency_start, $._dependency_as, $._dependency_comma, $._dependency_namespace_end,
        $._dependency_continuation_comma,
        $._invalid_dependency_name, $._dependency_reserved_prefix,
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
        source_file: $ => statementLines($, choice($._root_item, $.annotated_declaration)),
        _root_item: $ => choice(
            $._statement, $.function_definition, $.dependency_clause,
            $.construction, $.call, $.catch_expression, $.error_propagation,
            $.struct_declaration, $.choice_declaration, $.type_alias,
            $.trait_declaration, $.trait_conformance,
        ),
        _statement: $ => choice(
            $.binding, $.multi_binding, $.assignment, $.if_statement, $.match_expression, $.loop_statement, $.region_statement,
        ),
        _body_statement: $ => choice($._body_source_item, $.annotated_statement),
        _body_source_item: $ => choice(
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
                        seq(constantType($), field("operator", assign($))),
                        field("operator", alias($._const_binding, "#=")),
                    ),
                    constantValue($),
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
        _configuration_binding: $ => configurationBinding($, field("name", $.identifier)),
        _malformed_configuration_binding: $ => configurationBinding($, $.invalid_configuration_name),
        invalid_configuration_name: $ => $._malformed_configuration_name,
        _malformed_configuration_name: _ => token(prec(1, malformedUnicodeIdentifier)),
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
        ...annotationRules,
        ...dependencyRules,
        export_route: _ => token(exportRoute),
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
