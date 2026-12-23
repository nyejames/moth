// Binding consumers field type_annotation as `type`. Other type sites use
// _type directly so a binding qualifier never becomes part of a type.
// Callable signatures field return_contract (including `->`) as `returns`.

const { headEnd } = require("./lexical");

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
// nonreceiver names and type commas; Moth declarations add binding annotations
// and return contracts below. Only binding types use the scanner's gap token
// after a name, since that token would also take the gap before a slot's
// default, predicate or closing bracket.
function typeExpressionRules() {
    return {
        type_name: $ => choice($.builtin_type, $._nonreceiver_name),
        qualified_type: $ => seq($._nonreceiver_name, repeat1(seq(token.immediate("."), $._inline_gap, $._nonreceiver_name))),
        builtin_type: builtinType,
        ...nestedTypes(false),
    };
}

// Binding annotations stop at a line break at every depth. Share the recursive
// productions with signatures, aliasing their binding variants to the same CST.
function nestedTypes(binding) {
    const nameGap = $ => binding ? [$._binding_type_gap] : [];
    const key = name => binding ? `_binding_${name.replace(/^_/, "")}` : name;
    const node = ($, name) => binding ? alias($[key(name)], $[name]) : $[name];
    return {
        [key("_type")]: $ => choice($[key("_base_type")], node($, "generic_type"), node($, "optional_type")),
        [key("_base_type")]: $ => choice($.type_name, $.qualified_type, node($, "collection_type"), node($, "fixed_collection_type"), node($, "map_type")),
        [key("collection_type")]: $ => seq("[", $[key("_collection_type_tail")]),
        [key("fixed_collection_type")]: $ => seq("[", $[key("_fixed_collection_type_tail")]),
        [key("map_type")]: $ => seq("[", $[key("_map_type_tail")]),
        [key("_adjacent_bracket_type")]: $ => choice(
            alias($[key("_adjacent_collection_type")], $.collection_type),
            alias($[key("_adjacent_fixed_collection_type")], $.fixed_collection_type),
            alias($[key("_adjacent_map_type")], $.map_type),
        ),
        [key("_adjacent_collection_type")]: $ => seq(token.immediate("["), $[key("_collection_type_tail")]),
        [key("_adjacent_fixed_collection_type")]: $ => seq(token.immediate("["), $[key("_fixed_collection_type_tail")]),
        [key("_adjacent_map_type")]: $ => seq(token.immediate("["), $[key("_map_type_tail")]),
        [key("_collection_type_tail")]: $ => seq(field("element", $[key("_type")]), headEnd($), "]"),
        [key("_fixed_collection_type_tail")]: $ => seq(
            choice(
                // Do not split an exponent or malformed whole spelling into a
                // capacity and a type name. Width and constant identity are semantic.
                seq(
                    field("capacity", alias(/(0_?)*[1-9](_?[0-9])*/, $.number)),
                    token.immediate(/\p{White_Space}+/u),
                ),
                seq(field("capacity", $._nonreceiver_name), ...nameGap($)),
            ),
            field("element", $[key("_type")]),
            headEnd($),
            "]",
        ),
        [key("_map_type_tail")]: $ => seq(
            field("key", $[key("_type")]), field("operator", $.map_separator), field("value", $[key("_type")]), headEnd($), "]",
        ),
        [key("optional_type")]: $ => seq(field("type", choice($[key("_base_type")], node($, "generic_type"))), field("operator", binding ? alias($._binding_optional, "?") : "?")),
        // A comma followed by `name Type` belongs to the enclosing member list.
        // Keep both parses until the next tokens distinguish them. Where both
        // are complete (unnamed return slots), `of` owns the bare arguments.
        [key("generic_type")]: $ => seq(
            field("constructor", $.type_name),
            ...nameGap($), typeWord("of"),
            // A name needs a gap after the keyword. An immediately attached
            // bracket is already a distinct token and can start the argument.
            field("argument", choice(seq(...nameGap($), $[key("_base_type")]), $[key("_adjacent_bracket_type")])),
            repeat($[key("_additional_type_argument")]),
        ),
        [key("_additional_type_argument")]: $ => prec.dynamic(1, seq(typeComma($), $._inline_gap, field("argument", $[key("_base_type")]))),
    };
}

const typeRules = {
    type_annotation: $ => seq(
        // The next logical line starts a sibling, not a missing binding type.
        choice(
            field("qualifier", alias($._mutable_type_marker, "~")),
            $._binding_type_gap,
        ),
        $._binding_type,
    ),
    _constant_type_annotation: $ => seq(field("qualifier", alias($._const_type_marker, "#")), $._binding_type),
    ...nestedTypes(true),
    ...typeExpressionRules(),
    return_contract: $ => returnContract($, ordinaryReturnType($), $.error_return_slot),
    never_return: _ => field("operator", "!"),
    error_return_slot: $ => returnSlot($._type),
};

module.exports = { builtinType, ordinaryReturnType, returnContract, returnSlot, typeComma, typeExpressionRules, typeList, typeRules, typeWord };
