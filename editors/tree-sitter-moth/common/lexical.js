// Shared spelling rules. Compiler and MON codec remain authoritative for validity.
const whole = /-?[0-9](_?[0-9])*/;
const fraction = /\.[0-9](_?[0-9])*/;
const exponent = /e[+-]?[0-9](_?[0-9])*/;
const identifierStart = String.raw`_\p{Alphabetic}`;
const identifierContinue = String.raw`${identifierStart}\p{N}`;
const identifier = new RegExp(`[${identifierStart}][${identifierContinue}]*`, "u");
// A reserved ASCII prefix can start a longer name, but only an actual
// non-ASCII identifier scalar continues it, not arbitrary punctuation.
const identifierWithNonAsciiContinuation = new RegExp(
    String.raw`[_A-Za-z][_A-Za-z0-9]*[[${identifierContinue}]&&[^\x00-\x7f]][${identifierContinue}]*`, "v",
);
// A failed approximate scanner candidate must not skip to a later binding.
const invalidUnicodeScalar = characters => String.raw`[^${characters}\p{White_Space}\x00-\x7f]`;
const approximateIdentifierTail = String.raw`(?:[_A-Za-z0-9]|[^\p{White_Space}\x00-\x7f])*`;
const malformedUnicodeIdentifier = new RegExp(
    `(?:${identifier.source}${invalidUnicodeScalar(identifierContinue)}|${invalidUnicodeScalar(identifierStart)})` +
    approximateIdentifierTail, "u",
);
// The scanner never emits `_head_end`. Its validity marks where a comment has
// to leave an unmatched `]` for the enclosing bracket.
const headEnd = $ => optional($._head_end);
const codeExtras = $ => [/\p{White_Space}+/u, $.comment];
const codeExternals = $ => [$.field_separator, $.map_separator, $._char_escape_quote];
const mothExternals = $ => [
    ...codeExternals($),
    $._payload_open, $._block_open, $._statement_break,
    $._sum_operator, $._product_operator, $._order_operator, $._power_operator,
    $._negate, $._exclusive, $._site_root_url,
    $._selection_gap, $._capture_open, $._inline_gap, $._path_member_dot,
    $._directive_operand_start, $._slot_key_start, $._slot_key_unicode_start,
    $._source_variant_start, $._source_variant_unicode_start,
    // `comment` is also an ordinary token. Only a bracket that can close needs the scanner's form.
    $._head_end, $.comment, $._inferred_variant_separator, $._source_char_escape,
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
        // The opener requires a following backslash. Making the source escape
        // optional lets an ERROR inside the literal recover at its own quote;
        // it cannot turn an empty literal into a valid character.
        character: $ => choice(
            mon ? /'[^'\\]'/ : /'[^'\\\r\n]'/,
            seq(alias($._char_escape_quote, "'"),
                mon ? escape($, charEscape, true) : optional(alias($._source_char_escape, $.escape_sequence)),
                token.immediate("'")),
        ),
        // Recognize the MON spelling only; the codec checks scalar values.
        ...(mon ? { unicode_escape: _ => token.immediate(/\\u\{[0-9a-fA-F]{1,6}\}/) } : {}),
        boolean: _ => choice("true", "false"),
        none: _ => "none",
        comment: _ => token(seq("--", /[^\r\n]*/)),
        _literal: $ => choice($.string, $.character, $.number, $.float, $.boolean, $.none),
    };
}

module.exports = {
    codeExternals, codeExtras, headEnd, identifier, identifierWithNonAsciiContinuation, lexicalRules,
    malformedUnicodeIdentifier, mothExternals,
};
