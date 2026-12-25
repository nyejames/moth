// Source blocks and template controls use the same header and capture syntax.
const condition = $ => choice($._ordinary_expression, $.option_condition, $.choice_condition);
const step = $ => optional(seq("by", field("step", $._ordinary_expression)));

const headerRules = {
    if_header: $ => seq("if", field("condition", condition($))),
    loop_header: $ => seq("loop", choice(
        field("condition", choice($.option_condition, $.choice_condition)),
        seq(
            optional(field("start", $._ordinary_expression)),
            choice("to", field("inclusive", "through")),
            field("end", $._ordinary_expression),
            step($), optional(field("bindings", $.loop_bindings)),
        ),
        seq(
            field("source", $._ordinary_expression),
            step($), optional(field("bindings", $.loop_bindings)),
        ),
    )),
    loop_bindings: $ => seq(
        "|", field("item", $.identifier), optional(seq(",", field("index", $.identifier))), "|",
    ),
};

module.exports = { condition, headerRules, step };
