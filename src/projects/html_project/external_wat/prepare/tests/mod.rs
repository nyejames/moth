//! Regression tests for WAT source association, validated ABI facts and exact diagnostic sites.

use super::super::SCALAR_HELPER;
use super::annotation::parse_head;
use super::source::{MAX_ANNOTATION_BYTES, MAX_CONTROL_NESTING, MAX_TYPE_ASSEMBLY_WORK};
use super::{InvalidWatModuleCode, MAX_WAT_BYTES, WatError, prepare};
use crate::projects::html_project::external_js::parser::parse_js_module;
use crate::projects::html_project::external_js::parser::parsed_js_module::{
    JsDiagnosticKind, JsSourceSpan,
};
use crate::projects::html_project::external_js::runtime_module_registry::RuntimeModuleRegistry;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

#[test]
fn inline_and_explicit_exports_use_validated_binary_function_indices() {
    let source = r#"(module
      (type $helper (func (param i32 i32) (result i32)))
      (type $identity (func (param i64) (result i64)))
      (import "@moth/scalar" "min_i32" (func $min (type $helper)))
      ;; @moth.sig minimum {left I32, right I32 -> I32}
      (func $minimum (export "inline-name") (type $helper)
        local.get 0 local.get 1 call $min)
      (func $identity (type $identity) local.get 0)
      ;; @moth.sig unsigned_identity {value U64 -> U64}
      (export "numeric-index" (func 2))
      (func $drop_value (param f64) local.get 0 drop)
      (; @moth.sig drop_float {value F64,} ;)
      (export "symbolic-index" (func $drop_value)))"#;
    let module = prepare(source, Some(&SCALAR_HELPER))
        .expect("the registered import and function types match");
    assert!(module.uses_helper);
    let functions: Vec<_> = module
        .functions
        .iter()
        .map(|function| {
            (
                function.name.as_str(),
                function.export.as_str(),
                function.parameters.as_slice(),
                function.result,
            )
        })
        .collect();
    assert_eq!(
        functions,
        [
            (
                "minimum",
                "inline-name",
                &[FixedScalar::I32, FixedScalar::I32][..],
                Some(FixedScalar::I32)
            ),
            (
                "unsigned_identity",
                "numeric-index",
                &[FixedScalar::U64][..],
                Some(FixedScalar::U64)
            ),
            (
                "drop_float",
                "symbolic-index",
                &[FixedScalar::F64][..],
                None
            ),
        ]
    );
    assert_eq!(
        &source[module.functions[1].declaration.clone()],
        r#"(export "numeric-index" (func 2))"#
    );
    assert_eq!(
        &source[module.functions[2].declaration.clone()],
        r#"(export "symbolic-index" (func $drop_value))"#
    );
}

#[test]
fn wasm_validation_diagnoses_the_specific_body_even_without_a_binding() {
    let invalid_function = "(func (result i32) i64.const 1)";
    let source = format!("(module (func (result i32) i32.const 1) {invalid_function})");
    let error = rejected(&source, "Wasm validation failed");
    assert!(error.message.contains("type mismatch"), "{}", error.message);
    assert_eq!(error.reason, InvalidWatModuleCode::BinaryValidation);
    assert_eq!(&source[error.primary], invalid_function);
    assert_eq!(error.related, None);
}

#[test]
fn carrier_mismatch_labels_annotation_and_immediately_associated_declaration() {
    for signature in ["{-> I32}", "{input F32 -> I32}", "{input I32 -> I64}"] {
        let annotation = format!("@moth.sig example {signature}");
        let export = "(export \"binary-name\" (func $implementation))";
        let source = format!(
            "(module\n  (func $implementation (param i32) (result i32) local.get 0)\n  ;; {annotation}\n  {export})"
        );
        let error = rejected(&source, "does not match the Wasm function signature");
        assert_eq!(&source[error.primary], annotation);
        assert_eq!(
            &source[error.related.expect("the associated export")],
            export
        );
    }
}

#[test]
fn scalar_signature_does_not_grant_unregistered_access_or_abi_adapters() {
    use InvalidWatModuleCode::{
        InvalidAnnotation, MissingErrorAdapter, MissingScalarAdapter, UnsupportedProfile,
    };

    for (head, reason) in [
        ("{-> Error!}", MissingErrorAdapter),
        ("{-> !}", UnsupportedProfile),
        ("{item Dec2}", MissingScalarAdapter),
        ("{item Bool}", MissingScalarAdapter),
        ("{item Char}", MissingScalarAdapter),
        ("{item F16}", MissingScalarAdapter),
        ("{item T}", MissingScalarAdapter),
        ("{item ~I32}", UnsupportedProfile),
        ("{this I32}", UnsupportedProfile),
        ("{item I32?}", MissingScalarAdapter),
        ("{-> I32, I32}", InvalidAnnotation),
    ] {
        let declaration = r#"(func (export "implementation"))"#;
        let source = format!("(module\n  ;; @moth.sig example {head}\n  {declaration})");
        let error = prepare(&source, None).expect_err("the signature exceeds the scalar profile");
        assert_eq!(error.reason, reason, "{head}");
        assert_eq!(
            &source[error.related.expect("the associated function")],
            declaration
        );
    }

    let source = "(module ;; @moth.sig example {-> Error!}\n (func (export \"implementation\")))";
    let error = prepare(source, Some(&SCALAR_HELPER))
        .expect_err("an import capability grants no error ABI");
    assert_eq!(error.reason, MissingErrorAdapter);
    assert_eq!(&source[error.primary], "@moth.sig example {-> Error!}");
}

#[test]
fn binary_import_must_have_exact_registered_name_kind_and_type() {
    for (import, reason) in [
        (
            r#"(import "wasi" "min_i32" (func (param i32 i32) (result i32)))"#,
            "unregistered Wasm import",
        ),
        (
            r#"(import "@moth/scalar" "max_i32" (func (param i32 i32) (result i32)))"#,
            "unregistered Wasm import",
        ),
        (
            r#"(import "@moth/scalar" "min_i32" (func (param i64 i64) (result i64)))"#,
            "does not match the registered helper signature",
        ),
        (
            r#"(import "@moth/scalar" "min_i32" (global i32))"#,
            "does not match the registered helper signature",
        ),
    ] {
        let source = format!("(module ;; préface\r\n  {import})");
        let error = prepare(&source, Some(&SCALAR_HELPER))
            .expect_err("the import must match the closed registry");
        assert!(error.message.contains(reason), "{}", error.message);
        assert_eq!(&source[error.primary], import);
    }

    let source =
        r#"(module (import "@moth/scalar" "min_i32" (func (param i32 i32) (result i32))))"#;
    rejected(source, "unregistered Wasm import");
}

#[test]
fn profile_rejects_lifecycle_facilities_at_their_source_fields() {
    for (earlier, declaration, reason) in [
        ("", "(memory 1)", "memories"),
        ("", "(table 1 funcref)", "tables"),
        ("", "(global i32 i32.const 0)", "globals"),
        ("(func $init)", "(start $init)", "start function"),
    ] {
        let source = format!("(module {earlier} {declaration})");
        let error = rejected(&source, reason);
        assert_eq!(&source[error.primary], declaration);
    }
}

#[test]
fn non_core_inputs_and_non_mvp_features_do_not_gain_support_from_wast() {
    rejected("(component)", "expected one core WAT module");
    rejected("(module) (invoke \"run\")", "expected one core WAT module");
    rejected(
        "(module binary \"\\00asm\\01\\00\\00\\00\")",
        "binary literal",
    );
    let function = "(func (param i32) (result i32) local.get 0 i32.extend8_s)";
    let source = format!("(module {function})");
    let error = rejected(&source, "Wasm validation failed");
    assert_eq!(error.reason, InvalidWatModuleCode::UnsupportedProfile);
    assert_eq!(&source[error.primary], function);
}

#[test]
fn branch_hints_are_rejected_at_their_authored_fields() {
    let prefix = "(module ;; résumé\r\n  (func)\n  ";
    for declaration in [
        r#"(func i32.const 1 (@metadata.code.branch_hint "\01") if end)"#,
        r#"(@custom "metadata.code.branch_hint" "\00")"#,
    ] {
        let source = format!("{prefix}{declaration})");
        let error = rejected(&source, "does not support branch hints");
        assert_eq!(error.reason, InvalidWatModuleCode::UnsupportedProfile);
        assert_eq!(
            error.primary,
            prefix.len()..prefix.len() + declaration.len()
        );
        assert_eq!(error.related, None);
    }
}

#[test]
fn disabled_wasm_types_label_the_authored_declaration() {
    for (earlier, declaration) in [
        ("(func $decoy)", "(func $vector (param v128))"),
        (
            "(type $scalar (func))",
            r#"(import "host" "vector" (func (param v128)))"#,
        ),
        ("", r#"(func (import "host" "vector") (param v128))"#),
        (
            "(func $decoy)",
            "(func $vector unreachable block (param v128) drop end)",
        ),
        (
            "(func $uses_vector (param v128))",
            "(type $vector (func (param v128)))",
        ),
    ] {
        let prefix = format!("(module ;; résumé\r\n  {earlier}\n  ");
        let source = format!("{prefix}{declaration})");
        let error = rejected(&source, "Wasm validation failed");
        assert!(error.message.contains("SIMD"), "{}", error.message);
        assert_eq!(
            error.primary,
            prefix.len()..prefix.len() + declaration.len(),
            "{source}"
        );
        assert_eq!(error.related, None);
    }
}

#[test]
fn quoted_names_and_nested_comments_cannot_create_or_redirect_annotations() {
    let source = r#"(module
      (func (export "quote\" ;; @moth.sig decoy {} (; str ;)") (result f64) f64.const 0)
      (; explanation pélican (; @moth.sig nested {} ;) ;)
      ;; notes: @moth.sig not_a_directive {}
      ;; @moth.signature not_a_directive {}
      ;; @moth.sig real {value I32 -> I32}
      (; intervening (; ordinary ;) comment ;)
      (func (export "actual\22name") (param i32) (result i32) local.get 0))"#;
    let prepared = prepare(source, None).expect("decoys must not change the real binding");
    let [function] = prepared.functions.as_slice() else {
        panic!(
            "expected only the real annotations, got {:?}",
            prepared.functions
        );
    };
    assert_eq!(function.name, "real");
    assert_eq!(function.export, "actual\"name");
    assert_eq!(
        &source[function.annotation.clone()],
        "@moth.sig real {value I32 -> I32}"
    );
}

#[test]
fn misplaced_and_conflicting_annotations_never_choose_a_later_candidate() {
    let closing = "(module ;; @moth.sig stranded {}\n)";
    let error = rejected(
        closing,
        "not followed by a function declaration or function export",
    );
    assert_eq!(&closing[error.primary], "@moth.sig stranded {}");
    assert_eq!(error.related, None);

    let source = "(module ;; @moth.sig stranded {}\n (type (func)) (func (export \"stranded\")))";
    let error = rejected(
        source,
        "not followed by a function declaration or function export",
    );
    assert_eq!(
        &source[error.related.expect("the immediate type declaration")],
        "(type (func))"
    );

    let source = "(module ;; @moth.sig stranded {}\n (@ignored) (func (export \"stranded\")))";
    let error = rejected(
        source,
        "not followed by a function declaration or function export",
    );
    assert_eq!(
        &source[error.related.expect("the intervening non-comment form")],
        "(@ignored)"
    );

    let duplicate_comment =
        "(module ;; @moth.sig first {}\n ;; @moth.sig second {}\n (func (export \"host\")))";
    let error = rejected(duplicate_comment, "already has a signature annotation");
    assert_eq!(&duplicate_comment[error.primary], "@moth.sig second {}");
    assert_eq!(
        &duplicate_comment[error.related.expect("the original annotation")],
        "@moth.sig first {}"
    );

    let same_function = r#"(module
      ;; @moth.sig first {}
      (func $function)
      ;; @moth.sig second {}
      (export "host" (func $function)))"#;
    let error = rejected(same_function, "already has a signature annotation");
    assert_eq!(&same_function[error.primary], "@moth.sig second {}");
    assert_eq!(
        &same_function[error.related.expect("the original annotation")],
        "@moth.sig first {}"
    );

    let same_name = r#"(module
      ;; @moth.sig first {}
      (func (export "first-host"))
      ;; @moth.sig first {}
      (func (export "second-host")))"#;
    let error = rejected(
        same_name,
        "Moth function name `first` already has a signature annotation",
    );
    assert!(error.related.expect("the original annotation").end < error.primary.start);
}

#[test]
fn an_explicit_annotation_does_not_hide_extra_exports_of_the_same_function() {
    let source = r#"(module
      (func $function (export "first"))
      ;; @moth.sig example {}
      (export "second" (func 0)))"#;
    let error = rejected(source, "more than one export");
    assert_eq!(&source[error.primary], "@moth.sig example {}");
    assert_eq!(
        &source[error.related.expect("the conflicting inline export")],
        r#"(func $function (export "first"))"#
    );

    let source = r#"(module
      ;; @moth.sig example {}
      (func $private)
      (func (export "example")))"#;
    let error = rejected(source, "has no Wasm function export");
    assert_eq!(
        &source[error.related.expect("the actual annotated function")],
        "(func $private)"
    );

    let source = r#"(module
      (func (export "same-name"))
      (func (export "same-name")))"#;
    let error = rejected(source, "Wasm validation failed");
    assert!(
        error.message.contains("duplicate export"),
        "{}",
        error.message
    );
}

#[test]
fn authored_wat_has_bounded_source_annotation_and_nesting_and_typed_text_errors() {
    rejected(
        &" ".repeat(MAX_WAT_BYTES + 1),
        "WAT source file may contain at most",
    );
    let source = format!(
        "(module ;; @moth.sig {}\n (func))",
        "x".repeat(MAX_ANNOTATION_BYTES)
    );
    let error = rejected(&source, "WAT signature annotation may contain at most");
    assert_eq!(&source[error.primary], "@moth.sig");

    let source = format!(
        "(module (func {}{}))",
        "(block ".repeat(100),
        ")".repeat(100)
    );
    let error = rejected(&source, "parenthesised forms");
    assert_eq!(&source[error.primary], "(");

    let invalid_type = "(module ;; résumé\r\n (type (func (param nonsense))))";
    let error = rejected(invalid_type, "WAT syntax error");
    assert_eq!(error.reason, InvalidWatModuleCode::InvalidText);
    assert_eq!(&invalid_type[error.primary], "nonsense");
    let invalid_comment = "(module (; résumé";
    let error = rejected(invalid_comment, "WAT syntax error");
    assert_eq!(error.reason, InvalidWatModuleCode::InvalidText);
    assert_eq!(&invalid_comment[error.primary], "(");

    let unresolved_function = "(module (func call $missing))";
    let error = rejected(unresolved_function, "WAT assembly failed");
    assert_eq!(error.reason, InvalidWatModuleCode::InvalidAssembly);
    assert_eq!(&unresolved_function[error.primary], "$missing");
}

#[test]
fn flat_wat_control_nesting_is_bounded_before_assembly() {
    for opener in ["block ", "loop ", "i32.const 0 if else "] {
        let nested_body = |inner_depth| {
            format!(
                "block $outer {}br $outer {}end ",
                opener.repeat(inner_depth),
                "end ".repeat(inner_depth)
            )
        };
        let at_limit = nested_body(MAX_CONTROL_NESTING - 1);
        let source = format!("(module (func {at_limit}{at_limit}))");
        prepare(&source, None).expect("sequential blocks at the nesting limit are valid");

        let declaration = format!("(func {})", nested_body(MAX_CONTROL_NESTING));
        let prefix = "(module ;; résumé\r\n  (func)\n  ";
        let source = format!("{prefix}{declaration})");
        let error = rejected(&source, "control blocks");
        assert_eq!(
            error.primary,
            prefix.len()..prefix.len() + declaration.len(),
            "{opener}"
        );
        assert_eq!(error.related, None);
    }
}

#[test]
fn function_type_lookup_work_is_bounded_before_assembly() {
    let earlier_types = "(type (func))".repeat(997);
    let declaration = "(func (type $late))";
    // The upper bound per lookup includes 998 declared types, a possible empty
    // type and one parameter. Repeating the late lookup consumes the full budget.
    let definitions = declaration.repeat(MAX_TYPE_ASSEMBLY_WORK / 1_000);
    let prefix = format!(
        "(module ;; résumé\r\n  {earlier_types}(type $late (func (param i32))){definitions}"
    );
    let at_limit = format!("{prefix}(func (type $late) (param i32)))");
    prepare(&at_limit, None).expect("assembly accepts the full budget and an inline signature");

    let over_limit = "(func (type 997))";
    let source = format!("{prefix}{over_limit})");
    let error = rejected(&source, "function type lookup work exceeds the limit");
    assert_eq!(error.reason, InvalidWatModuleCode::ResourceLimit);
    assert_eq!(error.primary, prefix.len()..prefix.len() + over_limit.len());
    assert_eq!(error.related, None);
}

#[test]
fn wat_and_js_extract_the_same_typed_head_and_exact_crlf_utf8_ranges() {
    let payload = "@moth.sig identity {amount U64, precise F32, -> U64,}";
    let wat_declaration =
        r#"(func (export "_wasm_identity") (param i64 f32) (result i64) local.get 0)"#;
    let wat = format!(
        "(module\r\n  (; résumé ;)\r\n  (;\r\n\u{2003}{payload}  \r\n;)\r\n  {wat_declaration})"
    );
    let js = format!(
        "/** résumé\r\n * \u{2003}{payload}  \r\n */\r\nexport function _jsIdentity(amount, precise) {{ return amount; }}"
    );
    let parsed_js = parse_js_module(&js, &RuntimeModuleRegistry::v1());
    assert!(
        parsed_js.diagnostics.is_empty(),
        "{:?}",
        parsed_js.diagnostics
    );
    let js_function = &parsed_js.free_functions[0];
    let module = prepare(&wat, None).expect("the same concrete head is valid for scalar WAT");
    assert!(!module.uses_helper);
    let function = &module.functions[0];
    let (name, signature) = parse_head(&wat, &function.annotation, &function.declaration).unwrap();
    assert_eq!(name, js_function.moth_name);
    assert_eq!(signature, js_function.signature);
    assert_eq!(function.parameters, [FixedScalar::U64, FixedScalar::F32]);
    assert_eq!(function.result, Some(FixedScalar::U64));
    let wat_start = wat.find(payload).unwrap();
    let js_start = js.find(payload).unwrap();
    assert_eq!(function.annotation, wat_start..wat_start + payload.len());
    assert_eq!(&wat[function.declaration.clone()], wat_declaration);
    assert_eq!(
        js_function.annotation_span,
        JsSourceSpan::range(js_start, js_start + payload.len())
    );
}

#[test]
fn wat_and_js_name_diagnostics_keep_the_same_authored_substring() {
    let payload = "@moth.sig identité {_valéur I32}";
    let wat = format!(
        "(module ;; résumé\r\n ;; \u{2003}{payload}\r\n (func (export \"host\") (param i32)))"
    );
    let js =
        format!("/** résumé\r\n * \u{2003}{payload}\r\n */\r\nexport function host(value) {{}} ");
    let error = rejected(&wat, "Invalid Moth name `_valéur`");
    let start = wat.find("_valéur").unwrap();
    assert_eq!(error.primary, start..start + "_valéur".len());

    let parsed_js = parse_js_module(&js, &RuntimeModuleRegistry::v1());
    let diagnostic = &parsed_js.diagnostics[0];
    assert!(
        matches!(&diagnostic.kind, JsDiagnosticKind::InvalidMothName { name, .. } if name == "_valéur")
    );
    let start = js.find("_valéur").unwrap();
    assert_eq!(
        diagnostic.span,
        JsSourceSpan::range(start, start + "_valéur".len())
    );
}

fn rejected(source: &str, reason: &str) -> WatError {
    let error =
        prepare(source, None).expect_err("the invalid WAT module must not publish prepared facts");
    assert!(
        error.message.contains(reason),
        "expected {reason:?}, got {error:?}"
    );
    error
}
