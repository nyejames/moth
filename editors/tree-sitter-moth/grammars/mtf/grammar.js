const { codeExtras, mothExternals } = require("../../common/lexical");
const { expressionConflicts } = require("../../common/expressions");
const { mothRules } = require("../../common/moth");

module.exports = grammar({
    name: "moth_template",
    extras: codeExtras,
    externals: mothExternals,
    word: $ => $.identifier,
    conflicts: expressionConflicts,
    rules: {
        template_file: $ => repeat($._body_item),
        ...mothRules,
    },
});
