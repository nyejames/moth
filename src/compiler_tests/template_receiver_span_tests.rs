//! Checks that receiver diagnostics retain both complete operands through project report freezing.

use crate::build_system::build::build_project;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{DiagnosticDiscoveryStops, DiagnosticSeverity};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use std::fs;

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
            "outer #= [:<p>[$slot]</p>]\ninner #= [:<i>[$slot]</i>]\nrecord #= (inner = [:<b>[$slot]</b>])\n",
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
