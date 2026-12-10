// Shared source expressions and constructions for Moth and MTF.
const { lexicalRules } = require("./lexical");
const { expressionRules } = require("./expressions");
const { headerRules } = require("./headers");
const { recordRules } = require("./records");
const { templateRules } = require("./templates");

// The last item can end at EOF or at its enclosing delimiter.
function statementLines($, item) {
    const separator = $._statement_break;
    return seq(repeat(choice(separator, seq(item, separator))), optional(item));
}

const mothRules = {
    ...lexicalRules(),
    ...recordRules,
    ...templateRules,
    ...expressionRules,
    ...headerRules,
};

module.exports = { mothRules, statementLines };
