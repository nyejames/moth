//! Compares project compilations across source edits to distinguish changes
//! to entry output from changes to published interfaces and their consumers.

use super::*;
use crate::build_system::create_project_modules::compiled_boundary::ProjectFrontendCompilation;
use crate::compiler_frontend::ast::generic_functions::reuse_probe;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::InvalidTemplateSlotView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::hir_datatypes::{HirTypeClass, classify_hir_type};
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::reachability::collect_reachability_from_function_link_facts;
use crate::compiler_frontend::hir::statements::{HirLocalDestination, HirStatementKind};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::{collect_reachable_blocks, for_each_terminator_target};
use crate::compiler_frontend::module_compilation::CompiledModuleArtifact;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, PublicDeclarationSemantics, PublicSemanticInterface,
    PublicTraitRequirementKind,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginDeclarationId, OriginFunctionId,
};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

const BASE_HELPER: &str = "compute {value I32  -> I32:\n    return value\n}\n";

const BASE_FACADE: &str = "@impl compute\n\n$export\n@impl compute\n";

const SUPPORT_FACADE: &str = "$export\nsupport_label {  -> String:\n    return \"support\"\n}\n";

/// Returns the single project module artefact for a one-module fixture.
fn only_project_artifact(frontend: &ProjectFrontendCompilation) -> &CompiledModuleArtifact {
    let mut artifacts = frontend.project.successful_artefacts_in_module_id_order();
    let artifact = artifacts
        .next()
        .expect("the fixture should compile one project module");
    assert!(
        artifacts.next().is_none(),
        "the fixture should not publish extra project modules"
    );
    artifact
}

/// The accepted public-interface fingerprint content excludes source locations, so diagnostic
/// provenance and template declaration sites are not part of the invalidation decision.
/// Everything else is the complete canonical interface.
pub(super) fn interface_fingerprint_content(
    interface: &PublicSemanticInterface,
) -> PublicSemanticInterface {
    let mut canonical = interface.clone();
    canonical.export_diagnostic_provenance.clear();
    for declaration in &mut canonical.declarations {
        if let PublicDeclarationSemantics::Constant(constant) = &mut declaration.semantics {
            constant.template_sites.clear();
        }
    }
    canonical
}

/// Returns the facade interface whose portable module path ends with `suffix`.
pub(super) fn normal_interface_for<'a>(
    frontend: &'a ProjectFrontendCompilation,
    suffix: &str,
) -> &'a PublicSemanticInterface {
    frontend
        .project
        .successful_artefacts_in_module_id_order()
        .filter_map(|artifact| artifact.normal_interface.as_ref())
        .find(|interface| {
            interface
                .module_origin
                .logical_module_path()
                .ends_with(suffix)
        })
        .unwrap_or_else(|| panic!("expected a normal facade ending with {suffix:?}"))
}

/// Returns the fully folded text of an exported string constant in a normal interface.
///
/// WHY: a `.mtf` file value and a qualified `content` reference must publish the same concrete
///      constant text, not merely compile.
pub(super) fn exported_constant_text(interface: &PublicSemanticInterface, name: &str) -> String {
    let declaration = interface
        .declarations
        .iter()
        .find(|declaration| {
            matches!(
                &declaration.origin,
                OriginDeclarationId::Constant(origin) if origin.defining_name() == name
            )
        })
        .unwrap_or_else(|| panic!("the interface must export constant `{name}`"));
    let PublicDeclarationSemantics::Constant(constant) = &declaration.semantics else {
        panic!("`{name}` must retain constant semantics");
    };
    let PublicFoldedValue::String(value) = &constant.folded_value else {
        panic!(
            "`{name}` must fold to a string, got {:?}",
            constant.folded_value
        );
    };
    value
        .clone()
        .into_text()
        .unwrap_or_else(|| panic!("`{name}` must be fully textual for this fixture"))
}

/// Asserts the entry's complete folded output without accepting extra adjacent values.
fn assert_entry_folded_output(compiled: &ProjectFrontendCompilation, expected: &str) {
    let artifact = entry_artifact(compiled);
    let content = entry_folded_fragments(artifact);
    assert_eq!(
        content.concat(),
        expected,
        "the entry's complete folded output must match: {content:?}"
    );
    assert_eq!(
        entry_runtime_fragment_pushes(artifact),
        0,
        "a fully folded const entry must not retain a runtime fragment push"
    );
}

/// Counts runtime-fragment pushes in every block reachable from the entry start function.
fn entry_runtime_fragment_pushes(artifact: &CompiledModuleArtifact) -> usize {
    let hir = &artifact.module.executable.hir;
    let start_id = hir
        .start_function
        .expect("the entry root must synthesize a start function");
    let start = hir
        .functions
        .iter()
        .find(|function| function.id == start_id)
        .expect("the start function must exist in HIR");
    let reachable = collect_reachable_blocks(start.entry, |block_id, visit| {
        let block = hir
            .blocks
            .iter()
            .find(|block| block.id == block_id)
            .ok_or_else(|| format!("reachable block {block_id:?} must exist in HIR"))?;
        for_each_terminator_target(&block.terminator, visit);
        Ok::<_, String>(())
    })
    .expect("the start function's reachable blocks must resolve");
    reachable
        .iter()
        .filter_map(|block_id| hir.blocks.iter().find(|block| block.id == *block_id))
        .flat_map(|block| &block.statements)
        .filter(|statement| matches!(statement.kind, HirStatementKind::PushRuntimeFragment { .. }))
        .count()
}

/// Returns the external functions reachable through the published link facts.
pub(super) fn reachable_external_functions(
    artifact: &CompiledModuleArtifact,
) -> rustc_hash::FxHashSet<ExternalFunctionId> {
    let hir = &artifact.module.executable.hir;
    let all_functions = hir
        .functions
        .iter()
        .map(|function| function.id)
        .collect::<Vec<_>>();
    collect_reachability_from_function_link_facts(
        &artifact.module.link_facts.functions,
        &all_functions,
    )
    .expect("published link facts should cover every HIR function")
    .reachable_external_functions
}

/// WHAT: changing only `@entry.moth` implementation leaves both facade interfaces unchanged.
/// WHY:  the accepted public-interface fingerprint hashes the canonical facade interface. Entry
///       source text, private entry declarations and entry runtime work are not public facts, so an
///       entry edit must not invalidate normal or support API consumers.
#[test]
fn entry_implementation_edits_preserve_facade_interface_fingerprints() {
    let entry_before = "@impl compute\n\nresult = compute(1)\n$runtime\n[:[1]]\n";
    let entry_after = "@impl compute\n\nresult = compute(2)\nio.line(\"entry implementation changed\")\n$runtime\n[:[2]]\n$runtime\n[:[3]]\n";

    let before = compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        ("src/@package.moth", SUPPORT_FACADE),
        ("src/@entry.moth", entry_before),
        ("src/impl.moth", BASE_HELPER),
    ]);
    let after = compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        ("src/@package.moth", SUPPORT_FACADE),
        ("src/@entry.moth", entry_after),
        ("src/impl.moth", BASE_HELPER),
    ]);

    let before_artifact = only_project_artifact(&before);
    let after_artifact = only_project_artifact(&after);

    let before_normal = before_artifact
        .normal_interface
        .as_ref()
        .expect("the fixture must publish its normal facade interface");
    let after_normal = after_artifact
        .normal_interface
        .as_ref()
        .expect("the edited fixture must publish its normal facade interface");
    let before_support = before_artifact
        .support_interface
        .as_ref()
        .expect("the fixture must publish its support facade interface");
    let after_support = after_artifact
        .support_interface
        .as_ref()
        .expect("the edited fixture must publish its support facade interface");

    assert_eq!(
        interface_fingerprint_content(before_normal),
        interface_fingerprint_content(after_normal),
        "an entry-only implementation edit must not change the normal facade interface"
    );
    assert_eq!(
        interface_fingerprint_content(before_support),
        interface_fingerprint_content(after_support),
        "an entry-only implementation edit must not change the support facade interface"
    );

    let before_entry = before_artifact
        .module
        .metadata
        .entry
        .as_ref()
        .expect("the fixture owns an entry root");
    let after_entry = after_artifact
        .module
        .metadata
        .entry
        .as_ref()
        .expect("the fixture owns an entry root");

    assert_eq!(
        before_entry.entry_point.file_name(),
        after_entry.entry_point.file_name()
    );
    assert_eq!(
        before_entry.root_activity.runtime_fragment_count, 1,
        "the unchanged entry keeps one runtime fragment"
    );
    assert_eq!(
        after_entry.root_activity.runtime_fragment_count, 2,
        "the edited entry adds a second runtime fragment"
    );
    assert_eq!(entry_runtime_fragment_pushes(before_artifact), 1);
    assert_eq!(entry_runtime_fragment_pushes(after_artifact), 2);
    assert!(
        !reachable_external_functions(before_artifact).contains(&ExternalFunctionId::IoLine),
        "the unchanged entry has no io.line demand"
    );
    assert!(
        reachable_external_functions(after_artifact).contains(&ExternalFunctionId::IoLine),
        "the edited entry's io.line call must be a link-fact demand"
    );
}

/// WHAT: editing a facade's documentation leaves its public interface unchanged.
/// WHY:  documentation is module metadata, so rewording it must not rebuild any consumer.
#[test]
fn documentation_edits_preserve_the_facade_interface_fingerprint() {
    let interface = |facade: &str| {
        let compiled = compile_fixture(&[
            ("src/@mod.moth", facade),
            ("src/@entry.moth", "[: entry]\n"),
        ]);
        let artifact = only_project_artifact(&compiled);
        assert_eq!(artifact.module.metadata.doc_fragments.len(), 2);
        interface_fingerprint_content(
            artifact
                .normal_interface
                .as_ref()
                .expect("the fixture must publish its normal facade interface"),
        )
    };

    assert_eq!(
        interface("--[: The file.]\n\n--[: A label.]\n$export\nlabel #= \"same\"\n"),
        interface("--[: Reworded.]\n\n--[: Longer\n\ntext.]\n$export\nlabel #= \"same\"\n"),
    );
}

/// WHAT: changing a shared helper's exported surface changes the provider interface, while a
///       private helper body edit does not.
/// WHY:  consumers rebuild only when the provider public-interface fingerprint changes. The
///       exported helper signature and effects are public facts; its private body is implementation
///       alone.
#[test]
fn shared_helper_export_changes_invalidate_the_provider_interface_fingerprint() {
    let base_entry = "@impl compute\n\nresult = compute(1)\n[:[1]]\n";
    let base = compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        ("src/@entry.moth", base_entry),
        ("src/impl.moth", BASE_HELPER),
    ]);

    let private_body_change = "compute {value I32  -> I32:\n    if value > 0 {\n        return value\n    }\n    return value\n}\n";
    let private_change = compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        ("src/@entry.moth", base_entry),
        ("src/impl.moth", private_body_change),
    ]);

    let exported_surface_change = "compute {text String  -> String:\n    return text\n}\n";
    let exported_change = compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        (
            "src/@entry.moth",
            "@impl compute\n\nresult = compute(\"changed\")\n[:[1]]\n",
        ),
        ("src/impl.moth", exported_surface_change),
    ]);

    let base_interface = interface_fingerprint_content(
        only_project_artifact(&base)
            .normal_interface
            .as_ref()
            .expect("the base fixture must publish its normal facade interface"),
    );
    let private_interface = interface_fingerprint_content(
        only_project_artifact(&private_change)
            .normal_interface
            .as_ref()
            .expect("the private-body fixture must publish its normal facade interface"),
    );
    let exported_interface = interface_fingerprint_content(
        only_project_artifact(&exported_change)
            .normal_interface
            .as_ref()
            .expect("the exported-signature fixture must publish its normal facade interface"),
    );

    assert_eq!(
        base_interface, private_interface,
        "a private shared-helper body edit must not change the provider public interface"
    );
    assert_ne!(
        base_interface, exported_interface,
        "an exported shared-helper signature change must change the provider public interface"
    );
}

/// A field default and a hidden child's default both cross the provider and re-export interfaces.
/// Consumers that omit those fields must observe each edit even though the public name is unchanged.
#[test]
fn reexported_custom_type_default_edits_change_interfaces_and_consumer_output() {
    let compile = |field: i32, child: i32| {
        let provider =
            format!("$export\nBox = (value I32 = {field}, child = (number I32 = {child}))\n");
        compile_fixture(&[
            (
                "src/@entry.moth",
                "@facade Box\nvalue #= Box()\n[:[value.value]/[value.child.number]]\n",
            ),
            ("src/facade/@mod.moth", "$export\n@child Box\n"),
            ("src/facade/child/@mod.moth", &provider),
        ])
    };

    let base = compile(3, 4);
    let field_changed = compile(5, 4);
    let child_changed = compile(3, 6);

    assert_entry_folded_output(&base, "3/4");
    assert_entry_folded_output(&field_changed, "5/4");
    assert_entry_folded_output(&child_changed, "3/6");
    for module in ["facade", "facade/child"] {
        let base_interface = interface_fingerprint_content(normal_interface_for(&base, module));
        assert_ne!(
            base_interface,
            interface_fingerprint_content(normal_interface_for(&field_changed, module)),
            "the field default edit must change the {module} interface"
        );
        assert_ne!(
            base_interface,
            interface_fingerprint_content(normal_interface_for(&child_changed, module)),
            "the hidden child default edit must change the {module} interface"
        );
    }
}

/// One helper keeps its origin through both facades and a downstream re-export, even after
/// the defining file moves. Only the selection paths change.
#[test]
fn shared_constant_aliases_keep_one_origin_across_facades_and_relocation() {
    let compile = |file: &str| {
        let compiled = compile_fixture(&[
            (
                "src/@entry.moth",
                "@facade published_value\n[:[published_value]]\n",
            ),
            (
                "src/facade/@mod.moth",
                "$export\n@provider normal_value as published_value\n",
            ),
            (
                "src/facade/provider/@mod.moth",
                &format!("$export\n@{file} shared_value as normal_value\n"),
            ),
            (
                "src/facade/provider/@package.moth",
                &format!("$export @mirror\n@{file} shared_value as support_value\n"),
            ),
            (
                &format!("src/facade/provider/{file}.moth"),
                "shared_value #= \"shared\"\n",
            ),
        ]);
        assert_entry_folded_output(&compiled, "shared");
        let normal = normal_interface_for(&compiled, "provider");
        let support = compiled
            .project
            .successful_artefacts_in_module_id_order()
            .find_map(|artifact| artifact.support_interface.as_ref())
            .expect("the provider publishes a support facade");
        let relay = normal_interface_for(&compiled, "facade");
        let origin = normal.export_bindings[0].origin();
        assert_eq!(origin.module_origin().role(), ModuleRootRole::Shared);
        assert_eq!(origin.defining_name(), "shared_value");
        for interface in [support, relay] {
            assert_eq!(interface.export_bindings[0].origin(), origin);
            assert_eq!(&interface.declarations[0].origin, origin);
        }
        [normal, support, relay].map(interface_fingerprint_content)
    };
    assert_eq!(compile("source"), compile("relocated"));
}

/// WHAT: changing only a published typed wrapper's slot type or slot default changes the provider
///       interface and the consumer's folded output follows the new default.
/// WHY:  consumers rebuild only when the provider public-interface fingerprint changes. Both the
///       private typed child wrapper and the slot default are part of the published pattern.
#[test]
fn typed_wrapper_slot_type_and_default_edits_change_the_provider_interface() {
    let compile = |capacity: u8, tone: &str| {
        let child = format!(
            "frame #[{capacity} Char] = [:<[from]>]\n$export\nwrap #String = [:[frame:[from tone = \"{tone}\"]]]\n"
        );
        compile_fixture(&[
            ("src/@mod.moth", "$export\nunrelated #= 1\n"),
            ("src/@entry.moth", "@child wrap\n[:[wrap:]]\n"),
            ("src/child/@mod.moth", &child),
        ])
    };
    let base = compile(8, "q");
    let retyped = compile(9, "q");
    let redefaulted = compile(8, "r");

    assert_entry_folded_output(&base, "<q>");
    assert_entry_folded_output(&retyped, "<q>");
    assert_entry_folded_output(&redefaulted, "<r>");
    let base_interface = interface_fingerprint_content(normal_interface_for(&base, "child"));
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&retyped, "child")),
        "a typed child wrapper's slot type is part of the published template"
    );
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&redefaulted, "child")),
        "a published slot default is part of the published template"
    );
}

#[test]
fn shared_typed_default_moves_with_its_exported_declaration() {
    let compile = |file: &str| {
        let compiled = compile_template_fixture(&[
            ("src/@entry.moth", "@lib first\n[:ok]\n"),
            ("src/lib/@mod.moth", "$export\n@provider first\n"),
            (
                "src/lib/provider/@mod.moth",
                &format!("$export\n@{file} first\n"),
            ),
            (
                &format!("src/lib/provider/{file}.moth"),
                "first #= [in a:[if false:[from zz I32 = 7]][3]]\n",
            ),
        ]);
        ["provider", "lib"]
            .map(|module| interface_fingerprint_content(normal_interface_for(&compiled, module)))
    };
    assert_eq!(compile("before"), compile("after"));
}

#[test]
fn hidden_shared_default_does_not_execute_the_skipped_body() {
    let first = "fail #{ -> String:\n    assert(false, \"inactive body ran\")\n    return \"bad\"\n}\n\
                 $export\nfirst #= [in a:[if false:[fail()][from zz String = \"seven\"]]A]\n";
    let compiled = compile_template_fixture(&[
        ("src/lib/@mod.moth", first),
        (
            "src/@entry.moth",
            "@lib first\n\
            second #= [in b:[from zz String]B]\n\
            wrap #String = [:[from a][from b]]\n\
            result #String = [[wrap:[first][second]]:]\n\
            [:[result]]\n",
        ),
    ]);
    assert_entry_folded_output(&compiled, "AsevenB");
}

#[test]
fn generic_slot_default_author_survives_direct_and_deferred_reads() {
    let compiled = compile_template_fixture(&[(
        "src/@entry.moth",
        "L = {}\nR = {}\n\
         Pair of L, R = (number L, label R)\n\
         pair #Pair of U8, String = Pair(7, \"seven\")\n\
         direct #[Pair of U8, String] = [:[from item Pair of U8, String = pair]]\n\
         nested #= [in a:[if false:[from item Pair of U8, String = pair]][pair]]\n\
         sibling #= [in b:[from item Pair of U8, String]]\n\
         wrap #[Pair of U8, String] = [:[from a][from b]]\n\
         one #[Pair of U8, String] = [direct:]\n\
         two #[Pair of U8, String] = [[wrap:[nested][sibling]]:]\n\
         [:[loop one |p|:[p.label]]/[loop two |p|:[p.label]]]\n",
    )]);
    assert_entry_folded_output(&compiled, "seven/sevenseven");
}

/// The skipped body never runs, but its checked default still serves a live sibling.
#[test]
fn shared_typed_default_publication_tracks_hidden_value_not_source_moves() {
    let compile = |pad: &str, body: &str, supply: &str, expected: &str| {
        let first = format!("first #= [in a:{body}[3]]\n");
        let application = format!(
            "second #= [in b:[from zz I32][5]]\n\
             wrap #[I32] = [:[from a][from b]]\n\
             result #[I32] = [[wrap:[first][second]]:{supply}]\n\
             [:[loop result |n|:{{[n]}}]]\n"
        );
        let local =
            compile_template_fixture(&[("src/@entry.moth", &format!("{first}{application}"))]);
        assert_entry_folded_output(&local, expected);
        let imported = compile_template_fixture(&[
            ("src/@entry.moth", &format!("@lib first\n{application}")),
            (
                "src/lib/@mod.moth",
                "@provider first as original\n$export\nfirst #= original\n",
            ),
            (
                "src/lib/provider/@mod.moth",
                &format!("{pad}$export\n{first}"),
            ),
        ]);
        assert_entry_folded_output(&imported, expected);
        ["provider", "lib"]
            .map(|module| interface_fingerprint_content(normal_interface_for(&imported, module)))
    };
    let hidden = "[if false:[4][if from g:[from zz I32 = 7]]]";
    let base = compile("", hidden, "", "{3}{7}{5}");
    assert_eq!(base, compile("\n\n", hidden, "", "{3}{7}{5}"));
    let changed = compile("", &hidden.replace('7', "8"), "", "{3}{8}{5}");
    for (before, after) in base.iter().zip(changed) {
        assert_ne!(before, &after);
    }
    for (default, expected) in [(7, "{3}{7}{5}"), (8, "{3}{8}{5}")] {
        let provider = format!(
            "$export\nfirst #= [in a:[if false:[if from g:[from zz I32 = {default}]]][3]]\n"
        );
        let partial = compile_template_fixture(&[
            ("src/lib/provider/@mod.moth", &provider),
            (
                "src/lib/@mod.moth",
                "@provider first\n\
                second #= [in b:[from zz I32][5]]\n\
                wrap #[I32] = [:[from a][from b]]\n\
                $export\nrelay #[I32] = [wrap:[first][second]]\n",
            ),
            (
                "src/@entry.moth",
                "@lib relay\nresult #[I32] = [relay:]\n[:[loop result |n|:{[n]}]]\n",
            ),
        ]);
        assert_entry_folded_output(&partial, expected);
    }
    compile("", hidden, "[in zz, 9]", "{3}{9}{5}");
    compile("", "[from zz I32 = 7]", "", "{7}{3}{7}{5}");
}

#[test]
fn shared_typed_default_reexport_aliases_keep_the_original_author() {
    let entry = "@lib first, twin\n\
                 other #= [in b:[from zz I32][5]]\n\
                 wrap #[I32] = [:[from a][from b]]\n\
                 result #[I32] = [[wrap:[first][twin][other]]:]\n\
                 [:[loop result |n|:{[n]}]]\n";
    for (read, expected) in [
        ("[if false:[from zz I32 = 7]]", "{3}{3}{7}{5}"),
        (
            "[from zz I32][if from g:[from zz I32 = 7]]",
            "{7}{3}{7}{3}{7}{5}",
        ),
        ("[from zz I32][from zz I32 = 7]", "{7}{7}{3}{7}{7}{3}{7}{5}"),
    ] {
        let body = format!("[in a:{read}[3]]");
        let provider = format!("$export\nfirst #= {body}\n");
        let alias = "$export\n@provider first\n$export\ntwin #= first\n";
        let compiled = compile_template_fixture(&[
            ("src/@entry.moth", entry),
            ("src/lib/@mod.moth", alias),
            ("src/lib/provider/@mod.moth", &provider),
        ]);
        assert_entry_folded_output(&compiled, expected);

        let distinct = format!("$export\n@provider first\n$export\ntwin #= {body}\n");
        let files = [
            ("src/lib/@mod.moth", distinct.as_str()),
            ("src/lib/provider/@mod.moth", provider.as_str()),
        ];
        let independent = compile_template_fixture(&[
            ("src/@entry.moth", "@lib first, twin\n[:ok]\n"),
            files[0],
            files[1],
        ]);
        assert_ne!(
            interface_fingerprint_content(normal_interface_for(&compiled, "lib")),
            interface_fingerprint_content(normal_interface_for(&independent, "lib")),
        );
        let reports =
            compile_template_fixture_reports(&[("src/@entry.moth", entry), files[0], files[1]]);
        assert_eq!(reports.counts().errors, 1);
        let (report, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(error.descriptor().code, "MOTH-RULE-0052");
        assert_eq!(
            error.reason_key(),
            Some("invalid_template_slot.duplicate_value_default")
        );
        let render = DiagnosticRenderContext::for_report(report);
        let previous = error.durable_labels().next().unwrap();
        for (site, name, path) in [
            (previous.site, "first", "lib/provider/@mod.moth"),
            (error.primary_site(), "twin", "lib/@mod.moth"),
        ] {
            let position = render.site_position(site).unwrap();
            assert!(position.path.ends_with(path));
            let line = format!("{name} #= {body}");
            assert_eq!(position.line, line);
            assert_eq!(
                position.start.column as usize,
                line.find("from zz I32 =").unwrap() - 1
            );
        }
    }
}

#[test]
fn shared_default_agreement_happens_at_the_declaring_read() {
    let first = "first #= [in a:[from zz I32 = 1][from yy I32]]";
    let second = "second #= [in b:[from zz I32][from yy][if false:[from zz I32 = 2]]]";
    let tail = "wrap #[I32] = [:[from a][from b]]\nresult #[I32] = [wrap:[first][second]]\n";
    for (reports, path) in [
        (
            compile_template_fixture_reports(&[(
                "src/@entry.moth",
                &format!("{first}\n{second}\n{tail}"),
            )]),
            "@entry.moth",
        ),
        (
            compile_template_fixture_reports(&[
                ("src/@entry.moth", &format!("@lib second\n{first}\n{tail}")),
                ("src/lib/@mod.moth", &format!("$export\n{second}\n")),
            ]),
            "lib/@mod.moth",
        ),
    ] {
        let (report, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(
            error.reason_key(),
            Some("invalid_template_slot.conflicting_slot_modes")
        );
        let render = DiagnosticRenderContext::for_report(report);
        for (site, line, file) in [
            (error.primary_site(), second, path),
            (
                error.durable_labels().next().unwrap().site,
                first,
                "@entry.moth",
            ),
        ] {
            let position = render.site_position(site).unwrap();
            assert!(position.path.ends_with(file));
            assert_eq!(position.line, line);
            assert_eq!(
                position.start.column as usize,
                line.find("[from yy").unwrap()
            );
        }
    }
}

#[test]
fn builder_destination_rejects_an_unfilled_erased_guard() {
    let piece = "piece #= [in r:[if false:[if from gate:x]]y]";
    let tail = "wrap #String = [:[from r]]\n[in title:[wrap:[piece]]]\n";
    for reports in [
        compile_template_fixture_reports(&[("src/@entry.moth", &format!("{piece}\n{tail}"))]),
        compile_template_fixture_reports(&[
            ("src/@entry.moth", &format!("@lib piece\n{tail}")),
            ("src/lib/@mod.moth", &format!("$export\n{piece}\n")),
        ]),
    ] {
        let (_, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(
            error.reason_key(),
            Some("invalid_template_structure.non_foldable_const_template")
        );
    }
}

#[test]
fn late_loop_body_declarations_are_not_replayed_with_the_aggregate() {
    let source = format!(
        "pending_loop_forward {{-> [I32]:\n\
         value ~= 1\n\
         output [I32] = [[[:[value]{}], loop 0 to 2 |i|:[i]{}]:[in x:[2]]]\n\
         return output\n}}\n",
        "[from]".repeat(8),
        "[from x]".repeat(8),
    );
    successful_compilation_value(compile_with_ordered_limits(
        &[("src/@entry.moth", &source)],
        |limits| {
            // Allow ordinary module setup, but not 8 × 8 spurious declaration
            // copies. The wrapper repeats the result, not the authored body.
            limits.max_attempt_steps = 48;
        },
    ));
}

#[test]
fn selected_away_receiver_reads_bound_forwarded_declaration_storage() {
    let compile = |reads| {
        let source = format!(
            "piece #= [in r:[if false:[if from gate:[4]]]]\n\
             wrap #[I32] = [:[if false:{}]]\n\
             relay #[I32] = [wrap:[piece]]\n",
            "[from r]".repeat(reads),
        );
        compile_with_ordered_limits(&[("src/@entry.moth", &source)], |limits| {
            limits.max_attempt_memory_bytes = 4096;
        })
    };
    successful_compilation_value(compile(1));
    assert_ordered_const_memory_exhaustion(compile(24), "0 MiB");
}

#[test]
fn authored_guard_results_match_between_local_and_import() {
    let assert_parity = |piece: &str, wrapper: &str, tail: &str, expected: &str| {
        let local = compile_template_fixture(&[(
            "src/@entry.moth",
            &format!("{piece}\n{wrapper}\n{tail}\n"),
        )]);
        assert_entry_folded_output(&local, expected);

        let imported = compile_template_fixture(&[
            (
                "src/@entry.moth",
                &format!("@lib piece\n{wrapper}\n{tail}\n"),
            ),
            ("src/lib/@mod.moth", &format!("$export\n{piece}\n")),
        ]);
        assert_entry_folded_output(&imported, expected);
    };

    let text_wrapper = "wrap #String = [:[from r]]";
    let text_tail = "result #String = [[wrap:[piece]]:[in zz:Q]]\n[:[result]]";
    assert_parity(
        "piece #= [in r:[if false:[if from zz:x]]Y]",
        text_wrapper,
        text_tail,
        "Y",
    );
    assert_parity(
        "piece #= [in r:[if from zz:x]Y]",
        text_wrapper,
        text_tail,
        "xY",
    );

    let ordered_wrapper = "wrap #[I32] = [:[from r]]";
    let ordered_tail =
        "result #[I32] = [[wrap:[piece]]:[in zz, 1]]\n[:[loop result |item|:{[item]}]]";
    assert_parity(
        "piece #= [in r:[if false:[if from zz:[4]]][3]]",
        ordered_wrapper,
        ordered_tail,
        "{3}",
    );
    assert_parity(
        "piece #= [in r:[if from zz:[4]][3]]",
        ordered_wrapper,
        ordered_tail,
        "{4}{3}",
    );
}

#[test]
fn authored_guard_alias_partial_relay_and_reexport_preserve_results() {
    let provider = "$export\nfirst #= [in a:[if false:[if from g:[7]]][3]]\n";
    let alias_and_relay = "\
@provider first as original
$export
first #= original
second #= [in b:[5]]
wrap #[I32] = [:[from a][from b]]
$export
relay #[I32] = [wrap:[first][second]]
";
    let facade = "$export\n@lib relay as reexported\n";
    let imported = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@facade reexported\n\
             result #[I32] = [reexported:[in g, 1]]\n\
             absent #[I32] = [reexported:]\n\
             [:[loop result |n|:{[n]}]/[loop absent |n|:{[n]}]]\n",
        ),
        ("src/facade/@mod.moth", facade),
        ("src/facade/lib/@mod.moth", alias_and_relay),
        ("src/facade/lib/provider/@mod.moth", provider),
    ]);
    assert_entry_folded_output(&imported, "{3}{5}/{3}{5}");

    let local = compile_template_fixture(&[(
        "src/@entry.moth",
        "first #= [in a:[if false:[if from g:[7]]][3]]\n\
         second #= [in b:[5]]\n\
         wrap #[I32] = [:[from a][from b]]\n\
         relay #[I32] = [wrap:[first][second]]\n\
         result #[I32] = [relay:[in g, 1]]\n\
         absent #[I32] = [relay:]\n\
         [:[loop result |n|:{[n]}]/[loop absent |n|:{[n]}]]\n",
    )]);
    assert_entry_folded_output(&local, "{3}{5}/{3}{5}");
}

#[test]
fn optional_insert_body_cannot_hide_an_open_guard_on_import() {
    let piece = "piece #= [in list:[if false:[if from gate:[4]]][3]]";
    let application = "wrap #[[I32]?] = [:[from list [I32]?]]\nresult #[[I32]?] = [wrap:[piece]]\n";
    for reports in [
        compile_template_fixture_reports(&[(
            "src/@entry.moth",
            &format!("{piece}\n{application}"),
        )]),
        compile_template_fixture_reports(&[
            ("src/@entry.moth", &format!("@lib piece\n{application}")),
            ("src/lib/@mod.moth", &format!("$export\n{piece}\n")),
        ]),
    ] {
        let (_, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(
            error.reason_key(),
            Some("invalid_template_slot.optional_body_reads_slot")
        );
    }
}

#[test]
fn authored_guard_conflicts_keep_receiver_order_and_donor_sites() {
    let assert_conflict = |reports: &DiagnosticReportSet,
                           path_suffix: &str,
                           primary: (&str, u32, usize),
                           previous: (&str, u32, usize)| {
        assert_eq!(
            reports.counts().errors,
            1,
            "expected one conflict diagnostic"
        );
        let (report, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("expected one conflict diagnostic");
        assert_eq!(error.descriptor().code, "MOTH-RULE-0052");
        assert_eq!(
            error.reason_key(),
            Some("invalid_template_slot.conflicting_receiving_types")
        );
        let render = DiagnosticRenderContext::for_report(report);
        let previous_label = error
            .durable_labels()
            .next()
            .expect("a conflict labels its previous declaration");
        for (site, (line, line_number, column)) in [
            (error.primary_site(), primary),
            (previous_label.site, previous),
        ] {
            let position = render
                .site_position(site)
                .expect("a conflict site resolves to source position");
            assert!(position.path.ends_with(path_suffix), "{:?}", position.path);
            assert_eq!(position.start.line + 1, line_number);
            assert_eq!(position.line, line);
            assert_eq!(position.start.column as usize, column);
        }
    };

    let first = "first #= [in a:[if false:[if from zz:[:x]]][:A]]";
    let second = "second #= [in b:[:[if false:[if from zz:x]]B]]";
    let tail = "result #[String] = [[wrap:[first][second]]:[in zz, \"q\"]]\n\
                [:result=[loop result |item|:{[item]}]]\n";
    for (wrapper_reads, primary_is_first) in [
        ("[if false:[from b]][from a]", true),
        ("[if false:[from a]][from b]", false),
    ] {
        let wrapper = format!("wrap #[String] = [:{wrapper_reads}]");
        let (primary_line, primary_line_number, previous_line, previous_line_number) =
            if primary_is_first {
                (first, 1, second, 2)
            } else {
                (second, 2, first, 1)
            };
        let primary_column = primary_line.find("if from zz").unwrap() - 1;
        let previous_column = previous_line.find("if from zz").unwrap() - 1;

        let local_entry = format!("{first}\n{second}\n{wrapper}\n{tail}");
        let local = compile_template_fixture_reports(&[("src/@entry.moth", &local_entry)]);
        assert_conflict(
            &local,
            "@entry.moth",
            (primary_line, primary_line_number, primary_column),
            (previous_line, previous_line_number, previous_column),
        );

        let imported_entry = format!("@lib wrap\n{first}\n{second}\n{tail}");
        let lib = format!("$export\n{wrapper}");
        let imported = compile_template_fixture_reports(&[
            ("src/@entry.moth", &imported_entry),
            ("src/lib/@mod.moth", &lib),
        ]);
        assert_conflict(
            &imported,
            "@entry.moth",
            (primary_line, primary_line_number + 1, primary_column),
            (previous_line, previous_line_number + 1, previous_column),
        );
    }

    let lanes_tail = "wrapper #[String] = [:[from r]]\n\
                      result #[String] = [[wrapper:[piece]]:[in zz, \"q\"]]\n\
                      [:result=[loop result |item|:{[item]}]]\n";
    for piece in [
        "piece #= [in r:[if false:[if from zz:[:x]]][:[if false:[if from zz:x]]A][:B]]",
        "piece #= [in r:[if false:[if from zz:[:x]]][:[if from zz:x]A][:B]]",
    ] {
        let columns = piece
            .match_indices("if from zz")
            .map(|(index, _)| index - 1)
            .collect::<Vec<_>>();
        assert_eq!(columns.len(), 2);

        let local_entry = format!("{piece}\n\n{lanes_tail}");
        let local = compile_template_fixture_reports(&[("src/@entry.moth", &local_entry)]);
        assert_conflict(
            &local,
            "@entry.moth",
            (piece, 1, columns[1]),
            (piece, 1, columns[0]),
        );

        let imported_entry = format!("@lib piece\n\n{lanes_tail}");
        let lib = format!("$export\n{piece}\n");
        let imported = compile_template_fixture_reports(&[
            ("src/@entry.moth", &imported_entry),
            ("src/lib/@mod.moth", &lib),
        ]);
        assert_conflict(
            &imported,
            "lib/@mod.moth",
            (piece, 2, columns[1]),
            (piece, 2, columns[0]),
        );
    }
}

#[test]
fn authored_guard_fingerprints_ignore_relocation_but_track_hidden_occurrences() {
    let compile = |padding: &str, hidden: &str| {
        let provider =
            format!("{padding}$export\nwrap #String = [:base{hidden}tail[from tag = \"x\"]]\n");
        let compiled = compile_template_fixture(&[
            ("src/@entry.moth", "@lib wrap\n[:ok]\n"),
            (
                "src/lib/@mod.moth",
                "@provider wrap as original\n$export\nwrap #= original\n",
            ),
            ("src/lib/provider/@mod.moth", &provider),
        ]);
        assert_entry_folded_output(&compiled, "ok");
        ["provider", "lib"]
            .map(|module| interface_fingerprint_content(normal_interface_for(&compiled, module)))
    };

    let base_hidden = "[if false:[if from gate:[:x]]]";
    let changed_hidden = "[if false:[if from gate:[:x]][if from gate:[:x]]]";
    let base = compile("", base_hidden);
    assert_eq!(
        base,
        compile("\n\n", base_hidden),
        "moving the provider source must not change the published guard contract"
    );
    let changed = compile("", changed_hidden);
    for (before, after) in base.iter().zip(changed.iter()) {
        assert_ne!(
            before, after,
            "a hidden authored guard occurrence is part of the published template"
        );
    }
}

const ORDERED_INSERT_ENTRY: &str = "\
@lib i
w #[I32] = [:[from value]]
xs #[I32] = [1, 2]
result #[I32] = [[w:[i]]:[in z, xs]]
[:result=[loop result |n|:{[n]}]]
";

#[track_caller]
fn assert_stored_insert_mismatch<'a>(
    reports: &'a DiagnosticReportSet,
    expected: &str,
    found: &str,
) -> (DiagnosticRenderContext<'a>, DiagnosticView<'a>) {
    assert_eq!(reports.counts().errors, 1);
    let (report, error) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the application should report a slot mismatch");
    assert_eq!(error.descriptor().code, "MOTH-RULE-0052");
    assert_eq!(
        error.reason_key(),
        Some("invalid_template_slot.argument_type_mismatch")
    );
    let facts = error
        .family_view::<InvalidTemplateSlotView>()
        .expect("the mismatch should retain both receiving and contributed types");
    let render = DiagnosticRenderContext::for_report(report);
    for (type_id, name) in [(facts.expected_type, expected), (facts.actual_type, found)] {
        let actual = error.types().display_for_render(
            type_id.expect("the mismatch should name both types"),
            render.string_table,
            render.path_table(),
        );
        assert_eq!(actual, name);
    }
    (render, error)
}

#[track_caller]
fn assert_insert_site<'a>(
    render: DiagnosticRenderContext<'a>,
    site: SiteRef<'a>,
    path: &str,
    line: &str,
) {
    let position = render
        .site_position(site)
        .expect("the insert diagnostic site should resolve through its original source owner");
    assert!(position.path.ends_with(path), "{:?}", position.path);
    assert_eq!(position.line, line);
}

#[test]
fn inactive_insert_operands_change_the_interface_and_keep_their_donor_site() {
    let compile = |entry: &str, file: &str, declaration: &str| {
        compile_fixture_result(
            &[
                ("src/@entry.moth", entry),
                ("src/lib/@mod.moth", &format!("$export\n@{file} i\n")),
                (&format!("src/lib/{file}.moth"), declaration),
            ],
            true,
        )
    };
    let unused_interface = |file, declaration: &str| {
        let compiled = successful_compilation_value(compile("@lib i\n[:ok]\n", file, declaration));
        interface_fingerprint_content(normal_interface_for(&compiled, "lib"))
    };

    for control in ["if false", "loop 0 to 0"] {
        for (empty, operand, token) in [("   ", "bad", "bad"), ("", "[\"x\"]", "\"x\"")] {
            let compatible = format!("i #= [in value:[{control}:{empty}][from z]]\n");
            let incompatible = format!("i #= [in value:[{control}:{operand}][from z]]\n");
            let compiled =
                successful_compilation_value(compile(ORDERED_INSERT_ENTRY, "before", &compatible));
            assert_entry_folded_output(&compiled, "result={1}{2}");
            assert_ne!(
                interface_fingerprint_content(normal_interface_for(&compiled, "lib")),
                unused_interface("before", &incompatible),
                "the hidden {operand:?} under {control} is not layout or an absent operand"
            );

            let rejection = compile(
                ORDERED_INSERT_ENTRY,
                "after",
                &format!("\n\n{incompatible}"),
            );
            let reports = super::super::create_project_modules_tests::diagnosed_reports(&rejection);
            let (render, error) = assert_stored_insert_mismatch(reports, "[I32]", "String");
            let primary = render.site_position(error.primary_site()).unwrap();
            assert!(primary.path.ends_with("lib/after.moth"), "{primary:?}");
            assert_eq!(primary.start.line, 2);
            assert_eq!(primary.line, incompatible.trim_end());
            assert_eq!(
                primary.start.column as usize,
                primary.line.find(token).unwrap()
            );

            let receiver = error
                .durable_labels()
                .find(|label| matches!(label.message, DurableLabelMessage::PreviousDeclaration))
                .expect("the mismatch should label the immediate receiver");
            assert_insert_site(
                render,
                receiver.site,
                "@entry.moth",
                "w #[I32] = [:[from value]]",
            );
            let application = error
                .durable_labels()
                .find(|label| {
                    matches!(
                        label.message,
                        DurableLabelMessage::TemplateInsertApplication
                    )
                })
                .expect("the application should be distinct from the donor operand");
            assert_insert_site(
                render,
                application.site,
                "@entry.moth",
                "result #[I32] = [[w:[i]]:[in z, xs]]",
            );
        }
    }

    let donor = "i #= [in value:[if false:bad][from z]]\n";
    assert_eq!(
        unused_interface("before", donor),
        unused_interface("after", &format!("\n\n{donor}")),
        "moving the hidden operand changes its diagnostic site, not its public contract"
    );
}

#[test]
fn collecting_fallback_fingerprints_track_hidden_defaults_not_donor_relocation() {
    let interfaces = |file: &str, padding: &str, fallback: &str| {
        let provider = format!("$export\n@{file} i\n");
        let donor = format!("{padding}i #= [in value:[from z][if false:[from z{fallback}]]]\n");
        let compiled = compile_template_fixture(&[
            ("src/@entry.moth", "@facade partial\n[:ok]\n"),
            (
                "src/facade/@mod.moth",
                "@provider i\nw #[I32] = [:[from value]]\n$export\npartial #[I32] = [w:[i]]\n",
            ),
            ("src/facade/provider/@mod.moth", &provider),
            (&format!("src/facade/provider/{file}.moth"), &donor),
        ]);
        ["provider", "facade"]
            .map(|module| interface_fingerprint_content(normal_interface_for(&compiled, module)))
    };

    let hidden_default = interfaces("before", "", " = \"bad\"");
    assert_eq!(
        hidden_default,
        interfaces("after", "\n\n", " = \"bad\""),
        "moving the fallback's declaration changes provenance, not its public contract"
    );

    let plain_read = interfaces("before", "", "");
    for (module, (default, plain)) in ["provider", "facade"]
        .into_iter()
        .zip(hidden_default.iter().zip(&plain_read))
    {
        assert_ne!(
            default, plain,
            "{module} must distinguish a hidden collecting fallback from a plain read"
        );
    }
}

#[test]
fn collecting_fallback_omission_labels_the_second_donor_read_through_a_facade() {
    let donor = "i #= [in value:[from z][if false:[from z = \"bad\"]]]";
    let reports = compile_template_fixture_reports(&[
        (
            "src/@entry.moth",
            "@facade partial\nresult #[I32] = [partial:]\n[:result=[loop result |n|:{[n]}]]\n",
        ),
        (
            "src/facade/@mod.moth",
            "@provider i\nw #[I32] = [:[from value]]\n$export\npartial #[I32] = [w:[i]]\n",
        ),
        (
            "src/facade/provider/@mod.moth",
            &format!("$export\n{donor}\n"),
        ),
    ]);

    let (render, error) = assert_stored_insert_mismatch(&reports, "[I32]", "String");
    let declaration = error
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::PreviousDeclaration))
        .expect("the rejected fallback should label its own donor read");
    let position = render
        .site_position(declaration.site)
        .expect("the donor site should survive partial publication");
    assert!(
        position.path.ends_with("facade/provider/@mod.moth"),
        "{position:?}"
    );
    assert_eq!(position.start.line, 1);
    assert_eq!(position.line, donor);
    assert_eq!(
        position.start.column as usize,
        donor.find("[from z =").unwrap()
    );
}

#[test]
fn ordered_insert_without_open_keys_survives_facade_and_record_projection() {
    for alias in [
        "$export\nalias #= i",
        "parts #= (item = i)\n$export\nalias #= parts.item",
    ] {
        for (condition, expected) in [("false", "result="), ("true", "result={3}")] {
            let compiled = compile_template_fixture(&[
                (
                    "src/@entry.moth",
                    "@facade alias\nw #[I32] = [:[from value]]\nresult #[I32] = [w:[alias]]\n\
                     [:result=[loop result |n|:{[n]}]]\n",
                ),
                ("src/facade/@mod.moth", &format!("@provider i\n{alias}\n")),
                (
                    "src/facade/provider/@mod.moth",
                    &format!("$export\ni #= [in value:[if {condition}:[3]]]\n"),
                ),
            ]);
            assert_entry_folded_output(&compiled, expected);
        }
    }
}

#[test]
fn collecting_fallback_replays_members_into_a_bounded_receiver() {
    let donor = "$export\ni #= [in value:[1][from z = [7]]]\n";
    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@lib i\nw #[4 I32] = [:[from value]]\nresult #[4 I32] = [[w:[i]]:]\n\
             [:result=[loop result |n|:{[n]}]]\n",
        ),
        ("src/lib/@mod.moth", donor),
    ]);
    assert_entry_folded_output(&compiled, "result={1}{7}");
}

#[test]
fn collecting_fallback_explicit_supplies_keep_direct_and_partial_output() {
    let donor = "$export\ni #= [in value:[from z][if false:[from z = \"bad\"]]]\n";
    let facade = "@provider i\nw #[I32] = [:[from value]]\n$export\npartial #[I32] = [w:[i]]\n";

    for (supply, expected) in [("[in z:]", "result="), ("[in z, xs]", "result={1}{2}")] {
        let direct_entry = ORDERED_INSERT_ENTRY.replace("[in z, xs]", supply);
        let direct = compile_template_fixture(&[
            ("src/@entry.moth", &direct_entry),
            ("src/lib/@mod.moth", donor),
        ]);
        assert_entry_folded_output(&direct, expected);

        let partial_entry = format!(
            "@facade partial\nxs #[I32] = [1, 2]\nresult #[I32] = [partial:{supply}]\n\
             [:result=[loop result |n|:{{[n]}}]]\n"
        );
        let partial = compile_template_fixture(&[
            ("src/@entry.moth", &partial_entry),
            ("src/facade/@mod.moth", facade),
            ("src/facade/provider/@mod.moth", donor),
        ]);
        assert_entry_folded_output(&partial, expected);
    }
}

#[test]
fn inactive_insert_checks_keep_the_first_authored_mismatch() {
    let entry = "@lib piece\nwrapper #[I32] = [:[from r]]\nresult #[I32] = [wrapper:[piece]]\n";
    for (body, found, token) in [
        ("[if false:[\"first\"]][true]", "String", "\"first\""),
        ("[true][if false:[\"late\"]]", "Bool", "true"),
        ("[if true:[\"first\"]]", "String", "\"first\""),
        ("[loop 0 to 1 |i|:[\"first\"]]", "String", "\"first\""),
        (
            "[loop 0 to 2 |n|:[n][if false:[\"miss\"]]]",
            "String",
            "\"miss\"",
        ),
        (
            "[if false:[loop from cells [String] |cell|:[cell]]][3]",
            "String",
            "cell]",
        ),
        ("[if false:[from extra String]][3]", "String", "[from extra"),
    ] {
        // An inferred heterogeneous body fails before receiver settlement.
        let donor = format!("$export\npiece #String = [in r:{body}]\n");
        let reports = compile_template_fixture_reports(&[
            ("src/@entry.moth", entry),
            ("src/lib/@mod.moth", &donor),
        ]);
        let (render, error) = assert_stored_insert_mismatch(&reports, "[I32]", found);
        let primary = render.site_position(error.primary_site()).unwrap();
        assert!(primary.path.ends_with("lib/@mod.moth"), "{primary:?}");
        assert_eq!(
            primary.start.column as usize,
            primary.line.find(token).unwrap()
        );
    }
}

#[test]
fn fixed_insert_reads_keep_their_lane_and_check_the_immediate_receiver() {
    let inferred = "$export\ni #= [in value:[from z]]\n";
    let fixed_text = "$export\ni #String = [in value:[from z]]\n";
    let fixed_ordered = "$export\ni #[I32] = [in value:[from z]]\n";

    let inferred_project = compile_template_fixture(&[
        ("src/@entry.moth", ORDERED_INSERT_ENTRY),
        ("src/lib/@mod.moth", inferred),
    ]);
    let fixed_text_project = compile_template_fixture(&[
        ("src/@entry.moth", "@lib i\n[:ok]\n"),
        ("src/lib/@mod.moth", fixed_text),
    ]);
    assert_ne!(
        interface_fingerprint_content(normal_interface_for(&inferred_project, "lib")),
        interface_fingerprint_content(normal_interface_for(&fixed_text_project, "lib")),
        "the same stand-alone text shape can have different collecting-read roles"
    );
    assert_entry_folded_output(&inferred_project, "result={1}{2}");
    let fixed_project = compile_template_fixture(&[
        ("src/@entry.moth", ORDERED_INSERT_ENTRY),
        ("src/lib/@mod.moth", fixed_ordered),
    ]);
    assert_entry_folded_output(&fixed_project, "result={1}{2}");

    // Both callers supply a valid `z` for the donor, but the immediate receiver is wrong.
    let text_supply = ORDERED_INSERT_ENTRY.replace("[in z, xs]", "[in z:abc]");
    let string_members = ORDERED_INSERT_ENTRY
        .replace("w #[I32]", "w #[String]")
        .replace("result #[I32]", "result #[String]");
    for (entry, donor, expected, found) in [
        (&text_supply, fixed_text, "[I32]", "String"),
        (&string_members, fixed_ordered, "[String]", "I32"),
    ] {
        let reports = compile_template_fixture_reports(&[
            ("src/@entry.moth", entry),
            ("src/lib/@mod.moth", donor),
        ]);
        let (render, error) = assert_stored_insert_mismatch(&reports, expected, found);
        assert_insert_site(
            render,
            error.primary_site(),
            "lib/@mod.moth",
            donor.lines().nth(1).unwrap(),
        );
    }
}

#[test]
fn fixed_text_is_not_one_ordered_string_but_presence_needs_no_stream() {
    let donor = "$export\ni #String = [in value:[from z]]\n";
    for imported in [false, true] {
        let head = if imported {
            "@lib i\n"
        } else {
            "i #String = [in value:[from z]]\n"
        };
        let consumer = format!(
            "{head}w #[String] = [:[from value]]\nresult #[String] = [[w:[i]]:[in z, \"abc\"]]\n"
        );
        let reports = compile_template_fixture_reports(&[
            ("src/@entry.moth", &consumer),
            ("src/lib/@mod.moth", donor),
        ]);
        let (report, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(error.descriptor().code, "MOTH-SYNTAX-0022");
        assert_insert_site(
            DiagnosticRenderContext::for_report(report),
            error.primary_site(),
            if imported {
                "lib/@mod.moth"
            } else {
                "@entry.moth"
            },
            "i #String = [in value:[from z]]",
        );
        let guard = format!(
            "{head}w #[I32] = [:[if from value:[7]]]\nresult #[I32] = [w:[i]]\n[:[loop result |n|:{{[n]}}]]\n"
        );
        let compiled =
            compile_template_fixture(&[("src/@entry.moth", &guard), ("src/lib/@mod.moth", donor)]);
        assert_entry_folded_output(&compiled, "{7}");
    }
}

#[test]
fn inherited_insert_cannot_drop_a_completed_text_default_in_an_ordered_receiver() {
    for head in ["@lib i\n", "i #= [in value:[from z = \"fallback\"]]\n"] {
        let entry = format!("{head}w #[I32] = [:[from value]]\nresult #[I32] = [[w:[i]]:]\n");
        let reports = compile_template_fixture_reports(&[
            ("src/@entry.moth", &entry),
            (
                "src/lib/@mod.moth",
                "$export\ni #= [in value:[from z = \"fallback\"]]\n",
            ),
        ]);
        assert_stored_insert_mismatch(&reports, "[I32]", "String");
        for (supply, expected) in [("[in z, xs]", "result={1}{2}"), ("[in z:]", "result=")] {
            let entry = format!(
                "{head}w #[I32] = [:[from value]]\nxs #[I32] = [1, 2]\nresult #[I32] = [[w:[i]]:{supply}]\n[:result=[loop result |n|:{{[n]}}]]\n"
            );
            let compiled = compile_template_fixture(&[
                ("src/@entry.moth", &entry),
                (
                    "src/lib/@mod.moth",
                    "$export\ni #= [in value:[from z = \"fallback\"]]\n",
                ),
            ]);
            assert_entry_folded_output(&compiled, expected);
        }
    }
}

#[test]
fn slot_loop_insert_checks_the_present_member_without_replaying_absence() {
    for (body, expected) in [
        ("[loop from z [I32?] |item|:[item]]", "{1}{2}"),
        ("[if false:[loop from z [I32?] |item|:[item]]]", ""),
    ] {
        let compiled = compile_template_fixture(&[
            (
                "src/@entry.moth",
                "@lib i\nw #[I32] = [:[from value]]\nxs #[I32?] = [1, none, 2]\nresult #[I32] = [[w:[i]]:[in z, xs]]\n[:result=[loop result |n|:{[n]}]]\n",
            ),
            (
                "src/lib/@mod.moth",
                &format!("$export\ni #= [in value:{body}]\n"),
            ),
        ]);
        assert_entry_folded_output(&compiled, &format!("result={expected}"));
    }
}

#[test]
fn skipped_insert_check_neither_runs_a_call_nor_exposes_its_private_computation() {
    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@lib piece\nwrapper #[I32] = [:[from r]]\nresult #[I32] = [wrapper:[piece]]\n[:result=[loop result |item|:{[item]}]]\n",
        ),
        (
            "src/lib/@mod.moth",
            "Row = (value I32)\nnumber #{ -> I32:\n    assert(false, \"inactive body ran\")\n    return Row(7).value\n}\n$export\npiece #String = [in r:[if false:[number()]][3]]\n",
        ),
    ]);
    assert_entry_folded_output(&compiled, "result={3}");
}

#[test]
fn partial_reexport_replays_fixed_members_and_keeps_the_original_read_site() {
    let facade = "@provider i\nw #= [:<[from value]>]\n$export\npartial #String = [w:[i]]\n";
    let donor = "$export\ni #[I32] = [in value:[from z]]\n";
    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@facade partial\nxs #[I32] = [1, 2]\n[:result={[partial:[in z, xs]]}]\n",
        ),
        ("src/facade/@mod.moth", facade),
        ("src/facade/provider/@mod.moth", donor),
    ]);
    assert_entry_folded_output(&compiled, "result={<12>}");

    let reports = compile_template_fixture_reports(&[
        (
            "src/@entry.moth",
            "@facade partial\n[:result={[partial:[in z:abc]]}]\n",
        ),
        ("src/facade/@mod.moth", facade),
        ("src/facade/provider/@mod.moth", donor),
    ]);
    let (render, error) = assert_stored_insert_mismatch(&reports, "[I32]", "String");
    let declaration = error
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::PreviousDeclaration))
        .expect("partial composition must carry the original slot declaration");
    assert_insert_site(
        render,
        declaration.site,
        "facade/provider/@mod.moth",
        "i #[I32] = [in value:[from z]]",
    );
}

#[test]
fn stored_insert_checks_follow_authored_members_not_loop_trips() {
    use crate::compiler_frontend::ast::templates::tir::insert_checks::TEST_MEMBERS;
    use crate::compiler_frontend::folded_template::InsertCheck;
    use std::sync::atomic::Ordering;

    for (trips, hidden, expected) in [(1, 1, "{0}"), (2, 1, "{0}{1}"), (2, 2, "{0}{1}")] {
        let skipped = "[4]".repeat(hidden);
        let donor = format!(
            "$export\npiece #= [in joint_settlement_probe:[loop 0 to {trips} |n|:[n][if false:{skipped}]]]\n"
        );
        TEST_MEMBERS.store(0, Ordering::Relaxed);
        let compiled = compile_template_fixture(&[
            (
                "src/@entry.moth",
                "@lib piece\nwrapper #[I32] = [:[from joint_settlement_probe]]\nresult #[I32] = [wrapper:[piece]]\n[:[loop result |item|:{[item]}]]\n",
            ),
            ("src/lib/@mod.moth", &donor),
        ]);
        assert_entry_folded_output(&compiled, expected);
        let interface = normal_interface_for(&compiled, "lib");
        let PublicDeclarationSemantics::Constant(constant) = &interface.declarations[0].semantics
        else {
            panic!("expected exported piece")
        };
        let PublicFoldedValue::ConstTemplate { template, .. } = &constant.folded_value else {
            panic!("expected a stored insert")
        };
        // The loop item and each missed operand are distinct authored members.
        assert_eq!(
            template
                .checks
                .iter()
                .filter(|c| matches!(c, InsertCheck::Member { .. }))
                .count(),
            1 + hidden
        );
        assert_eq!(TEST_MEMBERS.load(Ordering::Relaxed), 1 + hidden);
    }

    // Lowering a present read introduces a conditional with a captured
    // expression. It is still the one checked read, not another operand.
    for (supply, expected) in [
        ("[in number, 4]", "result={4}"),
        ("[in number, none]", "result="),
    ] {
        TEST_MEMBERS.store(0, Ordering::Relaxed);
        let compiled = compile_template_fixture(&[
            (
                "src/@entry.moth",
                &format!(
                    "@lib piece\nwrapper #[I32] = [:[from joint_settlement_probe]]\n\
                    result #[I32] = [[wrapper:[piece]]:{supply}]\n\
                    [:result=[loop result |item|:{{[item]}}]]\n"
                ),
            ),
            (
                "src/lib/@mod.moth",
                "$export\npiece #= [in joint_settlement_probe:[from number I32?]]\n",
            ),
        ]);
        assert_entry_folded_output(&compiled, expected);
        assert_eq!(TEST_MEMBERS.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn exported_aliases_share_the_canonical_insert_checks_and_sites() {
    use std::sync::Arc;

    let compiled = successful_compilation_value(compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@lib first, second\n[:ok]\n"),
            (
                "src/lib/@mod.moth",
                "$export\n@source piece as first\n$export\n@source alias as second\n",
            ),
            (
                "src/lib/@package.moth",
                "$export @mirror\n@source piece as support_value\n",
            ),
            (
                "src/lib/source.moth",
                "piece #= [in value:[if false:[1][2][3]]]\nalias #= piece\n",
            ),
        ],
        |limits| limits.max_total_memory_bytes = 4096,
    ));
    let interface = normal_interface_for(&compiled, "lib");
    let [first, second] = interface.declarations.as_slice() else {
        panic!("expected two exported aliases");
    };
    let support = compiled
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artifact| artifact.support_interface.as_ref())
        .expect("support facade");
    let [first, second, shared] = [first, second, &support.declarations[0]].map(|declaration| {
        let PublicDeclarationSemantics::Constant(constant) = &declaration.semantics else {
            panic!("expected an exported constant");
        };
        let PublicFoldedValue::ConstTemplate { template, .. } = &constant.folded_value else {
            panic!("expected a stored insert");
        };
        (&template.checks, &constant.template_sites[0].checks)
    });
    assert_eq!(first.0.len(), 4);
    assert_eq!(first.1.len(), first.0.len());
    for alias in [second, shared] {
        assert!(Arc::ptr_eq(first.0, alias.0));
        assert!(Arc::ptr_eq(first.1, alias.1));
    }
}

#[test]
fn inactive_imported_insert_supplies_presence_without_contributing_members() {
    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@lib piece\n\
             wrapper #[I32] = [:[if from r:[9]][from r = [7]]]\n\
             absent #[I32] = [wrapper:]\n\
             supplied #[I32] = [wrapper:[piece]]\n\
             [:[loop absent |item|:{[item]}]|[loop supplied |item|:{[item]}]]\n",
        ),
        (
            "src/lib/@mod.moth",
            "$export\npiece #= [in r:[if false:[2]]]\n",
        ),
    ]);
    assert_entry_folded_output(&compiled, "{7}|{9}");
}

#[test]
fn deferred_insert_types_must_be_public_but_closed_donor_work_can_stay_private() {
    for declaration in [
        "piece #= [in r:[if false:[Row(7)]]]",
        "piece #= [in r:[loop 0 to 0:[Row(7)]]]",
        "helpers #= (item = [in r:[if false:[Row(7)]]])",
    ] {
        let reports = compile_template_fixture_reports(&[
            ("src/@entry.moth", "@lib\n[:ok]\n"),
            (
                "src/lib/@mod.moth",
                &format!("Row = (value I32)\n$export\n{declaration}\n"),
            ),
        ]);
        assert_eq!(reports.counts().errors, 1);
        let (report, error) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(error.descriptor().code, "MOTH-RULE-0082");
        assert_insert_site(
            DiagnosticRenderContext::for_report(report),
            error.primary_site(),
            "lib/@mod.moth",
            declaration,
        );
    }

    let row_application = "\
wrapper #[Row] = [:[from r]]
result #[Row] = [wrapper:[piece]]
[:result=[loop result |row|:{[row.value]}]]
";
    for (selected, expected) in [("false", "result="), ("true", "result={7}")] {
        let donor = format!(
            "$export\nRow = (value I32)\n$export\npiece #= [in r:[if {selected}:[Row(7)]]]\n"
        );
        let compiled = compile_template_fixture(&[
            (
                "src/@entry.moth",
                &format!("@lib Row, piece\n{row_application}"),
            ),
            ("src/lib/@mod.moth", &donor),
        ]);
        assert_entry_folded_output(&compiled, expected);
    }

    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@lib amount, piece\n\
             wrapper #[I32] = [:[from r]]\n\
             result #[I32] = [wrapper:[piece]]\n\
             [:result={[amount]}/[loop result |item|:{[item]}]]\n",
        ),
        (
            "src/lib/@mod.moth",
            "Row = (value I32)\n\
             number #{-> I32: return Row(7).value}\n\
             $export\namount #I32 = number()\n\
             $export\npiece #= [in r:[if false:[amount]][amount]]\n",
        ),
    ]);
    assert_entry_folded_output(&compiled, "result={7}/{7}");
}

/// WHAT: a private helper inside an exported slot-loop body is part of the published pattern,
///       while moving the wrapper without editing it leaves the interface and output unchanged.
/// WHY:  consumers rebuild only when the provider public-interface fingerprint changes. Folded
///       body text belongs to the contract and declaration sites stay outside it.
#[test]
fn slot_loop_private_body_edits_change_the_interface_and_moves_do_not() {
    let compile = |leading: &str, mark: &str| {
        let child = format!(
            "{leading}mark #String = \"{mark}\"\n$export\ncells #String = [loop from [String] |cell, index|:[mark][index]=[cell];]\n"
        );
        compile_fixture(&[
            ("src/@mod.moth", "$export\nunrelated #= 1\n"),
            ("src/@entry.moth", "@child cells\n[:[cells:[:a][:b]]]\n"),
            ("src/child/@mod.moth", &child),
        ])
    };
    let base = compile("", "-");
    let moved = compile("\n\n", "-");
    let edited = compile("", "+");

    assert_entry_folded_output(&base, "-0=a;-1=b;");
    assert_entry_folded_output(&moved, "-0=a;-1=b;");
    assert_entry_folded_output(&edited, "+0=a;+1=b;");
    let base_interface = interface_fingerprint_content(normal_interface_for(&base, "child"));
    assert_eq!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&moved, "child")),
        "moving a slot-loop wrapper must not change the provider interface"
    );
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&edited, "child")),
        "a private helper folded into a slot-loop body is part of the published template"
    );
}

/// WHAT: changing only which field a published slot loop reads, or only the order of the item
///       type's fields, changes the provider interface and keeps the consumer's output right.
/// WHY:  a published read holds field indices, which are meaningful only beside the type surface
///       published with them.
#[test]
fn donor_slot_loop_field_edits_and_reorders_change_the_interface() {
    let compile = |fields: &str, read: &str| {
        let child = format!(
            "$export\nProduct = ({fields})\n$export\nrows #String = [loop from [Product] |product|:[product.{read}];]\n"
        );
        compile_fixture(&[
            ("src/@mod.moth", "$export\nunrelated #= 1\n"),
            (
                "src/@entry.moth",
                "@child Product, rows\n[:[rows:[Product(name = \"n\", title = \"t\")]]]\n",
            ),
            ("src/child/@mod.moth", &child),
        ])
    };
    let base = compile("name String, title String", "name");
    let reread = compile("name String, title String", "title");
    let reordered = compile("title String, name String", "name");

    assert_entry_folded_output(&base, "n;");
    assert_entry_folded_output(&reread, "t;");
    assert_entry_folded_output(&reordered, "n;");
    let base_interface = interface_fingerprint_content(normal_interface_for(&base, "child"));
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&reread, "child")),
        "the field a slot loop reads is part of the published template"
    );
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&reordered, "child")),
        "field order is part of the published type a field read indexes"
    );
}

/// WHAT: changing only a slot loop's step changes the provider interface and the consumer's
///       output; the same step written another way changes neither.
/// WHY:  only the exact stride is published, so consumers rebuild for it and nothing else.
#[test]
fn donor_slot_loop_step_edits_change_the_interface() {
    let compile = |step: &str| {
        let child = format!(
            "two #I8 = 2\n$export\nrows #String = [loop from [String] by {step} |x|:[x]]\n"
        );
        compile_fixture(&[
            ("src/@mod.moth", "$export\nunrelated #= 1\n"),
            (
                "src/@entry.moth",
                "@child rows\n[:[rows:[\"a\"][\"b\"][\"c\"][\"d\"][\"e\"][\"f\"]]]\n",
            ),
            ("src/child/@mod.moth", &child),
        ])
    };
    let base = compile("2");
    let respelled = compile("two");
    let reversed = compile("-2");

    assert_entry_folded_output(&base, "ace");
    assert_entry_folded_output(&respelled, "ace");
    // A backward stride starts at the last member, so it is not `ace` reversed.
    assert_entry_folded_output(&reversed, "fdb");
    let base_interface = interface_fingerprint_content(normal_interface_for(&base, "child"));
    assert_eq!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&respelled, "child")),
        "an equal step is the same published template however it was written"
    );
    assert_ne!(
        base_interface,
        interface_fingerprint_content(normal_interface_for(&reversed, "child")),
        "the step is part of the published template"
    );
}

/// Changing an exported wrapper's predicate, a resource that it uses or the resource's
/// escape depth changes both the provider's interface and the consumer's folded output.
#[test]
fn donor_predicate_resource_or_escape_depth_edits_change_the_public_interface() {
    use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};

    let compile = |expected: bool, asset: &str, formatter: &str| {
        let child = format!(
            "logo #String = [{formatter}:[@assets/{asset}]]\n\
             $export\nicon #String = [:<[if from on Bool? is {expected}: [logo]]>]\n"
        );
        compile_template_fixture(&[
            ("src/@entry.moth", "@child icon\n[:[icon:[in on, true]]]\n"),
            ("src/child/@mod.moth", &child),
            ("src/child/assets/first.svg", "<svg/>"),
            ("src/child/assets/second.svg", "<svg/>"),
        ])
    };
    let consumed_resources = |compiled: &ProjectFrontendCompilation| {
        let entry = entry_artifact(compiled).module.metadata.entry.as_ref();
        let fragments = &entry
            .expect("the fixture owns an entry root")
            .const_top_level_fragments;
        let mut resources = Vec::new();
        for fragment in fragments {
            let OwnedFoldedString::Pieces(pieces) =
                fragment.value.require_text().expect("textual fragment")
            else {
                continue;
            };
            for piece in pieces {
                if let OwnedFoldedStringPiece::Resource(origin, depth) = piece {
                    resources.push((origin.logical_path().as_str().to_owned(), *depth));
                }
            }
        }
        resources
    };

    let base = compile(true, "first.svg", "");
    let predicate_changed = compile(false, "first.svg", "");
    let resource_changed = compile(true, "second.svg", "");
    let escape_depth_changed = compile(true, "first.svg", "$escape_html");

    let base_resources = consumed_resources(&base);
    assert!(
        matches!(base_resources.as_slice(), [(path, 0)] if path.ends_with("first.svg")),
        "{base_resources:?}"
    );
    assert_entry_folded_output(&predicate_changed, "<>");
    let changed_resources = consumed_resources(&resource_changed);
    assert!(
        matches!(changed_resources.as_slice(), [(path, 0)] if path.ends_with("second.svg")),
        "{changed_resources:?}"
    );

    assert_eq!(
        consumed_resources(&escape_depth_changed),
        vec![(base_resources[0].0.clone(), 1)],
        "escaping the resource does not change its origin"
    );

    let base_interface = interface_fingerprint_content(normal_interface_for(&base, "child"));
    for (changed, what) in [
        (&predicate_changed, "predicate"),
        (&resource_changed, "resource"),
        (&escape_depth_changed, "escape depth"),
    ] {
        assert_ne!(
            base_interface,
            interface_fingerprint_content(normal_interface_for(changed, "child")),
            "changing only the donor's {what} must change the provider interface"
        );
    }
}

/// WHAT: editing the private helper constant selected by `[@settings site_name]` inside a `.mtf`
///       body changes the entry's folded content and nothing else in the public surface.
/// WHY:  qualified references are ordinary declaration dependencies. A private helper value is an
///       implementation fact of its own module, so dependants that folded it must observe the new
///       content, while facades that never selected it keep byte-identical interfaces.
#[test]
fn qualified_private_helper_edit_changes_only_the_dependent_folded_content() {
    let before = compile_template_fixture(&[
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        ("src/@entry.moth", "[: [@intro.mtf::Content] ]\n"),
        ("src/intro.mtf", "[@settings site_name]\n"),
        ("src/settings.moth", "site_name #= \"Moth Site\"\n"),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);
    let after = compile_template_fixture(&[
        ("src/@entry.moth", "[: [@intro.mtf::Content] ]\n"),
        ("src/settings.moth", "site_name #= \"Changed Site\"\n"),
        ("src/intro.mtf", "[@settings site_name]\n"),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
    ]);

    let before_content = entry_folded_fragments(entry_artifact(&before));
    let after_content = entry_folded_fragments(entry_artifact(&after));
    assert!(
        before_content
            .iter()
            .any(|content| content.contains("Moth Site")),
        "the unchanged helper must fold into the dependent template content: {before_content:?}"
    );
    assert!(
        after_content
            .iter()
            .any(|content| content.contains("Changed Site")),
        "editing the private helper must change the dependent folded content: {after_content:?}"
    );
    assert!(
        after_content
            .iter()
            .all(|content| !content.contains("Moth Site")),
        "the previous helper value must not survive in the rebuilt content: {after_content:?}"
    );

    assert_eq!(
        interface_fingerprint_content(normal_interface_for(&before, "other")),
        interface_fingerprint_content(normal_interface_for(&after, "other")),
        "an unrelated module interface must not change when the helper target changes"
    );
    assert_eq!(
        interface_fingerprint_content(
            entry_artifact(&before)
                .normal_interface
                .as_ref()
                .expect("the fixture publishes its root facade")
        ),
        interface_fingerprint_content(
            entry_artifact(&after)
                .normal_interface
                .as_ref()
                .expect("the fixture publishes its root facade")
        ),
        "the root facade exports no selected fact and must keep its fingerprint"
    );
}

/// Compiler-owned `.mtf` support includes file values under a builder that selects no optional
/// source kinds. Check both a nested `.mtf` reference and a bare `@core/html` prelude name.
#[test]
fn compiler_supported_mtf_file_value_retains_nested_content_and_prelude() {
    let compiled = compile_fixture(&[
        (
            "src/@entry.moth",
            "@content file_value\n[: [file_value] ]\n",
        ),
        (
            "src/content/@mod.moth",
            "$export\nfile_value #= @intro.mtf::Content\n",
        ),
        (
            "src/content/intro.mtf",
            "intro body [$md: [p, $md: nested [@nested.mtf::Content] ] ]\n",
        ),
        ("src/content/nested.mtf", "nested body\n"),
    ]);

    let interface = normal_interface_for(&compiled, "content");
    let file_value = exported_constant_text(interface, "file_value");
    assert_eq!(
        file_value, "<p>intro body <p style=\"\"><p> nested <p>nested body</p> </p></p> </p>",
        "the folded content must retain the outer body, the nested template body and `@core/html` markup"
    );
}

/// WHAT: editing an exported constant selected cross-module changes the consumer's folded
///       implementation fact and the provider interface, while unrelated interfaces stay equal.
/// WHY:  a qualified reference must invalidate the consumer that folded the provider constant and
///       the provider's public constant fact, but no module outside that dependency edge. A stale
///       or over-broad fingerprint comparison would either miss the edit or invalidate everything.
#[test]
fn qualified_cross_module_constant_edit_changes_the_consumer_and_provider_only() {
    let before = compile_template_fixture(&[
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        (
            "src/@entry.moth",
            "message #= @child label\n[: [message] ]\n",
        ),
        ("src/child/@mod.moth", "$export\nlabel #= \"one\"\n"),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);
    let after = compile_template_fixture(&[
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        (
            "src/@entry.moth",
            "message #= @child label\n[: [message] ]\n",
        ),
        ("src/child/@mod.moth", "$export\nlabel #= \"two\"\n"),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);

    let before_content = entry_folded_fragments(entry_artifact(&before));
    let after_content = entry_folded_fragments(entry_artifact(&after));
    assert!(
        before_content.iter().any(|content| content.contains("one")),
        "the consumer folds the current exported constant: {before_content:?}"
    );
    assert!(
        after_content.iter().any(|content| content.contains("two")),
        "the consumer must fold the edited exported constant: {after_content:?}"
    );
    assert!(
        after_content.iter().all(|content| !content.contains("one")),
        "the edited constant must not leave the old consumer implementation fact: {after_content:?}"
    );

    assert_ne!(
        interface_fingerprint_content(normal_interface_for(&before, "child")),
        interface_fingerprint_content(normal_interface_for(&after, "child")),
        "the provider's exported constant value is a public interface fact"
    );
    assert_eq!(
        interface_fingerprint_content(
            entry_artifact(&before)
                .normal_interface
                .as_ref()
                .expect("the fixture publishes its root facade")
        ),
        interface_fingerprint_content(
            entry_artifact(&after)
                .normal_interface
                .as_ref()
                .expect("the fixture publishes its root facade")
        ),
        "the root facade is outside the dependency edge and must stay equal"
    );
    assert_eq!(
        interface_fingerprint_content(normal_interface_for(&before, "other")),
        interface_fingerprint_content(normal_interface_for(&after, "other")),
        "an unrelated module interface must stay equal"
    );
}

/// WHAT: editing an exported const function's private body changes the consumer's folded result
///       while the provider's public callable signature stays fixed.
/// WHY:  a consumer that folded a cross-module const call must re-run the provider closure on the
///       next compilation. The dependency edge is the exported const declaration, not only its
///       parameter and return types.
#[test]
fn const_function_private_body_edit_changes_consumer_folded_content() {
    let entry = "@child answer\nresult #I32 = answer(1)\n[: [result] ]\n";
    let before_provider = "$export\nanswer #{value I32  -> I32:\n    return plus(value)\n}\n\nplus #{value I32  -> I32:\n    return value * 2 + private_increment\n}\n\nprivate_increment #I32 = 1\n";
    let after_provider = "$export\nanswer #{value I32  -> I32:\n    return plus(value) + 10\n}\n\nplus #{value I32  -> I32:\n    return value * 2 + private_increment\n}\n\nprivate_increment #I32 = 1\n";

    let before = compile_template_fixture(&[
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        ("src/@entry.moth", entry),
        ("src/child/@mod.moth", before_provider),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);
    let after = compile_template_fixture(&[
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        ("src/@entry.moth", entry),
        ("src/child/@mod.moth", after_provider),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);

    assert_entry_folded_output(&before, " 3 ");
    assert_entry_folded_output(&after, " 13 ");
    assert_eq!(
        interface_fingerprint_content(normal_interface_for(&before, "other")),
        interface_fingerprint_content(normal_interface_for(&after, "other")),
        "an unrelated module interface must stay equal"
    );
}

#[test]
fn imported_generic_inferred_text_local_uses_donor_token_spellings() {
    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@child greeting\nshown = greeting(42)\n$runtime\n[:[shown]]\n",
        ),
        (
            "src/child/@mod.moth",
            "T = {}\n$export\ngreeting {unused T -> String:\n    label = [:Hello]\n    return label\n}\n",
        ),
    ]);
    assert_eq!(entry_runtime_fragment_pushes(entry_artifact(&compiled)), 1);
}

#[test]
fn imported_insert_operand_locations_do_not_change_generic_spread_roles() {
    const ENTRY: &str = "\
@lib piece

T = {}
wrapper #[1 I32] = [:[from value]]

collect {
    xs [2 I32], unused T -> String
:
    prefix [1 I32] = [wrapper:[piece]]
    result [3 I32] = [..prefix, ..xs]
    return [:result=[loop result |item|:{[item]}]]
}

shown = collect([22, 33], true)
$runtime
[:[shown]]
";
    const DONOR: &str = "$export\npiece #[I32] = [in value:[11]]\n";

    // The donor's scalar token and the consumer's spread marker both occupy two bytes.
    // Align the local spans first, then move only the donor to break the collision.
    let spread_start = ENTRY.find("..xs").expect("the generic has a spread marker");
    let operand_start = DONOR.find("11").expect("the donor has a scalar operand");
    let padding_comment = "-".repeat(spread_start - operand_start - 1);
    for relocation in ["", "\n"] {
        let donor = format!("{relocation}{padding_comment}\n{DONOR}");
        let compiled =
            compile_template_fixture(&[("src/@entry.moth", ENTRY), ("src/lib/@mod.moth", &donor)]);
        let module = &entry_artifact(&compiled).module;
        let start = module
            .executable
            .hir
            .start_function
            .expect("entry function");
        let reachable =
            collect_reachability_from_function_link_facts(&module.link_facts.functions, &[start])
                .expect("entry must have complete link facts");
        assert!(
            reachable
                .reachable_generated_functions
                .iter()
                .any(|identity| identity.declaration().defining_name() == "collect"),
            "the ordinary call must instantiate the generic"
        );
    }
}

#[test]
fn eager_ordered_splices_charge_the_cumulative_const_memory_ceiling() {
    let source = format!(
        "row #[I32] = [{}]\nitems #[I32] = [:{}]\n",
        ["1"; 450].join(", "),
        "[row]".repeat(750),
    );
    let result = compile_ordered_members_with_memory_limits(&source);
    assert_ordered_const_memory_exhaustion(result, "1 MiB");
}

#[test]
fn published_ordered_members_share_the_module_memory_ceiling() {
    let mut source = format!("row #[I32] = [{}]\n", ["1"; 450].join(", "));
    let members = "[row]".repeat(500);
    for index in 0..10 {
        use std::fmt::Write;
        writeln!(source, "items_{index} #[I32] = [:{members}]").unwrap();
    }
    assert_ordered_const_memory_exhaustion(
        compile_ordered_members_with_memory_limits(&source),
        "8 MiB",
    );
}

#[test]
fn eager_ordered_fresh_rows_exhaust_attempt_memory_before_publication() {
    let entries = ["i"; 16].join(", ");
    let compile = |iterations| {
        let source = format!("rows #[[I32]] = [loop 0 to {iterations} |i|:[[{entries}]]]\n");
        compile_with_ordered_limits(&[("src/@entry.moth", &source)], |limits| {
            limits.max_attempt_memory_bytes = 4 << 10;
        })
    };
    successful_compilation_value(compile(1));
    assert_ordered_const_memory_exhaustion(compile(80), "0 MiB");
}

#[test]
fn eager_ordered_fresh_rows_retain_contributions_against_the_module_memory_limit() {
    use std::fmt::Write;
    let row = format!("[loop 0 to 8 |i|:[[{}]]]", ["i"; 16].join(", "));
    let compile = |source: &str| {
        compile_with_ordered_limits(&[("src/@entry.moth", source)], |limits| {
            limits.max_total_memory_bytes = 16 << 10;
        })
    };
    successful_compilation_value(compile(&format!("rows #[[I32]] = {row}\n")));
    let mut source = String::new();
    for index in 0..32 {
        writeln!(source, "rows_{index} #[[I32]] = {row}").unwrap();
    }
    assert_ordered_const_memory_exhaustion(compile(&source), "0 MiB");
}

#[test]
fn eager_ordered_fresh_row_ingestion_charges_work_per_member() {
    let source = format!("rows #[[I32]] = [:[[{}]]]\n", ["1"; 16].join(", "));
    let result = compile_with_ordered_limits(&[("src/@entry.moth", &source)], |limits| {
        limits.max_attempt_steps = 10;
    });
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("fresh row must exhaust its const work limit");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_work_limit") && line.contains("10 steps")),
        "{diagnostics:?}"
    );
}

#[test]
fn eager_ordered_promotion_does_not_charge_untouched_destination_spare() {
    let padding = ["7"; 260].join(", ");
    for construction in ["[padding, [1, 2]]", "[padding:[[1, 2]]]"] {
        let source = format!("padding #[I32] = [{padding}]\nrows #[[I32]] = {construction}\n");
        successful_compilation_value(compile_with_ordered_limits(
            &[("src/@entry.moth", &source)],
            |limits| limits.max_attempt_memory_bytes = 4 << 10,
        ));
    }
}

#[test]
fn eager_ordered_inline_splice_does_not_retain_the_temporary_source() {
    let row = ["0"; 24].join(", ");
    let ordinary = format!("[{}]", ["0"; 24 * 64].join(", "));
    let inline = format!("[loop 0 to 64 |i|:[[{row}]]]");
    let named = "[loop 0 to 64 |i|:[zeros]]";
    for construction in [&*ordinary, &*inline, named] {
        let source = format!("zeros #[I32] = [{row}]\nitems #[I32] = {construction}\n");
        successful_compilation_value(compile_with_ordered_limits(
            &[("src/@entry.moth", &source)],
            |limits| limits.max_attempt_memory_bytes = 12 << 10,
        ));
    }
}

#[test]
fn eager_ordered_numeric_aggregate_fits_the_ordinary_work_limit() {
    for (receiver, construction) in [
        ("[I32]", "[a, b]"),
        ("[I32]", "[: [[a, b]]]"),
        ("[[I32]]", "[[a, b]]"),
        ("[[I32]]", "[: [[a, b]]]"),
    ] {
        let source = format!("a #I32 = 4\nb #I32 = 5\nrows #{receiver} = {construction}\n");
        successful_compilation_value(compile_with_ordered_limits(
            &[("src/@entry.moth", &source)],
            |limits| limits.max_attempt_steps = 13,
        ));
    }
}

#[test]
fn eager_ordered_members_charge_geometric_capacity_before_growth() {
    let row = ["1"; 257].join(", ");
    let compile = |iterations| {
        let source =
            format!("row #[I32] = [{row}]\nitems #[I32] = [loop 0 to {iterations} |i|:[row]]\n");
        compile_with_ordered_limits(&[("src/@entry.moth", &source)], |limits| {
            limits.max_attempt_memory_bytes = 24 << 10;
        })
    };
    successful_compilation_value(compile(16));
    assert_ordered_const_memory_exhaustion(compile(17), "0 MiB");
}

#[test]
fn published_ordered_members_keep_the_charge_for_spare_capacity() {
    let row = ["1"; 257].join(", ");
    let loop_value = "[loop 0 to 17 |i|:[row]]";
    let one = format!("row #[I32] = [{row}]\nfirst #[I32] = {loop_value}\n");
    let two = format!("{one}second #[I32] = {loop_value}\n");
    let compile = |source: &str| {
        compile_with_ordered_limits(&[("src/@entry.moth", source)], |limits| {
            limits.max_total_memory_bytes = 56 << 10;
        })
    };
    successful_compilation_value(compile(&one));
    assert_ordered_const_memory_exhaustion(compile(&two), "0 MiB");
}

#[test]
fn eager_ordered_text_children_charge_their_published_rows() {
    let compile = |iterations| {
        let source = format!("items #[String] = [loop 0 to {iterations} |x|:[[:[x]]]]\n");
        compile_with_ordered_limits(&[("src/@entry.moth", &source)], |limits| {
            limits.max_attempt_memory_bytes = 4 << 10;
        })
    };
    successful_compilation_value(compile(1));
    assert_ordered_const_memory_exhaustion(compile(256), "0 MiB");
}

#[test]
fn even_an_empty_ordered_result_charges_its_published_row() {
    use crate::compiler_frontend::ast::const_values::store::ConstValue;

    let source = "items #[I32] = [if false:[1]]\n";
    let result = compile_with_ordered_limits(&[("src/@entry.moth", source)], |limits| {
        limits.max_attempt_memory_bytes = std::mem::size_of::<ConstValue>() - 1;
    });
    assert_ordered_const_memory_exhaustion(result, "0 MiB");
}

#[test]
fn eager_ordered_loop_fits_without_a_second_membership_buffer() {
    let source = format!(
        "row #[I32] = [{}]\n$export\nitems #[I32] = [loop 0 to 350 |i|:[row]]\n$export\nmarker #I32 = 1\n",
        ["1"; 450].join(", "),
    );
    let compiled = successful_compilation_value(compile_with_ordered_memory_limits(&[
        ("src/@entry.moth", "@data marker\n"),
        ("src/data/@mod.moth", &source),
    ]));
    let provider = normal_interface_for(&compiled, "data");
    let PublicDeclarationSemantics::Constant(constant) = &provider.declarations.iter().find(|declaration| {
        matches!(&declaration.origin, OriginDeclarationId::Constant(origin) if origin.defining_name() == "items")
    }).expect("ordered collection export").semantics else {
        panic!("expected a constant export");
    };
    let PublicFoldedValue::Collection(items) = &constant.folded_value else {
        panic!("expected folded collection membership");
    };
    assert_eq!(items.len(), 157_500);
}

#[test]
fn imported_ordered_members_charge_the_consumer_attempt() {
    let compile = |iterations, import| {
        let source = format!(
            "row #[I32] = [1, 2, 3, 4]\n$export\nitems #[I32] = [loop 0 to {iterations} |i|:[row]]\n$export\nmarker #I32 = 1\n"
        );
        compile_with_ordered_limits(
            &[("src/@entry.moth", import), ("src/data/@mod.moth", &source)],
            |limits| limits.max_attempt_memory_bytes = 16 << 10,
        )
    };
    successful_compilation_value(compile(4, "@data items\n"));
    successful_compilation_value(compile(64, "@data marker\n"));
    let result = compile(64, "@data items\n");
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("imported constant must exhaust the consumer budget in the diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb")
                && line.contains("@entry.moth|1:")
                && line.contains("Compile-time evaluation exhausted")
                && !line.contains("Const function execution")),
        "the consumer import owns the budget refusal: {diagnostics:?}"
    );

    let source = "row #[I32] = [1, 2, 3, 4]\n$export\nitems #[I32] = [loop 0 to 64 |i|:[row]]\n";
    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@relay items\n"),
            ("src/relay/@mod.moth", "$export\n@data items\n"),
            ("src/relay/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("re-export projection must preserve the budget diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb")
                && line.contains("relay/@mod.moth|2:")),
        "the re-exporting consumer owns the refusal: {diagnostics:?}"
    );

    let result = compile_with_ordered_limits(
        &[
            (
                "src/@entry.moth",
                "@data as data\ncount = data.items.length()\n",
            ),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("namespace projection must preserve the budget diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|1:")),
        "the namespace import owns the refusal: {diagnostics:?}"
    );

    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "value #= @data items\n"),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("qualified projection must preserve the budget diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|1:")),
        "the qualified reference owns the refusal: {diagnostics:?}"
    );
}

#[test]
fn shared_const_helpers_use_the_same_variant_default() {
    let provider = "row #[I32] = [1, 2, 3, 4]\n\
         Choice = (:Ready = (values [I32] = [loop 0 to 64 |i|:[row]]),)\n\
         first #{ -> I32:\n    value = Choice::Ready()\n    if value {\n        case Ready |values|: return values.length()\n    }\n}\n\
         second #{ -> I32:\n    value = Choice::Ready()\n    if value {\n        case Ready |values|: return values.length()\n    }\n}\n\
         $export\nanswer #{ -> I32:\n    return first() + second()\n}\n";
    let compiled = successful_compilation_value(compile_with_ordered_memory_limits(&[
        (
            "src/@entry.moth",
            "@data answer\nresult #= answer()\n[:[result]]\n",
        ),
        ("src/data/@mod.moth", provider),
    ]));
    assert_entry_folded_output(&compiled, "512");
}

#[test]
fn imported_const_closure_budget_refusal_points_to_consumer_import() {
    let source = "row #[I32] = [1, 2, 3, 4]\nitems #[I32] = [loop 0 to 64 |i|:[row]]\n$export\ncount #{ -> I32:\n    return items.length()\n}\n";
    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@data count\n"),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("imported const closure must preserve the budget diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|1:")),
        "the const-function import owns the closure refusal: {diagnostics:?}"
    );
}

#[test]
fn imported_const_receiver_budget_refusal_points_to_type_import() {
    let source = "row #[I32] = [1, 2, 3, 4]\nitems #[I32] = [loop 0 to 64 |i|:[row]]\n$export\nParcel = (size I32)\nread #{this Parcel -> I32:\n    return items.length()\n}\n\n$export\nParcel.read\n";
    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@data Parcel\n"),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("imported const receiver closure must preserve the budget diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|1:")),
        "the receiver's type import owns the closure refusal: {diagnostics:?}"
    );
}

#[test]
fn imported_nested_default_budget_refusal_points_to_consumer_import() {
    let source = "row #[I32] = [1, 2, 3, 4]\n$export\nInner = (values [I32] = [loop 0 to 64 |i|:[row]])\n$export\nOuter = (inner Inner)\n";
    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@data Outer\n"),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("imported nested default must exhaust the consumer budget in the diagnostic lane");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|1:")),
        "the import that reaches the nested default owns the refusal: {diagnostics:?}"
    );
}

#[test]
fn retained_trait_default_budget_refusal_points_to_its_provider() {
    let source = "row #[I32] = [1, 2, 3, 4]\n$export\nHeavy = (values [I32] = [loop 0 to 64 |i|:[row]])\n\
                  $export\nREAD_HEAVY = { read {This -> Heavy} }\n$export\nmarker #I32 = 1\n";
    let result = compile_with_ordered_limits(
        &[
            ("src/@entry.moth", "@small Small\n@data marker\n"),
            ("src/small/@mod.moth", "$export\nSmall = ()\n"),
            ("src/data/@mod.moth", source),
        ],
        |limits| limits.max_attempt_memory_bytes = 16 << 10,
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("a retained trait result must project the default in the consumer");
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains("@entry.moth|2:")),
        "{diagnostics:?}"
    );
}

#[test]
fn unrelated_structural_evidence_does_not_charge_the_consumer_of_an_identity_template() {
    let source = r"row #[I32] = [1, 2, 3, 4]

$export
Heavy = (values [I32] = [loop 0 to 64 |i|:[row]])

$export
STORED = {
    values [I32],
}

Stored = STORED
Inspection of Stored = (subject Stored)
Item = {}

$export
identity {
    value Item -> Item
:
    return value
}
";
    let entry = "@data identity\nresult = identity(19)\n$runtime\n[:[result]]\n";
    for unrelated in [
        "Unused as Inspection of Heavy\n",
        "UNUSED = { sample Heavy, }\n",
        r"Ticket = {}
inspect_heavy {
    ticket Ticket -> Ticket
:
    sample Inspection of Heavy = Inspection(Heavy([]))
    return ticket
}
",
    ] {
        let provider = format!("{source}\n{unrelated}");
        let compiled = successful_compilation_value(compile_with_ordered_limits(
            &[
                ("src/@entry.moth", entry),
                ("src/data/@mod.moth", &provider),
            ],
            |limits| limits.max_attempt_memory_bytes = 16 << 10,
        ));
        assert!(
            compiled.project.generated.sidecars().any(|sidecar| sidecar
                .identity
                .declaration()
                .defining_name()
                == "identity"),
            "the consumer must actually instantiate the identity template"
        );
    }
}

fn compile_ordered_members_with_memory_limits(
    source: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_with_ordered_memory_limits(&[("src/@entry.moth", source)])
}

fn compile_with_ordered_memory_limits(
    files: &[(&str, &str)],
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_with_ordered_limits(files, |limits| {
        limits.max_attempt_memory_bytes = 1 << 20;
        limits.max_total_memory_bytes = 8 << 20;
    })
}

fn compile_with_ordered_limits(
    files: &[(&str, &str)],
    configure: impl FnOnce(&mut crate::compiler_frontend::module_compilation::ConstExecutionLimits),
) -> CompilationResult<ProjectFrontendCompilation> {
    let directory = write_project_fixture(files);
    let mut config = Config::new(directory.path().to_path_buf());
    configure(&mut config.const_execution_limits);
    let mut frontend_surface = HtmlProjectBuilder::new().frontend_surface();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut frontend_surface,
        &mut warning_owner,
    )
}

fn assert_ordered_const_memory_exhaustion(
    result: CompilationResult<ProjectFrontendCompilation>,
    limit: &str,
) {
    let reports = match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("ordered construction exceeded its budget but compiled")
        }
        Err(error) => panic!("ordered construction reported an infrastructure error: {error:?}"),
    };
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("const_memory_limit_mb") && line.contains(limit)),
        "{diagnostics:?}"
    );
}

#[test]
fn live_ordered_head_reads_an_imported_module_constant() {
    let entry = "@child row\nobserve #{ -> I32:\n    rows [[I32]] = [row:[[0]]]\n    first = rows.get(0) catch { then [0] }\n    return rows.length() * 10 + first.length()\n}\nresult #I32 = observe()\n[:[result]]\n";
    let compiled = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        ("src/child/@mod.moth", "$export\nrow #[I32] = [1, 2]\n"),
    ]);
    assert_entry_folded_output(&compiled, "22");
}

#[test]
fn exported_ordered_asset_collection_keeps_member_origins_across_modules() {
    use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};

    let provider = (
        "src/child/@mod.moth",
        "$export\nlabels #[String] = [:[@assets/first.svg][@assets/second.svg]]\n",
    );
    let first = (
        "src/child/assets/first.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    let second = (
        "src/child/assets/second.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    let entry = "@child labels\nlength #{r [String] -> I32: return r.length() }\ncount #I32 = length(labels)\n[:[count]]\n";
    let compiled = compile_template_fixture(&[("src/@entry.moth", entry), provider, first, second]);
    assert_entry_folded_output(&compiled, "2");
    let constant = normal_interface_for(&compiled, "child")
        .declarations
        .iter()
        .find_map(
            |declaration| match (&declaration.origin, &declaration.semantics) {
                (
                    OriginDeclarationId::Constant(origin),
                    PublicDeclarationSemantics::Constant(constant),
                ) if origin.defining_name() == "labels" => Some(constant),
                _ => None,
            },
        )
        .expect("provider must publish labels");
    let PublicFoldedValue::Collection(items) = &constant.folded_value else {
        panic!("labels must publish ordinary folded membership");
    };
    let [first_value, second_value] = items.as_slice() else {
        panic!("expected both assets")
    };
    let assets = [first_value, second_value].map(|value| {
        let PublicFoldedValue::String(OwnedFoldedString::Pieces(pieces)) = value else {
            panic!("resource membership must not publish as a template or plain text");
        };
        let [OwnedFoldedStringPiece::Resource(origin, 0)] = pieces.as_slice() else {
            panic!("each string must retain exactly one resource origin");
        };
        origin
    });
    assert_ne!(assets[0], assets[1]);

    let entry = "\
@child labels
read #{r [String] -> Bool:
    item = r.get(0) catch { then \"fallback\" }
    return item is \"fallback\"
}
flag #Bool = read(labels)
[:[flag]]
";
    let reports =
        compile_template_fixture_reports(&[("src/@entry.moth", entry), provider, first, second]);
    let diagnostics = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("MOTH-RULE-0053") && line.contains("no final text")),
        "{diagnostics:?}"
    );
}

#[test]
fn formatted_string_operand_preserves_canonical_public_insert_value() {
    use crate::compiler_frontend::folded_template::TemplateOutput;
    use crate::compiler_frontend::folded_value::{
        OwnedFoldedString, PublicConstTemplate, PublicConstTemplateKind, PublicConstTemplatePiece,
        PublicTemplateSlotKey,
    };

    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@child fill\nwrap #String = [:[from key]]\n[wrap:[fill]]\n",
        ),
        (
            "src/child/@mod.moth",
            "$export\nfill #String = [in key, $md:[\"**word**\"]]\n",
        ),
    ]);
    let interface = normal_interface_for(&compiled, "child");
    let value = interface
        .declarations
        .iter()
        .find_map(
            |declaration| match (&declaration.origin, &declaration.semantics) {
                (
                    OriginDeclarationId::Constant(origin),
                    PublicDeclarationSemantics::Constant(constant),
                ) if origin.defining_name() == "fill" => Some(&constant.folded_value),
                _ => None,
            },
        )
        .expect("provider publishes the insert");
    let text = |value: &str| PublicConstTemplatePiece::Text(OwnedFoldedString::Text(value.into()));
    assert_eq!(
        value,
        &PublicFoldedValue::ConstTemplate {
            template: Box::new(PublicConstTemplate {
                kind: PublicConstTemplateKind::SlotInsert(PublicTemplateSlotKey::Named(
                    "key".into()
                )),
                output: TemplateOutput::Text,
                receivers: Vec::new(),
                declarations: Vec::new(),
                checks: Default::default(),
                pieces: vec![
                    text("<p>"),
                    PublicConstTemplatePiece::InsertChild {
                        body: vec![text("**word**")],
                    },
                    text("</p>"),
                ],
                formatted_insert: true,
                folded_provenance: Default::default(),
            }),
            folded: None,
        }
    );
}

#[test]
fn exported_text_keeps_nested_composition_from_record_projected_insert() {
    let compiled = compile_template_fixture(&[
        ("src/@entry.moth", "@child out\n[:[out]]\n"),
        (
            "src/child/@mod.moth",
            "piece #String = [in key, $md:[\"{\"][:x][\"}\"]]\n\
         fills #= (piece = piece)\n\
         wrap #String = [:[from key]]\n\
         $export\nout #String = [wrap:[fills.piece]]\n",
        ),
    ]);
    let interface = normal_interface_for(&compiled, "child");
    assert_eq!(exported_constant_text(interface, "out"), "<p>{x}</p>");
}

#[test]
fn anchored_template_runs_ignore_redundant_empty_text_in_public_identity() {
    use crate::compiler_frontend::folded_value::{
        OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplatePiece,
    };

    let compiled = compile_template_fixture(&[
        (
            "src/@entry.moth",
            "@child bare, padded\n[:[bare:][padded:]]\n",
        ),
        (
            "src/child/@mod.moth",
            "$export\nbare #String = [:[if from icon:[@/][@anchor.svg]]]\n\
             $export\npadded #String = [:[if from icon:[\"\"][@/][@anchor.svg][\"\"]]]\n",
        ),
        (
            "src/child/anchor.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        ),
    ]);
    let interface = normal_interface_for(&compiled, "child");
    let [bare, padded] = ["bare", "padded"].map(|name| {
        interface
            .declarations
            .iter()
            .find_map(
                |declaration| match (&declaration.origin, &declaration.semantics) {
                    (
                        OriginDeclarationId::Constant(origin),
                        PublicDeclarationSemantics::Constant(constant),
                    ) if origin.defining_name() == name => {
                        let PublicFoldedValue::ConstTemplate { template, .. } =
                            &constant.folded_value
                        else {
                            panic!("{name} must publish an open wrapper");
                        };
                        Some(template)
                    }
                    _ => None,
                },
            )
            .expect("the provider must publish both wrappers")
    });

    assert_eq!(
        bare, padded,
        "redundant empty pieces must not change the public contract"
    );
    let [PublicConstTemplatePiece::SuppliedGuard { body, .. }] = bare.pieces.as_slice() else {
        panic!("the wrapper must keep its unresolved guard");
    };
    let [PublicConstTemplatePiece::Text(OwnedFoldedString::Pieces(pieces))] = body.as_slice()
    else {
        panic!("the guard must retain a single structural run");
    };
    assert!(matches!(
        pieces.as_slice(),
        [
            OwnedFoldedStringPiece::SiteRoot(0),
            OwnedFoldedStringPiece::Resource(_, 0)
        ]
    ));
}

/// WHAT: editing only a private const helper body reachable from an exported const function
///       changes the consumer's folded result while the exported body and private constant stay
///       fixed.
/// WHY:  the private helper is part of the consumer dependency closure. A regression that only
///       invalidates direct provider bodies would leave the stale folded result in place.
#[test]
fn const_function_private_helper_body_edit_changes_consumer_folded_content() {
    let entry = "@child answer\nresult #I32 = answer(1)\n[: [result] ]\n";
    let provider = |helper_body: &str| {
        format!(
            "$export\nanswer #{{value I32  -> I32:\n    return plus(value)\n}}\n\nplus #{{value I32  -> I32:\n    {helper_body}\n}}\n\nprivate_increment #I32 = 1\n"
        )
    };
    let before = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        (
            "src/child/@mod.moth",
            &provider("return value * 2 + private_increment"),
        ),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);
    let after = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        (
            "src/child/@mod.moth",
            &provider("return value * 3 + private_increment"),
        ),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);

    assert_entry_folded_output(&before, " 3 ");
    assert_entry_folded_output(&after, " 4 ");
}

/// WHAT: editing only a private constant reachable from an exported const body changes the
///       consumer's folded result while the provider's public callable signature stays fixed.
/// WHY:  the transitive private constant is part of the consumer dependency edge even though it is
///       not importable. A stale consumer result would prove the edge stops at the exported body.
#[test]
fn const_function_private_constant_edit_changes_consumer_folded_content() {
    let entry = "@child answer\nresult #I32 = answer(1)\n[: [result] ]\n";
    let provider = |increment: &str| {
        format!(
            "$export\nanswer #{{value I32  -> I32:\n    return plus(value)\n}}\n\nplus #{{value I32  -> I32:\n    return value * 2 + private_increment\n}}\n\nprivate_increment #I32 = {increment}\n"
        )
    };
    let before = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        ("src/child/@mod.moth", &provider("1")),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);
    let after = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        ("src/child/@mod.moth", &provider("9")),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ]);

    assert_entry_folded_output(&before, " 3 ");
    assert_entry_folded_output(&after, " 11 ");
    assert_eq!(
        interface_fingerprint_content(normal_interface_for(&before, "other")),
        interface_fingerprint_content(normal_interface_for(&after, "other")),
        "an unrelated module interface must stay equal"
    );
}

/// WHAT: importing an exported const function does not make its retained private helper
///       importable as ordinary source.
/// WHY:  the executable closure carries the helper for execution, but publication must not widen
///       the provider's source visibility. A successful import would expose provider internals.
#[test]
fn private_const_helper_closure_is_not_an_importable_declaration() {
    let reports = compile_template_fixture_reports(&[
        (
            "src/@entry.moth",
            "@helper private_double\nresult #I32 = private_double(2)\n[: [result] ]\n",
        ),
        ("src/helper/@mod.moth", "$export\n@internal public_double\n"),
        (
            "src/helper/internal.moth",
            "private_double #{value I32  -> I32:\n    return value * 2\n}\n\npublic_double #{value I32  -> I32:\n    return private_double(value) + 1\n}\n",
        ),
    ]);

    assert!(
        reports.counts().errors > 0,
        "a private helper must not be importable through its provider module"
    );
    let rendered = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        rendered.iter().any(|line| line.contains("private_double")),
        "the visibility diagnostic must name the rejected private helper: {rendered:?}"
    );
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .all(|(_, view)| view.descriptor().code.starts_with("MOTH-")),
        "the rejected private import must stay in the user-diagnostic lane"
    );
}

/// WHAT: two local aliases of the same imported const function prepare one provider body.
/// WHY:  materialisation is keyed by provider identity, so repeated imports and repeated calls must
///       not reparse the provider body or duplicate its declaration. Preparation is observed per
///       registered row, so a row outside the imported closure stays visible as absent, and the
///       exact folded output rejects an alias that folds the wrong value or shares an output slot.
#[test]
fn repeated_import_aliases_install_one_provider_const_closure() {
    let entry = "@helper phase5_provider_reuse_marker\n@helper phase5_provider_reuse_marker as phase5_alias\n\nfirst #I32 = phase5_provider_reuse_marker(20)\nsecond #I32 = phase5_alias(2)\n\n[: first=[first] second=[second] ]\n";
    let provider_module = "$export\n@internal phase5_provider_reuse_marker\n@internal phase5_unused_provider_marker\n";
    let provider_body = "private_increment #I32 = 1\n\nphase5_provider_reuse_marker #{value I32  -> I32:\n    return value + private_increment\n}\n\nphase5_unused_provider_marker #{value I32  -> I32:\n    return value * 99\n}\n";

    let compiled = compile_template_fixture(&[
        ("src/@entry.moth", entry),
        ("src/helper/@mod.moth", provider_module),
        ("src/helper/internal.moth", provider_body),
    ]);

    assert_entry_folded_output(&compiled, " first=21 second=3 ");
    assert_eq!(
        reuse_probe::preparations("phase5_provider_reuse_marker"),
        1,
        "one provider origin must prepare its body exactly once"
    );
    assert_eq!(
        reuse_probe::preparations("phase5_unused_provider_marker"),
        0,
        "an unrelated internal provider body must stay outside the imported closure"
    );
    assert_eq!(
        reuse_probe::rebases("phase5_provider_reuse_marker"),
        1,
        "the second import alias must reuse the completed origin before context rebase"
    );
    assert_eq!(
        reuse_probe::selected_rows("phase5_provider_reuse_marker"),
        1,
        "one cold origin materialisation must select only the reachable entry row"
    );
}

/// WHAT: two compilations of the same qualified-reference project produce identical module
///       identities, facade interfaces and folded content, including when fixture files are
///       created in reverse order.
/// WHY:  Stage 0 provider preparation and Stage 3 declaration ordering must not depend on filesystem
///       enumeration or source registration order. Visible drift would make rebuilds and artifact
///       caches unstable even though the authored project is identical.
#[test]
fn qualified_reference_builds_are_deterministic_across_source_creation_order() {
    let files = [
        ("src/@mod.moth", "$export\nunrelated #= 1\n"),
        ("src/@entry.moth", "page #= @child intro\n[: [page] ]\n"),
        (
            "src/child/@mod.moth",
            "$export\nintro #= @intro.mtf::Content\n",
        ),
        ("src/child/intro.mtf", "[@settings site_name]\n"),
        ("src/child/settings.moth", "site_name #= \"stable\"\n"),
        ("src/other/@mod.moth", "$export\nstable #= 1\n"),
    ];
    let mut reversed = files.to_vec();
    reversed.reverse();

    let first = compile_template_fixture(&files);
    let second = compile_template_fixture(&reversed);

    let first_origins: Vec<_> = first
        .project
        .structure
        .nodes()
        .iter()
        .map(|node| node.stable_origin().clone())
        .collect();
    let second_origins: Vec<_> = second
        .project
        .structure
        .nodes()
        .iter()
        .map(|node| node.stable_origin().clone())
        .collect();
    assert_eq!(
        first_origins, second_origins,
        "module graph identities must not depend on source creation order"
    );

    let first_artifacts: Vec<_> = first
        .project
        .successful_artefacts_in_module_id_order()
        .collect();
    let second_artifacts: Vec<_> = second
        .project
        .successful_artefacts_in_module_id_order()
        .collect();
    assert_eq!(
        first_artifacts.len(),
        second_artifacts.len(),
        "the same project must publish the same module count"
    );
    for (first_artifact, second_artifact) in first_artifacts.iter().zip(&second_artifacts) {
        assert_eq!(
            first_artifact
                .normal_interface
                .as_ref()
                .map(interface_fingerprint_content),
            second_artifact
                .normal_interface
                .as_ref()
                .map(interface_fingerprint_content),
            "normal facade identities must repeat exactly"
        );
        assert_eq!(
            first_artifact
                .support_interface
                .as_ref()
                .map(interface_fingerprint_content),
            second_artifact
                .support_interface
                .as_ref()
                .map(interface_fingerprint_content),
            "support facade identities must repeat exactly"
        );
    }
    let first_entry = entry_artifact(&first);
    let second_entry = entry_artifact(&second);
    assert_eq!(
        first_entry
            .module
            .metadata
            .entry
            .as_ref()
            .map(|entry| entry.entry_point.file_name()),
        second_entry
            .module
            .metadata
            .entry
            .as_ref()
            .map(|entry| entry.entry_point.file_name()),
        "entry identities must repeat exactly"
    );
    assert_eq!(
        entry_folded_fragments(first_entry),
        entry_folded_fragments(second_entry),
        "folded qualified content must repeat exactly"
    );
    assert_eq!(
        entry_runtime_fragment_pushes(first_entry),
        entry_runtime_fragment_pushes(second_entry),
        "the entry's runtime fragment shape must repeat exactly"
    );
}

/// WHAT: a cyclic qualified `.mtf` dependency reports the same user diagnostics on repeated
///       compilations, with no infrastructure failure and no panic.
/// WHY:  cycle discovery during declaration ordering must be deterministic under repeat builds and
///       must stay in the user-diagnostic failure lane. A `compiler_bug!` or worker-order-dependent
///       report would make the rejection unusable.
#[test]
fn qualified_cycle_diagnostics_are_deterministic_across_repeated_compiles() {
    let files = [
        (
            "src/@entry.moth",
            "@settings title\n[: [@settings title] ]\n",
        ),
        ("src/settings.moth", "title #= @intro.mtf::Content\n"),
        ("src/intro.mtf", "[@settings title]\n"),
    ];
    let mut reversed = files.to_vec();
    reversed.reverse();

    let first = compile_template_fixture_reports(&files);
    let second = compile_template_fixture_reports(&reversed);

    assert!(
        first.counts().errors > 0,
        "the cyclic qualified reference must be a user error"
    );
    assert_eq!(
        first.counts(),
        second.counts(),
        "repeated compilation must retain identical diagnostic counts"
    );
    let first_rendered = terse::format_terse_diagnostic_reports(&first);
    let second_rendered = terse::format_terse_diagnostic_reports(&second);
    assert_eq!(
        first_rendered, second_rendered,
        "canonical diagnostic ordering must not depend on source creation order"
    );
    assert!(
        first
            .iter_severity(DiagnosticSeverity::Error)
            .all(|(_, view)| view.descriptor().code.starts_with("MOTH-")),
        "every qualified-cycle failure must be a typed user diagnostic"
    );
}

#[test]
fn inactive_template_controls_keep_slot_default_and_capacity_dependencies() {
    // Removing any one of these edges breaks the cycle:
    // frame -> fallback -> fixed -> capacity -> values -> frame.
    let files = |values| {
        [
            (
                "src/@entry.moth",
                "@frames frame\n[loop [frame:] |v|:[v]]\n",
            ),
            (
                "src/frames.moth",
                "@data fallback\nframe #[I32] = [:[from key = fallback]]\n",
            ),
            (
                "src/data.moth",
                "@sizes capacity\nfixed #[capacity I32] = [7]\nfallback #[I32] = [..fixed]\n",
            ),
            (
                "src/sizes.moth",
                "size #{items [I32] -> I32: return items.length() + 1}\ncapacity #I32 = size(@items values)\n",
            ),
            ("src/items.moth", values),
        ]
    };
    for source in [
        "values #[I32] = [if false:[@frames frame:]]\n",
        "values #[I32] = [loop 0 to 0:[@frames frame:]]\n",
    ] {
        let reports = compile_template_fixture_reports(&files(source));
        // The sorter may reach the same cycle from several entry points.
        assert!(reports.counts().errors > 0, "{source}");
        for (_, error) in reports.iter_severity(DiagnosticSeverity::Error) {
            assert_eq!(error.descriptor().code, "MOTH-RULE-0033", "{source}");
            assert!(error.durable_labels().count() >= 4, "{source}");
        }
    }

    let acyclic = compile_template_fixture(&files("values #[I32] = [if false:[3]]\n"));
    assert_eq!(entry_folded_output(&acyclic), "7");
}

#[test]
fn fragment_captures_hide_no_root_local_errors_in_sibling_controls() {
    let facade = ("src/@mod.moth", "$export\nlimit #I32 = 1\n");
    let nested = "[loop 0 to 2 |limit|:[loop 0 to limit |i|:[i]]]\
                  [loop [loop 0 to 2 |limit|:[limit]] |item|:[item]]";
    let valid = compile_template_fixture(&[facade, ("src/@entry.moth", &format!("[:{nested}]\n"))]);
    assert_eq!(entry_folded_output(&valid), "001");

    let entry = format!("[:{nested}\n[if limit > 0:X]\n]\n");
    let reports = compile_template_fixture_reports(&[facade, ("src/@entry.moth", &entry)]);
    assert_eq!(reports.counts().errors, 1);
    let (report, error) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .unwrap();
    assert_eq!(error.descriptor().code, "MOTH-IMPORT-0030");
    let render = DiagnosticRenderContext::for_report(report);
    let declaration = error.durable_labels().next().expect("facade declaration");
    assert_eq!(
        render.site_position(declaration.site).unwrap().line,
        "limit #I32 = 1"
    );
    assert_eq!(
        render.site_position(error.primary_site()).unwrap().line,
        "[if limit > 0:X]"
    );
}

#[test]
fn runtime_fragment_selector_reaches_template_const_validation() {
    let reports = compile_template_fixture_reports(&[(
        "src/@entry.moth",
        "enabled {-> Bool: return true}\n[if enabled():X]\n",
    )]);
    assert_eq!(reports.counts().errors, 1);
    let (_, error) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .unwrap();
    assert_eq!(
        error.reason_key(),
        Some("invalid_template_structure.template_if_condition_not_const")
    );
}

/// Returns the published call summary for one free exported function.
fn exported_summary<'a>(
    interface: &'a PublicSemanticInterface,
    name: &str,
) -> &'a PublicCallSummary {
    &interface
        .concrete_call_summaries
        .iter()
        .find(|record| record.origin.defining_name() == name && record.origin.receiver().is_none())
        .unwrap_or_else(|| panic!("the interface must publish a summary for `{name}`"))
        .summary
}

/// Compiles one exported callable whose private helper body is the only changing source fact.
fn compile_exported_callable_with_helper(helper_body: &str) -> ProjectFrontendCompilation {
    let entry =
        "@impl compute\n\nresult = compute(1) catch {\n    then 0\n}\n$runtime\n[:[result]]\n";
    let provider = format!(
        "compute {{value I32  -> I32, Error!:\n    result = helper(value)!\n    return result\n}}\n\nhelper {{value I32  -> I32, Error!:\n{helper_body}\n}}\n"
    );
    compile_fixture(&[
        ("src/@mod.moth", BASE_FACADE),
        ("src/@entry.moth", entry),
        ("src/impl.moth", &provider),
    ])
}

/// WHAT: stating a guarantee on a public function, method or trait changes the public interface,
///       while the level of a trait that states it does not.
/// WHY:  each body here proves both guarantees, so no summary bit changes. A consumer that
///       conforms to the trait must still see the new promise it has to keep.
#[test]
fn declared_guarantees_distinguish_otherwise_equal_public_interfaces() {
    let interface = |function: &str, method: &str, trait_wide: &str, requirement: &str| {
        let provider = format!(
            "$export\nCell = (value I32)\n\n\
             $export\nread {{{function}value I32 -> I32:\n    return value\n}}\n\n\
             get {{{method}this Cell -> I32:\n    return this.value\n}}\n\n\
             $export\nREADS = {{{trait_wide}first {{{requirement}This}}, second {{This}}}}\n\n\
             $export\nREADS_ONE = {{{trait_wide}first {{{requirement}This}}}}\n\n$export\nCell.get\n"
        );
        let compiled = compile_fixture(&[
            ("src/@mod.moth", &provider),
            ("src/@entry.moth", "$runtime\n[:unused]\n"),
        ]);
        interface_fingerprint_content(
            only_project_artifact(&compiled)
                .normal_interface
                .as_ref()
                .expect("the fixture must publish its normal facade interface"),
        )
    };
    let requirements = |interface: &PublicSemanticInterface, name: &str| {
        interface
            .declarations
            .iter()
            .find_map(|record| match (&record.origin, &record.semantics) {
                (
                    OriginDeclarationId::Trait(origin),
                    PublicDeclarationSemantics::Trait(semantics),
                ) if origin.defining_name() == name => Some(semantics.requirements.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the interface must publish `{name}`"))
    };

    let plain = interface("", "", "", "");
    for (place, stated) in [
        ("a function", interface("must NOT_FAIL, ", "", "", "")),
        ("a method", interface("", "must NOT_FAIL, ", "", "")),
        ("a trait", interface("", "", "must NOT_FAIL, ", "")),
        ("a requirement", interface("", "", "", "must NOT_FAIL, ")),
        (
            "a second guarantee",
            interface("must NOT_FAIL, must NOT_USE_FAST_MATH, ", "", "", ""),
        ),
    ] {
        assert_ne!(
            plain.declarations, stated.declarations,
            "a guarantee on {place} must change the public interface"
        );
    }

    let wide = interface("", "", "must NOT_FAIL, ", "");
    let single = interface("", "", "", "must NOT_FAIL, ");
    let both = interface("", "", "must NOT_FAIL, ", "must NOT_FAIL, ");
    assert_eq!(wide.declarations, both.declarations);
    assert_eq!(
        requirements(&wide, "READS_ONE"),
        requirements(&single, "READS_ONE"),
        "one requirement owes the same guarantee from either level"
    );
    assert_ne!(
        requirements(&wide, "READS"),
        requirements(&single, "READS"),
        "a trait-wide guarantee reaches the requirement that does not state it"
    );
}

#[test]
fn reusable_slot_fingerprints_track_limits_and_relationships_not_names_or_bodies() {
    let signature = |provider: &str| {
        let compiled = compile_fixture(&[
            ("src/@entry.moth", "[:entry]\n"),
            ("src/child/@mod.moth", provider),
        ]);
        interface_fingerprint_content(normal_interface_for(&compiled, "child"))
    };
    let linked =
        signature("Item = {}\n$export\nchoose {first Item, second Item -> Item: return first}\n");
    assert_eq!(
        linked,
        signature("Item = {}\n$export\nchoose {first Item, second Item -> Item: return second}\n")
    );
    assert_eq!(
        linked,
        signature(
            "Element = {}\n$export\nchoose {first Element, second Element -> Element: return first}\n"
        )
    );
    assert_ne!(
        linked,
        signature(
            "Item = NUMERIC\n$export\nchoose {first Item, second Item -> Item: return first}\n"
        )
    );
    assert_ne!(
        signature(
            "Item = {}\nOther = {}\n$export\nchoose {first Item, second Other -> Item: return first}\n"
        ),
        signature(
            "Item = {}\nOther = {}\n$export\nchoose {first Item, second Other -> Other: return second}\n"
        ),
    );
    assert_eq!(
        signature(
            "One = CASTABLE_TO_STRING\nTwo = CASTABLE_TO_STRING\n$export\nconsume {first One, second Two -> I32: return 1}\n"
        ),
        signature(
            "$export\nconsume {first CASTABLE_TO_STRING, second CASTABLE_TO_STRING -> I32: return 1}\n"
        ),
    );
}

#[test]
fn public_interleaved_slots_keep_repeated_input_and_result_linked() {
    use crate::compiler_frontend::canonical_type_identity::CanonicalBuiltinType;
    use crate::compiler_frontend::public_interface::PublicCallableReturnContract;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;
    let compiled = compile_fixture(&[
        (
            "src/@entry.moth",
            "@child select as choose\na I16 = 1\nb I32 = 2\nc I64 = 3\nresult = choose(a, b, c, b)\n$runtime\n[:[result]]\n",
        ),
        (
            "src/child/@mod.moth",
            "Item = {}\n$export\nselect {a CASTABLE_TO_STRING, b Item, c CASTABLE_TO_STRING, d Item -> Item: return d}\n",
        ),
    ]);
    let interface = normal_interface_for(&compiled, "child");
    let function = interface
        .declarations
        .iter()
        .find_map(|declaration| match &declaration.semantics {
            PublicDeclarationSemantics::Function(function) => Some(function),
            _ => None,
        })
        .expect("exported signature");
    let position = |identity: &CanonicalTypeIdentity| match identity {
        CanonicalTypeIdentity::GenericParameter(slot) => slot.position(),
        _ => panic!("generic slot"),
    };
    assert_eq!(
        function
            .parameters
            .iter()
            .map(|input| position(&input.type_identity))
            .collect::<Vec<_>>(),
        [0, 1, 2, 1]
    );
    let PublicCallableReturnContract::Returns {
        success,
        error: None,
    } = &function.return_contract
    else {
        panic!("ordinary result")
    };
    assert_eq!(
        success
            .iter()
            .map(|output| position(&output.type_identity))
            .collect::<Vec<_>>(),
        [1]
    );
    let request = compiled
        .project
        .generated
        .sidecars()
        .find(|s| s.identity.declaration().defining_name() == "select")
        .expect("aliased request");
    assert_eq!(
        request.identity.type_arguments(),
        &[FixedScalar::I16, FixedScalar::I32, FixedScalar::I64]
            .map(|width| CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(width)))
    );
}

#[test]
fn reexported_field_bound_retains_canonical_type_and_changes_fingerprint() {
    let compile = |member: &str| {
        let provider = format!(
            "$export\nPosition = (row I32)\n\n\
             $export\nOtherPosition = (row I32)\n\n\
             PositionAlias as Position\n\n\
             $export\nPOSITIONED = {{{member}}}\n\n\
             Item = POSITIONED\n$export\nkeep {{item Item -> Item:\n    return item\n}}\n"
        );
        compile_fixture(&[
            ("src/@entry.moth", "$runtime\n[:unused]\n"),
            ("src/facade/@mod.moth", "$export\n@provider keep\n"),
            ("src/facade/provider/@mod.moth", &provider),
        ])
    };

    let direct = compile("position [Position]");
    let alias = compile("position [PositionAlias]");
    let different_type = compile("position [OtherPosition]");
    let method = compile("position {This -> [Position]}");

    let provider_fingerprint = |frontend: &ProjectFrontendCompilation| {
        interface_fingerprint_content(normal_interface_for(frontend, "facade/provider"))
    };
    let original = provider_fingerprint(&direct);
    assert_eq!(
        original,
        provider_fingerprint(&alias),
        "transparent aliases preserve field type identity"
    );
    assert_ne!(
        original,
        provider_fingerprint(&different_type),
        "the canonical field type is part of the fingerprint"
    );
    assert_ne!(
        original,
        provider_fingerprint(&method),
        "a method is a different contract from a field"
    );

    let facade = normal_interface_for(&alias, "facade");
    let required_trait = facade
        .declarations
        .iter()
        .find_map(|record| match &record.semantics {
            PublicDeclarationSemantics::Trait(semantics) => Some(semantics),
            _ => None,
        })
        .expect("re-exporting the generic retains its unbound trait limit");
    let field = &required_trait.requirements[0];
    let position = facade
        .declarations
        .iter()
        .find_map(|record| match &record.origin {
            OriginDeclarationId::Type(origin) if origin.defining_name() == "Position" => {
                Some(origin)
            }
            _ => None,
        })
        .expect("the field type retains the unbound nominal declaration");
    assert_eq!(
        field.kind,
        PublicTraitRequirementKind::Field(CanonicalTypeIdentity::Collection {
            element: Box::new(CanonicalTypeIdentity::SourceNominal(position.clone())),
            fixed_capacity: None,
        })
    );
}

#[test]
fn reached_child_reexports_preserve_the_defining_surface_and_selected_methods() {
    use crate::compiler_frontend::semantic_identity::ModuleRootRole;
    for (facade, role) in [
        ("@mod.moth", ModuleRootRole::Normal),
        ("@package.moth", ModuleRootRole::Support),
    ] {
        let selected = format!("src/study/{facade}");
        let project = write_project_fixture(&[
            (
                "src/@entry.moth",
                "@study Counter, make\nmeter #Counter = make()\n$runtime\n[:[meter.read()]]\n",
            ),
            (
                &selected,
                "$export\n@child/api Meter as Counter, make_meter as make, COUNTED as MEASURED, note as message\n",
            ),
            (
                "src/study/child/@mod.moth",
                r#"$export @api
Meter = (_level I32)

$export @api
make_meter #{ -> Meter:
    return Meter(7)
}

read {this Meter -> I32:
    return this._level
}

hidden {this Meter -> I32:
    return 0
}

$export
Meter.read

$export @api
COUNTED = { count I32 }

$export @api
note #= "child"
"#,
            ),
        ]);
        for mode in [None, Some(selected.as_str())] {
            let compiled = successful_compilation_value(
                super::receiver_facade_visibility_tests::direct_or_directory(project.path(), mode),
            );
            let interface = compiled
                .project
                .successful_artefacts_in_module_id_order()
                .filter_map(|artifact| {
                    if role == ModuleRootRole::Support {
                        artifact.support_interface.as_ref()
                    } else {
                        artifact.normal_interface.as_ref()
                    }
                })
                .find(|interface| {
                    !interface
                        .module_origin
                        .logical_module_path()
                        .ends_with("child")
                })
                .expect("published study facade");
            let mut names = interface
                .export_bindings
                .iter()
                .map(|binding| binding.public_name())
                .collect::<Vec<_>>();
            names.sort_unstable();
            assert_eq!(names, ["Counter", "MEASURED", "make", "message"]);
            let binding = interface
                .export_bindings
                .iter()
                .find(|binding| binding.public_name() == "Counter")
                .unwrap();
            let OriginDeclarationId::Type(origin) = binding.origin() else {
                panic!("Counter is a type");
            };
            assert_eq!(origin.defining_name(), "Meter");
            assert_eq!(origin.module_origin().role(), ModuleRootRole::Normal);
            assert_eq!(
                origin.module_origin().logical_module_path(),
                if mode.is_some() {
                    "child"
                } else {
                    "src/study/child"
                }
            );
            let record = interface
                .declarations
                .iter()
                .find(|row| &row.origin == binding.origin())
                .expect("retained child declaration");
            let PublicDeclarationSemantics::Custom(custom) = &record.semantics else {
                panic!("Meter is a custom type");
            };
            let [method] = custom.receiver_methods.as_slice() else {
                panic!("only read is selected");
            };
            assert_eq!(method.method_origin.defining_name(), "read");
            assert_eq!(method.method_origin.receiver(), Some(origin));
            assert_eq!(exported_constant_text(interface, "note"), "child");
            if role == ModuleRootRole::Support && mode.is_some() {
                let artifact = only_project_artifact(&compiled);
                let read =
                    artifact.module.executable.hir.function_ids_by_origin[&method.method_origin];
                crate::build_system::build::validate_frontend_facade_boundaries(&compiled)
                    .expect("check resolves every reached export");
                let build = crate::build_system::build::ProjectCompilation::from_frontend(compiled)
                    .expect("build resolves the same facade and its runtime methods");
                let package = build.package_assembly().expect("selected support facade");
                assert!(package.selected_modules().is_empty());
                assert!(package.linked_modules().is_empty());
                let selection = package.facade_reachability().backend_selection();
                assert!(selection.contains_function(read));
                assert_eq!(selection.function_count(), 1);
            }
        }
    }
}

#[test]
fn reached_child_stored_generic_keeps_unbound_trait_closure() {
    use crate::compiler_frontend::canonical_type_identity::CanonicalTraitIdentity;

    let files = [
        (
            "src/study/@mod.moth",
            "\
@child Box, Stamp, Tag

$export
Data = (count I32)

$export
Wrap = (_box Box of Data)

make_stamp {
    this Data -> Stamp of Tag
:
    return Stamp(value = Tag(this.count))
}
",
        ),
        (
            "src/study/child/@mod.moth",
            "\
$export
Tag = (level I32)

rank #{this Tag -> I32:
    return this.level
}

$export
Tag.rank

$export
TAGGED = {
    level I32,
}

Tagged = TAGGED

$export
Stamp of Tagged = (value Tagged)

$export
COUNTED = {
    count I32,
    make_stamp {This -> Stamp of Tag},
}

Counted = COUNTED

$export
Box of Counted = (child = (value Counted))

$export
UNUSED = {
    label String,
}
",
        ),
    ];
    let project = write_project_fixture(&files);
    let selected = successful_compilation_value(
        super::super::stage0_filesystem_identity_tests::compile_single_file_for_filesystem_test(
            &Config::new(project.path().join("src/study/@mod.moth")),
            &mut BuilderSurface::with_mandatory_core(),
            std::ffi::OsStr::new("moth"),
            &mut StringTable::new(),
        ),
    );
    let directory = compile_fixture(&files);
    let selected_interface = only_project_artifact(&selected)
        .normal_interface
        .as_ref()
        .expect("the selected facade publishes its normal interface");
    for interface in [
        selected_interface,
        normal_interface_for(&directory, "study"),
    ] {
        let mut bindings: Vec<_> = interface
            .export_bindings
            .iter()
            .map(|binding| binding.public_name())
            .collect();
        bindings.sort_unstable();
        assert_eq!(bindings, ["Data", "Wrap"]);

        let mut traits: Vec<_> = interface
            .declarations
            .iter()
            .filter_map(|row| match &row.origin {
                OriginDeclarationId::Trait(origin) => Some(origin.defining_name()),
                _ => None,
            })
            .collect();
        traits.sort_unstable();
        assert_eq!(traits, ["COUNTED", "TAGGED"]);
        let tag = interface
            .declarations
            .iter()
            .find_map(|row| match (&row.origin, &row.semantics) {
                (OriginDeclarationId::Type(origin), PublicDeclarationSemantics::Custom(custom))
                    if origin.defining_name() == "Tag" =>
                {
                    Some(custom)
                }
                _ => None,
            })
            .expect("the reached trait signature retains Tag");
        let [method] = tag.receiver_methods.as_slice() else {
            panic!("only the selected method should survive");
        };
        assert_eq!(method.method_origin.defining_name(), "rank");

        // Unlike Box, Stamp is reachable only through COUNTED's method contract. The
        // unselected source method that satisfies it cannot seed public projection.
        for (nominal_name, trait_name) in [("Box", "COUNTED"), ("Stamp", "TAGGED")] {
            let nominal = interface
                .declarations
                .iter()
                .find_map(|row| match (&row.origin, &row.semantics) {
                    (
                        OriginDeclarationId::Type(origin),
                        PublicDeclarationSemantics::Custom(custom),
                    ) if origin.defining_name() == nominal_name
                        && origin.member_route().is_empty() =>
                    {
                        Some(custom)
                    }
                    _ => None,
                })
                .expect("the facade retains the required nominal definition");
            let [parameter] = nominal.generic_parameters.as_slice() else {
                panic!("the retained nominal still has its generic slot");
            };
            let [limit] = parameter.limit.traits() else {
                panic!("the retained nominal has one source trait bound");
            };
            let CanonicalTraitIdentity::Source(origin) = limit else {
                panic!("expected a source trait bound");
            };
            assert_eq!(origin.defining_name(), trait_name);
            assert!(
                origin
                    .module_origin()
                    .logical_module_path()
                    .ends_with("child")
            );
            assert!(interface.declarations.iter().any(|row| {
                row.origin == OriginDeclarationId::Trait(origin.clone())
                    && matches!(&row.semantics, PublicDeclarationSemantics::Trait(_))
            }));
        }
    }
}

/// Exercise replay with the child compiled locally, then through the ordinary provider boundary.
/// In both builds `run` must link to the actual sidecar.
fn assert_reached_generic_replay(
    files: &[(&str, &str)],
    assert_result: impl Fn(&HirExpressionStore, &HirExpressionKind),
) {
    let project = write_project_fixture(files);
    let selected = successful_compilation_value(
        super::super::stage0_filesystem_identity_tests::compile_single_file_for_filesystem_test(
            &Config::new(project.path().join("src/study/@mod.moth")),
            &mut BuilderSurface::with_mandatory_core(),
            std::ffi::OsStr::new("moth"),
            &mut StringTable::new(),
        ),
    );
    let directory = compile_fixture(files);
    for compiled in [&selected, &directory] {
        let (module, origin) = compiled
            .project
            .successful_artefacts_in_module_id_order()
            .find_map(|artifact| {
                let interface = artifact.normal_interface.as_ref()?;
                let binding = interface
                    .export_bindings
                    .iter()
                    .find(|binding| binding.public_name() == "run")?;
                let OriginDeclarationId::Function(run) = binding.origin() else {
                    return None;
                };
                Some((&artifact.module, run))
            })
            .expect("study must publish run");
        let root = module.executable.hir.function_ids_by_origin[origin];
        let reachable =
            collect_reachability_from_function_link_facts(&module.link_facts.functions, &[root])
                .expect("run must have complete link facts");
        let replay = reachable
            .reachable_generated_functions
            .iter()
            .find(|identity| identity.declaration().defining_name() == "replay")
            .expect("run must call the generated replay");
        let sidecar = compiled
            .project
            .generated
            .sidecars()
            .find(|sidecar| &sidecar.identity == replay)
            .expect("the reachable replay must have a published sidecar");
        let hir = &sidecar.module.executable.hir;
        let root = hir.function_ids_by_generated[replay];
        let function = hir
            .functions
            .iter()
            .find(|function| function.id == root)
            .expect("replay must have a validated HIR function");
        let block = hir.block(function.entry).expect("replay entry block");
        let HirTerminator::Return(values) = &block.terminator else {
            panic!("replay must return its result");
        };
        let [result] = hir.expressions.values(*values) else {
            panic!("replay must return one value");
        };
        assert_result(&hir.expressions, &hir.expressions.expression(*result).kind);
    }
}

#[test]
fn reached_child_bound_keeps_its_public_identity_in_generic_replay() {
    assert_reached_generic_replay(
        &[
            (
                "src/@entry.moth",
                "@study run\n\nresult = run(7)\n$runtime\n[:[result]]\n",
            ),
            (
                "src/study/@mod.moth",
                "\
@child Box

$export
Data = (count I32)

$export
Wrap = (_box Box of Data)

Seed = {}

replay {
    seed Seed, data Data -> I32
:
    box Box of Data = Box(data)
    return box.value.count
}

$export
run {
    seed I32 -> I32
:
    return replay(seed, Data(seed))
}
",
            ),
            (
                "src/study/child/@mod.moth",
                "\
$export
COUNTED = {
    count I32,
}

Counted = COUNTED

$export
Box of Counted = (value Counted)
",
            ),
        ],
        |expressions, result| {
            assert!(matches!(
                result,
                HirExpressionKind::Load(place) if expressions.projections(place.projections).len() == 2
            ));
        },
    );
}

#[test]
fn reached_child_selected_const_methods_replay_only_retained_calls() {
    assert_reached_generic_replay(
        &[
            (
                "src/@entry.moth",
                "@study run\n\nresult = run(7)\n$runtime\n[:[result]]\n",
            ),
            (
                "src/study/@mod.moth",
                "\
@child State

$export
Wrap = (_state State)

Seed = {}

replay {
    seed Seed -> I32
:
    return State(42).read()
}

$export
run {
    seed I32 -> I32
:
    return replay(seed)
}
",
            ),
            (
                "src/study/child/@mod.moth",
                "\
$export
State = (value I32)

read #{
    this State -> I32
:
    return this.value
}

unused #{
    this State -> I32
:
    return 0
}

$export
State.read, State.unused
",
            ),
        ],
        |_, result| {
            assert!(matches!(
                result,
                HirExpressionKind::FixedScalar(value) if value.as_i64() == Some(42)
            ));
        },
    );
}

const STRUCTURAL_PROVIDER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/cases/structural_match_carried_guarantee_rejected/input/provider/@mod.moth"
));
const STRUCTURAL_CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/cases/structural_match_carried_guarantee_rejected/input/consumer/@mod.moth"
));
const STRUCTURAL_REQUESTER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/cases/structural_match_carried_guarantee_rejected/input/@entry.moth"
));

fn compile_structural_edit(
    provider: &str,
    contract: &str,
    requester: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_fixture_result(
        &[
            ("src/provider/@mod.moth", provider),
            ("src/consumer/@mod.moth", contract),
            ("src/@entry.moth", requester),
        ],
        false,
    )
}

fn assert_structural_edit_rejected(
    result: CompilationResult<ProjectFrontendCompilation>,
    code: &str,
    reason: &str,
) {
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let errors = reports
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(_, diagnostic)| (diagnostic.descriptor().code, diagnostic.reason_key()))
        .collect::<Vec<_>>();
    assert_eq!(errors, [(code, Some(reason))]);
}

#[test]
fn structural_trait_signature_and_guarantee_edits_revalidate_the_requester() {
    let relaxed = STRUCTURAL_CONTRACT.replace("must NOT_FAIL, ", "");
    let changed_return = relaxed.replace("This -> I32", "This -> I64");
    let baseline = successful_compilation_value(compile_structural_edit(
        STRUCTURAL_PROVIDER,
        &relaxed,
        STRUCTURAL_REQUESTER,
    ));
    let original = interface_fingerprint_content(normal_interface_for(&baseline, "consumer"));
    let trait_binding = original
        .export_bindings
        .iter()
        .find(|binding| binding.public_name() == "READS")
        .expect("the contract module publishes READS");

    for (contract, code, reason) in [
        (
            changed_return.as_str(),
            "MOTH-RULE-0073",
            "invalid_trait_conformance.return_type_mismatch",
        ),
        (
            STRUCTURAL_CONTRACT,
            "MOTH-RULE-0091",
            "invalid_source_constraint.unavailable_callee_trap_evidence",
        ),
    ] {
        // Compile without the demand so the revised interface can publish independently.
        let revised = successful_compilation_value(compile_structural_edit(
            STRUCTURAL_PROVIDER,
            contract,
            "",
        ));
        let edited = interface_fingerprint_content(normal_interface_for(&revised, "consumer"));
        assert_eq!(original.export_bindings, edited.export_bindings);
        assert_ne!(
            original.declaration(trait_binding.origin()),
            edited.declaration(trait_binding.origin()),
            "{reason}: the retained trait surface changes at the same origin"
        );
        assert_ne!(original, edited, "{reason}: the contract interface changes");
        assert_eq!(
            interface_fingerprint_content(normal_interface_for(&baseline, "provider")),
            interface_fingerprint_content(normal_interface_for(&revised, "provider")),
            "{reason}: the independent receiver provider did not change"
        );
        assert_structural_edit_rejected(
            compile_structural_edit(STRUCTURAL_PROVIDER, contract, STRUCTURAL_REQUESTER),
            code,
            reason,
        );
    }
}

#[test]
fn structural_provider_member_type_edits_reject_the_same_applied_receiver() {
    let provider = r"Tag = {}
$export
Number of Tag = (value I32, tag Tag)

read {
    this Number of Tag -> I32
:
    return 1
}

$export
number {
    tag String -> Number of String
:
    return Number(0, tag)
}

$export
Number.read
";
    let contract = r"$export
READS = {
    value I32,
    read {This -> I32},
}

Item = READS
$export
consume {
    item Item -> String
:
    return [:[item.value]/[item.read()]]
}
";
    let requester = r#"@provider number
@consumer consume

$runtime
[:[consume(number("tag"))]]
"#;
    let baseline =
        successful_compilation_value(compile_structural_edit(provider, contract, requester));
    let original = normal_interface_for(&baseline, "provider");
    let binding_origin = |name| {
        original
            .export_bindings
            .iter()
            .find(|binding| binding.public_name() == name)
            .unwrap_or_else(|| panic!("the provider must export `{name}`"))
            .origin()
    };
    let receiver_origin = binding_origin("Number");
    let receiver = original
        .declaration(receiver_origin)
        .expect("the receiver declaration is published");
    let factory = original
        .declaration(binding_origin("number"))
        .expect("the factory declaration is published");

    for (provider, code, reason) in [
        (
            provider.replace("this Number of Tag -> I32", "this Number of Tag -> I64"),
            "MOTH-RULE-0073",
            "invalid_trait_conformance.return_type_mismatch",
        ),
        (
            provider.replace("value I32, tag Tag", "value I64, tag Tag"),
            "MOTH-RULE-0073",
            "invalid_trait_conformance.field_type_mismatch",
        ),
    ] {
        // Only the member changes. The same factory still supplies Number of String.
        let revised =
            successful_compilation_value(compile_structural_edit(&provider, contract, ""));
        let edited = normal_interface_for(&revised, "provider");
        assert_eq!(original.export_bindings, edited.export_bindings);
        assert_eq!(edited.declaration(&factory.origin), Some(factory));
        let edited_receiver = edited
            .declaration(receiver_origin)
            .expect("Number stays published under its original origin");
        let (
            PublicDeclarationSemantics::Custom(original_surface),
            PublicDeclarationSemantics::Custom(edited_surface),
        ) = (&receiver.semantics, &edited_receiver.semantics)
        else {
            panic!("Number must publish its Custom Type surface");
        };
        let ([original_method], [edited_method]) = (
            original_surface.receiver_methods.as_slice(),
            edited_surface.receiver_methods.as_slice(),
        ) else {
            panic!("Number must publish exactly its read method");
        };
        assert_eq!(original_method.method_origin, edited_method.method_origin);
        assert_ne!(
            original_surface, edited_surface,
            "{reason}: the published receiver surface changes at the same origin"
        );
        assert_structural_edit_rejected(
            compile_structural_edit(&provider, contract, requester),
            code,
            reason,
        );
    }
}

fn selected_read_summary(interface: &PublicSemanticInterface) -> &ConcreteCallSummaryRecord {
    interface
        .concrete_call_summaries
        .iter()
        .find(|record| {
            record.origin.defining_name() == "read"
                && record
                    .origin
                    .receiver()
                    .is_some_and(|receiver| receiver.defining_name() == "Number")
        })
        .expect("the provider publishes Number.read with its concrete summary")
}

/// Follow the live entry request through its sidecar to the defining receiver method.
/// The result is the method's local ID, for the reordering control.
fn assert_linked_read_returns(
    compilation: &ProjectFrontendCompilation,
    expected_origin: &OriginFunctionId,
    expected: i64,
) -> FunctionId {
    let entry = &entry_artifact(compilation).module;
    let start = entry.executable.hir.start_function.expect("entry start");
    let reachable =
        collect_reachability_from_function_link_facts(&entry.link_facts.functions, &[start])
            .expect("the entry's published link facts must cover its start function");
    let consume = reachable
        .reachable_generated_functions
        .iter()
        .find(|identity| identity.declaration().defining_name() == "consume")
        .expect("the entry must call the generated consumer");
    let sidecar = compilation
        .project
        .generated
        .sidecars()
        .find(|sidecar| &sidecar.identity == consume)
        .expect("the generated target must resolve to a published sidecar");
    let hir = &sidecar.module.executable.hir;
    let root = hir.function_ids_by_generated[consume];
    let reachable = collect_reachability_from_function_link_facts(
        &sidecar.module.link_facts.functions,
        &[root],
    )
    .expect("the sidecar's published link facts must cover the consumer");
    assert!(
        reachable
            .reachable_cross_module_functions
            .contains(expected_origin)
    );
    let mut calls = reachable
        .backend_selection()
        .blocks_for_function(root)
        .expect("the generated consumer must have reachable blocks")
        .iter()
        .flat_map(|&block| &hir.block(block).expect("reachable HIR block").statements)
        .filter_map(|statement| match &statement.kind {
            HirStatementKind::Call { target, .. } => Some(target),
            _ => None,
        });
    let Some(CallTarget::CrossModule(origin)) = calls.next() else {
        panic!("the generated consumer must call the defining module's receiver method");
    };
    assert_eq!(origin, expected_origin);
    assert!(
        calls.next().is_none(),
        "consume must call read exactly once"
    );

    let (hir, function_id) = compilation
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artifact| {
            let hir = &artifact.module.executable.hir;
            let function_id = *hir.function_ids_by_origin.get(origin)?;
            Some((hir, function_id))
        })
        .expect("the linked method origin must resolve to its executable");
    let function = hir
        .functions
        .iter()
        .find(|function| function.id == function_id)
        .expect("the linked receiver has a validated HIR function");
    let entry = hir.block(function.entry).expect("receiver entry block");
    let HirTerminator::Return(values) = &entry.terminator else {
        panic!("the method must return its new literal directly");
    };
    let [returned] = hir.expressions.values(*values) else {
        panic!("the method must return a single I32");
    };
    let HirExpressionKind::FixedScalar(value) = &hir.expressions.expression(*returned).kind else {
        panic!("the method must return a fixed-width scalar literal");
    };
    assert_eq!(
        Some(*value),
        FixedScalarValue::signed(FixedScalar::I32, expected)
    );
    function_id
}

#[test]
fn selected_method_access_and_body_edits_distinguish_executable_and_public_facts() {
    let trapping = STRUCTURAL_PROVIDER.replace("return this.value", "return 1");
    let safe = trapping.replace("    assert(this.value > 0)\n", "");
    let revised_body = safe.replace("return 1", "return 2");
    let revised_access = safe.replace("this Number", "this ~Number");

    let invoking = STRUCTURAL_CONTRACT
        .replace("-> String:", "-> I32:")
        .replace("return \"unused member\"", "return item.read()");
    let baseline = successful_compilation_value(compile_structural_edit(
        &safe,
        &invoking,
        STRUCTURAL_REQUESTER,
    ));
    let body = successful_compilation_value(compile_structural_edit(
        &revised_body,
        &invoking,
        STRUCTURAL_REQUESTER,
    ));

    let original = normal_interface_for(&baseline, "provider");
    let method = selected_read_summary(original);
    assert_eq!(
        original,
        normal_interface_for(&body, "provider"),
        "a different literal leaves the public interface unchanged"
    );
    let original_id = assert_linked_read_returns(&baseline, &method.origin, 1);
    assert_linked_read_returns(&body, &method.origin, 2);

    // Move the factory before the method and reverse and rename the entry imports.
    let (receiver, callables) = safe.split_once("\n\nread ").expect("Number and its method");
    let (read, factory) = callables
        .split_once("\n\n$export")
        .expect("read and number");
    let reordered_provider = format!("{receiver}\n\n$export{factory}\n\nread {read}\n");
    let reordered = successful_compilation_value(compile_structural_edit(
        &reordered_provider,
        &invoking,
        "@consumer consume as inspect\n@provider number as make_number\n\n\
         $runtime\n[:[inspect(make_number(0))]]\n",
    ));
    let original = interface_fingerprint_content(original);
    assert_eq!(
        original,
        interface_fingerprint_content(normal_interface_for(&reordered, "provider")),
        "moving the declarations leaves the public surface unchanged"
    );
    let reordered_id = assert_linked_read_returns(&reordered, &method.origin, 1);
    assert_ne!(
        original_id, reordered_id,
        "the control must move read to a different local HIR function ID"
    );

    let trap =
        successful_compilation_value(compile_structural_edit(&trapping, STRUCTURAL_CONTRACT, ""));
    let access =
        successful_compilation_value(compile_structural_edit(&revised_access, &invoking, ""));
    let trap_edit = interface_fingerprint_content(normal_interface_for(&trap, "provider"));
    let access_edit = interface_fingerprint_content(normal_interface_for(&access, "provider"));

    assert_eq!(original.export_bindings, trap_edit.export_bindings);
    assert_eq!(original.declarations, trap_edit.declarations);
    assert_eq!(method.origin, selected_read_summary(&trap_edit).origin);
    assert!(!method.summary.may_trap);
    assert!(selected_read_summary(&trap_edit).summary.may_trap);
    assert_ne!(
        original, trap_edit,
        "a body edit also changes the public interface when its summary changes"
    );
    // The original consumer does not call read, but still has to prove its guarantee.
    assert_structural_edit_rejected(
        compile_structural_edit(&trapping, STRUCTURAL_CONTRACT, STRUCTURAL_REQUESTER),
        "MOTH-RULE-0091",
        "invalid_source_constraint.unavailable_callee_trap_evidence",
    );

    assert_eq!(original.export_bindings, access_edit.export_bindings);
    assert_eq!(method.origin, selected_read_summary(&access_edit).origin);
    assert_ne!(
        original.declarations, access_edit.declarations,
        "receiver access belongs to the public method surface"
    );
    assert_ne!(original, access_edit);
    assert_structural_edit_rejected(
        compile_structural_edit(&revised_access, &invoking, STRUCTURAL_REQUESTER),
        "MOTH-RULE-0073",
        "invalid_trait_conformance.receiver_mutability_mismatch",
    );
}

/// WHAT: an exported callable's private helper becoming fast, trapping or escaping changes the
///       provider public interface even though the exported signature is byte-identical.
/// WHY:  interface equality is the cache invalidation key. If a private helper's constraint bits
///       did not ride the public call summary, a cached consumer would keep the stale guarantee.
#[test]
fn private_helper_constraint_changes_invalidate_the_provider_interface_fingerprint() {
    let baseline = compile_exported_callable_with_helper("    return value");
    let fast = compile_exported_callable_with_helper("    $fast_math\n    return value + 1");
    let trapping = compile_exported_callable_with_helper("    assert(value > 0)\n    return value");
    let escaping = compile_exported_callable_with_helper("    return! Error(\"no value\")");

    let baseline_interface = interface_fingerprint_content(
        only_project_artifact(&baseline)
            .normal_interface
            .as_ref()
            .expect("the fixture must publish its normal facade interface"),
    );
    let baseline_summary = exported_summary(&baseline_interface, "compute");
    assert!(
        !baseline_summary.uses_fast_semantics
            && !baseline_summary.may_trap
            && !baseline_summary.may_fail,
        "an ordinary total helper must leave every constraint bit false"
    );

    for (name, compiled, bit) in [
        (
            "fast",
            &fast,
            (|summary: &PublicCallSummary| summary.uses_fast_semantics)
                as fn(&PublicCallSummary) -> bool,
        ),
        ("trapping", &trapping, |summary: &PublicCallSummary| {
            summary.may_trap
        }),
        ("escaping", &escaping, |summary: &PublicCallSummary| {
            summary.may_fail
        }),
    ] {
        let interface = interface_fingerprint_content(
            only_project_artifact(compiled)
                .normal_interface
                .as_ref()
                .expect("the variant fixture must publish its normal facade interface"),
        );
        let summary = exported_summary(&interface, "compute");
        assert!(
            bit(summary),
            "the {name} private helper must widen the exported callable's matching bit"
        );
        assert_ne!(
            baseline_interface, interface,
            "a {name} private helper must invalidate the provider public interface"
        );
    }
}

#[test]
fn concrete_decimal_binding_result_retains_only_the_second_input() {
    let entry = r#"@core/scalars second

retain_reading {
    earlier Dec2, later Dec2 -> Dec2
:
    return second(earlier, later)
}

retained Dec2 = retain_reading(-19.25, 9007199254740993.01)
$runtime
[:[retained]]
"#;
    let mut surface = HtmlProjectBuilder::for_integration_tests().frontend_surface();
    let compiled = successful_compilation_value(compile_fixture_result_with_surface(
        &[("src/@entry.moth", entry)],
        &mut surface,
    ));
    let module = &only_project_artifact(&compiled).module;
    let executable = &module.executable;
    let hir = &executable.hir;
    let registry = &module.link_facts.external_package_registry;
    let (block, args, results) = hir
        .blocks
        .iter()
        .find_map(|block| {
            block
                .statements
                .iter()
                .find_map(|statement| match &statement.kind {
                    HirStatementKind::Call {
                        target: CallTarget::External(id),
                        args,
                        results,
                    } if registry.canonical_scalar_instance_identity(*id).is_some() => {
                        Some((block, *args, results))
                    }
                    _ => None,
                })
        })
        .expect("retain_reading must call the concrete scalar instance");
    let [_, later] = hir.expressions.values(args) else {
        panic!("second must take two operands");
    };
    let HirExpressionKind::Load(later) = &hir.expressions.expression(*later).kind else {
        panic!("the second operand must read the caller's later input");
    };

    let HirTerminator::Return(values) = &block.terminator else {
        panic!("retain_reading must return the call result");
    };
    let [returned] = hir.expressions.values(*values) else {
        panic!("retain_reading must return one result");
    };
    let returned_value = hir.expressions.expression(*returned);
    assert!(matches!(
        (&returned_value.kind, results.as_slice()),
        (HirExpressionKind::Load(place), [HirLocalDestination::Define(result)])
            if place.root == *result
    ));
    assert_eq!(
        classify_hir_type(returned_value.ty, &executable.type_environment).unwrap(),
        HirTypeClass::Number(NumberScale::new(2).unwrap())
    );

    // Dec has no in-place mutation surface. The return read carries the analysed value
    // provenance, not an alias to the input's writable slot or a physical allocation identity.
    let returned_fact = executable
        .borrow_analysis
        .borrow_facts()
        .terminator_fact(block.id)
        .and_then(|fact| fact.values.get(*returned))
        .expect("the return read must have a borrow fact");
    assert_eq!(
        returned_fact.roots,
        [later.root],
        "the result must retain only the second input, not both inputs or a fresh root"
    );
}

/// Switching only a private foreign call changes the published guarantees through source wrappers
/// and a re-export, even though the public declaration and bindings are unchanged.
#[test]
fn private_foreign_leaf_changes_provider_and_reexport_interface_fingerprints() {
    let compile = |leaf: &str, entry: &str| {
        let provider = format!(
            "@local.js local_line

$export
announce {{
    message String
:
    relay_notice(message)
}}

relay_notice {{
    message String
:
    write_notice(message)
}}

write_notice {{
    message String
:
    {leaf}(message)
}}
"
        );
        compile_fixture_result(
            &[
                ("src/@entry.moth", entry),
                ("src/facade/@mod.moth", "$export\n@provider announce\n"),
                ("src/facade/provider/@mod.moth", &provider),
                (
                    "src/facade/provider/local.js",
                    "/** @moth.sig local_line {message String} */\n\
                     export function localLine(message) { console.log(message); }\n",
                ),
            ],
            true,
        )
    };

    let entry = "@facade announce\n\nannounce(\"notice\")\n";
    let trusted = successful_compilation_value(compile("io.line", entry));
    let opaque = successful_compilation_value(compile("local_line", entry));

    for module in ["facade/provider", "facade"] {
        let trusted_interface =
            interface_fingerprint_content(normal_interface_for(&trusted, module));
        let mut opaque_interface =
            interface_fingerprint_content(normal_interface_for(&opaque, module));
        assert_eq!(
            trusted_interface.declarations,
            opaque_interface.declarations
        );
        assert_eq!(
            trusted_interface.export_bindings,
            opaque_interface.export_bindings
        );

        for (interface, expected) in [
            (&trusted_interface, (false, false, false)),
            (&opaque_interface, (true, true, false)),
        ] {
            let summary = exported_summary(interface, "announce");
            assert_eq!(
                (
                    summary.uses_fast_semantics,
                    summary.may_trap,
                    summary.may_fail
                ),
                expected,
                "{module} must publish the reachable leaf's numeric constraint decision"
            );
        }
        // Suspension changes too. Isolate each actual difference so it can't mask a lost
        // numeric guarantee in interface equality, particularly on the re-export.
        assert!(exported_summary(&opaque_interface, "announce").may_suspend);
        assert!(!exported_summary(&trusted_interface, "announce").may_suspend);
        for (fast, trap, suspend) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (false, false, false),
        ] {
            let [record] = opaque_interface.concrete_call_summaries.as_mut_slice() else {
                panic!("only announce is exported by {module}");
            };
            record.summary.uses_fast_semantics = fast;
            record.summary.may_trap = trap;
            record.summary.may_suspend = suspend;
            assert_eq!(
                trusted_interface != opaque_interface,
                fast || trap || suspend,
                "{module}: fast={fast}, trap={trap}, suspend={suspend}"
            );
        }
    }

    let constrained_entry =
        "@facade announce\n\nmust NOT_USE_FAST_MATH\nmust NOT_FAIL\nannounce(\"notice\")\n";
    successful_compilation_value(compile("io.line", constrained_entry));
    let rejected = compile("local_line", constrained_entry);
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&rejected);
    let mut errors: Vec<_> = reports
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(_, view)| (view.descriptor().code, view.reason_key()))
        .collect();
    errors.sort_unstable();
    assert_eq!(
        errors,
        [
            (
                "MOTH-RULE-0091",
                Some("invalid_source_constraint.unavailable_callee_fast_evidence")
            ),
            (
                "MOTH-RULE-0091",
                Some("invalid_source_constraint.unavailable_callee_trap_evidence")
            ),
        ],
        "a caller through the re-export must reject both guarantees for the opaque leaf"
    );
}

#[test]
fn selected_receiver_method_sets_key_the_interface_not_their_list_order() {
    let run = |selection: &str, call: &str| {
        let facade = format!(
            "$export\nBox = (value I32)\n\n\
             $export\nmake_box {{-> Box:\n    return Box(4)\n}}\n\n\
             read {{this Box -> I32:\n    return this.value\n}}\n\n\
             inspect {{this Box -> I32:\n    return this.value\n}}\n\n{selection}"
        );
        let entry = format!("@child make_box\n\nitem = make_box()\n$runtime\n[:[{call}]]\n");
        compile_fixture_result(
            &[
                ("src/@entry.moth", &entry),
                ("src/child/@mod.moth", &facade),
            ],
            false,
        )
    };

    let original =
        successful_compilation_value(run("$export\nBox.read, Box.inspect\n", "item.read()"));
    let reordered =
        successful_compilation_value(run("$export\nBox.inspect,\n    Box.read\n", "item.read()"));
    let reduced = successful_compilation_value(run("$export\nBox.read\n", "item.read()"));
    let selected_origin = |compiled: &ProjectFrontendCompilation| {
        normal_interface_for(compiled, "child")
            .concrete_call_summaries
            .iter()
            .find(|record| {
                record.origin.defining_name() == "read" && record.origin.receiver().is_some()
            })
            .expect("read remains a selected callable of Box")
            .origin
            .clone()
    };
    assert_eq!(selected_origin(&original), selected_origin(&reordered));
    assert_eq!(selected_origin(&original), selected_origin(&reduced));
    let original = interface_fingerprint_content(normal_interface_for(&original, "child"));
    let reordered = interface_fingerprint_content(normal_interface_for(&reordered, "child"));
    let reduced = interface_fingerprint_content(normal_interface_for(&reduced, "child"));
    let private_addition = successful_compilation_value(run(
        "$export\nBox.read\n\nextra {this Box -> I32:\n    return this.value\n}\n",
        "item.read()",
    ));
    assert_eq!(
        reduced,
        interface_fingerprint_content(normal_interface_for(&private_addition, "child")),
        "private diagnostic sites are not public API changes"
    );
    assert_eq!(original, reordered);
    assert_ne!(
        original, reduced,
        "removing a selection changes the interface reuse key"
    );
    assert_eq!(original.export_bindings, reduced.export_bindings);

    let stale = run("$export\nBox.read\n", "item.inspect()");
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&stale);
    let reasons = reports
        .iter()
        .map(|(_, diagnostic)| diagnostic.reason_key())
        .collect::<Vec<_>>();
    assert_eq!(reasons, [Some("invalid_field_access.unselected_method")]);
}

#[test]
fn facade_selections_diagnose_non_methods_duplicates_and_foreign_receivers() {
    let model = "Box = (value I32)\n\nread {this Box -> I32:\n    return this.value\n}\n";
    let local_exports = "$export\n@model Box as Crate\n\n$export\n@model Box as Parcel\n";
    let foreign_exports = "$export\n@provider Box as Crate\n";
    for (exports, selector, suffix) in [
        (
            local_exports,
            "Box.read",
            "method_selection_requires_published_nominal",
        ),
        (local_exports, "Crate.value", "method_selection_is_field"),
        (
            local_exports,
            "Crate.missing",
            "method_selection_unknown_method",
        ),
        (
            local_exports,
            "Crate.read, Parcel.read",
            "duplicate_method_selection",
        ),
        (
            foreign_exports,
            "Crate.read",
            "method_selection_foreign_nominal",
        ),
        (
            "$export\n@model Box\n\n$export\nCrate as Box\n",
            "Crate.read",
            "method_selection_requires_published_nominal",
        ),
    ] {
        let root = format!("{exports}\n$export\n{selector}\n");
        let provider = format!("$export\n{model}\n$export\nBox.read\n");
        let result = compile_fixture_result(
            &[
                ("src/@entry.moth", "[: no consumers]\n"),
                ("src/@mod.moth", &root),
                ("src/model.moth", model),
                ("src/provider/@mod.moth", &provider),
            ],
            false,
        );
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let mut diagnostics = reports.iter();
        let (_, diagnostic) = diagnostics
            .next()
            .expect("the facade selection must be diagnosed");
        assert!(diagnostics.next().is_none(), "{selector}");
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0041", "{selector}");
        let reason = format!("invalid_receiver_declaration.{suffix}");
        assert_eq!(diagnostic.reason_key(), Some(reason.as_str()), "{selector}");
        if matches!(
            suffix,
            "method_selection_is_field" | "duplicate_method_selection"
        ) {
            assert_eq!(diagnostic.durable_labels().count(), 1, "{selector}");
        }
    }
}

#[test]
fn paired_facades_require_matching_method_selections_without_a_consumer() {
    let model = "Box = (value I32)\n\nread {this Box -> I32:\n    return this.value\n}\n";
    let selecting = "$export\n@model Box as Counter\n\n$export\nCounter.read\n";
    let unselected = "$export\n@model Box\n";
    for (normal, support) in [(selecting, unselected), (unselected, selecting)] {
        let result = compile_fixture_result(
            &[
                ("src/@entry.moth", "[: no consumers]\n"),
                ("src/@mod.moth", normal),
                ("src/@package.moth", support),
                ("src/model.moth", model),
            ],
            false,
        );
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let mut diagnostics = reports.iter();
        let (_, diagnostic) = diagnostics
            .next()
            .expect("the paired method mismatch must be diagnosed");
        assert!(diagnostics.next().is_none());
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_receiver_declaration.paired_facade_method_selection_mismatch",)
        );
        let mut labels = diagnostic.durable_labels();
        let related = labels
            .next()
            .expect("the mismatch labels the other facade's type export");
        assert!(labels.next().is_none());
        use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
        let (SiteRef::Local(related_span), SiteRef::Local(primary)) =
            (related.site, diagnostic.primary_site())
        else {
            panic!("both facade sites belong to this module");
        };
        assert_ne!(related_span.source(), primary.source());
    }
}

#[test]
fn support_only_selected_method_closes_implicit_failure_without_a_consumer() {
    let result = compile_fixture_result(
        &[
            ("src/@entry.moth", "[: no consumers]\n"),
            ("src/@mod.moth", "$export\nnormal #= 1\n"),
            (
                "src/@package.moth",
                "\
                $export\nBox = (value I32)\n\n\
                $export\nBox.read\n\n\
                read {this Box -> I32:\n    return this.value + 1\n}\n",
            ),
        ],
        false,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let reasons = reports
        .iter()
        .map(|(_, diagnostic)| diagnostic.reason_key())
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [Some(
            "invalid_fallible_handling.unhandled_builtin_failure_in_exported_function"
        )]
    );
}

/// A selected method publishes its constraint bits through its receiver declaration, not
/// through an independent callable binding.
#[test]
fn public_receiver_method_constraint_bits_are_published() {
    let files = [
        (
            "src/@entry.moth",
            "@child Box\n\nbox = Box(1)\n$runtime\n[: [box.peek()] ]\n",
        ),
        (
            "src/child/@mod.moth",
            "$export\nBox = (\n    value I32,\n)\n\n$fast_math\npeek {this Box  -> I32:\n    return this.value + 1\n}\n\n$export\nBox.peek\n",
        ),
    ];
    let compiled = compile_fixture(&files);
    let interface = interface_fingerprint_content(normal_interface_for(&compiled, "child"));
    let method_summary = &interface
        .concrete_call_summaries
        .iter()
        .find(|record| {
            record.origin.defining_name() == "peek" && record.origin.receiver().is_some()
        })
        .expect("an exported struct must publish its receiver method summary")
        .summary;
    assert!(
        method_summary.uses_fast_semantics,
        "the method's selected fast operation must publish through its receiver declaration"
    );
    assert!(
        !method_summary.may_trap && !method_summary.may_fail,
        "the ordinary method body must not publish trap or failure evidence"
    );
}
