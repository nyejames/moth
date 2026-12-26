//! Predefined record name tests.
//!
//! `ast/statements/tests/struct_parsing_tests.rs::parses_builtin_error_with_default_code_field` and
//! the `file_selection_*` cases cover the registered fields through ordinary parsing.

use crate::compiler_frontend::builtins::record_types::is_reserved_builtin_symbol;

#[test]
fn reserves_only_the_exact_type_names() {
    for name in ["Error", "File"] {
        assert!(is_reserved_builtin_symbol(name), "{name}");
    }
    for name in [
        "ErrorKind",
        "UserError",
        "StackFrame",
        "file",
        "_file",
        "FileMetadata",
        "Files",
    ] {
        assert!(!is_reserved_builtin_symbol(name), "{name}");
    }
}
