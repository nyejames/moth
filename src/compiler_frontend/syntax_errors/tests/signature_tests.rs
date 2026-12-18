use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, parse_single_file_ast_diagnostic,
};

#[test]
fn expected_parameter_rejects_an_open_parenthesis() {
    let failure =
        parse_single_file_ast_diagnostic("bad {a I32, (b I32) -> I32:\n    return a\n}\n");

    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0028",
        Some("invalid_signature_member.expected_parameter"),
    );
}
