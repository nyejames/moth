//! Checks receiver diagnostics and typed helper publication through project report freezing.

use crate::build_system::build::build_project;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{DiagnosticDiscoveryStops, DiagnosticSeverity};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use std::fs;

#[test]
fn deferred_generic_call_in_wrapper_keeps_its_request_across_public_routes() {
    let directory = tempfile::tempdir().expect("create generic wrapper project");
    let root = directory.path();
    fs::write(
        root.join("@config.moth"),
        "project #= (name = \"generic_wrapper_request\")\nhtml #= ()\n",
    )
    .expect("write project config");
    fs::create_dir_all(root.join("facade/provider")).expect("create generic provider");
    fs::write(
        root.join("facade/provider/@mod.moth"),
        "$export\nkeep type Item {x Item -> Item: return x}\n",
    )
    .expect("write generic provider");
    fs::write(
        root.join("facade/@mod.moth"),
        "$export @provider\n@provider keep\n$export\n@provider keep\n",
    )
    .expect("write generic re-export");

    for (declaration, import) in [
        ("keep type Item {x Item -> Item: return x}\n", ""),
        ("", "@facade/provider keep\n"),
        ("", "@facade keep\n"),
    ] {
        for numeric in ["n = 3", "n I64 = 3"] {
            let source = format!(
                "{import}{declaration}\
                 card #= [:<p>[from]</p>]\n\
                 ch {{n I64 -> Char: return 'a'}}\n\
                 take {{n I64:}}\n\
                 run {{-> String:\n    {numeric}\n\
                     out = [card:[:[keep(ch(n))]]]\n\
                     take(n)\n    return out\n}}\n\
                 $runtime\n[:[run()]]\n"
            );
            fs::write(root.join("@entry.moth"), &source).expect("write wrapper application");
            let mut stops = DiagnosticDiscoveryStops::NONE;
            let result = build_project(
                &HtmlProjectBuilder::new(),
                root.to_str().expect("project path is UTF-8"),
                &[],
                &BuildConfigInputSet::new(),
                &mut stops,
            )
            .unwrap_or_else(|never| match never {});
            assert!(
                matches!(result, Ok(CompilationOutcome::Success { .. })),
                "generic call inside a wrapper should compile: {source}"
            );
        }
    }
}

#[test]
fn second_head_receiver_covers_both_authored_operands() {
    let gap = " ".repeat(1_024);
    let extended_first = format!("@data{gap}outer");
    let extended_second = format!("@data{gap}inner");
    let extended_source = format!("wrong #= [{extended_first}, {extended_second}:body]\n");
    for (source, first, second) in [
        (
            "@data as ns\nwrong #= [ns.outer, @data inner:body]\n",
            "ns.outer",
            "@data inner",
        ),
        (
            "record #= (outer = @data outer, inner = @data inner)\nwrong #= [record.outer, record.inner:body]\n",
            "record.outer",
            "record.inner",
        ),
        (
            "@data as ns\nshow {flag Bool -> String:\n    out = [:[:[1]][@data inner, ns.outer, if flag:word]]\n    return out\n}\n",
            "@data inner",
            "ns.outer",
        ),
        (
            "@data as ns\nwrong {-> String:\n    return [..\"Q\", ns.outer, ((@data inner)):body]\n}\n",
            "ns.outer",
            "((@data inner))",
        ),
        (
            "wrong {-> String:\n    return [..\"Q\", @data outer, (@data record.inner):body]\n}\n",
            "@data outer",
            "(@data record.inner)",
        ),
        (&extended_source, &extended_first, &extended_second),
    ] {
        let directory = tempfile::tempdir().expect("create diagnostic project");
        let root = directory.path();
        fs::write(
            root.join("@config.moth"),
            "project #= (name = \"head_operand_spans\")\nhtml #= ()\n",
        )
        .expect("write project config");
        fs::write(root.join("@entry.moth"), source).expect("write receiver application");
        fs::write(
            root.join("data.moth"),
            "outer #= [:<p>[from]</p>]\ninner #= [:<i>[from]</i>]\nrecord #= (inner = [:<b>[from]</b>])\n",
        )
        .expect("write wrapper source");
        let mut stops = DiagnosticDiscoveryStops::NONE;
        let result = build_project(
            &HtmlProjectBuilder::new(),
            root.to_str().expect("project path is UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {});
        let reports = match result {
            Ok(CompilationOutcome::Diagnosed(reports)) => reports,
            Ok(CompilationOutcome::Success { .. }) => {
                panic!("two head receivers should fail: {source}")
            }
            Err(errors) => {
                panic!("two head receivers produced infrastructure failures: {errors:?}")
            }
        };
        let errors = reports
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        let [(report, diagnostic)] = errors.as_slice() else {
            panic!("expected one receiver diagnostic: {source}");
        };
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_template_structure.second_head_receiver"),
            "{source}"
        );
        let render = DiagnosticRenderContext::for_report(report);
        let mut labels = diagnostic.durable_labels();
        let related = labels.next().expect("first receiver must be labelled");
        assert!(labels.next().is_none());
        for (site, operand) in [(diagnostic.primary_site(), second), (related.site, first)] {
            let position = render
                .site_position(site)
                .expect("operand must have a source position");
            assert_eq!(position.start.line, position.end.line);
            assert_eq!(
                position
                    .line
                    .get(position.start.column as usize..position.end.column as usize),
                Some(operand),
                "{source}"
            );
        }
    }
}

#[test]
fn typed_named_and_guarded_helpers_export_like_any_template() {
    let directory = tempfile::tempdir().expect("create diagnostic project");
    let root = directory.path();
    fs::write(
        root.join("@config.moth"),
        "project #= (name = \"ordered_helper_export\")\nhtml #= ()\n",
    )
    .expect("write project config");
    fs::write(root.join("@entry.moth"), "@typed helper\n").expect("write dependency");
    fs::create_dir(root.join("typed")).expect("create provider directory");
    for (helper, reason) in [
        ("$export\nhelper #[I32] = [:[from named]]\n", None),
        ("$export\nhelper #[I32] = [:[if from named:[1]]]\n", None),
        ("$export\nhelper #= (part = [in named:[1]])\n", None),
        (
            "$export\nhelper #String = [in parent:[([:[in child:C]])]]\n",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        ),
    ] {
        fs::write(root.join("typed/@mod.moth"), helper).expect("write exported helper");
        let mut stops = DiagnosticDiscoveryStops::NONE;
        let result = build_project(
            &HtmlProjectBuilder::new(),
            root.to_str().expect("project path is UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {});
        let Some(reason) = reason else {
            assert!(
                matches!(result, Ok(CompilationOutcome::Success { .. })),
                "{helper} should publish"
            );
            continue;
        };
        let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
            panic!("expected a publication diagnostic for {helper}");
        };
        let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
        let (_, error) = errors
            .next()
            .expect("an insert with no matching slot is diagnosed");
        assert_eq!(error.descriptor().code, "MOTH-RULE-0052", "{helper}");
        assert_eq!(error.reason_key(), Some(reason), "{helper}");
        assert!(errors.next().is_none(), "{helper}");
    }
}

#[test]
fn a_reused_imported_insert_labels_only_the_rejecting_application() {
    let directory = tempfile::tempdir().expect("create diagnostic project");
    let root = directory.path();
    fs::write(
        root.join("@config.moth"),
        "project #= (name = \"imported_insert_span\")\nhtml #= ()\n",
    )
    .expect("write project config");
    fs::create_dir(root.join("provider")).expect("create provider");
    fs::write(
        root.join("provider/@mod.moth"),
        "$export\nfill #= [in key:X]\n",
    )
    .expect("write exported insert");
    fs::write(
        root.join("@entry.moth"),
        "@provider fill\nmatching #String = [:[from key]]\nother #String = [:[from other]]\n\
         earlier #String = [matching:[fill]]\nwrong #String = [other:[fill]]\n",
    )
    .expect("write receiving applications");
    let mut stops = DiagnosticDiscoveryStops::NONE;
    let result = build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().expect("project path is UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut stops,
    )
    .unwrap_or_else(|never| match never {});
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("expected the second insert application to be rejected");
    };
    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    let (report, error) = errors.next().expect("unknown insert key");
    assert_eq!(
        error.reason_key(),
        Some("invalid_template_slot.insert_targets_unknown_named_slot")
    );
    let render = DiagnosticRenderContext::for_report(report);
    let position = render
        .site_position(error.primary_site())
        .expect("insert application");
    assert_eq!(position.line, "wrong #String = [other:[fill]]");
    assert_eq!(
        position.start.column as usize,
        position.line.find("fill").unwrap()
    );
    assert!(errors.next().is_none());
}

#[test]
fn imported_inserts_require_typed_publication_for_ordered_slots() {
    let directory = tempfile::tempdir().expect("create diagnostic project");
    let root = directory.path();
    fs::write(
        root.join("@config.moth"),
        "project #= (name = \"portable_insert_boundaries\")\nhtml #= ()\n",
    )
    .expect("write project config");
    fs::create_dir_all(root.join("facade/provider"))
        .expect("create provider and facade directories");
    fs::write(
        root.join("facade/@mod.moth"),
        "$export @provider\n@provider fill\n$export\nforwarded #= fill\n",
    )
    .expect("write re-export");
    for (annotation, head, body, receiving, slot) in [
        ("#=", "key", r#"[""]"#, "[I32]", "[if from key:[7]]"),
        ("#=", "key", "[if from live:]", "[I32]", "[if from key:[7]]"),
        (
            "#=",
            "key",
            "[if from live:\n    ]",
            "[String]",
            r#"[if from key:["G"]]"#,
        ),
        (
            "#=",
            "key",
            r#"[if false:["bad"]]"#,
            "[I32]",
            "[if from key:[7]]",
        ),
        (
            "#=",
            "key",
            r#"[loop 0 to 0 |i|:["bad"]]"#,
            "[I32]",
            "[if from key:[7]]",
        ),
        (
            "#=",
            "key, $raw",
            "[$note:ignored]",
            "[String]",
            r#"[if from key:["G"]]"#,
        ),
        ("#=", "key, $html", "[$note:ignored]", "[I32]", "[from key]"),
        ("#String =", "key", "[1]", "[3 I32]", "[from key]"),
        ("#=", "key", "", "[String]", "[from key]"),
    ] {
        fs::write(
            root.join("facade/provider/@mod.moth"),
            format!("$export\nfill {annotation} [in {head}:{body}]\n"),
        )
        .expect("write exported insert");
        for (import, application) in [
            ("@facade/provider fill", "wrap, fill:"),
            ("@facade forwarded", "wrap:[forwarded]"),
        ] {
            fs::write(
                root.join("@entry.moth"),
                format!("{import}\nwrap #{receiving} = [:{slot}]\nresult #{receiving} = [{application}]\n"),
            )
            .expect("write receiving application");
            let mut stops = DiagnosticDiscoveryStops::NONE;
            let result = build_project(
                &HtmlProjectBuilder::new(),
                root.to_str().expect("project path is UTF-8"),
                &[],
                &BuildConfigInputSet::new(),
                &mut stops,
            )
            .unwrap_or_else(|never| match never {});
            let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
                panic!("{application} accepted a portable insert for {receiving}: {body}");
            };
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (_, error) = errors.next().expect("portable helper diagnostic");
            assert_eq!(
                error.descriptor().code,
                "MOTH-RULE-0052",
                "{application}: {body}"
            );
            assert_eq!(
                error.reason_key(),
                Some("invalid_template_slot.imported_insert_non_text_operand"),
                "{application}: {body}",
            );
            assert!(errors.next().is_none(), "{application}: {body}");
        }
    }
}
