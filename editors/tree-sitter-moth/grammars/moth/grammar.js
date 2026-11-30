const { codeExtras, mothExternals } = require("../../common/lexical");
const { binaryExpression, catchRules, expressionConflicts, expressionList } = require("../../common/expressions");
const { mothRules, statementLines } = require("../../common/moth");
const { typeComma, typeRules } = require("../../common/types");
const { declarationRules, sourceIdentifier } = require("./declarations");

const blockOpen = $ => alias($._block_open, "{");
const assign = $ => alias($.field_separator, "=");
const receivedValue = $ => choice($._value, $.catch_expression);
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
        $.assignment_operator, $._comparison_break,
    ],
    word: $ => $.identifier,
    conflicts: $ => [
        ...expressionConflicts($),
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
            $.binding, $.multi_binding, $.assignment, $.if_statement, $.loop_statement, $.region_statement,
        ),
        _body_statement: $ => choice(
            // The compiler decides which expression statements have effects.
            $._statement, receivedValue($),
            $.return_statement, $.break_statement, $.continue_statement, $.then_statement,
        ),
        statement_block: $ => seq(blockOpen($), statementLines($, $._body_statement), "}"),
        if_statement: $ => seq(field("header", $.if_header), field("body", alias($._if_block, $.statement_block))),
        _if_block: $ => {
            const line = $._body_statement;
            const separator = $._statement_break;
            // An alternative can start only after a physical line break.
            return seq(blockOpen($), optional(line), optional(seq(
                separator, repeat(choice(separator, seq(line, separator))),
                optional(choice(line, field("alternative", $.else_clause))),
            )), "}");
        },
        else_clause: $ => seq("else", optional(seq($._statement_break, statementLines($, $._body_statement)))),
        loop_statement: $ => seq(field("header", $.loop_header), field("body", $.statement_block)),
        break_statement: _ => "break",
        continue_statement: _ => "continue",
        return_statement: $ => choice(
            seq("return", optional(expressionList($, "value", receivedValue($)))),
            seq("return!", $._inline_gap, field("value", receivedValue($))),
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
                    field("value", choice($._value, alias($._constant_cast_catch, $.catch_expression))),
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
            field("operator", choice(assign($), $.assignment_operator)),
            field("value", receivedValue($)),
        ),
        ...typeRules,
        ...declarationRules,
        documentation: $ => seq("$doc", $._directive_operand_start, field("operand", $._value)),
        catch_body: $ => seq(blockOpen($), statementLines($, $._body_statement), "}"),
        then_statement: $ => seq("then", expressionList($, "value", $._value)),
        ...mothRules,
        binary_expression: $ => binaryExpression($, $._comparison_break),
        ...catchRules,
        identifier: _ => sourceIdentifier,
    },
});
