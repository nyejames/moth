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
        // A comma after `of` arguments adds an argument or ends a slot read's head.
        [$.generic_type],
    ],
    rules: {
        template_file: $ => repeat($._body_item),
        ...mothRules,
        ...typeExpressionRules(false),
        // Template files use the ordinary type syntax without Moth's
        // declaration scanner. Ordinary type gaps are inline whitespace here.
        _nonreceiver_name: $ => alias($._type_identifier, $.identifier),
        _type_identifier: _ => typeWord(identifier),
        _binding_type_gap: _ => token.immediate(/\p{White_Space}+/u),
        _type_comma: _ => ",",
    },
});
