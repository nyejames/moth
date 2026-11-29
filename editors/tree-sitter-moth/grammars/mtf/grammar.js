const { codeExternals, codeExtras } = require("../../common/lexical");
const { mothRules } = require("../../common/moth");

module.exports = grammar({
    name: "moth_template",
    extras: codeExtras,
    externals: codeExternals,
    word: $ => $.identifier,
    rules: {
        template_file: $ => repeat(choice($.template_text, $.construction)),
        ...mothRules,
    },
});
