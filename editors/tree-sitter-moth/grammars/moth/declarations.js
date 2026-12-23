const { commaList } = require("../../common/records");
const { ordinaryReturnType, returnContract, returnSlot, typeComma, typeList, typeWord } = require("../../common/types");

// ABI 14 has no reserved-word sets. Keep exact structural words out of
// ordinary source names so a stray branch marker cannot open a construct.
const identifierTail = String.raw`_\p{Alphabetic}\p{N}`;
function exceptWord(initial, suffix) {
    return [
        ...Array.from(suffix, (letter, index) =>
            `[${initial}]${suffix.slice(0, index)}(?:[[${identifierTail}]--[${letter}]][${identifierTail}]*)?`),
        `[${initial}]${suffix}[${identifierTail}]+`,
    ];
}

function identifierWithoutReceiver(initial) {
    return new RegExp([
        String.raw`_[${identifierTail}]+`,
        String.raw`[\p{Alphabetic}--[${initial}ceimw]][${identifierTail}]*`,
        ...exceptWord(initial, "his"),
        ...exceptWord("e", "lse"),
        ...exceptWord("c", "ase"),
        ...exceptWord("i", "nto"),
        ...exceptWord("m", "ust"),
        ...exceptWord("w", "hen"),
    ].join("|"), "v");
}
const sourceIdentifier = identifierWithoutReceiver("T");
const nonreceiverIdentifier = identifierWithoutReceiver("Tt");

const assign = $ => field("operator", alias($.field_separator, "="));
const memberGap = $ => choice($._binding_type_gap, $._statement_break);
const memberType = ($, type) => seq(
    choice(
        memberGap($),
        field("qualifier", alias($._mutable_type_marker, "~")),
        seq(field("qualifier", "~"), $._statement_break),
    ),
    field("type", type),
);
const defaultValue = $ => optional(seq(assign($), $._inline_gap,
    field("default", choice($._value, alias($._constant_cast_catch, $.catch_expression)))));

function memberTail($, item) {
    const lineBreaks = repeat($._statement_break);
    const comma = seq(lineBreaks, typeComma($));
    return seq(
        repeat(seq(comma, lineBreaks, item)),
        optional(comma),
        lineBreaks,
    );
}

const parameterOrStructField = $ => seq(
    field("name", $._nonreceiver_name),
    choice(
        seq(memberType($, $._type), defaultValue($)),
        seq(memberGap($), field("callback", $.callback_signature)),
    ),
);

function constraintPrefix($) {
    const lineBreaks = repeat($._statement_break);
    return seq(field("constraint", $.constraint_clause), lineBreaks, typeComma($), lineBreaks);
}

function callableTail($, first, param) {
    const lineBreaks = repeat($._statement_break);
    return choice(
        seq(
            repeat1(constraintPrefix($)),
            optional(seq(first, memberTail($, param))),
            optional(field("returns", $.return_contract)),
        ),
        seq(
            first,
            memberTail($, param),
            optional(field("returns", $.return_contract)),
        ),
        field("returns", $.return_contract),
    );
}

const declarationRules = {
    constraint_clause: $ => prec(1, seq("must", $._binding_type_gap, field("name", $.identifier))),

    // Braced callable head: `[must C, ...] [this [~]T | param, ...] [-> returns]`
    callable_head: $ => prec.right(seq(
        repeat($._statement_break),
        callableTail($, choice($.receiver_parameter, $.parameter), $.parameter),
    )),

    // Head-only braced callback signature, with optional `into <owner>` retention annotation.
    callback_signature: $ => seq(
        alias($._block_open, "{"),
        optional(alias($._callback_head, $.callable_head)),
        "}",
        optional(seq($._binding_type_gap, "into", $._binding_type_gap, field("retention", choice($.identifier, alias("return", $.identifier), alias("this", $.identifier))))),
    ),
    _callback_head: $ => prec.right(seq(
        repeat($._statement_break),
        callableTail($, $.parameter, $.parameter),
    )),

    parameter: parameterOrStructField,
    _nonreceiver_name: $ => alias($._nonreceiver_identifier, $.identifier),
    _nonreceiver_identifier: _ => typeWord(nonreceiverIdentifier),
    receiver_parameter: $ => seq(field("name", typeWord("this")), memberType($, $._type)),

    // Unified Custom Type declaration: `Name [of T, ...] = (fields [: variants])`.
    custom_type_declaration: $ => prec.dynamic(2, seq(
        field("name", $.identifier),
        optional(seq($._binding_type_gap, field("generics", $.generic_parameters))),
        assign($),
        field("definition", $.type_body),
    )),
    type_body: $ => prec.dynamic(2, seq(
        "(",
        repeat($._statement_break),
        optional(choice(
            seq(
                field("fields", $.field_list),
                optional(seq(":", field("variants", $.variant_list))),
            ),
            seq(":", field("variants", $.variant_list)),
        )),
        ")",
    )),
    field_list: $ => prec.right(seq($.field_declaration, memberTail($, $.field_declaration))),
    field_declaration: $ => seq(
        field("name", $.identifier),
        choice(
            seq(memberType($, $._type), defaultValue($)),
            seq(memberGap($), field("callback", $.callback_signature)),
            seq(assign($), field("inline", $.type_body)),
        ),
    ),
    variant_list: $ => prec.right(seq(
        repeat($._statement_break),
        $.choice_variant,
        memberTail($, $.choice_variant),
    )),
    choice_variant: $ => seq(
        field("name", $.identifier),
        optional(seq(assign($), field("payload", $.type_body))),
    ),

    type_alias: $ => seq(field("name", $.identifier), $._binding_type_gap, typeWord("as"), $._inline_gap, field("type", $._binding_type)),
    generic_parameters: $ => seq(typeWord("of"), $._inline_gap, typeList($, $.generic_parameter)),
    generic_parameter: $ => field("name", $._nonreceiver_name),

    // Unrestricted reusable generic: `Item = {}`.
    generic_declaration: $ => seq(
        field("name", $.identifier),
        assign($),
        alias($._block_open, "{"),
        repeat($._statement_break),
        "}",
    ),

    // Structural trait: `DISPLAY_TEXT = { [must C, ...] requirement, ... }`.
    trait_declaration: $ => seq(
        field("name", $.identifier),
        assign($),
        alias($._block_open, "{"),
        repeat($._statement_break),
        repeat(constraintPrefix($)),
        field("requirement", $.trait_requirement),
        memberTail($, field("requirement", $.trait_requirement)),
        "}",
    ),
    trait_reference: $ => $.identifier,
    trait_requirement: $ => seq(
        field("name", $.identifier),
        choice(
            seq(
                alias($._block_open, "{"),
                optional(alias($._trait_method_head, $.callable_head)),
                "}",
            ),
            seq(memberGap($), field("type", $._type)),
        ),
    ),
    _trait_method_head: $ => prec.right(seq(
        repeat($._statement_break),
        choice(
            seq(
                repeat1(constraintPrefix($)),
                optional(seq(choice($.trait_receiver, alias($._trait_parameter, $.parameter)), memberTail($, alias($._trait_parameter, $.parameter)))),
                optional(field("returns", alias($._trait_return_contract, $.return_contract))),
            ),
            seq(
                choice($.trait_receiver, alias($._trait_parameter, $.parameter)),
                memberTail($, alias($._trait_parameter, $.parameter)),
                optional(field("returns", alias($._trait_return_contract, $.return_contract))),
            ),
            field("returns", alias($._trait_return_contract, $.return_contract)),
        ),
    )),
    trait_receiver: $ => seq(optional(field("qualifier", alias($._exclusive, "~"))), field("type", $.trait_self_type)),
    trait_self_type: _ => typeWord("This"),
    _trait_parameter: $ => seq(
        field("name", $._nonreceiver_name), memberType($, choice($._type, $.trait_self_type)),
    ),
    _trait_return_contract: $ => returnContract(
        $, choice(ordinaryReturnType($), $.trait_self_type), alias($._trait_error_return_slot, $.error_return_slot),
    ),
    _trait_error_return_slot: $ => returnSlot(choice($._type, $.trait_self_type)),
};

module.exports = { declarationRules, sourceIdentifier };
