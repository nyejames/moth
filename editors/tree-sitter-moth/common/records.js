function commaList(rule, tail) {
    return seq(rule, repeat(seq(",", rule)), optional(tail ? seq(",", optional(tail)) : ","));
}

function namedEntry($, name) {
    return seq(
        field("name", name),
        field("operator", $.field_separator),
        field("value", $._value),
    );
}

const recordRules = {
    record: $ => seq("(", optional($.record_fields), ")"),
    record_fields: $ => commaList($.record_field),
    record_field: $ => namedEntry($, $.identifier),
    map_entries: $ => commaList($.map_entry),
    map_entry: $ => seq(
        field("key", $._value),
        field("operator", $.map_separator),
        field("value", $._value),
    ),
};

module.exports = { commaList, namedEntry, recordRules };
