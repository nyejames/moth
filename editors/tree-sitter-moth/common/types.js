// Binding consumers field type_annotation as `type`. Other type sites use
// _type directly so a binding qualifier never becomes part of a type.
// Callable signatures field return_contract (including `->`) as `returns`.

// A comma in these delimiter-free lists promises another argument or slot.
function typeList(item) {
    return seq(item, repeat(seq(",", item)));
}

const typeRules = {
    type_annotation: $ => seq(
        // The next logical line starts a sibling, not a missing binding type.
        choice(
            field("qualifier", alias($._mutable_type_marker, "~")),
            $._binding_type_gap,
        ),
        $._type,
    ),
    _constant_type_annotation: $ => seq(field("qualifier", alias($._const_type_marker, "#")), $._type),
    _type: $ => choice($._base_type, $.generic_type, $.optional_type),
    _base_type: $ => choice($.type_name, $.collection_type, $.fixed_collection_type, $.map_type),
    type_name: $ => choice($.builtin_type, $.identifier),
    builtin_type: _ => choice(
        "Bool", "String", "Char", "Byte", "None", "True", "False", "Error",
        "I8", "I16", "I32", "I64", "U8", "U16", "U32", "U64",
        "F16", "F32", "F64",
        /Dec(0|[1-9]|[1-9][0-9]|1[0-9][0-9]|2[0-4][0-9]|25[0-6])?/,
    ),
    collection_type: $ => seq("[", field("element", $._type), "]"),
    fixed_collection_type: $ => seq(
        "[",
        choice(
            // Do not split an exponent or malformed whole spelling into a
            // capacity and a type name. Width and constant identity are semantic.
            seq(
                field("capacity", alias(/(0_?)*[1-9](_?[0-9])*/, $.number)),
                token.immediate(/\p{White_Space}+/u),
            ),
            field("capacity", $.identifier),
        ),
        field("element", $._type),
        "]",
    ),
    map_type: $ => seq("[", field("key", $._type), field("operator", $.map_separator), field("value", $._type), "]"),
    optional_type: $ => seq(field("type", choice($._base_type, $.generic_type)), field("operator", token.immediate("?"))),
    // A bracket-delimited argument can contain its own application. Bare
    // `of` arguments greedily own commas in type-only sites; a future named
    // parameter list must distinguish its `, name Type` delimiter.
    generic_type: $ => prec.right(seq(
        field("constructor", $.type_name),
        "of",
        typeList(field("argument", $._base_type)),
    )),
    return_contract: $ => seq("->", choice(
        field("never", $.never_return),
        field("error", $.error_return_slot),
        seq(typeList(field("success", $._type)), optional(seq(",", field("error", $.error_return_slot)))),
    )),
    never_return: _ => field("operator", "!"),
    error_return_slot: $ => seq(field("type", $._type), field("operator", token.immediate("!"))),
};

module.exports = { typeRules };
