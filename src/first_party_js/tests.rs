//! First-party import policy and trusted file admission.

use super::{
    FirstPartyJavascriptImportFindingKind, inventoried_javascript_sources,
    javascript_import_findings,
};
use crate::builder_surface::core_packages::scalar_files::{FILES, ScalarJsFile};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::{
    ExternalPackageRegistry, ScalarBindingTarget, ScalarJsAdapter, ScalarPhysicalIdentity,
};
use crate::projects::html_project::external_js::parser::{parse_js_module, scan_exports};
use crate::projects::html_project::external_js::runtime_module_registry::RuntimeModuleRegistry;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

#[test]
fn inventory_includes_runtime_helpers_and_inline_templates() {
    let labels: Vec<_> = inventoried_javascript_sources()
        .into_iter()
        .map(|source| source.label)
        .collect();

    assert!(
        labels
            .iter()
            .any(|label| label == "runtime-module:@moth/runtime"),
        "runtime module must be inventoried: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|label| label == "core-collections-js-helper:__moth_fixed_collection"),
        "fixed collection helper must be inventoried: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|label| label == "core-js-helper:__moth_text_length"),
        "text helper must be inventoried: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|label| label.contains("inline-js:@core/math")),
        "math inline expressions must be inventoried: {labels:?}"
    );
}

#[test]
fn scalar_exports_and_imports_are_private_and_checked_before_linking() {
    let file = ScalarJsAdapter::CheckedValue.file();
    let private = RuntimeModuleRegistry::scalar_files();
    let ordinary = RuntimeModuleRegistry::v1();
    let parsed = parse_js_module(file.source, &ordinary);
    assert!(parsed.free_functions.is_empty());
    assert!(!scan_exports(file.source, &ordinary).diagnostics.is_empty());
    assert!(
        javascript_import_findings(
            "src/builder_surface/core_packages/scalar/checked_value.js",
            file.source
        )
        .is_empty()
    );
    assert_eq!(
        javascript_import_findings("packages/copy.js", file.source)[0].kind,
        FirstPartyJavascriptImportFindingKind::UnapprovedModuleImport
    );

    let index = FILES
        .iter()
        .position(|candidate| std::ptr::eq(*candidate, file))
        .unwrap();
    let earlier = &FILES[..index];
    let validate = |candidate: &ScalarJsFile| {
        super::scalars::prepare(candidate, earlier, &private).map(|_| ())
    };
    assert_eq!(validate(file), Ok(()));
    for invalid in [
        ScalarJsFile { arity: 2, ..*file },
        ScalarJsFile {
            export: "wrong",
            ..*file
        },
        ScalarJsFile {
            imports: &[],
            ..*file
        },
        ScalarJsFile {
            source: "export function __moth_scalar_checked_value(ok, code, value) {}",
            ..*file
        },
    ] {
        assert!(validate(&invalid).is_err());
    }
    for source in [
        r#"import { __moth_scalar_ok } as ok from "@moth/scalar/ok.js";
export function __moth_scalar_checked_value(ok, code, value) { "use strict"; return __moth_scalar_ok(value); }"#,
        r#"import { __moth_scalar_ok } from "@moth/scalar/ok.js" /*
*/ run();
export function __moth_scalar_checked_value(ok, code, value) { "use strict"; return __moth_scalar_ok(value); }"#,
    ] {
        assert!(
            validate(&ScalarJsFile { source, ..*file }).is_err(),
            "{source}"
        );
    }
    assert!(super::scalars::prepare(file, &[], &private).is_err());
    let second = ScalarJsAdapter::Second.file();
    for source in [
        "export function __moth_scalar_second(a, b)",
        "export function __moth_scalar_second(a, b) { return b; }",
        r#"export function __moth_scalar_second(a b) { "use strict"; return b; }"#,
        r#"export function __moth_scalar_second(interface, b) { "use strict"; return b; }"#,
        r#"export function __moth_scalar_second(a, b) { "use strict"; const pattern = /[}//]/; return b; } run();"#,
        r#"export function __moth_scalar_second(a, b) { "use strict"; return import.meta.url ? b : a; }"#,
        r#"export function __moth_scalar_second(a, b) { "use strict"; return b;"#,
        r#"export function __moth_scalar_second(a, b) { "use strict"; return b; } run();"#,
        r#"export function __moth_scalar_second(a, b) { "use strict"; return __moth_scalar_ok(b); }"#,
    ] {
        let invalid = ScalarJsFile { source, ..*second };
        assert!(
            super::scalars::prepare(&invalid, &[], &private).is_err(),
            "{source}"
        );
    }
}

#[test]
fn helper_only_changes_affect_physical_implementation_identity() {
    let file = ScalarJsAdapter::CheckedValue.file();
    static CHANGED: ScalarJsFile = ScalarJsFile {
        source: r#"export function __moth_scalar_ok(value) { "use strict"; return { tag: 'ok', value }; }"#,
        ..*ScalarJsAdapter::CheckedValue.file().imports[0]
    };
    static UPDATED: ScalarJsFile = ScalarJsFile {
        imports: &[&CHANGED],
        ..*ScalarJsAdapter::CheckedValue.file()
    };
    let private = RuntimeModuleRegistry::scalar_files();
    let prepare_helper =
        |helper: &'static ScalarJsFile| super::scalars::prepare(helper, &[], &private).unwrap();
    assert_ne!(prepare_helper(file.imports[0]), prepare_helper(&CHANGED));
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let (declaration, _) = registry
        .resolve_package_function("@core/scalars", "try_value")
        .unwrap();
    let id = registry
        .scalar_instance_id(declaration, &[NumericScalar::Fixed(FixedScalar::I64)])
        .unwrap();
    let (_, original) = registry
        .scalar_physical_identity(id, ScalarBindingTarget::Js)
        .unwrap();
    let ScalarPhysicalIdentity::Js(implementation, selected) = original else {
        panic!("expected the JavaScript mapping");
    };
    assert_eq!(selected, file);
    assert_ne!(
        original,
        ScalarPhysicalIdentity::Js(implementation, &UPDATED)
    );
}

#[test]
fn constant_initializers_cannot_hide_third_party_module_loading() {
    for initializer in ["require(\"third-party\")", "load(import(\"third-party\"))"] {
        let source = format!("export const dependency = {initializer};");
        let findings = javascript_import_findings("fixture.js", &source);
        assert_eq!(
            findings
                .iter()
                .map(|finding| finding.kind)
                .collect::<Vec<_>>(),
            vec![FirstPartyJavascriptImportFindingKind::UnapprovedModuleImport],
            "module-loading initializer {initializer:?} must violate first-party policy"
        );
    }
}

#[test]
fn constant_initializer_lookalikes_do_not_load_modules() {
    let source = r#"
export const dependency = "require('third-party') import('third-party')";
export const mode = /* require("third-party") import("third-party") */ 4;
export const template = `require("third-party") import("third-party")`;
export const pattern = /import("third-party")/;
"#;
    assert!(javascript_import_findings("fixture.js", source).is_empty());
}
