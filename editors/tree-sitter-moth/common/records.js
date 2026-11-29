function commaList(rule) {
    return seq(rule, repeat(seq(",", rule)), optional(","));
}

const recordRules = {
    record: $ => seq("(", optional($.record_fields), ")"),
    record_fields: $ => commaList($.record_field),
    record_field: $ => seq(
        field("name", $.identifier),
        field("operator", $.field_separator),
        field("value", $._value),
    ),
    map_entries: $ => commaList($.map_entry),
    map_entry: $ => seq(
        field("key", $._value),
        field("operator", $.map_separator),
        field("value", $._value),
    ),
};

module.exports = { commaList, recordRules };
