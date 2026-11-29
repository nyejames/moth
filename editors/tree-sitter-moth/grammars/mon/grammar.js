const { codeExternals, codeExtras, identifier, lexicalRules } = require("../../common/lexical");
const { commaList, namedEntry, recordRules } = require("../../common/records");

const valueIdentifier = $ => alias($._value_identifier, $.identifier);

module.exports = grammar({
    name: "mon",
    extras: codeExtras,
    externals: $ => [...codeExternals($), $._payload_open],
    word: $ => $.identifier,
    rules: {
        document: $ => optional(choice($.record, $.record_fields)),
        ...lexicalRules(true),
        ...recordRules,
        // Prefer a record label over a value head in error recovery so a
        // malformed value does not swallow the following field as a constructor.
        // Keep the value terminal at default priority for literal-word prefixes.
        identifier: _ => token(prec(1, identifier)),
        _value_identifier: _ => identifier,
        _value: $ => choice($._literal, $.record, $.sequence, $.map, $.nominal_record, $.choice_literal),
        nominal_record: $ => seq(field("type", valueIdentifier($)), field("arguments", $.arguments)),
        choice_literal: $ => seq(
            choice(seq(field("type", valueIdentifier($)), token.immediate("::")), "::"),
            field("variant", alias(token.immediate(identifier), $.identifier)),
            optional(field("arguments", $.arguments)),
        ),
        arguments: $ => {
            const named = commaList(alias($.argument_field, $.record_field));
            return seq(
                // An immediate whitespace token would also consume the gap in
                // `::Ready ,` and commit to a nonexistent payload.
                alias($._payload_open, "("),
                optional(choice(named, commaList($._value, named))),
                ")",
            );
        },
        argument_field: $ => namedEntry($, valueIdentifier($)),
        sequence: $ => seq("[", optional(commaList($._value)), "]"),
        map: $ => seq("[", choice("=", $.map_entries), "]"),
    },
});
