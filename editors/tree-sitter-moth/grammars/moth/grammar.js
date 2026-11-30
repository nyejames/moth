const { codeExtras, mothExternals } = require("../../common/lexical");
const { catchRules, expressionConflicts } = require("../../common/expressions");
const { headerRules } = require("../../common/headers");
const { mothRules, statementLines } = require("../../common/moth");
const { typeRules } = require("../../common/types");

module.exports = grammar({
    name: "moth",
    extras: codeExtras,
    externals: $ => [
        ...mothExternals($),
        $._const_type_marker, $._mutable_type_marker,
        $._const_binding, $._mutable_binding,
        $._binding_type_gap,
        $._directive_operand_start,
    ],
    word: $ => $.identifier,
    conflicts: expressionConflicts,
    rules: {
        source_file: $ => statementLines($, choice(
            $._statement, $.function_definition, $.documentation,
        )),
        _statement: $ => choice($.binding, $.construction, $.if_statement, $.loop_statement),
        _body_statement: $ => choice($._statement, $.call, $.error_propagation),
        statement_block: $ => seq(
            alias($._block_open, "{"), statementLines($, $._body_statement), "}",
        ),
        if_statement: $ => seq(field("header", $.if_header), field("body", $.statement_block)),
        loop_statement: $ => seq(field("header", $.loop_header), field("body", $.statement_block)),
        function_definition: $ => seq(
            field("signature", $.function_signature), field("body", $.statement_block),
        ),
        function_signature: $ => seq(
            field("name", $.identifier),
            field("parameters", $.parameters),
            optional(field("returns", $.return_contract)),
        ),
        parameters: _ => "||",
        binding: $ => seq(
            field("name", $.identifier),
            choice(
                seq(
                    choice(
                        seq(field("type", alias($._constant_type_annotation, $.type_annotation)), field("operator", alias($.field_separator, "="))),
                        field("operator", alias($._const_binding, "#=")),
                    ),
                    field("value", choice($._value, alias($._constant_cast_catch, $.catch_expression))),
                ),
                seq(
                    choice(
                        seq(field("type", $.type_annotation), field("operator", alias($.field_separator, "="))),
                        field("operator", choice(alias($.field_separator, "="), alias($._mutable_binding, "~="))),
                    ),
                    field("value", choice($._value, $.catch_expression)),
                ),
            ),
        ),
        ...headerRules,
        ...typeRules,
        documentation: $ => seq("$doc", $._directive_operand_start, $._value),
        catch_body: $ => seq(
            alias($._block_open, "{"), statementLines($, choice($._body_statement, $.then_statement)), "}",
        ),
        then_statement: $ => seq("then", field("value", $._value)),
        ...mothRules,
        ...catchRules,
    },
});
