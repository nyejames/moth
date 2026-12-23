const { codeExtras, malformedUnicodeIdentifier, mothExternals } = require("../../common/lexical");
const { binaryExpression, catchRules, exportRoute, expressionConflicts, expressionList } = require("../../common/expressions");
const { blockLines, mothRules, statementLines } = require("../../common/moth");
const { typeComma, typeRules } = require("../../common/types");
const { annotationRules } = require("./annotations");
const { branchingRules } = require("./branching");
const { declarationRules, sourceIdentifier } = require("./declarations");
const { dependencyRules } = require("./dependencies");

const blockOpen = $ => alias($._block_open, "{");
const assign = $ => alias($.field_separator, "=");
const executableValue = $ => choice($._value, $.catch_expression, $.closure_expression);
const bodyExpression = $ => choice($._value, $.catch_expression);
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
    // `--[` that starts a code line between statements opens documentation. Anywhere
    // else in code the compiler rejects it, so the scanner takes the whole template.
    extras: $ => [...codeExtras($), $.invalid_documentation_comment],
    externals: $ => [
        ...mothExternals($),
        $._const_type_marker, $._mutable_type_marker,
        $._const_binding, $._mutable_binding,
        $._binding_type_gap, $._binding_optional,
        $._type_comma, $._return_arrow, $._opener_line, $._doc_comment_open, $.invalid_documentation_comment,
        $.assignment_operator, $._comparison_break, $._sum_break, $._continued_sum_operator,
        $._inline_branch_gap, $._arm_colon,
        $._case_pattern_start, $._required_arm_colon,
        $._annotation_gap, $._annotation_break, $._annotation_stop, $._configuration_break, $._annotation_operand_end,
        $._dependency_start, $._dependency_as, $._dependency_comma, $._dependency_namespace_end,
        $._dependency_continuation_comma,
        $._invalid_dependency_name, $._dependency_reserved_prefix,
    ],
    word: $ => $.identifier,
    conflicts: $ => [
        ...expressionConflicts($),
        // In the final design, binary `if cond {`, match `if subject { case ... }`
        // and subjectless `if { case/when ... }` share the opening header tokens.
        [$.if_header, $.match_expression],
        [$._producer_header, $._producing_match],
        // A qualified or payload predicate can start as an ordinary expression.
        [$.choice_expression, $.variant_pattern],
        // A break before another statement stays in the body; a break
        // before a branch marker or closer belongs to the arm list.
        [$.match_arm_body],
        [$.match_else_arm],
        [$.generic_type],
        [$._binding_generic_type],
        // The gap before `into` can also begin an `of` application.
        [$._binding_base_type, $._binding_generic_type],
        // In `[name ...]`, look past the gap to distinguish `[name of T]`
        // from a fixed collection whose capacity is `name`.
        [$.type_name, $._binding_fixed_collection_type_tail],
        // `Name = (field Type)` and `name = (field = value)` share the opening `(`.
        [$.record, $.type_body],
    ],
    rules: {
        source_file: $ => statementLines($, choice($._root_item, $.annotated_declaration, $.documentation_comment)),
        _root_item: $ => choice(
            $._statement, $.function_definition, $.dependency_clause,
            $.construction, $.call, $.catch_expression, $.error_propagation,
            $.custom_type_declaration, $.generic_declaration, $.type_alias,
            $.trait_declaration,
        ),
        _statement: $ => choice(
            $.binding, $.multi_binding, $.assignment,
            $.if_statement, $.match_expression, $.select_statement,
            $.loop_statement, $.send_statement, $.spawn_statement,
        ),
        _body_statement: $ => choice($._body_source_item, $.annotated_statement),
        _body_source_item: $ => choice(
            // The compiler decides which expression statements have effects.
            // A bare `{ ... }` at statement start is a plain scope, not a closure literal.
            $._statement, $.statement_block, bodyExpression($),
            $.return_statement, $.break_statement, $.continue_statement, $.then_statement,
        ),
        statement_block: $ => seq(blockOpen($), blockLines($), "}"),
        loop_statement: $ => seq(field("header", $.loop_header), field("body", $.statement_block)),
        break_statement: _ => "break",
        continue_statement: _ => "continue",
        spawn_statement: $ => seq(">>", field("call", $.call)),
        send_statement: $ => seq(
            field("value", $._ordinary_expression), ">>", field("channel", $._ordinary_expression),
            optional(seq(token(prec(-1, "catch")),
                optional(seq(alias($._capture_open, "|"), $._inline_gap, field("binding", $.identifier), $._inline_gap, token.immediate("|"))),
                field("handler", $.catch_body))),
        ),
        return_statement: $ => choice(
            seq("return", optional(choice(
                expressionList($, "value", executableValue($)),
                seq($._inline_branch_gap, field("value", producer($))),
            ))),
            seq("return!", $._inline_gap, field("value", executableValue($))),
        ),
        function_definition: $ => seq(
            field("name", $.identifier),
            optional(field("qualifier", alias($._const_type_marker, "#"))),
            field("open", blockOpen($)),
            optional(field("signature", $.callable_head)),
            field("separator", ":"),
            field("body", blockLines($)),
            field("close", "}"),
        ),
        closure_expression: $ => seq(
            field("open", blockOpen($)),
            optional(field("head", $.closure_head)),
            field("separator", ":"),
            blockLines($),
            field("close", "}"),
        ),
        closure_head: $ => prec.right(seq(
            repeat($._statement_break),
            choice(
                seq(
                    repeat1(seq(field("constraint", $.constraint_clause), repeat($._statement_break), typeComma($), repeat($._statement_break))),
                    optional(seq(
                        field("parameter", $.identifier),
                        repeat(seq(repeat($._statement_break), typeComma($), repeat($._statement_break), field("parameter", $.identifier))),
                        optional(seq(repeat($._statement_break), typeComma($))),
                        repeat($._statement_break),
                    )),
                ),
                seq(
                    field("parameter", $.identifier),
                    repeat(seq(repeat($._statement_break), typeComma($), repeat($._statement_break), field("parameter", $.identifier))),
                    optional(seq(repeat($._statement_break), typeComma($))),
                    repeat($._statement_break),
                ),
            ),
        )),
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
        catch_body: $ => seq(blockOpen($), blockLines($), "}"),
        ...mothRules,
        // Override arguments/named_argument after mothRules so closures are accepted in calls
        // while still rejecting positional arguments after named arguments.
        arguments: $ => seq(
            alias($._payload_open, "("),
            optional(choice(
                seq(
                    choice($._value, $.closure_expression),
                    repeat(seq(",", choice($._value, $.closure_expression))),
                    repeat(seq(",", $.named_argument)),
                    optional(","),
                ),
                seq($.named_argument, repeat(seq(",", $.named_argument)), optional(",")),
            )),
            ")",
        ),
        named_argument: $ => seq(
            field("name", $.identifier),
            field("operator", $.field_separator),
            field("value", choice($._value, $.closure_expression)),
        ),
        ...branchingRules,
        binary_expression: $ => binaryExpression($, $._comparison_break, $._sum_break),
        ...catchRules,
        identifier: _ => sourceIdentifier,
    },
});
