const { codeExtras, identifier, mothExternals } = require("../../common/lexical");
const { expressionConflicts } = require("../../common/expressions");
const { mothRules } = require("../../common/moth");
const { typeExpressionRules, typeWord } = require("../../common/types");

module.exports = grammar({
    name: "moth_template",
    extras: codeExtras,
    externals: mothExternals,
    word: $ => $.identifier,
    conflicts: $ => [
        ...expressionConflicts($),
        // In `[name Type]`, the capacity name and element type are not a
        // qualified or parameterised type without their own punctuation.
        [$.type_name, $._fixed_collection_type_tail],
    ],
    rules: {
        template_file: $ => repeat($._body_item),
        ...mothRules,
        ...typeExpressionRules(),
        // Template files use the ordinary type syntax without Moth's
        // declaration scanner. Ordinary type gaps are inline whitespace here.
        _nonreceiver_name: $ => alias($._type_identifier, $.identifier),
        _type_identifier: _ => typeWord(identifier),
        _binding_type_gap: _ => token.immediate(/\p{White_Space}+/u),
        _type_comma: _ => ",",
    },
});
