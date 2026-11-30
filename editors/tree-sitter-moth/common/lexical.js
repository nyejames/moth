// Shared spelling rules. Compiler and MON codec remain authoritative for validity.
const whole = /-?[0-9](_?[0-9])*/;
const fraction = /\.[0-9](_?[0-9])*/;
const exponent = /e[+-]?[0-9](_?[0-9])*/;
const identifier = /[_\p{Alphabetic}][_\p{Alphabetic}\p{N}]*/u;
const codeExtras = $ => [/\p{White_Space}+/u, $.comment];
const codeExternals = $ => [$.field_separator, $.map_separator, $._char_escape_quote];
const mothExternals = $ => [
    ...codeExternals($),
    $._payload_open, $._block_open, $._statement_break,
    $._sum_operator, $._product_operator, $._order_operator, $._power_operator,
    $._negate, $._exclusive, $._site_root_url,
    $._selection_gap, $._capture_open, $._inline_gap, $._path_member_dot,
];
const stringEscape = /\\["\\nrt]/;
const charEscape = /\\['\\nrt]/;

function escape($, ordinary, mon) {
    const simple = alias(token.immediate(ordinary), $.escape_sequence);
    return mon ? choice(simple, $.unicode_escape) : simple;
}

function lexicalRules(mon = false) {
    return {
        identifier: _ => identifier,
        number: _ => whole,
        float: _ => token(seq(whole, choice(seq(fraction, optional(exponent)), exponent))),
        // Raw content must win over the named line-comment extra, even when
        // that extra would match beyond the closing quote.
        string: $ => seq(
            '"',
            repeat(choice(
                token.immediate(prec(1, mon ? /[^"\\]+/ : /[^"\\\r\n]+/)),
                escape($, stringEscape, mon),
            )),
            token.immediate('"'),
        ),
        // Match raw Char atomically; only an opening quote followed by a
        // backslash can start the branch with a named escape child.
        character: $ => choice(
            mon ? /'[^'\\]'/ : /'[^'\\\r\n]'/,
            seq(alias($._char_escape_quote, "'"), escape($, charEscape, mon), token.immediate("'")),
        ),
        // Recognize the MON spelling only; the codec checks scalar values.
        ...(mon ? { unicode_escape: _ => token.immediate(/\\u\{[0-9a-fA-F]{1,6}\}/) } : {}),
        boolean: _ => choice("true", "false"),
        none: _ => "none",
        comment: _ => token(seq("--", /[^\r\n]*/)),
        _literal: $ => choice($.string, $.character, $.number, $.float, $.boolean, $.none),
    };
}

module.exports = { codeExternals, codeExtras, identifier, lexicalRules, mothExternals };
