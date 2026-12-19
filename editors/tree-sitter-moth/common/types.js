// Binding consumers field type_annotation as `type`. Other type sites use
// _type directly so a binding qualifier never becomes part of a type.
// Callable signatures field return_contract (including `->`) as `returns`.

// Distinguish exact declaration words and builtins without cutting off longer
// names. The ordinary source word token still owns expression keywords.
const typeWord = spelling => token(prec(-1, spelling));

// Delimiter-free header commas stay on their item's line. Named member
// lists use the same comma so GLR can distinguish a member from an `of` arg.
const typeComma = $ => alias($._type_comma, ",");
function typeList($, item) {
    return seq(item, repeat(seq(typeComma($), $._inline_gap, item)));
}

function returnSlot(type) {
    return seq(field("type", type), field("operator", token.immediate("!")));
}

function returnContract($, ordinaryType, error) {
    return seq(alias($._return_arrow, "->"), $._inline_gap, choice(
        field("never", $.never_return),
        seq(
            repeat(seq(field("success", ordinaryType), typeComma($), $._inline_gap)),
            // A bare application consumes the remaining argument commas.
            // Only a suffixed application can end before another slot.
            choice(field("success", choice(ordinaryType, $.generic_type)), field("error", error)),
        ),
    ));
}

function ordinaryReturnType($) {
    return choice($._base_type, $.optional_type);
}

const builtinType = _ => choice(...[
    "Bool", "String", "Char", "Byte", "None", "True", "False", "Error",
    "I8", "I16", "I32", "I64", "U8", "U16", "U32", "U64",
    "F16", "F32", "F64",
    /Dec(0|[1-9]|[1-9][0-9]|1[0-9][0-9]|2[0-4][0-9]|25[0-6])?/,
].map(typeWord));

// Shared ordinary type syntax. Roots that parse templates supply their own
// nonreceiver names, type gaps and type commas; Moth declarations add binding
// annotations and return contracts below.
function typeExpressionRules() {
    return {
        _type: $ => choice($._base_type, $.generic_type, $.optional_type),
        _base_type: $ => choice($.type_name, $.qualified_type, $.collection_type, $.fixed_collection_type, $.map_type),
        type_name: $ => choice($.builtin_type, $._nonreceiver_name),
        qualified_type: $ => seq($._nonreceiver_name, repeat1(seq(token.immediate("."), $._inline_gap, $._nonreceiver_name))),
        builtin_type: builtinType,
        collection_type: $ => seq("[", $._collection_type_tail),
        fixed_collection_type: $ => seq("[", $._fixed_collection_type_tail),
        map_type: $ => seq("[", $._map_type_tail),
        _adjacent_bracket_type: $ => choice(
            alias($._adjacent_collection_type, $.collection_type),
            alias($._adjacent_fixed_collection_type, $.fixed_collection_type),
            alias($._adjacent_map_type, $.map_type),
        ),
        _adjacent_collection_type: $ => seq(token.immediate("["), $._collection_type_tail),
        _adjacent_fixed_collection_type: $ => seq(token.immediate("["), $._fixed_collection_type_tail),
        _adjacent_map_type: $ => seq(token.immediate("["), $._map_type_tail),
        _collection_type_tail: $ => seq(field("element", $._type), "]"),
        _fixed_collection_type_tail: $ => seq(
            choice(
                // Do not split an exponent or malformed whole spelling into a
                // capacity and a type name. Width and constant identity are semantic.
                seq(
                    field("capacity", alias(/(0_?)*[1-9](_?[0-9])*/, $.number)),
                    token.immediate(/\p{White_Space}+/u),
                ),
                seq(field("capacity", $._nonreceiver_name), $._binding_type_gap),
            ),
            field("element", $._type),
            "]",
        ),
        _map_type_tail: $ => seq(
            field("key", $._type), field("operator", $.map_separator), field("value", $._type), "]",
        ),
        optional_type: $ => seq(field("type", choice($._base_type, $.generic_type)), field("operator", token.immediate("?"))),
        // A comma followed by `name Type` belongs to the enclosing member list.
        // Keep both parses until the next tokens distinguish them. Where both
        // are complete (unnamed return slots), `of` owns the bare arguments.
        generic_type: $ => seq(
            field("constructor", $.type_name),
            $._binding_type_gap, typeWord("of"),
            // A name needs a gap after the keyword. An immediately attached
            // bracket is already a distinct token and can start the argument.
            field("argument", choice(seq($._binding_type_gap, $._base_type), $._adjacent_bracket_type)),
            repeat($._additional_type_argument),
        ),
        _additional_type_argument: $ => prec.dynamic(1, seq(typeComma($), $._inline_gap, field("argument", $._base_type))),
    };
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
    ...typeExpressionRules(),
    return_contract: $ => returnContract($, ordinaryReturnType($), $.error_return_slot),
    never_return: _ => field("operator", "!"),
    error_return_slot: $ => returnSlot($._type),
};

module.exports = { builtinType, ordinaryReturnType, returnContract, returnSlot, typeComma, typeExpressionRules, typeList, typeRules, typeWord };
