const { codeExtras, mothExternals } = require("../../common/lexical");
const { catchRules, expressionConflicts } = require("../../common/expressions");
const { mothRules, statementLines } = require("../../common/moth");
const { typeRules } = require("../../common/types");
const { declarationRules, sourceIdentifier } = require("./declarations");

module.exports = grammar({
    name: "moth",
    extras: codeExtras,
    externals: $ => [
        ...mothExternals($),
        $._const_type_marker, $._mutable_type_marker,
        $._const_binding, $._mutable_binding,
        $._binding_type_gap,
        $._type_comma, $._return_arrow, $._trait_receiver_open,
    ],
    word: $ => $.identifier,
    conflicts: $ => [
        ...expressionConflicts($),
        [$.generic_type],
        // In `[name ...]`, look past the gap to distinguish `[name of T]`
        // from a fixed collection whose capacity is `name`.
        [$.type_name, $._fixed_collection_type_tail],
    ],
    rules: {
        source_file: $ => statementLines($, choice(
            $._statement, $.function_definition, $.documentation,
            $.struct_declaration, $.choice_declaration, $.type_alias,
            $.trait_declaration, $.trait_conformance,
        )),
        _statement: $ => choice($.binding, $.construction, $.if_statement, $.loop_statement),
        _body_statement: $ => choice($._statement, $.call, $.error_propagation),
        statement_block: $ => seq(
            alias($._block_open, "{"), statementLines($, $._body_statement), "}",
        ),
        if_statement: $ => seq(field("header", $.if_header), field("body", $.statement_block)),
        loop_statement: $ => seq(field("header", $.loop_header), field("body", $.statement_block)),
        function_definition: $ => seq(
            field("signature", choice($.function_signature, $.method_signature)), field("body", $.statement_block),
        ),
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
        ...typeRules,
        ...declarationRules,
        documentation: $ => seq("$doc", $._directive_operand_start, field("operand", $._value)),
        catch_body: $ => seq(
            alias($._block_open, "{"), statementLines($, choice($._body_statement, $.then_statement)), "}",
        ),
        then_statement: $ => seq("then", field("value", $._value)),
        ...mothRules,
        ...catchRules,
        identifier: _ => sourceIdentifier,
    },
});
