const { identifierWithNonAsciiContinuation } = require("../../common/lexical");

const dependencyName = ($, role = "name") => choice(
    field(role, $.identifier),
    $.invalid_dependency_name,
    seq($._dependency_reserved_prefix,
        field(role, alias(token.immediate(identifierWithNonAsciiContinuation), $.identifier))),
);
const dependencyAlias = $ => seq(alias($._dependency_as, "as"), dependencyName($, "alias"));

const dependencyRules = {
    invalid_dependency_name: $ => choice(
        $._invalid_dependency_name,
        seq($._dependency_reserved_prefix, $._invalid_dependency_ascii),
    ),
    _invalid_dependency_ascii: _ => token.immediate(prec(-1, /[_A-Za-z][_A-Za-z0-9]*/)),
    // A leading path at source-item depth is a clause, even if it has a call suffix.
    dependency_clause: $ => seq($._dependency_start, choice(
        seq(field("provider", $.provider_path), optional($._dependency_bindings)),
        seq(field("provider", choice(
            alias($._bare_file_path, $.provider_path),
            alias($._quoted_file_path, $.provider_path),
        )), $._dependency_bindings),
    )),
    _dependency_bindings: $ => choice(
        seq(dependencyAlias($), $._dependency_namespace_end),
        seq($._selection_gap, $.dependency_selection, optional($._dependency_tail)),
    ),
    dependency_selection: $ => seq(
        dependencyName($),
        optional(dependencyAlias($)),
    ),
    _dependency_tail: $ => choice(
        seq(alias($._dependency_comma, ","), $.dependency_selection, optional($._dependency_tail)),
        seq(alias($._dependency_continuation_comma, ","), $._checked_selections),
    ),
    // The first cross-line comma disambiguates a run of plain selections
    // from a multiline binding. An alias ends that run unambiguously.
    _checked_selections: $ => choice(
        seq(alias($._plain_dependency_selection, $.dependency_selection), optional(seq(
            alias($._dependency_comma, ","), $._checked_selections,
        ))),
        seq(alias($._aliased_dependency_selection, $.dependency_selection), optional($._dependency_tail)),
    ),
    _plain_dependency_selection: $ => dependencyName($),
    _aliased_dependency_selection: $ => seq(dependencyName($), dependencyAlias($)),
};

module.exports = { dependencyRules };
