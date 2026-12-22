const { statementLines } = require("../../common/moth");
const { commaList } = require("../../common/records");
const { ordinaryReturnType, returnContract, returnSlot, typeComma, typeList, typeWord } = require("../../common/types");

// ABI 14 has no reserved-word sets. Keep exact structural words out of
// ordinary source names so a stray branch marker cannot open a named region.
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
        String.raw`[\p{Alphabetic}--[${initial}cei]][${identifierTail}]*`,
        ...exceptWord(initial, "his"),
        ...exceptWord("e", "lse"),
        ...exceptWord("c", "ase"),
        ...exceptWord("i", "nto"),
    ].join("|"), "v");
}
const sourceIdentifier = identifierWithoutReceiver("T");
const nonreceiverIdentifier = identifierWithoutReceiver("Tt");

const pipeOpen = $ => alias($._capture_open, "|");
const memberGap = $ => choice($._binding_type_gap, $._statement_break);
const assign = $ => field("operator", alias($.field_separator, "="));
// A closed pipe list can resume a type on a later line. An ordinary binding
// cannot use that continuation because the next line could start a sibling.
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
// Parameters and struct fields share type qualifiers and defaults but keep distinct syntax nodes.
const parameterOrStructField = $ => seq(
    field("name", $._nonreceiver_name), memberType($, $._type), defaultValue($),
);

function memberTail($, member) {
    const lineBreaks = repeat($._statement_break);
    const comma = seq(lineBreaks, typeComma($));
    return seq(
        repeat(seq(comma, lineBreaks, member)),
        choice(seq(lineBreaks, "|"), seq(comma, repeat1($._statement_break), "|")),
    );
}

function receiverParameters($, receiver, parameter) {
    return seq(pipeOpen($), field("receiver", receiver), memberTail($, parameter));
}

function callable($, parameters) {
    return seq(
        field("name", $.identifier),
        optional(seq($._binding_type_gap, field("generics", $.generic_parameters))),
        // The const marker is attached to the opening pipe. The same scanner
        // token that guards a const type annotation enforces that attachment.
        optional(field("qualifier", alias($._const_type_marker, "#"))),
        field("parameters", parameters),
        optional(field("returns", $.return_contract)),
    );
}

const declarationRules = {
    function_signature: $ => callable($, $.parameters),
    method_signature: $ => callable($, alias($._method_parameters, $.parameters)),
    parameters: $ => choice(
        seq(pipeOpen($), $._immediate_pipe),
        seq(pipeOpen($), $.parameter, memberTail($, $.parameter)),
    ),
    _immediate_pipe: _ => token.immediate("|"),
    _method_parameters: $ => receiverParameters($, $.receiver_parameter, $.parameter),
    parameter: parameterOrStructField,
    _nonreceiver_name: $ => alias($._nonreceiver_identifier, $.identifier),
    _nonreceiver_identifier: _ => typeWord(nonreceiverIdentifier),
    receiver_parameter: $ => seq(field("name", typeWord("this")), memberType($, $._type)),

    struct_declaration: $ => seq(
        field("name", $.identifier),
        optional(seq($._binding_type_gap, field("generics", $.generic_parameters))),
        assign($), field("fields", choice($.field_list, alias($._empty_fields, $.field_list))),
    ),
    _empty_fields: $ => seq(pipeOpen($), "|"),
    field_list: $ => seq(pipeOpen($), $.field_declaration, memberTail($, $.field_declaration)),
    field_declaration: parameterOrStructField,
    choice_declaration: $ => seq(
        field("name", $.identifier),
        optional(seq($._binding_type_gap, field("generics", $.generic_parameters))),
        assign($), alias($._block_open, "{"), commaList(field("variant", $.choice_variant)), "}",
    ),
    choice_variant: $ => seq(field("name", $.identifier), optional(field("fields", alias($._payload_fields, $.field_list)))),
    _payload_fields: $ => {
        const fieldDeclaration = alias($._payload_field, $.field_declaration);
        return seq(pipeOpen($), fieldDeclaration, memberTail($, fieldDeclaration));
    },
    _payload_field: $ => seq(
        field("name", $._nonreceiver_name), memberGap($), field("type", $._type), defaultValue($),
    ),
    type_alias: $ => seq(field("name", $.identifier), $._binding_type_gap, typeWord("as"), $._inline_gap, field("type", $._binding_type)),
    generic_parameters: $ => seq(typeWord("type"), $._inline_gap, typeList($, $.generic_parameter)),
    generic_parameter: $ => seq(field("name", $._nonreceiver_name), optional(seq(
        $._binding_type_gap, "is", $._inline_gap, field("bound", $.trait_reference),
        repeat(seq($._binding_type_gap, "and", $._inline_gap, field("bound", $.trait_reference))),
    ))),

    trait_declaration: $ => seq(
        field("name", $.identifier), $._binding_type_gap, typeWord("must"), alias($._block_open, "{"),
        statementLines($, field("requirement", $.trait_requirement)), "}",
    ),
    trait_conformance: $ => seq(
        field("type", alias($.identifier, $.type_name)), $._binding_type_gap, typeWord("must"), $._inline_gap,
        field("trait", $.trait_reference),
        repeat(seq(typeComma($), optional($._statement_break), field("trait", $.trait_reference))),
    ),
    trait_reference: $ => $.identifier,
    trait_requirement: $ => seq(
        field("name", $.identifier), field("parameters", alias($._trait_parameters, $.parameters)),
        optional(field("returns", alias($._trait_return_contract, $.return_contract))),
    ),
    _trait_parameters: $ => seq(
        alias($._trait_receiver_open, "|"), field("receiver", $.trait_receiver),
        memberTail($, alias($._trait_parameter, $.parameter)),
    ),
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
